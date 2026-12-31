//! MCP server implementation for visor (rmcp `ServerHandler` + tool dispatch).

use crate::notify;
use crate::store::Store;
use agent_infra_kit::args::{self, Args};
use agent_infra_kit::mcp::{err_json, ok_json, schema, tool};
use rmcp::model::*;
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ErrorData, ServerHandler};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const HELP: &str = r#"# visor — durable approval broker for agents

A durable approval broker for human-in-the-loop consent. Risky or irreversible
actions (push, deploy, publish, spend, delete) need a human; visor stores the
request, notifies a human (ntfy when configured), lets the agent wait, records
the decision and fingerprints the exact approved action so it can be verified
later.

## When to use
- BEFORE a risky or irreversible action — push, deploy, publish, spend, delete,
  or anything you cannot undo: request approval and wait for the human decision.
- Instead of asking in chat or blocking on a CYD panel `ask` that dies with the
  session: visor keeps the request, the decision and the fingerprint.
- When you need proof that the exact action was approved: `verify_approval`.
- A human decides with `decide_approval` (or the CLI on a trusted host).

## Tool flow
1. `request_approval(action, owner, reason?, detail?, ttl_seconds?)` → `{id, status:"pending", fingerprint, created_at, expires_at, notified}`.
   `notified` is always `false` in the response — the ntfy notification is sent in the
   background after the response; check `get_approval` for the current value.
2. `await_approval(id, timeout_seconds?)` — wait up to 25 s for a decision; returns the
   record as soon as status != pending, else `{id, status:"pending", timed_out:true}`.
3. `get_approval(id)` — the full record.
4. `decide_approval(id, decision, by, note?)` — a human records `approved` or `denied`.
5. `cancel_approval(id, owner)` — the requesting owner withdraws a pending request.
6. `list_approvals(status?, owner?, since?, limit?)` — newest first.
7. `verify_approval(id, action?, detail?)` — `approved` is true only when the record is
   `approved` AND the fingerprint of `action`/`detail` matches the stored one.
8. `help` — this guide.

## Rules
- Never put secrets in `action`, `reason` or `detail` — records are readable by every
  agent holding the token, and the ntfy notification carries id, action, owner and
  reason (never `detail`).
- `action` 1–200 chars; `detail` ≤ 4000; `reason` ≤ 500; `owner`/`by` 1–100; `note` ≤ 500.
- `ttl_seconds` default 3600, min 30, max 86400. A pending request expires on its own.
- `too_many_pending` → wait for a decision or cancel one; do not retry in a loop.
- `not_pending` / `expired` → the record already moved on; read `get_approval` for the
  current status.
- The bearer token is the authority: anyone holding it can decide. The human path is the
  CLI on a trusted host.

## REST (same bearer token)
- `POST /v1/approvals` · `GET /v1/approvals` · `GET /v1/approvals/{id}`
- `POST /v1/approvals/{id}/decide` · `POST /v1/approvals/{id}/cancel`
- `GET /v1/approvals/{id}/verify?action=&detail=`
- `GET /healthz` (open) · `GET /openapi.json`
"#;

#[derive(Clone)]
pub struct VisorServer {
    pub store: Arc<Store>,
    pub ntfy_url: Option<String>,
    pub ntfy_topic: Option<String>,
}

impl VisorServer {
    pub fn new(store: Arc<Store>) -> Self {
        Self {
            store,
            ntfy_url: None,
            ntfy_topic: None,
        }
    }

    pub fn with_ntfy(mut self, url: Option<String>, topic: Option<String>) -> Self {
        self.ntfy_url = url;
        self.ntfy_topic = topic;
        self
    }

    /// Tool definitions — shared by `tools/list` and `/openapi.json`.
    pub fn tool_defs() -> Vec<Tool> {
        vec![
            tool(
                "help",
                "Return the onboarding and usage guide for visor.",
                schema(json!({}), &[]),
            ),
            tool(
                "request_approval",
                "Use BEFORE a risky or irreversible action (push, deploy, publish, spend, delete): request human approval and keep the id. Returns {id, status:'pending', fingerprint, created_at, expires_at, notified}; notified is false in the response (ntfy is sent in the background). Never put secrets in action/reason/detail.",
                schema(
                    json!({
                        "action": {"type": "string", "description": "The exact action to approve, e.g. 'git push origin main' (1-200 chars)"},
                        "owner": {"type": "string", "description": "Agent or session id (1-100 chars)"},
                        "reason": {"type": "string", "description": "Why the action is needed (optional, <=500 chars)"},
                        "detail": {"type": "string", "description": "Extra context for the human (optional, <=4000 chars; never sent to ntfy)"},
                        "ttl_seconds": {"type": "integer", "description": "How long the request stays pending, 30-86400 (default 3600)"}
                    }),
                    &["action", "owner"],
                ),
            ),
            tool(
                "get_approval",
                "Use to read the full record of an approval (status, decision, fingerprint, notified).",
                schema(json!({"id": {"type": "string"}}), &["id"]),
            ),
            tool(
                "await_approval",
                "Use INSTEAD of polling get_approval in a loop: waits up to timeout_seconds (max 25) for a human decision. Returns the record as soon as status != pending, else {id, status:'pending', timed_out:true}.",
                schema(
                    json!({
                        "id": {"type": "string"},
                        "timeout_seconds": {"type": "integer", "description": "1-25 (default 25)"}
                    }),
                    &["id"],
                ),
            ),
            tool(
                "list_approvals",
                "List approvals, newest first, with optional filters (status, owner, since epoch seconds, limit).",
                schema(
                    json!({
                        "status": {"type": "string", "enum": ["pending", "approved", "denied", "expired", "cancelled"]},
                        "owner": {"type": "string"},
                        "since": {"type": "integer", "description": "Only approvals created at or after this epoch second"},
                        "limit": {"type": "integer", "description": "Default 50, cap 200"}
                    }),
                    &[],
                ),
            ),
            tool(
                "decide_approval",
                "Use as the human decision path: record approved or denied for a pending approval (by = who decided). Fails with not_pending or expired if the record already moved on.",
                schema(
                    json!({
                        "id": {"type": "string"},
                        "decision": {"type": "string", "enum": ["approved", "denied"]},
                        "by": {"type": "string", "description": "Who decided (1-100 chars)"},
                        "note": {"type": "string", "description": "Optional decision note (<=500 chars)"}
                    }),
                    &["id", "decision", "by"],
                ),
            ),
            tool(
                "cancel_approval",
                "Use to withdraw a pending approval you requested (owner must match the request).",
                schema(
                    json!({"id": {"type": "string"}, "owner": {"type": "string"}}),
                    &["id", "owner"],
                ),
            ),
            tool(
                "verify_approval",
                "Use BEFORE acting on an approval to prove the exact action was approved: approved is true only when status == 'approved' AND the fingerprint of action/detail matches the stored one.",
                schema(
                    json!({
                        "id": {"type": "string"},
                        "action": {"type": "string", "description": "The action you are about to perform (optional; when given the fingerprint must match)"},
                        "detail": {"type": "string", "description": "The detail that went with the action (optional)"}
                    }),
                    &["id"],
                ),
            ),
        ]
    }

    fn arg_err(e: String) -> anyhow::Error {
        anyhow::anyhow!(e)
    }

    /// Dispatch a tool call. Public so integration tests can exercise it directly.
    pub async fn dispatch(&self, name: &str, args: &Args) -> CallToolResult {
        match self.dispatch_inner(name, args).await {
            Ok(value) => ok_json(value),
            Err(err) => err_json(err.to_string()),
        }
    }

    async fn dispatch_inner(&self, name: &str, args: &Args) -> anyhow::Result<Value> {
        match name {
            "help" => Ok(json!({ "help": HELP })),
            "request_approval" => {
                let action = args::require_str(args, "action").map_err(Self::arg_err)?;
                let owner = args::require_str(args, "owner").map_err(Self::arg_err)?;
                let reason = args::opt_str(args, "reason").map_err(Self::arg_err)?;
                let detail = args::opt_str(args, "detail").map_err(Self::arg_err)?;
                let ttl = args::opt_u64(args, "ttl_seconds")
                    .map_err(Self::arg_err)?
                    .map(|v| v as i64);
                let created = self.store.request(
                    &action,
                    &owner,
                    reason.as_deref(),
                    detail.as_deref(),
                    ttl,
                )?;
                let id = created["id"].as_str().unwrap_or_default().to_string();
                notify::spawn_notify(
                    self.store.clone(),
                    self.ntfy_url.clone(),
                    self.ntfy_topic.clone(),
                    id,
                    action,
                    owner,
                    reason,
                );
                Ok(created)
            }
            "get_approval" => {
                let id = args::require_str(args, "id").map_err(Self::arg_err)?;
                match self.store.get(&id)? {
                    Some(value) => Ok(value),
                    None => Err(anyhow::anyhow!("approval not found: {id}")),
                }
            }
            "await_approval" => {
                let id = args::require_str(args, "id").map_err(Self::arg_err)?;
                let timeout_seconds = args::opt_u64(args, "timeout_seconds")
                    .map_err(Self::arg_err)?
                    .unwrap_or(25)
                    .clamp(1, 25);
                let deadline = Instant::now() + Duration::from_secs(timeout_seconds);
                loop {
                    let record = self
                        .store
                        .get(&id)?
                        .ok_or_else(|| anyhow::anyhow!("approval not found: {id}"))?;
                    let status = record["status"].as_str().unwrap_or("pending");
                    if status != "pending" {
                        return Ok(record);
                    }
                    if Instant::now() >= deadline {
                        return Ok(json!({"id": id, "status": "pending", "timed_out": true}));
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
            "list_approvals" => {
                let status = args::opt_str(args, "status").map_err(Self::arg_err)?;
                let owner = args::opt_str(args, "owner").map_err(Self::arg_err)?;
                let since = args::opt_u64(args, "since")
                    .map_err(Self::arg_err)?
                    .map(|v| v as i64);
                let limit = args::opt_u64(args, "limit").map_err(Self::arg_err)?;
                self.store
                    .list(status.as_deref(), owner.as_deref(), since, limit)
            }
            "decide_approval" => {
                let id = args::require_str(args, "id").map_err(Self::arg_err)?;
                let decision = args::require_str(args, "decision").map_err(Self::arg_err)?;
                let by = args::require_str(args, "by").map_err(Self::arg_err)?;
                let note = args::opt_str(args, "note").map_err(Self::arg_err)?;
                self.store.decide(&id, &decision, &by, note.as_deref())
            }
            "cancel_approval" => {
                let id = args::require_str(args, "id").map_err(Self::arg_err)?;
                let owner = args::require_str(args, "owner").map_err(Self::arg_err)?;
                self.store.cancel(&id, &owner)
            }
            "verify_approval" => {
                let id = args::require_str(args, "id").map_err(Self::arg_err)?;
                let action = args::opt_str(args, "action").map_err(Self::arg_err)?;
                let detail = args::opt_str(args, "detail").map_err(Self::arg_err)?;
                self.store.verify(&id, action.as_deref(), detail.as_deref())
            }
            other => Err(anyhow::anyhow!("unknown tool: {other}")),
        }
    }
}

impl ServerHandler for VisorServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("visor", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Durable approval broker for agents. Call `help` first. Use BEFORE a risky or irreversible action (push, deploy, publish, spend, delete): request_approval, then await_approval (max 25 s) instead of polling; a human decides with decide_approval. verify_approval proves the exact action was approved (fingerprint match). Never put secrets in action/reason/detail. too_many_pending → wait or cancel, do not retry in a loop.",
            )
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(Self::tool_defs()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = request.arguments.unwrap_or_default();
        let result = self.dispatch(&request.name, &args).await;
        Ok(result.into())
    }
}
