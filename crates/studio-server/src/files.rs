//! The app's definition files as the API shows them.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;

use axum::http::StatusCode;
use serde_json::{Value, json};
use studio_core::git::{self, Change};
use studio_core::model::{DefRef, Kind, is_portable_key};
use studio_core::workspace::{self, App};
use studio_core::{KsError, canonical};

use crate::Studio;
use crate::api::{Answer, Refusal};

/// S6: a definition's path, when `key` can be a file name and neither the
/// folder nor the file is a link out of the app.
fn confined(studio: &Studio, r: &DefRef) -> Answer<std::path::PathBuf> {
    let refuse = |why: String| {
        Refusal(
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
    body: Result<Value, (String, KsError)>,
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
    let body = match serde_json::from_slice::<Value>(&bytes) {
        Ok(body @ Value::Object(_)) => Ok(body),
        Ok(_) => Err("a definition file must hold a JSON object".to_string()),
        Err(e) => Err(format!("not JSON: {e}")),
    };
    Ok(Some(Read {
        digest: canonical::digest(&bytes),
        body: body.map_err(|why| {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            (text, KsError::new("KS-WSP-010", why).with_file(r.path()))
        }),
    }))
}

/// `GET /definitions/{kind}/{key}`. A file that is not JSON comes as `text`,
/// so it can be shown and mended.
pub fn definition(studio: &Studio, r: &DefRef) -> Answer<Value> {
    let Some(read) = read(studio, r)? else {
        return Err(Refusal(
            StatusCode::NOT_FOUND,
            KsError::new("KS-SRV-702", format!("there is no {r}")).with_file(r.path()),
        ));
    };
    let mut out = json!({ "kind": r.kind.name(), "key": key(r, &read), "path": r.path(),
                          "digest": read.digest });
    match read.body {
        Ok(body) => out["body"] = body,
        Err((text, e)) => {
            out["body"] = Value::Null;
            out["text"] = json!(text);
            out["error"] = e.to_json();
        }
    }
    Ok(out)
}

/// The key as the file spells it: its name is lower-cased (KARF R-3).
fn key(r: &DefRef, read: &Read) -> String {
    read.body
        .as_ref()
        .ok()
        .and_then(|b| b[r.kind.key_field()].as_str())
        .filter(|k| k.eq_ignore_ascii_case(&r.key))
        .unwrap_or(&r.key)
        .to_string()
}

/// `GET /definitions`: every definition file, and every one the manifest lists
/// that has none. One that cannot be read says so, and the rest still show.
pub fn definitions(studio: &Studio) -> Value {
    let listed = App::open(&studio.root)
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

fn stems(studio: &Studio, kind: Kind) -> BTreeSet<String> {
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
            out["key"] = json!(key(r, &read));
            out["digest"] = json!(read.digest);
            if let Some(changes) = changes {
                out["gitStatus"] = json!(changes.get(&r.path()).map_or("clean", |c| c.name()));
            }
            match read.body {
                Ok(body) => {
                    out["title"] = body[title_field(r.kind)].clone();
                    None
                }
                Err((_, e)) => Some(e),
            }
        }
        Ok(None) => Some(
            KsError::new(
                "KS-WSP-007",
                "plugin.json lists it, and there is no such file",
            )
            .with_file(r.path()),
        ),
        Err(Refusal(_, e)) => Some(e),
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
