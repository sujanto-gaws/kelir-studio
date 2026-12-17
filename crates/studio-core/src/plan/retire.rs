//! What a plan takes out of use: definitions the manifest no longer lists,
//! workflow revisions a newer one superseded, or one definition by name
//! (SRS FR-APPLY-009). Never without being asked.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use futures::{StreamExt, TryStreamExt, stream};
use serde_json::{Map, Value};

use super::{
    Action, Blocked, Facts, Held, Owner, PARALLEL_READS, Pin, Plan, Verb, digest, read_in_place,
    text,
};
use crate::error::{KsError, Result};
use crate::index::{RemoteIndex, Row};
use crate::model::{DefRef, Kind};
use crate::remote::Client;
use crate::workspace::App;

/// What to look for.
#[derive(Debug, Default)]
pub struct Ask {
    /// What earlier manifests listed and this one does not ([`removed`]).
    pub removed: BTreeSet<DefRef>,
    /// Deprecate those; otherwise the plan only says they are still live.
    pub deprecate_removed: bool,
    /// In-scope workflows whose older live revisions go.
    pub superseded: BTreeSet<DefRef>,
    /// One definition, by name. What keeps it from going blocks the plan.
    pub named: Option<DefRef>,
}

/// What the tenant says about them.
#[derive(Debug, Default)]
pub struct Retire {
    named: bool,
    targets: Vec<Target>,
    /// Live revisions of the workflows in [`Ask::superseded`], oldest first.
    superseded: BTreeMap<DefRef, Vec<Pin>>,
    uses: Vec<Use>,
    /// Whether this Kelir can deprecate a form (System Design §6.6).
    forms: bool,
    still_live: Vec<DefRef>,
}

#[derive(Debug)]
struct Target {
    r: DefRef,
    /// The live revisions, oldest first: while any is live the key is, and the
    /// newest must be the last to go.
    pins: Result<Vec<Pin>>,
    /// Always true of a kind without revisions, which records no author.
    published_by_owner: bool,
}

/// The rows a document type or menu names.
#[derive(Debug)]
pub(crate) struct Use {
    pub by: DefRef,
    pub ids: BTreeSet<String>,
    /// Whether it is still offered to users. A deprecated document type is not,
    /// and its documents that are not submitted yet still need its workflow:
    /// Kelir looks that up when they are.
    pub in_service: bool,
}

pub(crate) fn pin_of_row(row: &Row) -> Pin {
    Pin::Versioned {
        id: row.id.clone(),
        revision: row.revision.unwrap_or_default(),
        status: row.status.clone().unwrap_or_default(),
        updated_at: text(&row.summary, "updatedAt").unwrap_or_default(),
    }
}

fn id_of(pin: &Pin) -> Option<&str> {
    match pin {
        Pin::Versioned { id, .. } | Pin::InPlace { id, .. } => Some(id),
        Pin::Absent => None,
    }
}

fn live_rows<'a>(index: &'a RemoteIndex, r: &DefRef) -> Vec<&'a Row> {
    let mut rows: Vec<&Row> = index.rows(r).iter().filter(|row| row.is_live()).collect();
    rows.reverse();
    rows
}

/// Whether users still get it: a live revision, or an in-place row in use.
pub fn in_service(index: &RemoteIndex, r: &DefRef) -> bool {
    match (r.kind, index.latest_live(r)) {
        (_, None) => false,
        (Kind::Menu, Some(row)) => row.summary["isEnabled"] != Value::Bool(false),
        (_, Some(row)) => row.status.as_deref() != Some("DEPRECATED"),
    }
}

/// What names what: each document type, and each enabled menu entry that opens
/// a list.
pub(crate) async fn uses(client: &Client, index: &RemoteIndex) -> Result<Vec<Use>> {
    let rows: Vec<(DefRef, String)> = index
        .refs(Kind::DocumentType)
        .filter_map(|r| Some((r.clone(), index.latest(r)?.id.clone())))
        .collect();
    let mut uses: Vec<Use> = stream::iter(rows)
        .map(|(by, id)| async move {
            let row = client
                .get(&format!("{}/{id}", Kind::DocumentType.route()))
                .await?;
            let bindings = row["workflows"].as_array().into_iter().flatten();
            let ids = bindings
                .filter_map(|b| text(b, "workflowDefinitionId"))
                .chain(text(&row, "formId"))
                .chain(text(&row, "listId"))
                .collect();
            let in_service = in_service(index, &by);
            Ok::<_, KsError>(Use {
                by,
                ids,
                in_service,
            })
        })
        .buffered(PARALLEL_READS)
        .try_collect()
        .await?;
    for by in index.refs(Kind::Menu).filter(|r| in_service(index, r)) {
        let list = index
            .latest(by)
            .and_then(|row| row.summary["routePath"].as_str()?.strip_prefix("/lists/"))
            .and_then(|key| index.latest(&DefRef::new(Kind::List, key)));
        if let Some(list) = list {
            uses.push(Use {
                by: by.clone(),
                ids: [list.id.clone()].into(),
                in_service: true,
            });
        }
    }
    Ok(uses)
}

impl Retire {
    pub async fn read(
        client: &Client,
        index: &RemoteIndex,
        owner: &Owner,
        ask: &Ask,
    ) -> Result<Retire> {
        let mut out = Retire {
            named: ask.named.is_some(),
            ..Retire::default()
        };
        let mut wanted: Vec<&DefRef> = ask.named.iter().collect();
        for r in ask.removed.iter().filter(|r| in_service(index, r)) {
            if ask.deprecate_removed {
                wanted.push(r);
            } else {
                out.still_live.push(r.clone());
            }
        }
        for r in wanted {
            out.targets.push(target(client, index, owner, r).await?);
        }
        for r in &ask.superseded {
            let pins: Vec<Pin> = live_rows(index, r).into_iter().map(pin_of_row).collect();
            out.superseded.insert(r.clone(), pins);
        }
        let kinds = |k: Kind| out.targets.iter().any(|t| t.r.kind == k);
        if kinds(Kind::Form) {
            let document = client.open_api().await?;
            let route = format!("/api/v1{}/{{id}}/deprecate", Kind::Form.route());
            out.forms = document["paths"][route].get("post").is_some();
        }
        let named = kinds(Kind::Form) || kinds(Kind::Workflow) || kinds(Kind::List);
        if named || !out.superseded.is_empty() {
            out.uses = uses(client, index).await?;
        }
        Ok(out)
    }
}

async fn target(client: &Client, index: &RemoteIndex, owner: &Owner, r: &DefRef) -> Result<Target> {
    let mut out = Target {
        r: r.clone(),
        pins: Ok(Vec::new()),
        published_by_owner: true,
    };
    if r.kind.is_versioned() {
        let rows = live_rows(index, r);
        if let Some(newest) = rows.last() {
            let path = format!("{}/{}", r.kind.route(), newest.id);
            let full = client.get(&path).await?;
            out.published_by_owner = text(&full, "publishedBy").as_ref() == Some(&owner.id);
        }
        out.pins = Ok(rows.into_iter().map(pin_of_row).collect());
        return Ok(out);
    }
    if !in_service(index, r) {
        return Ok(out);
    }
    let Some(row) = index.latest(r) else {
        return Ok(out);
    };
    out.pins = match read_in_place(client, index, r, row).await {
        Ok(Held::InPlace {
            id,
            updated_at,
            body,
            ..
        }) => Ok(vec![Pin::InPlace {
            id,
            updated_at,
            digest: digest(&body),
            workflows: None,
        }]),
        Ok(Held::NotConfig { source }) => Err(KsError::new(
            "KS-PLAN-204",
            format!("it is a {source} menu, which the API cannot write"),
        )),
        Ok(_) => Ok(Vec::new()),
        // It holds what a file cannot, so there is nothing to compare later.
        Err(e) if e.code.starts_with("KS-PULL-") => Err(e),
        Err(e) => return Err(e),
    };
    Ok(out)
}

/// Nothing goes before what names it.
const ORDER: [Kind; 5] = [
    Kind::Menu,
    Kind::DocumentType,
    Kind::List,
    Kind::Workflow,
    Kind::Form,
];

/// Adds the deprecations to a plan, after everything else in it. What cannot
/// go blocks the plan when it was named, and otherwise stays, with a warning.
pub(super) fn add(plan: &mut Plan, facts: &Facts, adopt: bool) {
    let retire = &facts.retire;
    if !retire.still_live.is_empty() {
        let names: Vec<String> = retire.still_live.iter().map(DefRef::to_string).collect();
        plan.warnings.push(format!(
            "no longer in plugin.json and still live: {}; --deprecate-removed takes them out of use",
            names.join(", ")
        ));
    }
    let mut gone: BTreeSet<DefRef> = BTreeSet::new();
    for kind in ORDER {
        for t in retire.targets.iter().filter(|t| t.r.kind == kind) {
            let pins = match &t.pins {
                Ok(pins) if pins.is_empty() => continue,
                Ok(pins) => pins,
                Err(e) => {
                    keep(plan, retire, &t.r, &e.code, e.message.clone(), None);
                    continue;
                }
            };
            if kind == Kind::Form && !retire.forms {
                let why = "this Kelir cannot deprecate a form".to_string();
                let hint = "a form no document type names is harmless; leave it";
                keep(plan, retire, &t.r, "KS-PLAN-230", why, Some(hint));
                continue;
            }
            if !t.published_by_owner && !adopt {
                let why = format!("{} did not publish what is live", facts.owner.username);
                let hint = "pass --adopt if it is this app's to deprecate";
                keep(plan, retire, &t.r, "KS-PLAN-201", why, Some(hint));
                continue;
            }
            if let Some(by) = used_by(facts, &gone, pins) {
                let hint = "deprecate or re-point that first";
                let why = format!("still in use: {by} names it");
                keep(plan, retire, &t.r, "KS-PLAN-235", why, Some(hint));
                continue;
            }
            if kind == Kind::Workflow
                && let Some(Use { by, .. }) = names(facts, pins).next()
            {
                let what = format!(
                    "{by} still routes to it, and its documents not yet submitted could not be"
                );
                if !retire.named {
                    plan.warnings.push(format!(
                        "{} stays: {what}; `kelir deprecate workflow {}` does it all the same",
                        t.r, t.r.key
                    ));
                    continue;
                }
                plan.warnings.push(format!("{what} any more"));
            }
            if plan.refuse(facts, &t.r) {
                continue;
            }
            for pin in pins {
                push(plan, &t.r, pin, false);
            }
            gone.insert(t.r.clone());
        }
    }
    for (r, live) in &retire.superseded {
        if plan.is_blocked(r) {
            continue;
        }
        let replaced = plan
            .publish
            .iter()
            .any(|a| a.r == *r && a.verb == Verb::GoLive);
        let older = if replaced {
            &live[..]
        } else {
            &live[..live.len().saturating_sub(1)]
        };
        if older.is_empty() || plan.refuse(facts, r) {
            continue;
        }
        for pin in older {
            match used_by(facts, &gone, std::slice::from_ref(pin)) {
                Some(by) => plan.warnings.push(format!(
                    "{r} {} stays: {by}, which this plan does not change, names it",
                    label(r, pin)
                )),
                None => push(plan, r, pin, true),
            }
        }
    }
}

/// What will still name one of these rows after the plan. A document type in
/// the plan then names only the newest live revisions of what its file says.
fn used_by<'a>(facts: &'a Facts, gone: &BTreeSet<DefRef>, pins: &[Pin]) -> Option<&'a DefRef> {
    names(facts, pins)
        .filter(|u| u.in_service && !gone.contains(&u.by))
        .map(|u| &u.by)
        .next()
}

/// Everything outside the plan's own files that names one of these rows.
fn names<'a>(facts: &'a Facts, pins: &[Pin]) -> impl Iterator<Item = &'a Use> {
    facts
        .retire
        .uses
        .iter()
        .filter(|u| !facts.desired.contains_key(&u.by))
        .filter(|u| pins.iter().filter_map(id_of).any(|id| u.ids.contains(id)))
}

fn keep(
    plan: &mut Plan,
    retire: &Retire,
    r: &DefRef,
    code: &str,
    reason: String,
    hint: Option<&str>,
) {
    if retire.named {
        plan.blocked.push(Blocked {
            r#ref: r.clone(),
            code: code.into(),
            reason,
            pointer: None,
            hint: hint.map(str::to_string),
            kelir_code: None,
        });
    } else {
        plan.warnings.push(format!("{r} stays: {reason}"));
    }
}

fn label(r: &DefRef, pin: &Pin) -> String {
    match pin {
        Pin::Versioned { revision, .. } => r.kind.revision_label(*revision),
        _ => "it".into(),
    }
}

fn push(plan: &mut Plan, r: &DefRef, pin: &Pin, superseded: bool) {
    let seq = plan.actions().map(|a| a.seq).max().unwrap_or(0) + 1;
    let detail = match (pin, r.kind) {
        (Pin::Versioned { status, .. }, _) => format!(
            "{} {status} → DEPRECATED{}",
            label(r, pin),
            if superseded { ", superseded" } else { "" }
        ),
        (_, Kind::Menu) => "→ disabled".into(),
        _ => "→ DEPRECATED".into(),
    };
    plan.publish.push(Action {
        seq,
        verb: Verb::Deprecate,
        r: r.clone(),
        pin: Some(pin.clone()),
        desired_digest: String::new(),
        detail,
        changes: Vec::new(),
        after: Vec::new(),
        replaces: None,
        superseded,
    });
}

/// What an earlier commit of this app's `plugin.json` listed and neither its
/// `definitions` nor its `externals` do now.
#[derive(Debug, Default)]
pub struct Removed {
    pub refs: BTreeSet<DefRef>,
    /// The history is cut off, so there may be more.
    pub shallow: bool,
}

/// `None` where there is no git history to read. The account that published a
/// definition does not say whose it is, as one account may publish many apps;
/// the manifest's own history does.
pub fn removed(app: &App) -> Result<Option<Removed>> {
    let Some(log) = git(&app.root, &["log", "--format=%H", "--", "plugin.json"], "") else {
        return Ok(None);
    };
    let blobs: String = log
        .lines()
        .map(|commit| format!("{commit}:./plugin.json\n"))
        .collect();
    let mut refs = BTreeSet::new();
    let all = git(&app.root, &["cat-file", "--batch"], &blobs).unwrap_or_default();
    let id = app.plugin_id()?;
    for old in batch(&all) {
        let Ok(manifest) = serde_json::from_str::<Map<String, Value>>(old) else {
            continue;
        };
        // A manifest copied from another app is not this app's past.
        if manifest.get("pluginId").and_then(Value::as_str) != Some(id) {
            continue;
        }
        refs.extend(
            app.with_manifest(manifest)
                .definitions()
                .unwrap_or_default(),
        );
    }
    let (now, externals) = (app.definitions()?, app.externals()?);
    refs.retain(|r| !now.contains(r) && !externals.contains(r));
    let shallow = git(&app.root, &["rev-parse", "--is-shallow-repository"], "")
        .is_some_and(|s| s.trim() == "true");
    Ok(Some(Removed { refs, shallow }))
}

/// The contents in `git cat-file --batch` output: `<id> blob <size>`, a
/// newline, that many bytes and a newline. Other answers are one line.
fn batch(mut out: &str) -> Vec<&str> {
    let mut found = Vec::new();
    while let Some((head, rest)) = out.split_once('\n') {
        let mut words = head.split(' ').skip(1);
        let size = match (words.next(), words.next().map(str::parse::<usize>)) {
            (Some("blob"), Some(Ok(size))) => size,
            _ => {
                out = rest;
                continue;
            }
        };
        let Some(content) = rest.get(..size) else {
            break;
        };
        found.push(content);
        out = rest.get(size + 1..).unwrap_or("");
    }
    found
}

fn git(root: &Path, args: &[&str], input: &str) -> Option<String> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let input = input.to_string();
    // Written beside the reading, so neither side waits on a full pipe.
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let out = child.wait_with_output().ok()?;
    let _ = writer.join();
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).ok())?
}
