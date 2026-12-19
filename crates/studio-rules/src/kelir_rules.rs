//! Kelir's own rules, run offline (System Design §12, step 2).
//!
//! Every rule here is `kelir-schema`'s, the crate Kelir's server validates with
//! (ADR-0004). This module calls it in the order Kelir does and turns its
//! dotted paths into JSON Pointers into the file. It holds no rule of its own.

use kelir_schema::error::ValidationDetail;
use kelir_schema::rad::domain::{engine, jfss};
use kelir_schema::workflow::domain::jwss;
use serde_json::{Map, Value};

use crate::model::Kind;

/// The Kelir commit `kelir-schema` is pinned to in `Cargo.toml`, until a Kelir
/// tag contains it (ADR-0004 §5). A test holds the two equal.
pub const SCHEMA_REV: &str = "2a191e02b51415e5b18619abac4d6d28d28e5e9f";

/// `<Kelir version>+<short commit>`. The version alone would name `v1.0.0`,
/// which does not contain the crate.
pub fn schema_version() -> String {
    format!("{}+{}", kelir_schema::VERSION, &SCHEMA_REV[..7])
}

/// One refusal Kelir would give.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// A JSON Pointer into the file.
    pub pointer: String,
    /// Kelir's rule code, unchanged.
    pub code: String,
    pub message: String,
}

/// What Kelir refuses in this file without reading a tenant: a form's or a
/// workflow's `definition` by `kelir-schema`, and a document type by Kelir's
/// rules as [`crate::document_type_rules`] holds them. Empty for a list or a
/// menu, which Kelir has no such rules for.
///
/// Kelir runs its publish checks only on a definition its save checks accept,
/// and so does this.
pub fn check(kind: Kind, body: &Map<String, Value>) -> Vec<Refusal> {
    match kind {
        Kind::Form | Kind::Workflow => {}
        Kind::DocumentType => return crate::document_type_rules::check(body),
        Kind::List | Kind::Menu => return Vec::new(),
    }
    let Some(definition) = body.get("definition") else {
        return Vec::new();
    };
    let mut details = match kind {
        Kind::Form => jfss::validate_definition(definition),
        Kind::Workflow => jwss::validate_definition(definition),
        _ => unreachable!("returned above"),
    };
    if details.is_empty() {
        details = match kind {
            Kind::Form => engine::computed_path_errors(definition),
            _ => {
                let mut publish = jwss::role_scope_errors(definition);
                publish.extend(jwss::condition_path_errors(definition));
                publish
            }
        };
    }
    details
        .into_iter()
        .map(|d: ValidationDetail| Refusal {
            pointer: pointer_of(body, &d.path),
            code: d.code,
            message: d.message,
        })
        .collect()
}

/// `definition.components.0.key` as `/definition/components/0/key`.
///
/// A member name may itself hold a dot, so the path is read against the file:
/// the reading that reaches deepest wins. What the file does not hold (a
/// missing member) is split at its dots.
pub fn pointer_of(body: &Map<String, Value>, path: &str) -> String {
    let mut best = (0, Vec::new());
    descend_object(body, path, 0, &mut Vec::new(), &mut best);
    let (read, mut tokens) = best;
    let rest = path[read..].trim_start_matches('.');
    if !rest.is_empty() {
        tokens.extend(rest.split('.').map(str::to_string));
    }
    tokens
        .iter()
        .map(|t| format!("/{}", crate::escape(t)))
        .collect()
}

type Best = (usize, Vec<String>);

fn descend(v: &Value, path: &str, read: usize, at: &mut Vec<String>, best: &mut Best) {
    if read > best.0 {
        *best = (read, at.clone());
    }
    match v {
        Value::Object(map) => descend_object(map, path, read, at, best),
        Value::Array(items) => {
            for (end, token) in heads(path, read).take(1) {
                if let Some(item) = token.parse::<usize>().ok().and_then(|i| items.get(i)) {
                    at.push(token.to_string());
                    descend(item, path, end, at, best);
                    at.pop();
                }
            }
        }
        _ => {}
    }
}

fn descend_object(
    map: &Map<String, Value>,
    path: &str,
    read: usize,
    at: &mut Vec<String>,
    best: &mut Best,
) {
    for (end, token) in heads(path, read) {
        // The meta-schema's paths keep RFC 6901 escapes; the other rules' do not.
        let found = map.get_key_value(token).or_else(|| {
            let raw = token.replace("~1", "/").replace("~0", "~");
            map.get_key_value(&raw)
        });
        if let Some((name, member)) = found {
            at.push(name.clone());
            descend(member, path, end, at, best);
            at.pop();
        }
    }
}

/// Each run of segments that could be the next name after byte `read`,
/// shortest first, with the byte it ends at.
fn heads(path: &str, read: usize) -> impl Iterator<Item = (usize, &str)> {
    let start = if read == 0 { 0 } else { read + 1 };
    let rest = path.get(start..).unwrap_or("");
    rest.match_indices('.')
        .map(|(i, _)| i)
        .chain((!rest.is_empty()).then_some(rest.len()))
        .map(move |i| (start + i, &rest[..i]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn the_stated_commit_is_the_one_cargo_pins() {
        let manifest = include_str!("../../../Cargo.toml");
        assert!(manifest.contains(&format!("rev = \"{SCHEMA_REV}\"")));
    }

    #[test]
    fn a_dotted_path_becomes_a_pointer_into_the_file() {
        let body = map(json!({ "definition": {
            "components": [ { "key": "a" }, { "key": "a" } ],
            "lookupBindings": { "cost.centre": { "source": "x" }, "a/b": { "source": 1 } }
        } }));
        for (path, pointer) in [
            ("definition", "/definition"),
            (
                "definition.components.1.key",
                "/definition/components/1/key",
            ),
            (
                "definition.lookupBindings.cost.centre.source",
                "/definition/lookupBindings/cost.centre/source",
            ),
            (
                "definition.lookupBindings.a~1b.source",
                "/definition/lookupBindings/a~1b/source",
            ),
            (
                "definition.lookupBindings.a/b.source",
                "/definition/lookupBindings/a~1b/source",
            ),
            // Members the file lacks.
            (
                "definition.components.0.rules.0",
                "/definition/components/0/rules/0",
            ),
            (
                "definition.components.7.key",
                "/definition/components/7/key",
            ),
        ] {
            assert_eq!(pointer_of(&body, path), pointer, "for {path}");
        }
    }

    #[test]
    fn kinds_without_a_kelir_validator_have_no_refusals() {
        let body = map(json!({ "definition": 1 }));
        for kind in [Kind::DocumentType, Kind::List, Kind::Menu] {
            assert_eq!(check(kind, &body), Vec::new());
        }
    }
}
