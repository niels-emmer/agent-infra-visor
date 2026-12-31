//! ntfy notification tests against a mock axum server.

use agent_infra_kit::sqlite::Db;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::Router;
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use visor::notify::{body, send, topic_url, TITLE};
use visor::store::Store;

#[derive(Clone, Default)]
struct Captured {
    method: String,
    path: String,
    title: Option<String>,
    priority: Option<String>,
    body: String,
}

type Shared = Arc<Mutex<Vec<Captured>>>;

async fn mock_ntfy(State(captured): State<Shared>, headers: HeaderMap, body: String) -> StatusCode {
    captured.lock().unwrap().push(Captured {
        method: "POST".to_string(),
        path: "/visor-test-topic".to_string(),
        title: headers
            .get("title")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string),
        priority: headers
            .get("priority")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string),
        body,
    });
    StatusCode::OK
}

async fn spawn_mock() -> (String, Shared, tokio::task::JoinHandle<()>) {
    let captured: Shared = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route("/visor-test-topic", post(mock_ntfy))
        .with_state(captured.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), captured, handle)
}

#[test]
fn body_carries_id_action_owner_reason_and_never_detail() {
    let text = body("abc-123", "git push origin main", "alice", Some("ship it"));
    assert!(text.contains("id: abc-123"));
    assert!(text.contains("action: git push origin main"));
    assert!(text.contains("owner: alice"));
    assert!(text.contains("reason: ship it"));
    assert!(!text.contains("detail"));
}

#[test]
fn body_truncates_action_and_reason_to_200() {
    let long_action = "a".repeat(500);
    let long_reason = "r".repeat(500);
    let text = body("id1", &long_action, "alice", Some(&long_reason));
    let action_line = text.lines().find(|l| l.starts_with("action: ")).unwrap();
    assert_eq!(action_line.len(), "action: ".len() + 200);
    let reason_line = text.lines().find(|l| l.starts_with("reason: ")).unwrap();
    assert_eq!(reason_line.len(), "reason: ".len() + 200);
}

#[test]
fn topic_url_joins_without_double_slash() {
    assert_eq!(
        topic_url("http://192.0.2.10:8080", "visor-abc"),
        "http://192.0.2.10:8080/visor-abc"
    );
    assert_eq!(
        topic_url("http://192.0.2.10:8080/", "/visor-abc/"),
        "http://192.0.2.10:8080/visor-abc"
    );
}

#[tokio::test]
async fn send_posts_expected_method_path_headers_and_body() {
    let (base, captured, handle) = spawn_mock().await;
    let client = reqwest::Client::new();
    send(
        &client,
        &base,
        "visor-test-topic",
        "abc-123",
        "git push origin main",
        "alice",
        Some("ship it"),
    )
    .await
    .expect("send ok");

    let requests = captured.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    let req = &requests[0];
    assert_eq!(req.method, "POST");
    assert_eq!(req.path, "/visor-test-topic");
    assert_eq!(req.title.as_deref(), Some(TITLE));
    assert_eq!(req.priority.as_deref(), Some("high"));
    assert!(req.body.contains("id: abc-123"));
    assert!(req.body.contains("action: git push origin main"));
    assert!(req.body.contains("owner: alice"));
    assert!(req.body.contains("reason: ship it"));
    assert!(!req.body.contains("detail"));
    handle.abort();
}

#[tokio::test]
async fn send_failure_leaves_notified_false() {
    // Nothing listens on this port: the POST fails.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);

    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path().join("visor.db")).unwrap();
    let store = Store::new(db).unwrap();
    let created = store.request("deploy", "alice", None, None, None).unwrap();
    let id = created["id"].as_str().unwrap().to_string();

    let client = reqwest::Client::new();
    let result = send(
        &client,
        &format!("http://{addr}"),
        "visor-test-topic",
        &id,
        "deploy",
        "alice",
        None,
    )
    .await;
    assert!(result.is_err(), "unreachable ntfy must fail");

    // The request itself succeeded and notified stays false.
    let record = store.get(&id).unwrap().unwrap();
    assert_eq!(record["status"], "pending");
    assert_eq!(record["notified"], false);
}

#[tokio::test]
async fn spawn_notify_marks_notified_on_success() {
    let (base, captured, handle) = spawn_mock().await;
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path().join("visor.db")).unwrap();
    let store = Arc::new(Store::new(db).unwrap());
    let created = store
        .request(
            "deploy",
            "alice",
            Some("ship it"),
            Some("secret detail"),
            None,
        )
        .unwrap();
    let id = created["id"].as_str().unwrap().to_string();

    visor::notify::spawn_notify(
        store.clone(),
        Some(base),
        Some("visor-test-topic".to_string()),
        id.clone(),
        "deploy".to_string(),
        "alice".to_string(),
        Some("ship it".to_string()),
    );

    // Wait for the background task to complete.
    let mut notified = false;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if store.get(&id).unwrap().unwrap()["notified"] == json!(true) {
            notified = true;
            break;
        }
    }
    assert!(
        notified,
        "notified should become true after a successful POST"
    );
    let requests = captured.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    assert!(!requests[0].body.contains("secret detail"));
    handle.abort();
}
