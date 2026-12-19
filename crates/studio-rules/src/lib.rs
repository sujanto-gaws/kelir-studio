//! The definition kinds, and Kelir's own rules for them: what the CLI and the
//! studio's pages share, so that both give the same answer.

pub mod document_type_rules;
pub mod kelir_rules;
pub mod model;

/// The code of every refusal that is Kelir's own (System Design §12).
pub const KELIR_REFUSES: &str = "KS-VAL-100";

/// One member name in a JSON Pointer (RFC 6901).
pub fn escape(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}
