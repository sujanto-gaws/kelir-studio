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
    /// Every request as it came, `GET /api/v1/auth/me`.
    pub requests: Vec<String>,
    /// What `GET /auth/me` grants.
    pub permissions: Vec<String>,
    /// `/auth/me`'s `tokenExpiresAt`, where this Kelir has the member
    /// (Kelir #1182): `null` for a person, a time for an API token.
    pub token_expires_at: Option<Value>,
    pub roles: Vec<String>,
    pub departments: Vec<String>,
    /// User ids the users' routes know, `u-<username>`, besides the caller's.
    pub user_ids: Vec<String>,
    /// Whether definition writes know `?dryRun=true`. `v1.0.0` does not, and
    /// there the stub, like it, stores the write.
    pub dry_run: bool,
    /// Whether the OpenAPI document says so; set apart from `dry_run` only to
    /// test a target that is wrong about itself.
    pub dry_run_documented: bool,
    /// Keys whose revisions were all deleted: Kelir answers a create with 409.
    pub retired_keys: Vec<String>,
    /// Whether a form can be deprecated. `v1.0.0` has no route for it.
    pub form_deprecation: bool,
    /// Document types with documents that pinned no form.
    pub unpinned: Vec<String>,
    /// Details a save is refused with, for every save.
    pub refuse_saves: Option<Value>,
    /// Where a run is cut short, by the number of the write.
    pub fault: Option<(usize, Fault)>,
    /// Runs after each stored write, with its number: what someone else does
    /// to the tenant meanwhile.
    pub after_write: Option<AfterWrite>,
    /// Definition writes stored.
    pub writes: usize,
    issued: usize,
}

pub type AfterWrite = Box<dyn FnMut(&mut State, usize) + Send>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fault {
    /// Kelir fails and stores nothing.
    Before,
    /// Kelir stores the write, and the caller never hears.
    After,
}

impl State {
    /// `updatedAt` of the write under way: a new time for each.
    fn now(&self) -> Value {
        json!(format!("2026-12-02T00:00:{:02}Z", self.writes % 60))
    }

    fn fails(&self, at: Fault) -> bool {
        self.fault == Some((self.writes + usize::from(at == Fault::Before), at))
    }

    fn stored(&mut self) {
        if let Some(mut f) = self.after_write.take() {
            f(self, self.writes);
            self.after_write = Some(f);
        }
    }
}

fn unavailable() -> Response {
    refuse(
        StatusCode::SERVICE_UNAVAILABLE,
        "UNAVAILABLE",
        "Try later",
        json!([]),
    )
}

impl State {
    /// A tenant holding one app, `PR`, and a few rows that are not its own.
    pub fn fixture() -> State {
        let mut s = State {
            version: "1.0.2".into(),
            users: vec![(Some("ACME".into()), "andi".into(), "secret".into())],
            multi_tenant: true,
            permissions: [
                "rad:form:read",
                "workflow:definition:read",
                "document-type:read",
                "rad:list:read",
                "rad:menu:read",
            ]
            .map(String::from)
            .to_vec(),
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

/// The fixture as the signed-in account (`u-1`) published it, its document
/// type on the latest form, and no draft.
pub fn ours() -> State {
    let mut s = State::fixture();
    s.forms.retain(|f| f["status"] != "DRAFT");
    for row in s.forms.iter_mut().chain(&mut s.workflows) {
        row["publishedBy"] = json!("u-1");
    }
    s.document_types[0]["formId"] = json!("f-5");
    s.permissions.extend(GRANTS.map(String::from));
    s
}

/// Every grant the app's writes and the tenant checks need.
pub const GRANTS: [&str; 17] = [
    "rad:form:create",
    "rad:form:update",
    "rad:form:publish",
    "rad:form:deprecate",
    "workflow:definition:deprecate",
    "workflow:definition:create",
    "workflow:definition:update",
    "workflow:definition:publish",
    "document-type:create",
    "document-type:update",
    "rad:list:create",
    "rad:list:update",
    "rad:menu:create",
    "rad:menu:update",
    "identity:role:read",
    "identity:user:read",
    "organization:department:read",
];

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
                let record = {
                    let shared = shared.clone();
                    move |req: axum::extract::Request, next: axum::middleware::Next| {
                        let line = format!("{} {}", req.method(), req.uri().path());
                        shared.lock().unwrap().requests.push(line);
                        next.run(req)
                    }
                };
                let app = router(shared).layer(axum::middleware::from_fn(record));
                axum::serve(listener, app).await.expect("serve");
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
        .route("/api/docs/openapi.json", get(open_api))
        .route("/api/v1/identity/roles", get(roles))
        .route("/api/v1/identity/users", get(users))
        .route("/api/v1/identity/users/{id}", get(user))
        .route("/api/v1/organization/departments", get(departments))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/refresh", post(refresh))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/auth/me", get(me))
        .route(
            "/api/v1/rad/forms",
            get(|s, h, q| listing(s, h, q, Coll::Forms))
                .post(|s, h, q, b| save(s, h, q, b, Coll::Forms, None, true)),
        )
        .route(
            "/api/v1/rad/forms/{id}",
            get(|s, h, p| one(s, h, p, Coll::Forms)).put(|s, h, Path(id): Path<String>, q, b| {
                save(s, h, q, b, Coll::Forms, Some(id), false)
            }),
        )
        .route(
            "/api/v1/rad/forms/{id}/revisions",
            post(|s, h, Path(id): Path<String>, q, b| {
                save(s, h, q, b, Coll::Forms, Some(id), true)
            }),
        )
        .route(
            "/api/v1/workflow/definitions",
            get(|s, h, q| listing(s, h, q, Coll::Workflows))
                .post(|s, h, q, b| save(s, h, q, b, Coll::Workflows, None, true)),
        )
        .route(
            "/api/v1/workflow/definitions/{id}",
            get(|s, h, p| one(s, h, p, Coll::Workflows)).put(
                |s, h, Path(id): Path<String>, q, b| {
                    save(s, h, q, b, Coll::Workflows, Some(id), false)
                },
            ),
        )
        .route(
            "/api/v1/workflow/definitions/{id}/revisions",
            post(|s, h, Path(id): Path<String>, q, b| {
                save(s, h, q, b, Coll::Workflows, Some(id), true)
            }),
        )
        .route(
            "/api/v1/rad/lists",
            get(|s, h, q| listing(s, h, q, Coll::Lists))
                .post(|s, h, b| put_in_place(s, h, b, Coll::Lists, None)),
        )
        .route(
            "/api/v1/rad/lists/{id}",
            get(|s, h, p| one(s, h, p, Coll::Lists)).put(|s, h, Path(id): Path<String>, b| {
                put_in_place(s, h, b, Coll::Lists, Some(id))
            }),
        )
        .route(
            "/api/v1/document-types",
            get(|s, h, q| listing(s, h, q, Coll::Types))
                .post(|s, h, b| put_in_place(s, h, b, Coll::Types, None)),
        )
        .route(
            "/api/v1/document-types/{id}",
            get(|s, h, p| one(s, h, p, Coll::Types)).put(|s, h, Path(id): Path<String>, b| {
                put_in_place(s, h, b, Coll::Types, Some(id))
            }),
        )
        .route(
            "/api/v1/document-types/{id}/numbering-rule",
            get(numbering).put(set_rule).delete(clear_rule),
        )
        .route(
            "/api/v1/rad/forms/{id}/publish",
            post(|s, h, p| go_live(s, h, p, Coll::Forms)),
        )
        .route(
            "/api/v1/rad/forms/{id}/deprecate",
            post(|s, h, p| deprecate(s, h, p, Coll::Forms)),
        )
        .route(
            "/api/v1/workflow/definitions/{id}/deprecation",
            post(|s, h, p| deprecate(s, h, p, Coll::Workflows)),
        )
        .route(
            "/api/v1/workflow/definitions/{id}/publication",
            post(|s, h, p| go_live(s, h, p, Coll::Workflows)),
        )
        .route(
            "/api/v1/rad/menus",
            get(|s, h, q| listing(s, h, q, Coll::Menus))
                .post(|s, h, b| put_in_place(s, h, b, Coll::Menus, None)),
        )
        .route(
            "/api/v1/rad/menus/{id}",
            get(|s, h, p| one(s, h, p, Coll::Menus)).put(|s, h, Path(id): Path<String>, b| {
                put_in_place(s, h, b, Coll::Menus, Some(id))
            }),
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
    let mut me = json!({ "id": "u-1", "username": "andi", "displayName": "Andi", "email": "andi@example.com",
               "roles": ["DEVELOPER"],
               "permissions": s.permissions });
    if let Some(at) = &s.token_expires_at {
        me["tokenExpiresAt"] = at.clone();
    }
    ok(me)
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

    fn rows_mut(self, s: &mut State) -> &mut Vec<Value> {
        match self {
            Coll::Forms => &mut s.forms,
            Coll::Workflows => &mut s.workflows,
            Coll::Lists => &mut s.lists,
            Coll::Types => &mut s.document_types,
            Coll::Menus => &mut s.menus,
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
    let search = q.get("search").map(|s| s.to_lowercase());
    let rows: Vec<Value> = coll
        .rows(&s)
        .iter()
        .filter(|row| {
            search.as_ref().is_none_or(|term| {
                [
                    "formKey",
                    "workflowKey",
                    "listKey",
                    "typeCode",
                    "title",
                    "name",
                ]
                .iter()
                .filter_map(|f| row[*f].as_str())
                .any(|v| v.to_lowercase().contains(term))
            })
        })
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

async fn open_api(AxState(s): AxState<Shared>) -> Response {
    let s = s.lock().unwrap();
    let write = || {
        if s.dry_run_documented {
            json!({ "parameters": [ { "name": "dryRun", "in": "query", "required": false } ] })
        } else {
            json!({})
        }
    };
    let mut paths = serde_json::Map::new();
    for base in ["/api/v1/rad/forms", "/api/v1/workflow/definitions"] {
        paths.insert(base.into(), json!({ "get": {}, "post": write() }));
        paths.insert(
            format!("{base}/{{id}}"),
            json!({ "get": {}, "put": write() }),
        );
        paths.insert(
            format!("{base}/{{id}}/revisions"),
            json!({ "post": write() }),
        );
    }
    if s.form_deprecation {
        paths.insert(
            "/api/v1/rad/forms/{id}/deprecate".into(),
            json!({ "post": {} }),
        );
    }
    axum::Json(json!({ "openapi": "3.1.0", "paths": paths })).into_response()
}

fn codes(s: &State, headers: &HeaderMap, of: &[String], field: &str) -> Response {
    if !authorised(s, headers) {
        return unauthorised();
    }
    let data: Vec<Value> = of.iter().map(|code| json!({ field: code })).collect();
    axum::Json(json!({ "success": true, "data": data,
                       "meta": { "page": 1, "pageSize": 100, "total": of.len() } }))
    .into_response()
}

async fn roles(AxState(s): AxState<Shared>, headers: HeaderMap) -> Response {
    let mut s = s.lock().unwrap();
    count(&mut s, "GET /identity/roles");
    codes(&s, &headers, &s.roles, "roleCode")
}

async fn departments(AxState(s): AxState<Shared>, headers: HeaderMap) -> Response {
    let s = s.lock().unwrap();
    codes(&s, &headers, &s.departments, "departmentCode")
}

async fn users(
    AxState(s): AxState<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let mut s = s.lock().unwrap();
    count(&mut s, "GET /identity/users");
    if !authorised(&s, &headers) {
        return unauthorised();
    }
    let term = q.get("search").cloned().unwrap_or_default().to_lowercase();
    let data: Vec<Value> = s
        .user_ids
        .iter()
        .map(|id| json!({ "id": id, "username": id.trim_start_matches("u-") }))
        .filter(|u| {
            u["username"]
                .as_str()
                .unwrap_or("")
                .to_lowercase()
                .contains(&term)
        })
        .collect();
    let total = data.len();
    axum::Json(json!({ "success": true, "data": data,
                       "meta": { "page": 1, "pageSize": 100, "total": total } }))
    .into_response()
}

async fn user(AxState(s): AxState<Shared>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    let s = s.lock().unwrap();
    if !authorised(&s, &headers) {
        return unauthorised();
    }
    if s.user_ids.contains(&id) {
        return ok(json!({ "id": id }));
    }
    refuse(
        StatusCode::NOT_FOUND,
        "NOT_FOUND",
        "User not found",
        json!([]),
    )
}

/// A form or workflow write: a create, a draft's update, or (`id` and `adds`)
/// a new revision. Stored unless the target knows `?dryRun=true`.
async fn save(
    AxState(s): AxState<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    axum::Json(body): axum::Json<Value>,
    coll: Coll,
    id: Option<String>,
    adds: bool,
) -> Response {
    let mut s = s.lock().unwrap();
    let dry = q.get("dryRun").is_some_and(|v| v == "true");
    let what = match (&id, adds) {
        (None, _) => "create",
        (_, true) => "revise",
        (_, false) => "update",
    };
    let mark = if dry { " (dry)" } else { "" };
    count(&mut s, &format!("{what} {}{mark}", coll.name()));
    if !authorised(&s, &headers) {
        return unauthorised();
    }
    let (key, number) = match coll {
        Coll::Forms => ("formKey", "revision"),
        _ => ("workflowKey", "version"),
    };
    // `deny_unknown_fields`: only a create takes the key.
    if id.is_some() == body.get(key).is_some() {
        return refuse(
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_ERROR",
            "Validation failed",
            json!([ { "path": key, "rule": "unknown", "code": "UNKNOWN_FIELD",
                      "message": "unexpected or missing key" } ]),
        );
    }
    let base = match &id {
        None => None,
        Some(id) => match coll.rows(&s).iter().find(|r| r["id"] == id.as_str()) {
            Some(row) => Some(row.clone()),
            None => return refuse(StatusCode::NOT_FOUND, "NOT_FOUND", "Not found", json!([])),
        },
    };
    let name = body
        .get(key)
        .or(base.as_ref().map(|b| &b[key]))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let newest = coll
        .rows(&s)
        .iter()
        .filter(|r| r[key] == name.as_str())
        .filter_map(|r| r[number].as_i64())
        .max();
    if id.is_none() && (newest.is_some() || s.retired_keys.contains(&name)) {
        return refuse(
            StatusCode::CONFLICT,
            "CONFLICT",
            &format!("`{name}` already exists"),
            json!([]),
        );
    }
    if let Some(details) = s.refuse_saves.clone() {
        return refuse(
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_ERROR",
            "Validation failed",
            details,
        );
    }
    if dry && s.dry_run {
        let dead: Vec<Value> = body["definition"]["transitions"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(i, t)| Some((i, t["allowedBy"].as_str()?.strip_prefix("ROLE:")?)))
            .filter(|(_, role)| !s.roles.iter().any(|r| r == role))
            .map(|(i, role)| {
                json!({ "path": format!("definition.transitions.{i}.allowedBy"), "rule": "liveRole",
                        "code": "ROLE_NOT_LIVE", "message": format!("`{role}` is not a live role") })
            })
            .collect();
        return ok(
            json!({ "valid": true, "publishable": dead.is_empty(), "publishDetails": dead }),
        );
    }
    if !adds && base.as_ref().is_some_and(|b| b["status"] != "DRAFT") {
        return refuse(
            StatusCode::UNPROCESSABLE_ENTITY,
            "VALIDATION_ERROR",
            "Validation failed",
            json!([ { "path": "status", "rule": "immutable", "code": "NOT_A_DRAFT",
                      "message": "a published revision does not change" } ]),
        );
    }
    if s.fails(Fault::Before) {
        return unavailable();
    }
    s.writes += 1;
    let mut row = base.unwrap_or_else(|| json!({ key: name, "createdAt": s.now() }));
    row["updatedAt"] = s.now();
    for (field, value) in body.as_object().into_iter().flatten() {
        row[field] = value.clone();
    }
    if adds {
        row["id"] = json!(format!("{}-{}", coll.name(), coll.rows(&s).len() + 1));
        row[number] = json!(newest.unwrap_or(0) + 1);
        row["status"] = json!("DRAFT");
        row["publishedBy"] = Value::Null;
        coll.rows_mut(&mut s).push(row.clone());
        let lost = s.fails(Fault::After);
        s.stored();
        if lost {
            return unavailable();
        }
        return (
            StatusCode::CREATED,
            axum::Json(json!({ "success": true, "data": row })),
        )
            .into_response();
    }
    for r in coll.rows_mut(&mut s) {
        if r["id"] == row["id"] {
            *r = row.clone();
        }
    }
    let lost = s.fails(Fault::After);
    s.stored();
    if lost {
        return unavailable();
    }
    ok(row)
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
        Some(row) => {
            let mut row = row.clone();
            if let Some(definition) = row.get_mut("definition") {
                *definition = jsonb(definition);
            }
            ok(row)
        }
        None => refuse(StatusCode::NOT_FOUND, "NOT_FOUND", "Not found", json!([])),
    }
}

/// A value as PostgreSQL's `jsonb` gives it back: each object's members by
/// length of name and then by bytes, whatever order they were stored in.
fn jsonb(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut members: Vec<_> = map.iter().collect();
            members.sort_by_key(|(name, _)| (name.len(), name.as_bytes().to_vec()));
            members
                .into_iter()
                .map(|(name, member)| (name.clone(), jsonb(member)))
                .collect()
        }
        Value::Array(items) => items.iter().map(jsonb).collect(),
        other => other.clone(),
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

fn invalid(path: &str, code: &str) -> Response {
    refuse(
        StatusCode::UNPROCESSABLE_ENTITY,
        "VALIDATION_ERROR",
        "Validation failed",
        json!([ { "path": path, "rule": "r", "code": code, "message": "refused" } ]),
    )
}

/// Ends a stored write: counted, then whoever meddles, then the answer.
fn answer(s: &mut State, status: StatusCode, row: Value) -> Response {
    let lost = s.fails(Fault::After);
    s.stored();
    if lost {
        return unavailable();
    }
    if status == StatusCode::NO_CONTENT {
        return status.into_response();
    }
    (status, axum::Json(json!({ "success": true, "data": row }))).into_response()
}

/// Kelir's publish of a form or workflow: a draft only, by the caller.
async fn go_live(
    AxState(s): AxState<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    coll: Coll,
) -> Response {
    let mut s = s.lock().unwrap();
    count(&mut s, &format!("publish {}", coll.name()));
    if !authorised(&s, &headers) {
        return unauthorised();
    }
    let Some(at) = coll.rows(&s).iter().position(|r| r["id"] == id.as_str()) else {
        return refuse(StatusCode::NOT_FOUND, "NOT_FOUND", "Not found", json!([]));
    };
    if coll.rows(&s)[at]["status"] != "DRAFT" {
        return refuse(StatusCode::CONFLICT, "CONFLICT", "only a draft", json!([]));
    }
    if s.fails(Fault::Before) {
        return unavailable();
    }
    s.writes += 1;
    let now = s.now();
    let row = &mut coll.rows_mut(&mut s)[at];
    row["status"] = json!(match coll {
        Coll::Forms => "PUBLISHED",
        _ => "ACTIVE",
    });
    row["publishedBy"] = json!("u-1");
    row["publishedAt"] = now.clone();
    row["updatedAt"] = now;
    let row = row.clone();
    answer(&mut s, StatusCode::OK, row)
}

async fn deprecate(
    AxState(s): AxState<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    coll: Coll,
) -> Response {
    let mut s = s.lock().unwrap();
    count(&mut s, &format!("deprecate {}", coll.name()));
    if matches!(coll, Coll::Forms) && !s.form_deprecation {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !authorised(&s, &headers) {
        return unauthorised();
    }
    let Some(at) = coll.rows(&s).iter().position(|r| r["id"] == id.as_str()) else {
        return refuse(StatusCode::NOT_FOUND, "NOT_FOUND", "Not found", json!([]));
    };
    let status = coll.rows(&s)[at]["status"].clone();
    if status == "DRAFT" || status == "DEPRECATED" {
        return refuse(StatusCode::CONFLICT, "CONFLICT", "not live", json!([]));
    }
    if s.fails(Fault::Before) {
        return unavailable();
    }
    s.writes += 1;
    let now = s.now();
    let row = &mut coll.rows_mut(&mut s)[at];
    row["status"] = json!("DEPRECATED");
    row["updatedAt"] = now;
    let row = row.clone();
    answer(&mut s, StatusCode::OK, row)
}

/// A create or update of a kind without revisions. Like Kelir's, an update
/// leaves alone what is not sent, clears what is sent as `null`, and refuses a
/// field it does not know.
async fn put_in_place(
    AxState(s): AxState<Shared>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
    coll: Coll,
    id: Option<String>,
) -> Response {
    let mut s = s.lock().unwrap();
    let what = if id.is_some() { "update" } else { "create" };
    count(&mut s, &format!("{what} {}", coll.name()));
    if !authorised(&s, &headers) {
        return unauthorised();
    }
    let (key, new) = match coll {
        Coll::Lists => (
            "listKey",
            json!({ "listKey": null, "title": null, "entityId": null, "defaultSort": null,
                    "pageSize": 20, "status": "ACTIVE", "columns": [], "filters": [] }),
        ),
        Coll::Menus => (
            "menuKey",
            json!({ "menuKey": null, "label": null, "icon": null, "parentMenuId": null,
                    "routePath": null, "requiredPermission": null, "sortOrder": 0, "isEnabled": true }),
        ),
        _ => (
            "typeCode",
            json!({ "typeCode": null, "name": null, "description": null, "category": null,
                    "formId": null, "listId": null, "defaultSecurityLevel": "INTERNAL",
                    "retentionPolicyId": null, "targetEntityType": null, "status": "ACTIVE",
                    "workflows": [] }),
        ),
    };
    let mut body = body;
    let expected = body
        .as_object_mut()
        .and_then(|b| b.remove("expectedWorkflows"));
    if let Some(unknown) = body
        .as_object()
        .into_iter()
        .flat_map(|b| b.keys())
        .find(|f| new.get(*f).is_none() || (id.is_some() && *f == key))
    {
        return invalid(unknown, "UNKNOWN_FIELD");
    }
    let before = match &id {
        None => {
            if coll.rows(&s).iter().any(|r| r[key] == body[key]) {
                return match coll {
                    Coll::Menus => invalid("menuKey", "DUPLICATE"),
                    _ => refuse(StatusCode::CONFLICT, "CONFLICT", "in use", json!([])),
                };
            }
            None
        }
        Some(id) => match coll.rows(&s).iter().find(|r| r["id"] == id.as_str()) {
            Some(row) => Some(row.clone()),
            None => return refuse(StatusCode::NOT_FOUND, "NOT_FOUND", "Not found", json!([])),
        },
    };
    let old = before.clone().unwrap_or_else(|| new.clone());
    if matches!(coll, Coll::Types) {
        if id.is_some() && expected.as_ref().is_some_and(|e| *e != old["workflows"]) {
            return refuse(
                StatusCode::CONFLICT,
                "DOCUMENT_TYPE_WORKFLOWS_CHANGED",
                "the bindings changed",
                json!([]),
            );
        }
        // Only a reference that changes is checked.
        let live = |rows: &[Value], id: &Value, status: &str| {
            rows.iter().any(|r| r["id"] == *id && r["status"] == status)
        };
        if let Some(form) = body.get("formId").filter(|f| **f != old["formId"]) {
            if !form.is_null() && !live(&s.forms, form, "PUBLISHED") {
                return invalid("formId", "NOT_PUBLISHED");
            }
            if old["typeCode"]
                .as_str()
                .is_some_and(|t| s.unpinned.iter().any(|u| u == t))
            {
                return invalid("formId", "DOCUMENTS_WITHOUT_A_PINNED_FORM");
            }
        }
        for b in body["workflows"].as_array().into_iter().flatten() {
            let id = &b["workflowDefinitionId"];
            if !live(&s.workflows, id, "ACTIVE") {
                return invalid("workflows.0.workflowDefinitionId", "NOT_ACTIVE");
            }
        }
    }
    if let Some(parent) = body.get("parentMenuId").filter(|p| !p.is_null())
        && !s.menus.iter().any(|m| m["id"] == *parent)
    {
        return invalid("parentMenuId", "NOT_FOUND");
    }
    if s.fails(Fault::Before) {
        return unavailable();
    }
    s.writes += 1;
    let mut row = old;
    for (field, value) in body.as_object().into_iter().flatten() {
        row[field] = value.clone();
    }
    for b in row["workflows"].as_array_mut().into_iter().flatten() {
        for f in ["conditionExpression", "validFrom", "validTo"] {
            if b.get(f).is_none() {
                b[f] = Value::Null;
            }
        }
    }
    if let Some(bindings) = row.get_mut("workflows").and_then(Value::as_array_mut) {
        bindings.sort_by_key(|b| b["priority"].as_i64());
    }
    row["updatedAt"] = s.now();
    let status = if before.is_some() {
        for r in coll.rows_mut(&mut s) {
            if r["id"] == row["id"] {
                *r = row.clone();
            }
        }
        StatusCode::OK
    } else {
        row["id"] = json!(format!("{}-{}", coll.name(), coll.rows(&s).len() + 1));
        row["createdAt"] = row["updatedAt"].clone();
        if matches!(coll, Coll::Menus) {
            row["source"] = json!("CONFIG");
        }
        coll.rows_mut(&mut s).push(row.clone());
        StatusCode::CREATED
    };
    answer(&mut s, status, row)
}

async fn set_rule(
    AxState(s): AxState<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    let mut s = s.lock().unwrap();
    count(&mut s, "set rule");
    if !authorised(&s, &headers) {
        return unauthorised();
    }
    if !body["ruleTemplate"]
        .as_str()
        .is_some_and(|t| t.contains("{sequence}"))
    {
        return invalid("ruleTemplate", "NO_SEQUENCE");
    }
    if s.fails(Fault::Before) {
        return unavailable();
    }
    s.writes += 1;
    // The counter is the tenant's, and stays.
    let next = s
        .numbering
        .get(&id)
        .map_or(json!(1), |r| r["nextSequence"].clone());
    let mut rule = body;
    rule["documentTypeId"] = json!(id);
    rule["nextSequence"] = next;
    rule["isActive"] = json!(true);
    s.numbering.insert(id, rule.clone());
    answer(&mut s, StatusCode::OK, rule)
}

async fn clear_rule(
    AxState(s): AxState<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let mut s = s.lock().unwrap();
    count(&mut s, "clear rule");
    if !authorised(&s, &headers) {
        return unauthorised();
    }
    if !s.numbering.contains_key(&id) {
        return refuse(StatusCode::NOT_FOUND, "NOT_FOUND", "Not found", json!([]));
    }
    if s.fails(Fault::Before) {
        return unavailable();
    }
    s.writes += 1;
    s.numbering.remove(&id);
    answer(&mut s, StatusCode::NO_CONTENT, Value::Null)
}
