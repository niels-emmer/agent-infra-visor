//! SQLite-backed approval store.
//!
//! An approval is a durable request for human consent to one exact action. It carries a
//! fingerprint (sha256 of `action + "\n" + detail`) so the action that was approved can be
//! verified later. Status moves `pending → approved | denied | cancelled | expired`; expiry
//! is computed on every read and swept in the background.

use agent_infra_kit::sqlite::Db;
use anyhow::{anyhow, bail, Result};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_TTL_SECONDS: i64 = 3600;
pub const MIN_TTL_SECONDS: i64 = 30;
pub const MAX_TTL_SECONDS: i64 = 86_400;
pub const DEFAULT_MAX_PENDING: i64 = 1000;
pub const MAX_ACTION_LEN: usize = 200;
pub const MAX_DETAIL_LEN: usize = 4000;
pub const MAX_REASON_LEN: usize = 500;
pub const MAX_OWNER_LEN: usize = 100;
pub const MAX_BY_LEN: usize = 100;
pub const MAX_NOTE_LEN: usize = 500;
pub const DEFAULT_LIST_LIMIT: u64 = 50;
pub const MAX_LIST_LIMIT: u64 = 200;

pub const SCHEMA: &[&str] = &["CREATE TABLE IF NOT EXISTS approvals (
        id TEXT PRIMARY KEY,
        action TEXT NOT NULL,
        detail TEXT,
        reason TEXT,
        owner TEXT NOT NULL,
        fingerprint TEXT NOT NULL,
        status TEXT NOT NULL CHECK (status IN ('pending','approved','denied','expired','cancelled')),
        created_at INTEGER NOT NULL,
        expires_at INTEGER NOT NULL,
        decided_at INTEGER,
        decided_by TEXT,
        decision_note TEXT,
        notified INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX IF NOT EXISTS idx_approvals_status_expires ON approvals(status, expires_at);
    CREATE INDEX IF NOT EXISTS idx_approvals_fingerprint ON approvals(fingerprint);"];

const SELECT_COLUMNS: &str = "id, action, detail, reason, owner, fingerprint, status, created_at, \
     expires_at, decided_at, decided_by, decision_note, notified";

#[derive(Debug, Clone)]
pub struct Approval {
    pub id: String,
    pub action: String,
    pub detail: Option<String>,
    pub reason: Option<String>,
    pub owner: String,
    pub fingerprint: String,
    pub status: String,
    pub created_at: i64,
    pub expires_at: i64,
    pub decided_at: Option<i64>,
    pub decided_by: Option<String>,
    pub decision_note: Option<String>,
    pub notified: bool,
}

impl Approval {
    /// True when the record is still pending and its expiry has not passed.
    pub fn is_live(&self, now: i64) -> bool {
        self.status == "pending" && self.expires_at > now
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "action": self.action,
            "detail": self.detail,
            "reason": self.reason,
            "owner": self.owner,
            "fingerprint": self.fingerprint,
            "status": self.status,
            "created_at": self.created_at,
            "expires_at": self.expires_at,
            "decided_at": self.decided_at,
            "decided_by": self.decided_by,
            "decision_note": self.decision_note,
            "notified": self.notified
        })
    }
}

/// Lowercase hex sha256 of `action + "\n" + detail.unwrap_or("")`.
pub fn fingerprint(action: &str, detail: Option<&str>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(action.as_bytes());
    hasher.update(b"\n");
    hasher.update(detail.unwrap_or("").as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn validate_action(action: &str) -> Result<()> {
    if action.trim().is_empty() || action.len() > MAX_ACTION_LEN {
        bail!("action must be 1-{MAX_ACTION_LEN} characters");
    }
    if action.chars().any(char::is_control) {
        bail!("action must not contain control characters");
    }
    Ok(())
}

fn validate_detail(detail: Option<&str>) -> Result<()> {
    if let Some(d) = detail {
        if d.len() > MAX_DETAIL_LEN {
            bail!("detail must be at most {MAX_DETAIL_LEN} characters");
        }
    }
    Ok(())
}

fn validate_reason(reason: Option<&str>) -> Result<()> {
    if let Some(r) = reason {
        if r.len() > MAX_REASON_LEN {
            bail!("reason must be at most {MAX_REASON_LEN} characters");
        }
    }
    Ok(())
}

fn validate_owner(owner: &str) -> Result<()> {
    if owner.trim().is_empty() || owner.len() > MAX_OWNER_LEN {
        bail!("owner must be 1-{MAX_OWNER_LEN} characters");
    }
    if owner.chars().any(char::is_control) {
        bail!("owner must not contain control characters");
    }
    Ok(())
}

fn validate_by(by: &str) -> Result<()> {
    if by.trim().is_empty() || by.len() > MAX_BY_LEN {
        bail!("by must be 1-{MAX_BY_LEN} characters");
    }
    if by.chars().any(char::is_control) {
        bail!("by must not contain control characters");
    }
    Ok(())
}

fn validate_note(note: Option<&str>) -> Result<()> {
    if let Some(n) = note {
        if n.len() > MAX_NOTE_LEN {
            bail!("note must be at most {MAX_NOTE_LEN} characters");
        }
    }
    Ok(())
}

fn validate_ttl(ttl_seconds: i64) -> Result<()> {
    if !(MIN_TTL_SECONDS..=MAX_TTL_SECONDS).contains(&ttl_seconds) {
        bail!("ttl_seconds must be between {MIN_TTL_SECONDS} and {MAX_TTL_SECONDS}");
    }
    Ok(())
}

fn validate_decision(decision: &str) -> Result<()> {
    match decision {
        "approved" | "denied" => Ok(()),
        _ => bail!("decision must be 'approved' or 'denied'"),
    }
}

fn row_to_approval(row: &rusqlite::Row<'_>) -> rusqlite::Result<Approval> {
    Ok(Approval {
        id: row.get(0)?,
        action: row.get(1)?,
        detail: row.get(2)?,
        reason: row.get(3)?,
        owner: row.get(4)?,
        fingerprint: row.get(5)?,
        status: row.get(6)?,
        created_at: row.get(7)?,
        expires_at: row.get(8)?,
        decided_at: row.get(9)?,
        decided_by: row.get(10)?,
        decision_note: row.get(11)?,
        notified: row.get::<_, i64>(12)? != 0,
    })
}

#[derive(Clone)]
pub struct Store {
    db: Db,
    max_pending: i64,
}

impl Store {
    pub fn new(db: Db) -> Result<Self> {
        Self::with_max_pending(db, DEFAULT_MAX_PENDING)
    }

    pub fn with_max_pending(db: Db, max_pending: i64) -> Result<Self> {
        db.migrate(SCHEMA)?;
        Ok(Self { db, max_pending })
    }

    pub fn db(&self) -> &Db {
        &self.db
    }

    pub fn max_pending(&self) -> i64 {
        self.max_pending
    }

    fn get_approval(conn: &rusqlite::Connection, id: &str) -> Result<Option<Approval>> {
        let sql = format!("SELECT {SELECT_COLUMNS} FROM approvals WHERE id = ?1");
        Ok(conn
            .query_row(&sql, params![id], row_to_approval)
            .optional()?)
    }

    /// Mark every pending row whose expiry has passed as `expired`. Returns the count.
    fn expire_stale(conn: &rusqlite::Connection, now: i64) -> Result<usize> {
        let updated = conn.execute(
            "UPDATE approvals SET status = 'expired' WHERE status = 'pending' AND expires_at <= ?1",
            params![now],
        )?;
        Ok(updated)
    }

    /// Read one approval, computing expiry on read.
    pub fn get(&self, id: &str) -> Result<Option<Value>> {
        let now = now_epoch();
        self.db.with(|conn| {
            Self::expire_stale(conn, now)?;
            Ok(Self::get_approval(conn, id)?.map(|a| a.to_json()))
        })
    }

    /// Create a pending approval. Returns `{id, status, fingerprint, created_at, expires_at,
    /// notified}`. `notified` is always `false` here — the notification is sent in the
    /// background after the response.
    pub fn request(
        &self,
        action: &str,
        owner: &str,
        reason: Option<&str>,
        detail: Option<&str>,
        ttl_seconds: Option<i64>,
    ) -> Result<Value> {
        validate_action(action)?;
        validate_owner(owner)?;
        validate_reason(reason)?;
        validate_detail(detail)?;
        let ttl = ttl_seconds.unwrap_or(DEFAULT_TTL_SECONDS);
        validate_ttl(ttl)?;
        let now = now_epoch();
        let fp = fingerprint(action, detail);

        self.db.with(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            Self::expire_stale(&tx, now)?;
            let pending: i64 = tx.query_row(
                "SELECT count(*) FROM approvals WHERE status = 'pending'",
                [],
                |row| row.get(0),
            )?;
            if pending >= self.max_pending {
                tx.commit()?;
                bail!("too_many_pending: {pending} pending approvals (cap {})", self.max_pending);
            }
            let id = uuid::Uuid::new_v4().to_string();
            let expires_at = now + ttl;
            tx.execute(
                "INSERT INTO approvals (id, action, detail, reason, owner, fingerprint, status, created_at, expires_at, notified)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7, ?8, 0)",
                params![id, action, detail, reason, owner, fp, now, expires_at],
            )?;
            tx.commit()?;
            Ok(json!({
                "id": id,
                "status": "pending",
                "fingerprint": fp,
                "created_at": now,
                "expires_at": expires_at,
                "notified": false
            }))
        })
    }

    /// Record a human decision. Only a live pending record can be decided.
    pub fn decide(&self, id: &str, decision: &str, by: &str, note: Option<&str>) -> Result<Value> {
        validate_decision(decision)?;
        validate_by(by)?;
        validate_note(note)?;
        let now = now_epoch();
        self.db.with(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let approval = Self::get_approval(&tx, id)?
                .ok_or_else(|| anyhow!("approval not found: {id}"))?;
            if approval.status != "pending" {
                tx.commit()?;
                bail!("not_pending: approval is {}", approval.status);
            }
            if approval.expires_at <= now {
                tx.execute(
                    "UPDATE approvals SET status = 'expired' WHERE id = ?1",
                    params![id],
                )?;
                tx.commit()?;
                bail!("expired: approval expired at {}", approval.expires_at);
            }
            tx.execute(
                "UPDATE approvals SET status = ?1, decided_at = ?2, decided_by = ?3, decision_note = ?4 WHERE id = ?5",
                params![decision, now, by, note, id],
            )?;
            let updated = Self::get_approval(&tx, id)?
                .ok_or_else(|| anyhow!("approval disappeared after decide"))?;
            tx.commit()?;
            Ok(updated.to_json())
        })
    }

    /// Cancel a pending approval. Only the owner that requested it may cancel.
    pub fn cancel(&self, id: &str, owner: &str) -> Result<Value> {
        validate_owner(owner)?;
        let now = now_epoch();
        self.db.with(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let approval =
                Self::get_approval(&tx, id)?.ok_or_else(|| anyhow!("approval not found: {id}"))?;
            if approval.owner != owner {
                tx.commit()?;
                bail!("approval is not owned by this owner");
            }
            if approval.status != "pending" {
                tx.commit()?;
                bail!("not_pending: approval is {}", approval.status);
            }
            if approval.expires_at <= now {
                tx.execute(
                    "UPDATE approvals SET status = 'expired' WHERE id = ?1",
                    params![id],
                )?;
                tx.commit()?;
                bail!("expired: approval expired at {}", approval.expires_at);
            }
            tx.execute(
                "UPDATE approvals SET status = 'cancelled' WHERE id = ?1",
                params![id],
            )?;
            let updated = Self::get_approval(&tx, id)?
                .ok_or_else(|| anyhow!("approval disappeared after cancel"))?;
            tx.commit()?;
            Ok(updated.to_json())
        })
    }

    /// List approvals, newest first, with optional filters.
    pub fn list(
        &self,
        status: Option<&str>,
        owner: Option<&str>,
        since: Option<i64>,
        limit: Option<u64>,
    ) -> Result<Value> {
        if let Some(status) = status {
            match status {
                "pending" | "approved" | "denied" | "expired" | "cancelled" => {}
                _ => bail!("status must be one of pending, approved, denied, expired, cancelled"),
            }
        }
        let now = now_epoch();
        let limit = limit.unwrap_or(DEFAULT_LIST_LIMIT).min(MAX_LIST_LIMIT) as i64;
        let status_filter = status.map(str::to_string);
        let owner_filter = owner.map(str::to_string);
        let approvals: Vec<Value> = self.db.with(|conn| {
            Self::expire_stale(conn, now)?;
            let sql = format!(
                "SELECT {SELECT_COLUMNS} FROM approvals
                 WHERE (?1 IS NULL OR status = ?1)
                   AND (?2 IS NULL OR owner = ?2)
                   AND (?3 IS NULL OR created_at >= ?3)
                 ORDER BY created_at DESC, id
                 LIMIT ?4"
            );
            let mut stmt = conn.prepare(&sql)?;
            let iter = stmt.query_map(
                params![status_filter, owner_filter, since, limit],
                row_to_approval,
            )?;
            let mut out = Vec::new();
            for row in iter {
                out.push(row?.to_json());
            }
            Ok(out)
        })?;
        let count = approvals.len();
        Ok(json!({"approvals": approvals, "count": count}))
    }

    /// Verify an approval: `approved` is true only when the record is `approved` AND (no
    /// `action` was given OR the fingerprint of `action`/`detail` matches the stored one).
    pub fn verify(&self, id: &str, action: Option<&str>, detail: Option<&str>) -> Result<Value> {
        let now = now_epoch();
        self.db.with(|conn| {
            Self::expire_stale(conn, now)?;
            let approval =
                Self::get_approval(conn, id)?.ok_or_else(|| anyhow!("approval not found: {id}"))?;
            let fingerprint_match = action.map(|a| fingerprint(a, detail) == approval.fingerprint);
            let approved = approval.status == "approved" && fingerprint_match.unwrap_or(true);
            Ok(json!({
                "approved": approved,
                "status": approval.status,
                "fingerprint": approval.fingerprint,
                "fingerprint_match": fingerprint_match,
                "action": approval.action,
                "decided_by": approval.decided_by,
                "decided_at": approval.decided_at,
                "expires_at": approval.expires_at
            }))
        })
    }

    /// Mark an approval as notified (ntfy delivery succeeded).
    pub fn mark_notified(&self, id: &str) -> Result<()> {
        self.db.with(|conn| {
            conn.execute(
                "UPDATE approvals SET notified = 1 WHERE id = ?1",
                params![id],
            )?;
            Ok(())
        })
    }

    /// Sweep pending rows whose expiry has passed. Returns the number marked expired.
    pub fn sweep(&self) -> Result<usize> {
        let now = now_epoch();
        self.db.with(|conn| Self::expire_stale(conn, now))
    }
}
