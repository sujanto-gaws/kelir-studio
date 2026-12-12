//! `kelir pull --all --out <dir>` (CLI Specification §4.3, FR-PULL-008).
//!
//! Backs up every definition of the five kinds in a tenant. Each document type
//! becomes an app folder, `<dir>/<folder>/`, holding what adopting it brings
//! (FR-PULL-006): so a form, list, workflow or menu that two document types
//! share is in both folders, and each folder validates and applies on its own.
//! What no document type brings goes to `<dir>/unassigned/`, with references
//! to the other folders declared as externals. CORE and PLUGIN menus are
//! Kelir's, not the tenant's, and are not backed up.
//!
//! A second run into the same `<dir>` writes only what changed: a folder is
//! found again by the one document type its manifest lists, so its name stays
//! put. A folder whose document type is gone, and a definition a folder no
//! longer brings, are kept and noted, and removed with `--prune`.
//!
//! One document type's refusal (`KS-PULL-*`, such as a reference with no
//! portable key) fails that folder only, and one definition's refusal in
//! `unassigned/` skips that definition only. A failure of the connection,
//! the credentials or the server stops the backup.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::error::{KsError, Result};
use crate::index::RemoteIndex;
use crate::model::{DefRef, Kind};
use crate::pull::{self, PullOptions, PullReport, Scope, is_config, is_refusal};
use crate::remote::Client;
use crate::workspace::{App, InitOptions, MANIFEST};

/// The folder for definitions no document type brings.
pub const UNASSIGNED: &str = "unassigned";

pub struct BackupOptions {
    pub include_drafts: bool,
    pub prune: bool,
    pub dry_run: bool,
}

#[derive(Debug)]
pub enum FolderOutcome {
    Pulled(PullReport),
    /// The folder's document type was refused; nothing in it was written.
    Failed(KsError),
    /// The folder's document type is no longer in the tenant.
    Stale {
        pruned: bool,
    },
}

#[derive(Debug)]
pub struct Folder {
    /// The folder's name under `<dir>`, which is also a new app's plugin id.
    pub name: String,
    /// The document type it backs up; `None` for `unassigned/`, or for a
    /// stale folder whose manifest names none.
    pub document_type: Option<String>,
    pub outcome: FolderOutcome,
}

impl Folder {
    pub fn failed(&self) -> bool {
        match &self.outcome {
            FolderOutcome::Pulled(report) => !report.refused.is_empty(),
            FolderOutcome::Failed(_) => true,
            FolderOutcome::Stale { .. } => false,
        }
    }
}

#[derive(Debug, Default)]
pub struct BackupReport {
    /// Document types' folders by name, then `unassigned/`, then stale ones.
    pub folders: Vec<Folder>,
}

impl BackupReport {
    pub fn failed(&self) -> bool {
        self.folders.iter().any(Folder::failed)
    }
}

pub async fn backup(
    out: &Path,
    client: &Client,
    index: &RemoteIndex,
    opts: &BackupOptions,
) -> Result<BackupReport> {
    let existing = existing_folders(out)?;
    let mut taken: BTreeSet<String> = existing.iter().map(|(n, _)| n.to_lowercase()).collect();
    taken.insert(UNASSIGNED.into());
    let mut folder_of: BTreeMap<String, String> = BTreeMap::new();
    for (name, app) in &existing {
        if let Some(code) = app.as_ref().and_then(sole_document_type)
            && name != UNASSIGNED
        {
            folder_of.entry(code).or_insert_with(|| name.clone());
        }
    }
    let codes: Vec<String> = index
        .refs(Kind::DocumentType)
        .map(|r| r.key.clone())
        .collect();
    for code in &codes {
        if !folder_of.contains_key(code) {
            let name = unique(&slug(code), &taken);
            taken.insert(name.clone());
            folder_of.insert(code.clone(), name);
        }
    }

    let pull_opts = |scope: Scope, skip_refused: bool| PullOptions {
        scope,
        include_drafts: opts.include_drafts,
        prune: opts.prune,
        dry_run: opts.dry_run,
        skip_refused,
    };
    let mut report = BackupReport::default();
    let mut claimed: BTreeSet<DefRef> = BTreeSet::new();
    let mut used: BTreeSet<String> = BTreeSet::new();
    for code in &codes {
        let name = folder_of[code].clone();
        used.insert(name.clone());
        claimed.insert(DefRef::new(Kind::DocumentType, code.clone()));
        let display = index
            .latest(&DefRef::new(Kind::DocumentType, code.clone()))
            .and_then(|row| row.summary.get("name").and_then(Value::as_str))
            .unwrap_or(code)
            .to_string();
        let result = async {
            let (refs, externals) = pull::adoption(client, index, code).await?;
            claimed.extend(refs.iter().cloned());
            let mut app = open_or_create(&out.join(&name), &name, &display, "DOCUMENT_TYPE")?;
            pull::pull(
                &mut app,
                client,
                index,
                &pull_opts(Scope::Exactly { refs, externals }, false),
            )
            .await
        }
        .await;
        let outcome = match result {
            Ok(r) => FolderOutcome::Pulled(r),
            Err(e) if is_refusal(&e) => FolderOutcome::Failed(e),
            Err(e) => return Err(e),
        };
        report.folders.push(Folder {
            name,
            document_type: Some(code.clone()),
            outcome,
        });
    }
    report.folders.sort_by(|a, b| a.name.cmp(&b.name));

    let (refs, externals) = unassigned(index, &claimed);
    let had_unassigned = existing
        .iter()
        .any(|(n, app)| n == UNASSIGNED && app.is_some());
    if !refs.is_empty() || had_unassigned {
        used.insert(UNASSIGNED.into());
        let root = out.join(UNASSIGNED);
        let outcome = match open_or_create(&root, UNASSIGNED, "Unassigned definitions", "FEATURE") {
            Ok(mut app) => {
                let opts = pull_opts(Scope::Exactly { refs, externals }, true);
                match pull::pull(&mut app, client, index, &opts).await {
                    Ok(r) => FolderOutcome::Pulled(r),
                    Err(e) if is_refusal(&e) => FolderOutcome::Failed(e),
                    Err(e) => return Err(e),
                }
            }
            Err(e) => FolderOutcome::Failed(e),
        };
        report.folders.push(Folder {
            name: UNASSIGNED.into(),
            document_type: None,
            outcome,
        });
    }

    for (name, app) in existing {
        let Some(app) = app else { continue };
        if used.contains(&name) {
            continue;
        }
        let document_type = sole_document_type(&app);
        if opts.prune {
            remove_app(&app, opts.dry_run)?;
        }
        report.folders.push(Folder {
            name,
            document_type,
            outcome: FolderOutcome::Stale { pruned: opts.prune },
        });
    }
    Ok(report)
}

/// The subdirectories of `out`, with the app each holds, if it holds one.
/// A folder whose manifest cannot be read keeps its name taken and is
/// otherwise left alone.
fn existing_folders(out: &Path) -> Result<Vec<(String, Option<App>)>> {
    let entries = match fs::read_dir(out) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(KsError::new(
                "KS-WSP-001",
                format!("{}: {e}", out.display()),
            ));
        }
    };
    let mut folders: Vec<(String, Option<App>)> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| {
            let path = e.path();
            let app = path
                .join(MANIFEST)
                .is_file()
                .then(|| App::open(&path).ok())
                .flatten();
            (e.file_name().to_string_lossy().into_owned(), app)
        })
        .collect();
    folders.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(folders)
}

fn sole_document_type(app: &App) -> Option<String> {
    let defs = app.definitions().ok()?;
    let mut types = defs.iter().filter(|r| r.kind == Kind::DocumentType);
    match (types.next(), types.next()) {
        (Some(only), None) => Some(only.key.clone()),
        _ => None,
    }
}

fn open_or_create(root: &Path, plugin_id: &str, name: &str, category: &str) -> Result<App> {
    if root.join(MANIFEST).is_file() {
        return App::open(root);
    }
    App::create(
        root,
        &InitOptions {
            plugin_id: plugin_id.into(),
            name: Some(name.into()),
            publisher: None,
            category: category.into(),
            force: false,
        },
    )
}

/// What no document type brought: forms, workflows, lists and CONFIG menus.
/// A menu's parent, or a list its route opens, that is in the tenant and not
/// in `unassigned/` is declared external, so the folder validates.
fn unassigned(index: &RemoteIndex, claimed: &BTreeSet<DefRef>) -> (Vec<DefRef>, BTreeSet<DefRef>) {
    let mut refs = Vec::new();
    for kind in [Kind::Form, Kind::Workflow, Kind::List, Kind::Menu] {
        for r in index.refs(kind).filter(|r| !claimed.contains(r)) {
            let config = index.latest(r).is_some_and(|row| is_config(&row.summary));
            if kind != Kind::Menu || config {
                refs.push(r.clone());
            }
        }
    }
    let own: BTreeSet<&DefRef> = refs.iter().collect();
    let mut externals = BTreeSet::new();
    for r in refs.iter().filter(|r| r.kind == Kind::Menu) {
        let Some(row) = index.latest(r) else { continue };
        let parent = row
            .summary
            .get("parentMenuId")
            .and_then(Value::as_str)
            .and_then(|id| index.by_id(Kind::Menu, id))
            .map(|parent| DefRef::new(Kind::Menu, parent.key.clone()));
        let list = row
            .summary
            .get("routePath")
            .and_then(Value::as_str)
            .and_then(|route| route.strip_prefix("/lists/"))
            .map(|key| DefRef::new(Kind::List, key))
            .filter(|list| !index.rows(list).is_empty());
        for target in parent.into_iter().chain(list) {
            if !own.contains(&target) {
                externals.insert(target);
            }
        }
    }
    (refs, externals)
}

/// `--prune` on a stale folder: its definition files and manifest, then
/// the folders they leave empty. Anything else in it is left.
fn remove_app(app: &App, dry_run: bool) -> Result<()> {
    if dry_run {
        return Ok(());
    }
    for r in app.definitions()? {
        app.remove_definition(&r, false)?;
    }
    let manifest = app.root.join(MANIFEST);
    fs::remove_file(&manifest)
        .map_err(|e| KsError::new("KS-WSP-001", format!("{}: {e}", manifest.display())))?;
    for kind in Kind::ALL {
        let _ = fs::remove_dir(app.root.join(kind.folder()));
    }
    let _ = fs::remove_dir(&app.root);
    Ok(())
}

/// A document type's code as a plugin id and folder name: `PR` → `pr`,
/// `PO_LOCAL` → `po-local` (`^[a-z][a-z0-9-]*$`, at most 60).
pub fn slug(code: &str) -> String {
    let mut s = String::new();
    for c in code.chars().map(|c| c.to_ascii_lowercase()) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            s.push(c);
        } else if !s.is_empty() && !s.ends_with('-') {
            s.push('-');
        }
    }
    if !s.starts_with(|c: char| c.is_ascii_lowercase()) {
        s = format!("type-{s}");
    }
    s.truncate(56);
    while s.ends_with('-') {
        s.pop();
    }
    s
}

/// `base`, or `base-2`, `base-3`… if taken (case ignored).
fn unique(base: &str, taken: &BTreeSet<String>) -> String {
    if !taken.contains(base) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|name| !taken.contains(name))
        .expect("an unbounded range finds one")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_plugin_ids() {
        assert_eq!(slug("PR"), "pr");
        assert_eq!(slug("PO_LOCAL"), "po-local");
        assert_eq!(slug("__A..B__"), "a-b");
        assert_eq!(slug("2024-REQ"), "type-2024-req");
        assert_eq!(slug("___"), "type");
        assert_eq!(slug(&"X".repeat(80)).len(), 56);
    }

    #[test]
    fn unique_suffixes_a_taken_name() {
        let taken = BTreeSet::from(["pr".to_string(), "pr-2".to_string()]);
        assert_eq!(unique("pr", &taken), "pr-3");
        assert_eq!(unique("po", &taken), "po");
    }
}
