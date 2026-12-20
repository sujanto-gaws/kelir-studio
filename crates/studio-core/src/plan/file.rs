//! The plan as JSON: `kelir-studio/plan@1` (System Design §8.5), described by
//! `schema/plan-1.json`. It names what would change and never carries a
//! request body, a token or a password.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::{Action, Blocked, Pin, Plan, Verb, ref_from_json};
use crate::canonical;
use crate::diff::Change;
use crate::envs::Environment;
use crate::error::{KsError, Result};
use crate::model::DefRef;
use crate::remote::KelirVersion;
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

impl Header {
    /// For a plan made now, by `cli`, a version of this program.
    pub fn now(
        app: &App,
        env: &Environment,
        kelir: &KelirVersion,
        account: String,
        cli: &'static str,
    ) -> Result<Header> {
        Ok(Header {
            created_at: now(),
            cli,
            plugin_id: app.plugin_id()?.to_string(),
            version: app.version().map(str::to_string),
            commit: commit(&app.root),
            env: env.clone(),
            kelir_version: kelir.version.to_string(),
            account,
            workspace_digest: workspace_digest(app)?,
        })
    }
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
    let dirty = !git(&[
        "--no-optional-locks",
        // A repository can name a program to run here.
        "-c",
        "core.fsmonitor=false",
        "status",
        "--porcelain",
        "--",
        ".",
    ])?
    .is_empty();
    Some((head, dirty))
}

/// One digest over every definition the manifest lists, in KARF R-31's listing
/// format, so a saved plan can be held against the files it was made from.
pub fn workspace_digest(app: &App) -> Result<String> {
    let mut lines = BTreeMap::new();
    for r in app.definitions()? {
        if let Some(body) = app.read_definition(&r)? {
            lines.insert(r.path(), super::digest(&body));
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
    if !a.desired_digest.is_empty() {
        out.insert("desiredDigest".into(), json!(a.desired_digest));
    }
    out.insert("detail".into(), json!(a.detail));
    out.insert("changes".into(), json!(a.changes));
    out.insert("after".into(), json!(a.after));
    if let Some(revision) = a.replaces {
        out.insert("replaces".into(), json!(revision));
    }
    if a.superseded {
        out.insert("superseded".into(), json!(true));
    }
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

/// A plan read back from a file.
#[derive(Debug)]
pub struct Saved {
    pub plan: Plan,
    pub env: String,
    created_at: DateTime<Utc>,
    plugin_id: String,
    base_url: String,
    tenant: Option<String>,
    workspace_digest: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlanFile {
    schema: String,
    created_at: String,
    app: AppPart,
    target: TargetPart,
    workspace_digest: String,
    phases: Phases,
    no_op: Vec<RefPart>,
    blocked: Vec<Blocked>,
    warnings: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppPart {
    plugin_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TargetPart {
    env: String,
    base_url: String,
    tenant: Option<String>,
}

#[derive(Deserialize)]
struct Phases {
    apply: Vec<ActionPart>,
    publish: Vec<ActionPart>,
}

#[derive(Deserialize)]
#[serde(transparent)]
struct RefPart(#[serde(deserialize_with = "ref_from_json")] DefRef);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActionPart {
    seq: usize,
    action: Verb,
    r#ref: RefPart,
    pin: Option<Pin>,
    #[serde(default)]
    desired_digest: String,
    detail: String,
    changes: Vec<Change>,
    after: Vec<usize>,
    replaces: Option<i64>,
    #[serde(default)]
    superseded: bool,
}

impl From<ActionPart> for Action {
    fn from(a: ActionPart) -> Action {
        Action {
            seq: a.seq,
            verb: a.action,
            r: a.r#ref.0,
            pin: a.pin,
            desired_digest: a.desired_digest,
            detail: a.detail,
            changes: a.changes,
            after: a.after,
            replaces: a.replaces,
            superseded: a.superseded,
        }
    }
}

impl Saved {
    pub fn parse(bytes: &[u8]) -> Result<Saved> {
        let bad = |why: String| {
            KsError::new("KS-USAGE-011", format!("not a saved plan: {why}"))
                .with_hint("save one with `kelir plan --out <file>`")
        };
        let f: PlanFile = serde_json::from_slice(bytes).map_err(|e| bad(e.to_string()))?;
        if f.schema != SCHEMA {
            return Err(bad(format!("its schema is `{}`, not `{SCHEMA}`", f.schema)));
        }
        let created_at = DateTime::parse_from_rfc3339(&f.created_at)
            .map_err(|e| bad(format!("`createdAt`: {e}")))?
            .to_utc();
        let actions = |of: Vec<ActionPart>| of.into_iter().map(Action::from).collect::<Vec<_>>();
        let plan = Plan {
            apply: actions(f.phases.apply),
            publish: actions(f.phases.publish),
            no_op: f.no_op.into_iter().map(|r| r.0).collect(),
            blocked: f.blocked,
            warnings: f.warnings,
        };
        // A pin's id becomes part of a route.
        for a in plan.actions() {
            if let Some(Pin::Versioned { id, .. } | Pin::InPlace { id, .. }) = &a.pin
                && !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            {
                return Err(bad(format!("`{id}` is not an id")));
            }
        }
        Ok(Saved {
            plan,
            env: f.target.env,
            created_at,
            plugin_id: f.app.plugin_id,
            base_url: f.target.base_url,
            tenant: f.target.tenant,
            workspace_digest: f.workspace_digest,
        })
    }

    /// System Design §8.5: the plan is for this environment and these files,
    /// and recent enough. Nothing is asked of the tenant.
    pub fn check(&self, app: &App, env: &Environment, max_age: Duration) -> Result<()> {
        let here = env.base_url.as_str().trim_end_matches('/');
        if self.env != env.name || self.base_url != here || self.tenant != env.tenant {
            let label = |env: &str, url: &str, tenant: &Option<String>| match tenant {
                Some(t) => format!("{env} ({url}, tenant {t})"),
                None => format!("{env} ({url})"),
            };
            return Err(KsError::new(
                "KS-EXEC-303",
                format!(
                    "the plan is for {}, and not for {}",
                    label(&self.env, &self.base_url, &self.tenant),
                    label(&env.name, here, &env.tenant)
                ),
            )
            .with_env(&env.name));
        }
        if self.plugin_id != app.plugin_id()? || self.workspace_digest != workspace_digest(app)? {
            return Err(KsError::new(
                "KS-EXEC-302",
                "the app's files are not the ones the plan was made from",
            )
            .with_hint("plan again, or check out the commit the plan names"));
        }
        let age = DateTime::<Utc>::from(SystemTime::now()) - self.created_at;
        if age.to_std().is_ok_and(|age| age > max_age) {
            return Err(KsError::new(
                "KS-EXEC-304",
                format!("the plan is {} old", duration(age.num_minutes())),
            )
            .with_hint("plan again, or pass a longer --max-plan-age"));
        }
        Ok(())
    }
}

fn duration(minutes: i64) -> String {
    match minutes {
        m if m < 120 => format!("{m} min"),
        m if m < 48 * 60 => format!("{} h", m / 60),
        m => format!("{} days", m / (24 * 60)),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A repository's configuration can name a program for `git status` to
    /// run, and an app's folder may be anybody's.
    #[test]
    fn reading_the_commit_runs_no_program_the_repository_names() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(root)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(root.join("a.json"), "{}").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "one"]);
        let marker = root.join("ran");
        let hook = root.join("hook.sh");
        std::fs::write(
            &hook,
            format!("#!/bin/sh\ntouch '{}'\nprintf '\\0'\n", marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        git(&["config", "core.fsmonitor", hook.to_str().unwrap()]);

        let (head, dirty) = commit(root).expect("a repository");
        assert_eq!(head.len(), 40);
        assert!(dirty, "hook.sh is not committed");
        assert!(!marker.exists(), "git ran the repository's program");
    }
}
