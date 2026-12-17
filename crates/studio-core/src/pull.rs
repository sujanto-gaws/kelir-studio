//! `kelir pull` (CLI Specification §4.3, FR-PULL-001..007).
//!
//! Everything is read and normalised before anything is written, so a refusal
//! leaves the working tree as it was. Only files whose canonical bytes change
//! are written (FR-PULL-004).

use std::collections::BTreeSet;

use serde_json::Value;

use crate::canonical;
use crate::error::{KsError, Result};
use crate::index::RemoteIndex;
use crate::model::{DefRef, Kind};
use crate::normalise;
use crate::read::{self, RemoteState};
use crate::remote::Client;
use crate::workspace::{App, WriteOutcome};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Every definition in the manifest.
    Manifest,
    /// Just these; each pulled is added to the manifest.
    Only(Vec<DefRef>),
    /// Adopt: the document type, its form, list and workflows, and the menus
    /// whose `routePath` opens its list (FR-PULL-006).
    FromDocumentType(String),
    /// The app is exactly these definitions, with these externals: one the
    /// app holds outside them is kept and noted, or removed with `--prune`.
    /// `pull --all` gives each backup folder its own.
    Exactly {
        refs: Vec<DefRef>,
        externals: BTreeSet<DefRef>,
    },
}

pub struct PullOptions {
    pub scope: Scope,
    pub include_drafts: bool,
    pub prune: bool,
    pub dry_run: bool,
    /// Write what can be written and report each refusal (`KS-PULL-*`),
    /// rather than refuse the whole pull. `pull --all`'s `unassigned/` uses it.
    pub skip_refused: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Created,
    Changed,
    Unchanged,
    /// Not live remotely; the file is kept (FR-PULL-007).
    Missing,
    /// Not live remotely, and `--prune` deleted the file.
    Pruned,
    /// Present remotely but not the app's, such as a CORE menu.
    Skipped,
    /// Refused under `skip_refused`; the reason is in `PullReport::refused`.
    Refused,
}

impl Outcome {
    pub fn name(&self) -> &'static str {
        match self {
            Outcome::Created => "created",
            Outcome::Changed => "changed",
            Outcome::Unchanged => "unchanged",
            Outcome::Missing => "missing",
            Outcome::Pruned => "pruned",
            Outcome::Skipped => "skipped",
            Outcome::Refused => "refused",
        }
    }
}

#[derive(Debug)]
pub struct Pulled {
    pub r: DefRef,
    pub outcome: Outcome,
    pub label: Option<String>,
}

#[derive(Debug)]
pub struct PullReport {
    pub defs: Vec<Pulled>,
    pub notes: Vec<String>,
    pub manifest: WriteOutcome,
    /// Under `skip_refused`, why each `Refused` definition was.
    pub refused: Vec<KsError>,
}

impl PullReport {
    pub fn fetched(&self) -> usize {
        self.defs
            .iter()
            .filter(|d| {
                matches!(
                    d.outcome,
                    Outcome::Created | Outcome::Changed | Outcome::Unchanged
                )
            })
            .count()
    }
}

pub async fn pull(
    app: &mut App,
    client: &Client,
    index: &RemoteIndex,
    opts: &PullOptions,
) -> Result<PullReport> {
    let owned = app.definitions()?;
    let (refs, externals) = match &opts.scope {
        Scope::Manifest => (owned.iter().cloned().collect::<Vec<_>>(), BTreeSet::new()),
        Scope::Only(refs) => (refs.clone(), BTreeSet::new()),
        Scope::FromDocumentType(code) => adoption(client, index, code).await?,
        Scope::Exactly { refs, externals } => (refs.clone(), externals.clone()),
    };
    let mut refused = Vec::new();
    let mut plan = Vec::new();
    let remotes = if opts.skip_refused {
        let mut remotes = Vec::new();
        for (r, result) in read::fetch_settled(client, index, &refs, opts.include_drafts).await {
            match result {
                Ok(remote) => remotes.push(remote),
                Err(e) if is_refusal(&e) => {
                    let e = if e.file.is_some() {
                        e
                    } else {
                        e.with_file(r.path())
                    };
                    refused.push(e);
                    plan.push((r, Found::Refused));
                }
                Err(e) => return Err(e),
            }
        }
        remotes
    } else {
        read::fetch(client, index, &refs, opts.include_drafts).await?
    };
    if let Scope::Exactly { refs, .. } = &opts.scope {
        let scope: BTreeSet<&DefRef> = refs.iter().collect();
        for r in owned.iter().filter(|r| !scope.contains(r)) {
            plan.push((r.clone(), Found::OutOfScope));
        }
    }

    let mut defs = owned.clone();
    let mut notes = Vec::new();
    for remote in remotes {
        let r = remote.r;
        match remote.state {
            RemoteState::Present {
                body,
                label,
                notes: n,
                ..
            } => {
                notes.extend(n.into_iter().map(|note| format!("{}: {note}", r.path())));
                defs.insert(r.clone());
                plan.push((r, Found::Write(body, label)));
            }
            RemoteState::NotConfig { source } => {
                notes.push(format!(
                    "{r} is a {source} menu entry, not the app's; skipped"
                ));
                plan.push((r, Found::NotTheApps));
            }
            RemoteState::NoLive { latest } => {
                notes.push(format!(
                    "{r} has no live revision on {} (newest {latest}); pass --include-drafts to pull it",
                    client.env_name()
                ));
                plan.push((r, Found::NotLive));
            }
            RemoteState::Absent => plan.push((r, Found::NotLive)),
        }
    }
    check_case_collisions(&defs)?;

    let mut out = Vec::new();
    for (r, found) in plan {
        let outcome = match found {
            Found::Write(body, label) => {
                // An existing file keeps its member order, so a pull changes
                // only what changed. One that cannot be read is replaced.
                let body = match app.read_definition(&r) {
                    Ok(Some(file)) => {
                        let body = normalise::bindings_in_order_of(r.kind, &body, &file);
                        canonical::in_order_of(&body, &file)
                    }
                    _ => body,
                };
                let outcome = match app.write_definition(&r, &body, opts.dry_run)? {
                    WriteOutcome::Created => Outcome::Created,
                    WriteOutcome::Changed => Outcome::Changed,
                    WriteOutcome::Unchanged => Outcome::Unchanged,
                };
                out.push(Pulled {
                    r,
                    outcome,
                    label: Some(label),
                });
                continue;
            }
            Found::NotTheApps => Outcome::Skipped,
            Found::Refused => Outcome::Refused,
            Found::OutOfScope if opts.prune => {
                app.remove_definition(&r, opts.dry_run)?;
                defs.remove(&r);
                Outcome::Pruned
            }
            Found::OutOfScope => {
                notes.push(format!(
                    "{} is no longer part of this app on {}; kept (--prune removes it)",
                    r.path(),
                    client.env_name()
                ));
                Outcome::Missing
            }
            Found::NotLive if opts.prune && owned.contains(&r) => {
                app.remove_definition(&r, opts.dry_run)?;
                defs.remove(&r);
                Outcome::Pruned
            }
            Found::NotLive => {
                if owned.contains(&r) {
                    notes.push(format!(
                        "{} is not live on {}; kept (--prune removes it)",
                        r.path(),
                        client.env_name()
                    ));
                }
                Outcome::Missing
            }
        };
        out.push(Pulled {
            r,
            outcome,
            label: None,
        });
    }

    app.set_definitions(&defs);
    app.add_externals(&externals)?;
    let manifest = app.save_manifest(opts.dry_run)?;
    Ok(PullReport {
        defs: out,
        notes,
        manifest,
        refused,
    })
}

/// A refusal about one definition, as opposed to a failure of the
/// connection, the credentials or the server.
pub fn is_refusal(e: &KsError) -> bool {
    e.code.starts_with("KS-PULL-") || e.code.starts_with("KS-WSP-")
}

enum Found {
    Write(Value, String),
    NotTheApps,
    NotLive,
    Refused,
    OutOfScope,
}

/// KARF R-4: two keys of one kind that differ only by case cannot share a folder.
fn check_case_collisions(defs: &BTreeSet<DefRef>) -> Result<()> {
    let mut seen: BTreeSet<(Kind, String)> = BTreeSet::new();
    for r in defs {
        if !seen.insert((r.kind, r.key.to_lowercase())) {
            return Err(KsError::new(
                "KS-WSP-005",
                format!(
                    "{r} collides with another {} key that differs only by case",
                    r.kind
                ),
            )
            .with_file(r.path()));
        }
    }
    Ok(())
}

/// FR-PULL-006: what adopting a document type brings, and the menus above its
/// own that are not the app's (as externals).
pub async fn adoption(
    client: &Client,
    index: &RemoteIndex,
    code: &str,
) -> Result<(Vec<DefRef>, BTreeSet<DefRef>)> {
    let type_ref = DefRef::new(Kind::DocumentType, code);
    let row = index.latest(&type_ref).ok_or_else(|| {
        KsError::new(
            "KS-PULL-006",
            format!(
                "there is no document type `{code}` on {}",
                client.env_name()
            ),
        )
        .with_env(client.env_name())
    })?;
    let full = client
        .get(&format!("{}/{}", Kind::DocumentType.route(), row.id))
        .await?;
    let mut refs = vec![type_ref.clone()];
    let key_of = |kind: Kind, id: Option<&str>, field: &str| -> Result<Option<DefRef>> {
        match id {
            None => Ok(None),
            Some(id) => index
                .by_id(kind, id)
                .map(|row| Some(DefRef::new(kind, row.key.clone())))
                .ok_or_else(|| {
                    KsError::new(
                        "KS-PULL-005",
                        format!("{type_ref} references {kind} `{id}`, which is not in the tenant"),
                    )
                    .with_pointer(format!("/{field}"))
                }),
        }
    };
    refs.extend(key_of(
        Kind::Form,
        full.get("formId").and_then(Value::as_str),
        "formId",
    )?);
    let list = key_of(
        Kind::List,
        full.get("listId").and_then(Value::as_str),
        "listId",
    )?;
    refs.extend(list.clone());
    for (i, binding) in full
        .get("workflows")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let id = binding.get("workflowDefinitionId").and_then(Value::as_str);
        let field = format!("workflows/{i}/workflowDefinitionId");
        refs.extend(key_of(Kind::Workflow, id, &field)?);
    }

    let mut externals = BTreeSet::new();
    if let Some(list) = list {
        let route = format!("/lists/{}", list.key);
        let menus: Vec<_> = index
            .refs(Kind::Menu)
            .filter_map(|r| index.latest(r))
            .filter(|row| {
                row.summary.get("routePath").and_then(Value::as_str) == Some(route.as_str())
            })
            .filter(|row| is_config(&row.summary))
            .cloned()
            .collect();
        for menu in menus {
            refs.push(DefRef::new(Kind::Menu, menu.key.clone()));
            // Its parents: the app's when CONFIG, else references it must not own.
            let mut parent = menu
                .summary
                .get("parentMenuId")
                .and_then(Value::as_str)
                .map(str::to_string);
            let mut depth = 0;
            while let Some(id) = parent.take() {
                depth += 1;
                let Some(row) = index.by_id(Kind::Menu, &id) else {
                    break;
                };
                let r = DefRef::new(Kind::Menu, row.key.clone());
                if is_config(&row.summary) {
                    refs.push(r);
                } else {
                    externals.insert(r);
                }
                if depth < 33 {
                    parent = row
                        .summary
                        .get("parentMenuId")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    refs.retain(|r| seen.insert(r.clone()));
    Ok((refs, externals))
}

pub(crate) fn is_config(menu: &Value) -> bool {
    menu.get("source").and_then(Value::as_str) == Some("CONFIG")
}
