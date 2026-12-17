//! The plan as JSON: `kelir-studio/plan@1` (System Design §8.5), described by
//! `schema/plan-1.json`. It names what would change and never carries a
//! request body, a token or a password.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::SystemTime;

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::{Action, Plan, Verb};
use crate::canonical;
use crate::envs::Environment;
use crate::error::Result;
use crate::model::DefRef;
use crate::workspace::App;

pub const SCHEMA: &str = "kelir-studio/plan@1";

/// Where a plan came from and what it is for.
pub struct Header {
    pub created_at: String,
    pub cli: &'static str,
    pub plugin_id: String,
    pub version: Option<String>,
    /// The git commit of the app folder, and whether it has local changes.
    pub commit: Option<(String, bool)>,
    pub env: Environment,
    pub kelir_version: String,
    pub account: String,
    pub workspace_digest: String,
}

pub fn now() -> String {
    DateTime::<Utc>::from(SystemTime::now()).to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// The app folder's commit and whether it differs from it; `None` outside git.
pub fn commit(root: &Path) -> Option<(String, bool)> {
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let head = git(&["rev-parse", "HEAD"])?;
    let dirty = !git(&["status", "--porcelain", "--", "."])?.is_empty();
    Some((head, dirty))
}

/// One digest over every definition the manifest lists, in KARF R-31's listing
/// format, so a saved plan can be held against the files it was made from.
pub fn workspace_digest(app: &App) -> Result<String> {
    let mut lines = BTreeMap::new();
    for r in app.definitions()? {
        if let Some(body) = app.read_definition(&r)? {
            lines.insert(r.path(), super::digest(r.kind, &body));
        }
    }
    let listing: String = lines
        .iter()
        .map(|(path, digest)| format!("{}  {path}\n", digest.trim_start_matches("sha256:")))
        .collect();
    let hex: String = Sha256::digest(listing.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(format!("sha256:{hex}"))
}

fn ref_json(r: &DefRef) -> Value {
    json!({ "kind": r.kind.name(), "key": r.key })
}

fn action(a: &Action) -> Value {
    let mut out = Map::new();
    out.insert("seq".into(), json!(a.seq));
    out.insert("action".into(), json!(a.verb));
    out.insert("ref".into(), ref_json(&a.r));
    if let Some(pin) = &a.pin {
        out.insert("pin".into(), json!(pin));
    }
    out.insert("desiredDigest".into(), json!(a.desired_digest));
    out.insert("detail".into(), json!(a.detail));
    out.insert("changes".into(), json!(a.changes));
    out.insert("after".into(), json!(a.after));
    Value::Object(out)
}

pub fn to_json(plan: &Plan, h: &Header) -> Value {
    let actions = |of: &[Action]| of.iter().map(action).collect::<Vec<_>>();
    let mut summary: Map<String, Value> = Verb::ALL
        .into_iter()
        .map(|v| (v.name().to_string(), json!(plan.count(v))))
        .collect();
    summary.insert("no-op".into(), json!(plan.no_op.len()));
    summary.insert("blocked".into(), json!(plan.blocked.len()));
    let mut app = json!({ "pluginId": h.plugin_id });
    if let Some(version) = &h.version {
        app["version"] = json!(version);
    }
    if let Some((commit, dirty)) = &h.commit {
        app["commit"] = json!(commit);
        app["dirty"] = json!(dirty);
    }
    let mut target = json!({
        "env": h.env.name,
        "baseUrl": h.env.base_url.as_str().trim_end_matches('/'),
        "kelirVersion": h.kelir_version,
        "account": h.account,
    });
    if let Some(tenant) = &h.env.tenant {
        target["tenant"] = json!(tenant);
    }
    json!({
        "schema": SCHEMA,
        "createdAt": h.created_at,
        "cli": h.cli,
        "app": app,
        "target": target,
        "workspaceDigest": h.workspace_digest,
        "phases": { "apply": actions(&plan.apply), "publish": actions(&plan.publish) },
        "noOp": plan.no_op.iter().map(ref_json).collect::<Vec<_>>(),
        "blocked": plan.blocked,
        "warnings": plan.warnings,
        "summary": summary,
    })
}

pub fn to_bytes(plan: &Plan, h: &Header) -> Vec<u8> {
    canonical::to_bytes(None, &to_json(plan, h))
}
