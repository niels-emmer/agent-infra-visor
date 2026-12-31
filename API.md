# visor — Agent API

Machine-readable spec: `GET /openapi.json` (bearer token required; includes `x-mcp-tools` with JSON Schemas for every tool).

- **Base URL (LAN):** `http://192.0.2.10:8796`
- **MCP endpoint:** `POST http://192.0.2.10:8796/mcp` (MCP Streamable HTTP, stateless, JSON-RPC 2.0, JSON responses)
- **Auth:** `Authorization: Bearer $VISOR_MCP_TOKEN` on every path except `GET /healthz`
- **Liveness:** `GET /healthz` → `{"status":"ok","version":"0.1.0","uptime_s":123}` (no auth)

## Connect

OpenCode (`opencode.json`, under `mcp.servers`):

```json
{
  "mcp": {
    "servers": {
      "visor": {
        "type": "remote",
        "url": "http://192.0.2.10:8796/mcp",
        "headers": { "Authorization": "Bearer {env:VISOR_MCP_TOKEN}" },
        "disabled": false
      }
    }
  }
}
```

Token file: `~/.config/opencode/agent-infra.env` (`VISOR_MCP_TOKEN=...`, mode 600, sourced from `~/.zshenv`).

Generic MCP Streamable HTTP client: URL `http://192.0.2.10:8796/mcp`, header `Authorization: Bearer <token>`, protocol `2025-06-18`, transport `streamable-http`, no session handling needed.

### Raw JSON-RPC examples

The Streamable HTTP transport needs `Accept: application/json, text/event-stream`; a request without it is answered `406`.

```sh
TOKEN="$VISOR_MCP_TOKEN"
BASE="http://192.0.2.10:8796"
ACCEPT='Accept: application/json, text/event-stream'

# initialize
curl -fsS "$BASE/mcp" -H "Authorization: Bearer $TOKEN" -H "$ACCEPT" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"agent","version":"1.0"}}}'

# tools/list
curl -fsS "$BASE/mcp" -H "Authorization: Bearer $TOKEN" -H "$ACCEPT" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/list"}'

# tools/call — request_approval
curl -fsS "$BASE/mcp" -H "Authorization: Bearer $TOKEN" -H "$ACCEPT" -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"request_approval","arguments":{"action":"git push origin main","owner":"opencode-session-1","reason":"ship it","detail":"branch: main"}}}'
```

## Tools

When to call these (the usage contract): [AGENT-USAGE.md](AGENT-USAGE.md) — also mirrored in the MCP server `instructions` and each tool description.

Every tool returns `structuredContent` plus the same JSON in `content[0].text`.

### `help`
No arguments. Returns the usage guide (`{"help":"..."}`).

### `request_approval`
| Arg | Type | Notes |
| --- | --- | --- |
| `action` | string | required; 1–200 chars, no control characters |
| `owner` | string | required; 1–100 chars (agent/session id) |
| `reason` | string | optional, ≤500 chars |
| `detail` | string | optional, ≤4000 chars; never sent to ntfy |
| `ttl_seconds` | integer | 30–86400, default 3600 |

Returns `{"id": "<uuid>", "status": "pending", "fingerprint": "<64 hex>", "created_at": N, "expires_at": N, "notified": false}`. `notified` is always `false` in the response — the ntfy notification is sent in the background after the response; read `get_approval` for the current value. Errors: `too_many_pending: …` when the pending count is at the cap.

### `get_approval`
`id` (required). Returns the full record: `{id, action, detail, reason, owner, fingerprint, status, created_at, expires_at, decided_at, decided_by, decision_note, notified}`. Errors: `approval not found: <id>`.

### `await_approval`
`id` (required), `timeout_seconds` (1–25, default 25). Polls the DB every 250 ms; returns the record as soon as status != pending, else `{"id": …, "status": "pending", "timed_out": true}`.

### `list_approvals`
`status` (optional: `pending|approved|denied|expired|cancelled`), `owner` (optional), `since` (optional epoch seconds; created at or after), `limit` (default 50, cap 200). Returns `{"approvals": […], "count": N}`, newest first.

### `decide_approval`
`id` (required), `decision` (`approved`|`denied`), `by` (required, 1–100 chars), `note` (optional, ≤500 chars). Returns the updated record. Errors: `not_pending: approval is <status>`, `expired: approval expired at <epoch>`.

### `cancel_approval`
`id` (required), `owner` (required; must match the request). Returns the updated record. Errors: `approval is not owned by this owner`, `not_pending: approval is <status>`.

### `verify_approval`
`id` (required), `action` (optional), `detail` (optional). Returns `{approved, status, fingerprint, fingerprint_match, action, decided_by, decided_at, expires_at}`. `approved` is true only when `status == "approved"` AND (no `action` given OR the computed fingerprint of `action`/`detail` matches the stored one). `fingerprint_match` is `null` when no `action` was given.

## REST API (bearer)

All `/v1` endpoints accept the same bearer token; errors are `{"error":"…"}` (400 on validation, 404 for an unknown approval on `GET /v1/approvals/{id}`).

```sh
# request approval
curl -fsS -X POST "$BASE/v1/approvals" -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"action":"git push origin main","owner":"agent-1","reason":"ship it","detail":"branch: main"}'

# list / get
curl -fsS "$BASE/v1/approvals?status=pending&owner=agent-1&limit=50" -H "Authorization: Bearer $TOKEN"
curl -fsS "$BASE/v1/approvals/<id>" -H "Authorization: Bearer $TOKEN"

# decide
curl -fsS -X POST "$BASE/v1/approvals/<id>/decide" -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"decision":"approved","by":"niels","note":"ok"}'

# cancel
curl -fsS -X POST "$BASE/v1/approvals/<id>/cancel" -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"owner":"agent-1"}'

# verify
curl -fsS "$BASE/v1/approvals/<id>/verify?action=git%20push%20origin%20main&detail=branch%3A%20main" -H "Authorization: Bearer $TOKEN"
```

## Limits / errors

- Body cap 1 MiB. Pending cap `MAX_PENDING` (default 1000).
- Validation errors: machine-readable `{"error":"…"}` in `structuredContent` / JSON body.
- Unknown tool → `isError: true` with `{"error":"unknown tool: …"}`.
- Never put secrets in `action`, `reason` or `detail` — records are readable by every token holder, and the ntfy notification carries id, action, owner and reason (never `detail`).
