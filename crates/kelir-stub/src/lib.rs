//! An in-process stand-in for Kelir `v1.0.0`'s routes that the read path uses
//! (System Design §15.2), for tests only.
//!
//! It answers with Kelir's envelopes, paging, statuses and lifecycle rules as
//! read from Kelir at `v1.0.0`: listings carry no bodies, optional fields are
//! `null` rather than absent, an unknown `/api/v1` route is a 404 with no body,
//! and refresh tokens rotate, with a replayed token revoking every session of
//! its user.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path, Query, State as AxState};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Value, json};

/// The fixed bearer token tests may use instead of logging in.
pub const TEST_TOKEN: &str = "stub-test-token";

#[derive(Default)]
pub struct State {
    pub version: String,
    pub multi_tenant: bool,
    /// `(tenant, username, password)`.
    pub users: Vec<(Option<String>, String, String)>,
    pub forms: Vec<Value>,
    pub workflows: Vec<Value>,
    pub lists: Vec<Value>,
    pub document_types: Vec<Value>,
    /// Document type id to its numbering rule.
    pub numbering: HashMap<String, Value>,
    pub menus: Vec<Value>,
    /// Refresh token to `(username, revoked)`.
    pub refresh_tokens: HashMap<String, (String, bool)>,
    pub access_tokens: HashSet<String>,
    /// Calls by route, `"POST /auth/refresh"` and so on.
    pub calls: HashMap<String, usize>,
    issued: usize,
}

impl State {
    /// A tenant holding one app, `PR`, and a few rows that are not its own.
    pub fn fixture() -> State {
        let mut s = State {
            version: "1.0.2".into(),
            users: vec![(Some("ACME".into()), "andi".into(), "secret".into())],
            multi_tenant: true,
            ..State::default()
        };
        let form = |id: &str, revision: i64, status: &str, label: &str| {
            json!({
                "id": id, "formKey": "purchase_requisition", "title": "Purchase Requisition",
                "revision": revision, "jfssVersion": "2.0.1", "status": status, "entityId": null,
                "definition": {
                    "formId": "purchase_requisition", "version": "2.0.1", "title": "Purchase Requisition",
                    "components": [
                        { "id": "description", "role": "data", "type": "textarea", "key": "description",
                          "label": "What do you need?", "validation": { "type": "string" } },
                        { "id": "items", "role": "data", "type": "datagrid", "key": "items",
                          "validation": { "type": "array" },
                          "components": [
                              { "id": "item", "role": "data", "type": "textfield", "key": "item",
                                "label": "Item", "validation": { "type": "string" } } ],
                          "label": label }
                    ]
                },
                "publishedAt": null, "publishedBy": null,
                "createdAt": "2026-12-01T00:00:00Z", "updatedAt": "2026-12-01T00:00:00Z"
            })
        };
        s.forms = vec![
            form("f-4", 4, "PUBLISHED", "Items"),
            form("f-5", 5, "PUBLISHED", "Items"),
            form("f-6", 6, "DRAFT", "Line items"),
        ];
        s.workflows = vec![json!({
            "id": "w-1", "workflowKey": "pr_approval", "name": "PR approval", "description": null,
            "version": 1, "jwssVersion": "1.0.0", "status": "ACTIVE", "initialState": "DRAFT",
            "definition": { "workflowKey": "pr_approval", "name": "PR approval", "version": "1.0.0", "initialState": "DRAFT",
                "states": [
                    { "code": "DRAFT", "name": "Draft", "mapsToDocumentStatus": "DRAFT" },
                    { "code": "DONE", "name": "Done", "mapsToDocumentStatus": "COMPLETED", "isFinal": true } ],
                "transitions": [ { "from": "DRAFT", "to": "DONE", "action": "SUBMIT", "allowedBy": "OWNER" } ] },
            "publishedAt": null, "publishedBy": null,
            "createdAt": "2026-12-01T00:00:00Z", "updatedAt": "2026-12-01T00:00:00Z"
        })];
        s.lists = vec![json!({
            "id": "l-1", "listKey": "my_requisitions", "title": "My requisitions", "entityId": null,
            "defaultSort": [ { "key": "createdAt", "dir": "desc" } ], "pageSize": 20, "status": "ACTIVE",
            "columns": [ { "columnKey": "documentNumber", "label": "Number", "dataType": null, "format": null,
                           "isSortable": true, "width": null } ],
            "filters": [ { "filterKey": "status", "label": "Status", "filterType": "ENUM", "optionsJson": null,
                           "isDefault": false } ],
            "createdAt": "2026-12-01T00:00:00Z", "updatedAt": "2026-12-01T00:00:00Z"
        })];
        s.document_types = vec![json!({
            "id": "t-1", "typeCode": "PR", "name": "Purchase Requisition", "description": null,
            "category": "PROCUREMENT", "formId": "f-4", "listId": "l-1", "defaultSecurityLevel": "INTERNAL",
            "retentionPolicyId": null, "targetEntityType": null, "status": "ACTIVE",
            "workflows": [ { "workflowDefinitionId": "w-1", "conditionExpression": null, "priority": 1,
                             "validFrom": null, "validTo": null } ],
            "createdAt": "2026-12-01T00:00:00Z", "updatedAt": "2026-12-01T00:00:00Z"
        })];
        s.numbering.insert(
            "t-1".into(),
            json!({ "id": "n-1", "documentTypeId": "t-1", "ruleTemplate": "PR-{year}-{sequence}",
                    "sequenceScope": "YEAR", "sequencePadding": 4, "gapPolicy": "GAPLESS",
                    "sequenceKey": "PR", "nextSequence": 42, "isActive": true }),
        );
        let menu = |id: &str,
                    key: &str,
                    label: &str,
                    parent: Option<&str>,
                    route: Option<&str>,
                    source: &str| {
            json!({ "id": id, "menuKey": key, "label": label, "icon": null, "parentMenuId": parent,
                    "routePath": route, "requiredPermission": null, "source": source, "sortOrder": 0,
                    "isEnabled": true, "createdAt": "2026-12-01T00:00:00Z", "updatedAt": "2026-12-01T00:00:00Z" })
        };
        s.menus = vec![
            menu("m-0", "home", "Home", None, Some("/"), "CORE"),
            menu(
                "m-1",
                "procurement",
                "Procurement",
                Some("m-0"),
                None,
                "CONFIG",
            ),
            menu(
                "m-2",
                "procurement_my_requisitions",
                "My requisitions",
                Some("m-1"),
                Some("/lists/my_requisitions"),
                "CONFIG",
            ),
        ];
        s
    }

    pub fn calls(&self, route: &str) -> usize {
        self.calls.get(route).copied().unwrap_or(0)
    }

    fn issue(&mut self, username: &str) -> Value {
        self.issued += 1;
        let access = format!("access-{}", self.issued);
        let refresh = format!("refresh-{}", self.issued);
        self.access_tokens.insert(access.clone());
        self.refresh_tokens
            .insert(refresh.clone(), (username.to_string(), false));
        json!({ "accessToken": access, "refreshToken": refresh, "tokenType": "Bearer",
                "expiresIn": 900, "userId": "u-1", "username": username })
    }
}

pub type Shared = Arc<Mutex<State>>;

/// A running stub. It stops when the test process ends.
pub struct Stub {
    pub url: String,
    pub state: Shared,
}

impl Stub {
    pub fn start(state: State) -> Stub {
        let state: Shared = Arc::new(Mutex::new(state));
        let shared = state.clone();
        let (tx, rx) = std::sync::mpsc::channel::<SocketAddr>();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("the stub's runtime starts");
            rt.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                    .await
                    .expect("bind");
                tx.send(listener.local_addr().expect("addr"))
                    .expect("send addr");
                axum::serve(listener, router(shared)).await.expect("serve");
            });
        });
        let addr = rx.recv().expect("the stub reports its address");
        Stub {
            url: format!("http://127.0.0.1:{}/", addr.port()),
            state,
        }
    }
}

fn router(state: Shared) -> Router {
    Router::new()
        .route("/version", get(version))
        .route("/deployment", get(deployment))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/refresh", post(refresh))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/auth/me", get(me))
        .route(
            "/api/v1/rad/forms",
            get(|s, h, q| listing(s, h, q, Coll::Forms)),
        )
        .route(
            "/api/v1/rad/forms/{id}",
            get(|s, h, p| one(s, h, p, Coll::Forms)),
        )
        .route(
            "/api/v1/workflow/definitions",
            get(|s, h, q| listing(s, h, q, Coll::Workflows)),
        )
        .route(
            "/api/v1/workflow/definitions/{id}",
            get(|s, h, p| one(s, h, p, Coll::Workflows)),
        )
        .route(
            "/api/v1/rad/lists",
            get(|s, h, q| listing(s, h, q, Coll::Lists)),
        )
        .route(
            "/api/v1/rad/lists/{id}",
            get(|s, h, p| one(s, h, p, Coll::Lists)),
        )
        .route(
            "/api/v1/document-types",
            get(|s, h, q| listing(s, h, q, Coll::Types)),
        )
        .route(
            "/api/v1/document-types/{id}",
            get(|s, h, p| one(s, h, p, Coll::Types)),
        )
        .route("/api/v1/document-types/{id}/numbering-rule", get(numbering))
        .route(
            "/api/v1/rad/menus",
            get(|s, h, q| listing(s, h, q, Coll::Menus)),
        )
        .route(
            "/api/v1/rad/menus/{id}",
            get(|s, h, p| one(s, h, p, Coll::Menus)),
        )
        .fallback(|| async { StatusCode::NOT_FOUND.into_response() })
        .with_state(state)
}

fn count(state: &mut State, route: &str) {
    *state.calls.entry(route.to_string()).or_default() += 1;
}

fn refuse(status: StatusCode, code: &str, message: &str, details: Value) -> Response {
    (
        status,
        axum::Json(json!({ "success": false,
                           "error": { "code": code, "message": message, "details": details } })),
    )
        .into_response()
}

fn ok(data: Value) -> Response {
    axum::Json(json!({ "success": true, "data": data })).into_response()
}

fn authorised(state: &State, headers: &HeaderMap) -> bool {
    let Some(value) = headers.get("authorization").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Some(token) = value.strip_prefix("Bearer ") else {
        return false;
    };
    token == TEST_TOKEN || state.access_tokens.contains(token)
}

fn unauthorised() -> Response {
    refuse(
        StatusCode::UNAUTHORIZED,
        "UNAUTHORIZED",
        "Authentication required",
        json!([]),
    )
}

async fn version(AxState(s): AxState<Shared>) -> Response {
    let mut s = s.lock().unwrap();
    count(&mut s, "GET /version");
    axum::Json(
        json!({ "name": "kelir", "version": s.version, "commit": "a1b2c3d4e5",
                       "environment": "test" }),
    )
    .into_response()
}

async fn deployment(AxState(s): AxState<Shared>) -> Response {
    let s = s.lock().unwrap();
    axum::Json(json!({ "multiTenant": s.multi_tenant })).into_response()
}

async fn login(AxState(s): AxState<Shared>, axum::Json(body): axum::Json<Value>) -> Response {
    let mut s = s.lock().unwrap();
    count(&mut s, "POST /auth/login");
    let text = |f: &str| body.get(f).and_then(Value::as_str).map(str::to_string);
    let tenant = text("tenantCode");
    if s.multi_tenant && tenant.is_none() {
        return refuse(
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_ERROR",
            "Validation failed",
            json!([ { "path": "tenantCode", "rule": "required", "code": "REQUIRED",
                      "message": "tenantCode is required" } ]),
        );
    }
    let (user, password) = (
        text("username").unwrap_or_default(),
        text("password").unwrap_or_default(),
    );
    let known = s.users.iter().any(|(t, u, p)| {
        (!s.multi_tenant || t.as_deref() == tenant.as_deref()) && *u == user && *p == password
    });
    if !known {
        return refuse(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "Invalid credentials",
            json!([]),
        );
    }
    let tokens = s.issue(&user);
    ok(tokens)
}

async fn refresh(AxState(s): AxState<Shared>, axum::Json(body): axum::Json<Value>) -> Response {
    let mut s = s.lock().unwrap();
    count(&mut s, "POST /auth/refresh");
    let token = body
        .get("refreshToken")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    match s.refresh_tokens.get(&token).cloned() {
        Some((user, false)) => {
            s.refresh_tokens.insert(token, (user.clone(), true));
            let tokens = s.issue(&user);
            ok(tokens)
        }
        Some((user, true)) => {
            // Replay: every session of the user ends.
            for (u, revoked) in s.refresh_tokens.values_mut() {
                if *u == user {
                    *revoked = true;
                }
            }
            refuse(
                StatusCode::UNAUTHORIZED,
                "UNAUTHORIZED",
                "Invalid refresh token",
                json!([]),
            )
        }
        None => refuse(
            StatusCode::UNAUTHORIZED,
            "UNAUTHORIZED",
            "Invalid refresh token",
            json!([]),
        ),
    }
}

async fn logout(AxState(s): AxState<Shared>, axum::Json(body): axum::Json<Value>) -> Response {
    let mut s = s.lock().unwrap();
    count(&mut s, "POST /auth/logout");
    if let Some(token) = body.get("refreshToken").and_then(Value::as_str)
        && let Some(entry) = s.refresh_tokens.get_mut(token)
    {
        entry.1 = true;
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn me(AxState(s): AxState<Shared>, headers: HeaderMap) -> Response {
    let s = s.lock().unwrap();
    if !authorised(&s, &headers) {
        return unauthorised();
    }
    ok(
        json!({ "id": "u-1", "username": "andi", "displayName": "Andi", "email": "andi@example.com",
               "roles": ["DEVELOPER"],
               "permissions": ["rad:form:read", "workflow:definition:read", "document-type:read",
                               "rad:list:read", "rad:menu:read"] }),
    )
}

#[derive(Clone, Copy)]
enum Coll {
    Forms,
    Workflows,
    Lists,
    Types,
    Menus,
}

impl Coll {
    fn rows(self, s: &State) -> &Vec<Value> {
        match self {
            Coll::Forms => &s.forms,
            Coll::Workflows => &s.workflows,
            Coll::Lists => &s.lists,
            Coll::Types => &s.document_types,
            Coll::Menus => &s.menus,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Coll::Forms => "forms",
            Coll::Workflows => "workflows",
            Coll::Lists => "lists",
            Coll::Types => "document-types",
            Coll::Menus => "menus",
        }
    }

    /// What Kelir `v1.0.0`'s listing rows leave out; menus list in full.
    fn not_listed(self) -> &'static [&'static str] {
        match self {
            Coll::Forms => &["definition", "publishedAt", "publishedBy"],
            Coll::Workflows => &["description", "definition", "publishedAt", "publishedBy"],
            Coll::Lists => &["defaultSort", "columns", "filters"],
            Coll::Types => &[
                "description",
                "listId",
                "defaultSecurityLevel",
                "retentionPolicyId",
                "targetEntityType",
                "workflows",
            ],
            Coll::Menus => &[],
        }
    }
}

async fn listing(
    AxState(s): AxState<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    coll: Coll,
) -> Response {
    let mut s = s.lock().unwrap();
    count(&mut s, &format!("GET {}", coll.name()));
    if !authorised(&s, &headers) {
        return unauthorised();
    }
    let rows: Vec<Value> = coll
        .rows(&s)
        .iter()
        .map(|row| {
            let mut row = row.clone();
            if let Some(obj) = row.as_object_mut() {
                for field in coll.not_listed() {
                    obj.remove(*field);
                }
            }
            row
        })
        .collect();
    let total = rows.len();
    if matches!(coll, Coll::Menus) {
        return axum::Json(json!({ "success": true, "data": rows,
                                  "meta": { "page": 1, "pageSize": total.max(1), "total": total } }))
            .into_response();
    }
    let page: usize = q
        .get("page")
        .and_then(|p| p.parse().ok())
        .unwrap_or(1)
        .max(1);
    let size: usize = q
        .get("pageSize")
        .and_then(|p| p.parse().ok())
        .unwrap_or(20)
        .clamp(1, 100);
    let data: Vec<Value> = rows
        .into_iter()
        .skip((page - 1) * size)
        .take(size)
        .collect();
    axum::Json(json!({ "success": true, "data": data,
                       "meta": { "page": page, "pageSize": size, "total": total } }))
    .into_response()
}

async fn one(
    AxState(s): AxState<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    coll: Coll,
) -> Response {
    let mut s = s.lock().unwrap();
    count(&mut s, &format!("GET {}/{{id}}", coll.name()));
    if !authorised(&s, &headers) {
        return unauthorised();
    }
    match coll.rows(&s).iter().find(|row| row["id"] == id.as_str()) {
        Some(row) => ok(row.clone()),
        None => refuse(StatusCode::NOT_FOUND, "NOT_FOUND", "Not found", json!([])),
    }
}

async fn numbering(
    AxState(s): AxState<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let s = s.lock().unwrap();
    if !authorised(&s, &headers) {
        return unauthorised();
    }
    if !s.document_types.iter().any(|t| t["id"] == id.as_str()) {
        return refuse(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "Document type not found",
            json!([]),
        );
    }
    match s.numbering.get(&id) {
        Some(rule) => ok(rule.clone()),
        None => refuse(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "Numbering rule not found",
            json!([]),
        ),
    }
}
