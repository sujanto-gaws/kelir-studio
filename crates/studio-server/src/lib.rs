//! The local server of `kelir studio` (Studio UI §2–§4): the app's files over a
//! JSON API for a browser on this machine, and nothing else.
//!
//! The app's files are all it writes, and only when the page says what it read
//! there before. It holds no Kelir client, so it cannot read or change a tenant (S9, S10).
//! Every request passes [`guard`] before a route sees it.

mod api;
mod feed;
mod files;
mod guard;
mod remote;
mod ui;

use std::future::Future;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::middleware;
use axum::routing::get;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use studio_core::{KsError, Result};
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::feed::Feed;
use crate::remote::Targets;

/// S7: twice Kelir's own limit on a definition.
const MAX_REQUEST: usize = 2 * 1024 * 1024;

pub(crate) struct Studio {
    /// Canonical, so a path can be checked against it.
    root: PathBuf,
    token: String,
    code: Code,
    port: u16,
    feed: Feed,
    /// The environment to start with, if one was named.
    env: Option<String>,
    insecure: bool,
    targets: Targets,
}

/// A code that can be exchanged for the token once, soon after it was made.
///
/// The browser is started with its address as an argument, which other users
/// of the machine can read. A code read there has already been used.
#[derive(Default)]
struct Code(Mutex<Option<(String, Instant)>>);

impl Code {
    const LASTS: Duration = Duration::from_secs(60);

    fn make(&self) -> Result<String> {
        let code = token()?;
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((code.clone(), Instant::now()));
        Ok(code)
    }

    fn take(&self, given: &str) -> bool {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let right = held.as_ref().is_some_and(|(code, made)| {
            made.elapsed() < Code::LASTS && code.as_bytes().ct_eq(given.as_bytes()).into()
        });
        if right {
            *held = None;
        }
        right
    }
}

pub struct Server {
    studio: Arc<Studio>,
    stop: watch::Sender<bool>,
    v4: TcpListener,
    v6: Option<TcpListener>,
}

/// Whether this build has the studio's pages.
pub const HAS_UI: bool = ui::INCLUDED;

/// How to serve an app.
#[derive(Default)]
pub struct Options {
    /// `None` takes a free port.
    pub port: Option<u16>,
    pub env: Option<String>,
    /// `--insecure`: applies to a Kelir on this machine only.
    pub insecure: bool,
}

/// S1: binds loopback and nothing else.
pub async fn bind(root: &Path, options: Options) -> Result<Server> {
    let Options {
        port,
        env,
        insecure,
    } = options;
    let root = root
        .canonicalize()
        .map_err(|e| KsError::new("KS-WSP-001", format!("{}: {e}", root.display())))?;
    let cannot = |e: std::io::Error| {
        let at = port.map_or("a local port".into(), |p| format!("port {p}"));
        KsError::new("KS-USAGE-012", format!("cannot listen on {at}: {e}"))
            .with_hint("pass another --port, or none to take a free one")
    };
    let v4 = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port.unwrap_or(0))))
        .await
        .map_err(cannot)?;
    let port = v4.local_addr().map_err(cannot)?.port();
    // A machine without IPv6 does without.
    let v6 = TcpListener::bind(SocketAddr::from((Ipv6Addr::LOCALHOST, port)))
        .await
        .ok();
    let (stop, stopped) = watch::channel(false);
    Ok(Server {
        studio: Arc::new(Studio {
            root,
            token: token()?,
            code: Code::default(),
            port,
            feed: Feed::new(token()?, stopped),
            env,
            insecure,
            targets: Targets::default(),
        }),
        stop,
        v4,
        v6,
    })
}

/// 256 random bits.
fn token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|e| KsError::new("KS-SRV-799", format!("no random numbers: {e}")))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

impl Server {
    pub fn port(&self) -> u16 {
        self.studio.port
    }

    pub fn root(&self) -> &Path {
        &self.studio.root
    }

    /// The link to open. The token is in the fragment, which a browser sends
    /// to no server.
    pub fn url(&self) -> String {
        format!(
            "http://127.0.0.1:{}/#token={}",
            self.studio.port, self.studio.token
        )
    }

    /// The address to start a browser with, good for one use. `None` when this
    /// build has no pages to show.
    pub fn browser_url(&self) -> Result<Option<String>> {
        if !ui::INCLUDED {
            return Ok(None);
        }
        let code = self.studio.code.make()?;
        Ok(Some(format!(
            "http://127.0.0.1:{}/#code={code}",
            self.studio.port
        )))
    }

    /// Serves until `stop` resolves and the requests under way have finished.
    pub async fn run(self, stop: impl Future<Output = ()>) -> Result<()> {
        let (tx, rx) = (self.stop, self.studio.feed.stopped());
        let feed = feed::run(self.studio.clone());
        let router = router(self.studio);
        let serve = |listener: TcpListener| {
            let mut rx = rx.clone();
            let router = router.clone();
            async move {
                axum::serve(listener, router)
                    .with_graceful_shutdown(async move {
                        let _ = rx.wait_for(|stop| *stop).await;
                    })
                    .await
            }
        };
        let v6 = async {
            match self.v6 {
                Some(listener) => serve(listener).await,
                None => Ok(()),
            }
        };
        let stop = async {
            stop.await;
            let _ = tx.send(true);
        };
        let (a, b, (), ()) = tokio::join!(serve(self.v4), v6, feed, stop);
        a.and(b)
            .map_err(|e| KsError::new("KS-SRV-799", format!("the server stopped: {e}")))
    }
}

fn router(studio: Arc<Studio>) -> Router {
    Router::new()
        .route("/", get(ui::index))
        .route("/assets/{*path}", get(ui::asset))
        .nest(guard::API, api::routes())
        .fallback(api::no_route)
        .method_not_allowed_fallback(api::no_method)
        .layer(DefaultBodyLimit::max(MAX_REQUEST))
        .layer(middleware::from_fn_with_state(studio.clone(), guard::check))
        .with_state(studio)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_works_once_and_not_late() {
        let code = Code::default();
        assert!(!code.take(""), "none was made");
        let first = code.make().unwrap();
        assert!(!code.take("guess"));
        assert!(code.take(&first), "a wrong guess does not spend it");
        assert!(!code.take(&first));

        let late = code.make().unwrap();
        let made = Instant::now().checked_sub(Code::LASTS);
        if let (Some(made), Some(held)) = (made, code.0.lock().unwrap().as_mut()) {
            held.1 = made;
        } else {
            return; // the machine has been up for less than that
        }
        assert!(!code.take(&late));
    }
}
