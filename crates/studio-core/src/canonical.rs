//! KARF §4: the one byte form of every file the studio writes.
//!
//! Objects are sorted by member name at every depth, except inside a form's or a
//! workflow's `definition`, whose member order is kept as authored (R-10). Arrays
//! keep their order (R-11). Strings use the shortest escape (R-12), numbers are
//! written as ECMAScript writes them (R-13), and the file ends with one LF (R-8).

use serde_json::{Number, Value};
use sha2::{Digest as _, Sha256};

use crate::model::Kind;

/// The canonical bytes of a file. `kind` is `None` for the manifest and the
/// environments file, which are sorted throughout.
pub fn to_bytes(kind: Option<Kind>, value: &Value) -> Vec<u8> {
    let mut out = String::new();
    write_value(&mut out, value, 0, Order::Top(kind));
    out.push('\n');
    out.into_bytes()
}

/// KARF §4.2: `sha256:` and the lowercase hex SHA-256 of the bytes.
pub fn digest(bytes: &[u8]) -> String {
    let hash = Sha256::digest(bytes);
    let mut out = String::with_capacity(7 + 64);
    out.push_str("sha256:");
    for byte in hash.iter() {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// `value` with every object's members in the order `model` has them, and
/// members `model` lacks after those. Kelir stores definitions as `jsonb`,
/// which keeps no member order, so what it returns is laid out like the file
/// it is compared with or written over.
pub fn in_order_of(value: &Value, model: &Value) -> Value {
    match (value, model) {
        (Value::Object(v), Value::Object(m)) => {
            let shared = m.iter().filter_map(|(k, mv)| Some((k, v.get(k)?, mv)));
            let mut out: serde_json::Map<String, Value> = shared
                .map(|(k, vv, mv)| (k.clone(), in_order_of(vv, mv)))
                .collect();
            for (k, vv) in v {
                if !m.contains_key(k) {
                    out.insert(k.clone(), vv.clone());
                }
            }
            Value::Object(out)
        }
        (Value::Array(v), Value::Array(m)) => Value::Array(
            v.iter()
                .enumerate()
                .map(|(i, vv)| in_order_of(vv, counterpart(vv, i, m)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

/// The element of `model` that `value`, at `i`, was before elements were added,
/// removed or moved: the same one, else the one it names, else the one there.
fn counterpart<'a>(value: &Value, i: usize, model: &'a [Value]) -> &'a Value {
    let at = model.get(i);
    let named = |name: &str| {
        let id = value.get(name)?.as_str()?;
        model.iter().find(|m| m[name] == id)
    };
    at.filter(|m| *m == value)
        .or_else(|| model.iter().find(|m| *m == value))
        .or_else(|| ["id", "key", "code"].into_iter().find_map(named))
        .or(at)
        .unwrap_or(&Value::Null)
}

#[derive(Clone, Copy)]
enum Order {
    /// The file's top-level object, which decides where order is preserved.
    Top(Option<Kind>),
    Sorted,
    Preserved,
}

fn write_value(out: &mut String, value: &Value, indent: usize, order: Order) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&number(n)),
        Value::String(s) => out.push_str(&string(s)),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            let inner = match order {
                Order::Preserved => Order::Preserved,
                _ => Order::Sorted,
            };
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                newline(out, indent + 1);
                write_value(out, item, indent + 1, inner);
            }
            newline(out, indent);
            out.push(']');
        }
        Value::Object(map) => {
            if map.is_empty() {
                out.push_str("{}");
                return;
            }
            let mut members: Vec<(&String, &Value)> = map.iter().collect();
            if !matches!(order, Order::Preserved) {
                // `str` orders by bytes, which for UTF-8 is code-point order.
                members.sort_by(|a, b| a.0.cmp(b.0));
            }
            out.push('{');
            for (i, (name, member)) in members.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                newline(out, indent + 1);
                out.push_str(&string(name));
                out.push_str(": ");
                let child = match order {
                    Order::Top(Some(kind)) if kind.is_versioned() && name == "definition" => {
                        Order::Preserved
                    }
                    Order::Preserved => Order::Preserved,
                    _ => Order::Sorted,
                };
                write_value(out, member, indent + 1, child);
            }
            newline(out, indent);
            out.push('}');
        }
    }
}

fn newline(out: &mut String, indent: usize) {
    out.push('\n');
    for _ in 0..indent {
        out.push_str("  ");
    }
}

/// R-12. `serde_json` escapes exactly `"`, `\`, the short forms and `\u00XX`
/// for the other C0 controls, and writes every other character literally.
fn string(s: &str) -> String {
    serde_json::to_string(s).expect("a string always serialises")
}

/// R-13. Integers as they are; other numbers as ECMAScript's `Number::toString`.
fn number(n: &Number) -> String {
    if let Some(i) = n.as_i64() {
        return i.to_string();
    }
    if let Some(u) = n.as_u64() {
        return u.to_string();
    }
    js_number(n.as_f64().expect("a JSON number is finite"))
}

/// ECMAScript 2023 §6.1.6.1.20, `Number::toString(x)` with radix 10.
pub fn js_number(x: f64) -> String {
    if x == 0.0 {
        return "0".into();
    }
    if x < 0.0 {
        return format!("-{}", js_number(-x));
    }
    // Rust's `{:e}` writes the shortest digits that round-trip, as ECMAScript requires.
    let exp_form = format!("{x:e}");
    let (mantissa, exponent) = exp_form.split_once('e').expect("`{:e}` writes an exponent");
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let k = digits.len() as i64;
    let n = exponent.parse::<i64>().expect("a decimal exponent") + 1;

    if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        let (int, frac) = digits.split_at(n as usize);
        format!("{int}.{frac}")
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let sign = if e < 0 { '-' } else { '+' };
        let (first, rest) = digits.split_at(1);
        if rest.is_empty() {
            format!("{first}e{sign}{}", e.abs())
        } else {
            format!("{first}.{rest}e{sign}{}", e.abs())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text(kind: Option<Kind>, value: &Value) -> String {
        String::from_utf8(to_bytes(kind, value)).unwrap()
    }

    #[test]
    fn r8_r9_two_space_indent_one_member_per_line_and_one_trailing_lf() {
        let v = json!({ "b": [1, 2], "a": {}, "c": [] });
        assert_eq!(
            text(None, &v),
            "{\n  \"a\": {},\n  \"b\": [\n    1,\n    2\n  ],\n  \"c\": []\n}\n"
        );
    }

    #[test]
    fn r10_sorts_by_name_at_every_depth_outside_a_definition() {
        let v: Value =
            serde_json::from_str(r#"{"z": {"y": 1, "x": 2}, "listKey": "l", "columns": [{"label": "L", "columnKey": "k"}]}"#)
                .unwrap();
        assert_eq!(
            text(Some(Kind::List), &v),
            "{\n  \"columns\": [\n    {\n      \"columnKey\": \"k\",\n      \"label\": \"L\"\n    }\n  ],\n  \"listKey\": \"l\",\n  \"z\": {\n    \"x\": 2,\n    \"y\": 1\n  }\n}\n"
        );
    }

    #[test]
    fn r10_keeps_a_form_definition_in_authored_order() {
        let v: Value = serde_json::from_str(
            r#"{"title": "T", "formKey": "f", "definition": {"formId": "f", "components": [{"key": "a", "type": "text", "label": "A"}]}}"#,
        )
        .unwrap();
        let out = text(Some(Kind::Form), &v);
        assert!(
            out.starts_with("{\n  \"definition\": {\n    \"formId\": \"f\",\n    \"components\"")
        );
        assert!(
            out.contains("\"key\": \"a\",\n        \"type\": \"text\",\n        \"label\": \"A\"")
        );
        assert!(out.ends_with("  \"formKey\": \"f\",\n  \"title\": \"T\"\n}\n"));
    }

    #[test]
    fn r10_sorts_a_definition_member_of_an_in_place_kind() {
        let v: Value = serde_json::from_str(r#"{"definition": {"b": 1, "a": 2}}"#).unwrap();
        assert!(text(Some(Kind::List), &v).contains("\"a\": 2,\n    \"b\": 1"));
    }

    #[test]
    fn r12_uses_the_shortest_escape() {
        let v = json!({ "s": "q\" b\\ n\n t\t c\u{1} / é 中" });
        assert_eq!(
            text(None, &v),
            "{\n  \"s\": \"q\\\" b\\\\ n\\n t\\t c\\u0001 / é 中\"\n}\n"
        );
    }

    #[test]
    fn r13_writes_numbers_as_ecmascript_does() {
        let cases = [
            ("1.0", "1"),
            ("-0.0", "0"),
            ("0.1", "0.1"),
            ("1.5", "1.5"),
            ("123456789.125", "123456789.125"),
            ("1e21", "1e+21"),
            ("1.5e21", "1.5e+21"),
            ("1e20", "100000000000000000000"),
            ("0.000001", "0.000001"),
            ("0.0000001", "1e-7"),
            ("1.25e-7", "1.25e-7"),
            ("-2.5", "-2.5"),
            ("12", "12"),
            ("-12", "-12"),
            ("18446744073709551615", "18446744073709551615"),
        ];
        for (input, want) in cases {
            let v: Value = serde_json::from_str(input).unwrap();
            assert_eq!(text(None, &v).trim_end(), want, "for {input}");
        }
    }

    #[test]
    fn digest_is_sha256_of_the_canonical_bytes() {
        assert_eq!(
            digest(b""),
            "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn canonical_form_is_a_fixed_point() {
        let v: Value = serde_json::from_str(
            r#"{"formKey": "f", "definition": {"z": [1, {"b": null, "a": true}], "a": 1.5}}"#,
        )
        .unwrap();
        let once = to_bytes(Some(Kind::Form), &v);
        let reparsed: Value = serde_json::from_slice(&once).unwrap();
        assert_eq!(to_bytes(Some(Kind::Form), &reparsed), once);
    }

    #[test]
    fn an_element_keeps_its_own_order_when_others_move() {
        let file = serde_json::json!([
            { "id": "a", "z": 1, "b": 2 },
            { "b": 2, "id": "b", "z": 1 },
            { "to": "x", "from": "y" }
        ]);
        let edited = serde_json::json!([
            { "z": 0, "new": 1, "id": "n" },
            { "from": "y", "to": "x" },
            { "b": 3, "id": "a", "z": 1 },
            { "id": "b", "b": 2, "z": 1 }
        ]);
        assert_eq!(
            in_order_of(&edited, &file).to_string(),
            r#"[{"id":"n","z":0,"new":1},{"to":"x","from":"y"},{"id":"a","z":1,"b":3},{"b":2,"id":"b","z":1}]"#
        );
    }

    #[test]
    fn a_remote_body_takes_the_files_member_order() {
        let file = serde_json::json!({ "b": 1, "a": [ { "y": 1, "x": 2 } ], "gone": 0 });
        let remote = serde_json::json!({ "a": [ { "x": 2, "y": 1 }, { "q": 1, "p": 2 } ], "b": 1, "new": 3 });
        let out = in_order_of(&remote, &file);
        assert_eq!(out, remote, "the content is untouched");
        assert_eq!(
            out.to_string(),
            r#"{"b":1,"a":[{"y":1,"x":2},{"q":1,"p":2}],"new":3}"#
        );
    }
}
