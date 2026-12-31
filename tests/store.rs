//! Approval-store integration tests against a real SQLite database (no mocks).

use agent_infra_kit::sqlite::Db;
use rusqlite::params;
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};
use visor::store::{fingerprint, Store, MAX_DETAIL_LEN, MAX_TTL_SECONDS, MIN_TTL_SECONDS};

fn new_store() -> (Store, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = Db::open(dir.path().join("visor.db")).expect("open db");
    (Store::new(db).expect("store"), dir)
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn id_of(v: &Value) -> String {
    v["id"].as_str().expect("id in result").to_string()
}

#[test]
fn fingerprint_is_deterministic_and_detail_sensitive() {
    let a = fingerprint("git push origin main", None);
    let b = fingerprint("git push origin main", Some(""));
    assert_eq!(a, b, "absent detail and empty detail hash the same");
    assert_eq!(a.len(), 64);
    assert!(a
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));

    let with_detail = fingerprint("git push origin main", Some("branch: main"));
    assert_ne!(a, with_detail, "detail changes the fingerprint");
    assert_ne!(
        fingerprint("deploy", Some("a")),
        fingerprint("deploy", Some("b"))
    );
    assert_ne!(fingerprint("deploy", None), fingerprint("deploy ", None));
    // Known vector: sha256("deploy\n") — computed independently with `shasum -a 256`.
    assert_eq!(
        fingerprint("deploy", None),
        "c6f1676734b35a3c26274cdcdedc4a34ead3d0b815ab6d06afd4a58a55baf13c"
    );
}

#[test]
fn request_creates_pending_record_with_fingerprint() {
    let (store, _dir) = new_store();
    let created = store
        .request(
            "git push origin main",
            "alice",
            Some("ship it"),
            Some("branch: main"),
            None,
        )
        .unwrap();
    assert_eq!(created["status"], "pending");
    assert_eq!(created["notified"], false);
    assert_eq!(
        created["fingerprint"],
        fingerprint("git push origin main", Some("branch: main"))
    );
    let id = id_of(&created);
    let record = store.get(&id).unwrap().expect("record");
    assert_eq!(record["action"], "git push origin main");
    assert_eq!(record["detail"], "branch: main");
    assert_eq!(record["reason"], "ship it");
    assert_eq!(record["owner"], "alice");
    assert_eq!(record["status"], "pending");
    assert_eq!(record["notified"], false);
    assert!(record["decided_at"].is_null());
    assert_eq!(
        record["expires_at"].as_i64().unwrap() - record["created_at"].as_i64().unwrap(),
        3600
    );
}

#[test]
fn decide_pending_then_double_decide_is_not_pending() {
    let (store, _dir) = new_store();
    let id = id_of(&store.request("deploy", "alice", None, None, None).unwrap());

    let decided = store.decide(&id, "approved", "niels", Some("ok")).unwrap();
    assert_eq!(decided["status"], "approved");
    assert_eq!(decided["decided_by"], "niels");
    assert_eq!(decided["decision_note"], "ok");
    assert!(decided["decided_at"].as_i64().is_some());

    let err = store.decide(&id, "denied", "niels", None).unwrap_err();
    assert!(err.to_string().contains("not_pending"), "{err}");
    assert!(err.to_string().contains("approved"), "{err}");

    // The record is unchanged by the rejected second decision.
    let record = store.get(&id).unwrap().unwrap();
    assert_eq!(record["status"], "approved");
}

#[test]
fn decide_after_expiry_marks_expired_and_errors() {
    let (store, _dir) = new_store();
    let id = id_of(&store.request("deploy", "alice", None, None, None).unwrap());
    store
        .db()
        .with(|conn| {
            conn.execute(
                "UPDATE approvals SET expires_at = ?1 WHERE id = ?2",
                params![now() - 5, id],
            )?;
            Ok(())
        })
        .unwrap();

    let err = store.decide(&id, "approved", "niels", None).unwrap_err();
    assert!(err.to_string().contains("expired"), "{err}");
    let record = store.get(&id).unwrap().unwrap();
    assert_eq!(record["status"], "expired");
}

#[test]
fn cancel_requires_the_owner_and_pending_status() {
    let (store, _dir) = new_store();
    let id = id_of(
        &store
            .request("delete bucket", "alice", None, None, None)
            .unwrap(),
    );

    let err = store.cancel(&id, "bob").unwrap_err();
    assert!(err.to_string().contains("not owned"), "{err}");
    assert_eq!(store.get(&id).unwrap().unwrap()["status"], "pending");

    let cancelled = store.cancel(&id, "alice").unwrap();
    assert_eq!(cancelled["status"], "cancelled");

    let err = store.cancel(&id, "alice").unwrap_err();
    assert!(err.to_string().contains("not_pending"), "{err}");
}

#[test]
fn expiry_is_computed_on_read_and_by_sweep() {
    let (store, _dir) = new_store();
    let id = id_of(&store.request("deploy", "alice", None, None, None).unwrap());
    store
        .db()
        .with(|conn| {
            conn.execute(
                "UPDATE approvals SET expires_at = ?1 WHERE id = ?2",
                params![now() - 1, id],
            )?;
            Ok(())
        })
        .unwrap();

    // Read computes expiry.
    assert_eq!(store.get(&id).unwrap().unwrap()["status"], "expired");

    // Sweep does the same for rows nobody read.
    let id2 = id_of(&store.request("deploy", "bob", None, None, None).unwrap());
    store
        .db()
        .with(|conn| {
            conn.execute(
                "UPDATE approvals SET expires_at = ?1 WHERE id = ?2",
                params![now() - 1, id2],
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(store.sweep().unwrap(), 1);
    assert_eq!(store.get(&id2).unwrap().unwrap()["status"], "expired");
}

#[test]
fn verify_approval_cases() {
    let (store, _dir) = new_store();
    let id = id_of(
        &store
            .request(
                "git push origin main",
                "alice",
                None,
                Some("branch: main"),
                None,
            )
            .unwrap(),
    );

    // Pending → not approved.
    let pending = store.verify(&id, None, None).unwrap();
    assert_eq!(pending["approved"], false);
    assert_eq!(pending["status"], "pending");
    assert!(pending["fingerprint_match"].is_null());

    store.decide(&id, "approved", "niels", None).unwrap();

    // Approved, no action given → approved true, no fingerprint check.
    let ok = store.verify(&id, None, None).unwrap();
    assert_eq!(ok["approved"], true);
    assert_eq!(ok["status"], "approved");
    assert_eq!(ok["decided_by"], "niels");
    assert!(ok["fingerprint_match"].is_null());

    // Approved, matching action+detail → approved true, match true.
    let matched = store
        .verify(&id, Some("git push origin main"), Some("branch: main"))
        .unwrap();
    assert_eq!(matched["approved"], true);
    assert_eq!(matched["fingerprint_match"], true);

    // Approved, different action → approved false, match false.
    let mismatched = store
        .verify(
            &id,
            Some("git push origin main --force"),
            Some("branch: main"),
        )
        .unwrap();
    assert_eq!(mismatched["approved"], false);
    assert_eq!(mismatched["fingerprint_match"], false);

    // Approved, same action but different detail → mismatch.
    let detail_mismatch = store
        .verify(&id, Some("git push origin main"), Some("branch: other"))
        .unwrap();
    assert_eq!(detail_mismatch["approved"], false);
    assert_eq!(detail_mismatch["fingerprint_match"], false);

    // Denied record → never approved.
    let denied_id = id_of(&store.request("deploy", "alice", None, None, None).unwrap());
    store.decide(&denied_id, "denied", "niels", None).unwrap();
    let denied = store.verify(&denied_id, None, None).unwrap();
    assert_eq!(denied["approved"], false);
    assert_eq!(denied["status"], "denied");
}

#[test]
fn list_filters_and_limit() {
    let (store, _dir) = new_store();
    let a = id_of(
        &store
            .request("deploy a", "alice", None, None, None)
            .unwrap(),
    );
    let _b = id_of(&store.request("deploy b", "bob", None, None, None).unwrap());
    let c = id_of(
        &store
            .request("deploy c", "alice", None, None, None)
            .unwrap(),
    );
    store.decide(&a, "approved", "niels", None).unwrap();
    store.cancel(&c, "alice").unwrap();

    let all = store.list(None, None, None, None).unwrap();
    assert_eq!(all["count"], 3);
    let approved = store.list(Some("approved"), None, None, None).unwrap();
    assert_eq!(approved["count"], 1);
    assert_eq!(approved["approvals"][0]["id"], a);
    let alice = store.list(None, Some("alice"), None, None).unwrap();
    assert_eq!(alice["count"], 2);
    let limited = store.list(None, None, None, Some(1)).unwrap();
    assert_eq!(limited["count"], 1);
    let future = store.list(None, None, Some(now() + 3600), None).unwrap();
    assert_eq!(future["count"], 0);
    let past = store.list(None, None, Some(now() - 3600), None).unwrap();
    assert_eq!(past["count"], 3);
    assert!(store.list(Some("bogus"), None, None, None).is_err());
}

#[test]
fn too_many_pending_rejects_new_requests() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path().join("cap.db")).unwrap();
    let store = Store::with_max_pending(db, 2).unwrap();
    store
        .request("deploy 1", "alice", None, None, None)
        .unwrap();
    store
        .request("deploy 2", "alice", None, None, None)
        .unwrap();
    let err = store
        .request("deploy 3", "alice", None, None, None)
        .unwrap_err();
    assert!(err.to_string().contains("too_many_pending"), "{err}");

    // Deciding one frees a slot.
    let first = store.list(None, None, None, None).unwrap()["approvals"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    store.decide(&first, "approved", "niels", None).unwrap();
    store
        .request("deploy 3", "alice", None, None, None)
        .unwrap();
}

#[test]
fn rejects_invalid_input() {
    let (store, _dir) = new_store();
    assert!(store.request("", "alice", None, None, None).is_err());
    assert!(store
        .request(&"x".repeat(201), "alice", None, None, None)
        .is_err());
    assert!(store.request("deploy", "", None, None, None).is_err());
    assert!(store
        .request("deploy", &"o".repeat(101), None, None, None)
        .is_err());
    assert!(store
        .request("deploy", "alice", Some(&"r".repeat(501)), None, None)
        .is_err());
    assert!(store
        .request(
            "deploy",
            "alice",
            None,
            Some(&"d".repeat(MAX_DETAIL_LEN + 1)),
            None
        )
        .is_err());
    assert!(store
        .request("deploy", "alice", None, None, Some(MIN_TTL_SECONDS - 1))
        .is_err());
    assert!(store
        .request("deploy", "alice", None, None, Some(MAX_TTL_SECONDS + 1))
        .is_err());
    assert!(store
        .request("deploy", "alice", None, None, Some(MIN_TTL_SECONDS))
        .is_ok());

    let id = id_of(&store.request("deploy", "alice", None, None, None).unwrap());
    assert!(store.decide(&id, "maybe", "niels", None).is_err());
    assert!(store.decide(&id, "approved", "", None).is_err());
    assert!(store
        .decide(&id, "approved", "niels", Some(&"n".repeat(501)))
        .is_err());
    assert!(store.verify("nope", None, None).is_err());
    assert!(store.decide("nope", "approved", "niels", None).is_err());
}

#[test]
fn approvals_persist_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("persist.db");
    let id = {
        let db = Db::open(&path).unwrap();
        let store = Store::new(db).unwrap();
        id_of(&store.request("deploy", "alice", None, None, None).unwrap())
    };
    let db = Db::open(&path).unwrap();
    let store = Store::new(db).unwrap();
    let record = store.get(&id).unwrap().expect("record after reopen");
    assert_eq!(record["status"], "pending");
    assert!(store.db().integrity_check().is_ok());
}
