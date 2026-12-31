//! MCP dispatch-layer integration tests (real SQLite, no mocks).

use agent_infra_kit::sqlite::Db;
use rmcp::model::CallToolResult;
use rmcp::ServerHandler;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::sync::Arc;
use visor::server::{VisorServer, HELP};
use visor::store::Store;

fn server() -> (VisorServer, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = Db::open(dir.path().join("visor.db")).expect("open db");
    let store = Arc::new(Store::new(db).expect("store"));
    (VisorServer::new(store), dir)
}

fn as_args(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

fn structured(result: CallToolResult) -> Value {
    result
        .structured_content
        .unwrap_or_else(|| json!({"error": "no structured content"}))
}

#[test]
fn tool_defs_cover_the_public_surface() {
    let names: BTreeSet<String> = VisorServer::tool_defs()
        .iter()
        .map(|t| t.name.to_string())
        .collect();
    let expected: BTreeSet<String> = [
        "help",
        "request_approval",
        "get_approval",
        "await_approval",
        "list_approvals",
        "decide_approval",
        "cancel_approval",
        "verify_approval",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(names, expected);
}

#[test]
fn usage_contract_triggers_are_present() {
    let (server, _dir) = server();
    let instructions = server
        .get_info()
        .instructions
        .expect("server instructions set");
    for phrase in [
        "BEFORE a risky or irreversible action",
        "await_approval",
        "verify_approval",
        "Never put secrets",
        "too_many_pending",
    ] {
        assert!(
            instructions.contains(phrase),
            "instructions missing {phrase:?}: {instructions}"
        );
    }

    let defs = VisorServer::tool_defs();
    let desc = |name: &str| {
        defs.iter()
            .find(|t| t.name == name)
            .and_then(|t| t.description.as_deref())
            .unwrap_or("")
            .to_string()
    };
    assert!(desc("request_approval").contains("BEFORE a risky or irreversible action"));
    assert!(desc("request_approval").contains("Never put secrets"));
    assert!(desc("await_approval").contains("INSTEAD of polling"));
    assert!(desc("verify_approval").contains("prove the exact action was approved"));
    assert!(desc("decide_approval").contains("human decision path"));
    assert!(desc("cancel_approval").contains("owner must match"));

    assert!(HELP.contains("## When to use"));
    assert!(HELP.contains("## Tool flow"));
    assert!(HELP.contains("## Rules"));
    assert!(HELP.contains("BEFORE a risky or irreversible action"));
    assert!(HELP.contains("Never put secrets"));
}

#[tokio::test]
async fn dispatch_request_get_decide_verify() {
    let (server, _dir) = server();

    let help = structured(server.dispatch("help", &as_args(json!({}))).await);
    assert!(help["help"].as_str().unwrap_or("").contains("visor"));

    let created = structured(
        server
            .dispatch(
                "request_approval",
                &as_args(json!({
                    "action": "git push origin main",
                    "owner": "alice",
                    "reason": "ship it",
                    "detail": "branch: main"
                })),
            )
            .await,
    );
    assert_eq!(created["status"], "pending");
    assert_eq!(created["notified"], false);
    let id = created["id"].as_str().unwrap().to_string();

    let record = structured(
        server
            .dispatch("get_approval", &as_args(json!({"id": id})))
            .await,
    );
    assert_eq!(record["action"], "git push origin main");
    assert_eq!(record["detail"], "branch: main");
    assert_eq!(record["status"], "pending");

    let listed = structured(server.dispatch("list_approvals", &as_args(json!({}))).await);
    assert_eq!(listed["count"], 1);

    let decided = structured(
        server
            .dispatch(
                "decide_approval",
                &as_args(json!({"id": id, "decision": "approved", "by": "niels", "note": "ok"})),
            )
            .await,
    );
    assert_eq!(decided["status"], "approved");
    assert_eq!(decided["decided_by"], "niels");

    let verified = structured(
        server
            .dispatch(
                "verify_approval",
                &as_args(
                    json!({"id": id, "action": "git push origin main", "detail": "branch: main"}),
                ),
            )
            .await,
    );
    assert_eq!(verified["approved"], true);
    assert_eq!(verified["fingerprint_match"], true);

    let mismatch = structured(
        server
            .dispatch(
                "verify_approval",
                &as_args(json!({"id": id, "action": "git push origin main --force"})),
            )
            .await,
    );
    assert_eq!(mismatch["approved"], false);
    assert_eq!(mismatch["fingerprint_match"], false);
}

#[tokio::test]
async fn dispatch_cancel_and_errors_are_structured() {
    let (server, _dir) = server();
    let created = structured(
        server
            .dispatch(
                "request_approval",
                &as_args(json!({"action": "delete bucket", "owner": "alice"})),
            )
            .await,
    );
    let id = created["id"].as_str().unwrap().to_string();

    let wrong_owner = structured(
        server
            .dispatch(
                "cancel_approval",
                &as_args(json!({"id": id, "owner": "bob"})),
            )
            .await,
    );
    assert!(wrong_owner["error"]
        .as_str()
        .unwrap_or("")
        .contains("not owned"));

    let cancelled = structured(
        server
            .dispatch(
                "cancel_approval",
                &as_args(json!({"id": id, "owner": "alice"})),
            )
            .await,
    );
    assert_eq!(cancelled["status"], "cancelled");

    let again = structured(
        server
            .dispatch(
                "cancel_approval",
                &as_args(json!({"id": id, "owner": "alice"})),
            )
            .await,
    );
    assert!(again["error"]
        .as_str()
        .unwrap_or("")
        .contains("not_pending"));

    let unknown = server.dispatch("nope", &as_args(json!({}))).await;
    assert_eq!(unknown.is_error, Some(true));
    assert!(structured(unknown)["error"]
        .as_str()
        .unwrap_or("")
        .contains("unknown tool"));

    let bad = structured(
        server
            .dispatch("request_approval", &as_args(json!({"owner": "alice"})))
            .await,
    );
    assert!(bad["error"].as_str().unwrap_or("").contains("action"));

    let bad_ttl = structured(
        server
            .dispatch(
                "request_approval",
                &as_args(json!({"action": "deploy", "owner": "alice", "ttl_seconds": 3})),
            )
            .await,
    );
    assert!(bad_ttl["error"]
        .as_str()
        .unwrap_or("")
        .contains("ttl_seconds"));

    let missing = structured(
        server
            .dispatch("get_approval", &as_args(json!({"id": "nope"})))
            .await,
    );
    assert!(missing["error"]
        .as_str()
        .unwrap_or("")
        .contains("approval not found"));
}

#[tokio::test]
async fn await_approval_times_out_while_pending() {
    let (server, _dir) = server();
    let created = structured(
        server
            .dispatch(
                "request_approval",
                &as_args(json!({"action": "deploy", "owner": "alice"})),
            )
            .await,
    );
    let id = created["id"].as_str().unwrap().to_string();
    let result = structured(
        server
            .dispatch(
                "await_approval",
                &as_args(json!({"id": id, "timeout_seconds": 1})),
            )
            .await,
    );
    assert_eq!(result["status"], "pending");
    assert_eq!(result["timed_out"], true);
}

#[tokio::test]
async fn await_approval_returns_as_soon_as_decided() {
    let (server, _dir) = server();
    let created = structured(
        server
            .dispatch(
                "request_approval",
                &as_args(json!({"action": "deploy", "owner": "alice"})),
            )
            .await,
    );
    let id = created["id"].as_str().unwrap().to_string();

    let store = server.store.clone();
    let decide_id = id.clone();
    let decider = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        store.decide(&decide_id, "approved", "niels", None).unwrap();
    });

    let result = structured(
        server
            .dispatch(
                "await_approval",
                &as_args(json!({"id": id, "timeout_seconds": 10})),
            )
            .await,
    );
    decider.join().unwrap();
    assert_eq!(result["status"], "approved");
    assert_eq!(result["decided_by"], "niels");
    assert!(result.get("timed_out").is_none());
}
