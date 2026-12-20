//! `kelir plan`: what apply and publish would do (System Design §8). Read-only.
//!
//! [`read`] takes the facts from the tenant; [`build`] decides from those
//! facts and the files alone, so the decision table is tested without a server.

mod checks;
pub mod file;
pub mod markdown;
pub mod retire;

pub use checks::{grant, missing_to_apply, missing_to_publish, require_dry_run};

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use chrono::{DateTime, SecondsFormat, Utc};
use futures::{StreamExt, TryStreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::canonical;
use crate::diff::{self, Change};
use crate::envs::Environment;
use crate::error::{KsError, Result};
use crate::index::{RemoteIndex, Row};
use crate::model::{DefRef, Kind};
use crate::normalise;
use crate::plan::retire::{Ask, Retire};
use crate::remote::Client;
use crate::workspace::App;

/// Reads per run, at most 8 at a time (NFR-PERF-002).
const PARALLEL_READS: usize = 8;

/// Dependency order. Lists precede the document types that name them.
const APPLY_ORDER: [Kind; 5] = [
    Kind::Form,
    Kind::Workflow,
    Kind::List,
    Kind::DocumentType,
    Kind::Menu,
];

#[derive(Clone, Copy, Debug, Default)]
pub struct PlanOptions {
    /// Treat a key another account published as the app's.
    pub adopt: bool,
    /// Plan over a live revision someone else published since.
    pub replace_drifted: bool,
    /// Plan over a draft the studio did not write.
    pub replace_drafts: bool,
    /// The plan is made to publish, so a missing publish grant blocks it.
    pub to_publish: bool,
    /// The plan is made by an account that only reads, for another to apply:
    /// what it may not write is a warning. `apply` checks whoever applies.
    pub skip_grant_check: bool,
}

/// When the credential stops working, as `/auth/me`'s `tokenExpiresAt` tells
/// it (Kelir #1182). Kelir 1.1.0 and before do not have the member.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TokenExpiry {
    /// Kelir did not say, which is not "never": an API token always expires.
    #[default]
    Unknown,
    /// `null`: a person is signed in, and a session is renewed as it is used.
    Session,
    /// An API token's own expiry.
    At(DateTime<Utc>),
}

impl TokenExpiry {
    /// A plan warns of an expiry this near.
    pub const NEAR_DAYS: i64 = 14;

    /// From what `GET /auth/me` answered. A value that is no time is unknown.
    pub fn read(me: &Value) -> TokenExpiry {
        match me.get("tokenExpiresAt") {
            Some(Value::Null) => TokenExpiry::Session,
            Some(Value::String(at)) => DateTime::parse_from_rfc3339(at)
                .map_or(TokenExpiry::Unknown, |at| TokenExpiry::At(at.into())),
            _ => TokenExpiry::Unknown,
        }
    }

    /// What `whoami --json` holds: nothing where Kelir did not say.
    pub fn to_json(&self) -> Option<Value> {
        match self {
            TokenExpiry::Unknown => None,
            TokenExpiry::Session => Some(Value::Null),
            TokenExpiry::At(at) => Some(json!(at.to_rfc3339_opts(SecondsFormat::Secs, true))),
        }
    }

    /// `told`, by this machine's clock.
    pub fn told_now(&self) -> Option<String> {
        self.told(DateTime::<Utc>::from(std::time::SystemTime::now()))
    }

    /// `2027-01-03T00:00:00Z (in 13 days)`, for a token whose expiry is known.
    pub fn told(&self, now: DateTime<Utc>) -> Option<String> {
        let TokenExpiry::At(at) = *self else {
            return None;
        };
        let left = at - now;
        let when = match (left.num_days(), left.num_hours()) {
            _ if left.num_seconds() <= 0 => "already past".to_string(),
            (0, 0) => "in less than an hour".to_string(),
            (0, 1) => "in 1 hour".to_string(),
            (0, hours) => format!("in {hours} hours"),
            (1, _) => "in 1 day".to_string(),
            (days, _) => format!("in {days} days"),
        };
        Some(format!(
            "{} ({when})",
            at.to_rfc3339_opts(SecondsFormat::Secs, true)
        ))
    }

    /// What a plan says of a token that expires within `NEAR_DAYS`, so that a
    /// pipeline does not learn it on the day the token is refused.
    pub fn warning(&self, username: &str, now: DateTime<Utc>) -> Option<String> {
        let TokenExpiry::At(at) = *self else {
            return None;
        };
        (at - now <= chrono::Duration::days(Self::NEAR_DAYS)).then(|| {
            format!(
                "the token of {username} expires {}; issue a new one before it is refused",
                self.told(now).expect("a known expiry")
            )
        })
    }
}

/// Who is signed in, from `GET /auth/me`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Me {
    pub id: String,
    pub username: String,
    pub permissions: BTreeSet<String>,
    pub token_expires: TokenExpiry,
}

impl Me {
    pub async fn load(client: &Client) -> Result<Me> {
        let me = client.get("/auth/me").await?;
        let text = |name: &str| me.get(name).and_then(Value::as_str).map(str::to_string);
        let id = text("id").ok_or_else(|| {
            KsError::new("KS-REMOTE-200", "`/auth/me` names no user `id`")
                .with_env(client.env_name())
        })?;
        Ok(Me {
            id,
            username: text("username").unwrap_or_default(),
            permissions: me
                .get("permissions")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|p| p.as_str().map(str::to_string))
                .collect(),
            token_expires: TokenExpiry::read(&me),
        })
    }
}

/// The account whose published revisions make a key the app's, and whose live
/// revision has not drifted (System Design §8.4): the one the environment
/// names, so that another account may draft.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Owner {
    pub id: String,
    pub username: String,
    /// Whether the environment names it. Without that, drift is not checked.
    pub named: bool,
    /// Why this is the signed-in account although the environment names another.
    pub note: Option<String>,
}

impl Owner {
    pub async fn find(client: &Client, me: &Me, account: Option<&str>) -> Result<Owner> {
        const GRANT: &str = "identity:user:read";
        let named = |id: &str, username: &str| Owner {
            id: id.into(),
            username: username.into(),
            named: true,
            note: None,
        };
        let instead = |note: Option<String>| Owner {
            id: me.id.clone(),
            username: me.username.clone(),
            named: false,
            note,
        };
        let Some(account) = account else {
            return Ok(instead(None));
        };
        if account == me.username {
            return Ok(named(&me.id, account));
        }
        let why = if me.permissions.contains(GRANT) {
            let search: String = url::form_urlencoded::byte_serialize(account.as_bytes()).collect();
            // The search also matches other names that contain this one.
            let found = client
                .list_all(&format!("/identity/users?search={search}"))
                .await?;
            let id = found
                .iter()
                .find(|u| u.get("username").and_then(Value::as_str) == Some(account))
                .and_then(|u| text(u, "id"));
            if let Some(id) = id {
                return Ok(named(&id, account));
            }
            "which is no user there".to_string()
        } else {
            format!("and {} does not hold `{GRANT}` to look it up", me.username)
        };
        Ok(instead(Some(format!(
            "the environment names {account}, {why}: ownership goes by {}, and drift is not checked",
            me.username
        ))))
    }
}

/// One revision of a form or workflow, as a file.
#[derive(Clone, Debug, PartialEq)]
pub struct Revision {
    pub id: String,
    pub revision: i64,
    pub status: String,
    pub updated_at: String,
    /// A user id; in no listing, so read from the row itself.
    pub published_by: Option<String>,
    pub body: Value,
}

/// The revisions of a form or workflow that a plan turns on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Versions {
    pub live: Option<Revision>,
    /// The newest draft newer than `live`.
    pub draft: Option<Revision>,
    /// The newest revision, when there is neither: every one is deprecated.
    pub retired: Option<Revision>,
    /// Drafts newer than `live` and older than `draft`.
    pub older_drafts: usize,
    /// Whether the [`Owner`] published any revision of this key.
    pub published_by_us: bool,
}

/// What the tenant holds under one key.
#[derive(Clone, Debug, PartialEq)]
pub enum Held {
    Nothing,
    Versioned(Box<Versions>),
    InPlace {
        id: String,
        updated_at: String,
        body: Value,
        /// A document type's row, whose `formId` and `workflows` name revisions.
        row: Value,
    },
    /// A menu Kelir or a plugin owns (ADR-0005).
    NotConfig {
        source: String,
    },
    /// A definition the file format cannot hold, such as one that sets `entityId`.
    Unreadable(KsError),
}

/// What is live under a key, for references: the row's id.
#[derive(Clone, Debug, Default)]
pub struct Live(BTreeMap<DefRef, String>);

impl Live {
    pub fn from_index(index: &RemoteIndex) -> Live {
        Live(
            Kind::ALL
                .into_iter()
                .flat_map(|k| index.refs(k))
                .filter_map(|r| Some((r.clone(), index.latest_live(r)?.id.clone())))
                .collect(),
        )
    }
}

/// Everything [`build`] decides from.
pub struct Facts {
    /// In scope, with their files' content.
    pub desired: BTreeMap<DefRef, Value>,
    pub held: BTreeMap<DefRef, Held>,
    pub live: Live,
    pub externals: BTreeSet<DefRef>,
    pub me: Me,
    pub owner: Owner,
    /// Digests of what the last apply here wrote (a local hint, System Design §8.4).
    pub last_apply: BTreeMap<DefRef, String>,
    /// What the tenant checks refuse, found on a first pass ([`make`]).
    pub refused: BTreeMap<DefRef, Vec<Blocked>>,
    /// What may be taken out of use.
    pub retire: retire::Retire,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verb {
    Create,
    Revise,
    UpdateDraft,
    GoLive,
    Update,
    Rebind,
    Numbering,
    Deprecate,
}

impl Verb {
    pub const ALL: [Verb; 8] = [
        Verb::Create,
        Verb::Revise,
        Verb::UpdateDraft,
        Verb::GoLive,
        Verb::Update,
        Verb::Rebind,
        Verb::Numbering,
        Verb::Deprecate,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Verb::Create => "create",
            Verb::Revise => "revise",
            Verb::UpdateDraft => "update-draft",
            Verb::GoLive => "go-live",
            Verb::Update => "update",
            Verb::Rebind => "rebind",
            Verb::Numbering => "numbering",
            Verb::Deprecate => "deprecate",
        }
    }
}

/// What the planner read, which the executor compares again before it writes
/// (System Design §8.3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum Pin {
    Versioned {
        id: String,
        revision: i64,
        status: String,
        updated_at: String,
    },
    InPlace {
        id: String,
        updated_at: String,
        digest: String,
        /// A document type's stored bindings, for `expectedWorkflows`.
        #[serde(skip_serializing_if = "Option::is_none")]
        workflows: Option<Value>,
    },
    Absent,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub seq: usize,
    pub verb: Verb,
    pub r: DefRef,
    /// `None` when an earlier action of this plan makes what this one acts on.
    pub pin: Option<Pin>,
    /// Empty for a `deprecate`, which no file describes.
    pub desired_digest: String,
    /// `r7 → new draft`.
    pub detail: String,
    pub changes: Vec<Change>,
    /// The actions that must finish first.
    pub after: Vec<usize>,
    /// For a `go-live`, the live revision it takes over from.
    pub replaces: Option<i64>,
    /// For a `deprecate`, whether a newer live revision must remain.
    pub superseded: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Blocked {
    #[serde(serialize_with = "ref_json", deserialize_with = "ref_from_json")]
    pub r#ref: DefRef,
    pub code: String,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pointer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// Kelir's own rule code, when Kelir is what would refuse.
    #[serde(rename = "kelirCode", skip_serializing_if = "Option::is_none")]
    pub kelir_code: Option<String>,
}

fn ref_json<S: serde::Serializer>(r: &DefRef, s: S) -> std::result::Result<S::Ok, S::Error> {
    json!({ "kind": r.kind.name(), "key": r.key }).serialize(s)
}

#[derive(Deserialize)]
struct NamedRef {
    kind: String,
    key: String,
}

fn ref_from_json<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<DefRef, D::Error> {
    let NamedRef { kind, key } = NamedRef::deserialize(d)?;
    let kind = Kind::from_name(&kind)
        .ok_or_else(|| serde::de::Error::custom(format!("`{kind}` is not a kind")))?;
    Ok(DefRef::new(kind, key))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub apply: Vec<Action>,
    pub publish: Vec<Action>,
    pub no_op: Vec<DefRef>,
    pub blocked: Vec<Blocked>,
    pub warnings: Vec<String>,
}

impl Plan {
    pub fn has_changes(&self) -> bool {
        !self.apply.is_empty() || !self.publish.is_empty()
    }

    pub fn actions(&self) -> impl Iterator<Item = &Action> {
        self.apply.iter().chain(&self.publish)
    }

    pub fn count(&self, verb: Verb) -> usize {
        self.actions().filter(|a| a.verb == verb).count()
    }

    fn block(&mut self, r: &DefRef, code: &str, reason: String, hint: Option<&str>) {
        self.blocked.push(Blocked {
            r#ref: r.clone(),
            code: code.into(),
            reason,
            pointer: None,
            hint: hint.map(str::to_string),
            kelir_code: None,
        });
    }

    /// Adds what the tenant checks refused; `false` when they refused nothing.
    fn refuse(&mut self, facts: &Facts, r: &DefRef) -> bool {
        let of = facts.refused.get(r);
        self.blocked.extend(of.into_iter().flatten().cloned());
        of.is_some()
    }

    fn is_blocked(&self, r: &DefRef) -> bool {
        self.blocked.iter().any(|b| b.r#ref == *r)
    }
}

/// KARF §4.2. Members are sorted at every depth, a `definition`'s too: Kelir
/// keeps no member order, so it cannot tell two definitions apart.
pub fn digest(body: &Value) -> String {
    canonical::digest(&canonical::to_bytes(None, body))
}

/// `.kelir/last-apply.<env>.json`. A hint only: a missing or unreadable file
/// means every draft is someone else's.
pub fn last_apply(app: &App, env: &str) -> BTreeMap<DefRef, String> {
    let path = app
        .root
        .join(".kelir")
        .join(format!("last-apply.{env}.json"));
    let Some(Value::Object(digests)) = fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|mut v| v.get_mut("digests").map(Value::take))
    else {
        return BTreeMap::new();
    };
    digests
        .into_iter()
        .filter_map(|(r, d)| Some((DefRef::parse(&r)?, d.as_str()?.to_string())))
        .collect()
}

/// Reads what the tenant holds for each definition.
pub async fn read(
    client: &Client,
    index: &RemoteIndex,
    refs: &[DefRef],
    owner: &Owner,
) -> Result<BTreeMap<DefRef, Held>> {
    stream::iter(refs.iter().cloned())
        .map(|r| async move {
            let held = read_one(client, index, &r, owner).await?;
            Ok::<_, KsError>((r, held))
        })
        .buffered(PARALLEL_READS)
        .try_collect()
        .await
}

async fn read_one(client: &Client, index: &RemoteIndex, r: &DefRef, owner: &Owner) -> Result<Held> {
    let Some(latest) = index.latest(r) else {
        return Ok(Held::Nothing);
    };
    let held = if r.kind.is_versioned() {
        read_versioned(client, index, r, latest, owner).await
    } else {
        read_in_place(client, index, r, latest).await
    };
    match held {
        // What the file format cannot hold blocks this definition, not the plan.
        Err(e) if e.code.starts_with("KS-PULL-") => Ok(Held::Unreadable(e)),
        other => other,
    }
}

async fn read_versioned(
    client: &Client,
    index: &RemoteIndex,
    r: &DefRef,
    latest: &Row,
    owner: &Owner,
) -> Result<Held> {
    let live_row = index.latest_live(r);
    let draft_row = index.draft_after_live(r);
    let live = match live_row {
        Some(row) => Some(revision(client, index, r, row).await?),
        None => None,
    };
    let draft = match draft_row {
        Some(row) => Some(revision(client, index, r, row).await?),
        None => None,
    };
    let retired = match (&live, &draft) {
        (None, None) => Some(revision(client, index, r, latest).await?),
        _ => None,
    };
    let older_drafts = index
        .rows(r)
        .iter()
        .filter(|row| {
            row.status.as_deref() == Some("DRAFT")
                && row.revision > live_row.and_then(|l| l.revision)
                && Some(&row.id) != draft_row.map(|d| &d.id)
        })
        .count();
    let ours = |by: &Option<String>| by.as_deref() == Some(owner.id.as_str());
    let mut published_by_us = live.as_ref().is_some_and(|l| ours(&l.published_by));
    if live.is_some() && !published_by_us {
        for row in index.rows(r) {
            let published = row.status.as_deref() != Some("DRAFT");
            if !published || Some(&row.id) == live_row.map(|l| &l.id) {
                continue;
            }
            let full = client
                .get(&format!("{}/{}", r.kind.route(), row.id))
                .await?;
            if ours(&text(&full, "publishedBy")) {
                published_by_us = true;
                break;
            }
        }
    }
    Ok(Held::Versioned(Box::new(Versions {
        live,
        draft,
        retired,
        older_drafts,
        published_by_us,
    })))
}

async fn revision(client: &Client, index: &RemoteIndex, r: &DefRef, row: &Row) -> Result<Revision> {
    let full = client
        .get(&format!("{}/{}", r.kind.route(), row.id))
        .await?;
    Ok(Revision {
        id: row.id.clone(),
        revision: row.revision.unwrap_or_default(),
        status: text(&full, "status").unwrap_or_default(),
        updated_at: text(&full, "updatedAt").unwrap_or_default(),
        published_by: text(&full, "publishedBy"),
        body: normalise::to_file(r, &full, None, index)?.body,
    })
}

pub(crate) async fn read_in_place(
    client: &Client,
    index: &RemoteIndex,
    r: &DefRef,
    row: &Row,
) -> Result<Held> {
    if r.kind == Kind::Menu {
        let source = text(&row.summary, "source").unwrap_or_default();
        if source != "CONFIG" {
            return Ok(Held::NotConfig { source });
        }
    }
    let path = format!("{}/{}", r.kind.route(), row.id);
    let full = client.get(&path).await?;
    let numbering = match r.kind {
        Kind::DocumentType => {
            client
                .get_optional(&format!("{path}/numbering-rule"))
                .await?
        }
        _ => None,
    };
    Ok(Held::InPlace {
        id: row.id.clone(),
        updated_at: text(&full, "updatedAt").unwrap_or_default(),
        body: normalise::to_file(r, &full, numbering.as_ref(), index)?.body,
        row: full,
    })
}

fn text(v: &Value, name: &str) -> Option<String> {
    v.get(name).and_then(Value::as_str).map(str::to_string)
}

/// What a plan of an app covers, and what it may do.
pub struct Request {
    pub refs: Vec<DefRef>,
    /// `refs` is all the manifest lists, so what it no longer lists counts too.
    pub whole: bool,
    pub deprecate_removed: bool,
    pub deprecate_superseded: bool,
    pub options: PlanOptions,
    /// Have Kelir check each write without storing it: the one thing here that
    /// sends more than `GET`.
    pub verify: bool,
}

/// The plan for the files on disk against what the tenant holds now.
pub async fn of_app(
    app: &App,
    client: &Client,
    env: &Environment,
    me: Me,
    request: &Request,
) -> Result<Plan> {
    let refs = &request.refs;
    let index = RemoteIndex::load(client).await?;
    let owner = Owner::find(client, &me, env.account.as_deref()).await?;
    let mut ask = Ask {
        deprecate_removed: request.deprecate_removed,
        ..Ask::default()
    };
    if request.deprecate_superseded {
        let workflows = refs.iter().filter(|r| r.kind == Kind::Workflow);
        ask.superseded = workflows.cloned().collect();
    }
    let mut notes = Vec::new();
    // A plan of selected definitions says nothing of the others.
    if request.whole {
        let removed = retire::removed(app)?;
        if ask.deprecate_removed {
            match &removed {
                None => notes.push("--deprecate-removed found no git history of plugin.json, so nothing is known as removed"),
                Some(r) if r.shallow => notes.push("this is a shallow clone, so --deprecate-removed may miss what older commits listed"),
                Some(_) => {}
            }
        }
        ask.removed = removed.unwrap_or_default().refs;
    }
    let retire = Retire::read(client, &index, &owner, &ask).await?;
    let held = read(client, &index, refs, &owner).await?;
    let mut desired = BTreeMap::new();
    for r in refs {
        let body = app.read_definition(r)?.ok_or_else(|| {
            KsError::new("KS-WSP-007", format!("{} does not exist", r.path())).with_file(r.path())
        })?;
        desired.insert(r.clone(), body);
    }
    let facts = Facts {
        desired,
        held,
        live: Live::from_index(&index),
        externals: app.externals()?,
        me,
        owner,
        last_apply: last_apply(app, &env.name),
        refused: BTreeMap::new(),
        retire,
    };
    let mut plan = make(client, facts, &request.options, request.verify).await?;
    plan.warnings.extend(notes.into_iter().map(String::from));
    Ok(plan)
}

/// The plan, after the checks only the tenant can answer. What they refuse is
/// decided again as blocked, so nothing that depends on it counts on it.
pub async fn make(
    client: &Client,
    mut facts: Facts,
    opts: &PlanOptions,
    verify: bool,
) -> Result<Plan> {
    let plan = build(&facts, opts);
    let found = checks::run(client, &plan, &facts, opts, verify).await?;
    let mut plan = if found.refused.is_empty() {
        plan
    } else {
        facts.refused = found.refused;
        build(&facts, opts)
    };
    plan.warnings.extend(found.warnings);
    plan.warnings.extend(facts.me.token_expires.warning(
        &facts.me.username,
        DateTime::<Utc>::from(std::time::SystemTime::now()),
    ));
    Ok(plan)
}

/// System Design §8.2.
pub fn build(facts: &Facts, opts: &PlanOptions) -> Plan {
    let mut plan = Plan::default();
    plan.warnings.extend(facts.owner.note.clone());

    // Forms and workflows: what apply drafts and what then goes live.
    let mut go_live: Vec<Action> = Vec::new();
    for kind in [Kind::Form, Kind::Workflow] {
        for (r, desired) in facts.desired.iter().filter(|(r, _)| r.kind == kind) {
            match &facts.held[r] {
                Held::Unreadable(e) => block_error(&mut plan, r, e),
                held => versioned(facts, opts, r, desired, held, &mut plan, &mut go_live),
            }
        }
    }

    let mut next = plan.apply.len();
    let mut seq_of: BTreeMap<DefRef, usize> = BTreeMap::new();
    for mut action in go_live {
        next += 1;
        action.seq = next;
        seq_of.insert(action.r.clone(), next);
        plan.publish.push(action);
    }

    for kind in &APPLY_ORDER[2..] {
        for r in ordered(facts, *kind) {
            in_place(facts, &r, &mut plan, &mut seq_of, &mut next);
        }
    }
    plan.no_op.sort();
    retire::add(&mut plan, facts, opts.adopt);
    plan
}

fn block_error(plan: &mut Plan, r: &DefRef, e: &KsError) {
    plan.blocked.push(Blocked {
        r#ref: r.clone(),
        code: e.code.clone(),
        reason: e.message.clone(),
        pointer: e.pointer.clone(),
        hint: e.hint.clone(),
        kelir_code: None,
    });
}

fn pin_of(rev: &Revision) -> Option<Pin> {
    Some(Pin::Versioned {
        id: rev.id.clone(),
        revision: rev.revision,
        status: rev.status.clone(),
        updated_at: rev.updated_at.clone(),
    })
}

#[allow(clippy::too_many_arguments)]
fn versioned(
    facts: &Facts,
    opts: &PlanOptions,
    r: &DefRef,
    desired: &Value,
    held: &Held,
    plan: &mut Plan,
    go_live: &mut Vec<Action>,
) {
    let want = digest(desired);
    let label = |rev: &Revision| r.kind.revision_label(rev.revision);
    let none = Versions::default();
    let held = match held {
        Held::Versioned(v) => v.as_ref(),
        _ => &none,
    };
    let (live, draft, retired) = (
        held.live.as_ref(),
        held.draft.as_ref(),
        held.retired.as_ref(),
    );
    let (older_drafts, published_by_us) = (held.older_drafts, held.published_by_us);

    if draft.is_none() && live.is_some_and(|l| digest(&l.body) == want) {
        plan.no_op.push(r.clone());
        return;
    }
    if let Some(l) = live {
        if !published_by_us && !opts.adopt {
            plan.block(
                r,
                "KS-PLAN-201",
                format!(
                    "key in use: {} is live, and {} has published no revision of it",
                    label(l),
                    facts.owner.username
                ),
                Some("pass --adopt if this app should own it"),
            );
            return;
        }
        let others = l.published_by.as_deref() != Some(facts.owner.id.as_str());
        if published_by_us && others {
            if !facts.owner.named {
                plan.warnings.push(format!(
                    "{r}: someone else published live {}; drift is not checked without the environment's `account`",
                    label(l)
                ));
            } else if !opts.replace_drifted {
                plan.block(
                    r,
                    "KS-PLAN-202",
                    format!("drifted: someone else published live {}", label(l)),
                    Some("pull it to see what changed, or pass --replace-drifted"),
                );
                return;
            }
        }
    }
    if plan.refuse(facts, r) {
        return;
    }
    if older_drafts > 0 {
        plan.warnings.push(format!(
            "{r}: {older_drafts} older draft{} left alone",
            if older_drafts == 1 { " is" } else { "s are" }
        ));
    }

    let from = live.map(|l| format!("{} → ", label(l))).unwrap_or_default();
    let (verb, base, detail) = match (draft, live.or(retired)) {
        (Some(f), _) if digest(&f.body) == want => {
            let changes = live
                .map(|l| diff::structural(&l.body, desired))
                .unwrap_or_default();
            go_live.push(Action {
                seq: 0,
                verb: Verb::GoLive,
                r: r.clone(),
                pin: pin_of(f),
                desired_digest: want,
                detail: format!("{from}draft {} goes live", label(f)),
                changes,
                after: Vec::new(),
                replaces: live.map(|l| l.revision),
                superseded: false,
            });
            return;
        }
        (Some(f), _) => {
            let own = facts.last_apply.get(r) == Some(&digest(&f.body));
            if !own && !opts.replace_drafts {
                plan.block(
                    r,
                    "KS-PLAN-203",
                    format!(
                        "foreign draft: {} was not written from this workspace",
                        label(f)
                    ),
                    Some("publish, delete or pull that draft, or pass --replace-drafts"),
                );
                return;
            }
            (Verb::UpdateDraft, Some(f), format!("draft {}", label(f)))
        }
        (None, Some(base)) => (
            Verb::Revise,
            Some(base),
            format!("{} {} → new draft", label(base), base.status),
        ),
        (None, None) => (Verb::Create, None, "new draft".to_string()),
    };
    if r.kind == Kind::Workflow
        && desired.get("description").is_none()
        && base.is_some_and(|b| b.body.get("description").is_some())
    {
        plan.blocked.push(Blocked {
            r#ref: r.clone(),
            code: "KS-PLAN-225".into(),
            reason: "Kelir cannot remove a workflow's `description`".into(),
            pointer: Some("/description".into()),
            hint: Some("write \"\" to empty it, or restore the text".into()),
            kelir_code: None,
        });
        return;
    }
    let seq = plan.apply.len() + 1;
    plan.apply.push(Action {
        seq,
        verb,
        r: r.clone(),
        pin: base.and_then(pin_of).or(Some(Pin::Absent)),
        desired_digest: want.clone(),
        detail,
        changes: base
            .map(|b| diff::structural(&b.body, desired))
            .unwrap_or_default(),
        after: Vec::new(),
        replaces: None,
        superseded: false,
    });
    go_live.push(Action {
        seq: 0,
        verb: Verb::GoLive,
        r: r.clone(),
        pin: None,
        desired_digest: want,
        detail: format!("{from}the draft of step {seq} goes live"),
        changes: Vec::new(),
        after: vec![seq],
        replaces: live.map(|l| l.revision),
        superseded: false,
    });
}

/// The hard references of a file (System Design §3.1): pointer and target.
pub fn refs_of(kind: Kind, body: &Value) -> Vec<(String, DefRef)> {
    let one = |field: &str, target: Kind| {
        body.get(field)
            .and_then(Value::as_str)
            .map(|key| (format!("/{field}"), DefRef::new(target, key)))
    };
    match kind {
        Kind::DocumentType => one("formKey", Kind::Form)
            .into_iter()
            .chain(one("listKey", Kind::List))
            .chain(
                body.get("workflows")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .filter_map(|(i, b)| {
                        let key = b.get("workflowKey")?.as_str()?;
                        Some((
                            format!("/workflows/{i}/workflowKey"),
                            DefRef::new(Kind::Workflow, key),
                        ))
                    }),
            )
            .collect(),
        Kind::Menu => one("parentMenuKey", Kind::Menu).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// One kind's definitions by key; menus, parents before children.
fn ordered(facts: &Facts, kind: Kind) -> Vec<DefRef> {
    let mut left: Vec<&DefRef> = facts.desired.keys().filter(|r| r.kind == kind).collect();
    if kind != Kind::Menu {
        return left.into_iter().cloned().collect();
    }
    let mut out: Vec<DefRef> = Vec::new();
    while !left.is_empty() {
        let ready = left.iter().position(|r| {
            refs_of(kind, &facts.desired[*r])
                .iter()
                .all(|(_, parent)| !left.contains(&parent))
        });
        // `validate` refuses a cycle first; this only keeps the loop finite.
        out.push(left.remove(ready.unwrap_or(0)).clone());
    }
    out
}

pub(crate) fn without_numbering(body: &Value) -> Value {
    let mut body = body.clone();
    if let Some(map) = body.as_object_mut() {
        map.remove("numberingRule");
    }
    body
}

fn in_place(
    facts: &Facts,
    r: &DefRef,
    plan: &mut Plan,
    seq_of: &mut BTreeMap<DefRef, usize>,
    next: &mut usize,
) {
    let desired = &facts.desired[r];
    let (pin, held) = match &facts.held[r] {
        Held::Unreadable(e) => return block_error(plan, r, e),
        Held::NotConfig { source } => {
            return plan.block(
                r,
                "KS-PLAN-204",
                format!(
                    "key in use: the tenant's entry is a {source} menu, which the API cannot write"
                ),
                Some("give the app's menu another key"),
            );
        }
        Held::InPlace {
            id,
            updated_at,
            body,
            row,
        } => (
            Pin::InPlace {
                id: id.clone(),
                updated_at: updated_at.clone(),
                digest: digest(body),
                workflows: (r.kind == Kind::DocumentType)
                    .then(|| row.get("workflows").cloned().unwrap_or(json!([]))),
            },
            Some((body, row)),
        ),
        _ => (Pin::Absent, None),
    };

    let refs = refs_of(r.kind, desired);
    let mut after = Vec::new();
    for (pointer, target) in &refs {
        if let Some(seq) = seq_of.get(target) {
            after.push(*seq);
        } else if !facts.live.0.contains_key(target) && !plan.is_blocked(target) {
            let external = facts.externals.contains(target);
            plan.blocked.push(Blocked {
                r#ref: r.clone(),
                code: if external {
                    "KS-PLAN-224"
                } else {
                    "KS-PLAN-210"
                }
                .into(),
                reason: format!(
                    "{target} is not live in the tenant{}",
                    if external {
                        ", and this app declares it external"
                    } else {
                        " and this plan does not make it so"
                    }
                ),
                pointer: Some(pointer.clone()),
                hint: (!external).then(|| "plan it too, or publish it first".to_string()),
                kelir_code: None,
            });
        }
    }
    if plan.is_blocked(r) || plan.refuse(facts, r) {
        return;
    }

    let want = digest(desired);
    let file = without_numbering(desired);
    let mut push = |plan: &mut Plan, verb, detail: String, changes, after: Vec<usize>| {
        *next += 1;
        plan.publish.push(Action {
            seq: *next,
            verb,
            r: r.clone(),
            pin: Some(pin.clone()),
            desired_digest: want.clone(),
            detail,
            changes,
            after,
            replaces: None,
            superseded: false,
        });
        *next
    };
    let written = match held {
        None => Some(push(
            plan,
            Verb::Create,
            "new".into(),
            Vec::new(),
            after.clone(),
        )),
        Some((body, row)) => {
            let current = without_numbering(&normalise::as_in(r.kind, body, desired));
            if digest(&current) != digest(&file) {
                let changes = diff::structural(&current, &file);
                let status = text(body, "status").unwrap_or_else(|| "live".into());
                Some(push(plan, Verb::Update, status, changes, after.clone()))
            } else {
                let moved = rebinds(facts, &refs, (body, row), desired, seq_of);
                (!moved.is_empty()).then(|| {
                    push(
                        plan,
                        Verb::Rebind,
                        moved.join(", "),
                        Vec::new(),
                        after.clone(),
                    )
                })
            }
        }
    };

    let rule = |v: &Value| v.get("numberingRule").cloned();
    let (now, then) = (held.and_then(|(b, _)| rule(b)), rule(desired));
    let numbered = now != then;
    if numbered {
        let wrap = |v: &Option<Value>| {
            v.as_ref()
                .map_or(json!({}), |v| json!({ "numberingRule": v }))
        };
        let detail = match (&now, &then) {
            (None, _) => "set the rule",
            (_, None) => "remove the rule",
            _ => "change the rule",
        };
        let changes = diff::structural(&wrap(&now), &wrap(&then));
        push(
            plan,
            Verb::Numbering,
            detail.into(),
            changes,
            written.into_iter().collect(),
        );
    }
    match written {
        Some(seq) => {
            seq_of.insert(r.clone(), seq);
        }
        None if !numbered => plan.no_op.push(r.clone()),
        None => {}
    }
}

/// The references of an unchanged document type whose revision moves: it pins
/// one that is not the latest live, or will not be after this plan.
///
/// Kelir answers bindings by priority and the file has its own order, so the
/// row's binding for the file's `i`th is found by what the two say, not by `i`.
/// `body` is `row` as a file would hold it, binding for binding.
fn rebinds(
    facts: &Facts,
    refs: &[(String, DefRef)],
    (body, row): (&Value, &Value),
    desired: &Value,
    seq_of: &BTreeMap<DefRef, usize>,
) -> Vec<String> {
    let bindings = |v: &Value| -> Vec<Value> {
        v.get("workflows")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let theirs = bindings(body);
    let mut taken = vec![false; theirs.len()];
    let in_row: Vec<Option<usize>> = bindings(desired)
        .iter()
        .map(|b| {
            let at = (0..theirs.len()).find(|j| !taken[*j] && theirs[*j] == *b)?;
            taken[at] = true;
            Some(at)
        })
        .collect();
    let pinned_workflow = |pointer: &str| -> Option<&str> {
        let i: usize = pointer
            .strip_prefix("/workflows/")?
            .split('/')
            .next()?
            .parse()
            .ok()?;
        let at = (*in_row.get(i)?)?;
        row.pointer(&format!("/workflows/{at}/workflowDefinitionId"))?
            .as_str()
    };
    let mut moved: Vec<String> = refs
        .iter()
        .filter(|(_, target)| target.kind.is_versioned())
        .filter(|(pointer, target)| {
            let pinned = match target.kind {
                Kind::Form => row.get("formId").and_then(Value::as_str),
                _ => pinned_workflow(pointer),
            };
            seq_of.contains_key(target) || pinned != facts.live.0.get(target).map(String::as_str)
        })
        .map(|(_, target)| format!("{} {} → its latest live revision", target.kind, target.key))
        .collect();
    moved.dedup();
    moved
}

#[cfg(test)]
mod tests;
