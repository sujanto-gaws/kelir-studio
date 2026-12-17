//! What every request must pass before a route sees it (Studio UI §3, S2–S5),
//! and the headers every answer carries (S8).
//!
//! The server listens on loopback, and any page the user visits can still send
//! requests there. `Host` stops a page that points its own name at 127.0.0.1,
//! `Origin` stops another page's script, and the token stops everything that
//! was not given the link.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use studio_core::KsError;
use subtle::ConstantTimeEq;

use crate::Studio;
use crate::api::{self, Refusal};

pub const API: &str = "/_studio/api/v1";
const EVENTS: &str = "/_studio/api/v1/events";
const SESSION: &str = "/_studio/api/v1/session";

const CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; \
style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; \
frame-ancestors 'none'";

pub async fn check(State(studio): State<Arc<Studio>>, request: Request, next: Next) -> Response {
    let mut response = match refuse(&studio, &request) {
        Some(refusal) => refusal.into_response(),
        None => next.run(request).await,
    };
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CONTENT_SECURITY_POLICY, CSP),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    response
}

fn refuse(studio: &Studio, request: &Request) -> Option<Refusal> {
    let refusal =
        |status, code: &str, why: &str| Some(api::refusal(status, KsError::new(code, why)));
    let hosts = hosts(studio.port);
    let ours = |host: &str| hosts.iter().any(|h| h.eq_ignore_ascii_case(host));
    let headers = request.headers();

    // S2. A request line may name a host too, and that one would win.
    let named = request.uri().authority().map(|a| a.as_str());
    if !only(headers, header::HOST).is_some_and(ours) || named.is_some_and(|host| !ours(host)) {
        return refusal(
            StatusCode::MISDIRECTED_REQUEST,
            "KS-SRV-703",
            "this server answers only to its own local address",
        );
    }
    // S3.
    let own_origin = |origin: &str| origin.strip_prefix("http://").is_some_and(ours);
    if headers.contains_key(header::ORIGIN)
        && !only(headers, header::ORIGIN).is_some_and(own_origin)
    {
        return refusal(
            StatusCode::FORBIDDEN,
            "KS-SRV-704",
            "another site's page may not use this server",
        );
    }
    let path = request.uri().path();
    if path != "/_studio" && !path.starts_with("/_studio/") {
        return None;
    }
    // S4.
    let given = if path == EVENTS {
        // `EventSource` cannot send a header.
        let query = request.uri().query().unwrap_or_default();
        query.strip_prefix("token=")
    } else {
        only(headers, header::AUTHORIZATION).and_then(|v| v.strip_prefix("Bearer "))
    };
    // That one is where a page gets the token, for a code of its own.
    if path != SESSION && !given.is_some_and(|t| t.as_bytes().ct_eq(studio.token.as_bytes()).into())
    {
        return refusal(
            StatusCode::UNAUTHORIZED,
            "KS-SRV-705",
            "open the link `kelir studio` printed",
        );
    }
    // S5. A form on another page cannot send this type.
    let reads = matches!(*request.method(), Method::GET | Method::HEAD);
    let is_json = |v: &str| {
        v.split(';')
            .next()
            .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"))
    };
    if !reads && !only(headers, header::CONTENT_TYPE).is_some_and(is_json) {
        return refusal(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "KS-SRV-706",
            "send application/json",
        );
    }
    None
}

fn hosts(port: u16) -> Vec<String> {
    let names = ["127.0.0.1", "localhost", "[::1]"];
    let mut out: Vec<String> = names.iter().map(|n| format!("{n}:{port}")).collect();
    if port == 80 {
        // A browser leaves out the port it would use anyway.
        out.extend(names.map(String::from));
    }
    out
}

/// The header's value, when it was sent once and is plain text.
fn only(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    values.next().is_none().then(|| value.to_str().ok())?
}
