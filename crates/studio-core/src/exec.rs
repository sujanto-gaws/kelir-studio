//! `kelir apply`, `kelir publish` and `kelir deprecate`: run one phase of a
//! plan (System Design §9.1, §9.2).
//!
//! Apply writes drafts of forms and workflows and nothing else (ADR-0007);
//! publish makes everything live, in dependency order. Both write one thing at
//! a time. Before each write they read the definition again and stop if it is
//! not what the plan was made from. They stop at the first failure.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use crate::error::{KsError, Result};
use crate::index::{RemoteIndex, Row};
use crate::kelir_rules::pointer_of;
use crate::model::{DefRef, Kind};
use crate::normalise;
use crate::plan::{self, Action, Held, Pin, Plan, Verb};
use crate::remote::Client;
use crate::workspace::App;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Drafts, which users do not see.
    Apply,
    /// What users see.
    Publish,
    /// A publish phase of deprecations alone.
    Deprecate,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Apply => "apply",
            Phase::Publish => "publish",
            Phase::Deprecate => "deprecate",
        }
    }

    pub fn actions(self, plan: &Plan) -> &[Action] {
        match self {
            Phase::Apply => &plan.apply,
            Phase::Publish | Phase::Deprecate => &plan.publish,
        }
    }

    /// Whether an action belongs here. Only an edited plan file holds another.
    fn allows(self, a: &Action) -> bool {
        use Verb::*;
        match (self, a.r.kind) {
            (Phase::Apply, k) => {
                k.is_versioned() && matches!(a.verb, Create | Revise | UpdateDraft)
            }
            (Phase::Deprecate, _) => a.verb == Deprecate,
            (Phase::Publish, _) if a.verb == Deprecate => true,
            (Phase::Publish, k) if k.is_versioned() => a.verb == GoLive,
            (Phase::Publish, Kind::DocumentType) => {
                matches!(a.verb, Create | Update | Rebind | Numbering)
            }
            (Phase::Publish, _) => matches!(a.verb, Create | Update),
        }
    }
}

/// A write this run stored.
#[derive(Clone, Debug, PartialEq)]
pub struct Done {
    pub seq: usize,
    pub verb: Verb,
    pub r: DefRef,
    pub id: String,
    /// `None` for a kind without revisions.
    pub revision: Option<i64>,
}

/// FR-APPLY-005.
#[derive(Debug)]
pub struct Report {
    pub phase: Phase,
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
                if let Some(revision) = d.revision {
                    v["revision"] = json!(revision);
                }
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
            "phase": self.phase.name(),
            "env": env,
            "done": done,
            "failed": failed,
            "notStarted": self.not_started.iter().map(|a| named(a.seq, a.verb, &a.r)).collect::<Vec<_>>(),
            "interrupted": self.interrupted,
            "warnings": self.warnings,
        })
    }
}

/// Runs every action of one phase. An error here means nothing was written; a
/// failure after the first write is in the report.
pub async fn run(
    client: &Client,
    app: &App,
    plan: &Plan,
    phase: Phase,
    stop: &AtomicBool,
    mut on_done: impl FnMut(&Done),
) -> Result<Report> {
    let actions = phase.actions(plan);
    // Every body is read before the first write, so a file edited meanwhile
    // (while the question was on screen, say) stops the run whole.
    let mut bodies = Vec::with_capacity(actions.len());
    for a in actions {
        bodies.push(body_of(app, a, phase)?);
    }
    let commit = plan::file::commit(&app.root).map(|(commit, _)| commit);
    let mut report = Report {
        phase,
        done: Vec::new(),
        failed: None,
        not_started: Vec::new(),
        interrupted: false,
        warnings: Vec::new(),
    };
    let mut written = Written::new();
    for (i, (a, body)) in actions.iter().zip(&bodies).enumerate() {
        if stop.load(Ordering::SeqCst) {
            report.interrupted = true;
            report.not_started = actions[i..].to_vec();
            break;
        }
        let stored = if phase == Phase::Apply {
            draft(client, a, body).await
        } else if a.verb == Verb::GoLive {
            go_live(client, a, body).await
        } else if a.verb == Verb::Deprecate {
            deprecate(client, a, &written).await
        } else {
            in_place(client, a, body, &mut written).await
        };
        match stored {
            Ok(stored) => {
                if !stored.as_planned {
                    report.warnings.push(format!(
                        "{}: Kelir stored something other than the file; `kelir plan` shows what",
                        a.r
                    ));
                }
                if let (Phase::Apply, Some(digest)) = (phase, &stored.digest) {
                    // After each write, so that a run cut short still knows
                    // which drafts are its own.
                    remember(app, client, &a.r, digest, commit.as_deref(), &mut report);
                }
                let done = Done {
                    seq: a.seq,
                    verb: a.verb,
                    r: a.r.clone(),
                    id: stored.id,
                    revision: stored.revision,
                };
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
    if phase == Phase::Apply {
        // A draft that already equals its file is this workspace's too: the run
        // that wrote it may have been cut off before it could say so.
        for a in &plan.publish {
            if a.verb == Verb::GoLive && a.pin.is_some() {
                let digest = &a.desired_digest;
                remember(app, client, &a.r, digest, commit.as_deref(), &mut report);
            }
        }
    }
    Ok(report)
}

/// `updatedAt` of the in-place rows this run wrote: they no longer match their
/// pins, and are still as planned.
type Written = BTreeMap<DefRef, String>;

/// What Kelir answered to a write.
struct Stored {
    id: String,
    revision: Option<i64>,
    /// Of the answer as a file, where it can be one.
    digest: Option<String>,
    as_planned: bool,
}

impl Stored {
    fn from(a: &Action, row: &Value, index: &RemoteIndex) -> Stored {
        let digest = normalise::to_file(&a.r, row, None, index)
            .ok()
            .map(|n| plan::digest(&n.body));
        Stored {
            id: text(row, "id").unwrap_or_default(),
            revision: a.r.kind.revision_field().and_then(|f| row.get(f)?.as_i64()),
            as_planned: digest.as_ref().is_none_or(|d| *d == a.desired_digest),
            digest,
        }
    }
}

fn text(v: &Value, name: &str) -> Option<String> {
    v.get(name).and_then(Value::as_str).map(str::to_string)
}

fn body_of(app: &App, a: &Action, phase: Phase) -> Result<Value> {
    if !phase.allows(a) {
        return Err(KsError::new(
            "KS-EXEC-307",
            format!(
                "`{}` of {} does not belong to the {} phase{}",
                a.verb.name(),
                a.r,
                phase.name(),
                match phase {
                    Phase::Apply => ", which writes only drafts",
                    _ => "",
                }
            ),
        ));
    }
    if a.verb == Verb::Deprecate {
        return Ok(Value::Null);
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

/// One draft: read again, compare with the pin, write.
async fn draft(client: &Client, a: &Action, body: &Value) -> Result<Stored> {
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
    Ok(Stored::from(a, &row, &index))
}

/// One draft goes live: the pinned one, or, where the plan came before the
/// draft, the newest, if it is what the file says.
async fn go_live(client: &Client, a: &Action, body: &Value) -> Result<Stored> {
    let index = RemoteIndex::load_key(client, &a.r).await?;
    let route = a.r.kind.route();
    let live = index.latest_live(&a.r);
    if live.and_then(|l| l.revision) != a.replaces {
        let planned = a.replaces.map_or("nothing live".into(), |r| {
            format!("{} live", a.r.kind.revision_label(r))
        });
        let found = live.map_or("nothing".into(), Row::label);
        return Err(stale(&a.r, &planned, &found));
    }
    let id = if a.pin.is_some() {
        matches_pin(a, &index)?;
        index.draft_after_live(&a.r).map(|row| row.id.clone())
    } else {
        None
    };
    let id = match id {
        Some(id) => id,
        None => {
            let Some(row) = index.draft_after_live(&a.r) else {
                return Err(KsError::new(
                    "KS-EXEC-305",
                    format!("{} has no draft to put live", a.r),
                )
                .with_hint("run `kelir apply` first, with the same plan"));
            };
            let full = client.get(&format!("{route}/{}", row.id)).await?;
            let held = normalise::to_file(&a.r, &full, None, &index)?.body;
            if plan::digest(&held) != a.desired_digest {
                return Err(stale(
                    &a.r,
                    "the file as a draft",
                    &format!("{}, which differs from it", row.label()),
                ));
            }
            row.id.clone()
        }
    };
    let verb = match a.r.kind {
        Kind::Form => "publish",
        _ => "publication",
    };
    let row = client
        .write(&format!("{route}/{id}/{verb}"), &json!({}), false)
        .await
        .map_err(|e| refusal(a, body, e))?;
    Ok(Stored::from(a, &row, &index))
}

/// One list, document type or menu, or a document type's numbering rule.
async fn in_place(
    client: &Client,
    a: &Action,
    body: &Value,
    written: &mut Written,
) -> Result<Stored> {
    let kind = a.r.kind;
    // The ids its references have now, as well as the row itself.
    let kinds: &[Kind] = match kind {
        Kind::DocumentType => &[Kind::DocumentType, Kind::Form, Kind::Workflow, Kind::List],
        Kind::List => &[Kind::List],
        _ => &[Kind::Menu],
    };
    let index = RemoteIndex::load_kinds(client, kinds).await?;
    let row = index.latest(&a.r);
    check_in_place(client, a, &index, row, written.get(&a.r)).await?;

    let route = kind.route();
    let at = row.map(|row| format!("{route}/{}", row.id));
    if a.verb == Verb::Numbering {
        let Some(at) = at else {
            return Err(stale(&a.r, "it", "nothing"));
        };
        let path = format!("{at}/numbering-rule");
        match body.get("numberingRule") {
            Some(rule) => client.write(&path, rule, true).await.map(drop),
            None => client.delete(&path).await,
        }
        .map_err(|e| refusal(a, body, e))?;
        return Ok(Stored {
            id: row.map(|row| row.id.clone()).unwrap_or_default(),
            revision: None,
            digest: None,
            as_planned: true,
        });
    }

    let id_of = |target: Kind, key: &str| {
        let target = DefRef::new(target, key);
        index
            .latest_live(&target)
            .map(|row| row.id.clone())
            .ok_or_else(|| {
                KsError::new(
                    "KS-EXEC-301",
                    format!("{target}, which {} names, is not live in the tenant", a.r),
                )
                .with_hint("plan again to see what it would do now")
            })
    };
    let mut request = normalise::in_place_request(kind, body, at.is_none(), id_of)?;
    if let Some(Pin::InPlace {
        workflows: Some(read),
        ..
    }) = &a.pin
    {
        // Kelir compares and sets: bindings someone changed since are refused.
        request["expectedWorkflows"] = read.clone();
    }
    let answer = client
        .write(at.as_deref().unwrap_or(route), &request, at.is_some())
        .await
        .map_err(|e| refusal(a, body, e))?;
    if let Some(at) = text(&answer, "updatedAt") {
        written.insert(a.r.clone(), at);
    }
    let mut stored = Stored::from(a, &answer, &index);
    stored.as_planned = normalise::to_file(&a.r, &answer, None, &index).is_ok_and(|n| {
        plan::digest(&normalise::as_in(kind, &n.body, body))
            == plan::digest(&plan::without_numbering(body))
    });
    Ok(stored)
}

/// One live revision, list, document type or menu goes out of use, if nothing
/// in use names it.
async fn deprecate(client: &Client, a: &Action, written: &Written) -> Result<Stored> {
    let kind = a.r.kind;
    let index = RemoteIndex::load(client).await?;
    let pinned = match &a.pin {
        Some(Pin::Versioned { id, .. } | Pin::InPlace { id, .. }) => id,
        _ => return Err(stale(&a.r, "nothing", "nothing")),
    };
    if !matches!(kind, Kind::DocumentType | Kind::Menu) {
        let uses = plan::retire::uses(client, &index).await?;
        if let Some(by) = uses.iter().find(|u| u.in_service && u.ids.contains(pinned)) {
            return Err(KsError::new(
                "KS-EXEC-301",
                format!("{} now names {}, so it stays", by.by, a.r),
            )
            .with_hint("plan again to see what it would do now"));
        }
    }
    let route = kind.route();
    let (path, request, put) = if kind.is_versioned() {
        let row = index.rows(&a.r).iter().find(|row| row.id == *pinned);
        if row.map(plan::retire::pin_of_row).as_ref() != a.pin.as_ref() {
            let found = row.map_or("nothing".into(), Row::label);
            return Err(stale(&a.r, "it live", &found));
        }
        if a.superseded && index.latest_live(&a.r).map(|row| &row.id) == Some(pinned) {
            return Err(stale(&a.r, "a newer live revision", "none"));
        }
        let verb = match kind {
            Kind::Form => "deprecate",
            _ => "deprecation",
        };
        (format!("{route}/{pinned}/{verb}"), json!({}), false)
    } else {
        let row = index.latest(&a.r);
        check_in_place(client, a, &index, row, written.get(&a.r)).await?;
        let request = match kind {
            Kind::Menu => json!({ "isEnabled": false }),
            _ => json!({ "status": "DEPRECATED" }),
        };
        (format!("{route}/{pinned}"), request, true)
    };
    let row = client
        .write(&path, &request, put)
        .await
        .map_err(|e| refusal(a, &Value::Null, e))?;
    Ok(Stored {
        digest: None,
        as_planned: true,
        ..Stored::from(a, &row, &index)
    })
}

/// The row is the one the plan read, or the one this run wrote.
async fn check_in_place(
    client: &Client,
    a: &Action,
    index: &RemoteIndex,
    row: Option<&Row>,
    ours: Option<&String>,
) -> Result<()> {
    let planned = match &a.pin {
        Some(Pin::InPlace { updated_at, .. }) => format!("it as of {updated_at}"),
        _ => "nothing".into(),
    };
    let Some(row) = row else {
        return match (&a.pin, ours) {
            (Some(Pin::Absent), None) => Ok(()),
            _ => Err(stale(&a.r, &planned, "nothing")),
        };
    };
    if let Some(ours) = ours {
        return if text(&row.summary, "updatedAt").as_ref() == Some(ours) {
            Ok(())
        } else {
            Err(stale(&a.r, "what this run wrote", "a later edit"))
        };
    }
    let Some(Pin::InPlace {
        id,
        updated_at,
        digest,
        ..
    }) = &a.pin
    else {
        return Err(stale(&a.r, &planned, "one"));
    };
    match plan::read_in_place(client, index, &a.r, row).await? {
        Held::InPlace {
            id: now,
            updated_at: at,
            body,
            ..
        } if now == *id && at == *updated_at && plan::digest(&body) == *digest => Ok(()),
        _ => Err(stale(&a.r, &planned, "a later edit")),
    }
}

fn stale(r: &DefRef, planned: &str, found: &str) -> KsError {
    KsError::new(
        "KS-EXEC-301",
        format!("{r} changed in the tenant: the plan read {planned}, and there is now {found}"),
    )
    .with_hint("plan again to see what it would do now")
}

/// System Design §8.3: the row the planner would pin now is the one it pinned.
fn matches_pin(a: &Action, index: &RemoteIndex) -> Result<()> {
    let draft = index.draft_after_live(&a.r);
    let now: Option<&Row> = match a.verb {
        Verb::UpdateDraft | Verb::GoLive => draft,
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
    Err(stale(&a.r, &planned, &found))
}

/// A refused write, placed in the file it came from.
fn refusal(a: &Action, body: &Value, e: KsError) -> KsError {
    if e.code.starts_with("KS-NET-") {
        return e.with_hint(
            "Kelir may have stored this write all the same; the next plan shows whether it did",
        );
    }
    let versioned = a.r.kind.is_versioned();
    if e.code == "KS-REMOTE-409" {
        let kelir = e.kelir.clone().unwrap_or_default();
        if versioned && a.verb == Verb::Create {
            return KsError::new("KS-EXEC-306", format!("the key of {} is retired", a.r))
                .with_file(a.r.path())
                .with_kelir(kelir)
                .with_hint("every revision of it was deleted, and Kelir does not reuse a key");
        }
        if a.verb == Verb::GoLive {
            return stale(&a.r, "a draft", "one that is live already").with_kelir(kelir);
        }
        if a.verb == Verb::Deprecate {
            return stale(&a.r, "it live", "one that is not").with_kelir(kelir);
        }
        if kelir.get("code").and_then(Value::as_str) == Some("DOCUMENT_TYPE_WORKFLOWS_CHANGED") {
            return stale(&a.r, "its workflows", "other ones").with_kelir(kelir);
        }
        return e
            .with_file(a.r.path())
            .with_hint("the tenant holds this key already, perhaps in other capitals");
    }
    let Some(mut kelir) = e.kelir.clone() else {
        return e.with_file(a.r.path());
    };
    let mut pinned_forms = false;
    let details = kelir.get_mut("details").and_then(Value::as_array_mut);
    for d in details.into_iter().flatten() {
        pinned_forms |= d["code"] == "DOCUMENTS_WITHOUT_A_PINNED_FORM";
        let path = d.get("path").and_then(Value::as_str);
        if let Some((path, body)) = path.zip(body.as_object()) {
            // The file names by key what Kelir names by id.
            let mut path = path.to_string();
            if !versioned {
                for (id, key) in [
                    ("formId", "formKey"),
                    ("listId", "listKey"),
                    ("workflowDefinitionId", "workflowKey"),
                    ("parentMenuId", "parentMenuKey"),
                ] {
                    path = path.replace(id, key);
                }
                if a.verb == Verb::Numbering {
                    path = format!("numberingRule.{path}");
                }
            }
            d["pointer"] = json!(pointer_of(body, &path));
        }
    }
    let e = e.with_file(a.r.path()).with_kelir(kelir);
    if pinned_forms {
        return e.with_hint(
            "some documents of this type pinned no form revision, and Kelir would show them under the new one",
        );
    }
    e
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
