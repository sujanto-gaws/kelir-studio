//! `kelir pull` (CLI Specification §4.3, FR-PULL-001..007).
//!
//! Everything is read and normalised before anything is written, so a refusal
//! leaves the working tree as it was. Only files whose canonical bytes change
//! are written (FR-PULL-004).

use std::collections::BTreeSet;

use serde_json::Value;

use crate::error::{KsError, Result};
use crate::index::RemoteIndex;
use crate::model::{DefRef, Kind};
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
}

pub struct PullOptions {
    pub scope: Scope,
    pub include_drafts: bool,
    pub prune: bool,
    pub dry_run: bool,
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
        Scope::FromDocumentType(code) => adopt(client, index, code).await?,
    };
    let remotes = read::fetch(client, index, &refs, opts.include_drafts).await?;

    let mut defs = owned.clone();
    let mut notes = Vec::new();
    let mut plan = Vec::new();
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
    })
}

enum Found {
    Write(Value, String),
    NotTheApps,
    NotLive,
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
async fn adopt(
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

fn is_config(menu: &Value) -> bool {
    menu.get("source").and_then(Value::as_str) == Some("CONFIG")
}
