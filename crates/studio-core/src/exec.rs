//! `kelir apply`: runs a plan's apply phase (System Design §9.1).
//!
//! It writes drafts of forms and workflows and nothing else (ADR-0007), one at
//! a time. Before each write it reads the key's revisions again and stops if
//! they are not what the plan was made from. It stops at the first failure.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use crate::error::{KsError, Result};
use crate::index::{RemoteIndex, Row};
use crate::kelir_rules::pointer_of;
use crate::model::DefRef;
use crate::normalise;
use crate::plan::{self, Action, Pin, Plan, Verb};
use crate::remote::Client;
use crate::workspace::App;

/// A draft this run stored.
#[derive(Clone, Debug, PartialEq)]
pub struct Done {
    pub seq: usize,
    pub verb: Verb,
    pub r: DefRef,
    pub id: String,
    pub revision: i64,
}

/// FR-APPLY-005.
#[derive(Debug, Default)]
pub struct Report {
    pub done: Vec<Done>,
    pub failed: Option<(Action, KsError)>,
    pub not_started: Vec<Action>,
    /// Stopped by the user between two writes.
    pub interrupted: bool,
    pub warnings: Vec<String>,
}

impl Report {
    /// `kelir-studio/apply-report@1` (System Design §9.4).
    pub fn to_json(&self, env: &str) -> Value {
        let named = |seq: usize, verb: Verb, r: &DefRef| json!({ "seq": seq, "action": verb, "ref": { "kind": r.kind.name(), "key": r.key } });
        let done: Vec<Value> = self
            .done
            .iter()
            .map(|d| {
                let mut v = named(d.seq, d.verb, &d.r);
                v["id"] = json!(d.id);
                v["revision"] = json!(d.revision);
                v
            })
            .collect();
        let failed = self.failed.as_ref().map(|(a, e)| {
            let mut v = named(a.seq, a.verb, &a.r);
            v["error"] = e.to_json();
            v
        });
        json!({
            "schema": "kelir-studio/apply-report@1",
            "phase": "apply",
            "env": env,
            "done": done,
            "failed": failed,
            "notStarted": self.not_started.iter().map(|a| named(a.seq, a.verb, &a.r)).collect::<Vec<_>>(),
            "interrupted": self.interrupted,
            "warnings": self.warnings,
        })
    }
}

/// Stages every action of the apply phase. An error here means nothing was written; a failure
/// after the first write is in the report.
pub async fn apply(
    client: &Client,
    app: &App,
    plan: &Plan,
    stop: &AtomicBool,
    mut on_done: impl FnMut(&Done),
) -> Result<Report> {
    let actions = &plan.apply;
    // Every body is read before the first write, so a file edited meanwhile
    // (while the question was on screen, say) stops the run whole.
    let mut bodies = Vec::with_capacity(actions.len());
    for a in actions {
        bodies.push(body_of(app, a)?);
    }
    let commit = plan::file::commit(&app.root).map(|(commit, _)| commit);
    let mut report = Report::default();
    for (i, (a, body)) in actions.iter().zip(&bodies).enumerate() {
        if stop.load(Ordering::SeqCst) {
            report.interrupted = true;
            report.not_started = actions[i..].to_vec();
            break;
        }
        match write(client, a, body).await {
            Ok((done, stored)) => {
                if let Some(digest) = &stored {
                    if *digest != a.desired_digest {
                        report.warnings.push(format!(
                            "{}: Kelir stored something other than the file; `kelir plan` shows what",
                            a.r
                        ));
                    }
                    // After each write, so that a run cut short still knows
                    // which drafts are its own.
                    remember(app, client, &a.r, digest, commit.as_deref(), &mut report);
                }
                on_done(&done);
                report.done.push(done);
            }
            Err(e) => {
                report.failed = Some((a.clone(), e));
                report.not_started = actions[i + 1..].to_vec();
                break;
            }
        }
    }
    // A draft that already equals its file is this workspace's too: the run
    // that wrote it may have been cut off before it could say so.
    for a in &plan.publish {
        if a.verb == Verb::GoLive && a.pin.is_some() {
            let digest = &a.desired_digest;
            remember(app, client, &a.r, digest, commit.as_deref(), &mut report);
        }
    }
    Ok(report)
}

fn body_of(app: &App, a: &Action) -> Result<Value> {
    let drafts = matches!(a.verb, Verb::Create | Verb::Revise | Verb::UpdateDraft);
    if !a.r.kind.is_versioned() || !drafts {
        return Err(KsError::new(
            "KS-EXEC-307",
            format!(
                "`{}` of {} is not a draft, and apply writes only drafts",
                a.verb.name(),
                a.r
            ),
        ));
    }
    match app.read_definition(&a.r)? {
        Some(body) if plan::digest(&body) == a.desired_digest => Ok(body),
        _ => Err(KsError::new(
            "KS-EXEC-302",
            format!("{} is not what it was when the plan was made", a.r.path()),
        )
        .with_file(a.r.path())
        .with_hint("nothing was written; plan again")),
    }
}

/// One draft: read again, compare with the pin, write. Answers the digest of
/// what Kelir says it stored.
async fn write(client: &Client, a: &Action, body: &Value) -> Result<(Done, Option<String>)> {
    let index = RemoteIndex::load_key(client, &a.r).await?;
    matches_pin(a, &index)?;
    let route = a.r.kind.route();
    let request = normalise::to_request(a.r.kind, body, a.verb == Verb::Create);
    let (path, put) = match &a.pin {
        Some(Pin::Versioned { id, .. }) if a.verb == Verb::UpdateDraft => {
            (format!("{route}/{id}"), true)
        }
        Some(Pin::Versioned { id, .. }) => (format!("{route}/{id}/revisions"), false),
        _ => (route.to_string(), false),
    };
    let row = client
        .write(&path, &request, put)
        .await
        .map_err(|e| refusal(a, body, e))?;
    let done = Done {
        seq: a.seq,
        verb: a.verb,
        r: a.r.clone(),
        id: row
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        revision: a
            .r
            .kind
            .revision_field()
            .and_then(|f| row.get(f)?.as_i64())
            .unwrap_or_default(),
    };
    let stored = normalise::to_file(&a.r, &row, None, &index)
        .ok()
        .map(|n| plan::digest(&n.body));
    Ok((done, stored))
}

/// System Design §8.3: the row the planner would pin now is the one it pinned.
fn matches_pin(a: &Action, index: &RemoteIndex) -> Result<()> {
    let draft = index.draft_after_live(&a.r);
    let now: Option<&Row> = match a.verb {
        Verb::UpdateDraft => draft,
        // A draft made since would be passed over by a new revision.
        _ => draft
            .or_else(|| index.latest_live(&a.r))
            .or_else(|| index.latest(&a.r)),
    };
    let same = match (&a.pin, now) {
        (Some(Pin::Absent), None) => true,
        (
            Some(Pin::Versioned {
                id,
                revision,
                status,
                updated_at,
            }),
            Some(row),
        ) => {
            row.id == *id
                && row.revision == Some(*revision)
                && row.status.as_deref() == Some(status)
                && row.summary.get("updatedAt").and_then(Value::as_str) == Some(updated_at)
        }
        _ => false,
    };
    if same {
        return Ok(());
    }
    let planned = match &a.pin {
        Some(Pin::Versioned {
            revision, status, ..
        }) => format!("{} {status}", a.r.kind.revision_label(*revision)),
        _ => "nothing".into(),
    };
    let found = now.map_or("nothing".into(), Row::label);
    let found = if found == planned {
        format!("{found}, edited since")
    } else {
        found
    };
    Err(KsError::new(
        "KS-EXEC-301",
        format!(
            "{} changed in the tenant: the plan read {planned}, and there is now {found}",
            a.r
        ),
    )
    .with_hint("plan again to see what it would do now"))
}

/// A refused write, placed in the file it came from.
fn refusal(a: &Action, body: &Value, e: KsError) -> KsError {
    if e.code.starts_with("KS-NET-") {
        return e.with_hint(
            "Kelir may have stored this draft all the same; the next plan shows whether it did",
        );
    }
    if e.code == "KS-REMOTE-409" && a.verb == Verb::Create {
        let kelir = e.kelir.clone().unwrap_or_default();
        return KsError::new("KS-EXEC-306", format!("the key of {} is retired", a.r))
            .with_file(a.r.path())
            .with_kelir(kelir)
            .with_hint("every revision of it was deleted, and Kelir does not reuse a key");
    }
    let Some(mut kelir) = e.kelir.clone() else {
        return e.with_file(a.r.path());
    };
    let details = kelir.get_mut("details").and_then(Value::as_array_mut);
    for d in details.into_iter().flatten() {
        let path = d.get("path").and_then(Value::as_str);
        if let Some((path, body)) = path.zip(body.as_object()) {
            d["pointer"] = json!(pointer_of(body, path));
        }
    }
    e.with_file(a.r.path()).with_kelir(kelir)
}

/// Records a draft as this workspace's own (System Design §8.4). A hint: the
/// planner does without it, more cautiously, so failing to write it is a
/// warning.
fn remember(
    app: &App,
    client: &Client,
    r: &DefRef,
    digest: &str,
    commit: Option<&str>,
    report: &mut Report,
) {
    let env = client.env_name();
    let mut digests: BTreeMap<String, String> = plan::last_apply(app, env)
        .into_iter()
        .map(|(r, d)| (r.to_string(), d))
        .collect();
    digests.insert(r.to_string(), digest.to_string());
    let mut hint = json!({ "digests": digests });
    if let Some(commit) = commit {
        hint["commit"] = json!(commit);
    }
    if let Err(e) = app.write_local(&format!("last-apply.{env}.json"), &hint) {
        report.warnings.push(format!(
            "{r}: not recorded as this workspace's draft: {}",
            e.message
        ));
    }
}
