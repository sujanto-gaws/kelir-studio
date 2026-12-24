//! The app as files: its root, its manifest and its definition files (KARF §2, §3, §5).

use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::canonical;
use crate::error::{KsError, Result};
use crate::model::{DefRef, Kind, is_portable_key};
use crate::range::Range;

pub const MANIFEST: &str = "plugin.json";

/// What writing a file did, or would do under `--dry-run`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteOutcome {
    Created,
    Changed,
    Unchanged,
}

#[derive(Debug)]
pub struct App {
    pub root: PathBuf,
    manifest: Map<String, Value>,
}

impl App {
    /// This app with another manifest, such as an earlier one.
    pub(crate) fn with_manifest(&self, manifest: Map<String, Value>) -> App {
        App {
            root: self.root.clone(),
            manifest,
        }
    }

    /// KARF R-1: the nearest directory at or above `start` holding `plugin.json`.
    pub fn find(start: &Path) -> Result<App> {
        App::open(&find_root(start)?)
    }

    pub fn open(root: &Path) -> Result<App> {
        let path = root.join(MANIFEST);
        let text = fs::read_to_string(&path).map_err(|e| io_error(&path, e))?;
        let value: Value = serde_json::from_str(&text).map_err(|e| {
            KsError::new("KS-WSP-010", format!("`{MANIFEST}` is not JSON: {e}")).with_file(MANIFEST)
        })?;
        let Value::Object(manifest) = value else {
            return Err(
                KsError::new("KS-WSP-010", format!("`{MANIFEST}` is not a JSON object"))
                    .with_file(MANIFEST),
            );
        };
        let app = App {
            root: root.to_path_buf(),
            manifest,
        };
        app.plugin_id()?;
        app.definitions()?;
        app.externals()?;
        Ok(app)
    }

    /// An app that is only its manifest, such as a package's (KARF §7).
    pub fn from_manifest(manifest: Map<String, Value>) -> Result<App> {
        let app = App {
            root: PathBuf::new(),
            manifest,
        };
        app.plugin_id()?;
        app.definitions()?;
        app.externals()?;
        Ok(app)
    }

    /// A new app at `root` that exists only in memory until something is
    /// written: `save_manifest` creates `plugin.json`.
    pub fn create(root: &Path, opts: &InitOptions) -> Result<App> {
        let Value::Object(manifest) = skeleton_manifest(opts)? else {
            unreachable!("the skeleton is an object")
        };
        Ok(App {
            root: root.to_path_buf(),
            manifest,
        })
    }

    pub fn manifest(&self) -> Value {
        Value::Object(self.manifest.clone())
    }

    /// Replaces everything but `definitions`, which follows the files (R-7).
    pub fn set_manifest(&mut self, mut manifest: Map<String, Value>) {
        match self.manifest.remove("definitions") {
            Some(own) => manifest.insert("definitions".into(), own),
            None => manifest.remove("definitions"),
        };
        self.manifest = manifest;
    }

    pub fn plugin_id(&self) -> Result<&str> {
        self.manifest
            .get("pluginId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                KsError::new("KS-WSP-012", "the manifest has no `pluginId`").with_file(MANIFEST)
            })
    }

    pub fn version(&self) -> Option<&str> {
        self.manifest.get("version").and_then(Value::as_str)
    }

    /// The manifest's `kelirVersion` range, if it sets one.
    pub fn kelir_version(&self) -> Result<Option<Range>> {
        match self.manifest.get("kelirVersion") {
            None => Ok(None),
            Some(Value::String(s)) => Range::parse(s)
                .map(Some)
                .map_err(|e| e.with_file(MANIFEST).with_pointer("/kelirVersion")),
            Some(_) => Err(KsError::new("KS-WSP-012", "`kelirVersion` is not a string")
                .with_file(MANIFEST)
                .with_pointer("/kelirVersion")),
        }
    }

    /// KARF §3.3: the definitions the app owns.
    pub fn definitions(&self) -> Result<BTreeSet<DefRef>> {
        let mut out = BTreeSet::new();
        let Some(defs) = self.manifest.get("definitions") else {
            return Ok(out);
        };
        let Value::Object(defs) = defs else {
            return Err(malformed("/definitions", "is not an object"));
        };
        for (field, keys) in defs {
            let Some(kind) = Kind::ALL.into_iter().find(|k| k.manifest_field() == field) else {
                return Err(malformed(
                    &format!("/definitions/{field}"),
                    "is not a definition kind",
                ));
            };
            let Value::Array(keys) = keys else {
                return Err(malformed(
                    &format!("/definitions/{field}"),
                    "is not an array",
                ));
            };
            for (i, key) in keys.iter().enumerate() {
                let Some(key) = key.as_str() else {
                    return Err(malformed(
                        &format!("/definitions/{field}/{i}"),
                        "is not a string",
                    ));
                };
                // A key is a file's name here, and files are read, written
                // and removed by it: one that is no file name (KARF R-3) could
                // name a file outside the app.
                if !is_portable_key(key) {
                    return Err(KsError::new(
                        "KS-WSP-004",
                        format!(
                            "the manifest lists the {kind} `{}`, which cannot be a file's name",
                            key.escape_debug()
                        ),
                    )
                    .with_file(MANIFEST)
                    .with_pointer(format!("/definitions/{field}/{i}")));
                }
                out.insert(DefRef::new(kind, key));
            }
        }
        Ok(out)
    }

    /// KARF §3.4: definitions the app references but does not own.
    pub fn externals(&self) -> Result<BTreeSet<DefRef>> {
        let mut out = BTreeSet::new();
        let Some(externals) = self.manifest.get("externals") else {
            return Ok(out);
        };
        let Value::Array(items) = externals else {
            return Err(malformed("/externals", "is not an array"));
        };
        for (i, item) in items.iter().enumerate() {
            let kind = item
                .get("kind")
                .and_then(Value::as_str)
                .and_then(Kind::from_external_name);
            let key = item.get("key").and_then(Value::as_str);
            match (kind, key) {
                (Some(kind), Some(key)) => {
                    out.insert(DefRef::new(kind, key));
                }
                _ => {
                    return Err(malformed(
                        &format!("/externals/{i}"),
                        "needs a `kind` (form, workflow, documentType, list, menu) and a `key`",
                    ));
                }
            }
        }
        Ok(out)
    }

    /// Replaces `definitions`, sorted by byte order without duplicates (R-6).
    pub fn set_definitions(&mut self, defs: &BTreeSet<DefRef>) {
        let mut out = Map::new();
        for kind in Kind::ALL {
            let keys: Vec<Value> = defs
                .iter()
                .filter(|r| r.kind == kind)
                .map(|r| json!(r.key))
                .collect();
            if !keys.is_empty() {
                out.insert(kind.manifest_field().into(), Value::Array(keys));
            }
        }
        self.manifest
            .insert("definitions".into(), Value::Object(out));
    }

    /// Adds externals not yet listed, keeping the ones there.
    pub fn add_externals(&mut self, add: &BTreeSet<DefRef>) -> Result<()> {
        let have = self.externals()?;
        let new: Vec<&DefRef> = add.iter().filter(|r| !have.contains(r)).collect();
        if new.is_empty() {
            return Ok(());
        }
        let items = self
            .manifest
            .entry("externals")
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Value::Array(items) = items {
            for r in new {
                items.push(json!({ "kind": r.kind.external_name(), "key": r.key }));
            }
        }
        Ok(())
    }

    /// Writes the manifest in canonical form if its bytes change.
    pub fn save_manifest(&self, dry_run: bool) -> Result<WriteOutcome> {
        let bytes = canonical::to_bytes(None, &Value::Object(self.manifest.clone()));
        write_if_changed(&self.root.join(MANIFEST), &bytes, dry_run)
    }

    pub fn definition_path(&self, r: &DefRef) -> PathBuf {
        self.root
            .join(r.kind.folder())
            .join(format!("{}.json", r.key.to_lowercase()))
    }

    /// A definition file's content, without `$schema`; `None` when there is no file.
    pub fn read_definition(&self, r: &DefRef) -> Result<Option<Value>> {
        let path = self.definition_path(r);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io_error(&path, e)),
        };
        let mut value: Value = serde_json::from_str(&text).map_err(|e| {
            KsError::new("KS-WSP-010", format!("not JSON: {e}")).with_file(r.path())
        })?;
        match value.as_object_mut() {
            Some(obj) => {
                obj.remove("$schema");
            }
            None => {
                return Err(KsError::new(
                    "KS-WSP-010",
                    "a definition file must hold a JSON object",
                )
                .with_file(r.path()));
            }
        }
        Ok(Some(value))
    }

    /// The `$schema` a definition file holds, which [`App::read_definition`]
    /// leaves out: an editor's hint, and the file's own (KARF §5).
    pub fn schema_hint(&self, r: &DefRef) -> Option<Value> {
        let text = fs::read_to_string(self.definition_path(r)).ok()?;
        let file: Value = serde_json::from_str(&text).ok()?;
        file.get("$schema").cloned()
    }

    /// Writes a definition in canonical form, only if its bytes differ
    /// (FR-PULL-004). A `$schema` the file holds stays, unless `body` has one.
    pub fn write_definition(
        &self,
        r: &DefRef,
        body: &Value,
        dry_run: bool,
    ) -> Result<WriteOutcome> {
        match (self.schema_hint(r), body.as_object()) {
            (Some(hint), Some(members)) if !members.contains_key("$schema") => {
                let mut with = Map::new();
                with.insert("$schema".into(), hint);
                with.extend(members.clone());
                write_definition(&self.root, r, &Value::Object(with), dry_run)
            }
            _ => write_definition(&self.root, r, body, dry_run),
        }
    }

    /// Writes local, uncommitted tool data under `.kelir/` (KARF R-5).
    pub fn write_local(&self, name: &str, value: &Value) -> Result<()> {
        let path = self.root.join(".kelir").join(name);
        write_if_changed(&path, &canonical::to_bytes(None, value), false).map(drop)
    }

    /// Deletes a definition file; `false` when there was none.
    pub fn remove_definition(&self, r: &DefRef, dry_run: bool) -> Result<bool> {
        let path = self.definition_path(r);
        if !path.exists() {
            return Ok(false);
        }
        if !dry_run {
            fs::remove_file(&path).map_err(|e| io_error(&path, e))?;
        }
        Ok(true)
    }
}

/// [`App::write_definition`] for an app whose manifest does not load.
pub fn write_definition(
    root: &Path,
    r: &DefRef,
    body: &Value,
    dry_run: bool,
) -> Result<WriteOutcome> {
    let bytes = canonical::to_bytes(Some(r.kind), body);
    write_if_changed(&root.join(r.path()), &bytes, dry_run)
}

fn malformed(pointer: &str, why: &str) -> KsError {
    KsError::new("KS-WSP-012", format!("the manifest's `{pointer}` {why}"))
        .with_file(MANIFEST)
        .with_pointer(pointer)
}

/// KARF R-1 without reading the manifest: the nearest directory at or above
/// `start` holding `plugin.json`. `validate` uses it so that a broken
/// manifest is reported rather than refused.
pub fn find_root(start: &Path) -> Result<PathBuf> {
    let start = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    start
        .ancestors()
        .find(|dir| dir.join(MANIFEST).is_file())
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            KsError::new(
                "KS-USAGE-002",
                format!("no `{MANIFEST}` at or above {}", start.display()),
            )
            .with_hint("run this inside an app, pass --root, or create one with `kelir init`")
        })
}

/// Whether `path`, with every link followed, is in the app at `root`. What does
/// not exist is judged by the nearest folder that does.
pub fn is_inside(root: &Path, path: &Path) -> bool {
    let Ok(root) = root.canonicalize() else {
        return false;
    };
    for at in path.ancestors() {
        match at.canonicalize() {
            Ok(real) => return real.starts_with(&root),
            // A link that leads nowhere would be followed by a write.
            Err(_) if at.symlink_metadata().is_ok() => return false,
            Err(_) => {}
        }
    }
    false
}

fn write_if_changed(path: &Path, bytes: &[u8], dry_run: bool) -> Result<WriteOutcome> {
    let outcome = match fs::read(path) {
        Ok(existing) if existing == bytes => return Ok(WriteOutcome::Unchanged),
        Ok(_) => WriteOutcome::Changed,
        Err(e) if e.kind() == ErrorKind::NotFound => WriteOutcome::Created,
        Err(e) => return Err(io_error(path, e)),
    };
    if !dry_run {
        write_atomically(path, bytes)?;
    }
    Ok(outcome)
}

/// FR-WSP-004: a temporary file beside the target, then a rename, so a reader
/// never sees half a file.
fn write_atomically(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(|e| io_error(dir, e))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    fs::write(&temp, bytes).map_err(|e| io_error(&temp, e))?;
    fs::rename(&temp, path).map_err(|e| {
        let _ = fs::remove_file(&temp);
        io_error(path, e)
    })
}

/// What `kelir fmt` found (FR-WSP-005).
#[derive(Debug, Default)]
pub struct FmtReport {
    /// Files that were, or under `--check` would be, rewritten.
    pub changed: Vec<String>,
    /// Files that could not be read as JSON, left alone.
    pub errors: Vec<KsError>,
}

/// Rewrites the manifest, the app's environments file and every definition
/// file in canonical form (KARF §4). `only`, when given, limits it to those
/// paths, relative to the root with `/` separators.
pub fn fmt(root: &Path, check: bool, only: Option<&BTreeSet<String>>) -> Result<FmtReport> {
    let mut files: Vec<(String, Option<Kind>)> = vec![(MANIFEST.into(), None)];
    if root.join(crate::envs::ENVS_FILE).is_file() {
        files.push((crate::envs::ENVS_FILE.into(), None));
    }
    for kind in Kind::ALL {
        let Ok(entries) = fs::read_dir(root.join(kind.folder())) else {
            continue;
        };
        let mut names: Vec<String> = entries
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".json"))
            .collect();
        names.sort();
        files.extend(
            names
                .into_iter()
                .map(|n| (format!("{}/{n}", kind.folder()), Some(kind))),
        );
    }
    let mut report = FmtReport::default();
    for (rel, kind) in files {
        if only.is_some_and(|only| !only.contains(&rel)) {
            continue;
        }
        let path = root.join(&rel);
        let bytes = fs::read(&path).map_err(|e| io_error(&path, e))?;
        let value: Value = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(e) => {
                report
                    .errors
                    .push(KsError::new("KS-WSP-010", format!("not JSON: {e}")).with_file(rel));
                continue;
            }
        };
        let canonical = canonical::to_bytes(kind, &value);
        if canonical != bytes {
            if !check {
                write_atomically(&path, &canonical)?;
            }
            report.changed.push(rel);
        }
    }
    Ok(report)
}

fn io_error(path: &Path, e: std::io::Error) -> KsError {
    KsError::new("KS-WSP-001", format!("{}: {e}", path.display()))
}

/// `kelir init` (CLI Specification §4.1).
pub struct InitOptions {
    pub plugin_id: String,
    pub name: Option<String>,
    pub publisher: Option<String>,
    pub category: String,
    pub force: bool,
}

/// `plugin.json` for a new app, with an empty `definitions`.
fn skeleton_manifest(opts: &InitOptions) -> Result<Value> {
    let id = &opts.plugin_id;
    let id_ok = id.len() <= 60
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !id_ok {
        return Err(KsError::new(
            "KS-USAGE-004",
            format!(
                "`{id}` is not a plugin id: lower-case letters, digits and `-`, starting with a letter, at most 60"
            ),
        ));
    }
    if !matches!(opts.category.as_str(), "DOCUMENT_TYPE" | "FEATURE") {
        return Err(KsError::new(
            "KS-USAGE-004",
            format!(
                "`{}` is not a category: DOCUMENT_TYPE or FEATURE",
                opts.category
            ),
        ));
    }
    Ok(json!({
        "category": opts.category,
        "definitions": {},
        "kelirVersion": ">=1.0.0 <2.0.0",
        "manifestVersion": "1.1.0",
        "name": opts.name.clone().unwrap_or_else(|| id.clone()),
        "pluginId": id,
        "publisher": opts.publisher.clone().unwrap_or_else(|| "unknown".into()),
        "version": "0.1.0",
    }))
}

/// Creates the KARF skeleton in `dir` (KARF §2), with an empty `definitions`.
pub fn init(dir: &Path, opts: &InitOptions) -> Result<()> {
    let manifest = skeleton_manifest(opts)?;
    // `--force` is for a folder that holds something else, such as a new
    // repository's README. It adds the skeleton and replaces nothing.
    if dir.join(MANIFEST).symlink_metadata().is_ok() {
        return Err(KsError::new(
            "KS-USAGE-003",
            format!("{} is an app already: it has a {MANIFEST}", dir.display()),
        ));
    }
    if dir.exists() {
        let mut entries = fs::read_dir(dir).map_err(|e| io_error(dir, e))?;
        if entries.next().is_some() && !opts.force {
            return Err(
                KsError::new("KS-USAGE-003", format!("{} is not empty", dir.display()))
                    .with_hint("pass --force to write the skeleton anyway"),
            );
        }
    }
    for kind in Kind::ALL {
        let folder = dir.join(kind.folder());
        fs::create_dir_all(&folder).map_err(|e| io_error(&folder, e))?;
    }
    // A shared file above, in a repository of several apps, is left to serve.
    let abs = dir.canonicalize().map_err(|e| io_error(dir, e))?;
    if crate::envs::find(&abs).is_none() {
        let envs = json!({ "environments": {}, "version": 1 });
        write_if_changed(
            &dir.join(crate::envs::ENVS_FILE),
            &canonical::to_bytes(None, &envs),
            false,
        )?;
    }
    write_if_changed(
        &dir.join(MANIFEST),
        &canonical::to_bytes(None, &manifest),
        false,
    )?;
    add_lines(&dir.join(".gitattributes"), &["* text=auto eol=lf"])?;
    add_lines(&dir.join(".gitignore"), &["/dist/", "*.kelir", ".kelir/"])?;
    Ok(())
}

/// Adds to a file of lines those it lacks, and keeps the ones it has.
fn add_lines(path: &Path, lines: &[&str]) -> Result<()> {
    let mut text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(e) => return Err(io_error(path, e)),
    };
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    for line in lines {
        if !text.lines().any(|l| l.trim() == *line) {
            text.push_str(line);
            text.push('\n');
        }
    }
    write_if_changed(path, text.as_bytes(), false).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        init(
            dir.path(),
            &InitOptions {
                plugin_id: "demo".into(),
                name: None,
                publisher: Some("GAWS IT".into()),
                category: "FEATURE".into(),
                force: false,
            },
        )
        .unwrap();
        let app = App::open(dir.path()).unwrap();
        (dir, app)
    }

    #[test]
    fn init_writes_a_canonical_manifest_with_no_definitions() {
        let (dir, app) = app();
        let text = fs::read_to_string(dir.path().join(MANIFEST)).unwrap();
        assert!(text.starts_with("{\n  \"category\": \"FEATURE\",\n  \"definitions\": {},\n"));
        assert_eq!(app.plugin_id().unwrap(), "demo");
        assert!(app.definitions().unwrap().is_empty());
        assert_eq!(
            app.kelir_version().unwrap().unwrap().to_string(),
            ">=1.0.0 <2.0.0"
        );
    }

    #[test]
    fn init_refuses_a_non_empty_directory_and_a_bad_id() {
        let (dir, _) = app();
        let opts = InitOptions {
            plugin_id: "demo".into(),
            name: None,
            publisher: None,
            category: "FEATURE".into(),
            force: false,
        };
        assert_eq!(init(dir.path(), &opts).unwrap_err().code, "KS-USAGE-003");
        let bad = InitOptions {
            plugin_id: "Demo".into(),
            ..opts
        };
        assert_eq!(
            init(&dir.path().join("x"), &bad).unwrap_err().code,
            "KS-USAGE-004"
        );
    }

    #[test]
    fn a_forced_init_adds_the_skeleton_and_replaces_nothing() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("README.md"), "mine\n").unwrap();
        fs::write(dir.path().join(".gitignore"), "node_modules/\n*.kelir").unwrap();
        fs::write(dir.path().join(".gitattributes"), "*.png binary\n").unwrap();
        let opts = InitOptions {
            plugin_id: "demo".into(),
            name: None,
            publisher: None,
            category: "FEATURE".into(),
            force: true,
        };
        init(dir.path(), &opts).unwrap();
        let read = |name: &str| fs::read_to_string(dir.path().join(name)).unwrap();
        assert_eq!(read("README.md"), "mine\n");
        assert_eq!(
            read(".gitignore"),
            "node_modules/\n*.kelir\n/dist/\n.kelir/\n"
        );
        assert_eq!(read(".gitattributes"), "*.png binary\n* text=auto eol=lf\n");

        // An app is not made again over itself, forced or not.
        let mut app = App::open(dir.path()).unwrap();
        app.set_definitions(&BTreeSet::from([DefRef::new(Kind::Menu, "m")]));
        app.save_manifest(false).unwrap();
        let before = read(MANIFEST);
        assert_eq!(init(dir.path(), &opts).unwrap_err().code, "KS-USAGE-003");
        assert_eq!(read(MANIFEST), before);
    }

    #[test]
    fn writing_the_same_definition_twice_changes_nothing() {
        let (_dir, app) = app();
        let r = DefRef::new(Kind::List, "My_List");
        let body = json!({ "listKey": "My_List", "title": "T", "columns": [], "filters": [] });
        assert_eq!(
            app.write_definition(&r, &body, false).unwrap(),
            WriteOutcome::Created
        );
        assert!(app.root.join("lists/my_list.json").is_file());
        assert_eq!(
            app.write_definition(&r, &body, false).unwrap(),
            WriteOutcome::Unchanged
        );
        let changed = json!({ "listKey": "My_List", "title": "U", "columns": [], "filters": [] });
        assert_eq!(
            app.write_definition(&r, &changed, true).unwrap(),
            WriteOutcome::Changed
        );
        assert_eq!(
            app.read_definition(&r).unwrap().unwrap(),
            body,
            "dry run wrote nothing"
        );
    }

    #[test]
    fn definitions_round_trip_through_the_manifest_sorted() {
        let (_dir, mut app) = app();
        let defs: BTreeSet<DefRef> = [
            DefRef::new(Kind::Menu, "b"),
            DefRef::new(Kind::Menu, "a"),
            DefRef::new(Kind::DocumentType, "PR"),
        ]
        .into();
        app.set_definitions(&defs);
        let externals: BTreeSet<DefRef> = [
            DefRef::new(Kind::Menu, "root"),
            DefRef::new(Kind::DocumentType, "INVOICE"),
        ]
        .into();
        app.add_externals(&externals).unwrap();
        assert_eq!(app.save_manifest(false).unwrap(), WriteOutcome::Changed);
        let reopened = App::open(&app.root).unwrap();
        assert_eq!(reopened.definitions().unwrap(), defs);
        assert_eq!(reopened.externals().unwrap(), externals);
        let text = fs::read_to_string(app.root.join(MANIFEST)).unwrap();
        // An external's kind as PMS 1.1.0 spells it, which the app validates with.
        assert!(text.contains("\"kind\": \"documentType\""), "{text}");
        let refused: Vec<_> = crate::validate::validate(&app.root)
            .violations
            .into_iter()
            .filter(|v| v.pointer.starts_with("/externals"))
            .collect();
        assert!(refused.is_empty(), "{refused:?}");
        assert!(text.contains("\"documentTypes\": [\n      \"PR\"\n    ],\n    \"menus\": [\n      \"a\",\n      \"b\"\n    ]"));
    }

    #[test]
    fn init_makes_a_folder_per_kind_and_an_empty_environments_file() {
        let (dir, _) = app();
        for kind in Kind::ALL {
            assert!(dir.path().join(kind.folder()).is_dir(), "{}", kind.folder());
        }
        assert_eq!(
            fs::read_to_string(dir.path().join("kelir.envs.json")).unwrap(),
            "{\n  \"environments\": {},\n  \"version\": 1\n}\n"
        );
    }

    #[test]
    fn init_leaves_a_shared_environments_file_to_serve() {
        let repo = tempfile::tempdir().unwrap();
        fs::write(repo.path().join("kelir.envs.json"), "{}").unwrap();
        let opts = InitOptions {
            plugin_id: "demo".into(),
            name: None,
            publisher: None,
            category: "FEATURE".into(),
            force: false,
        };
        init(&repo.path().join("apps").join("demo"), &opts).unwrap();
        assert!(!repo.path().join("apps/demo/kelir.envs.json").exists());
    }

    #[test]
    fn fmt_rewrites_what_is_not_canonical_and_check_writes_nothing() {
        let (dir, _) = app();
        let messy = r#"{"title": "T", "listKey": "l", "columns": [], "filters": []}"#;
        fs::write(dir.path().join("lists/l.json"), messy).unwrap();
        fs::write(dir.path().join("forms/broken.json"), "{").unwrap();

        let report = fmt(dir.path(), true, None).unwrap();
        assert_eq!(report.changed, vec!["lists/l.json".to_string()]);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(report.errors[0].file.as_deref(), Some("forms/broken.json"));
        assert_eq!(
            fs::read_to_string(dir.path().join("lists/l.json")).unwrap(),
            messy
        );

        let report = fmt(dir.path(), false, None).unwrap();
        assert_eq!(report.changed, vec!["lists/l.json".to_string()]);
        let text = fs::read_to_string(dir.path().join("lists/l.json")).unwrap();
        assert!(text.starts_with("{\n  \"columns\": [],\n"));
        assert!(fmt(dir.path(), true, None).unwrap().changed.is_empty());
        let leftovers: Vec<_> = fs::read_dir(dir.path().join("lists")).unwrap().collect();
        assert_eq!(leftovers.len(), 1, "no temporary file is left behind");
    }

    #[test]
    fn find_walks_up_to_the_app_root() {
        let (dir, _) = app();
        let nested = dir.path().join("forms");
        fs::create_dir_all(&nested).unwrap();
        let found = App::find(&nested).unwrap();
        assert_eq!(found.root, dir.path().canonicalize().unwrap());
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(App::find(empty.path()).unwrap_err().code, "KS-USAGE-002");
    }

    #[test]
    fn a_schema_hint_is_stripped_on_read() {
        let (_dir, app) = app();
        let r = DefRef::new(Kind::Menu, "m");
        fs::create_dir_all(app.root.join("menus")).unwrap();
        fs::write(
            app.definition_path(&r),
            r#"{"$schema": "x", "menuKey": "m"}"#,
        )
        .unwrap();
        assert_eq!(
            app.read_definition(&r).unwrap().unwrap(),
            json!({ "menuKey": "m" })
        );
    }
}
