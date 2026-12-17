//! The change feed (Studio UI §4.3), and the lock that makes a save a
//! compare-and-set.
//!
//! The app's files are looked at twice a second while a page is listening. An
//! app has tens of them, in six folders, so this costs less than it would to
//! get a file watcher right on three systems and over network drives.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::Stream;
use futures_util::stream::unfold;
use serde_json::{Value, json};
use studio_core::model::{DefRef, Kind};
use studio_core::workspace::{self, MANIFEST};
use studio_core::{canonical, git};
use tokio::sync::{broadcast, watch};

use crate::{Studio, files};

const EVERY: Duration = Duration::from_millis(500);

/// A file changed this recently may change again without its time moving.
const FRESH: Duration = Duration::from_secs(2);

#[derive(Clone, Debug)]
pub struct Change {
    name: &'static str,
    data: Value,
}

pub struct Feed {
    seen: Mutex<Seen>,
    changes: broadcast::Sender<Change>,
    server_id: String,
    stop: watch::Receiver<bool>,
}

#[derive(Default)]
pub struct Seen {
    files: BTreeMap<String, File>,
    git: Option<[Option<(SystemTime, u64)>; 2]>,
}

#[derive(Clone)]
struct File {
    /// `None` for the manifest.
    r: Option<DefRef>,
    stamp: Option<(SystemTime, u64)>,
    digest: String,
    /// Why it is not a JSON object.
    fault: Option<String>,
}

/// Who made the changes a look finds.
pub enum Origin<'a> {
    External,
    Studio(Option<&'a str>),
}

impl Feed {
    pub fn new(server_id: String, stop: watch::Receiver<bool>) -> Feed {
        Feed {
            seen: Mutex::default(),
            changes: broadcast::channel(256).0,
            server_id,
            stop,
        }
    }

    pub fn stopped(&self) -> watch::Receiver<bool> {
        self.stop.clone()
    }
}

/// Holds off other writes, and the feed, until dropped. What others changed so
/// far is told as theirs, so that it is not taken for what this write does.
pub fn lock(studio: &Studio) -> MutexGuard<'_, Seen> {
    let seen = studio.feed.seen.lock();
    let mut seen = seen.unwrap_or_else(PoisonError::into_inner);
    look(studio, &mut seen, Origin::External);
    seen
}

/// Tells what differs from the last look.
pub fn look(studio: &Studio, seen: &mut Seen, origin: Origin) {
    let now = scan(studio, &seen.files);
    let before = std::mem::replace(&mut seen.files, now);
    let tell = |name, data| {
        // Fails when nobody listens.
        let _ = studio.feed.changes.send(Change { name, data });
    };
    for (path, file) in &seen.files {
        let old = before.get(path);
        if old.is_some_and(|old| old.digest == file.digest) {
            continue;
        }
        match &file.r {
            None => tell("manifest-changed", json!({ "digest": file.digest })),
            Some(r) if old.is_none() => {
                tell("file-added", json!({ "kind": r.kind.name(), "key": r.key }));
            }
            Some(r) => {
                let mut data = json!({ "kind": r.kind.name(), "key": r.key,
                                       "digest": file.digest, "origin": "external" });
                if let Origin::Studio(writer) = origin {
                    data["origin"] = json!("studio");
                    data["writer"] = json!(writer);
                }
                tell("file-changed", data);
            }
        }
        if let Some(fault) = &file.fault {
            tell("invalid-file", json!({ "path": path, "error": fault }));
        }
    }
    for (path, file) in &before {
        if let (Some(r), false) = (&file.r, seen.files.contains_key(path)) {
            tell(
                "file-removed",
                json!({ "kind": r.kind.name(), "key": r.key }),
            );
        }
    }
}

fn scan(studio: &Studio, before: &BTreeMap<String, File>) -> BTreeMap<String, File> {
    let definitions = Kind::ALL.into_iter().flat_map(|kind| {
        files::stems(studio, kind)
            .into_iter()
            .map(move |stem| Some(DefRef::new(kind, stem)))
    });
    let mut out = BTreeMap::new();
    for r in definitions.chain([None]) {
        let rel = r.as_ref().map_or(MANIFEST.to_string(), DefRef::path);
        let path = studio.root.join(&rel);
        if !workspace::is_inside(&studio.root, &path) {
            continue;
        }
        let stamp = stamp(&path);
        let settled = stamp.is_some_and(|(at, _)| at.elapsed().is_ok_and(|age| age > FRESH));
        let file = match before.get(&rel) {
            Some(old) if settled && old.stamp == stamp => old.clone(),
            _ => {
                let Ok(bytes) = fs::read(&path) else { continue };
                let body = files::object(&bytes);
                // A file just broken keeps the key it had.
                let r = match (&body, before.get(&rel)) {
                    (Err(_), Some(old)) => old.r.clone(),
                    _ => r.map(|r| files::spelled(&r, body.as_ref().ok())),
                };
                File {
                    r,
                    stamp,
                    digest: canonical::digest(&bytes),
                    fault: body.err(),
                }
            }
        };
        out.insert(rel, file);
    }
    out
}

fn stamp(path: &std::path::Path) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Looks until the server stops, while anyone listens.
pub async fn run(studio: Arc<Studio>) {
    let mut stop = studio.feed.stop.clone();
    let mut git_dir = None;
    loop {
        tokio::select! {
            _ = stop.wait_for(|stop| *stop) => return,
            () = tokio::time::sleep(EVERY) => {}
        }
        if studio.feed.changes.receiver_count() == 0 {
            continue;
        }
        let studio = studio.clone();
        let known = git_dir.clone();
        let looked = tokio::task::spawn_blocking(move || {
            let mut seen = lock(&studio);
            look_at_git(&studio, &mut seen, known)
        });
        git_dir = looked.await.unwrap_or_default();
    }
}

/// The branch or what is staged changed. The files themselves are not asked
/// about, as that would run git at every look.
fn look_at_git(studio: &Studio, seen: &mut Seen, dir: Option<PathBuf>) -> Option<PathBuf> {
    let dir = dir.or_else(|| {
        let in_git = studio.root.ancestors().any(|d| d.join(".git").exists());
        in_git.then(|| git::dir(&studio.root))?
    })?;
    let now = ["HEAD", "index"].map(|name| stamp(&dir.join(name)));
    if seen.git.replace(now).is_some_and(|before| before != now) {
        let dirty = git::changes(&studio.root).map(|c| !c.is_empty());
        let _ = studio.feed.changes.send(Change {
            name: "git-changed",
            data: json!({ "branch": git::branch(&studio.root), "dirty": dirty }),
        });
    }
    Some(dir)
}

/// `GET /events`. The first event is `hello`; a page loads the app after it, so
/// no change falls between the two.
pub async fn events(
    State(studio): State<Arc<Studio>>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let joined = studio.clone();
    // Under the lock: what changed while nobody listened is not news, and
    // nothing is told between that look and this page joining.
    let changes = tokio::task::spawn_blocking(move || {
        let _seen = lock(&joined);
        joined.feed.changes.subscribe()
    })
    .await
    .unwrap_or_else(|_| studio.feed.changes.subscribe());
    let hello = Change {
        name: "hello",
        data: json!({ "serverId": studio.feed.server_id }),
    };
    let stop = studio.feed.stop.clone();
    let stream = unfold(
        (Some(hello), changes, stop),
        |(hello, mut changes, mut stop)| async move {
            let change = match hello {
                Some(hello) => hello,
                None => tokio::select! {
                    _ = stop.wait_for(|stop| *stop) => return None,
                    // Too far behind to catch up: the page connects again, and
                    // loads everything again.
                    change = changes.recv() => change.ok()?,
                },
            };
            let event = Event::default()
                .event(change.name)
                .data(change.data.to_string());
            Some((Ok(event), (None, changes, stop)))
        },
    );
    Sse::new(stream).keep_alive(KeepAlive::default())
}
