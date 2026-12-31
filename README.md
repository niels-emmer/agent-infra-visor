# visor

Durable approval broker for AI agents. Risky or irreversible actions — push, deploy, publish, spend, delete — need a human. Today that is a chat question or a CYD panel `ask` that blocks and dies with the session: no record, no retry, and no proof that the exact action was approved. visor stores the request, notifies a human (ntfy when configured), lets the agent wait, records the decision and **fingerprints the exact approved action** so it can be verified later.

One small Rust service. MCP server over Streamable HTTP (`POST /mcp`) plus an HTTP API. LAN-only, bearer-token protected, no UI, no user accounts.

Part of the [agent-infra](https://github.com/niels-emmer/agent-infra) suite.

Examples use `192.0.2.10` as a placeholder for your server's LAN address.

## Tools (MCP)

| Tool | What it does |
| --- | --- |
| `help` | Onboarding and usage guide. |
| `request_approval(action, owner, reason?, detail?, ttl_seconds?)` | Create a pending approval. Returns `{id, status:"pending", fingerprint, created_at, expires_at, notified}`. `notified` is always `false` in the response — the ntfy notification is sent in the background. |
| `get_approval(id)` | The full record. |
| `await_approval(id, timeout_seconds?)` | Wait up to 25 s for a decision; returns the record as soon as status != pending, else `{id, status:"pending", timed_out:true}`. |
| `list_approvals(status?, owner?, since?, limit?)` | Browse approvals, newest first (default 50, cap 200). |
| `decide_approval(id, decision, by, note?)` | Record `approved` or `denied`. |
| `cancel_approval(id, owner)` | Withdraw a pending request (owner must match). |
| `verify_approval(id, action?, detail?)` | `approved` is true only when the record is `approved` AND the fingerprint of `action`/`detail` matches the stored one. |

**Fingerprint:** lowercase hex sha256 of `action + "\n" + detail.unwrap_or("")`.

**Limits:** `action` 1–200 chars; `detail` ≤ 4000; `reason` ≤ 500; `owner`/`by` 1–100; `note` ≤ 500; `ttl_seconds` 30–86400 (default 3600); `MAX_PENDING` (default 1000) pending approvals.

**When to use:** BEFORE a risky or irreversible action (push, deploy, publish, spend, delete) — request approval, wait for the human decision, verify the fingerprint before acting. The always-on contract is [AGENT-USAGE.md](AGENT-USAGE.md) (mirrored in the MCP `instructions` and tool descriptions).

## HTTP endpoints

| Method & path | Auth | Purpose |
| --- | --- | --- |
| `GET /healthz` | none (the only open path) | `{"status":"ok","version":"0.1.0","uptime_s":N}` |
| `POST /mcp` | `Authorization: Bearer <token>` | MCP Streamable HTTP (JSON-RPC 2.0, stateless) |
| `GET /openapi.json` | Bearer | OpenAPI 3.1 + `x-mcp-tools` |
| `GET /` | Bearer | Service info JSON |
| `POST /v1/approvals` · `GET /v1/approvals` · `GET /v1/approvals/{id}` · `POST /v1/approvals/{id}/decide` · `POST /v1/approvals/{id}/cancel` · `GET /v1/approvals/{id}/verify` | Bearer | REST API for scripts/CLI |

The full agent-facing contract is in [API.md](API.md).

## Stack

Rust 1.91 · axum 0.8 · rmcp 3.17 (MCP Streamable HTTP) · rusqlite (bundled SQLite, WAL) · reqwest (ntfy notification) · sha2 (fingerprint) · shared [`agent-infra-kit`](https://github.com/niels-emmer/agent-infra/tree/main/kit). One container, one SQLite file.

## Quick start (local)

```sh
cp .env.example .env           # set MCP_TOKEN=$(openssl rand -hex 32)
set -a; . ./.env; set +a
cargo run -- serve             # http://127.0.0.1:8796
curl -fsS http://127.0.0.1:8796/healthz
```

Fails closed: no `MCP_TOKEN` / `MCP_TOKEN_FILE` (≥ 16 chars) → exits.

## Configuration

| Variable | Default | Notes |
| --- | --- | --- |
| `MCP_TOKEN` / `MCP_TOKEN_FILE` | — (required) | Bearer token; `MCP_TOKEN_FILE` wins; fail-closed. |
| `LAN_IP` | `192.0.2.10` | Host LAN address the compose port binding publishes on; override in `.env`. |
| `PORT` | `8796` | Container listen port; compose maps `${PORT:-8796}` on `LAN_IP`. |
| `BIND_HOST` | `0.0.0.0` | Keep `0.0.0.0` in the container; LAN-only is enforced by compose `ports:`. |
| `PUBLIC_BASE_URL` | `http://192.0.2.10:8796` | Advertised in `/openapi.json`. |
| `DB_PATH` | `/data/visor.db` | SQLite path (volume `agent-infra-visor-data`). |
| `MAX_PENDING` | `1000` | Cap on pending approvals; a new request is rejected with `too_many_pending`. |
| `NTFY_URL` | — (optional) | ntfy base URL, e.g. `http://192.0.2.10:8080` (no trailing slash). |
| `NTFY_TOPIC` | — (optional) | ntfy topic. Both `NTFY_URL` and `NTFY_TOPIC` must be set to notify. |

## Install into your agent

See [INSTALL.md](INSTALL.md) — it has the copy-paste prompt to give your agent. Or:

```json
{
  "mcp": { "servers": { "visor": {
    "type": "remote",
    "url": "http://192.0.2.10:8796/mcp",
    "headers": { "Authorization": "Bearer {env:VISOR_MCP_TOKEN}" },
    "disabled": false
  } } }
}
```

## CLI

```sh
visor serve | healthcheck | version
visor request <action> --owner <id> [--reason …] [--detail …] [--ttl …] [--base-url …]
visor show <id>
visor list [--status …] [--owner …] [--limit …]
visor decide <id> <approved|denied> --by <name> [--note …]
visor cancel <id> --owner <id>
visor await <id> [--timeout …]
```

The HTTP commands use `VISOR_BASE_URL` (default `http://127.0.0.1:$PORT`) and the token from `MCP_TOKEN`/`MCP_TOKEN_FILE` — run them on the server or via `docker exec`.

## Testing

`cargo test` — 30 tests: store semantics (11: fingerprint, state machine, expiry, verify, list, cap, validation, persistence), MCP dispatch (6, including the usage-contract trigger phrases), ntfy notification against a mock axum server (6), and HTTP routes/auth (7: 401s, 405s, openapi, REST lifecycle).

## Deploy

Server LAN-only on `192.0.2.10:8796`; build the `linux/amd64` image on the Mac and ship it (`docs/DEPLOYMENT.md`).

## Licence

MIT — see [LICENSE](LICENSE).
