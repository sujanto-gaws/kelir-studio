//! Credentials (System Design §10): interactive login with the refresh token in
//! the OS keychain, a cross-process lock around every refresh, and the order in
//! which a command finds its credentials.
//!
//! Kelir rotates the refresh token on every refresh and revokes **every**
//! session of a user when a rotated token is presented again, so two `kelir`
//! processes must never refresh with the same token (FR-ENV-009).

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::envs::Environment;
use crate::error::{KsError, Result};
use crate::remote::Client;
use crate::secret::Secret;

const SERVICE: &str = "kelir-studio";
const LOCK_TIMEOUT: Duration = Duration::from_secs(30);

/// What the keychain holds per tenant and host. The access token is never stored.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredSession {
    pub refresh_token: String,
    pub username: String,
    /// Seconds since the Unix epoch.
    pub obtained_at: u64,
}

impl std::fmt::Debug for StoredSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredSession")
            .field("refresh_token", &"***")
            .field("username", &self.username)
            .field("obtained_at", &self.obtained_at)
            .finish()
    }
}

/// Where sessions are kept: the OS keychain, or memory in tests.
pub trait CredentialStore: Send + Sync {
    fn load(&self, account: &str) -> Result<Option<StoredSession>>;
    fn save(&self, account: &str, session: &StoredSession) -> Result<()>;
    fn delete(&self, account: &str) -> Result<()>;
}

/// The OS keychain: entry `service="kelir-studio"`, `account="<tenant>@<host>"`.
pub struct Keychain;

impl Keychain {
    fn entry(account: &str) -> Result<keyring::Entry> {
        keyring::Entry::new(SERVICE, account).map_err(keychain_error)
    }
}

impl CredentialStore for Keychain {
    fn load(&self, account: &str) -> Result<Option<StoredSession>> {
        match Keychain::entry(account)?.get_password() {
            Ok(text) => serde_json::from_str(&text).map(Some).map_err(|_| {
                KsError::new(
                    "KS-AUTH-506",
                    format!("the keychain entry for {account} is unreadable"),
                )
                .with_hint("run `kelir login` again")
            }),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(keychain_error(e)),
        }
    }

    fn save(&self, account: &str, session: &StoredSession) -> Result<()> {
        let text = serde_json::to_string(session).expect("a session serialises");
        Keychain::entry(account)?
            .set_password(&text)
            .map_err(keychain_error)
    }

    fn delete(&self, account: &str) -> Result<()> {
        match Keychain::entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(keychain_error(e)),
        }
    }
}

fn keychain_error(e: keyring::Error) -> KsError {
    KsError::new("KS-AUTH-506", format!("the OS keychain refused: {e}"))
}

/// Sessions in memory, for tests.
#[derive(Default)]
pub struct MemoryStore(Mutex<HashMap<String, StoredSession>>);

impl CredentialStore for MemoryStore {
    fn load(&self, account: &str) -> Result<Option<StoredSession>> {
        Ok(self.0.lock().unwrap().get(account).cloned())
    }

    fn save(&self, account: &str, session: &StoredSession) -> Result<()> {
        self.0
            .lock()
            .unwrap()
            .insert(account.into(), session.clone());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<()> {
        self.0.lock().unwrap().remove(account);
        Ok(())
    }
}

/// How a command authenticated, for `whoami` and messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthSource {
    /// A bearer token from this variable or `--token-stdin`, used as is.
    Token(String),
    /// The same, and the token is a service account's (K2; Kelir ADR-0054).
    ServiceToken(String),
    /// `KELIR_USERNAME` and `KELIR_PASSWORD`, logged in once in memory.
    Password(String),
    /// The keychain's refresh token, rotated.
    Keychain(String),
}

impl AuthSource {
    pub fn describe(&self) -> String {
        match self {
            AuthSource::Token(from) => format!("via {from}"),
            AuthSource::ServiceToken(from) => format!("a service account's token, via {from}"),
            AuthSource::Password(user) => format!("{user} via KELIR_USERNAME"),
            AuthSource::Keychain(user) => format!("{user} via keychain"),
        }
    }
}

/// What every service account's token starts with (Kelir ADR-0054).
pub const SERVICE_TOKEN_PREFIX: &str = "kelir_sat_";

/// The name `--token-stdin` goes by in messages.
pub const TOKEN_STDIN: &str = "--token-stdin";

/// A token as it was given, without the line break a secret store or `echo`
/// leaves after it. `None` is no token. One that has a space or a line break
/// inside is refused here: sent, it would fail as a header no server reads,
/// and the message for that names the network.
pub fn token(raw: &str, from: &str) -> Result<Option<Secret>> {
    let text = raw.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.chars().any(|c| !c.is_ascii_graphic()) {
        return Err(KsError::new(
            "KS-AUTH-509",
            format!("the token from {from} has a character no token has, such as a space or a line break"),
        )
        .with_hint("give the token alone, as Kelir showed it when it was issued"));
    }
    Ok(Some(Secret::new(text)))
}

fn use_token(client: &mut Client, token: Secret, from: &str) -> AuthSource {
    let service = token.expose().starts_with(SERVICE_TOKEN_PREFIX);
    client.set_token(token, from);
    if service {
        AuthSource::ServiceToken(from.to_string())
    } else {
        AuthSource::Token(from.to_string())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct LogoutOutcome {
    /// There was a session in the store.
    pub had_session: bool,
    /// Kelir could not be told; the local entry is deleted anyway.
    pub warning: Option<String>,
}

pub struct Sessions {
    store: Box<dyn CredentialStore>,
    lock_dir: PathBuf,
}

impl Sessions {
    pub fn new(store: Box<dyn CredentialStore>, lock_dir: PathBuf) -> Self {
        Self { store, lock_dir }
    }

    /// The keychain, with locks under `<config dir>/kelir-studio/locks`
    /// (CLI Specification §7).
    pub fn system() -> Result<Self> {
        let base = dirs::config_dir().ok_or_else(|| {
            KsError::new(
                "KS-AUTH-507",
                "this system has no per-user configuration directory",
            )
        })?;
        Ok(Sessions::new(
            Box::new(Keychain),
            base.join("kelir-studio").join("locks"),
        ))
    }

    /// `<tenant>@<host>`, the keychain account and the lock's name.
    pub fn account(env: &Environment) -> String {
        format!("{}@{}", env.tenant.as_deref().unwrap_or(""), env.host())
    }

    /// `kelir login` (System Design §10.1). Stores the refresh token only.
    pub async fn login(
        &self,
        client: &mut Client,
        env: &Environment,
        username: &str,
        password: &Secret,
    ) -> Result<()> {
        let tokens = password_login(client, env, username, password).await?;
        let account = Sessions::account(env);
        let _lock = self.lock(&account).await?;
        let session = StoredSession {
            refresh_token: tokens.refresh.expose().to_string(),
            username: tokens.username.clone(),
            obtained_at: now(),
        };
        self.blocking_store(move |store| store.save(&account, &session))?;
        client.set_bearer(tokens.access);
        Ok(())
    }

    /// `kelir logout`: revokes at Kelir, then deletes the entry, under the
    /// refresh lock so no other process refreshes with the revoked token.
    pub async fn logout(&self, client: &Client, env: &Environment) -> Result<LogoutOutcome> {
        let account = Sessions::account(env);
        let _lock = self.lock(&account).await?;
        let load_account = account.clone();
        let Some(session) = self.blocking_store(move |store| store.load(&load_account))? else {
            return Ok(LogoutOutcome {
                had_session: false,
                warning: None,
            });
        };
        let warning = client
            .post(
                "/auth/logout",
                &json!({ "refreshToken": session.refresh_token }),
                false,
            )
            .await
            .err()
            .map(|e| {
                format!(
                    "Kelir was not told ({}); the local session is deleted",
                    e.message
                )
            });
        self.blocking_store(move |store| store.delete(&account))?;
        Ok(LogoutOutcome {
            had_session: true,
            warning,
        })
    }

    /// Finds credentials in the order of System Design §10.2 and gives the
    /// client a bearer token.
    pub async fn authenticate(
        &self,
        client: &mut Client,
        env: &Environment,
        var: &(dyn Fn(&str) -> Option<String> + Sync),
        given: Option<&Secret>,
    ) -> Result<AuthSource> {
        if let Some(token) = given {
            return Ok(use_token(client, token.clone(), TOKEN_STDIN));
        }
        let token_var = env.token_variable();
        for name in [token_var.as_str(), "KELIR_TOKEN"] {
            if let Some(token) = var(name).and_then(|t| token(&t, name).transpose()) {
                return Ok(use_token(client, token?, name));
            }
        }
        if let (Some(user), Some(password)) = (var("KELIR_USERNAME"), var("KELIR_PASSWORD")) {
            let tokens = password_login(client, env, &user, &Secret::new(password)).await?;
            client.set_bearer(tokens.access);
            return Ok(AuthSource::Password(tokens.username));
        }
        let username = self.refresh(client, env).await?;
        Ok(AuthSource::Keychain(username))
    }

    /// System Design §10.3: take the lock, re-read the entry another process
    /// may have rotated, refresh, store the rotated token, release.
    async fn refresh(&self, client: &mut Client, env: &Environment) -> Result<String> {
        let account = Sessions::account(env);
        let _lock = self.lock(&account).await?;
        let load_account = account.clone();
        let session = self
            .blocking_store(move |store| store.load(&load_account))?
            .ok_or_else(|| not_logged_in(env))?;
        let answer = client
            .post(
                "/auth/refresh",
                &json!({ "refreshToken": session.refresh_token }),
                false,
            )
            .await;
        let data = match answer {
            Ok(data) => data.unwrap_or(Value::Null),
            // Replay, revocation, expiry and an unknown token are one 401: the
            // session is over, and retrying would only replay.
            Err(e) if e.code == "KS-AUTH-502" => {
                self.blocking_store(move |store| store.delete(&account))?;
                return Err(KsError::new(
                    "KS-AUTH-503",
                    format!("the session on {} has ended", env.name),
                )
                .with_env(&env.name)
                .with_hint(format!("run `kelir login --env {}`", env.name)));
            }
            Err(e) => return Err(e),
        };
        let tokens = Tokens::from(&data, &session.username)?;
        let rotated = StoredSession {
            refresh_token: tokens.refresh.expose().to_string(),
            username: tokens.username.clone(),
            obtained_at: now(),
        };
        let save_account = account.clone();
        if let Err(e) = self.blocking_store(move |store| store.save(&save_account, &rotated)) {
            // Kelir has rotated the token, and the one still stored is spent:
            // sent again it is a replay, which ends every session of the user.
            // So it goes, and the next run asks for a login instead.
            let _ = self.blocking_store(move |store| store.delete(&account));
            return Err(e.with_env(&env.name).with_hint(format!(
                "the new session could not be stored, and the old one is removed; run `kelir login --env {}`",
                env.name
            )));
        }
        client.set_bearer(tokens.access);
        Ok(tokens.username)
    }

    /// Keychain calls block, and the Linux secret-service store runs its own
    /// executor, which refuses to start inside a Tokio runtime's context. So
    /// they run on a plain thread, outside any runtime.
    fn blocking_store<T: Send>(
        &self,
        f: impl FnOnce(&dyn CredentialStore) -> Result<T> + Send,
    ) -> Result<T> {
        let store = self.store.as_ref();
        std::thread::scope(|scope| {
            scope
                .spawn(move || f(store))
                .join()
                .unwrap_or_else(|_| Err(KsError::new("KS-AUTH-506", "the keychain call panicked")))
        })
    }

    async fn lock(&self, account: &str) -> Result<RefreshLock> {
        fs::create_dir_all(&self.lock_dir).map_err(|e| {
            KsError::new("KS-AUTH-507", format!("{}: {e}", self.lock_dir.display()))
        })?;
        let name: String = account
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '@') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let path = self.lock_dir.join(format!("{name}.lock"));
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| KsError::new("KS-AUTH-507", format!("{}: {e}", path.display())))?;
        let started = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(RefreshLock(file)),
                Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < LOCK_TIMEOUT => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                Err(std::fs::TryLockError::WouldBlock) => {
                    return Err(KsError::new(
                        "KS-AUTH-505",
                        format!(
                            "another kelir process has held the session lock for {account} for 30 s"
                        ),
                    ));
                }
                Err(std::fs::TryLockError::Error(e)) => {
                    return Err(KsError::new(
                        "KS-AUTH-507",
                        format!("{}: {e}", path.display()),
                    ));
                }
            }
        }
    }
}

/// Held for the length of a refresh; the OS releases it with the file.
struct RefreshLock(File);

impl Drop for RefreshLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

struct Tokens {
    access: Secret,
    refresh: Secret,
    username: String,
}

impl Tokens {
    fn from(data: &Value, fallback_user: &str) -> Result<Tokens> {
        let field = |name: &str| data.get(name).and_then(Value::as_str).map(str::to_string);
        match (field("accessToken"), field("refreshToken")) {
            (Some(access), Some(refresh)) => Ok(Tokens {
                access: Secret::new(access),
                refresh: Secret::new(refresh),
                username: field("username").unwrap_or_else(|| fallback_user.to_string()),
            }),
            _ => Err(KsError::new(
                "KS-AUTH-508",
                "Kelir's token answer has no tokens",
            )),
        }
    }
}

/// `POST /auth/login`, with `tenantCode` when the instance is multi-tenant.
async fn password_login(
    client: &Client,
    env: &Environment,
    username: &str,
    password: &Secret,
) -> Result<Tokens> {
    let mut body = json!({ "username": username, "password": password.expose() });
    if client.multi_tenant().await? {
        let tenant = env.tenant.as_deref().ok_or_else(|| {
            KsError::new(
                "KS-ENV-005",
                format!(
                    "{} is multi-tenant, and `{}` names no tenant",
                    env.host(),
                    env.name
                ),
            )
            .with_env(&env.name)
            .with_hint("set `tenant` for this environment in kelir.envs.json")
        })?;
        body["tenantCode"] = json!(tenant);
    }
    let data = match client.post("/auth/login", &body, false).await {
        Ok(data) => data.unwrap_or(Value::Null),
        Err(e) if e.code == "KS-AUTH-502" => {
            return Err(KsError::new(
                "KS-AUTH-502",
                format!("{} refused the username or password", env.name),
            )
            .with_env(&env.name));
        }
        Err(e) => return Err(e),
    };
    Tokens::from(&data, username)
}

fn not_logged_in(env: &Environment) -> KsError {
    KsError::new("KS-AUTH-501", format!("not logged in to {}", env.name))
        .with_env(&env.name)
        .with_hint(format!(
            "run `kelir login --env {}`, or set {} in CI",
            env.name,
            env.token_variable()
        ))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
