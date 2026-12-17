//! The read path shared by `pull` and `diff`: each in-scope definition as the
//! tenant has it, normalised to its file (System Design §5), and how it
//! compares with the workspace (§13).

use futures::{StreamExt, TryStreamExt, stream};
use serde_json::Value;

use crate::canonical;
use crate::diff::{self, Change};
use crate::error::{KsError, Result};
use crate::index::RemoteIndex;
use crate::model::{DefRef, Kind, is_portable_key};
use crate::normalise;
use crate::remote::Client;
use crate::workspace::App;

/// Reads per run, at most 8 at a time (NFR-PERF-002).
const PARALLEL_READS: usize = 8;

#[derive(Debug, PartialEq)]
pub enum RemoteState {
    /// No row under this key.
    Absent,
    /// A versioned key with drafts only, and drafts not asked for.
    NoLive { latest: String },
    /// A menu entry Kelir owns or a plugin wrote: not the app's (ADR-0005).
    NotConfig { source: String },
    Present {
        body: Value,
        /// `r5 PUBLISHED`, `v3 ACTIVE`, `ACTIVE`.
        label: String,
        notes: Vec<String>,
        /// `r6 is newer than live r5`: a draft newer than the revision read (FR-DIFF-004).
        newer_draft: Option<String>,
    },
}

#[derive(Debug, PartialEq)]
pub struct Remote {
    pub r: DefRef,
    pub state: RemoteState,
}

/// Reads and normalises each definition. Any refusal (a reference with no
/// portable key, an unknown UUID) fails the whole read, so a pull writes
/// nothing rather than part of an app.
pub async fn fetch(
    client: &Client,
    index: &RemoteIndex,
    refs: &[DefRef],
    include_drafts: bool,
) -> Result<Vec<Remote>> {
    stream::iter(refs.iter().cloned())
        .map(|r| fetch_one(client, index, r, include_drafts))
        .buffered(PARALLEL_READS)
        .try_collect()
        .await
}

/// Like [`fetch`], but each definition's read stands alone: one refusal
/// does not stop the others.
pub async fn fetch_settled(
    client: &Client,
    index: &RemoteIndex,
    refs: &[DefRef],
    include_drafts: bool,
) -> Vec<(DefRef, Result<Remote>)> {
    stream::iter(refs.iter().cloned())
        .map(|r| async move {
            let result = fetch_one(client, index, r.clone(), include_drafts).await;
            (r, result)
        })
        .buffered(PARALLEL_READS)
        .collect()
        .await
}

async fn fetch_one(
    client: &Client,
    index: &RemoteIndex,
    r: DefRef,
    include_drafts: bool,
) -> Result<Remote> {
    let row = if include_drafts {
        index.latest(&r)
    } else {
        index.latest_live(&r)
    };
    let Some(row) = row else {
        let state = match index.latest(&r) {
            Some(latest) => RemoteState::NoLive {
                latest: latest.label(),
            },
            None => RemoteState::Absent,
        };
        return Ok(Remote { r, state });
    };
    if !is_portable_key(&r.key) {
        return Err(KsError::new(
            "KS-PULL-004",
            format!("{r}: the key cannot be a portable file name (KARF R-3)"),
        )
        .with_hint("rename the key in Kelir to ^[a-z0-9][a-z0-9_.-]{0,63}$ once lower-cased"));
    }
    if r.kind == Kind::Menu {
        let source = row
            .summary
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or("");
        if source != "CONFIG" {
            return Ok(Remote {
                r,
                state: RemoteState::NotConfig {
                    source: source.to_string(),
                },
            });
        }
    }
    let path = format!("{}/{}", r.kind.route(), row.id);
    let full = client.get(&path).await?;
    let numbering = if r.kind == Kind::DocumentType {
        client
            .get_optional(&format!("{path}/numbering-rule"))
            .await?
    } else {
        None
    };
    let normalised = normalise::to_file(&r, &full, numbering.as_ref(), index)?;
    let newer_draft = if include_drafts {
        None
    } else {
        index.draft_after_live(&r).and_then(|d| {
            let draft = r.kind.revision_label(d.revision?);
            let live = r.kind.revision_label(row.revision?);
            Some(format!("{draft} is newer than live {live}"))
        })
    };
    Ok(Remote {
        r,
        state: RemoteState::Present {
            body: normalised.body,
            label: row.label(),
            notes: normalised.notes,
            newer_draft,
        },
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffState {
    /// `=`
    Same,
    /// `~`
    Differs,
    /// `+`: in the workspace, not live in the tenant.
    LocalOnly,
    /// `-`: in the tenant, no file.
    RemoteOnly,
    /// In scope, but neither a file nor a live remote.
    Neither,
}

impl DiffState {
    pub fn sign(self) -> char {
        match self {
            DiffState::Same => '=',
            DiffState::Differs => '~',
            DiffState::LocalOnly => '+',
            DiffState::RemoteOnly => '-',
            DiffState::Neither => '?',
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            DiffState::Same => "same",
            DiffState::Differs => "differs",
            DiffState::LocalOnly => "local-only",
            DiffState::RemoteOnly => "remote-only",
            DiffState::Neither => "neither",
        }
    }

    pub fn is_change(self) -> bool {
        matches!(
            self,
            DiffState::Differs | DiffState::LocalOnly | DiffState::RemoteOnly
        )
    }
}

#[derive(Debug)]
pub struct DefDiff {
    pub r: DefRef,
    pub state: DiffState,
    pub remote_label: Option<String>,
    /// What the tenant holds as a file, laid out as the app's own.
    pub remote: Option<Vec<u8>>,
    pub changes: Vec<Change>,
    pub unified: Option<String>,
    /// The `!` lines: pins, newer drafts, menus that are not the app's.
    pub notes: Vec<String>,
}

/// FR-DIFF-001: each definition's file against its normalised remote.
pub fn compare(app: &App, remotes: Vec<Remote>) -> Result<Vec<DefDiff>> {
    let mut out = Vec::with_capacity(remotes.len());
    for remote in remotes {
        let r = remote.r;
        let local = app.read_definition(&r)?;
        let mut notes = Vec::new();
        let mut remote_label = None;
        let remote_body = match remote.state {
            RemoteState::Present {
                body,
                label,
                notes: n,
                newer_draft,
            } => {
                notes.extend(n);
                if let Some(draft) = newer_draft {
                    notes.push(format!("draft {draft}"));
                }
                remote_label = Some(label);
                Some(body)
            }
            RemoteState::NoLive { latest } => {
                notes.push(format!(
                    "not live remotely; the newest revision is {latest}"
                ));
                None
            }
            RemoteState::NotConfig { source } => {
                notes.push(format!(
                    "the remote entry is a {source} menu, not the app's"
                ));
                None
            }
            RemoteState::Absent => None,
        };
        let path = r.path();
        let mut bytes = remote_body
            .as_ref()
            .map(|b| canonical::to_bytes(Some(r.kind), b));
        let (state, changes, unified) = match (&local, &remote_body) {
            (Some(local), Some(remote)) => {
                let remote =
                    &canonical::in_order_of(&normalise::as_in(r.kind, remote, local), local);
                let lb = canonical::to_bytes(Some(r.kind), local);
                let rb = canonical::to_bytes(Some(r.kind), remote);
                bytes = Some(rb.clone());
                if lb == rb {
                    (DiffState::Same, Vec::new(), None)
                } else {
                    let unified = diff::unified(
                        &rb,
                        &lb,
                        &format!("remote/{path}"),
                        &format!("local/{path}"),
                    );
                    (
                        DiffState::Differs,
                        diff::structural(remote, local),
                        Some(unified),
                    )
                }
            }
            (Some(_), None) => (DiffState::LocalOnly, Vec::new(), None),
            (None, Some(_)) => (DiffState::RemoteOnly, Vec::new(), None),
            (None, None) => (DiffState::Neither, Vec::new(), None),
        };
        out.push(DefDiff {
            r,
            state,
            remote_label,
            remote: bytes,
            changes,
            unified,
            notes,
        });
    }
    Ok(out)
}
