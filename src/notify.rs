//! ntfy notification for new pending approvals.
//!
//! When `NTFY_URL` and `NTFY_TOPIC` are both set, a new pending approval spawns a
//! background POST to `{NTFY_URL}/{NTFY_TOPIC}`. The body carries only the id, the action
//! (truncated to 200), the owner and the reason (truncated to 200) — **never** `detail`.
//! A failed notification logs a warning (no body, no token) and leaves `notified = 0`; the
//! request itself never fails or blocks on ntfy.

use crate::store::Store;
use std::sync::Arc;
use std::time::Duration;

pub const TITLE: &str = "agent-infra approval needed";
pub const PRIORITY: &str = "high";
pub const MAX_FIELD_LEN: usize = 200;
pub const TIMEOUT_SECONDS: u64 = 5;

/// Truncate to at most `max` characters (char-boundary safe).
pub fn truncate(input: &str, max: usize) -> String {
    input.chars().take(max).collect()
}

/// The plain-text notification body: id, action, owner, reason. Never `detail`.
pub fn body(id: &str, action: &str, owner: &str, reason: Option<&str>) -> String {
    let mut out = String::new();
    out.push_str(&format!("id: {id}\n"));
    out.push_str(&format!("action: {}\n", truncate(action, MAX_FIELD_LEN)));
    out.push_str(&format!("owner: {owner}\n"));
    if let Some(reason) = reason {
        out.push_str(&format!("reason: {}\n", truncate(reason, MAX_FIELD_LEN)));
    }
    out
}

/// The full topic URL for a configured base + topic.
pub fn topic_url(base: &str, topic: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), topic.trim_matches('/'))
}

/// Send one notification. Returns `Ok(())` on a 2xx response.
pub async fn send(
    client: &reqwest::Client,
    base: &str,
    topic: &str,
    id: &str,
    action: &str,
    owner: &str,
    reason: Option<&str>,
) -> anyhow::Result<()> {
    let url = topic_url(base, topic);
    let resp = client
        .post(&url)
        .header("Title", TITLE)
        .header("Priority", PRIORITY)
        .header("Content-Type", "text/plain")
        .body(body(id, action, owner, reason))
        .timeout(Duration::from_secs(TIMEOUT_SECONDS))
        .send()
        .await?;
    if !resp.status().is_success() {
        anyhow::bail!("ntfy returned HTTP {}", resp.status().as_u16());
    }
    Ok(())
}

/// Spawn a background notification for a new approval. Never blocks the caller.
pub fn spawn_notify(
    store: Arc<Store>,
    base: Option<String>,
    topic: Option<String>,
    id: String,
    action: String,
    owner: String,
    reason: Option<String>,
) {
    let (Some(base), Some(topic)) = (base, topic) else {
        return;
    };
    tokio::spawn(async move {
        let client = match reqwest::Client::builder()
            .timeout(Duration::from_secs(TIMEOUT_SECONDS))
            .build()
        {
            Ok(client) => client,
            Err(err) => {
                tracing::warn!(%err, "ntfy client build failed");
                return;
            }
        };
        match send(
            &client,
            &base,
            &topic,
            &id,
            &action,
            &owner,
            reason.as_deref(),
        )
        .await
        {
            Ok(()) => {
                if let Err(err) = store.mark_notified(&id) {
                    tracing::warn!(%err, "mark_notified failed");
                }
            }
            Err(err) => {
                // Log the failure without the URL, topic or body.
                tracing::warn!(%err, "ntfy notification failed");
            }
        }
    });
}
