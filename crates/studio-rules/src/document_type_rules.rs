//! Kelir's rules for a document type and its numbering rule, which need no
//! tenant. Kelir keeps them in its backend
//! (`modules/document_type/domain.rs::validate_create` and
//! `numbering.rs::validate_set`), not in `kelir-schema`, so they are written
//! again here, with Kelir's paths and codes. The parity test holds the two
//! together (`crates/studio-core/tests/parity.rs`).
//!
//! A value of the wrong JSON type is KARF's to refuse (§5.3) and is passed
//! over here.

use serde_json::{Map, Value};

use crate::kelir_rules::Refusal;

const MAX_TYPE_CODE: usize = 60;
const MAX_NAME: usize = 200;
const MAX_CODE: usize = 64;
const MAX_TEMPLATE: usize = 200;
const PADDING: std::ops::RangeInclusive<i64> = 1..=20;
const SEQUENCE: &str = "{sequence}";
const PLACEHOLDERS: [&str; 4] = [SEQUENCE, "{year}", "{month}", "{department}"];
const GOVERNED: [&str; 2] = ["PARTY", "FACILITY"];

/// Kelir's `utils::text::INVISIBLE_CODE_POINTS`: what shows nothing and is not
/// white space.
const INVISIBLE: [std::ops::RangeInclusive<char>; 11] = [
    '\u{00AD}'..='\u{00AD}',
    '\u{061C}'..='\u{061C}',
    '\u{115F}'..='\u{1160}',
    '\u{180E}'..='\u{180E}',
    '\u{200B}'..='\u{200F}',
    '\u{202A}'..='\u{202E}',
    '\u{2060}'..='\u{2064}',
    '\u{2066}'..='\u{2069}',
    '\u{3164}'..='\u{3164}',
    '\u{FEFF}'..='\u{FEFF}',
    '\u{FFA0}'..='\u{FFA0}',
];

fn is_blank(value: &str) -> bool {
    value
        .chars()
        .all(|c| c.is_whitespace() || INVISIBLE.iter().any(|range| range.contains(&c)))
}

/// DTDS's grammar for a code in capitals, `^[A-Z][A-Z0-9_]*$`.
fn is_code(value: &str) -> bool {
    value.starts_with(|c: char| c.is_ascii_uppercase())
        && value
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

struct Refusals(Vec<Refusal>);

impl Refusals {
    fn push(&mut self, pointer: &str, code: &str, message: String) {
        self.0.push(Refusal {
            pointer: pointer.into(),
            code: code.into(),
            message,
        });
    }

    fn told(&self, pointer: &str) -> bool {
        self.0.iter().any(|r| r.pointer == pointer)
    }

    /// Kelir's `bounded`: required, and no longer than `max` once trimmed.
    fn bounded(&mut self, value: &str, pointer: &str, max: usize, required: bool) {
        let name = &pointer[pointer.rfind('/').map_or(0, |i| i + 1)..];
        let trimmed = value.trim();
        if required && is_blank(trimmed) {
            self.push(pointer, "REQUIRED", format!("{name} is required"));
        } else if !is_blank(trimmed) && trimmed.chars().count() > max {
            self.push(
                pointer,
                "TOO_LONG",
                format!("{name} must be at most {max} characters"),
            );
        }
    }
}

/// What Kelir would refuse when the type is created and its rule set.
pub fn check(body: &Map<String, Value>) -> Vec<Refusal> {
    let mut out = Refusals(Vec::new());
    let text = |name: &str| body.get(name).and_then(Value::as_str);

    if let Some(code) = text("typeCode") {
        out.bounded(code, "/typeCode", MAX_TYPE_CODE, true);
        // Kelir stores the code trimmed and in ASCII capitals, and judges that.
        if !out.told("/typeCode") && !is_code(&code.trim().to_ascii_uppercase()) {
            out.push(
                "/typeCode",
                "INVALID_FORMAT",
                "typeCode must start with a letter and hold only letters A-Z, digits and underscores"
                    .into(),
            );
        }
    }
    if let Some(name) = text("name") {
        out.bounded(name, "/name", MAX_NAME, true);
    }
    if let Some(category) = text("category") {
        out.bounded(category, "/category", MAX_CODE, false);
        let trimmed = category.trim();
        // Not put in capitals first, unlike a type code.
        if !out.told("/category") && !is_blank(trimmed) && !is_code(trimmed) {
            out.push(
                "/category",
                "INVALID_FORMAT",
                "category must start with a capital letter and hold only capital letters A-Z, digits and underscores"
                    .into(),
            );
        }
    }
    if let Some(entity) = text("targetEntityType") {
        out.bounded(entity, "/targetEntityType", MAX_CODE, false);
        if !GOVERNED.contains(&entity) {
            out.push(
                "/targetEntityType",
                "ENTITY_NOT_GOVERNABLE",
                format!(
                    "`{entity}` is not a record type changes can be routed through approval for; Kelir governs PARTY and FACILITY"
                ),
            );
        }
    }
    if let Some(bindings) = body.get("workflows").and_then(Value::as_array) {
        check_bindings(bindings, &mut out);
    }
    if let Some(rule) = body.get("numberingRule").and_then(Value::as_object) {
        check_numbering(rule, &mut out);
    }
    out.0
}

/// A window that closes before it opens, and two bindings at one priority.
fn check_bindings(bindings: &[Value], out: &mut Refusals) {
    let mut seen = Vec::new();
    for (i, binding) in bindings.iter().enumerate() {
        let date = |name: &str| {
            binding
                .get(name)
                .and_then(Value::as_str)
                .filter(|d| is_date(d))
        };
        // `YYYY-MM-DD` sorts as text in the order of its days.
        if let (Some(from), Some(to)) = (date("validFrom"), date("validTo"))
            && from > to
        {
            out.push(
                &format!("/workflows/{i}/validTo"),
                "INVALID_RANGE",
                "validTo must not be before validFrom; a window that closes before it opens selects no workflow ever"
                    .into(),
            );
        }
        // KARF requires a priority, and refuses a binding without one.
        let Some(priority) = binding.get("priority").and_then(Value::as_i64) else {
            continue;
        };
        if seen.contains(&priority) {
            out.push(
                &format!("/workflows/{i}/priority"),
                "DUPLICATE",
                format!(
                    "priority {priority} is used by more than one binding; the first match wins, so two at one priority make routing depend on row order"
                ),
            );
        } else {
            seen.push(priority);
        }
    }
}

fn is_date(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
}

fn check_numbering(rule: &Map<String, Value>, out: &mut Refusals) {
    const AT: &str = "/numberingRule/ruleTemplate";
    if let Some(template) = rule.get("ruleTemplate").and_then(Value::as_str) {
        let template = template.trim();
        if is_blank(template) {
            out.push(AT, "REQUIRED", "ruleTemplate is required".into());
        } else if template.chars().count() > MAX_TEMPLATE {
            out.push(
                AT,
                "TOO_LONG",
                format!("ruleTemplate must be at most {MAX_TEMPLATE} characters"),
            );
        } else {
            if !template.contains(SEQUENCE) {
                out.push(
                    AT,
                    "MISSING_SEQUENCE",
                    "ruleTemplate must contain {sequence}; without it every document of this type is numbered the same"
                        .into(),
                );
            }
            for unknown in unknown_placeholders(template) {
                out.push(
                    AT,
                    "UNKNOWN_PLACEHOLDER",
                    format!(
                        "`{unknown}` is not a placeholder Kelir knows; the known ones are {}",
                        PLACEHOLDERS.join(", ")
                    ),
                );
            }
            let by_department =
                rule.get("sequenceScope").and_then(Value::as_str) == Some("DEPARTMENT_YEAR");
            if by_department && !template.contains("{department}") {
                out.push(
                    AT,
                    "SCOPE_NOT_IN_TEMPLATE",
                    "a DEPARTMENT_YEAR rule must put {department} in the template, or two departments produce the same number"
                        .into(),
                );
            }
        }
    }
    if let Some(padding) = rule.get("sequencePadding").and_then(Value::as_i64)
        && !PADDING.contains(&padding)
    {
        out.push(
            "/numberingRule/sequencePadding",
            "OUT_OF_RANGE",
            format!(
                "sequencePadding must be between {} and {}",
                PADDING.start(),
                PADDING.end()
            ),
        );
    }
}

/// Each `{…}` the template uses that Kelir's renderer does not know, once.
fn unknown_placeholders(template: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let Some(length) = rest[start..].find('}') else {
            break;
        };
        let placeholder = &rest[start..start + length + 1];
        if !PLACEHOLDERS.contains(&placeholder) && !found.contains(&placeholder) {
            found.push(placeholder);
        }
        rest = &rest[start + length + 1..];
    }
    found
}
