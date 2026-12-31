//! System Design §13: how a definition differs, as JSON-Pointer changes and as
//! a unified diff of canonical bytes (FR-DIFF-002).
//!
//! Changes read from the remote to the local file: what `apply` would change.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use similar::TextDiff;

/// Array elements carrying one of these are matched by it, so inserting a
/// field is one `add`, not a cascade of `replace`s.
const IDENTITIES: [&str; 5] = ["key", "code", "columnKey", "filterKey", "workflowKey"];

/// What matches the elements of an array when not every one carries one of
/// [`IDENTITIES`]. A form's layout and display components have no `key`, and
/// JFSS §4.1 gives every component an `id` no other has, so a field put
/// between them is still one `add`.
const INSTANCE: &str = "id";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub op: Op,
    pub path: String,
    pub summary: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    Add,
    Remove,
    Replace,
    Move,
}

impl Op {
    pub fn sign(self) -> char {
        match self {
            Op::Add => '+',
            Op::Remove => '-',
            Op::Replace | Op::Move => '~',
        }
    }
}

/// The changes that turn `from` into `to`.
pub fn structural(from: &Value, to: &Value) -> Vec<Change> {
    let mut out = Vec::new();
    walk(from, to, &mut String::new(), &mut out);
    out
}

fn walk(from: &Value, to: &Value, path: &mut String, out: &mut Vec<Change>) {
    match (from, to) {
        (Value::Object(a), Value::Object(b)) => {
            for (name, av) in a {
                let len = path.len();
                push_token(path, name);
                match b.get(name) {
                    Some(bv) => walk(av, bv, path, out),
                    None => out.push(change(Op::Remove, path, removed(av))),
                }
                path.truncate(len);
            }
            for (name, bv) in b {
                if !a.contains_key(name) {
                    let len = path.len();
                    push_token(path, name);
                    out.push(change(Op::Add, path, added(bv)));
                    path.truncate(len);
                }
            }
        }
        (Value::Array(a), Value::Array(b)) => match (identities(a), identities(b)) {
            (Some(ia), Some(ib)) => walk_by_identity(a, b, &ia, &ib, path, out),
            _ => {
                for i in 0..a.len().max(b.len()) {
                    let len = path.len();
                    push_token(path, &i.to_string());
                    match (a.get(i), b.get(i)) {
                        (Some(av), Some(bv)) => walk(av, bv, path, out),
                        (Some(av), None) => out.push(change(Op::Remove, path, removed(av))),
                        (None, Some(bv)) => out.push(change(Op::Add, path, added(bv))),
                        (None, None) => {}
                    }
                    path.truncate(len);
                }
            }
        },
        _ if from == to => {}
        _ => out.push(change(
            Op::Replace,
            path,
            format!("{} → {}", short(from), short(to)),
        )),
    }
}

/// Matched by identity: removals at their old index, additions and changes at
/// their new one, and one `move` when the common elements changed order.
fn walk_by_identity(
    a: &[Value],
    b: &[Value],
    ia: &[String],
    ib: &[String],
    path: &mut String,
    out: &mut Vec<Change>,
) {
    for (i, id) in ia.iter().enumerate() {
        if !ib.contains(id) {
            let len = path.len();
            push_token(path, &i.to_string());
            out.push(change(Op::Remove, path, removed(&a[i])));
            path.truncate(len);
        }
    }
    for (j, id) in ib.iter().enumerate() {
        let len = path.len();
        push_token(path, &j.to_string());
        match ia.iter().position(|x| x == id) {
            Some(i) => walk(&a[i], &b[j], path, out),
            None => out.push(change(Op::Add, path, added(&b[j]))),
        }
        path.truncate(len);
    }
    let order_a: Vec<&String> = ia.iter().filter(|id| ib.contains(id)).collect();
    let order_b: Vec<&String> = ib.iter().filter(|id| ia.contains(id)).collect();
    if order_a != order_b {
        out.push(change(Op::Move, path, "order changed".into()));
    }
}

/// Each element's identity, when every element is an object with a unique one
/// under the same identity field, or else under [`INSTANCE`].
fn identities(items: &[Value]) -> Option<Vec<String>> {
    let first = items.first()?;
    IDENTITIES
        .iter()
        .filter(|f| first.get(**f).is_some_and(Value::is_string))
        .chain([&INSTANCE])
        .find_map(|field| identities_by(items, field))
}

fn identities_by(items: &[Value], field: &str) -> Option<Vec<String>> {
    let ids: Vec<String> = items
        .iter()
        .map(|v| v.get(field).and_then(Value::as_str).map(str::to_string))
        .collect::<Option<_>>()?;
    let mut sorted = ids.clone();
    sorted.sort();
    sorted.dedup();
    (sorted.len() == ids.len()).then_some(ids)
}

fn change(op: Op, path: &str, summary: String) -> Change {
    Change {
        op,
        path: if path.is_empty() {
            "/".into()
        } else {
            path.to_string()
        },
        summary,
    }
}

fn identity_of(v: &Value) -> Option<&str> {
    IDENTITIES
        .iter()
        .chain([&INSTANCE])
        .find_map(|f| v.get(*f).and_then(Value::as_str))
}

fn added(v: &Value) -> String {
    match identity_of(v) {
        Some(id) => format!("`{id}` added"),
        None => short(v),
    }
}

fn removed(v: &Value) -> String {
    match identity_of(v) {
        Some(id) => format!("`{id}` removed"),
        None => format!("{} removed", short(v)),
    }
}

/// A value on one line, cut to 60 characters.
fn short(v: &Value) -> String {
    let text = v.to_string();
    if text.chars().count() <= 60 {
        text
    } else {
        let cut: String = text.chars().take(57).collect();
        format!("{cut}...")
    }
}

/// RFC 6901: `~` as `~0`, `/` as `~1`.
fn push_token(path: &mut String, token: &str) {
    path.push('/');
    path.push_str(&token.replace('~', "~0").replace('/', "~1"));
}

/// `--unified`: the diff `git diff` would show between the canonical bytes.
pub fn unified(from: &[u8], to: &[u8], from_name: &str, to_name: &str) -> String {
    let from = String::from_utf8_lossy(from);
    let to = String::from_utf8_lossy(to);
    TextDiff::from_lines(from.as_ref(), to.as_ref())
        .unified_diff()
        .context_radius(3)
        .header(from_name, to_name)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ops(changes: &[Change]) -> Vec<(char, &str, &str)> {
        changes
            .iter()
            .map(|c| (c.op.sign(), c.path.as_str(), c.summary.as_str()))
            .collect()
    }

    #[test]
    fn equal_values_have_no_changes() {
        let v = json!({ "a": [1, { "b": null }] });
        assert!(structural(&v, &v).is_empty());
    }

    #[test]
    fn scalars_members_and_positions() {
        let from = json!({ "title": "Items", "gone": 1, "list": [1, 2] });
        let to = json!({ "title": "Line items", "new": true, "list": [1, 3, 4] });
        assert_eq!(
            ops(&structural(&from, &to)),
            vec![
                ('~', "/title", "\"Items\" → \"Line items\""),
                ('-', "/gone", "1 removed"),
                ('~', "/list/1", "2 → 3"),
                ('+', "/list/2", "4"),
                ('+', "/new", "true"),
            ]
        );
    }

    #[test]
    fn components_match_by_key_so_an_insert_is_one_add() {
        let from = json!({ "components": [ { "key": "a" }, { "key": "b", "label": "B" } ] });
        let to = json!({ "components": [ { "key": "a" }, { "key": "x" }, { "key": "b", "label": "Bee" } ] });
        assert_eq!(
            ops(&structural(&from, &to)),
            vec![
                ('+', "/components/1", "`x` added"),
                ('~', "/components/2/label", "\"B\" → \"Bee\""),
            ]
        );
    }

    #[test]
    fn components_without_a_key_among_them_match_by_id() {
        let field = |id: &str, key: &str| json!({ "id": id, "role": "data", "key": key });
        let from = json!({ "components": [
            field("f1", "name"),
            { "id": "c1", "role": "layout", "columns": [ { "components": [ field("f2", "from") ] } ] },
            { "id": "a1", "role": "display", "content": "Note" },
            field("f3", "days")
        ] });
        let to = json!({ "components": [
            field("f1", "name"),
            field("f9", "phone"),
            { "id": "c1", "role": "layout", "columns": [ { "components": [ field("f2", "from"), field("f8", "to") ] } ] },
            { "id": "s1", "role": "display", "content": "Rule" },
            field("f3", "daysOff")
        ] });
        assert_eq!(
            ops(&structural(&from, &to)),
            vec![
                ('-', "/components/2", "`a1` removed"),
                ('+', "/components/1", "`phone` added"),
                ('+', "/components/2/columns/0/components/1", "`to` added"),
                ('+', "/components/3", "`s1` added"),
                ('~', "/components/4/key", "\"days\" → \"daysOff\""),
            ]
        );
    }

    #[test]
    fn elements_with_no_identity_of_any_kind_match_by_position() {
        let from = json!([ { "key": "a" }, { "label": "x" } ]);
        let to = json!([ { "label": "y" }, { "key": "a" } ]);
        assert_eq!(structural(&from, &to).len(), 4);
        // Two with one `id` are not told apart by it.
        let from = json!([ { "id": "a", "n": 1 }, { "id": "a", "n": 2 } ]);
        let to = json!([ { "id": "a", "n": 2 }, { "id": "a", "n": 1 } ]);
        assert_eq!(structural(&from, &to).len(), 2);
    }

    #[test]
    fn a_removal_and_a_reorder_by_identity() {
        let from = json!([ { "columnKey": "a" }, { "columnKey": "b" }, { "columnKey": "c" } ]);
        let to = json!([ { "columnKey": "c" }, { "columnKey": "a" } ]);
        assert_eq!(
            ops(&structural(&from, &to)),
            vec![('-', "/1", "`b` removed"), ('~', "/", "order changed")]
        );
    }

    #[test]
    fn pointer_tokens_are_escaped() {
        let changes = structural(&json!({}), &json!({ "a/b~c": 1 }));
        assert_eq!(changes[0].path, "/a~1b~0c");
    }

    #[test]
    fn unified_shows_canonical_lines() {
        let text = unified(
            b"{\n  \"a\": 1\n}\n",
            b"{\n  \"a\": 2\n}\n",
            "a/x.json",
            "b/x.json",
        );
        assert!(text.contains("--- a/x.json\n+++ b/x.json\n"));
        assert!(text.contains("-  \"a\": 1\n+  \"a\": 2\n"));
    }
}
