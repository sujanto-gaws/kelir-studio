//! The read-only environments (Studio UI §4.2, S9, S10): what a Kelir holds
//! beside the app's files, and what a publish would do.
//!
//! Credentials come from where the CLI's do, and stay here: no answer holds
//! them. Signing in is the one thing sent to a Kelir that is not a `GET`.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use serde_json::{Value, json};
use studio_core::auth::Sessions;
use studio_core::envs::{self, Environment};
use studio_core::index::RemoteIndex;
use studio_core::model::{DefRef, Kind};
use studio_core::plan::file::{self, Header};
use studio_core::plan::{self, Me, PlanOptions, Request};
use studio_core::remote::{Client, KelirVersion};
use studio_core::{KsError, Result, read, validate};
use tokio::sync::Mutex;

use crate::api::{Answer, no_route, refusal};
use crate::{Studio, files};

/// A Kelir this server is signed in to, for reading.
pub struct Target {
    env: Environment,
    client: Client,
    version: KelirVersion,
}

#[derive(Default)]
pub struct Targets(Mutex<HashMap<String, Arc<Target>>>);

impl Targets {
    /// Signs in once for each environment, and again when its entry changed.
    async fn get(&self, studio: &Studio, name: &str) -> Result<Arc<Target>> {
        let env = envs::load(&studio.root, name)?;
        let mut held = self.0.lock().await;
        if let Some(target) = held.get(name).filter(|t| t.env == env) {
            return Ok(target.clone());
        }
        let mut client = Client::new(&env, studio.insecure && env.is_loopback())?;
        let range = files::open(studio)
            .ok()
            .and_then(|app| app.kelir_version().ok().flatten());
        let version = client.gate(range.as_ref()).await?;
        let var = |name: &str| std::env::var(name).ok();
        Sessions::system()?
            .authenticate(&mut client, &env, &var, None)
            .await?;
        let target = Arc::new(Target {
            env,
            client: client.read_only(),
            version,
        });
        held.insert(name.to_string(), target.clone());
        Ok(target)
    }

    async fn forget(&self, name: &str, target: &Arc<Target>) {
        let mut held = self.0.lock().await;
        if held.get(name).is_some_and(|t| Arc::ptr_eq(t, target)) {
            held.remove(name);
        }
    }
}

/// Does `work` on an environment, signed in anew once if the sign-in ran out.
async fn ask<T, F>(studio: &Studio, name: &str, work: impl Fn(Arc<Target>) -> F) -> Answer<T>
where
    F: Future<Output = Result<T>>,
{
    let target = studio.targets.get(studio, name).await.map_err(told)?;
    let answer = match work(target.clone()).await {
        Err(e) if e.code == "KS-AUTH-502" => {
            studio.targets.forget(name, &target).await;
            let target = studio.targets.get(studio, name).await.map_err(told)?;
            work(target).await
        }
        answer => answer,
    };
    answer.map_err(told)
}

/// The HTTP status for what went wrong on the way to a Kelir, or there.
fn told(e: KsError) -> crate::api::Refusal {
    let status = match e.code.as_str() {
        "KS-ENV-001" | "KS-ENV-004" => StatusCode::NOT_FOUND,
        "KS-AUTH-504" => StatusCode::FORBIDDEN,
        code if code.starts_with("KS-AUTH-") => StatusCode::UNAUTHORIZED,
        code if code.starts_with("KS-NET-") || code.starts_with("KS-REMOTE-") => {
            StatusCode::BAD_GATEWAY
        }
        _ => StatusCode::UNPROCESSABLE_ENTITY,
    };
    refusal(status, e)
}

/// `GET /envs/{env}/whoami`.
pub async fn whoami(
    State(studio): State<Arc<Studio>>,
    Path(name): Path<String>,
) -> Answer<Json<Value>> {
    ask(&studio, &name, |target| async move {
        let me = Me::load(&target.client).await?;
        Ok(Json(json!({
            "env": target.env.name,
            "baseUrl": target.env.base_url.as_str(),
            "tenant": target.env.tenant,
            "kelirVersion": target.version.label(),
            "username": me.username,
        })))
    })
    .await
}

/// `GET /envs/{env}/diff/{kind}/{key}`: the file as that Kelir would have it,
/// which is the live revision.
pub async fn diff(
    State(studio): State<Arc<Studio>>,
    Path((name, kind, key)): Path<(String, String, String)>,
) -> Answer<Json<Value>> {
    let Some(kind) = Kind::from_name(&kind) else {
        return Err(no_route().await);
    };
    let r = &DefRef::new(kind, key);
    files::confined(&studio, r)?;
    let app = &files::open(&studio)?;
    ask(&studio, &name, |target| async move {
        let index = RemoteIndex::load(&target.client).await?;
        let found = read::fetch(&target.client, &index, std::slice::from_ref(r), false).await?;
        let diffs = read::compare(app, found)?;
        let d = &diffs[0];
        let remote = d.remote.as_deref().map(String::from_utf8_lossy);
        Ok(Json(json!({
            "state": d.state.name(),
            "remote": remote,
            "remoteLabel": d.remote_label,
            "notes": d.notes,
        })))
    })
    .await
}

/// `GET /envs/{env}/plan`: `plan@1`, as `kelir plan` makes it of the files on
/// disk.
pub async fn plan(
    State(studio): State<Arc<Studio>>,
    Path(name): Path<String>,
) -> Answer<Json<Value>> {
    // FR-PLAN-001: nothing is asked of the tenant for an invalid app.
    if !validate::validate(&studio.root).ok(false) {
        let e = KsError::new("KS-USAGE-015", "the saved files have errors")
            .with_hint("mend them first; a plan is made of a valid app");
        return Err(told(e));
    }
    let app = &files::open(&studio)?;
    let request = &Request {
        refs: app.definitions()?.into_iter().collect(),
        whole: true,
        deprecate_removed: false,
        deprecate_superseded: false,
        options: PlanOptions::default(),
        verify: false,
    };
    ask(&studio, &name, |target| async move {
        let Target {
            env,
            client,
            version,
        } = &*target;
        let me = Me::load(client).await?;
        let account = me.username.clone();
        let plan = plan::of_app(app, client, env, me, request).await?;
        let header = Header::now(app, env, version, account, env!("CARGO_PKG_VERSION"))?;
        Ok(Json(file::to_json(&plan, &header)))
    })
    .await
}

/// `GET /envs/{env}/roles?search=` (FR-UI-011).
pub async fn roles(
    State(studio): State<Arc<Studio>>,
    Path(name): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Answer<Json<Value>> {
    let search = &query
        .get("search")
        .map_or("", String::as_str)
        .to_lowercase();
    ask(&studio, &name, |target| async move {
        let rows = target.client.list_all("/identity/roles").await?;
        let text = |row: &Value, name: &str| row[name].as_str().unwrap_or("").to_string();
        let found: Vec<Value> = rows
            .iter()
            .map(|row| (text(row, "roleCode"), text(row, "name")))
            .filter(|(code, name)| {
                code.to_lowercase().contains(search) || name.to_lowercase().contains(search)
            })
            .map(|(code, name)| json!({ "roleCode": code, "name": name }))
            .collect();
        Ok(Json(json!(found)))
    })
    .await
}
