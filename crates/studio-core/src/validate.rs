//! `kelir validate`: System Design §12.
//!
//! Step 1 (each file: JSON, KARF §5's property allow-list, canonical form),
//! step 3 (the workspace: manifest and files agree, references resolve, menu
//! cycles, binding rules, soft references) and step 4 (the report) run here,
//! offline (FR-VAL-001). Step 2, Kelir's own JFSS and JWSS rules, is
//! [`crate::kelir_rules`], which calls the shared `kelir-schema` crate. What
//! that crate cannot decide yet is reported as deferred, never re-implemented
//! here (ADR-0004).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use semver::Version;
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::canonical;
use crate::kelir_rules;
use crate::model::{DefRef, Kind, is_portable_key};
use crate::numbers;
use crate::range::Range;
use crate::workspace::{MANIFEST, is_inside};
use studio_rules::escape;

/// What validation cannot check: what needs the tenant.
pub const DEFERRED: [&str; 3] = ["role liveness", "department liveness", "lookup data"];

/// KARF §5's bound on a JFSS or JWSS body, in canonical bytes.
const MAX_BODY: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

/// FR-VAL-005: a code, a severity, a file and a JSON Pointer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Violation {
    pub code: &'static str,
    pub severity: Severity,
    pub file: String,
    pub pointer: String,
    /// Kelir's own rule code, for violations from `kelir-schema`.
    #[serde(rename = "kelirCode", skip_serializing_if = "Option::is_none")]
    pub kelir_code: Option<String>,
    pub message: String,
}

#[derive(Debug, Default)]
pub struct Report {
    pub violations: Vec<Violation>,
    /// Definition files read.
    pub files: usize,
}

impl Report {
    pub fn count(&self, severity: Severity) -> usize {
        self.violations
            .iter()
            .filter(|v| v.severity == severity)
            .count()
    }

    /// FR-VAL-006: warnings fail only under `--strict`.
    pub fn ok(&self, strict: bool) -> bool {
        self.count(Severity::Error) == 0 && (!strict || self.count(Severity::Warning) == 0)
    }

    /// Keeps only violations in these files (`kelir validate <path>…`).
    pub fn retain_files(&mut self, files: &BTreeSet<String>) {
        self.violations.retain(|v| files.contains(&v.file));
    }

    /// `kelir-studio/validate@1` (CLI Specification §4.3).
    pub fn to_json(&self, strict: bool) -> Value {
        json!({ "schema": "kelir-studio/validate@1", "ok": self.ok(strict),
                "violations": self.violations,
                "counts": { "error": self.count(Severity::Error),
                            "warning": self.count(Severity::Warning) },
                "deferred": DEFERRED })
    }

    fn error(&mut self, code: &'static str, file: &str, pointer: &str, message: String) {
        self.push(code, Severity::Error, file, pointer, message);
    }

    fn warn(&mut self, code: &'static str, file: &str, pointer: &str, message: String) {
        self.push(code, Severity::Warning, file, pointer, message);
    }

    fn push(
        &mut self,
        code: &'static str,
        severity: Severity,
        file: &str,
        pointer: &str,
        message: String,
    ) {
        self.violations.push(Violation {
            code,
            severity,
            file: file.to_string(),
            pointer: pointer.to_string(),
            kelir_code: None,
            message,
        });
    }
}

/// One definition file as read.
struct Loaded {
    r: DefRef,
    path: String,
    body: Map<String, Value>,
}

/// Validates the app at `root`. It never fails: everything wrong is a violation.
pub fn validate(root: &Path) -> Report {
    validate_with(root, None)
}

/// What would be wrong with `r`'s file if it held `body`, and what is wrong
/// with the manifest, without which nothing else can be judged.
pub fn validate_body(root: &Path, r: &DefRef, body: Map<String, Value>) -> Report {
    let mut report = validate_with(root, Some((r, body)));
    report.retain_files(&[r.path(), MANIFEST.to_string()].into());
    report
}

fn validate_with(root: &Path, unsaved: Option<(&DefRef, Map<String, Value>)>) -> Report {
    let mut report = Report::default();
    let Some(manifest) = read_json(root, MANIFEST, None, &mut report) else {
        sort(&mut report);
        return report;
    };
    let (owned, externals) = check_manifest(&manifest, &mut report);
    let mut loaded = load_files(root, &mut report);
    if let Some((r, body)) = unsaved {
        let path = r.path();
        loaded.retain(|l| l.path != path);
        report.violations.retain(|v| v.file != path);
        loaded.extend(check_key(r.kind, path, body, &mut report));
    }
    report.files = loaded.len();
    check_manifest_matches_files(&owned, &loaded, &mut report);

    let known: BTreeSet<DefRef> = owned
        .iter()
        .cloned()
        .chain(externals.iter().cloned())
        .chain(loaded.iter().map(|l| l.r.clone()))
        .collect();
    let menus: BTreeMap<String, (String, Option<String>)> = loaded
        .iter()
        .filter(|l| l.r.kind == Kind::Menu)
        .map(|l| {
            let parent = l
                .body
                .get("parentMenuKey")
                .and_then(Value::as_str)
                .map(str::to_string);
            (l.r.key.clone(), (l.path.clone(), parent))
        })
        .collect();
    for l in &loaded {
        check_definition(l, &known, &mut report);
    }
    check_menu_tree(&menus, &mut report);
    check_list_columns(&loaded, &mut report);
    sort(&mut report);
    report
}

/// The document fields Kelir's list renderer serves, in both spellings it
/// takes (Kelir's `rad::domain::render::SummaryField`).
const SUMMARY_FIELDS: [(&str, &str); 13] = [
    ("id", "id"),
    ("documentRef", "document_ref"),
    ("documentNumber", "document_number"),
    ("documentTypeId", "document_type_id"),
    ("documentTypeCode", "document_type_code"),
    ("title", "title"),
    ("status", "status"),
    ("priority", "priority"),
    ("entityType", "entity_type"),
    ("entityId", "entity_id"),
    ("submittedAt", "submitted_at"),
    ("createdAt", "created_at"),
    ("updatedAt", "updated_at"),
];

/// The prefix of a column that reads the document's form data.
const FORM_DATA: &str = "form_data.";

/// KARF R-25, for columns: a column key is a document field, or `form_data.`
/// and a data key of a form bound to the list. Kelir refuses the others when
/// the list is opened, so here they are warnings.
///
/// A list is bound to the forms of the document types that name it. Where one
/// of those forms is not in the workspace (an external), its keys are not
/// known, and where no document type names the list there is no form to read:
/// in both cases the data key is not judged.
fn check_list_columns(loaded: &[Loaded], report: &mut Report) {
    let forms: BTreeMap<&str, BTreeSet<&str>> = loaded
        .iter()
        .filter(|l| l.r.kind == Kind::Form)
        .map(|l| {
            let mut keys = BTreeSet::new();
            if let Some(def) = l.body.get("definition") {
                data_keys(def.get("components"), &mut keys);
            }
            (l.r.key.as_str(), keys)
        })
        .collect();
    // listKey -> the forms bound to it, `None` for one that is not here.
    let mut bound: BTreeMap<&str, Vec<Option<&str>>> = BTreeMap::new();
    for l in loaded.iter().filter(|l| l.r.kind == Kind::DocumentType) {
        let (Some(list), Some(form)) = (
            l.body.get("listKey").and_then(Value::as_str),
            l.body.get("formKey").and_then(Value::as_str),
        ) else {
            continue;
        };
        bound
            .entry(list)
            .or_default()
            .push(forms.contains_key(form).then_some(form));
    }
    for l in loaded.iter().filter(|l| l.r.kind == Kind::List) {
        let columns = l.body.get("columns").and_then(Value::as_array);
        for (i, column) in columns.into_iter().flatten().enumerate() {
            let Some(key) = column.get("columnKey").and_then(Value::as_str) else {
                continue;
            };
            let at = format!("/columns/{i}/columnKey");
            let key = key.trim();
            let Some(path) = key.strip_prefix(FORM_DATA) else {
                if !SUMMARY_FIELDS.iter().any(|(a, b)| *a == key || *b == key) {
                    let fields: Vec<&str> = SUMMARY_FIELDS.iter().map(|f| f.0).collect();
                    report.warn(
                        "KS-VAL-140",
                        &l.path,
                        &at,
                        format!(
                            "Kelir's renderer has no column `{key}`; it accepts {} and `form_data.<key>` (KARF R-25)",
                            fields.join(", ")
                        ),
                    );
                }
                continue;
            };
            let data_key = path.split('.').next().unwrap_or_default();
            if data_key.is_empty() {
                report.warn(
                    "KS-VAL-140",
                    &l.path,
                    &at,
                    "`form_data.` names no field; a data key of the form follows it (KARF R-25)"
                        .into(),
                );
                continue;
            }
            let Some(bound) = bound.get(l.r.key.as_str()) else {
                continue;
            };
            let Some(bound) = bound.iter().copied().collect::<Option<Vec<&str>>>() else {
                continue;
            };
            if !bound.iter().any(|form| forms[form].contains(data_key)) {
                report.warn(
                    "KS-VAL-140",
                    &l.path,
                    &at,
                    format!(
                        "`{data_key}` is not a data key of {}, bound to this list by its document type (KARF R-25)",
                        bound
                            .iter()
                            .map(|f| format!("form `{f}`"))
                            .collect::<Vec<_>>()
                            .join(" or ")
                    ),
                );
            }
        }
    }
}

/// The keys a form's data is stored under: its `data` components, through
/// every layout container, and not the row template of a repeater, whose keys
/// are of a row.
fn data_keys<'a>(components: Option<&'a Value>, out: &mut BTreeSet<&'a str>) {
    for component in components.and_then(Value::as_array).into_iter().flatten() {
        data_keys_of(component, out);
    }
}

fn data_keys_of<'a>(component: &'a Value, out: &mut BTreeSet<&'a str>) {
    use kelir_schema::rad::domain::jfss;
    if let Some(key) = jfss::data_key(component) {
        out.insert(key);
    }
    for child in jfss::container_children(component) {
        data_keys_of(child, out);
    }
}

/// Step 4: by file, then pointer.
fn sort(report: &mut Report) {
    report
        .violations
        .sort_by(|a, b| (&a.file, &a.pointer, a.code).cmp(&(&b.file, &b.pointer, b.code)));
}

/// A file as a JSON object, with KS-WSP-010 when it is not one, and KS-WSP-006
/// when it is not in canonical form.
fn read_json(
    root: &Path,
    rel: &str,
    kind: Option<Kind>,
    report: &mut Report,
) -> Option<Map<String, Value>> {
    if !is_inside(root, &root.join(rel)) {
        report.error("KS-WSP-010", rel, "", "leads out of the app".into());
        return None;
    }
    let bytes = match fs::read(root.join(rel)) {
        Ok(bytes) => bytes,
        Err(e) => {
            report.error("KS-WSP-010", rel, "", format!("cannot read: {e}"));
            return None;
        }
    };
    let value: Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(e) => {
            report.error("KS-WSP-010", rel, "", format!("not JSON: {e}"));
            return None;
        }
    };
    // PMS S5 (§2.1, R-2), judged on the file's own text for the number.
    if rel == MANIFEST
        && let Some((number, why)) = numbers::first_refused(&bytes)
    {
        report.error(
            "KS-WSP-014",
            rel,
            "",
            format!("the number `{number}` is refused: {why} (PMS 1.1.0 §2.1)"),
        );
    }
    if canonical::to_bytes(kind, &value) != bytes {
        report.warn(
            "KS-WSP-006",
            rel,
            "",
            "not in canonical form (KARF §4); run `kelir fmt`".into(),
        );
    }
    match value {
        Value::Object(map) => Some(map),
        _ => {
            report.error("KS-WSP-010", rel, "", "must hold a JSON object".into());
            None
        }
    }
}

/// KARF §3.1, then PMS 1.1.0's meta-schema for what KARF leaves to it.
fn check_manifest(
    m: &Map<String, Value>,
    report: &mut Report,
) -> (BTreeSet<DefRef>, BTreeSet<DefRef>) {
    let f = MANIFEST;
    let string = |report: &mut Report, name: &str| -> Option<String> {
        match m.get(name) {
            None => {
                report.error(
                    "KS-WSP-013",
                    f,
                    &pointer(&[name]),
                    format!("`{name}` is required"),
                );
                None
            }
            Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
            Some(_) => {
                report.error(
                    "KS-WSP-014",
                    f,
                    &pointer(&[name]),
                    format!("`{name}` must be a non-empty string"),
                );
                None
            }
        }
    };
    if let Some(v) = string(report, "manifestVersion")
        && v != "1.1.0"
    {
        report.error(
            "KS-WSP-014",
            f,
            "/manifestVersion",
            format!("`manifestVersion` is `{v}`; KARF 1.0 writes \"1.1.0\""),
        );
    }
    if let Some(id) = string(report, "pluginId") {
        let ok = id.len() <= 60
            && id.starts_with(|c: char| c.is_ascii_lowercase())
            && id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !ok {
            report.error(
                "KS-WSP-014",
                f,
                "/pluginId",
                format!("`{id}` is not a plugin id: ^[a-z][a-z0-9-]*$, at most 60"),
            );
        }
    }
    string(report, "name");
    string(report, "publisher");
    string(report, "category");
    // PMS's strict form: three numbers, and no pre-release or build part.
    if let Some(v) = string(report, "version")
        && !Version::parse(&v).is_ok_and(|v| v.pre.is_empty() && v.build.is_empty())
    {
        report.error(
            "KS-WSP-014",
            f,
            "/version",
            format!("`{v}` is not a version PMS takes: three numbers, as in 1.2.0"),
        );
    }
    if let Some(range) = string(report, "kelirVersion")
        && let Err(e) = Range::parse(&range)
    {
        report.error("KS-WSP-011", f, "/kelirVersion", e.message.clone());
    }
    for name in ["entrypoints", "checksum", "signature"] {
        if m.contains_key(name) {
            report.error(
                "KS-WSP-014",
                f,
                &pointer(&[name]),
                format!("`{name}` must be absent in a v1 working tree"),
            );
        }
    }
    // PMS S6 (§2.1, R-2): a package of definitions has no file for an asset.
    if m.contains_key("assets") {
        report.error(
            "KS-WSP-014",
            f,
            "/assets",
            "`assets` must be absent: a configuration-only manifest declares none (PMS S6)".into(),
        );
    }
    for name in [
        "permissions",
        "extensionPoints",
        "hooks",
        "events",
        "settingsSchema",
        "migrations",
    ] {
        let empty = match m.get(name) {
            None | Some(Value::Null) => true,
            Some(Value::Array(a)) => a.is_empty(),
            Some(Value::Object(o)) => o.is_empty(),
            Some(_) => false,
        };
        if !empty {
            report.error(
                "KS-WSP-014",
                f,
                &pointer(&[name]),
                format!("`{name}` must be absent or empty in v1"),
            );
        }
    }

    let mut owned = BTreeSet::new();
    // S13 and S14 compare a key in ASCII lower case (PMS §2.1, R-1).
    let folded = |r: &DefRef| (r.kind, r.key.to_ascii_lowercase());
    let mut owned_folded = BTreeSet::new();
    match m.get("definitions") {
        None => report.error(
            "KS-WSP-013",
            f,
            "/definitions",
            "`definitions` is required".into(),
        ),
        Some(Value::Object(defs)) => {
            for (field, keys) in defs {
                let here = pointer(&["definitions", field]);
                let Some(kind) = Kind::ALL.into_iter().find(|k| k.manifest_field() == field) else {
                    report.error(
                        "KS-WSP-012",
                        f,
                        &here,
                        format!("`{field}` is not a definition kind"),
                    );
                    continue;
                };
                let Value::Array(keys) = keys else {
                    report.error(
                        "KS-WSP-012",
                        f,
                        &here,
                        format!("`{field}` must be an array of keys"),
                    );
                    continue;
                };
                let mut previous: Option<&str> = None;
                let mut lowered = BTreeSet::new();
                for (i, key) in keys.iter().enumerate() {
                    let at = format!("{here}/{i}");
                    let Some(key) = key.as_str() else {
                        report.error("KS-WSP-012", f, &at, "a key must be a string".into());
                        continue;
                    };
                    if let Some(prev) = previous
                        && key <= prev
                    {
                        let why = if key == prev {
                            "is listed twice"
                        } else {
                            "is out of byte order"
                        };
                        report.error("KS-WSP-008", f, &at, format!("`{key}` {why} (KARF R-6)"));
                    }
                    if !lowered.insert(key.to_ascii_lowercase()) && previous != Some(key) {
                        report.error(
                            "KS-WSP-005",
                            f,
                            &at,
                            format!(
                                "`{key}` differs from another {kind} key only by case (KARF R-4)"
                            ),
                        );
                    }
                    previous = Some(key);
                    let r = DefRef::new(kind, key);
                    owned_folded.insert(folded(&r));
                    owned.insert(r);
                }
            }
        }
        Some(_) => report.error(
            "KS-WSP-012",
            f,
            "/definitions",
            "`definitions` must be an object".into(),
        ),
    }

    let dependencies: BTreeSet<&str> = m
        .get("dependencies")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|d| d.get("pluginId").and_then(Value::as_str))
        .collect();
    let mut externals = BTreeSet::new();
    let mut externals_folded = BTreeSet::new();
    match m.get("externals") {
        None => {}
        Some(Value::Array(items)) => {
            for (i, item) in items.iter().enumerate() {
                let at = format!("/externals/{i}");
                let kind = item
                    .get("kind")
                    .and_then(Value::as_str)
                    .and_then(Kind::from_external_name);
                let key = item.get("key").and_then(Value::as_str);
                match (kind, key) {
                    (Some(kind), Some(key)) => {
                        let r = DefRef::new(kind, key);
                        // PMS S14, both halves, whatever the key's case. The
                        // key itself is kept as written: S15 compares it exactly.
                        if owned_folded.contains(&folded(&r)) {
                            report.error("KS-WSP-012", f, &at, format!("{r} is both owned and external (PMS S14 compares keys without case)"));
                        }
                        if !externals_folded.insert(folded(&r)) {
                            report.error("KS-WSP-012", f, &at, format!("{r} is listed twice (PMS S14 compares keys without case)"));
                        }
                        externals.insert(r);
                    }
                    _ => report.error(
                        "KS-WSP-012",
                        f,
                        &at,
                        "an external needs a `kind` (form, workflow, documentType, list, menu) and a `key`".into(),
                    ),
                }
                // The part of PMS S15 a working tree can answer.
                if let Some(owner) = item.get("pluginId").and_then(Value::as_str)
                    && !dependencies.contains(owner)
                {
                    report.error(
                        "KS-WSP-012",
                        f,
                        &format!("{at}/pluginId"),
                        format!("`{owner}` is not one of the app's `dependencies`"),
                    );
                }
            }
        }
        Some(_) => report.error(
            "KS-WSP-012",
            f,
            "/externals",
            "`externals` must be an array".into(),
        ),
    }
    check_pms(m, report);
    (owned, externals)
}

/// Kelir's PMS 1.1.0 meta-schema, as its specification holds it at the pinned
/// commit (`scripts/pms.sh`). Kelir ships it in no crate.
const PMS_META_SCHEMA: &str = include_str!("pms-meta-v1.1.0.json");

fn pms() -> &'static jsonschema::Validator {
    static VALIDATOR: OnceLock<jsonschema::Validator> = OnceLock::new();
    VALIDATOR.get_or_init(|| {
        let schema: Value =
            serde_json::from_str(PMS_META_SCHEMA).expect("the copied PMS meta-schema is JSON");
        // Its `hooks` items are LHCS's, which Kelir's crate holds.
        kelir_schema::hook::compile_with_lhcs(&schema)
    })
}

/// PMS S1: what the meta-schema refuses and KARF's own rules above did not
/// already report at the same place.
fn check_pms(m: &Map<String, Value>, report: &mut Report) {
    let f = MANIFEST;
    let manifest = Value::Object(m.clone());
    for e in pms().iter_errors(&manifest) {
        let mut at = e.instance_path().to_string();
        if let jsonschema::error::ValidationErrorKind::Required { property } = e.kind()
            && let Some(name) = property.as_str()
        {
            at.push_str(&pointer(&[name]));
        }
        // A manifest that lists no definition must have entrypoints, which an
        // app has none of. A new app is in that state until its first file.
        if e.schema_path().to_string().starts_with("/else") {
            if m.get("definitions").is_some_and(Value::is_object) {
                report.warn(
                    "KS-VAL-111",
                    f,
                    "/definitions",
                    "the app lists no definition yet; PMS refuses a package without one".into(),
                );
            }
            continue;
        }
        // Each property PMS does not name, at its own place.
        let places = match e.kind() {
            jsonschema::error::ValidationErrorKind::AdditionalProperties { unexpected } => {
                unexpected
                    .iter()
                    .map(|name| {
                        (
                            format!("{at}{}", pointer(&[name])),
                            format!("PMS 1.1.0 has no property `{name}` here"),
                        )
                    })
                    .collect()
            }
            _ => vec![(at, format!("PMS 1.1.0 refuses it: {e}"))],
        };
        for (at, message) in places {
            let told = report
                .violations
                .iter()
                .any(|v| v.file == f && v.severity == Severity::Error && v.pointer == at);
            if told {
                continue;
            }
            report.violations.push(Violation {
                code: "KS-VAL-110",
                severity: Severity::Error,
                file: f.into(),
                pointer: at,
                kelir_code: Some("S1".into()),
                message,
            });
        }
    }
}

/// R-2 and R-3: what the five folders hold.
fn load_files(root: &Path, report: &mut Report) -> Vec<Loaded> {
    let mut out = Vec::new();
    for kind in Kind::ALL {
        let dir = root.join(kind.folder());
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut names: Vec<(String, bool)> = entries
            .filter_map(|e| e.ok())
            .map(|e| {
                let is_file = e.file_type().map(|t| t.is_file()).unwrap_or(false);
                (e.file_name().to_string_lossy().into_owned(), is_file)
            })
            .collect();
        names.sort();
        for (name, is_file) in names {
            let rel = format!("{}/{name}", kind.folder());
            if !is_file || !name.ends_with(".json") {
                report.error(
                    "KS-WSP-003",
                    &rel,
                    "",
                    format!(
                        "only <key>.json files belong in {}/ (KARF R-2)",
                        kind.folder()
                    ),
                );
                continue;
            }
            if let Some(body) = read_json(root, &rel, Some(kind), report) {
                out.extend(check_key(kind, rel, body, report));
            }
        }
    }
    out
}

/// R-3: the file is named after the key it holds.
fn check_key(
    kind: Kind,
    path: String,
    body: Map<String, Value>,
    report: &mut Report,
) -> Option<Loaded> {
    let field = kind.key_field();
    let Some(key) = body.get(field).and_then(Value::as_str).map(str::to_string) else {
        report.error(
            "KS-WSP-013",
            &path,
            &pointer(&[field]),
            format!("`{field}` is required"),
        );
        return None;
    };
    if !is_portable_key(&key) {
        report.error(
            "KS-WSP-004",
            &path,
            &pointer(&[field]),
            format!("`{key}` cannot be a portable file name (KARF R-3)"),
        );
    } else if path != DefRef::new(kind, key.as_str()).path() {
        report.error(
            "KS-WSP-004",
            &path,
            &pointer(&[field]),
            format!(
                "a file holding `{key}` must be named {}.json (KARF R-3)",
                key.to_lowercase()
            ),
        );
    }
    Some(Loaded {
        r: DefRef::new(kind, key),
        path,
        body,
    })
}

/// R-7: the manifest lists exactly the definition files present.
fn check_manifest_matches_files(owned: &BTreeSet<DefRef>, loaded: &[Loaded], report: &mut Report) {
    let present: BTreeSet<&DefRef> = loaded.iter().map(|l| &l.r).collect();
    for l in loaded {
        if !owned.contains(&l.r) {
            report.error(
                "KS-WSP-007",
                &l.path,
                "",
                format!(
                    "{} is not listed in plugin.json's `definitions` (KARF R-7)",
                    l.r
                ),
            );
        }
    }
    for r in owned {
        if !present.contains(r) {
            report.error(
                "KS-WSP-007",
                MANIFEST,
                &pointer(&["definitions", r.kind.manifest_field()]),
                format!("{r} is listed, and {} does not exist (KARF R-7)", r.path()),
            );
        }
    }
}

fn check_definition(l: &Loaded, known: &BTreeSet<DefRef>, report: &mut Report) {
    check_shape(l, report);
    for refusal in kelir_rules::check(l.r.kind, &l.body) {
        // A place KARF's own table already refused is told once.
        let told = report.violations.iter().any(|v| {
            v.file == l.path && v.severity == Severity::Error && v.pointer == refusal.pointer
        });
        if told {
            continue;
        }
        report.violations.push(Violation {
            code: studio_rules::KELIR_REFUSES,
            severity: Severity::Error,
            file: l.path.clone(),
            pointer: refusal.pointer,
            kelir_code: Some(refusal.code),
            message: refusal.message,
        });
    }
    let file = l.path.as_str();
    let body = &l.body;
    let resolve = |report: &mut Report, kind: Kind, key: &str, at: &str| {
        if !known.contains(&DefRef::new(kind, key)) {
            report.error(
                "KS-VAL-201",
                file,
                at,
                format!("{kind} `{key}` is neither in this app nor declared in `externals`"),
            );
        }
    };
    match l.r.kind {
        Kind::Form => {
            let form_id = body
                .get("definition")
                .and_then(|d| d.get("formId"))
                .and_then(Value::as_str);
            if body.get("definition").is_some_and(Value::is_object)
                && form_id != Some(l.r.key.as_str())
            {
                report.error(
                    "KS-VAL-101",
                    file,
                    "/definition/formId",
                    format!(
                        "`definition.formId` must equal formKey `{}` (KARF R-16)",
                        l.r.key
                    ),
                );
            }
            check_body_size(l, report);
        }
        Kind::Workflow => {
            let key = body
                .get("definition")
                .and_then(|d| d.get("workflowKey"))
                .and_then(Value::as_str);
            if body.get("definition").is_some_and(Value::is_object) && key != Some(l.r.key.as_str())
            {
                report.error(
                    "KS-VAL-102",
                    file,
                    "/definition/workflowKey",
                    format!(
                        "`definition.workflowKey` must equal workflowKey `{}` (KARF R-18)",
                        l.r.key
                    ),
                );
            }
            let k = &l.r.key;
            let jwss_key = k.starts_with(|c: char| c.is_ascii_lowercase())
                && k.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            if !jwss_key {
                report.error(
                    "KS-WSP-014",
                    file,
                    "/workflowKey",
                    format!("`{k}` does not match JWSS's ^[a-z][a-z0-9_]*$"),
                );
            }
            if let Some(def) = body.get("definition") {
                let mut users = Vec::new();
                user_assignments(def, "/definition", &mut users);
                for at in users {
                    report.warn(
                        "KS-VAL-120",
                        file,
                        &at,
                        "a user assignment names one tenant's user; plan checks it exists on the target (KARF R-20)".into(),
                    );
                }
            }
            check_body_size(l, report);
        }
        Kind::DocumentType => {
            if let Some(key) = body.get("formKey").and_then(Value::as_str) {
                resolve(report, Kind::Form, key, "/formKey");
            }
            if let Some(key) = body.get("listKey").and_then(Value::as_str) {
                resolve(report, Kind::List, key, "/listKey");
            }
            let bindings = body
                .get("workflows")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for (i, b) in bindings.iter().enumerate() {
                if let Some(key) = b.get("workflowKey").and_then(Value::as_str) {
                    resolve(
                        report,
                        Kind::Workflow,
                        key,
                        &format!("/workflows/{i}/workflowKey"),
                    );
                }
            }
            check_bindings(file, &bindings, report);
            check_type_code(file, &l.body, report);
        }
        Kind::List => {
            const FILTER_KEYS: [&str; 5] =
                ["search", "status", "priority", "entityType", "entityId"];
            for (i, filter) in body
                .get("filters")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .enumerate()
            {
                if let Some(key) = filter.get("filterKey").and_then(Value::as_str)
                    && !FILTER_KEYS.contains(&key)
                {
                    report.warn(
                        "KS-VAL-140",
                        file,
                        &format!("/filters/{i}/filterKey"),
                        format!(
                            "Kelir's renderer takes no filter `{key}`; it accepts {} (KARF R-25)",
                            FILTER_KEYS.join(", ")
                        ),
                    );
                }
            }
        }
        Kind::Menu => {
            if let Some(parent) = body.get("parentMenuKey").and_then(Value::as_str) {
                resolve(report, Kind::Menu, parent, "/parentMenuKey");
            }
            if let Some(route) = body.get("routePath").and_then(Value::as_str) {
                if !route.starts_with('/') || route.starts_with("//") {
                    report.error(
                        "KS-WSP-014",
                        file,
                        "/routePath",
                        "`routePath` must start with a single `/`".into(),
                    );
                }
                if let Some(list) = route.strip_prefix("/lists/")
                    && !list.is_empty()
                    && !list.contains('/')
                    && !known.contains(&DefRef::new(Kind::List, list))
                {
                    report.warn(
                        "KS-VAL-151",
                        file,
                        "/routePath",
                        format!("`{route}` opens list `{list}`, which is neither in this app nor external (KARF R-27)"),
                    );
                }
            }
        }
    }
}

fn check_body_size(l: &Loaded, report: &mut Report) {
    if let Some(def) = l.body.get("definition") {
        let size = canonical::to_bytes(Some(l.r.kind), def).len();
        if size > MAX_BODY {
            report.error(
                "KS-WSP-014",
                &l.path,
                "/definition",
                format!("the definition is {size} bytes in canonical form; KARF allows 1 MiB"),
            );
        }
    }
}

/// R-20: an object with `assigneeType: USER`, any `userId` member, or the
/// `USER:<id>` shorthand (JWSS §5.3).
fn user_assignments(v: &Value, at: &str, out: &mut Vec<String>) {
    match v {
        Value::Object(map) => {
            if map.get("assigneeType").and_then(Value::as_str) == Some("USER")
                || map.contains_key("userId")
            {
                out.push(at.to_string());
                return;
            }
            for (name, member) in map {
                user_assignments(member, &format!("{at}/{}", escape(name)), out);
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                user_assignments(item, &format!("{at}/{i}"), out);
            }
        }
        Value::String(s) => {
            if let Some(id) = s.strip_prefix("USER:")
                && !id.is_empty()
                && !id.contains(char::is_whitespace)
            {
                out.push(at.to_string());
            }
        }
        _ => {}
    }
}

/// R-35: Kelir after `v1.0.0` stores a new type's code in ASCII capitals, and a
/// file that spells it otherwise never finds its type again.
fn check_type_code(file: &str, body: &Map<String, Value>, report: &mut Report) {
    if let Some(code) = body.get("typeCode").and_then(Value::as_str)
        && code.contains(|c: char| c.is_ascii_lowercase())
    {
        report.warn(
            "KS-VAL-132",
            file,
            "/typeCode",
            format!(
                "newer Kelir stores a new type's code as `{}`; write it so (KARF R-35)",
                code.to_ascii_uppercase()
            ),
        );
    }
}

/// R-23 (FR-VAL-004): exactly one unconditional binding, with the lowest
/// priority number; a warning on every condition, which Kelir does not evaluate.
fn check_bindings(file: &str, bindings: &[Value], report: &mut Report) {
    if bindings.is_empty() {
        return;
    }
    let priority = |b: &Value| b.get("priority").and_then(Value::as_i64);
    let unconditional: Vec<usize> = bindings
        .iter()
        .enumerate()
        .filter(|(_, b)| b.get("conditionExpression").is_none_or(Value::is_null))
        .map(|(i, _)| i)
        .collect();
    for (i, b) in bindings.iter().enumerate() {
        if b.get("conditionExpression").is_some_and(|c| !c.is_null()) {
            report.warn(
                "KS-VAL-131",
                file,
                &format!("/workflows/{i}/conditionExpression"),
                "current Kelir stores binding conditions and never evaluates them (KARF R-23)"
                    .into(),
            );
        }
    }
    match unconditional.as_slice() {
        [only] => {
            let p = priority(&bindings[*only]);
            let undercut = bindings
                .iter()
                .enumerate()
                .any(|(i, b)| i != *only && priority(b).is_some_and(|q| p.is_none_or(|p| q <= p)));
            if undercut {
                report.error(
                    "KS-VAL-130",
                    file,
                    &format!("/workflows/{only}/priority"),
                    "the unconditional binding must have the lowest priority number of all bindings (KARF R-23)".into(),
                );
            }
        }
        [] => report.error(
            "KS-VAL-130",
            file,
            "/workflows",
            "exactly one binding must have no conditionExpression; none does (KARF R-23)".into(),
        ),
        many => report.error(
            "KS-VAL-130",
            file,
            "/workflows",
            format!(
                "exactly one binding must have no conditionExpression; {} do (KARF R-23)",
                many.len()
            ),
        ),
    }
}

/// R-26: no parent cycle, and at most 32 ancestors, counted in the app.
fn check_menu_tree(menus: &BTreeMap<String, (String, Option<String>)>, report: &mut Report) {
    for (key, (file, _)) in menus {
        let mut seen = BTreeSet::from([key.clone()]);
        let mut at = key.clone();
        let mut depth = 0;
        while let Some((_, Some(parent))) = menus.get(&at) {
            depth += 1;
            if !seen.insert(parent.clone()) {
                if parent == key {
                    report.error(
                        "KS-VAL-150",
                        file,
                        "/parentMenuKey",
                        format!("menu `{key}` is its own ancestor (KARF R-26)"),
                    );
                }
                break;
            }
            if depth > 32 {
                report.error(
                    "KS-VAL-150",
                    file,
                    "/parentMenuKey",
                    format!("menu `{key}` has more than 32 ancestors (KARF R-26)"),
                );
                break;
            }
            at = parent.clone();
        }
    }
}

/// KARF §5's property tables: allow-list (KS-WSP-009), required (KS-WSP-013),
/// types and values (KS-WSP-014). JFSS and JWSS bodies are `kelir-schema`'s.
fn check_shape(l: &Loaded, report: &mut Report) {
    use Ty::*;
    const STATUS: &[&str] = &["DRAFT", "ACTIVE", "DEPRECATED"];
    const BINDING: &[Field] = &[
        Field::req("workflowKey", Str(Some(64))),
        Field::opt("conditionExpression", Str(None)),
        Field::req("priority", Int(None, None)),
        Field::opt("validFrom", Date),
        Field::opt("validTo", Date),
    ];
    const NUMBERING: &[Field] = &[
        Field::req("ruleTemplate", Str(None)),
        Field::req(
            "sequenceScope",
            Enum(&["GLOBAL", "YEAR", "MONTH", "DEPARTMENT_YEAR"]),
        ),
        Field::req("sequencePadding", Int(Some(1), Some(20))),
        Field::req("gapPolicy", Enum(&["GAPLESS", "ALLOW_GAPS"])),
    ];
    const SORT: &[Field] = &[
        Field::req("key", Str(None)),
        Field::req("dir", Enum(&["asc", "desc"])),
    ];
    const COLUMN: &[Field] = &[
        Field::req("columnKey", Str(None)),
        Field::req("label", Str(None)),
        Field::opt("dataType", Str(None)),
        Field::opt("format", Str(None)),
        Field::req("isSortable", Bool),
        Field::opt("width", Str(None)),
    ];
    const FILTER: &[Field] = &[
        Field::req("filterKey", Str(None)),
        Field::req("label", Str(None)),
        Field::req(
            "filterType",
            Enum(&[
                "TEXT",
                "ENUM",
                "LOOKUP",
                "DATE_RANGE",
                "NUMBER_RANGE",
                "BOOLEAN",
            ]),
        ),
        Field::opt("optionsJson", Any),
        Field::req("isDefault", Bool),
    ];
    let fields: &[Field] = match l.r.kind {
        Kind::Form => &[
            Field::req("formKey", Str(Some(64))),
            Field::req("title", Str(None)),
            Field::req("definition", Object(None)),
        ],
        Kind::Workflow => &[
            Field::req("workflowKey", Str(Some(64))),
            Field::req("name", Str(None)),
            Field::opt("description", Str(None)),
            Field::req("definition", Object(None)),
        ],
        Kind::DocumentType => &[
            Field::req("typeCode", Str(Some(60))),
            Field::req("name", Str(None)),
            Field::opt("description", Str(None)),
            Field::opt("category", Str(None)),
            Field::opt("formKey", Str(Some(64))),
            Field::opt("listKey", Str(Some(64))),
            Field::opt(
                "defaultSecurityLevel",
                Enum(&["PUBLIC", "INTERNAL", "CONFIDENTIAL", "RESTRICTED"]),
            ),
            Field::opt("targetEntityType", Enum(&["PARTY", "FACILITY"])),
            Field::opt("status", Enum(STATUS)),
            Field::req("workflows", Array(BINDING)),
            Field::opt("numberingRule", Object(Some(NUMBERING))),
        ],
        Kind::List => &[
            Field::req("listKey", Str(Some(64))),
            Field::req("title", Str(None)),
            Field::opt("defaultSort", Array(SORT)),
            Field::req("pageSize", Int(Some(1), Some(100))),
            Field::req("status", Enum(STATUS)),
            Field::req("columns", Array(COLUMN)),
            Field::req("filters", Array(FILTER)),
        ],
        Kind::Menu => &[
            Field::req("menuKey", Str(Some(64))),
            Field::req("label", Str(Some(200))),
            Field::opt("icon", Str(Some(64))),
            Field::opt("parentMenuKey", Str(Some(64))),
            Field::opt("routePath", Str(Some(2048))),
            Field::opt("requiredPermission", Str(Some(64))),
            Field::req("sortOrder", Int(None, None)),
            Field::req("isEnabled", Bool),
        ],
    };
    check_object(&l.path, "", &l.body, fields, true, report);
}

#[derive(Clone, Copy)]
enum Ty {
    /// With an optional maximum length in characters.
    Str(Option<usize>),
    Enum(&'static [&'static str]),
    Int(Option<i64>, Option<i64>),
    Bool,
    /// `YYYY-MM-DD`.
    Date,
    /// An object; `None` leaves its members to `kelir-schema`.
    Object(Option<&'static [Field]>),
    Array(&'static [Field]),
    Any,
}

#[derive(Clone, Copy)]
struct Field {
    name: &'static str,
    ty: Ty,
    required: bool,
}

impl Field {
    const fn req(name: &'static str, ty: Ty) -> Field {
        Field {
            name,
            ty,
            required: true,
        }
    }

    const fn opt(name: &'static str, ty: Ty) -> Field {
        Field {
            name,
            ty,
            required: false,
        }
    }
}

fn check_object(
    file: &str,
    at: &str,
    obj: &Map<String, Value>,
    fields: &[Field],
    top: bool,
    report: &mut Report,
) {
    for name in obj.keys() {
        if top && name == "$schema" {
            continue;
        }
        if !fields.iter().any(|f| f.name == name) {
            let why = if name == "nextSequence" {
                "is the tenant's running counter and never belongs in a file (KARF R-22)"
                    .to_string()
            } else {
                "is not a KARF property here".to_string()
            };
            report.error(
                "KS-WSP-009",
                file,
                &format!("{at}/{}", escape(name)),
                format!("`{name}` {why}"),
            );
        }
    }
    for field in fields {
        let here = format!("{at}/{}", escape(field.name));
        match obj.get(field.name) {
            None if field.required => {
                report.error(
                    "KS-WSP-013",
                    file,
                    &here,
                    format!("`{}` is required", field.name),
                );
            }
            None => {}
            Some(Value::Null) => report.error(
                "KS-WSP-014",
                file,
                &here,
                format!("`{}` is null; leave it out instead (KARF R-14)", field.name),
            ),
            Some(v) => check_value(file, &here, field.name, v, field.ty, report),
        }
    }
}

fn check_value(file: &str, at: &str, name: &str, v: &Value, ty: Ty, report: &mut Report) {
    let mut bad = |why: String| report.error("KS-WSP-014", file, at, format!("`{name}` {why}"));
    match ty {
        Ty::Any => {}
        Ty::Str(max) => match v.as_str() {
            None => bad("must be a string".into()),
            Some(s) => {
                if let Some(max) = max
                    && s.chars().count() > max
                {
                    bad(format!("is longer than {max} characters"));
                }
            }
        },
        Ty::Enum(values) => match v.as_str() {
            Some(s) if values.contains(&s) => {}
            _ => bad(format!("must be one of {}", values.join(", "))),
        },
        Ty::Int(min, max) => match v.as_i64() {
            None => bad("must be an integer".into()),
            Some(n) => {
                if min.is_some_and(|m| n < m) || max.is_some_and(|m| n > m) {
                    let range = format!(
                        "{}–{}",
                        min.map(|m| m.to_string()).unwrap_or_default(),
                        max.map(|m| m.to_string()).unwrap_or_default()
                    );
                    bad(format!("must be within {range}"));
                }
            }
        },
        Ty::Bool => {
            if !v.is_boolean() {
                bad("must be true or false".into());
            }
        }
        Ty::Date => {
            let ok = v.as_str().is_some_and(|s| {
                let b = s.as_bytes();
                b.len() == 10
                    && b[4] == b'-'
                    && b[7] == b'-'
                    && b.iter()
                        .enumerate()
                        .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
            });
            if !ok {
                bad("must be a date, YYYY-MM-DD".into());
            }
        }
        Ty::Object(fields) => match (v, fields) {
            (Value::Object(obj), Some(fields)) => {
                let obj = obj.clone();
                check_object(file, at, &obj, fields, false, report);
            }
            (Value::Object(_), None) => {}
            _ => bad("must be an object".into()),
        },
        Ty::Array(fields) => match v {
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    let here = format!("{at}/{i}");
                    match item {
                        Value::Object(obj) => check_object(file, &here, obj, fields, false, report),
                        _ => report.error(
                            "KS-WSP-014",
                            file,
                            &here,
                            format!("each `{name}` item must be an object"),
                        ),
                    }
                }
            }
            _ => bad("must be an array".into()),
        },
    }
}

fn pointer(tokens: &[&str]) -> String {
    tokens.iter().map(|t| format!("/{}", escape(t))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Fixture(tempfile::TempDir);

    impl Fixture {
        /// A valid app: a document type with its form, workflow, list and two menus.
        fn new() -> Fixture {
            let f = Fixture(tempfile::tempdir().unwrap());
            f.manifest(json!({
                "category": "DOCUMENT_TYPE",
                "definitions": { "documentTypes": ["PR"], "forms": ["pr_form"], "lists": ["my_prs"],
                                 "menus": ["procurement", "procurement_mine"], "workflows": ["pr_flow"] },
                "externals": [ { "kind": "menu", "key": "home" } ],
                "kelirVersion": ">=1.0.0 <2.0.0", "manifestVersion": "1.1.0", "name": "PR",
                "pluginId": "purchase-requisition", "publisher": "GAWS IT", "version": "1.0.0"
            }));
            f.def(
                Kind::Form,
                "pr_form",
                json!({ "formKey": "pr_form", "title": "PR",
                "definition": { "formId": "pr_form", "version": "2.0.1", "components": [] } }),
            );
            f.def(
                Kind::Workflow,
                "pr_flow",
                json!({ "workflowKey": "pr_flow", "name": "PR flow",
                "definition": { "workflowKey": "pr_flow", "name": "PR flow", "version": "1.0.0", "initialState": "DRAFT",
                "states": [
                    { "code": "DRAFT", "name": "Draft", "mapsToDocumentStatus": "DRAFT" },
                    { "code": "DONE", "name": "Done", "mapsToDocumentStatus": "COMPLETED", "isFinal": true } ],
                "transitions": [ { "from": "DRAFT", "to": "DONE", "action": "SUBMIT", "allowedBy": "OWNER" } ] } }),
            );
            f.def(Kind::List, "my_prs", json!({ "listKey": "my_prs", "title": "Mine", "pageSize": 20,
                "status": "ACTIVE", "columns": [ { "columnKey": "documentNumber", "label": "No.", "isSortable": true } ],
                "filters": [ { "filterKey": "status", "label": "Status", "filterType": "ENUM", "isDefault": false } ] }));
            f.def(
                Kind::DocumentType,
                "PR",
                json!({ "typeCode": "PR", "name": "PR", "formKey": "pr_form",
                "listKey": "my_prs", "status": "ACTIVE",
                "workflows": [ { "workflowKey": "pr_flow", "priority": 1 } ],
                "numberingRule": { "ruleTemplate": "PR-{sequence}", "sequenceScope": "YEAR",
                                   "sequencePadding": 4, "gapPolicy": "GAPLESS" } }),
            );
            f.def(
                Kind::Menu,
                "procurement",
                json!({ "menuKey": "procurement", "label": "Procurement",
                "parentMenuKey": "home", "sortOrder": 0, "isEnabled": true }),
            );
            f.def(Kind::Menu, "procurement_mine", json!({ "menuKey": "procurement_mine", "label": "Mine",
                "parentMenuKey": "procurement", "routePath": "/lists/my_prs", "sortOrder": 1, "isEnabled": true }));
            f
        }

        fn root(&self) -> &Path {
            self.0.path()
        }

        fn manifest(&self, v: Value) {
            fs::write(self.root().join(MANIFEST), canonical::to_bytes(None, &v)).unwrap();
        }

        fn def(&self, kind: Kind, key: &str, v: Value) {
            let dir = self.root().join(kind.folder());
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join(format!("{}.json", key.to_lowercase())),
                canonical::to_bytes(Some(kind), &v),
            )
            .unwrap();
        }

        fn edit(&self, kind: Kind, key: &str, f: impl FnOnce(&mut Value)) {
            let path = self
                .root()
                .join(kind.folder())
                .join(format!("{}.json", key.to_lowercase()));
            let mut v: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            f(&mut v);
            self.def(kind, key, v);
        }

        fn codes(&self) -> Vec<(&'static str, String, String)> {
            validate(self.root())
                .violations
                .into_iter()
                .map(|v| (v.code, v.file, v.pointer))
                .collect()
        }
    }

    fn c(code: &'static str, file: &str, pointer: &str) -> (&'static str, String, String) {
        (code, file.to_string(), pointer.to_string())
    }

    #[test]
    fn a_valid_app_has_no_violations() {
        let f = Fixture::new();
        let report = validate(f.root());
        assert_eq!(report.violations, vec![]);
        assert_eq!(report.files, 6);
        assert!(report.ok(true));
    }

    #[test]
    fn r7_the_manifest_and_files_must_agree() {
        let f = Fixture::new();
        f.def(
            Kind::Menu,
            "extra",
            json!({ "menuKey": "extra", "label": "X", "sortOrder": 0, "isEnabled": true }),
        );
        fs::remove_file(f.root().join("lists/my_prs.json")).unwrap();
        let codes = f.codes();
        assert!(
            codes.contains(&c("KS-WSP-007", "menus/extra.json", "")),
            "{codes:?}"
        );
        assert!(
            codes.contains(&c("KS-WSP-007", "plugin.json", "/definitions/lists")),
            "{codes:?}"
        );
        // The type's listKey still resolves: the key is listed, and R-7 already names the gap.
        assert!(!codes.iter().any(|v| v.0 == "KS-VAL-201"), "{codes:?}");
    }

    #[test]
    fn ks_val_201_a_reference_neither_owned_nor_external() {
        let f = Fixture::new();
        f.edit(Kind::DocumentType, "PR", |v| {
            v["workflows"][0]["workflowKey"] = json!("other_flow")
        });
        f.edit(Kind::Menu, "procurement", |v| {
            v["parentMenuKey"] = json!("root")
        });
        let codes = f.codes();
        assert!(
            codes.contains(&c(
                "KS-VAL-201",
                "document-types/pr.json",
                "/workflows/0/workflowKey"
            )),
            "{codes:?}"
        );
        assert!(
            codes.contains(&c("KS-VAL-201", "menus/procurement.json", "/parentMenuKey")),
            "{codes:?}"
        );
    }

    #[test]
    fn r2_r3_stray_files_and_misnamed_files() {
        let f = Fixture::new();
        fs::write(f.root().join("forms/notes.txt"), "x").unwrap();
        fs::create_dir_all(f.root().join("forms/nested")).unwrap();
        f.edit(Kind::Menu, "procurement", |v| {
            v["menuKey"] = json!("Procurement2")
        });
        let codes = f.codes();
        assert!(
            codes.contains(&c("KS-WSP-003", "forms/notes.txt", "")),
            "{codes:?}"
        );
        assert!(
            codes.contains(&c("KS-WSP-003", "forms/nested", "")),
            "{codes:?}"
        );
        assert!(
            codes.contains(&c("KS-WSP-004", "menus/procurement.json", "/menuKey")),
            "{codes:?}"
        );
    }

    #[test]
    fn r6_r4_manifest_keys_sorted_unique_and_case_distinct() {
        let f = Fixture::new();
        let mut m: Value =
            serde_json::from_slice(&fs::read(f.root().join(MANIFEST)).unwrap()).unwrap();
        m["definitions"]["menus"] = json!(["procurement_mine", "procurement", "procurement"]);
        m["definitions"]["lists"] = json!(["MY_PRS", "my_prs"]);
        f.manifest(m);
        let codes = f.codes();
        assert!(
            codes.contains(&c("KS-WSP-008", "plugin.json", "/definitions/menus/1")),
            "{codes:?}"
        );
        assert!(
            codes.contains(&c("KS-WSP-008", "plugin.json", "/definitions/menus/2")),
            "{codes:?}"
        );
        assert!(
            codes.contains(&c("KS-WSP-005", "plugin.json", "/definitions/lists/1")),
            "{codes:?}"
        );
    }

    #[test]
    fn the_manifest_shape_is_checked() {
        let f = Fixture::new();
        let mut m: Value =
            serde_json::from_slice(&fs::read(f.root().join(MANIFEST)).unwrap()).unwrap();
        m["version"] = json!("1.0");
        m["kelirVersion"] = json!("^1.0.0");
        m["checksum"] = json!("sha256:x");
        m.as_object_mut().unwrap().remove("publisher");
        m["author"] = json!("someone");
        f.manifest(m);
        let report = validate(f.root());
        let codes: Vec<_> = report
            .violations
            .iter()
            .map(|v| (v.code, v.pointer.as_str(), v.severity))
            .collect();
        assert!(
            codes.contains(&("KS-WSP-014", "/version", Severity::Error)),
            "{codes:?}"
        );
        assert!(
            codes.contains(&("KS-WSP-011", "/kelirVersion", Severity::Error)),
            "{codes:?}"
        );
        assert!(
            codes.contains(&("KS-WSP-014", "/checksum", Severity::Error)),
            "{codes:?}"
        );
        assert!(
            codes.contains(&("KS-WSP-013", "/publisher", Severity::Error)),
            "{codes:?}"
        );
        assert!(
            codes.contains(&("KS-VAL-110", "/author", Severity::Error)),
            "{codes:?}"
        );
        // Each place is told once: KARF's message stands where both refuse.
        let mut places: Vec<_> = codes.iter().map(|c| c.1).collect();
        places.sort_unstable();
        places.dedup();
        assert_eq!(places.len(), codes.len(), "{codes:?}");
    }

    /// The manifest of [`Fixture::new`], changed by `change`, and what
    /// `validate` says of the manifest.
    fn manifest_with(change: impl FnOnce(&mut Value)) -> Vec<(&'static str, String, Severity)> {
        let f = Fixture::new();
        let mut m: Value =
            serde_json::from_slice(&fs::read(f.root().join(MANIFEST)).unwrap()).unwrap();
        change(&mut m);
        f.manifest(m);
        validate(f.root())
            .violations
            .into_iter()
            .filter(|v| v.file == MANIFEST)
            .map(|v| (v.code, v.pointer, v.severity))
            .collect()
    }

    #[test]
    fn the_manifest_is_judged_by_pms_1_1_0() {
        let e = |code, at: &str| (code, at.to_string(), Severity::Error);
        assert_eq!(manifest_with(|_| {}), []);
        // What PMS allows and KARF does not forbid.
        assert_eq!(
            manifest_with(|m| {
                m["dependencies"] = json!([{ "pluginId": "core", "version": ">=1.0.0" }]);
                m["externals"] = json!([
                    { "kind": "documentType", "key": "INVOICE", "pluginId": "core" },
                    { "kind": "menu", "key": "home" }
                ]);
            }),
            []
        );
        for (change, want) in [
            (
                Box::new(|m: &mut Value| m["category"] = json!("PROCUREMENT"))
                    as Box<dyn FnOnce(&mut Value)>,
                e("KS-VAL-110", "/category"),
            ),
            // A pre-release is SemVer, and not PMS's strict form.
            (
                Box::new(|m: &mut Value| m["version"] = json!("1.0.0-rc.1")),
                e("KS-WSP-014", "/version"),
            ),
            (
                Box::new(|m: &mut Value| m["$schema"] = json!("https://example.invalid/pms.json")),
                e("KS-VAL-110", "/$schema"),
            ),
            (
                Box::new(|m: &mut Value| m["dependencies"] = json!([{ "pluginId": "core" }])),
                e("KS-VAL-110", "/dependencies/0/version"),
            ),
            // The proposal's spelling, which PMS did not take.
            (
                Box::new(|m: &mut Value| {
                    m["externals"] = json!([{ "kind": "document-type", "key": "INVOICE" }]);
                }),
                e("KS-WSP-012", "/externals/0"),
            ),
            (
                Box::new(|m: &mut Value| {
                    m["externals"] = json!([{ "kind": "menu", "key": "home", "note": "x" }]);
                }),
                e("KS-VAL-110", "/externals/0/note"),
            ),
            // S14: listed twice.
            (
                Box::new(|m: &mut Value| {
                    m["externals"] = json!([
                        { "kind": "menu", "key": "home" },
                        { "kind": "menu", "key": "home" }
                    ]);
                }),
                e("KS-WSP-012", "/externals/1"),
            ),
            // S14 folds case: another casing of an external, or of an owned key.
            (
                Box::new(|m: &mut Value| {
                    m["externals"] = json!([
                        { "kind": "menu", "key": "Home" },
                        { "kind": "menu", "key": "home" }
                    ]);
                }),
                e("KS-WSP-012", "/externals/1"),
            ),
            (
                Box::new(|m: &mut Value| {
                    m["externals"] = json!([{ "kind": "form", "key": "PR_FORM" }]);
                }),
                e("KS-WSP-012", "/externals/0"),
            ),
            // S6: no asset has a file in a package of definitions.
            (
                Box::new(|m: &mut Value| m["assets"] = json!({ "icon": "icon.svg" })),
                e("KS-WSP-014", "/assets"),
            ),
            (
                Box::new(|m: &mut Value| m["assets"] = json!({})),
                e("KS-WSP-014", "/assets"),
            ),
            // S15, as far as a working tree answers it.
            (
                Box::new(|m: &mut Value| {
                    m["externals"] = json!([{ "kind": "menu", "key": "home", "pluginId": "core" }]);
                }),
                e("KS-WSP-012", "/externals/0/pluginId"),
            ),
        ] {
            let got = manifest_with(change);
            assert!(got.contains(&want), "{want:?} is not in {got:?}");
        }
    }

    /// PMS S5 (§2.1, R-2): judged on the text, which no parsed value keeps.
    #[test]
    fn a_number_no_two_readers_read_alike_is_refused_in_the_manifest_only() {
        let f = Fixture::new();
        let path = f.root().join(MANIFEST);
        let text = fs::read_to_string(&path).unwrap();
        for number in ["-0", "9007199254740992", "1e-400", "1.00000000000000000001"] {
            fs::write(
                &path,
                text.replacen('{', &format!("{{ \"x\": {number},"), 1),
            )
            .unwrap();
            let told: Vec<String> = validate(f.root())
                .violations
                .into_iter()
                .filter(|v| v.code == "KS-WSP-014" && v.file == MANIFEST && v.pointer.is_empty())
                .map(|v| v.message)
                .collect();
            assert_eq!(told.len(), 1, "{number}: {told:?}");
            assert!(told[0].contains(&format!("`{number}`")), "{told:?}");
        }
        // A definition's numbers are Kelir's to judge, and a string is no number.
        fs::write(&path, text.replacen('{', "{ \"x\": \"-0\",", 1)).unwrap();
        assert!(
            !validate(f.root())
                .violations
                .iter()
                .any(|v| v.message.contains("refused"))
        );
    }

    #[test]
    fn pms_takes_only_a_type_code_in_capitals() {
        let f = Fixture::new();
        let mut m: Value =
            serde_json::from_slice(&fs::read(f.root().join(MANIFEST)).unwrap()).unwrap();
        m["definitions"]["documentTypes"] = json!(["pr"]);
        f.manifest(m);
        let report = validate(f.root());
        assert!(
            report.violations.iter().any(|v| v.code == "KS-VAL-110"
                && v.pointer == "/definitions/documentTypes/0"
                && v.kelir_code.as_deref() == Some("S1")),
            "{:?}",
            report.violations
        );
    }

    #[test]
    fn an_app_with_no_definition_yet_is_warned_of() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(MANIFEST),
            canonical::to_bytes(
                None,
                &json!({
                    "category": "FEATURE", "definitions": {},
                    "kelirVersion": ">=1.0.0 <2.0.0", "manifestVersion": "1.1.0", "name": "New",
                    "pluginId": "new-app", "publisher": "GAWS IT", "version": "0.1.0"
                }),
            ),
        )
        .unwrap();
        let report = validate(dir.path());
        let got: Vec<_> = report
            .violations
            .iter()
            .map(|v| (v.code, v.pointer.as_str(), v.severity))
            .collect();
        assert_eq!(got, [("KS-VAL-111", "/definitions", Severity::Warning)]);
        assert!(report.ok(false));
    }

    #[test]
    fn r16_r18_body_keys_must_match() {
        let f = Fixture::new();
        f.edit(Kind::Form, "pr_form", |v| {
            v["definition"]["formId"] = json!("other")
        });
        f.edit(Kind::Workflow, "pr_flow", |v| {
            v["definition"]
                .as_object_mut()
                .unwrap()
                .remove("workflowKey");
        });
        let codes = f.codes();
        assert!(
            codes.contains(&c("KS-VAL-101", "forms/pr_form.json", "/definition/formId")),
            "{codes:?}"
        );
        assert!(
            codes.contains(&c(
                "KS-VAL-102",
                "workflows/pr_flow.json",
                "/definition/workflowKey"
            )),
            "{codes:?}"
        );
    }

    #[test]
    fn karf_5_allow_list_required_and_values() {
        let f = Fixture::new();
        f.edit(Kind::DocumentType, "PR", |v| {
            v["numberingRule"]["nextSequence"] = json!(42);
            v["defaultSecurityLevel"] = json!("SECRET");
            v["description"] = Value::Null;
            v["workflows"][0]["validFrom"] = json!("2026-1-1");
        });
        f.edit(Kind::List, "my_prs", |v| {
            v["pageSize"] = json!(500);
            v["columns"][0]
                .as_object_mut()
                .unwrap()
                .remove("isSortable");
            v["entityId"] = json!("e-1");
        });
        let codes = f.codes();
        let pr = "document-types/pr.json";
        assert!(
            codes.contains(&c("KS-WSP-009", pr, "/numberingRule/nextSequence")),
            "{codes:?}"
        );
        assert!(
            codes.contains(&c("KS-WSP-014", pr, "/defaultSecurityLevel")),
            "{codes:?}"
        );
        assert!(
            codes.contains(&c("KS-WSP-014", pr, "/description")),
            "{codes:?}"
        );
        assert!(
            codes.contains(&c("KS-WSP-014", pr, "/workflows/0/validFrom")),
            "{codes:?}"
        );
        let list = "lists/my_prs.json";
        assert!(
            codes.contains(&c("KS-WSP-014", list, "/pageSize")),
            "{codes:?}"
        );
        assert!(
            codes.contains(&c("KS-WSP-013", list, "/columns/0/isSortable")),
            "{codes:?}"
        );
        assert!(
            codes.contains(&c("KS-WSP-009", list, "/entityId")),
            "{codes:?}"
        );
    }

    #[test]
    fn r35_a_type_code_not_in_capitals_is_a_warning() {
        let f = Fixture::new();
        assert!(!f.codes().iter().any(|v| v.0 == "KS-VAL-132"));
        let mut report = Report::default();
        let body = |code: &str| json!({ "typeCode": code }).as_object().unwrap().clone();
        check_type_code("f", &body("PO_LOCAL-1"), &mut report);
        check_type_code("f", &body("\u{e9}"), &mut report);
        assert!(report.violations.is_empty(), "only ASCII letters change");
        check_type_code("f", &body("Po"), &mut report);
        let v = &report.violations[0];
        assert_eq!((v.code, v.severity), ("KS-VAL-132", Severity::Warning));
        assert!(v.message.contains("`PO`"));
    }

    #[test]
    fn r23_one_unconditional_binding_with_the_lowest_priority() {
        let f = Fixture::new();
        f.edit(Kind::DocumentType, "PR", |v| {
            v["workflows"] = json!([
                { "workflowKey": "pr_flow", "priority": 2 },
                { "workflowKey": "pr_flow", "priority": 1, "conditionExpression": "{\"==\": [1, 1]}" }
            ]);
        });
        let report = validate(f.root());
        let pr = "document-types/pr.json";
        let codes: Vec<_> = report
            .violations
            .iter()
            .map(|v| (v.code, v.pointer.as_str(), v.severity))
            .collect();
        assert!(
            codes.contains(&("KS-VAL-130", "/workflows/0/priority", Severity::Error)),
            "{codes:?}"
        );
        assert!(
            codes.contains(&(
                "KS-VAL-131",
                "/workflows/1/conditionExpression",
                Severity::Warning
            )),
            "{codes:?}"
        );
        assert!(report.violations.iter().all(|v| v.file == pr));

        f.edit(Kind::DocumentType, "PR", |v| {
            v["workflows"] = json!([
                { "workflowKey": "pr_flow", "priority": 1 },
                { "workflowKey": "pr_flow", "priority": 2 }
            ]);
        });
        assert!(f.codes().contains(&c("KS-VAL-130", pr, "/workflows")));
    }

    #[test]
    fn a_document_type_is_judged_by_kelirs_rules_and_each_place_told_once() {
        let f = Fixture::new();
        f.edit(Kind::DocumentType, "PR", |v| {
            v["category"] = json!("Procurement");
            // KARF's table refuses these two as well.
            v["targetEntityType"] = json!("DOCUMENT");
            v["numberingRule"] = json!({
                "ruleTemplate": "PR-{year}", "sequenceScope": "YEAR",
                "sequencePadding": 21, "gapPolicy": "GAPLESS"
            });
        });
        let got: Vec<_> = validate(f.root())
            .violations
            .into_iter()
            .map(|v| (v.code, v.pointer, v.kelir_code))
            .collect();
        let kelir = |at: &str, code: &str| ("KS-VAL-100", at.to_string(), Some(code.to_string()));
        assert_eq!(
            got,
            [
                kelir("/category", "INVALID_FORMAT"),
                kelir("/numberingRule/ruleTemplate", "MISSING_SEQUENCE"),
                (
                    "KS-WSP-014",
                    "/numberingRule/sequencePadding".to_string(),
                    None
                ),
                ("KS-WSP-014", "/targetEntityType".to_string(), None),
            ]
        );
    }

    #[test]
    fn r26_menu_cycles_and_r27_unknown_list_routes() {
        let f = Fixture::new();
        f.edit(Kind::Menu, "procurement", |v| {
            v["parentMenuKey"] = json!("procurement_mine")
        });
        f.edit(Kind::Menu, "procurement_mine", |v| {
            v["routePath"] = json!("/lists/nowhere")
        });
        let report = validate(f.root());
        let codes: Vec<_> = report
            .violations
            .iter()
            .map(|v| (v.code, v.file.as_str(), v.severity))
            .collect();
        assert!(
            codes.contains(&("KS-VAL-150", "menus/procurement.json", Severity::Error)),
            "{codes:?}"
        );
        assert!(
            codes.contains(&("KS-VAL-150", "menus/procurement_mine.json", Severity::Error)),
            "{codes:?}"
        );
        assert!(
            codes.contains(&(
                "KS-VAL-151",
                "menus/procurement_mine.json",
                Severity::Warning
            )),
            "{codes:?}"
        );
    }

    #[test]
    fn r20_user_assignments_and_r25_filters_warn() {
        let f = Fixture::new();
        f.edit(Kind::Workflow, "pr_flow", |v| {
            v["definition"]["states"][0]["name"] = json!("USER: not an id");
            v["definition"]["states"][0]["task"] = json!({
                "taskDefinitionKey": "review", "taskName": "Review",
                "assignment": { "assigneeType": "USER", "userId": "u-1" }
            });
            v["definition"]["transitions"][0]["allowedBy"] = json!("USER:u-2");
        });
        f.edit(Kind::List, "my_prs", |v| {
            v["filters"][0]["filterKey"] = json!("department")
        });
        let codes = f.codes();
        let wf = "workflows/pr_flow.json";
        assert!(
            codes.contains(&c("KS-VAL-120", wf, "/definition/states/0/task/assignment")),
            "{codes:?}"
        );
        assert!(
            codes.contains(&c("KS-VAL-120", wf, "/definition/transitions/0/allowedBy")),
            "{codes:?}"
        );
        assert_eq!(
            codes.iter().filter(|v| v.0 == "KS-VAL-120").count(),
            2,
            "{codes:?}"
        );
        assert!(
            codes.contains(&c(
                "KS-VAL-140",
                "lists/my_prs.json",
                "/filters/0/filterKey"
            )),
            "{codes:?}"
        );
        let report = validate(f.root());
        assert!(report.ok(false), "warnings pass without --strict");
        assert!(!report.ok(true), "and fail with it");
    }

    #[test]
    fn r25_a_column_is_a_document_field_or_a_data_key_of_a_bound_form() {
        let f = Fixture::new();
        f.edit(Kind::Form, "pr_form", |v| {
            v["definition"]["components"] = json!([
                { "id": "f1", "role": "data", "type": "number", "key": "amount",
                  "label": "Amount", "validation": { "type": "number" } },
                { "id": "c1", "role": "layout", "type": "columns", "columns": [ { "components": [
                    { "id": "f2", "role": "data", "type": "textfield", "key": "costCentre",
                      "label": "Cost centre", "validation": { "type": "string" } } ] } ] },
                { "id": "g1", "role": "data", "type": "datagrid", "key": "lines", "label": "Lines",
                  "validation": { "type": "array" }, "components": [
                    { "id": "f3", "role": "data", "type": "textfield", "key": "item",
                      "label": "Item", "validation": { "type": "string" } } ] }
            ]);
        });
        let column = |key: &str| json!({ "columnKey": key, "label": key, "isSortable": false });
        f.edit(Kind::List, "my_prs", |v| {
            v["columns"] = json!([
                column("documentNumber"),
                column("submitted_at"),
                column("form_data.amount"),
                column("form_data.costCentre"),
                column("form_data.lines.item"),
                column("amount"),
                column("form_data.item"),
                column("form_data."),
                column("form_data.nope")
            ]);
        });
        let list = "lists/my_prs.json";
        let got: Vec<_> = f.codes().into_iter().filter(|v| v.1 == list).collect();
        assert_eq!(
            got,
            [5, 6, 7, 8].map(|i| c("KS-VAL-140", list, &format!("/columns/{i}/columnKey"))),
        );
        let report = validate(f.root());
        let said = |i: usize| {
            let at = format!("/columns/{i}/columnKey");
            report
                .violations
                .iter()
                .find(|v| v.pointer == at)
                .unwrap()
                .message
                .clone()
        };
        assert!(said(5).contains("no column `amount`"), "{}", said(5));
        assert!(
            said(6).contains("`item` is not a data key of form `pr_form`"),
            "{}",
            said(6)
        );
        assert!(report.ok(false) && !report.ok(true), "a warning");
    }

    #[test]
    fn r25_a_data_key_is_not_judged_without_every_bound_form() {
        let column = json!([{ "columnKey": "form_data.nope", "label": "x", "isSortable": false }]);
        // No document type names the list.
        let f = Fixture::new();
        f.edit(Kind::List, "my_prs", |v| v["columns"] = column.clone());
        f.edit(Kind::DocumentType, "PR", |v| {
            v.as_object_mut().unwrap().remove("listKey");
        });
        assert!(
            !f.codes().iter().any(|v| v.0 == "KS-VAL-140"),
            "{:?}",
            f.codes()
        );
        // The bound form is another app's.
        let f = Fixture::new();
        f.edit(Kind::List, "my_prs", |v| v["columns"] = column.clone());
        f.edit(Kind::DocumentType, "PR", |v| v["formKey"] = json!("theirs"));
        assert!(
            !f.codes().iter().any(|v| v.0 == "KS-VAL-140"),
            "{:?}",
            f.codes()
        );
    }

    #[test]
    fn non_canonical_files_warn_and_unparseable_files_error() {
        let f = Fixture::new();
        fs::write(
            f.root().join("lists/my_prs.json"),
            r#"{"title": "Mine", "listKey": "my_prs", "pageSize": 20, "status": "ACTIVE", "columns": [], "filters": []}"#,
        )
        .unwrap();
        fs::write(f.root().join("workflows/pr_flow.json"), "{ not json").unwrap();
        let codes = f.codes();
        assert!(
            codes.contains(&c("KS-WSP-006", "lists/my_prs.json", "")),
            "{codes:?}"
        );
        assert!(
            codes.contains(&c("KS-WSP-010", "workflows/pr_flow.json", "")),
            "{codes:?}"
        );
    }

    #[test]
    fn no_manifest_is_one_error() {
        let dir = tempfile::tempdir().unwrap();
        let report = validate(dir.path());
        assert_eq!(report.violations.len(), 1);
        assert_eq!(report.violations[0].code, "KS-WSP-010");
    }

    /// The violations that came from `kelir-schema`: file, pointer, Kelir's code.
    fn kelir_codes(f: &Fixture) -> Vec<(String, String, String)> {
        validate(f.root())
            .violations
            .into_iter()
            .filter(|v| v.code == "KS-VAL-100")
            .map(|v| {
                assert_eq!(v.severity, Severity::Error);
                (v.file, v.pointer, v.kelir_code.expect("Kelir's code"))
            })
            .collect()
    }

    #[test]
    fn kelirs_jfss_rules_refuse_a_form() {
        let f = Fixture::new();
        let field = |calculate: Value| {
            json!({ "id": "total", "role": "data", "type": "number", "key": "total",
                    "label": "Total", "validation": { "type": "number" }, "calculate": calculate })
        };
        let refused = |f: &Fixture| kelir_codes(f);
        let at = |pointer: &str, code: &str| {
            vec![(
                "forms/pr_form.json".to_string(),
                pointer.to_string(),
                code.to_string(),
            )]
        };

        f.edit(Kind::Form, "pr_form", |v| {
            v["definition"]["components"] = json!([field(json!({ "+": [1, 2] }))])
        });
        assert_eq!(refused(&f), vec![]);

        // Refused at save.
        f.edit(Kind::Form, "pr_form", |v| {
            v["definition"]["components"] = json!([field(json!({ "launch": [1] }))])
        });
        assert_eq!(
            refused(&f),
            at(
                "/definition/components/0/calculate",
                "OPERATOR_NOT_REGISTERED"
            )
        );

        // Accepted at save, refused at publish.
        f.edit(Kind::Form, "pr_form", |v| {
            v["definition"]["components"] = json!([field(json!({ "var": { "+": [1, 2] } }))])
        });
        assert_eq!(
            refused(&f),
            at(
                "/definition/components/0/calculate",
                "EXPRESSION_PATH_COMPUTED"
            )
        );
    }

    #[test]
    fn kelirs_jwss_rules_refuse_a_workflow() {
        let f = Fixture::new();
        let wf = "workflows/pr_flow.json".to_string();

        // Refused at save. The publish checks wait until it is fixed, as Kelir's do.
        f.edit(Kind::Workflow, "pr_flow", |v| {
            let t = &mut v["definition"]["transitions"][0];
            t["to"] = json!("NOWHERE");
            t["condition"] = json!({ "var": "document.colour" });
        });
        let codes = kelir_codes(&f);
        assert!(
            codes
                .iter()
                .any(|(file, at, _)| *file == wf && at == "/definition/transitions/0/to"),
            "{codes:?}"
        );
        assert!(
            codes
                .iter()
                .all(|(_, _, c)| c != "CONDITION_PATH_NOT_BUILT"),
            "{codes:?}"
        );

        // Accepted at save, refused at publish.
        f.edit(Kind::Workflow, "pr_flow", |v| {
            let t = &mut v["definition"]["transitions"][0];
            t["to"] = json!("DONE");
            t["allowedBy"] = json!({ "assigneeType": "ROLE", "roleCode": "BUYER",
                                     "departmentScope": "IT" });
        });
        assert_eq!(
            kelir_codes(&f),
            vec![
                (
                    wf.clone(),
                    "/definition/transitions/0/allowedBy/departmentScope".to_string(),
                    "ROLE_TAKES_NO_SCOPE".to_string()
                ),
                (
                    wf,
                    "/definition/transitions/0/condition".to_string(),
                    "CONDITION_PATH_NOT_BUILT".to_string()
                ),
            ]
        );
    }
}
