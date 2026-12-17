//! System Design §5.2: a remote definition into its KARF file.
//!
//! The file is built from an **allow-list** per kind (FR-PULL-003), so a field
//! a later Kelir adds is ignored rather than leaking into files. Every UUID
//! reference becomes the referenced definition's key (FR-PULL-002). Kelir
//! `v1.0.0` returns every optional field, as `null` when unset; R-14 omits them.
//! Nulls inside a form's or workflow's `definition` are the author's content
//! and are kept.

use serde_json::{Map, Value};

use crate::error::{KsError, Result};
use crate::index::RemoteIndex;
use crate::model::{DefRef, Kind};

#[derive(Debug, PartialEq)]
pub struct Normalised {
    pub body: Value,
    /// Facts the file cannot hold, such as a binding pinned to an older revision.
    pub notes: Vec<String>,
}

/// `remote` is the full row from `GET /{id}`; `numbering` is a document type's
/// `GET …/numbering-rule` answer, `None` when it has none.
pub fn to_file(
    r: &DefRef,
    remote: &Value,
    numbering: Option<&Value>,
    index: &RemoteIndex,
) -> Result<Normalised> {
    let Value::Object(row) = remote else {
        return Err(KsError::new(
            "KS-REMOTE-200",
            format!("{r} is not a JSON object"),
        ));
    };
    let mut out = Map::new();
    let mut notes = Vec::new();
    let copy = |out: &mut Map<String, Value>, fields: &[&str]| {
        for field in fields {
            if let Some(v) = row.get(*field).filter(|v| !v.is_null()) {
                out.insert((*field).to_string(), v.clone());
            }
        }
    };
    match r.kind {
        Kind::Form => {
            refuse_set(r, row, "entityId")?;
            copy(&mut out, &["formKey", "title", "definition"]);
        }
        Kind::Workflow => {
            copy(
                &mut out,
                &["workflowKey", "name", "description", "definition"],
            );
        }
        Kind::List => {
            refuse_set(r, row, "entityId")?;
            copy(
                &mut out,
                &["listKey", "title", "defaultSort", "pageSize", "status"],
            );
            for field in ["columns", "filters"] {
                let items = row
                    .get(field)
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                out.insert(
                    field.into(),
                    Value::Array(items.into_iter().map(drop_null_members).collect()),
                );
            }
        }
        Kind::DocumentType => {
            refuse_set(r, row, "retentionPolicyId")?;
            copy(
                &mut out,
                &[
                    "typeCode",
                    "name",
                    "description",
                    "category",
                    "defaultSecurityLevel",
                    "targetEntityType",
                    "status",
                ],
            );
            if let Some(id) = row.get("formId").and_then(Value::as_str) {
                let form = resolve(r, index, Kind::Form, id, "/formId")?;
                out.insert("formKey".into(), Value::String(form.key.clone()));
                if let Some(note) = pinned_note(index, form) {
                    notes.push(note);
                }
            }
            if let Some(id) = row.get("listId").and_then(Value::as_str) {
                let list = resolve(r, index, Kind::List, id, "/listId")?;
                out.insert("listKey".into(), Value::String(list.key.clone()));
            }
            let bindings = row
                .get("workflows")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut files = Vec::with_capacity(bindings.len());
            for (i, binding) in bindings.iter().enumerate() {
                let id = binding
                    .get("workflowDefinitionId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let pointer = format!("/workflows/{i}/workflowDefinitionId");
                let workflow = resolve(r, index, Kind::Workflow, id, &pointer)?;
                if let Some(note) = pinned_note(index, workflow) {
                    notes.push(note);
                }
                let mut b = Map::new();
                b.insert("workflowKey".into(), Value::String(workflow.key.clone()));
                for field in ["conditionExpression", "priority", "validFrom", "validTo"] {
                    if let Some(v) = binding.get(field).filter(|v| !v.is_null()) {
                        b.insert(field.into(), v.clone());
                    }
                }
                files.push(Value::Object(b));
            }
            out.insert("workflows".into(), Value::Array(files));
            if let Some(Value::Object(rule)) = numbering {
                let mut n = Map::new();
                // R-22: never `nextSequence`, `id`, `documentTypeId`, `sequenceKey` or `isActive`.
                for field in [
                    "ruleTemplate",
                    "sequenceScope",
                    "sequencePadding",
                    "gapPolicy",
                ] {
                    if let Some(v) = rule.get(field).filter(|v| !v.is_null()) {
                        n.insert(field.into(), v.clone());
                    }
                }
                out.insert("numberingRule".into(), Value::Object(n));
            }
        }
        Kind::Menu => {
            copy(
                &mut out,
                &[
                    "menuKey",
                    "label",
                    "icon",
                    "routePath",
                    "requiredPermission",
                    "sortOrder",
                    "isEnabled",
                ],
            );
            if let Some(id) = row.get("parentMenuId").and_then(Value::as_str) {
                let parent = resolve(r, index, Kind::Menu, id, "/parentMenuId")?;
                out.insert("parentMenuKey".into(), Value::String(parent.key.clone()));
            }
        }
    }
    Ok(Normalised {
        body: Value::Object(out),
        notes,
    })
}

/// FR-PULL-009: a reference with no portable key in v1 (K11).
fn refuse_set(r: &DefRef, row: &Map<String, Value>, field: &str) -> Result<()> {
    match row.get(field) {
        Some(v) if !v.is_null() => Err(KsError::new(
            "KS-PULL-009",
            format!("{r} sets `{field}`, which has no portable key in v1"),
        )
        .with_file(r.path())
        .with_pointer(format!("/{field}"))
        .with_hint("clear it in Kelir, or wait for K11 (plan §4)")),
        _ => Ok(()),
    }
}

/// KS-PULL-005: a UUID that names no definition the index holds.
fn resolve<'a>(
    r: &DefRef,
    index: &'a RemoteIndex,
    kind: Kind,
    id: &str,
    pointer: &str,
) -> Result<&'a crate::index::Row> {
    index.by_id(kind, id).ok_or_else(|| {
        KsError::new(
            "KS-PULL-005",
            format!("{r} references {kind} `{id}`, which is not in the tenant"),
        )
        .with_file(r.path())
        .with_pointer(pointer.to_string())
    })
}

/// A binding to a revision that is not the key's latest live one: the file
/// names the key, and the next publish will re-point it (System Design §5.2).
fn pinned_note(index: &RemoteIndex, row: &crate::index::Row) -> Option<String> {
    let rev = row.revision?;
    let r = DefRef::new(row.kind, row.key.clone());
    let live = index.latest_live(&r);
    if live.map(|l| l.id.as_str()) == Some(row.id.as_str()) {
        return None;
    }
    let latest = match live.and_then(|l| l.revision) {
        Some(l) => format!("latest live is {}", row.kind.revision_label(l)),
        None => "it has no live revision".to_string(),
    };
    Some(format!(
        "pins {} {} {}; {latest}",
        row.kind,
        row.key,
        row.kind.revision_label(rev)
    ))
}

fn drop_null_members(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            Value::Object(map.into_iter().filter(|(_, v)| !v.is_null()).collect())
        }
        other => other,
    }
}

/// A form's or workflow's file as the body of its write (System Design §5.3).
/// The key is sent only to create one: Kelir's other writes refuse it, because
/// a key never changes. The other kinds are [`in_place_request`]'s.
pub fn to_request(kind: Kind, file: &Value, create: bool) -> Value {
    let names: &[&str] = match kind {
        Kind::Form => &["formKey", "title", "definition"],
        _ => &["workflowKey", "name", "description", "definition"],
    };
    let names = if create { names } else { &names[1..] };
    Value::Object(
        names
            .iter()
            .filter_map(|name| Some((name.to_string(), file.get(*name)?.clone())))
            .collect(),
    )
}

/// The file's member, Kelir's, and the kind they name.
type Reference = (&'static str, &'static str, Kind);

/// A list's, document type's or menu's file as the body of its write. `id_of`
/// answers the id a reference has in the tenant now. An update sends `null` for
/// each nullable field the file leaves out, because Kelir leaves alone what is
/// not sent. The numbering rule has a route of its own.
pub fn in_place_request(
    kind: Kind,
    file: &Value,
    create: bool,
    id_of: impl Fn(Kind, &str) -> Result<String>,
) -> Result<Value> {
    let (plain, nullable, refs): (&[&str], &[&str], &[Reference]) = match kind {
        Kind::List => (
            &["title", "pageSize", "status", "columns", "filters"],
            &["defaultSort"],
            &[],
        ),
        Kind::Menu => (
            &["label", "sortOrder", "isEnabled"],
            &["icon", "routePath", "requiredPermission"],
            &[("parentMenuKey", "parentMenuId", Kind::Menu)],
        ),
        _ => (
            &["name", "defaultSecurityLevel", "status"],
            &["description", "category", "targetEntityType"],
            &[
                ("formKey", "formId", Kind::Form),
                ("listKey", "listId", Kind::List),
            ],
        ),
    };
    let mut out = Map::new();
    if create {
        out.insert(kind.key_field().into(), file[kind.key_field()].clone());
    }
    for name in plain {
        if let Some(v) = file.get(*name) {
            out.insert(name.to_string(), v.clone());
        }
    }
    for name in nullable {
        match file.get(*name) {
            Some(v) => out.insert(name.to_string(), v.clone()),
            None if create => None,
            None => out.insert(name.to_string(), Value::Null),
        };
    }
    for (key, id, target) in refs {
        match file.get(*key).and_then(Value::as_str) {
            Some(key) => out.insert(id.to_string(), Value::String(id_of(*target, key)?)),
            None if create => None,
            None => out.insert(id.to_string(), Value::Null),
        };
    }
    if kind == Kind::DocumentType {
        let mut bindings = Vec::new();
        for b in file["workflows"].as_array().into_iter().flatten() {
            let mut b = b.as_object().cloned().unwrap_or_default();
            let key = b.remove("workflowKey").unwrap_or_default();
            let id = id_of(Kind::Workflow, key.as_str().unwrap_or_default())?;
            b.insert("workflowDefinitionId".into(), Value::String(id));
            bindings.push(Value::Object(b));
        }
        out.insert("workflows".into(), Value::Array(bindings));
    }
    Ok(Value::Object(out))
}

/// A document type's bindings in the file's order. Kelir answers them by
/// priority and gives their order no meaning. Those the file lacks come last.
pub fn bindings_in_order_of(kind: Kind, remote: &Value, file: &Value) -> Value {
    let mut out = remote.clone();
    let wanted = file.get("workflows").and_then(Value::as_array);
    if let (Kind::DocumentType, Some(wanted), Some(Value::Array(theirs))) =
        (kind, wanted, out.get_mut("workflows"))
    {
        let mut left = std::mem::take(theirs);
        for b in wanted {
            if let Some(i) = left.iter().position(|t| t == b) {
                theirs.push(left.remove(i));
            }
        }
        theirs.append(&mut left);
    }
    out
}

/// What the tenant holds, as far as the file speaks of it: a document type's
/// `status` and `defaultSecurityLevel` always have a value in Kelir, and a file
/// without them leaves them alone.
pub fn as_in(kind: Kind, remote: &Value, file: &Value) -> Value {
    let mut out = bindings_in_order_of(kind, remote, file);
    if let (Kind::DocumentType, Some(map)) = (kind, out.as_object_mut()) {
        map.retain(|name, _| {
            !matches!(name.as_str(), "status" | "defaultSecurityLevel") || file.get(name).is_some()
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::Row;
    use serde_json::json;

    fn row(kind: Kind, v: Value) -> Row {
        let key = v[kind.key_field()].as_str().unwrap().to_string();
        Row {
            id: v["id"].as_str().unwrap().into(),
            kind,
            key,
            revision: kind.revision_field().and_then(|f| v[f].as_i64()),
            status: v["status"].as_str().map(str::to_string),
            summary: v,
        }
    }

    fn index() -> RemoteIndex {
        RemoteIndex::from_rows(vec![
            row(
                Kind::Form,
                json!({ "id": "f4", "formKey": "pr_form", "revision": 4, "status": "PUBLISHED" }),
            ),
            row(
                Kind::Form,
                json!({ "id": "f5", "formKey": "pr_form", "revision": 5, "status": "PUBLISHED" }),
            ),
            row(
                Kind::Workflow,
                json!({ "id": "w1", "workflowKey": "pr_flow", "version": 1, "status": "ACTIVE" }),
            ),
            row(
                Kind::List,
                json!({ "id": "l1", "listKey": "my_prs", "status": "ACTIVE" }),
            ),
            row(
                Kind::Menu,
                json!({ "id": "m0", "menuKey": "procurement", "source": "CONFIG" }),
            ),
        ])
    }

    #[test]
    fn a_form_keeps_its_key_title_and_definition_only() {
        let remote = json!({
            "id": "f5", "formKey": "pr_form", "title": "PR", "revision": 5, "jfssVersion": "2.0.1",
            "status": "PUBLISHED", "entityId": null, "publishedAt": "2026-12-01T00:00:00Z",
            "publishedBy": "u1", "createdAt": "x", "updatedAt": "y",
            "definition": { "formId": "pr_form", "hint": null }
        });
        let out = to_file(&DefRef::new(Kind::Form, "pr_form"), &remote, None, &index()).unwrap();
        assert_eq!(
            out.body,
            json!({ "formKey": "pr_form", "title": "PR", "definition": { "formId": "pr_form", "hint": null } })
        );
    }

    #[test]
    fn fr_pull_009_refuses_an_entity_or_retention_reference() {
        let remote = json!({ "id": "f5", "formKey": "pr_form", "title": "PR", "entityId": "e1", "definition": {} });
        let e = to_file(&DefRef::new(Kind::Form, "pr_form"), &remote, None, &index()).unwrap_err();
        assert_eq!(e.code, "KS-PULL-009");
        assert_eq!(e.pointer.as_deref(), Some("/entityId"));
        let remote = json!({ "id": "t", "typeCode": "PR", "name": "PR", "retentionPolicyId": "r", "workflows": [] });
        let e = to_file(
            &DefRef::new(Kind::DocumentType, "PR"),
            &remote,
            None,
            &index(),
        )
        .unwrap_err();
        assert_eq!(e.code, "KS-PULL-009");
    }

    #[test]
    fn a_document_type_names_its_references_by_key() {
        let remote = json!({
            "id": "t1", "typeCode": "PR", "name": "Purchase Requisition", "description": null,
            "category": "PROCUREMENT", "formId": "f4", "listId": "l1", "defaultSecurityLevel": "INTERNAL",
            "retentionPolicyId": null, "targetEntityType": null, "status": "ACTIVE",
            "workflows": [ { "workflowDefinitionId": "w1", "conditionExpression": null, "priority": 1,
                             "validFrom": null, "validTo": null } ],
            "createdAt": "x", "updatedAt": "y"
        });
        let numbering = json!({
            "id": "n", "documentTypeId": "t1", "ruleTemplate": "PR-{year}-{sequence}", "sequenceScope": "YEAR",
            "sequencePadding": 4, "gapPolicy": "GAPLESS", "sequenceKey": "k", "nextSequence": 42, "isActive": true
        });
        let out = to_file(
            &DefRef::new(Kind::DocumentType, "PR"),
            &remote,
            Some(&numbering),
            &index(),
        )
        .unwrap();
        assert_eq!(
            out.body,
            json!({
                "typeCode": "PR", "name": "Purchase Requisition", "category": "PROCUREMENT",
                "defaultSecurityLevel": "INTERNAL", "status": "ACTIVE", "formKey": "pr_form", "listKey": "my_prs",
                "workflows": [ { "workflowKey": "pr_flow", "priority": 1 } ],
                "numberingRule": { "ruleTemplate": "PR-{year}-{sequence}", "sequenceScope": "YEAR",
                                   "sequencePadding": 4, "gapPolicy": "GAPLESS" }
            })
        );
        assert_eq!(
            out.notes,
            vec!["pins form pr_form r4; latest live is r5".to_string()]
        );
    }

    #[test]
    fn fr_pull_002_fails_on_an_unknown_reference() {
        let remote = json!({ "id": "t1", "typeCode": "PR", "name": "PR", "formId": "gone", "workflows": [] });
        let e = to_file(
            &DefRef::new(Kind::DocumentType, "PR"),
            &remote,
            None,
            &index(),
        )
        .unwrap_err();
        assert_eq!(e.code, "KS-PULL-005");
        assert_eq!(e.pointer.as_deref(), Some("/formId"));
    }

    #[test]
    fn a_menu_names_its_parent_by_key_and_lists_drop_null_column_members() {
        let remote = json!({
            "id": "m1", "menuKey": "my", "label": "Mine", "icon": null, "parentMenuId": "m0",
            "routePath": "/lists/my_prs", "requiredPermission": null, "source": "CONFIG",
            "sortOrder": 2, "isEnabled": true, "createdAt": "x", "updatedAt": "y"
        });
        let out = to_file(&DefRef::new(Kind::Menu, "my"), &remote, None, &index()).unwrap();
        assert_eq!(
            out.body,
            json!({ "menuKey": "my", "label": "Mine", "parentMenuKey": "procurement",
                    "routePath": "/lists/my_prs", "sortOrder": 2, "isEnabled": true })
        );
        let remote = json!({
            "id": "l1", "listKey": "my_prs", "title": "Mine", "entityId": null, "defaultSort": null,
            "pageSize": 20, "status": "ACTIVE",
            "columns": [ { "columnKey": "title", "label": "Title", "dataType": null, "format": null,
                           "isSortable": true, "width": null } ],
            "filters": []
        });
        let out = to_file(&DefRef::new(Kind::List, "my_prs"), &remote, None, &index()).unwrap();
        assert_eq!(
            out.body,
            json!({ "listKey": "my_prs", "title": "Mine", "pageSize": 20, "status": "ACTIVE",
                    "columns": [ { "columnKey": "title", "label": "Title", "isSortable": true } ],
                    "filters": [] })
        );
    }
}
