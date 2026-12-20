//! Adding and removing definitions, with the manifest kept in step (KARF R-7):
//! `kelir new` and the studio's navigator.

use serde_json::{Value, json};

use crate::error::{KsError, Result};
use crate::model::{DefRef, Kind, is_portable_key};
use crate::plan;
use crate::validate::{self, Severity};
use crate::workspace::{App, MANIFEST};

/// Creates `r` as a minimal valid file, or as a copy of `from` under its own
/// key, and lists it in the manifest. Returns what the file holds.
pub fn create(app: &mut App, r: &DefRef, from: Option<&DefRef>) -> Result<Value> {
    if !is_portable_key(&r.key) {
        return Err(KsError::new(
            "KS-WSP-004",
            format!("`{}` cannot be a portable file name (KARF R-3)", r.key),
        )
        .with_hint("letters, digits, `_`, `-` and `.`, at most 64"));
    }
    let mut definitions = app.definitions()?;
    // Two keys that differ only by case would share a file (KARF R-4).
    let same =
        |other: &&DefRef| other.kind == r.kind && other.key.to_lowercase() == r.key.to_lowercase();
    if let Some(external) = app.externals()?.iter().find(same) {
        return Err(KsError::new(
            "KS-USAGE-009",
            format!("{external} is external to this app"),
        ));
    }
    let listed = definitions.iter().find(same);
    if listed.is_some_and(|other| other != r) || app.definition_path(r).symlink_metadata().is_ok() {
        return Err(KsError::new(
            "KS-USAGE-013",
            format!("{} already exists", listed.unwrap_or(r)),
        )
        .with_file(r.path()));
    }
    let body = match from {
        Some(from) => copy(app, r, from)?,
        None => {
            let body = skeleton(r);
            check_key(app, r, &body)?;
            body
        }
    };
    app.write_definition(r, &body, false)?;
    definitions.insert(r.clone());
    app.set_definitions(&definitions);
    app.save_manifest(false)?;
    Ok(body)
}

/// Takes `r` off the manifest and deletes its file. Git keeps both.
pub fn remove(app: &mut App, r: &DefRef) -> Result<()> {
    let mut definitions = app.definitions()?;
    definitions.retain(|other| other.path() != r.path());
    app.set_definitions(&definitions);
    // First the manifest: stopped in between, nothing is lost.
    app.save_manifest(false)?;
    app.remove_definition(r, false).map(drop)
}

/// What [`rename`] did, or would do.
#[derive(Debug, PartialEq, Eq)]
pub struct Renamed {
    pub to: DefRef,
    /// Paths written or deleted, `plugin.json` among them.
    pub changed: Vec<String>,
}

/// Renames `r` to `new_key` in its own file, in every file that refers to it
/// and in the manifest (FR-WSP-007). Reads every file it needs before it
/// writes any, so a refusal changes nothing.
pub fn rename(app: &mut App, r: &DefRef, new_key: &str, dry_run: bool) -> Result<Renamed> {
    let to = DefRef::new(r.kind, new_key);
    let mut definitions = app.definitions()?;
    let Some(from) = definitions.iter().find(|d| d.path() == r.path()).cloned() else {
        if let Some(external) = app.externals()?.into_iter().find(|e| e.path() == r.path()) {
            return Err(KsError::new(
                "KS-USAGE-009",
                format!("{external} is external to this app"),
            ));
        }
        return Err(KsError::new("KS-USAGE-014", format!("there is no {r}")).with_file(r.path()));
    };
    if from.key == to.key {
        return Err(KsError::new(
            "KS-USAGE-016",
            format!("{from} is already called that"),
        ));
    }
    if !is_portable_key(&to.key) {
        return Err(KsError::new(
            "KS-WSP-004",
            format!("`{}` cannot be a portable file name (KARF R-3)", to.key),
        )
        .with_hint("letters, digits, `_`, `-` and `.`, at most 64"));
    }
    // Only the case may change: then it stays the same file.
    let same_file = to.path() == from.path();
    if let Some(external) = app.externals()?.into_iter().find(|e| e.path() == to.path()) {
        return Err(KsError::new(
            "KS-USAGE-009",
            format!("{external} is external to this app"),
        ));
    }
    let taken = definitions
        .iter()
        .find(|d| d.path() == to.path() && **d != from);
    if taken.is_some() || (!same_file && app.definition_path(&to).symlink_metadata().is_ok()) {
        return Err(KsError::new(
            "KS-USAGE-013",
            format!("{} already exists", taken.unwrap_or(&to)),
        )
        .with_file(to.path()));
    }

    let before = app.read_definition(&from)?.ok_or_else(|| {
        KsError::new("KS-USAGE-014", format!("there is no {from}")).with_file(from.path())
    })?;
    let mut body = before.clone();
    body[to.kind.key_field()] = json!(to.key);
    if let (Some(field), Some(definition)) = (
        inner_key(to.kind),
        body.get_mut("definition").and_then(Value::as_object_mut),
    ) && definition.contains_key(field)
    {
        definition.insert(field.into(), json!(to.key));
    }
    check_new_key(app, &from, &before, &to, &body)?;
    // The file moves whole, its editor's hint with it.
    if let (Some(hint), Some(members)) = (app.schema_hint(&from), body.as_object_mut()) {
        members.insert("$schema".into(), hint);
    }

    let mut writes = vec![(to.clone(), body)];
    for other in definitions
        .iter()
        .filter(|d| **d != from && refers_to(d.kind, from.kind))
    {
        let Some(mut body) = app
            .read_definition(other)
            .map_err(|e| e.with_hint("make it JSON first: it may refer to what is renamed"))?
        else {
            continue;
        };
        if repoint(other.kind, &mut body, &from, &to.key) {
            writes.push((other.clone(), body));
        }
    }

    let mut changed: Vec<String> = writes.iter().map(|(d, _)| d.path()).collect();
    changed.push(MANIFEST.into());
    if !same_file {
        changed.push(from.path());
    }
    changed.sort();
    if dry_run {
        return Ok(Renamed { to, changed });
    }
    // The new file first and the old one last: stopped in between, both are
    // on disk and git shows how far it went.
    for (d, body) in &writes {
        app.write_definition(d, body, false)?;
    }
    definitions.remove(&from);
    definitions.insert(to.clone());
    app.set_definitions(&definitions);
    app.save_manifest(false)?;
    if !same_file {
        app.remove_definition(&from, false)?;
    }
    Ok(Renamed { to, changed })
}

/// Which kinds can name a `target` (System Design §3.1, KARF R-27).
fn refers_to(kind: Kind, target: Kind) -> bool {
    match kind {
        Kind::DocumentType => matches!(target, Kind::Form | Kind::List | Kind::Workflow),
        Kind::Menu => matches!(target, Kind::Menu | Kind::List),
        _ => false,
    }
}

/// Points `body`'s references to `from` at `key`. True when one was.
fn repoint(kind: Kind, body: &mut Value, from: &DefRef, key: &str) -> bool {
    let mut changed = false;
    for (pointer, target) in plan::refs_of(kind, body) {
        if target == *from
            && let Some(at) = body.pointer_mut(&pointer)
        {
            *at = json!(key);
            changed = true;
        }
    }
    if kind == Kind::Menu && from.kind == Kind::List {
        let route = format!("/lists/{}", from.key);
        if body.get("routePath").and_then(Value::as_str) == Some(route.as_str()) {
            body["routePath"] = json!(format!("/lists/{key}"));
            changed = true;
        }
    }
    changed
}

/// Refuses a key Kelir's rules would not take, for example a workflow key
/// with a capital. What was wrong with the definition before stays its own.
fn check_new_key(
    app: &App,
    from: &DefRef,
    before: &Value,
    to: &DefRef,
    after: &Value,
) -> Result<()> {
    let errors = |r: &DefRef, body: &Value| -> Vec<(String, String, String)> {
        let body = body.as_object().cloned().unwrap_or_default();
        validate::validate_body(&app.root, r, body)
            .violations
            .into_iter()
            .filter(|v| {
                v.severity == Severity::Error && v.file == r.path() && v.code != "KS-WSP-007"
            })
            .map(|v| (v.code.to_string(), v.pointer.clone(), v.message))
            .collect()
    };
    let had: Vec<(String, String)> = errors(from, before)
        .into_iter()
        .map(|(c, p, _)| (c, p))
        .collect();
    match errors(to, after)
        .into_iter()
        .find(|(c, p, _)| !had.contains(&(c.clone(), p.clone())))
    {
        Some((code, _, message)) => Err(KsError::new(code, message)),
        None => Ok(()),
    }
}

fn copy(app: &App, r: &DefRef, from: &DefRef) -> Result<Value> {
    if from.kind != r.kind {
        return Err(KsError::new(
            "KS-USAGE-006",
            format!("{from} is not a {}", r.kind),
        ));
    }
    let mut body = app.read_definition(from)?.ok_or_else(|| {
        KsError::new("KS-USAGE-014", format!("there is no {from}")).with_file(from.path())
    })?;
    body[r.kind.key_field()] = json!(r.key);
    if let (Some(field), Some(definition)) = (
        inner_key(r.kind),
        body.get_mut("definition").and_then(Value::as_object_mut),
    ) {
        definition.insert(field.into(), json!(r.key));
    }
    Ok(body)
}

/// Where a definition's own body repeats its key (KARF R-16, R-18).
fn inner_key(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::Form => Some("formId"),
        Kind::Workflow => Some("workflowKey"),
        _ => None,
    }
}

/// Some kinds take fewer keys than a file name does.
fn check_key(app: &App, r: &DefRef, body: &Value) -> Result<()> {
    let body = body.as_object().cloned().unwrap_or_default();
    let report = validate::validate_body(&app.root, r, body);
    let wrong = report.violations.into_iter().find(|v| {
        // It is not listed yet.
        v.severity == Severity::Error && v.file == r.path() && v.code != "KS-WSP-007"
    });
    match wrong {
        Some(v) => Err(KsError::new(v.code, v.message)),
        None => Ok(()),
    }
}

fn skeleton(r: &DefRef) -> Value {
    let key = &r.key;
    let name = title(key);
    match r.kind {
        Kind::Form => json!({
            "formKey": key, "title": name,
            "definition": { "formId": key, "version": "2.0.1", "title": name, "components": [] }
        }),
        Kind::Workflow => json!({
            "workflowKey": key, "name": name,
            "definition": {
                "workflowKey": key, "version": "1.0.0", "name": name, "initialState": "DRAFT",
                "states": [
                    { "code": "DRAFT", "name": "Draft", "mapsToDocumentStatus": "DRAFT" },
                    { "code": "DONE", "name": "Done", "mapsToDocumentStatus": "COMPLETED", "isFinal": true }
                ],
                "transitions": [
                    { "from": "DRAFT", "to": "DONE", "action": "SUBMIT", "allowedBy": "OWNER" }
                ]
            }
        }),
        // Not offered to users until it has a form and a workflow.
        Kind::DocumentType => json!({
            "typeCode": key, "name": name, "status": "DRAFT", "workflows": []
        }),
        Kind::List => json!({
            "listKey": key, "title": name, "pageSize": 20, "status": "ACTIVE",
            "columns": [{ "columnKey": "documentNumber", "label": "Number", "isSortable": true }],
            "filters": []
        }),
        Kind::Menu => json!({
            "menuKey": key, "label": name, "sortOrder": 0, "isEnabled": true
        }),
    }
}

/// `leave_request` → `Leave request`.
fn title(key: &str) -> String {
    let words = key.replace(['_', '-', '.'], " ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => words,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{InitOptions, init};
    use std::collections::BTreeMap;

    fn app() -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        let opts = InitOptions {
            plugin_id: "demo".into(),
            name: None,
            publisher: Some("GAWS".into()),
            category: "FEATURE".into(),
            force: false,
        };
        init(dir.path(), &opts).unwrap();
        let app = App::open(dir.path()).unwrap();
        (dir, app)
    }

    fn code(result: Result<Value>) -> String {
        result.unwrap_err().code.clone()
    }

    #[test]
    fn a_new_definition_of_each_kind_is_valid_and_listed() {
        let (dir, mut app) = app();
        for kind in Kind::ALL {
            let key = if kind == Kind::DocumentType {
                "LEAVE"
            } else {
                "leave_request"
            };
            create(&mut app, &DefRef::new(kind, key), None).unwrap();
        }
        let report = validate::validate(dir.path());
        assert_eq!(report.violations, [], "also canonical, with no warning");
        assert_eq!(report.files, 5);
        let form = app
            .read_definition(&DefRef::new(Kind::Form, "leave_request"))
            .unwrap()
            .unwrap();
        assert_eq!(form["title"], "Leave request");
    }

    #[test]
    fn a_copy_carries_its_own_key_everywhere() {
        let (dir, mut app) = app();
        for kind in [Kind::Form, Kind::Workflow, Kind::Menu] {
            let (a, b) = (DefRef::new(kind, "a"), DefRef::new(kind, "b"));
            create(&mut app, &a, None).unwrap();
            create(&mut app, &b, Some(&a)).unwrap();
        }
        assert!(validate::validate(dir.path()).ok(true));
        let menu = DefRef::new(Kind::Menu, "c");
        let form = DefRef::new(Kind::Form, "a");
        assert_eq!(code(create(&mut app, &menu, Some(&form))), "KS-USAGE-006");
        let none = DefRef::new(Kind::Menu, "none");
        assert_eq!(code(create(&mut app, &menu, Some(&none))), "KS-USAGE-014");
    }

    #[test]
    fn a_key_that_will_not_do_writes_nothing() {
        let (dir, mut app) = app();
        create(&mut app, &DefRef::new(Kind::List, "Mine"), None).unwrap();
        app.add_externals(&[DefRef::new(Kind::Form, "theirs")].into())
            .unwrap();
        app.save_manifest(false).unwrap();
        let before = std::fs::read(dir.path().join("plugin.json")).unwrap();
        for (kind, key, expected) in [
            (Kind::Form, "../x", "KS-WSP-004"),
            (Kind::Form, "theirs", "KS-USAGE-009"),
            (Kind::List, "Mine", "KS-USAGE-013"),
            (Kind::List, "MINE", "KS-USAGE-013"),
            (Kind::Workflow, "Has-Dash", "KS-VAL-100"),
        ] {
            let r = DefRef::new(kind, key);
            assert_eq!(code(create(&mut app, &r, None)), expected, "{r}");
        }
        let after = std::fs::read(dir.path().join("plugin.json")).unwrap();
        assert_eq!(before, after);
        assert_eq!(validate::validate(dir.path()).files, 1);
    }

    /// A copy of the sample app.
    fn sample() -> (tempfile::TempDir, App) {
        fn copy(from: &std::path::Path, to: &std::path::Path) {
            std::fs::create_dir_all(to).unwrap();
            for entry in std::fs::read_dir(from).unwrap() {
                let entry = entry.unwrap();
                let to = to.join(entry.file_name());
                if entry.file_type().unwrap().is_dir() {
                    copy(&entry.path(), &to);
                } else {
                    std::fs::copy(entry.path(), to).unwrap();
                }
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let from = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata/apps/procurement");
        copy(&from, dir.path());
        let app = App::open(dir.path()).unwrap();
        (dir, app)
    }

    /// Every file, by path, as text.
    fn files(dir: &std::path::Path) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for folder in ["", "forms", "workflows", "document-types", "lists", "menus"] {
            for entry in std::fs::read_dir(dir.join(folder)).unwrap() {
                let path = entry.unwrap().path();
                if path.is_file() {
                    let name = path
                        .strip_prefix(dir)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
                    out.insert(name, std::fs::read_to_string(path).unwrap());
                }
            }
        }
        out
    }

    fn get(app: &App, kind: Kind, key: &str) -> Value {
        app.read_definition(&DefRef::new(kind, key))
            .unwrap()
            .unwrap()
    }

    fn violations(dir: &std::path::Path) -> Vec<(&'static str, String)> {
        let report = validate::validate(dir);
        report
            .violations
            .into_iter()
            .map(|v| (v.code, v.pointer))
            .collect()
    }

    #[test]
    fn a_renamed_key_is_renamed_wherever_it_is_named() {
        let (dir, mut app) = sample();
        let before = violations(dir.path());
        let form = DefRef::new(Kind::Form, "purchase_requisition");
        // An editor's hint, in the file that moves and in one that names it.
        for file in ["forms/purchase_requisition.json", "document-types/pr.json"] {
            let path = dir.path().join(file);
            let hinted = std::fs::read_to_string(&path).unwrap().replacen(
                "{\n",
                "{\n  \"$schema\": \"https://example.invalid/hint.json\",\n",
                1,
            );
            std::fs::write(path, hinted).unwrap();
        }
        let done = rename(&mut app, &form, "requisition", false).unwrap();
        for file in ["forms/requisition.json", "document-types/pr.json"] {
            let text = std::fs::read_to_string(dir.path().join(file)).unwrap();
            assert!(text.contains("\"$schema\""), "{file} lost its hint");
        }
        assert_eq!(
            done.changed,
            [
                "document-types/pr.json",
                "forms/purchase_requisition.json",
                "forms/requisition.json",
                "plugin.json",
            ]
        );
        assert!(!dir.path().join(form.path()).exists());
        let body = get(&app, Kind::Form, "requisition");
        assert_eq!(
            (&body["formKey"], &body["definition"]["formId"]),
            (&json!("requisition"), &json!("requisition"))
        );
        assert_eq!(
            get(&app, Kind::DocumentType, "PR")["formKey"],
            "requisition"
        );

        let flow = DefRef::new(Kind::Workflow, "pr_approval");
        rename(&mut app, &flow, "requisition_approval", false).unwrap();
        let body = get(&app, Kind::Workflow, "requisition_approval");
        assert_eq!(body["definition"]["workflowKey"], "requisition_approval");
        let pr = get(&app, Kind::DocumentType, "PR");
        assert_eq!(pr["workflows"][0]["workflowKey"], "requisition_approval");

        // A list is also opened by a menu's route.
        let list = DefRef::new(Kind::List, "my_requisitions");
        let done = rename(&mut app, &list, "requisitions", false).unwrap();
        assert!(
            done.changed
                .contains(&"menus/procurement_requisitions.json".into())
        );
        assert_eq!(
            get(&app, Kind::DocumentType, "PR")["listKey"],
            "requisitions"
        );
        let menu = get(&app, Kind::Menu, "procurement_requisitions");
        assert_eq!(menu["routePath"], "/lists/requisitions");

        let top = DefRef::new(Kind::Menu, "procurement");
        let done = rename(&mut app, &top, "buying", false).unwrap();
        assert_eq!(done.changed.len(), 5, "{:?}", done.changed);
        assert_eq!(
            get(&app, Kind::Menu, "procurement_suppliers")["parentMenuKey"],
            "buying"
        );

        let listed = App::open(dir.path()).unwrap().definitions().unwrap();
        for r in [&form, &flow, &list, &top] {
            assert!(!listed.contains(r), "{r}");
        }
        assert_eq!(violations(dir.path()), before, "nothing new is wrong");
    }

    #[test]
    fn a_key_can_change_case_in_its_own_file() {
        let (dir, mut app) = sample();
        let r = DefRef::new(Kind::DocumentType, "SUPPLIER_NOTE");
        let done = rename(&mut app, &r, "Supplier_Note", false).unwrap();
        assert_eq!(
            done.changed,
            ["document-types/supplier_note.json", "plugin.json"]
        );
        assert_eq!(
            get(&app, Kind::DocumentType, "supplier_note")["typeCode"],
            "Supplier_Note"
        );
        let listed = App::open(dir.path()).unwrap().definitions().unwrap();
        assert!(listed.contains(&DefRef::new(Kind::DocumentType, "Supplier_Note")));
    }

    #[test]
    fn a_dry_run_or_a_refused_rename_writes_nothing() {
        let (dir, mut app) = sample();
        app.add_externals(&[DefRef::new(Kind::Form, "theirs")].into())
            .unwrap();
        app.save_manifest(false).unwrap();
        let before = files(dir.path());
        let form = DefRef::new(Kind::Form, "purchase_requisition");
        let dry = rename(&mut app, &form, "requisition", true).unwrap();
        assert_eq!(dry.changed.len(), 4);
        let flow = DefRef::new(Kind::Workflow, "pr_approval");
        for (r, key, expected) in [
            (&form, "purchase_requisition", "KS-USAGE-016"),
            (&form, "supplier_note", "KS-USAGE-013"),
            (&form, "Supplier_Note", "KS-USAGE-013"),
            (&form, "theirs", "KS-USAGE-009"),
            (&DefRef::new(Kind::Form, "theirs"), "mine", "KS-USAGE-009"),
            (&DefRef::new(Kind::Form, "none"), "some", "KS-USAGE-014"),
            (&form, "../x", "KS-WSP-004"),
            // Kelir's rules take no capital in a workflow key.
            (&flow, "PR_Approval", "KS-VAL-100"),
        ] {
            let got = rename(&mut app, r, key, false).map(|_| ());
            assert_eq!(got.unwrap_err().code, expected, "{r} to {key}");
        }
        // A file that may name it, and cannot be read.
        std::fs::write(dir.path().join("document-types/supplier_note.json"), "{").unwrap();
        let mut before = before;
        before.insert("document-types/supplier_note.json".into(), "{".into());
        let got = rename(&mut app, &form, "requisition", false).map(|_| ());
        assert_eq!(got.unwrap_err().code, "KS-WSP-010");
        assert_eq!(files(dir.path()), before);
    }

    #[test]
    fn removing_takes_the_file_and_its_listing() {
        let (dir, mut app) = app();
        let r = DefRef::new(Kind::Menu, "Top");
        create(&mut app, &r, None).unwrap();
        // Named as its file is.
        remove(&mut app, &DefRef::new(Kind::Menu, "top")).unwrap();
        assert!(!dir.path().join("menus/top.json").exists());
        // Without an error; an app with no definition left is warned of.
        assert!(validate::validate(dir.path()).ok(false));
        assert!(
            App::open(dir.path())
                .unwrap()
                .definitions()
                .unwrap()
                .is_empty()
        );
    }
}
