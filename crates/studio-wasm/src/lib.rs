//! Kelir's rules for the studio's pages, built by `scripts/wasm.sh`.

use serde_json::{Value, json};
use studio_rules::model::Kind;
use studio_rules::{KELIR_REFUSES, kelir_rules};
use wasm_bindgen::prelude::wasm_bindgen;

/// What Kelir refuses in a file that holds `text`: a JSON array shaped as the
/// `violations` of `validate@1`, without `file`. Text that is not a JSON
/// object has none; the local server says what is wrong with it.
#[wasm_bindgen]
pub fn check(kind: &str, text: &str) -> String {
    let refusals = match (Kind::from_name(kind), serde_json::from_str(text)) {
        (Some(kind), Ok(Value::Object(body))) => kelir_rules::check(kind, &body),
        _ => Vec::new(),
    };
    refusals
        .into_iter()
        .map(|r| {
            json!({ "code": KELIR_REFUSES, "severity": "error", "pointer": r.pointer,
                    "kelirCode": r.code, "message": r.message })
        })
        .collect::<Value>()
        .to_string()
}
