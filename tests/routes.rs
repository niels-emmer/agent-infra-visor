//! HTTP route + auth tests: 401 on every bearer path, open /healthz, 405 on GET/DELETE
//! /mcp, security headers, and the /v1 REST surface.

use agent_infra_kit::sqlite::Db;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;
use visor::app::{build_router, build_state};
use visor::store::Store;

const TOKEN: &str = "test-token-0123456789abcdef";

fn app() -> (axum::Router, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = Db::open(dir.path().join("visor.db")).expect("open db");
    let store = Arc::new(Store::new(db).expect("store"));
    let state = build_state(
        store,
        TOKEN.to_string(),
        "http://192.0.2.10:8796",
        None,
        None,
    );
    (build_router(state), dir)
}

async fn send(
    app: &axum::Router,
    req: Request<Body>,
) -> (StatusCode, Value, axum::http::HeaderMap) {
    let resp = app.clone().oneshot(req).await.expect("response");
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value, headers)
}

fn get(path: &str, token: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().method("GET").uri(path);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    builder.body(Body::empty()).unwrap()
}

fn post_json(path: &str, token: Option<&str>, body: Value) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json");
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    builder.body(Body::from(body.to_string())).unwrap()
}

#[tokio::test]
async fn healthz_is_open_and_has_the_expected_shape() {
    let (app, _dir) = app();
    let (status, body, headers) = send(&app, get("/healthz", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    assert!(body["uptime_s"].is_number());
    assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
    assert_eq!(headers.get("x-frame-options").unwrap(), "DENY");
    assert_eq!(headers.get("referrer-policy").unwrap(), "no-referrer");
}

#[tokio::test]
async fn every_bearer_path_returns_401_without_a_token() {
    let (app, _dir) = app();
    for path in [
        "/",
        "/openapi.json",
        "/v1/approvals",
        "/v1/approvals/abc",
        "/v1/approvals/abc/verify",
    ] {
        let (status, body, _) = send(&app, get(path, None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "GET {path}");
        assert_eq!(body["error"], "unauthorized");
        assert_eq!(
            body["message"],
            "a valid Authorization: Bearer token is required"
        );
    }
    for path in [
        "/v1/approvals",
        "/v1/approvals/abc/decide",
        "/v1/approvals/abc/cancel",
    ] {
        let (status, _, _) = send(&app, post_json(path, None, json!({}))).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "POST {path}");
    }
    // Wrong token is also 401.
    let (status, _, _) = send(&app, get("/openapi.json", Some("wrong-token-0123456789"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn mcp_get_and_delete_are_405_with_a_token() {
    let (app, _dir) = app();
    for method in ["GET", "DELETE"] {
        let req = Request::builder()
            .method(method)
            .uri("/mcp")
            .header("host", "192.0.2.10:8796")
            .header("authorization", format!("Bearer {TOKEN}"))
            .body(Body::empty())
            .unwrap();
        let (status, _, _) = send(&app, req).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{method} /mcp");
    }
    // Without a token, /mcp is 401 (auth runs before the method check).
    let (status, _, _) = send(&app, get("/mcp", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn openapi_lists_paths_and_tool_schemas() {
    let (app, _dir) = app();
    let (status, body, _) = send(&app, get("/openapi.json", Some(TOKEN))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["openapi"], "3.1.0");
    assert_eq!(body["info"]["title"], "visor");
    for path in [
        "/healthz",
        "/mcp",
        "/v1/approvals",
        "/v1/approvals/{id}",
        "/v1/approvals/{id}/decide",
        "/v1/approvals/{id}/cancel",
        "/v1/approvals/{id}/verify",
    ] {
        assert!(body["paths"][path].is_object(), "missing path {path}");
    }
    let tools = body["x-mcp-tools"].as_array().expect("x-mcp-tools");
    assert_eq!(tools.len(), 8);
    let names: Vec<&str> = tools
        .iter()
        .map(|t| t["name"].as_str().unwrap_or(""))
        .collect();
    for name in [
        "help",
        "request_approval",
        "get_approval",
        "await_approval",
        "list_approvals",
        "decide_approval",
        "cancel_approval",
        "verify_approval",
    ] {
        assert!(names.contains(&name), "missing tool {name}");
    }
    let request = tools
        .iter()
        .find(|t| t["name"] == "request_approval")
        .unwrap();
    assert!(request["inputSchema"]["properties"]["action"].is_object());
    assert_eq!(
        request["inputSchema"]["required"],
        json!(["action", "owner"])
    );
}

#[tokio::test]
async fn root_returns_service_info() {
    let (app, _dir) = app();
    let (status, body, _) = send(&app, get("/", Some(TOKEN))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["service"], "visor");
    assert_eq!(body["mcp"], "/mcp");
    assert_eq!(body["openapi"], "/openapi.json");
}

#[tokio::test]
async fn rest_approval_lifecycle() {
    let (app, _dir) = app();

    let (status, created, _) = send(
        &app,
        post_json(
            "/v1/approvals",
            Some(TOKEN),
            json!({"action": "git push origin main", "owner": "alice", "reason": "ship it", "detail": "branch: main"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(created["status"], "pending");
    let id = created["id"].as_str().unwrap().to_string();

    let (status, record, _) = send(&app, get(&format!("/v1/approvals/{id}"), Some(TOKEN))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(record["action"], "git push origin main");

    let (status, listed, _) = send(&app, get("/v1/approvals?status=pending", Some(TOKEN))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listed["count"], 1);

    let (status, decided, _) = send(
        &app,
        post_json(
            &format!("/v1/approvals/{id}/decide"),
            Some(TOKEN),
            json!({"decision": "approved", "by": "niels"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(decided["status"], "approved");

    let (status, verified, _) = send(
        &app,
        get(
            &format!("/v1/approvals/{id}/verify?action=git%20push%20origin%20main&detail=branch%3A%20main"),
            Some(TOKEN),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(verified["approved"], true);
    assert_eq!(verified["fingerprint_match"], true);

    // Unknown id → 404.
    let (status, _, _) = send(&app, get("/v1/approvals/nope", Some(TOKEN))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Invalid body → 400.
    let (status, _, _) = send(
        &app,
        post_json("/v1/approvals", Some(TOKEN), json!({"owner": "alice"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn rest_cancel_requires_the_owner() {
    let (app, _dir) = app();
    let (_, created, _) = send(
        &app,
        post_json(
            "/v1/approvals",
            Some(TOKEN),
            json!({"action": "delete bucket", "owner": "alice"}),
        ),
    )
    .await;
    let id = created["id"].as_str().unwrap().to_string();

    let (status, body, _) = send(
        &app,
        post_json(
            &format!("/v1/approvals/{id}/cancel"),
            Some(TOKEN),
            json!({"owner": "bob"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().unwrap_or("").contains("not owned"));

    let (status, body, _) = send(
        &app,
        post_json(
            &format!("/v1/approvals/{id}/cancel"),
            Some(TOKEN),
            json!({"owner": "alice"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "cancelled");
}
