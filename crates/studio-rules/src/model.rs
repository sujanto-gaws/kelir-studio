//! The five definition kinds and references to them (System Design §3).

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Form,
    Workflow,
    DocumentType,
    List,
    Menu,
}

impl Kind {
    pub const ALL: [Kind; 5] = [
        Kind::Form,
        Kind::Workflow,
        Kind::DocumentType,
        Kind::List,
        Kind::Menu,
    ];

    /// The folder under the app root (KARF §2).
    pub fn folder(self) -> &'static str {
        match self {
            Kind::Form => "forms",
            Kind::Workflow => "workflows",
            Kind::DocumentType => "document-types",
            Kind::List => "lists",
            Kind::Menu => "menus",
        }
    }

    /// The property that holds the key, in a file and in Kelir's rows.
    pub fn key_field(self) -> &'static str {
        match self {
            Kind::Form => "formKey",
            Kind::Workflow => "workflowKey",
            Kind::DocumentType => "typeCode",
            Kind::List => "listKey",
            Kind::Menu => "menuKey",
        }
    }

    /// The array in the manifest's `definitions` (KARF §3.3).
    pub fn manifest_field(self) -> &'static str {
        match self {
            Kind::Form => "forms",
            Kind::Workflow => "workflows",
            Kind::DocumentType => "documentTypes",
            Kind::List => "lists",
            Kind::Menu => "menus",
        }
    }

    /// The name commands and `externals` use (CLI Specification §4.1).
    pub fn name(self) -> &'static str {
        match self {
            Kind::Form => "form",
            Kind::Workflow => "workflow",
            Kind::DocumentType => "document-type",
            Kind::List => "list",
            Kind::Menu => "menu",
        }
    }

    /// The kind as a manifest's `externals` names it (PMS 1.1.0 §3.2).
    pub fn external_name(self) -> &'static str {
        match self {
            Kind::DocumentType => "documentType",
            other => other.name(),
        }
    }

    pub fn from_external_name(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.external_name() == name)
    }

    pub fn from_name(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == name)
    }

    /// Forms and workflows have revisions; the rest are written in place.
    pub fn is_versioned(self) -> bool {
        matches!(self, Kind::Form | Kind::Workflow)
    }

    /// Kelir's collection route, under `/api/v1`.
    pub fn route(self) -> &'static str {
        match self {
            Kind::Form => "/rad/forms",
            Kind::Workflow => "/workflow/definitions",
            Kind::DocumentType => "/document-types",
            Kind::List => "/rad/lists",
            Kind::Menu => "/rad/menus",
        }
    }

    /// The live status of a versioned kind's revision.
    pub fn live_status(self) -> Option<&'static str> {
        match self {
            Kind::Form => Some("PUBLISHED"),
            Kind::Workflow => Some("ACTIVE"),
            _ => None,
        }
    }

    /// The row field that numbers a versioned kind's revisions.
    pub fn revision_field(self) -> Option<&'static str> {
        match self {
            Kind::Form => Some("revision"),
            Kind::Workflow => Some("version"),
            _ => None,
        }
    }

    /// How a revision number is written: `r5` for forms, `v3` for workflows.
    pub fn revision_label(self, revision: i64) -> String {
        match self {
            Kind::Workflow => format!("v{revision}"),
            _ => format!("r{revision}"),
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A definition named by kind and key. Keys order by bytes, as Kelir spells them.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DefRef {
    pub kind: Kind,
    pub key: String,
}

impl DefRef {
    pub fn new(kind: Kind, key: impl Into<String>) -> Self {
        Self {
            kind,
            key: key.into(),
        }
    }

    /// `<kind>/<key>`, as `--only` takes it.
    pub fn parse(s: &str) -> Option<DefRef> {
        let (kind, key) = s.split_once('/')?;
        let kind = Kind::from_name(kind)?;
        (!key.is_empty()).then(|| DefRef::new(kind, key))
    }

    /// The file's path relative to the app root, `/`-separated (KARF R-3).
    pub fn path(&self) -> String {
        format!("{}/{}.json", self.kind.folder(), self.key.to_lowercase())
    }
}

impl fmt::Display for DefRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.kind, self.key)
    }
}

/// KARF R-3: lower-cased, a key must be a portable file name.
pub fn is_portable_key(key: &str) -> bool {
    let lower = key.to_lowercase();
    let bytes = lower.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return false;
    }
    // Windows keeps these names for devices whatever follows the first dot, and
    // drops a dot that ends a name (KARF §7.1).
    const RESERVED: [&str; 4] = ["con", "prn", "aux", "nul"];
    let stem = lower.split('.').next().unwrap_or_default();
    let device = RESERVED.contains(&stem)
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'));
    if device || lower.ends_with('.') {
        return false;
    }
    let first_ok = bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit();
    first_ok
        && bytes[1..].iter().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_windows_cannot_hold_as_a_file_name_is_not_portable() {
        for key in [
            "con", "CON", "nul", "prn", "aux", "com1", "LPT9", "nul.v2", "con.form", "note.",
        ] {
            assert!(!is_portable_key(key), "{key}");
        }
        for key in [
            "console",
            "com",
            "com0",
            "com10",
            "lpt",
            "nullable",
            "a.con",
            "auxiliary",
            "note.v2",
        ] {
            assert!(is_portable_key(key), "{key}");
        }
    }

    #[test]
    fn a_reference_parses_from_kind_slash_key() {
        assert_eq!(
            DefRef::parse("document-type/PR"),
            Some(DefRef::new(Kind::DocumentType, "PR"))
        );
        assert_eq!(DefRef::parse("form/"), None);
        assert_eq!(DefRef::parse("widget/x"), None);
    }

    #[test]
    fn the_file_name_is_the_key_lower_cased() {
        assert_eq!(
            DefRef::new(Kind::DocumentType, "PR").path(),
            "document-types/pr.json"
        );
    }

    #[test]
    fn portable_keys_follow_r3() {
        assert!(is_portable_key("purchase_requisition"));
        assert!(is_portable_key("PR"));
        assert!(is_portable_key("a.b-c_1"));
        assert!(!is_portable_key("_leading"));
        assert!(!is_portable_key("has space"));
        assert!(!is_portable_key("slash/key"));
        assert!(!is_portable_key(""));
        assert!(!is_portable_key(&"a".repeat(65)));
    }
}
