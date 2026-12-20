//! Sessions against the stub Kelir: login keeps only a refresh token, every
//! refresh rotates it, a replay ends the session, and the lock keeps two
//! processes from replaying each other's token (FR-ENV-002..004, FR-ENV-009).

use std::sync::Arc;

use kelir_stub::{State, Stub};
use serde_json::json;
use studio_core::auth::{AuthSource, CredentialStore, MemoryStore, Sessions, StoredSession};
use studio_core::envs::{self, Environment};
use studio_core::remote::Client;
use studio_core::secret::Secret;

struct Shared(Arc<MemoryStore>);

impl CredentialStore for Shared {
    fn load(&self, account: &str) -> studio_core::Result<Option<StoredSession>> {
        self.0.load(account)
    }
    fn save(&self, account: &str, session: &StoredSession) -> studio_core::Result<()> {
        self.0.save(account, session)
    }
    fn delete(&self, account: &str) -> studio_core::Result<()> {
        self.0.delete(account)
    }
}

fn env(stub: &Stub) -> Environment {
    envs::parse(
        &json!({ "environments": { "dev": { "baseUrl": stub.url, "tenant": "ACME" } }, "version": 1 }),
        "dev",
    )
    .unwrap()
}

fn sessions(store: &Arc<MemoryStore>, locks: &tempfile::TempDir) -> Sessions {
    Sessions::new(Box::new(Shared(store.clone())), locks.path().to_path_buf())
}

fn no_vars(_: &str) -> Option<String> {
    None
}

#[tokio::test]
async fn login_stores_only_the_refresh_token_and_refresh_rotates_it() {
    let stub = Stub::start(State::fixture());
    let env = env(&stub);
    let store = Arc::new(MemoryStore::default());
    let locks = tempfile::tempdir().unwrap();
    let s = sessions(&store, &locks);
    let mut client = Client::new(&env, false).unwrap();

    s.login(&mut client, &env, "andi", &Secret::new("secret"))
        .await
        .unwrap();
    let account = Sessions::account(&env);
    assert_eq!(account, format!("ACME@{}", env.host()));
    let first = store.load(&account).unwrap().unwrap();
    assert_eq!(first.username, "andi");
    assert!(first.refresh_token.starts_with("refresh-"));

    let mut client = Client::new(&env, false).unwrap();
    let source = s
        .authenticate(&mut client, &env, &no_vars, None)
        .await
        .unwrap();
    assert_eq!(source, AuthSource::Keychain("andi".into()));
    let second = store.load(&account).unwrap().unwrap();
    assert_ne!(
        second.refresh_token, first.refresh_token,
        "the stored token rotated"
    );
    client
        .get("/auth/me")
        .await
        .expect("the refreshed access token works");
}

#[tokio::test]
async fn a_refused_refresh_ends_the_session_and_deletes_the_entry() {
    let stub = Stub::start(State::fixture());
    let env = env(&stub);
    let store = Arc::new(MemoryStore::default());
    let locks = tempfile::tempdir().unwrap();
    let s = sessions(&store, &locks);
    let mut client = Client::new(&env, false).unwrap();
    s.login(&mut client, &env, "andi", &Secret::new("secret"))
        .await
        .unwrap();
    let account = Sessions::account(&env);
    // Another machine rotated it: what we hold is now a replay.
    let stale = store.load(&account).unwrap().unwrap();
    stub.state
        .lock()
        .unwrap()
        .refresh_tokens
        .get_mut(&stale.refresh_token)
        .unwrap()
        .1 = true;

    let e = s
        .authenticate(&mut client, &env, &no_vars, None)
        .await
        .unwrap_err();
    assert_eq!(e.code, "KS-AUTH-503");
    assert_eq!(e.exit_code(), 5);
    assert!(
        store.load(&account).unwrap().is_none(),
        "the dead session is deleted"
    );
    let e = s
        .authenticate(&mut client, &env, &no_vars, None)
        .await
        .unwrap_err();
    assert_eq!(e.code, "KS-AUTH-501", "and is never retried");
}

/// A store that keeps what it has and takes nothing new.
struct Full(Arc<MemoryStore>);

impl CredentialStore for Full {
    fn load(&self, account: &str) -> studio_core::Result<Option<StoredSession>> {
        self.0.load(account)
    }
    fn save(&self, _: &str, _: &StoredSession) -> studio_core::Result<()> {
        Err(studio_core::KsError::new(
            "KS-AUTH-506",
            "the OS keychain refused: locked",
        ))
    }
    fn delete(&self, account: &str) -> studio_core::Result<()> {
        self.0.delete(account)
    }
}

#[tokio::test]
async fn a_rotated_token_that_cannot_be_stored_leaves_no_spent_one_to_replay() {
    let stub = Stub::start(State::fixture());
    let env = env(&stub);
    let store = Arc::new(MemoryStore::default());
    let locks = tempfile::tempdir().unwrap();
    let mut client = Client::new(&env, false).unwrap();
    sessions(&store, &locks)
        .login(&mut client, &env, "andi", &Secret::new("secret"))
        .await
        .unwrap();
    let account = Sessions::account(&env);
    assert!(store.load(&account).unwrap().is_some());

    let full = Sessions::new(Box::new(Full(store.clone())), locks.path().to_path_buf());
    let mut client = Client::new(&env, false).unwrap();
    let e = full
        .authenticate(&mut client, &env, &no_vars, None)
        .await
        .unwrap_err();
    assert_eq!(e.code, "KS-AUTH-506");
    assert!(
        e.hint
            .clone()
            .unwrap_or_default()
            .contains("kelir login --env dev")
    );
    assert!(
        store.load(&account).unwrap().is_none(),
        "the spent token is still stored"
    );
    // The next run asks for a login, and replays nothing.
    let refreshes = stub.state.lock().unwrap().calls("POST /auth/refresh");
    assert_eq!(refreshes, 1);
    let mut client = Client::new(&env, false).unwrap();
    let e = sessions(&store, &locks)
        .authenticate(&mut client, &env, &no_vars, None)
        .await
        .unwrap_err();
    assert_eq!(e.code, "KS-AUTH-501", "{}", e.message);
    assert_eq!(
        stub.state.lock().unwrap().calls("POST /auth/refresh"),
        refreshes
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_processes_refreshing_at_once_never_replay() {
    let stub = Stub::start(State::fixture());
    let env = env(&stub);
    let store = Arc::new(MemoryStore::default());
    let locks = tempfile::tempdir().unwrap();
    let mut client = Client::new(&env, false).unwrap();
    sessions(&store, &locks)
        .login(&mut client, &env, "andi", &Secret::new("secret"))
        .await
        .unwrap();

    let mut tasks = Vec::new();
    for _ in 0..4 {
        let (store, env, lock_dir) = (store.clone(), env.clone(), locks.path().to_path_buf());
        tasks.push(tokio::spawn(async move {
            // Its own Sessions: as another process, it shares only the store and the lock files.
            let s = Sessions::new(Box::new(Shared(store)), lock_dir);
            let mut client = Client::new(&env, false).unwrap();
            s.authenticate(&mut client, &env, &no_vars, None).await
        }));
    }
    for t in tasks {
        t.await.unwrap().expect("every refresh succeeds");
    }
    let stub = stub.state.lock().unwrap();
    assert_eq!(stub.calls("POST /auth/refresh"), 4);
    let live = stub
        .refresh_tokens
        .values()
        .filter(|(_, revoked)| !revoked)
        .count();
    assert_eq!(
        live, 1,
        "one session, rotated four times, and no replay revoked it"
    );
}

#[tokio::test]
async fn env_variables_come_before_the_keychain() {
    let stub = Stub::start(State::fixture());
    let env = env(&stub);
    let store = Arc::new(MemoryStore::default());
    let locks = tempfile::tempdir().unwrap();
    let s = sessions(&store, &locks);

    let mut client = Client::new(&env, false).unwrap();
    let vars = |name: &str| (name == "KELIR_TOKEN_DEV").then(|| kelir_stub::TEST_TOKEN.to_string());
    assert_eq!(
        s.authenticate(&mut client, &env, &vars, None)
            .await
            .unwrap(),
        AuthSource::Token("KELIR_TOKEN_DEV".into())
    );
    client.get("/auth/me").await.unwrap();

    let mut client = Client::new(&env, false).unwrap();
    let vars = |name: &str| match name {
        "KELIR_USERNAME" => Some("andi".to_string()),
        "KELIR_PASSWORD" => Some("secret".to_string()),
        _ => None,
    };
    assert_eq!(
        s.authenticate(&mut client, &env, &vars, None)
            .await
            .unwrap(),
        AuthSource::Password("andi".into())
    );
    assert!(
        store.load(&Sessions::account(&env)).unwrap().is_none(),
        "nothing stored for CI logins"
    );

    let mut client = Client::new(&env, false).unwrap();
    let e = s
        .authenticate(&mut client, &env, &no_vars, None)
        .await
        .unwrap_err();
    assert_eq!(e.code, "KS-AUTH-501");
    assert_eq!(
        e.hint.as_deref(),
        Some("run `kelir login --env dev`, or set KELIR_TOKEN_DEV in CI")
    );
}

#[tokio::test]
async fn login_refusals() {
    let stub = Stub::start(State::fixture());
    let env = env(&stub);
    let store = Arc::new(MemoryStore::default());
    let locks = tempfile::tempdir().unwrap();
    let s = sessions(&store, &locks);
    let mut client = Client::new(&env, false).unwrap();
    let e = s
        .login(&mut client, &env, "andi", &Secret::new("wrong"))
        .await
        .unwrap_err();
    assert_eq!(e.code, "KS-AUTH-502");

    let mut no_tenant = env.clone();
    no_tenant.tenant = None;
    let e = s
        .login(&mut client, &no_tenant, "andi", &Secret::new("secret"))
        .await
        .unwrap_err();
    assert_eq!(
        e.code, "KS-ENV-005",
        "a multi-tenant instance needs the environment's tenant"
    );
}

#[tokio::test]
async fn logout_revokes_at_kelir_and_deletes_the_entry() {
    let stub = Stub::start(State::fixture());
    let env = env(&stub);
    let store = Arc::new(MemoryStore::default());
    let locks = tempfile::tempdir().unwrap();
    let s = sessions(&store, &locks);
    let mut client = Client::new(&env, false).unwrap();
    s.login(&mut client, &env, "andi", &Secret::new("secret"))
        .await
        .unwrap();
    let token = store
        .load(&Sessions::account(&env))
        .unwrap()
        .unwrap()
        .refresh_token;

    let outcome = s.logout(&client, &env).await.unwrap();
    assert!(outcome.had_session);
    assert_eq!(outcome.warning, None);
    assert!(store.load(&Sessions::account(&env)).unwrap().is_none());
    assert!(
        stub.state.lock().unwrap().refresh_tokens[&token].1,
        "revoked at Kelir"
    );
    assert!(!s.logout(&client, &env).await.unwrap().had_session);
}

#[tokio::test]
async fn logout_succeeds_when_kelir_is_unreachable() {
    let store = Arc::new(MemoryStore::default());
    let locks = tempfile::tempdir().unwrap();
    let s = sessions(&store, &locks);
    let env = envs::parse(
        &json!({ "environments": { "dev": { "baseUrl": "http://127.0.0.1:9", "tenant": "ACME" } }, "version": 1 }),
        "dev",
    )
    .unwrap();
    let account = Sessions::account(&env);
    store
        .save(
            &account,
            &StoredSession {
                refresh_token: "r".into(),
                username: "andi".into(),
                obtained_at: 0,
            },
        )
        .unwrap();
    let outcome = s
        .logout(&Client::new(&env, false).unwrap(), &env)
        .await
        .unwrap();
    assert!(outcome.had_session);
    assert!(outcome.warning.is_some());
    assert!(store.load(&account).unwrap().is_none());
}

/// The studio's server holds only such a client (Studio UI S9).
#[tokio::test]
async fn a_read_only_client_sends_no_write() {
    let stub = Stub::start(State::fixture());
    let mut client = Client::new(&env(&stub), false).unwrap();
    client.set_bearer(Secret::new(kelir_stub::TEST_TOKEN));
    let client = client.read_only();
    let body = json!({});
    for refused in [
        client.write("/rad/forms", &body, false).await.err(),
        client.write("/rad/forms/f-5", &body, true).await.err(),
        client.dry_run("/rad/forms", &body, false).await.err(),
        client.post("/auth/logout", &body, true).await.err(),
        client
            .delete("/document-types/t-1/numbering-rule")
            .await
            .err(),
    ] {
        assert_eq!(refused.unwrap().code, "KS-SRV-710");
    }
    assert!(stub.state.lock().unwrap().requests.is_empty());
    client.get("/auth/me").await.unwrap();
}
