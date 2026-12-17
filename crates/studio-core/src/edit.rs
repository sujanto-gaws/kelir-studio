//! Adding and removing definitions, with the manifest kept in step (KARF R-7):
//! `kelir new` and the studio's navigator.

use serde_json::{Value, json};

use crate::error::{KsError, Result};
use crate::model::{DefRef, Kind, is_portable_key};
use crate::validate::{self, Severity};
use crate::workspace::App;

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

    #[test]
    fn removing_takes_the_file_and_its_listing() {
        let (dir, mut app) = app();
        let r = DefRef::new(Kind::Menu, "Top");
        create(&mut app, &r, None).unwrap();
        // Named as its file is.
        remove(&mut app, &DefRef::new(Kind::Menu, "top")).unwrap();
        assert!(!dir.path().join("menus/top.json").exists());
        assert!(validate::validate(dir.path()).ok(true));
        assert!(
            App::open(dir.path())
                .unwrap()
                .definitions()
                .unwrap()
                .is_empty()
        );
    }
}
