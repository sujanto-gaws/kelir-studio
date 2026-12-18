//! The local API's routes (Studio UI §4). Errors are `error@1`, as the CLI's.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::extract::rejection::BytesRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router, body::Bytes};
use serde_json::{Map, Value, json};
use studio_core::model::{DefRef, Kind};
use studio_core::workspace::MANIFEST;
use studio_core::{KARF_VERSION, KsError, canonical, envs, git, kelir_rules, validate};

use crate::{Studio, feed, files, remote};

pub type Answer<T> = Result<T, Refusal>;

/// An error, the HTTP status that goes with it, and for a conflict what is on
/// disk now.
pub struct Refusal(pub StatusCode, pub KsError, pub Option<Value>);

pub fn refusal(status: StatusCode, e: KsError) -> Refusal {
    Refusal(status, e, None)
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let mut body = self.1.to_json();
        if let Some(current) = self.2 {
            body["current"] = current;
        }
        (self.0, Json(body)).into_response()
    }
}

/// What the core refuses is a fault in the files, unless a route says else.
impl From<KsError> for Refusal {
    fn from(e: KsError) -> Self {
        refusal(StatusCode::UNPROCESSABLE_ENTITY, e)
    }
}

pub fn routes() -> Router<Arc<Studio>> {
    Router::new()
        .route("/session", post(session))
        .route("/app", get(app))
        .route("/manifest", put(save_manifest))
        .route("/definitions", get(definitions).post(create))
        .route(
            "/definitions/{kind}/{key}",
            get(definition).put(save).delete(delete),
        )
        .route("/definitions/{kind}/{key}/rename", post(rename))
        .route("/events", get(feed::events))
        .route("/envs/{env}/whoami", get(remote::whoami))
        .route("/envs/{env}/diff/{kind}/{key}", get(remote::diff))
        .route("/envs/{env}/plan", get(remote::plan))
        .route("/envs/{env}/roles", get(remote::roles))
        .route("/validate", post(validate_app))
        .route("/validate/body", post(validate_body))
}

pub async fn no_route() -> Refusal {
    refusal(
        StatusCode::NOT_FOUND,
        KsError::new("KS-SRV-702", "there is nothing here"),
    )
}

pub async fn no_method() -> Refusal {
    refusal(
        StatusCode::METHOD_NOT_ALLOWED,
        KsError::new("KS-SRV-702", "this does not take that method"),
    )
}

/// Reads files on a thread that may wait for the disk.
async fn blocking<T: Send + 'static>(
    studio: Arc<Studio>,
    work: impl FnOnce(&Studio) -> T + Send + 'static,
) -> Answer<T> {
    tokio::task::spawn_blocking(move || work(&studio))
        .await
        .map_err(|_| {
            refusal(
                StatusCode::INTERNAL_SERVER_ERROR,
                KsError::new("KS-SRV-799", "the server failed on this request"),
            )
        })
}

fn bad(why: impl Into<String>) -> Refusal {
    refusal(StatusCode::BAD_REQUEST, KsError::new("KS-SRV-708", why))
}

/// The request's body as a JSON object; none at all is an empty one.
fn object(body: Result<Bytes, BytesRejection>) -> Answer<Map<String, Value>> {
    let bytes = body.map_err(|e| {
        if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
            refusal(
                e.status(),
                KsError::new("KS-SRV-707", "the request is over 2 MiB"),
            )
        } else {
            bad(e.body_text())
        }
    })?;
    if bytes.is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_slice(&bytes) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(bad("send a JSON object")),
        Err(e) => Err(bad(format!("not JSON: {e}"))),
    }
}

fn def_ref(v: &Map<String, Value>) -> Answer<DefRef> {
    let text = |name: &str| v.get(name).and_then(Value::as_str);
    let kind = text("kind")
        .and_then(Kind::from_name)
        .ok_or_else(|| bad("`kind` is form, workflow, document-type, list or menu"))?;
    let key = text("key").ok_or_else(|| bad("`key` is required"))?;
    Ok(DefRef::new(kind, key))
}

/// `POST /session {code}`: the token, once, for the code the browser was
/// opened with.
async fn session(
    State(studio): State<Arc<Studio>>,
    body: Result<Bytes, BytesRejection>,
) -> Answer<Json<Value>> {
    let code = text(&object(body)?, "code")?.unwrap_or_default();
    if !studio.code.take(&code) {
        return Err(refusal(
            StatusCode::UNAUTHORIZED,
            KsError::new("KS-SRV-705", "open the link `kelir studio` printed"),
        ));
    }
    Ok(Json(json!({ "token": studio.token })))
}

/// `GET /app`. An app that does not load is still answered, with the reason.
async fn app(State(studio): State<Arc<Studio>>) -> Answer<Json<Value>> {
    blocking(studio, |studio| {
        let mut out = json!({
            "manifest": null,
            "manifestDigest": files::manifest_digest(studio),
            "root": studio.root.display().to_string(),
            "gitBranch": git::branch(&studio.root),
            "gitDirty": git::changes(&studio.root).map(|c| !c.is_empty()),
            "karfVersion": KARF_VERSION,
            "cliVersion": env!("CARGO_PKG_VERSION"),
            "kelirSchemaVersion": kelir_rules::schema_version(),
            "envs": [],
            "env": studio.env,
        });
        match files::open(studio) {
            Ok(app) => out["manifest"] = app.manifest(),
            Err(e) => out["error"] = e.to_json(),
        }
        match envs::list(&studio.root) {
            Ok(list) => {
                out["envs"] = list
                    .iter()
                    .map(|e| json!({ "name": e.name, "baseUrl": e.base_url.as_str(), "tenant": e.tenant }))
                    .collect();
            }
            Err(e) => out["envsError"] = e.to_json(),
        }
        Json(out)
    })
    .await
}

async fn definitions(State(studio): State<Arc<Studio>>) -> Answer<Json<Value>> {
    blocking(studio, |studio| Json(files::definitions(studio))).await
}

async fn definition(
    State(studio): State<Arc<Studio>>,
    Path((kind, key)): Path<(String, String)>,
) -> Answer<Json<Value>> {
    let Some(kind) = Kind::from_name(&kind) else {
        return Err(no_route().await);
    };
    let r = DefRef::new(kind, key);
    blocking(studio, move |studio| {
        files::definition(studio, &r).map(Json)
    })
    .await?
}

fn text(request: &Map<String, Value>, name: &str) -> Answer<Option<String>> {
    match request.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(bad(format!("`{name}` is a string"))),
    }
}

fn base_digest(request: &Map<String, Value>) -> Answer<String> {
    text(request, "baseDigest")?
        .ok_or_else(|| bad("`baseDigest` is required: the digest of the file as it was read"))
}

fn body_of(request: &mut Map<String, Value>) -> Answer<Map<String, Value>> {
    match request.remove("body") {
        Some(Value::Object(body)) => Ok(body),
        _ => Err(bad("`body` is required, a JSON object")),
    }
}

/// What a save answers: the new digest, and what is wrong with the file.
fn saved(studio: &Studio, digest: String, files: &BTreeSet<String>) -> Value {
    let mut report = validate::validate(&studio.root);
    report.retain_files(files);
    json!({ "digest": digest, "validation": report.to_json(false) })
}

/// `body`, or `text` that holds it, whose numbers no browser has touched.
fn body_or_text(request: &mut Map<String, Value>) -> Answer<Map<String, Value>> {
    let Some(text) = text(request, "text")? else {
        return body_of(request);
    };
    match files::object(text.as_bytes()) {
        Ok(Value::Object(body)) => Ok(body),
        Ok(_) => Err(bad("`text` must hold a JSON object")),
        Err(why) => Err(KsError::new("KS-WSP-010", why).into()),
    }
}

/// `PUT /definitions/{kind}/{key} {body | text, baseDigest, tab?}`.
async fn save(
    State(studio): State<Arc<Studio>>,
    Path((kind, key)): Path<(String, String)>,
    body: Result<Bytes, BytesRejection>,
) -> Answer<Json<Value>> {
    let Some(kind) = Kind::from_name(&kind) else {
        return Err(no_route().await);
    };
    let r = DefRef::new(kind, key);
    let mut request = object(body)?;
    let body = Value::Object(body_or_text(&mut request)?);
    let (base, tab) = (base_digest(&request)?, text(&request, "tab")?);
    blocking(studio, move |studio| {
        let text = files::save(studio, &r, &body, &base, tab.as_deref())?;
        let digest = canonical::digest(text.as_bytes());
        let mut out = saved(studio, digest, &[r.path(), MANIFEST.into()].into());
        out["text"] = json!(text);
        Ok(Json(out))
    })
    .await?
}

/// `POST /definitions {kind, key, from?, tab?}`.
async fn create(
    State(studio): State<Arc<Studio>>,
    body: Result<Bytes, BytesRejection>,
) -> Answer<(StatusCode, Json<Value>)> {
    let request = object(body)?;
    let r = def_ref(&request)?;
    let from = match request.get("from") {
        None | Some(Value::Null) => None,
        Some(Value::Object(from)) => Some(def_ref(from)?),
        Some(_) => return Err(bad("`from` is {kind, key}")),
    };
    let tab = text(&request, "tab")?;
    let made = blocking(studio, move |studio| {
        files::create(studio, &r, from.as_ref(), tab.as_deref())
    });
    Ok((StatusCode::CREATED, Json(made.await??)))
}

/// `POST /definitions/{kind}/{key}/rename {newKey, tab?}`.
async fn rename(
    State(studio): State<Arc<Studio>>,
    Path((kind, key)): Path<(String, String)>,
    body: Result<Bytes, BytesRejection>,
) -> Answer<Json<Value>> {
    let Some(kind) = Kind::from_name(&kind) else {
        return Err(no_route().await);
    };
    let r = DefRef::new(kind, key);
    let request = object(body)?;
    let Some(new_key) = text(&request, "newKey")? else {
        return Err(bad("`newKey` is required"));
    };
    let tab = text(&request, "tab")?;
    let done = blocking(studio, move |studio| {
        files::rename(studio, &r, &new_key, tab.as_deref())
    });
    Ok(Json(done.await??))
}

/// `DELETE /definitions/{kind}/{key} {baseDigest, tab?}`.
async fn delete(
    State(studio): State<Arc<Studio>>,
    Path((kind, key)): Path<(String, String)>,
    body: Result<Bytes, BytesRejection>,
) -> Answer<StatusCode> {
    let Some(kind) = Kind::from_name(&kind) else {
        return Err(no_route().await);
    };
    let r = DefRef::new(kind, key);
    let request = object(body)?;
    // `null` stands for a file that is not there, so it must be said.
    if !request.contains_key("baseDigest") {
        base_digest(&request)?;
    }
    let (base, tab) = (text(&request, "baseDigest")?, text(&request, "tab")?);
    blocking(studio, move |studio| {
        files::delete(studio, &r, base.as_deref(), tab.as_deref())
    })
    .await??;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /manifest {body, baseDigest, tab?}`.
async fn save_manifest(
    State(studio): State<Arc<Studio>>,
    body: Result<Bytes, BytesRejection>,
) -> Answer<Json<Value>> {
    let mut request = object(body)?;
    let manifest = body_of(&mut request)?;
    let (base, tab) = (base_digest(&request)?, text(&request, "tab")?);
    blocking(studio, move |studio| {
        let digest = files::save_manifest(studio, manifest, &base, tab.as_deref())?;
        Ok(Json(saved(studio, digest, &[MANIFEST.into()].into())))
    })
    .await?
}

/// `POST /validate {only?}`: the same report as `kelir validate`. With `only`,
/// what is wrong with those files and the manifest.
async fn validate_app(
    State(studio): State<Arc<Studio>>,
    body: Result<Bytes, BytesRejection>,
) -> Answer<Json<Value>> {
    let only = match object(body)?.get("only") {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) => {
            let mut files = BTreeSet::from([MANIFEST.to_string()]);
            for item in items {
                let item = item
                    .as_object()
                    .ok_or_else(|| bad("`only` lists {kind, key}"))?;
                files.insert(def_ref(item)?.path());
            }
            Some(files)
        }
        Some(_) => return Err(bad("`only` is a list")),
    };
    blocking(studio, move |studio| {
        let mut report = validate::validate(&studio.root);
        if let Some(only) = &only {
            report.retain_files(only);
        }
        Json(report.to_json(false))
    })
    .await
}

/// `POST /validate/body {kind, key, body | text}`: the same, as if the file held
/// `body`, which is not saved.
async fn validate_body(
    State(studio): State<Arc<Studio>>,
    body: Result<Bytes, BytesRejection>,
) -> Answer<Json<Value>> {
    let mut request = object(body)?;
    let r = def_ref(&request)?;
    let body = body_or_text(&mut request)?;
    blocking(studio, move |studio| {
        Json(validate::validate_body(&studio.root, &r, body).to_json(false))
    })
    .await
}
