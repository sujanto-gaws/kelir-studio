//! The app's definition files as the API shows them.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;

use axum::http::StatusCode;
use serde_json::{Map, Value, json};
use studio_core::git::{self, Change};
use studio_core::model::{DefRef, Kind, is_portable_key};
use studio_core::workspace::{self, App, MANIFEST};
use studio_core::{KsError, canonical, edit};

use crate::Studio;
use crate::api::{Answer, Refusal, refusal};
use crate::feed::{self, Origin};

/// S6: a definition's path, when `key` can be a file name and neither the
/// folder nor the file is a link out of the app.
pub fn confined(studio: &Studio, r: &DefRef) -> Answer<std::path::PathBuf> {
    let refuse = |why: String| {
        refusal(
            StatusCode::FORBIDDEN,
            KsError::new("KS-SRV-701", why).with_file(r.path()),
        )
    };
    if !is_portable_key(&r.key) {
        return Err(refuse(format!("`{}` cannot be a file name", r.key)));
    }
    let path = studio.root.join(r.path());
    if !workspace::is_inside(&studio.root, &path) {
        return Err(refuse(format!("{} leads out of the app", r.path())));
    }
    Ok(path)
}

/// A definition file: its bytes' digest, and its content or why it has none.
struct Read {
    digest: String,
    text: String,
    body: Result<Value, KsError>,
}

/// `None` when there is no such file.
fn read(studio: &Studio, r: &DefRef) -> Answer<Option<Read>> {
    let path = confined(studio, r)?;
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(KsError::new("KS-WSP-001", format!("cannot read: {e}"))
                .with_file(r.path())
                .into());
        }
    };
    Ok(Some(Read {
        digest: canonical::digest(&bytes),
        body: object(&bytes).map_err(|why| KsError::new("KS-WSP-010", why).with_file(r.path())),
        text: String::from_utf8_lossy(&bytes).into_owned(),
    }))
}

pub fn object(bytes: &[u8]) -> Result<Value, String> {
    match serde_json::from_slice(bytes) {
        Ok(body @ Value::Object(_)) => Ok(body),
        Ok(_) => Err("the file must hold a JSON object".to_string()),
        Err(e) => Err(format!("not JSON: {e}")),
    }
}

/// `GET /definitions/{kind}/{key}`. `text` is the file as it is: a browser
/// cannot hold every number `body` may, and a file that is not JSON has none.
pub fn definition(studio: &Studio, r: &DefRef) -> Answer<Value> {
    let Some(read) = read(studio, r)? else {
        return Err(refusal(
            StatusCode::NOT_FOUND,
            KsError::new("KS-SRV-702", format!("there is no {r}")).with_file(r.path()),
        ));
    };
    let mut out = json!({ "kind": r.kind.name(), "key": spelled(r, read.body.as_ref().ok()).key, "path": r.path(),
                          "digest": read.digest, "text": read.text, "body": null });
    match read.body {
        Ok(body) => out["body"] = body,
        Err(e) => out["error"] = e.to_json(),
    }
    Ok(out)
}

/// The key as the file spells it: its name is lower-cased (KARF R-3).
pub fn spelled(r: &DefRef, body: Option<&Value>) -> DefRef {
    let key = body
        .and_then(|b| b[r.kind.key_field()].as_str())
        .filter(|k| k.eq_ignore_ascii_case(&r.key));
    DefRef::new(r.kind, key.unwrap_or(&r.key))
}

fn conflict(why: String, r: &DefRef, current: Option<&Read>) -> Refusal {
    let current = current.map(
        |read| json!({ "digest": read.digest, "text": read.text, "body": read.body.as_ref().ok() }),
    );
    let e = KsError::new("KS-SRV-709", why).with_file(r.path());
    Refusal(StatusCode::CONFLICT, e, Some(json!(current)))
}

/// The file as it is, when that is what the page last read.
fn unchanged(studio: &Studio, r: &DefRef, base: Option<&str>) -> Answer<Option<Read>> {
    let current = read(studio, r)?;
    if current.as_ref().map(|c| c.digest.as_str()) == base {
        return Ok(current);
    }
    let why = match current {
        Some(_) => "changed on disk since it was opened",
        None => "was deleted since it was opened",
    };
    Err(conflict(format!("{} {why}", r.path()), r, current.as_ref()))
}

/// `PUT /definitions/{kind}/{key}`. What is wrong with the definition is told
/// and does not stop the save (FR-UI-008). Returns the file's new text.
pub fn save(
    studio: &Studio,
    r: &DefRef,
    body: &Value,
    base: &str,
    tab: Option<&str>,
) -> Answer<String> {
    let mut seen = feed::lock(studio);
    let before = unchanged(studio, r, Some(base))?;
    let body = match before.map(|b| b.body) {
        // So that what git shows is what was edited.
        Some(Ok(before)) => canonical::in_order_of(body, &before),
        _ => body.clone(),
    };
    workspace::write_definition(&studio.root, r, &body, false)?;
    feed::look(studio, &mut seen, Origin::Studio(tab));
    let bytes = canonical::to_bytes(Some(r.kind), &body);
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// `POST /definitions`.
pub fn create(
    studio: &Studio,
    r: &DefRef,
    from: Option<&DefRef>,
    tab: Option<&str>,
) -> Answer<Value> {
    let mut seen = feed::lock(studio);
    for r in [Some(r), from].into_iter().flatten() {
        confined(studio, r)?;
    }
    let body = edit::create(&mut open(studio)?, r, from).map_err(|e| match e.code.as_str() {
        "KS-USAGE-013" => refusal(StatusCode::CONFLICT, e),
        "KS-USAGE-014" => refusal(StatusCode::NOT_FOUND, e),
        _ => e.into(),
    })?;
    feed::look(studio, &mut seen, Origin::Studio(tab));
    Ok(json!({ "kind": r.kind.name(), "key": r.key, "path": r.path(), "body": body }))
}

/// `POST /definitions/{kind}/{key}/rename`: the file, what refers to it and
/// the manifest, as `kelir rename` does. Each is read under the lock, so an
/// edit made outside is kept; the page saves its own first.
pub fn rename(studio: &Studio, r: &DefRef, new_key: &str, tab: Option<&str>) -> Answer<Value> {
    let mut seen = feed::lock(studio);
    let to = DefRef::new(r.kind, new_key);
    for r in [r, &to] {
        confined(studio, r)?;
    }
    let refused = |e: KsError| match e.code.as_str() {
        "KS-USAGE-013" => refusal(StatusCode::CONFLICT, e),
        "KS-USAGE-014" => refusal(StatusCode::NOT_FOUND, e),
        _ => e.into(),
    };
    let mut app = open(studio)?;
    // S6 for each file it would write: one that refers to it may be a link.
    let would = edit::rename(&mut app, r, new_key, true).map_err(refused)?;
    for path in &would.changed {
        if !workspace::is_inside(&studio.root, &studio.root.join(path)) {
            let e =
                KsError::new("KS-SRV-701", format!("{path} leads out of the app")).with_file(path);
            return Err(refusal(StatusCode::FORBIDDEN, e));
        }
    }
    let done = edit::rename(&mut app, r, new_key, false).map_err(refused)?;
    feed::look(studio, &mut seen, Origin::Studio(tab));
    Ok(
        json!({ "kind": r.kind.name(), "key": done.to.key, "path": done.to.path(), "changed": done.changed }),
    )
}

/// `DELETE /definitions/{kind}/{key}`. With no digest, one the manifest lists
/// that has no file.
pub fn delete(studio: &Studio, r: &DefRef, base: Option<&str>, tab: Option<&str>) -> Answer<()> {
    let mut seen = feed::lock(studio);
    unchanged(studio, r, base)?;
    edit::remove(&mut open(studio)?, r)?;
    feed::look(studio, &mut seen, Origin::Studio(tab));
    Ok(())
}

/// `PUT /manifest`, but for `definitions`. Returns the new digest.
pub fn save_manifest(
    studio: &Studio,
    manifest: Map<String, Value>,
    base: &str,
    tab: Option<&str>,
) -> Answer<String> {
    let mut seen = feed::lock(studio);
    let mut app = open(studio)?;
    let digest = manifest_digest(studio);
    if digest.as_deref() != Some(base) {
        let e = KsError::new(
            "KS-SRV-709",
            "plugin.json changed on disk since it was opened",
        )
        .with_file(MANIFEST);
        let current = json!({ "digest": digest, "body": app.manifest() });
        return Err(Refusal(StatusCode::CONFLICT, e, Some(current)));
    }
    app.set_manifest(manifest);
    app.save_manifest(false)?;
    feed::look(studio, &mut seen, Origin::Studio(tab));
    Ok(manifest_digest(studio).unwrap_or_default())
}

pub fn manifest_digest(studio: &Studio) -> Option<String> {
    let path = studio.root.join(MANIFEST);
    workspace::is_inside(&studio.root, &path)
        .then(|| fs::read(path).ok())?
        .map(|bytes| canonical::digest(&bytes))
}

/// S6: a manifest that links out of the app is not opened either.
pub fn open(studio: &Studio) -> Result<App, KsError> {
    if workspace::is_inside(&studio.root, &studio.root.join(MANIFEST)) {
        App::open(&studio.root)
    } else {
        Err(KsError::new("KS-SRV-701", "plugin.json leads out of the app").with_file(MANIFEST))
    }
}

/// `GET /definitions`: every definition file, and every one the manifest lists
/// that has none. One that cannot be read says so, and the rest still show.
pub fn definitions(studio: &Studio) -> Value {
    let listed = open(studio)
        .and_then(|app| app.definitions())
        .unwrap_or_default();
    let changes = git::changes(&studio.root);
    let mut out = Vec::new();
    for kind in Kind::ALL {
        // By file name, so a listed key and its file are one.
        let mut keys: BTreeMap<String, String> = stems(studio, kind)
            .into_iter()
            .map(|stem| (stem.clone(), stem))
            .collect();
        for r in listed.iter().filter(|r| r.kind == kind) {
            keys.insert(r.key.to_lowercase(), r.key.clone());
        }
        let mut rows: Vec<(String, Value)> = keys
            .into_values()
            .map(|key| row(studio, &DefRef::new(kind, key), changes.as_ref()))
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        out.extend(rows.into_iter().map(|(_, row)| row));
    }
    Value::Array(out)
}

pub fn stems(studio: &Studio, kind: Kind) -> BTreeSet<String> {
    let dir = studio.root.join(kind.folder());
    if !workspace::is_inside(&studio.root, &dir) {
        return BTreeSet::new();
    }
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|name| name.strip_suffix(".json").map(str::to_string))
        .filter(|stem| is_portable_key(stem) && *stem == stem.to_lowercase())
        .collect()
}

fn row(studio: &Studio, r: &DefRef, changes: Option<&BTreeMap<String, Change>>) -> (String, Value) {
    let mut out = json!({ "kind": r.kind.name(), "key": r.key, "path": r.path(),
                          "digest": null, "title": null, "gitStatus": null });
    let error = match read(studio, r) {
        Ok(Some(read)) => {
            out["key"] = json!(spelled(r, read.body.as_ref().ok()).key);
            out["digest"] = json!(read.digest);
            if let Some(changes) = changes {
                out["gitStatus"] = json!(changes.get(&r.path()).map_or("clean", |c| c.name()));
            }
            match read.body {
                Ok(body) => {
                    out["title"] = body[title_field(r.kind)].clone();
                    None
                }
                Err(e) => Some(e),
            }
        }
        Ok(None) => Some(
            KsError::new(
                "KS-WSP-007",
                "plugin.json lists it, and there is no such file",
            )
            .with_file(r.path()),
        ),
        Err(refusal) => Some(refusal.1),
    };
    if let Some(e) = error {
        out["error"] = e.to_json();
    }
    (out["key"].as_str().unwrap_or_default().to_string(), out)
}

fn title_field(kind: Kind) -> &'static str {
    match kind {
        Kind::Form | Kind::List => "title",
        Kind::Workflow | Kind::DocumentType => "name",
        Kind::Menu => "label",
    }
}
