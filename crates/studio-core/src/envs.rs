//! KARF §6: the environments file, `kelir.envs.json`. It names targets and
//! holds no secret (R-28).

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use url::Url;

use crate::error::{KsError, Result};

pub const ENVS_FILE: &str = "kelir.envs.json";

#[derive(Clone, Debug, PartialEq)]
pub struct Environment {
    pub name: String,
    /// The instance root, ending in `/`; the API is under `api/v1`.
    pub base_url: Url,
    pub tenant: Option<String>,
    pub account: Option<String>,
    pub protected: bool,
    /// `apply --package` takes only a package one of `signing_keys` signed.
    pub require_signature: bool,
    /// minisign public keys, each one line of base64.
    pub signing_keys: Vec<String>,
}

impl Environment {
    pub fn host(&self) -> String {
        let host = self.base_url.host_str().unwrap_or("");
        match self.base_url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        }
    }

    /// Whether `--insecure` may apply (CLI Specification §2).
    pub fn is_loopback(&self) -> bool {
        matches!(
            self.base_url.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
        )
    }

    /// `KELIR_TOKEN_<ENV>`: upper-cased, `-` as `_` (FR-ENV-005).
    pub fn token_variable(&self) -> String {
        format!("KELIR_TOKEN_{}", self.name.to_uppercase().replace('-', "_"))
    }
}

/// The environments file nearest the app: at its root, or above it, up to the
/// repository root (KARF §2: one shared file for a multi-app repository).
pub fn find(app_root: &Path) -> Option<PathBuf> {
    for dir in app_root.ancestors() {
        let candidate = dir.join(ENVS_FILE);
        if candidate.is_file() {
            return Some(candidate);
        }
        if dir.join(".git").exists() {
            break;
        }
    }
    None
}

/// Reads the environments file and selects `name` from it.
pub fn load(app_root: &Path, name: &str) -> Result<Environment> {
    let path = find(app_root).ok_or_else(|| {
        KsError::new(
            "KS-ENV-001",
            format!("no `{ENVS_FILE}` at or above {}", app_root.display()),
        )
        .with_env(name)
        .with_hint("declare the environment in kelir.envs.json (KARF §6)")
    })?;
    let text = fs::read_to_string(&path)
        .map_err(|e| KsError::new("KS-ENV-001", format!("{}: {e}", path.display())))?;
    let value: Value = serde_json::from_str(&text).map_err(|e| {
        KsError::new("KS-ENV-003", format!("`{ENVS_FILE}` is not JSON: {e}")).with_file(ENVS_FILE)
    })?;
    parse(&value, name)
}

/// Every environment the app can name; none without an environments file.
pub fn list(app_root: &Path) -> Result<Vec<Environment>> {
    let Some(path) = find(app_root) else {
        return Ok(Vec::new());
    };
    let names: Vec<String> = fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|file| Some(file["environments"].as_object()?.keys().cloned().collect()))
        .unwrap_or_default();
    if names.is_empty() {
        // Nothing to list, unless the file itself is at fault.
        return match load(app_root, "") {
            Err(e) if e.code != "KS-ENV-004" => Err(e),
            _ => Ok(Vec::new()),
        };
    }
    names.iter().map(|name| load(app_root, name)).collect()
}

/// Checks the whole file, then selects `name` from it.
pub fn parse(file: &Value, name: &str) -> Result<Environment> {
    let bad = |pointer: &str, why: String| {
        KsError::new("KS-ENV-003", why)
            .with_file(ENVS_FILE)
            .with_pointer(pointer)
    };
    let Value::Object(top) = file else {
        return Err(bad("", "the environments file is not a JSON object".into()));
    };
    if top.get("version") != Some(&Value::from(1)) {
        return Err(bad("/version", "`version` must be 1".into()));
    }
    refuse_secrets(file, "")?;
    let Some(Value::Object(envs)) = top.get("environments") else {
        return Err(bad(
            "/environments",
            "`environments` must be an object".into(),
        ));
    };
    for env_name in envs.keys() {
        if !valid_name(env_name) {
            return Err(bad(
                &format!("/environments/{env_name}"),
                format!("`{env_name}` is not an environment name: ^[a-z][a-z0-9-]{{0,31}}$"),
            ));
        }
    }
    let Some(env) = envs.get(name) else {
        let known: Vec<&str> = envs.keys().map(String::as_str).collect();
        return Err(KsError::new(
            "KS-ENV-004",
            format!("no environment `{name}` in {ENVS_FILE}"),
        )
        .with_env(name)
        .with_hint(format!(
            "known: {}",
            if known.is_empty() {
                "none".into()
            } else {
                known.join(", ")
            }
        )));
    };
    let pointer = format!("/environments/{name}");
    let Value::Object(env) = env else {
        return Err(bad(
            &pointer,
            format!("environment `{name}` is not an object"),
        ));
    };
    let string = |field: &str| -> Result<Option<String>> {
        match env.get(field) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(bad(
                &format!("{pointer}/{field}"),
                format!("`{field}` must be a string"),
            )),
        }
    };
    let base = string("baseUrl")?.ok_or_else(|| {
        bad(
            &format!("{pointer}/baseUrl"),
            "`baseUrl` is required".into(),
        )
    })?;
    let base_url = check_base_url(&base)
        .map_err(|why| bad(&format!("{pointer}/baseUrl"), format!("`{base}` {why}")))?;
    let flag = |field: &str| -> Result<bool> {
        match env.get(field) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(b)) => Ok(*b),
            Some(_) => Err(bad(
                &format!("{pointer}/{field}"),
                format!("`{field}` must be a boolean"),
            )),
        }
    };
    let signing_keys = match env.get("signingKeys") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(keys)) => keys
            .iter()
            .enumerate()
            .map(|(i, key)| {
                key.as_str().map(str::to_string).ok_or_else(|| {
                    bad(
                        &format!("{pointer}/signingKeys/{i}"),
                        "a signing key must be a string".into(),
                    )
                })
            })
            .collect::<Result<_>>()?,
        Some(_) => {
            return Err(bad(
                &format!("{pointer}/signingKeys"),
                "`signingKeys` must be a list of minisign public keys".into(),
            ));
        }
    };
    Ok(Environment {
        name: name.to_string(),
        base_url,
        tenant: string("tenant")?,
        account: string("account")?,
        protected: flag("protected")?,
        require_signature: flag("requireSignature")?,
        signing_keys,
    })
}

fn valid_name(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b[0].is_ascii_lowercase()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// `https://`, or `http://` for loopback only; no path beyond `/` (KARF §6).
fn check_base_url(text: &str) -> std::result::Result<Url, String> {
    let url = Url::parse(text).map_err(|e| format!("is not a URL: {e}"))?;
    let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    match url.scheme() {
        "https" => {}
        "http" if loopback => {}
        _ => return Err("must be https://, or http:// for localhost only".into()),
    }
    if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
        return Err("must have no path beyond `/`; the studio appends /api/v1".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("must not carry credentials".into());
    }
    Ok(url)
}

/// R-28: no property whose name looks like a secret, other than `signingKeys`.
/// R-28's pattern, `(pass|secret|token|key)$`, misses `password`, which its
/// own first sentence forbids, so `password` is added.
fn refuse_secrets(value: &Value, pointer: &str) -> Result<()> {
    match value {
        Value::Object(map) => {
            for (name, member) in map {
                let here = format!("{pointer}/{name}");
                let lower = name.to_lowercase();
                let secret_like = ["pass", "password", "secret", "token", "key"]
                    .iter()
                    .any(|suffix| lower.ends_with(suffix));
                // An environment's own name is data, not a property.
                let is_env_name = pointer == "/environments";
                if secret_like && name != "signingKeys" && !is_env_name {
                    return Err(KsError::new(
                        "KS-ENV-002",
                        format!("`{name}` looks like a secret, and {ENVS_FILE} must hold none"),
                    )
                    .with_file(ENVS_FILE)
                    .with_pointer(here)
                    .with_hint("credentials come from `kelir login` or KELIR_TOKEN_<ENV>, never from files"));
                }
                refuse_secrets(member, &here)?;
            }
            Ok(())
        }
        Value::Array(items) => items
            .iter()
            .enumerate()
            .try_for_each(|(i, item)| refuse_secrets(item, &format!("{pointer}/{i}"))),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn file() -> Value {
        json!({
            "environments": {
                "dev": { "baseUrl": "http://localhost:8080", "tenant": "ACME" },
                "prod": { "account": "ci", "baseUrl": "https://kelir.example.com/", "protected": true,
                          "signingKeys": ["RWQ"], "tenant": "ACME" }
            },
            "version": 1
        })
    }

    #[test]
    fn selects_an_environment() {
        let prod = parse(&file(), "prod").unwrap();
        assert_eq!(prod.base_url.as_str(), "https://kelir.example.com/");
        assert_eq!(prod.tenant.as_deref(), Some("ACME"));
        assert_eq!(prod.account.as_deref(), Some("ci"));
        assert!(prod.protected);
        assert_eq!(prod.host(), "kelir.example.com");
        let dev = parse(&file(), "dev").unwrap();
        assert_eq!(dev.host(), "localhost:8080");
        assert!(dev.is_loopback());
    }

    #[test]
    fn an_unknown_environment_names_the_known_ones() {
        let e = parse(&file(), "staging").unwrap_err();
        assert_eq!(e.code, "KS-ENV-004");
        assert_eq!(e.hint.as_deref(), Some("known: dev, prod"));
    }

    #[test]
    fn r28_refuses_a_secret_like_property() {
        let mut f = file();
        f["environments"]["dev"]["apiToken"] = json!("x");
        let e = parse(&f, "dev").unwrap_err();
        assert_eq!(e.code, "KS-ENV-002");
        assert_eq!(e.pointer.as_deref(), Some("/environments/dev/apiToken"));
        let mut f = file();
        f["environments"]["prod"]["password"] = json!("x");
        assert_eq!(
            parse(&f, "dev").unwrap_err().code,
            "KS-ENV-002",
            "checked in every environment"
        );
    }

    #[test]
    fn base_url_rules() {
        for (url, ok) in [
            ("https://k.example.com", true),
            ("http://127.0.0.1:3000/", true),
            ("http://k.example.com", false),
            ("https://k.example.com/kelir", false),
            ("https://user:pw@k.example.com", false),
            ("ftp://k.example.com", false),
        ] {
            let mut f = file();
            f["environments"]["dev"]["baseUrl"] = json!(url);
            assert_eq!(parse(&f, "dev").is_ok(), ok, "for {url}");
        }
    }

    #[test]
    fn names_and_version_are_checked() {
        let mut f = file();
        f["environments"]["Prod"] = json!({ "baseUrl": "https://x.example.com" });
        assert_eq!(parse(&f, "dev").unwrap_err().code, "KS-ENV-003");
        let mut f = file();
        f["version"] = json!(2);
        assert_eq!(parse(&f, "dev").unwrap_err().code, "KS-ENV-003");
    }

    #[test]
    fn token_variable_is_upper_cased_with_underscores() {
        let mut f = file();
        f["environments"]["eu-prod"] = json!({ "baseUrl": "https://x.example.com" });
        assert_eq!(
            parse(&f, "eu-prod").unwrap().token_variable(),
            "KELIR_TOKEN_EU_PROD"
        );
    }

    #[test]
    fn find_looks_upward_but_stops_at_the_repository_root() {
        let repo = tempfile::tempdir().unwrap();
        let app = repo.path().join("apps").join("pr");
        fs::create_dir_all(&app).unwrap();
        assert_eq!(find(&app), None);
        fs::write(repo.path().join(ENVS_FILE), "{}").unwrap();
        assert_eq!(find(&app), Some(repo.path().join(ENVS_FILE)));
        fs::create_dir_all(repo.path().join("apps").join(".git")).unwrap();
        assert_eq!(find(&app), None, "the repository root bounds the search");
    }
}
