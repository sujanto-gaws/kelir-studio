//! The Kelir client (System Design §6): the version gate, envelopes, paging,
//! and the mapping of Kelir's refusals to studio errors.
//!
//! Facts checked against Kelir `v1.0.0`: success is `{success, data}` and a
//! listing adds `meta {page, pageSize, total}`; a refusal is
//! `{success: false, error: {code, message, details}}`; `/version` and
//! `/deployment` answer bare JSON outside `/api/v1`; an unknown route under
//! `/api/v1` is a 404 with no body.

use std::time::Duration;

use reqwest::{RequestBuilder, Response, StatusCode};
use semver::Version;
use serde_json::Value;
use url::Url;

use crate::envs::Environment;
use crate::error::{KsError, Result};
use crate::range::Range;
use crate::secret::Secret;

/// Kelir refuses a page size above 100 by clamping it.
const PAGE_SIZE: u64 = 100;
const TIMEOUT: Duration = Duration::from_secs(30);

/// The range every studio release supports (ADR-0008).
pub const SUPPORTED: &str = ">=1.0.0 <2.0.0";

#[derive(Clone, Debug, PartialEq)]
pub struct KelirVersion {
    pub name: String,
    pub version: Version,
    pub commit: String,
    pub environment: String,
}

impl KelirVersion {
    /// `1.0.2 (a1b2c3d)`.
    pub fn label(&self) -> String {
        let short: String = self.commit.chars().take(7).collect();
        if short.is_empty() {
            self.version.to_string()
        } else {
            format!("{} ({short})", self.version)
        }
    }
}

pub struct Client {
    http: reqwest::Client,
    root: Url,
    env: String,
    bearer: Option<Secret>,
    /// Where a token that is used as it was given came from. Such a token is
    /// not renewed, so a 401 says to replace it, not to log in.
    token_from: Option<String>,
    read_only: bool,
}

impl Client {
    pub fn new(env: &Environment, insecure: bool) -> Result<Client> {
        if insecure && !env.is_loopback() {
            return Err(KsError::new(
                "KS-USAGE-005",
                format!(
                    "--insecure is refused for {}: it applies to localhost only",
                    env.host()
                ),
            )
            .with_env(&env.name));
        }
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .user_agent(concat!("kelir-studio/", env!("CARGO_PKG_VERSION")))
            .danger_accept_invalid_certs(insecure)
            .build()
            .map_err(|e| {
                KsError::new("KS-NET-600", format!("cannot build the HTTP client: {e}"))
            })?;
        Ok(Client {
            http,
            root: env.base_url.clone(),
            env: env.name.clone(),
            bearer: None,
            token_from: None,
            read_only: false,
        })
    }

    pub fn env_name(&self) -> &str {
        &self.env
    }

    pub fn set_bearer(&mut self, token: Secret) {
        self.bearer = Some(token);
        self.token_from = None;
    }

    /// A token from a variable or standard input, sent as it is.
    pub fn set_token(&mut self, token: Secret, from: &str) {
        self.bearer = Some(token);
        self.token_from = Some(from.to_string());
    }

    /// From here on this client sends `GET` and nothing else. For the studio,
    /// which signs in first and never writes to Kelir (Studio UI S9).
    pub fn read_only(mut self) -> Client {
        self.read_only = true;
        self
    }

    fn may_write(&self) -> Result<()> {
        if self.read_only {
            let why = "the studio only reads from Kelir, and did not send this";
            return Err(KsError::new("KS-SRV-710", why).with_env(&self.env));
        }
        Ok(())
    }

    fn url(&self, path: &str) -> Url {
        self.root
            .join(path.trim_start_matches('/'))
            .expect("a route joins onto the base URL")
    }

    fn api(&self, path: &str) -> Url {
        self.url(&format!("api/v1{path}"))
    }

    /// `GET /version`, outside `/api/v1`, no auth.
    pub async fn version(&self) -> Result<KelirVersion> {
        let body = self.bare(self.url("version")).await?;
        let field = |name: &str| {
            body.get(name)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let text = field("version");
        let version = Version::parse(&text).map_err(|_| {
            KsError::new(
                "KS-ENV-007",
                format!("{} reports version `{text}`, which is not SemVer", self.env),
            )
            .with_env(&self.env)
        })?;
        Ok(KelirVersion {
            name: field("name"),
            version,
            commit: field("commit"),
            environment: field("environment"),
        })
    }

    /// Kelir's own description of its routes, outside `/api/v1`, no auth. What a
    /// target can do is read here, because its version does not say (§6.6).
    pub async fn open_api(&self) -> Result<Value> {
        self.bare(self.url("api/docs/openapi.json")).await
    }

    /// `GET /deployment`: whether login needs a tenant code (FR-ENV-010).
    pub async fn multi_tenant(&self) -> Result<bool> {
        let body = self.bare(self.url("deployment")).await?;
        Ok(body
            .get("multiTenant")
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }

    /// FR-ENV-006: refuse Kelir below 1.0.0, at or above 2.0.0, or outside the
    /// app's `kelirVersion`, before any other call (exit 7).
    pub async fn gate(&self, app_range: Option<&Range>) -> Result<KelirVersion> {
        let v = self.version().await?;
        let supported = Range::parse(SUPPORTED).expect("the supported range parses");
        if !supported.matches(&v.version) {
            return Err(KsError::new(
                "KS-ENV-007",
                format!(
                    "{} runs Kelir {}; this studio works with Kelir {SUPPORTED}",
                    self.env, v.version
                ),
            )
            .with_env(&self.env));
        }
        if let Some(range) = app_range
            && !range.matches(&v.version)
        {
            return Err(KsError::new(
                "KS-ENV-007",
                format!(
                    "{} runs Kelir {}, outside the app's kelirVersion `{range}`",
                    self.env, v.version
                ),
            )
            .with_env(&self.env)
            .with_hint(
                "widen kelirVersion in plugin.json once the app is tested on that version",
            ));
        }
        Ok(v)
    }

    /// `GET /api/v1<path>` and the envelope's `data`.
    pub async fn get(&self, path: &str) -> Result<Value> {
        let resp = self
            .send(self.authed(self.http.get(self.api(path))))
            .await?;
        let envelope = self.read(resp).await?.unwrap_or(Value::Null);
        Ok(data(envelope))
    }

    /// As [`Client::get`], with a 404 read as absence.
    pub async fn get_optional(&self, path: &str) -> Result<Option<Value>> {
        match self.get(path).await {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.code == "KS-REMOTE-404" => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Every row of a listing, page by page, until `meta.total` is reached. An
    /// unpaged listing (menus) answers everything on page 1 and stops there.
    pub async fn list_all(&self, path: &str) -> Result<Vec<Value>> {
        let mut rows = Vec::new();
        for page in 1u64.. {
            let mut url = self.api(path);
            url.query_pairs_mut()
                .append_pair("page", &page.to_string())
                .append_pair("pageSize", &PAGE_SIZE.to_string());
            let resp = self.send(self.authed(self.http.get(url))).await?;
            let envelope = self.read(resp).await?.unwrap_or(Value::Null);
            let total = envelope
                .pointer("/meta/total")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let Value::Array(batch) = data(envelope) else {
                return Err(
                    KsError::new("KS-REMOTE-200", format!("{path} did not answer a list"))
                        .with_env(&self.env),
                );
            };
            let empty = batch.is_empty();
            rows.extend(batch);
            if empty || rows.len() as u64 >= total {
                break;
            }
        }
        Ok(rows)
    }

    /// How many rows a listing has, without reading them.
    pub async fn total(&self, path: &str) -> Result<u64> {
        let mut url = self.api(path);
        url.query_pairs_mut().append_pair("pageSize", "1");
        let resp = self.send(self.authed(self.http.get(url))).await?;
        let envelope = self.read(resp).await?.unwrap_or(Value::Null);
        let total = envelope.pointer("/meta/total").and_then(Value::as_u64);
        total.ok_or_else(|| {
            KsError::new("KS-REMOTE-200", format!("{path} did not answer a list"))
                .with_env(&self.env)
        })
    }

    /// `POST /api/v1<path>`; `None` for a 204.
    pub async fn post(&self, path: &str, body: &Value, with_auth: bool) -> Result<Option<Value>> {
        self.may_write()?;
        let mut req = self.http.post(self.api(path)).json(body);
        if with_auth {
            req = self.authed(req);
        }
        let resp = self.send(req).await?;
        Ok(self.read(resp).await?.map(data))
    }

    /// A definition write under `?dryRun=true`: Kelir checks it and stores
    /// nothing. Only for a target whose [`Client::open_api`] lists the
    /// parameter; one that does not know it stores the write.
    pub async fn dry_run(&self, path: &str, body: &Value, put: bool) -> Result<Value> {
        let mut url = self.api(path);
        url.query_pairs_mut().append_pair("dryRun", "true");
        self.save(url, body, put).await
    }

    /// A definition write. It is never sent twice: a timeout does not say
    /// whether Kelir stored it.
    pub async fn write(&self, path: &str, body: &Value, put: bool) -> Result<Value> {
        self.save(self.api(path), body, put).await
    }

    pub async fn delete(&self, path: &str) -> Result<()> {
        self.may_write()?;
        let req = self.authed(self.http.delete(self.api(path)));
        let resp = self.send(req).await?;
        self.read(resp).await.map(drop)
    }

    async fn save(&self, url: Url, body: &Value, put: bool) -> Result<Value> {
        self.may_write()?;
        let req = if put {
            self.http.put(url)
        } else {
            self.http.post(url)
        };
        let resp = self.send(self.authed(req.json(body))).await?;
        Ok(data(self.read(resp).await?.unwrap_or(Value::Null)))
    }

    fn authed(&self, req: RequestBuilder) -> RequestBuilder {
        match &self.bearer {
            Some(token) => req.bearer_auth(token.expose()),
            None => req,
        }
    }

    async fn bare(&self, url: Url) -> Result<Value> {
        let resp = self.send(self.http.get(url)).await?;
        Ok(self.read(resp).await?.unwrap_or(Value::Null))
    }

    async fn send(&self, req: RequestBuilder) -> Result<Response> {
        req.send().await.map_err(|e| self.network(e))
    }

    fn network(&self, e: reqwest::Error) -> KsError {
        let code = if e.is_timeout() {
            "KS-NET-602"
        } else if e.is_connect() {
            "KS-NET-601"
        } else {
            "KS-NET-600"
        };
        let mut message = format!("cannot reach {} at {}", self.env, self.root);
        let mut source: Option<&dyn std::error::Error> = Some(&e);
        let mut last = String::new();
        while let Some(s) = source {
            last = s.to_string();
            source = s.source();
        }
        if !last.is_empty() {
            message.push_str(&format!(": {last}"));
        }
        KsError::new(code, message).with_env(&self.env)
    }

    /// The body of a success as JSON (`None` for 204), or the refusal as an error.
    async fn read(&self, resp: Response) -> Result<Option<Value>> {
        let status = resp.status();
        let path = resp.url().path().to_string();
        let retry_after = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let bytes = resp.bytes().await.map_err(|e| self.network(e))?;
        if status == StatusCode::NO_CONTENT {
            return Ok(None);
        }
        if status.is_success() {
            return serde_json::from_slice(&bytes).map(Some).map_err(|e| {
                KsError::new(
                    "KS-REMOTE-200",
                    format!("{} answered something that is not JSON: {e}", self.env),
                )
                .with_env(&self.env)
            });
        }
        let envelope: Option<Value> = serde_json::from_slice(&bytes).ok();
        Err(self.refusal(status, &path, envelope, retry_after))
    }

    fn refusal(
        &self,
        status: StatusCode,
        path: &str,
        envelope: Option<Value>,
        retry_after: Option<String>,
    ) -> KsError {
        let error = envelope.as_ref().and_then(|e| e.get("error")).cloned();
        let kelir_message = error
            .as_ref()
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let env = &self.env;
        let e = match status.as_u16() {
            401 => match &self.token_from {
                // Kelir answers a wrong, expired and revoked token, and one
                // whose account is disabled, with the same 401.
                Some(from) => KsError::new(
                    "KS-AUTH-502",
                    format!("{env} refused the token from {from}"),
                )
                .with_hint(
                    "it is wrong, expired or revoked, or its account is disabled; \
                     issue a new one and replace it where it is kept",
                ),
                None => KsError::new("KS-AUTH-502", format!("{env} refused the credentials"))
                    .with_hint(format!("run `kelir login --env {env}`")),
            },
            403 => KsError::new(
                "KS-AUTH-504",
                format!(
                    "{env} refused {path}: {}",
                    kelir_message
                        .clone()
                        .unwrap_or_else(|| "the account lacks a grant".into())
                ),
            )
            .with_hint(format!(
                "the account needs the grant for this call (SDD §6); \
                 `kelir whoami --env {env}` shows what it holds"
            )),
            404 if error.is_none() => {
                KsError::new("KS-REMOTE-404", format!("{env} has no such route"))
                    .with_hint("is the target Kelir 1.x?")
            }
            429 => {
                let wait = retry_after
                    .map(|s| format!(" in {s} s"))
                    .unwrap_or_default();
                KsError::new(
                    "KS-REMOTE-429",
                    format!("{env} is rate-limiting this address"),
                )
                .with_hint(format!("try again{wait}"))
            }
            code => KsError::new(
                format!("KS-REMOTE-{code}"),
                kelir_message.unwrap_or_else(|| format!("{env} answered HTTP {code}")),
            ),
        };
        let e = e.with_env(env);
        match error {
            Some(error) => e.with_kelir(error),
            None => e,
        }
    }
}

/// An envelope's `data`, or the value itself when it is not an envelope.
fn data(envelope: Value) -> Value {
    match envelope {
        Value::Object(mut map) if map.contains_key("success") => {
            map.remove("data").unwrap_or(Value::Null)
        }
        other => other,
    }
}
