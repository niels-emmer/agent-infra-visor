//! HTTP + MCP router for visor: /healthz, /openapi.json, /mcp and the /v1 REST API.

use crate::notify;
use crate::server::VisorServer;
use crate::store::Store;
use agent_infra_kit::args::{self, Args};
use agent_infra_kit::http;
use agent_infra_kit::mcp::RequestAuth;
use agent_infra_kit::openapi::build_openapi;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{any, get, post};
use axum::{middleware, Router};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::StreamableHttpService;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Instant;
use tower::Service;
use tower_http::limit::RequestBodyLimitLayer;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<Store>,
    pub token: Arc<String>,
    pub started: Instant,
    pub openapi: Arc<Value>,
    pub mcp: StreamableHttpService<VisorServer, LocalSessionManager>,
    pub ntfy_url: Option<String>,
    pub ntfy_topic: Option<String>,
}

/// Build the state (openapi document, MCP service) from the store and token.
pub fn build_state(
    store: Arc<Store>,
    token: String,
    public_base_url: &str,
    ntfy_url: Option<String>,
    ntfy_topic: Option<String>,
) -> AppState {
    let server_store = store.clone();
    let server_ntfy_url = ntfy_url.clone();
    let server_ntfy_topic = ntfy_topic.clone();
    let mcp = StreamableHttpService::new(
        move || {
            Ok(VisorServer::new(server_store.clone())
                .with_ntfy(server_ntfy_url.clone(), server_ntfy_topic.clone()))
        },
        Arc::new(LocalSessionManager::default()),
        http::streamable_config(&[]),
    );
    let openapi = build_openapi(
        "visor",
        VERSION,
        "Durable approval broker for agents. MCP (Streamable HTTP, JSON-RPC 2.0) at POST /mcp; everything except GET /healthz requires a bearer token. The x-mcp-tools extension lists the MCP tools and their JSON Schemas.",
        public_base_url,
        &VisorServer::tool_defs(),
        api_paths(),
    );
    AppState {
        store,
        token: Arc::new(token),
        started: Instant::now(),
        openapi: Arc::new(openapi),
        mcp,
        ntfy_url,
        ntfy_topic,
    }
}

/// Build the axum application.
pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/openapi.json", get(openapi_handler))
        .route("/", get(root))
        .route("/mcp", any(mcp_handler))
        .route("/v1/approvals", get(list_approvals).post(create_approval))
        .route("/v1/approvals/{id}", get(get_approval))
        .route("/v1/approvals/{id}/decide", post(decide_approval))
        .route("/v1/approvals/{id}/cancel", post(cancel_approval))
        .route("/v1/approvals/{id}/verify", get(verify_approval))
        .layer(RequestBodyLimitLayer::new(1024 * 1024))
        .layer(middleware::from_fn(http::security_headers))
        .with_state(state)
}

fn api_paths() -> Value {
    json!({
        "/v1/approvals": {
            "get": {
                "summary": "List approvals, newest first (query: status, owner, since, limit)",
                "responses": {"200": {"description": "Approval list"}, "401": {"description": "Unauthorized"}}
            },
            "post": {
                "summary": "Request approval: {action, owner, reason?, detail?, ttl_seconds?}",
                "responses": {"200": {"description": "Pending approval"}, "400": {"description": "Invalid request"}, "401": {"description": "Unauthorized"}}
            }
        },
        "/v1/approvals/{id}": {
            "get": {"summary": "Get one approval by id", "responses": {"200": {"description": "Approval"}, "404": {"description": "Not found"}}}
        },
        "/v1/approvals/{id}/decide": {
            "post": {"summary": "Record a decision: {decision, by, note?}", "responses": {"200": {"description": "Updated approval"}, "400": {"description": "Invalid request or not pending"}, "401": {"description": "Unauthorized"}}}
        },
        "/v1/approvals/{id}/cancel": {
            "post": {"summary": "Cancel a pending approval: {owner}", "responses": {"200": {"description": "Updated approval"}, "400": {"description": "Invalid request or not pending"}, "401": {"description": "Unauthorized"}}}
        },
        "/v1/approvals/{id}/verify": {
            "get": {"summary": "Verify an approval (?action=&detail=)", "responses": {"200": {"description": "Verification result"}, "401": {"description": "Unauthorized"}}}
        }
    })
}

async fn healthz(State(st): State<AppState>) -> Json<Value> {
    Json(http::health_json(VERSION, st.started.elapsed()))
}

async fn openapi_handler(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    Json((*st.openapi).clone()).into_response()
}

async fn root(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    Json(json!({
        "service": "visor",
        "version": VERSION,
        "description": "Durable approval broker for agents",
        "docs": "https://github.com/niels-emmer/agent-infra-visor/blob/main/API.md",
        "mcp": "/mcp",
        "openapi": "/openapi.json",
        "health": "/healthz"
    }))
    .into_response()
}

async fn mcp_handler(
    State(st): State<AppState>,
    headers: HeaderMap,
    mut req: axum::extract::Request,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    req.extensions_mut()
        .insert(RequestAuth("default".to_string()));
    let mut service = st.mcp.clone();
    match service.call(req).await {
        Ok(resp) => resp.into_response(),
        Err(err) => {
            tracing::error!(%err, "mcp service error");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "internal error"})),
            )
                .into_response()
        }
    }
}

fn json_or_error(result: anyhow::Result<Value>) -> Response {
    match result {
        Ok(value) => (StatusCode::OK, Json(value)).into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": err.to_string()})),
        )
            .into_response(),
    }
}

fn bad_request(message: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({"error": message}))).into_response()
}

fn args_from_body(body: &Value) -> Result<Args, Response> {
    body.as_object()
        .cloned()
        .ok_or_else(|| bad_request("request body must be a JSON object"))
}

fn to_anyhow(e: String) -> anyhow::Error {
    anyhow::anyhow!(e)
}

async fn create_approval(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    let args = match args_from_body(&body) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let result = (|| -> anyhow::Result<Value> {
        let action = args::require_str(&args, "action").map_err(to_anyhow)?;
        let owner = args::require_str(&args, "owner").map_err(to_anyhow)?;
        let reason = args::opt_str(&args, "reason").map_err(to_anyhow)?;
        let detail = args::opt_str(&args, "detail").map_err(to_anyhow)?;
        let ttl = args::opt_u64(&args, "ttl_seconds")
            .map_err(to_anyhow)?
            .map(|v| v as i64);
        let created =
            st.store
                .request(&action, &owner, reason.as_deref(), detail.as_deref(), ttl)?;
        let id = created["id"].as_str().unwrap_or_default().to_string();
        notify::spawn_notify(
            st.store.clone(),
            st.ntfy_url.clone(),
            st.ntfy_topic.clone(),
            id,
            action,
            owner,
            reason,
        );
        Ok(created)
    })();
    json_or_error(result)
}

async fn get_approval(
    State(st): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    match st.store.get(&id) {
        Ok(Some(value)) => (StatusCode::OK, Json(value)).into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "approval not found"})),
        )
            .into_response(),
        Err(err) => {
            tracing::error!(%err, "get_approval failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "internal error"})),
            )
                .into_response()
        }
    }
}

#[derive(Deserialize)]
struct ListQuery {
    status: Option<String>,
    owner: Option<String>,
    since: Option<i64>,
    limit: Option<u64>,
}

async fn list_approvals(
    State(st): State<AppState>,
    Query(q): Query<ListQuery>,
    headers: HeaderMap,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    json_or_error(
        st.store
            .list(q.status.as_deref(), q.owner.as_deref(), q.since, q.limit),
    )
}

async fn decide_approval(
    State(st): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    let args = match args_from_body(&body) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let result = (|| -> anyhow::Result<Value> {
        let decision = args::require_str(&args, "decision").map_err(to_anyhow)?;
        let by = args::require_str(&args, "by").map_err(to_anyhow)?;
        let note = args::opt_str(&args, "note").map_err(to_anyhow)?;
        st.store.decide(&id, &decision, &by, note.as_deref())
    })();
    json_or_error(result)
}

async fn cancel_approval(
    State(st): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    let args = match args_from_body(&body) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let result = (|| -> anyhow::Result<Value> {
        let owner = args::require_str(&args, "owner").map_err(to_anyhow)?;
        st.store.cancel(&id, &owner)
    })();
    json_or_error(result)
}

#[derive(Deserialize)]
struct VerifyQuery {
    action: Option<String>,
    detail: Option<String>,
}

async fn verify_approval(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<VerifyQuery>,
    headers: HeaderMap,
) -> Response {
    if !http::authorized(&headers, &st.token) {
        return http::unauthorized();
    }
    json_or_error(
        st.store
            .verify(&id, q.action.as_deref(), q.detail.as_deref()),
    )
}
