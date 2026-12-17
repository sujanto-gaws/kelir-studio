//! The error every studio operation returns (System Design §14).
//!
//! A code is `KS-<AREA>-<NNN>`, and its area decides the exit code (CLI
//! Specification §3).

use std::fmt;
use std::ops::Deref;

use serde_json::{Map, Value, json};

pub type Result<T, E = KsError> = std::result::Result<T, E>;

/// Boxed, so a `Result` stays one pointer wide on the success path.
#[derive(Debug, Clone, PartialEq)]
pub struct KsError(Box<ErrorInfo>);

#[derive(Debug, Clone, PartialEq)]
pub struct ErrorInfo {
    pub code: String,
    pub message: String,
    pub hint: Option<String>,
    pub file: Option<String>,
    pub pointer: Option<String>,
    pub env: Option<String>,
    /// Kelir's own error envelope, when Kelir refused a call.
    pub kelir: Option<Value>,
}

impl KsError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self(Box::new(ErrorInfo {
            code: code.into(),
            message: message.into(),
            hint: None,
            file: None,
            pointer: None,
            env: None,
            kelir: None,
        }))
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.0.hint = Some(hint.into());
        self
    }

    pub fn with_file(mut self, file: impl Into<String>) -> Self {
        self.0.file = Some(file.into());
        self
    }

    pub fn with_pointer(mut self, pointer: impl Into<String>) -> Self {
        self.0.pointer = Some(pointer.into());
        self
    }

    pub fn with_env(mut self, env: impl Into<String>) -> Self {
        self.0.env = Some(env.into());
        self
    }

    pub fn with_kelir(mut self, kelir: Value) -> Self {
        self.0.kelir = Some(kelir);
        self
    }

    /// The process exit code for this error (CLI Specification §3, System Design §14).
    pub fn exit_code(&self) -> u8 {
        exit_code_for(&self.code)
    }

    /// `kelir-studio/error@1` (CLI Specification §5).
    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("schema".into(), json!("kelir-studio/error@1"));
        out.insert("code".into(), json!(self.code));
        out.insert("exit".into(), json!(self.exit_code()));
        out.insert("message".into(), json!(self.message));
        for (name, value) in [
            ("file", &self.file),
            ("pointer", &self.pointer),
            ("env", &self.env),
            ("hint", &self.hint),
        ] {
            if let Some(value) = value {
                out.insert(name.into(), json!(value));
            }
        }
        if let Some(kelir) = &self.kelir {
            out.insert("kelir".into(), kelir.clone());
        }
        Value::Object(out)
    }
}

pub fn exit_code_for(code: &str) -> u8 {
    if code == "KS-ENV-007" {
        return 7;
    }
    // Kelir's refusal, not a plan gone stale.
    if code == "KS-EXEC-306" {
        return 4;
    }
    let area = code.split('-').nth(1).unwrap_or("");
    match area {
        "USAGE" => 1,
        "WSP" | "VAL" | "PKG" | "ENV" | "PULL" => 2,
        "EXEC" => 3,
        "PLAN" | "REMOTE" => 4,
        "AUTH" => 5,
        "NET" => 6,
        _ => 1,
    }
}

impl Deref for KsError {
    type Target = ErrorInfo;

    fn deref(&self) -> &ErrorInfo {
        &self.0
    }
}

impl fmt::Display for KsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for KsError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_area_maps_to_its_exit_code() {
        assert_eq!(exit_code_for("KS-USAGE-001"), 1);
        assert_eq!(exit_code_for("KS-WSP-007"), 2);
        assert_eq!(exit_code_for("KS-PULL-009"), 2);
        assert_eq!(exit_code_for("KS-ENV-002"), 2);
        assert_eq!(exit_code_for("KS-ENV-007"), 7);
        assert_eq!(exit_code_for("KS-REMOTE-404"), 4);
        assert_eq!(exit_code_for("KS-AUTH-501"), 5);
        assert_eq!(exit_code_for("KS-NET-601"), 6);
    }

    #[test]
    fn error_json_names_its_schema_and_exit() {
        let e = KsError::new("KS-AUTH-501", "not logged in to staging")
            .with_env("staging")
            .with_hint("run `kelir login --env staging`");
        assert_eq!(
            e.to_json(),
            json!({ "schema": "kelir-studio/error@1", "code": "KS-AUTH-501", "exit": 5,
                    "message": "not logged in to staging", "env": "staging",
                    "hint": "run `kelir login --env staging`" })
        );
    }
}
