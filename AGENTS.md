# visor — working contract

Durable approval broker for agents: human-in-the-loop consent for risky or irreversible actions (push, deploy, publish, spend, delete), with a fingerprint of the exact approved action. **MCP over Streamable HTTP + HTTP API, LAN-only, bearer-token protected.** No UI, no user accounts.

Suite context: `agent-infra` (https://github.com/niels-emmer/agent-infra) — shared conventions in its `docs/CONVENTIONS.md`; shared crate `agent-infra-kit` pinned in `Cargo.toml`.

## Commands

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --locked
cargo run -- serve          # needs MCP_TOKEN (>=16 chars), PORT (default 8796), DB_PATH
```

Local run: `cp .env.example .env`, set `MCP_TOKEN`, `set -a; . ./.env; set +a; cargo run -- serve`. The service refuses to start without a token.

## Architecture map

- `src/store.rs` — SQLite approval store: schema, validation, `fingerprint`, `request`/`get`/`decide`/`cancel`/`list`/`verify`/`sweep`; atomic writes via `BEGIN IMMEDIATE`; expiry computed on read.
- `src/notify.rs` — ntfy notification: body (id, action, owner, reason — never `detail`), `send`, `spawn_notify` (background, never blocks the request).
- `src/server.rs` — `VisorServer` (rmcp `ServerHandler`), `tool_defs()` (shared with OpenAPI), `HELP`, async `dispatch`.
- `src/app.rs` — axum router: `/healthz` (open), `/openapi.json` + `/mcp` + `/` (bearer), `/v1/approvals…` REST; security headers; request body cap.
- `src/config.rs` — env config (`PORT`, `BIND_HOST`, `PUBLIC_BASE_URL`, `DB_PATH`, `MAX_PENDING`, `NTFY_URL`, `NTFY_TOPIC`, `MCP_TOKEN`/`MCP_TOKEN_FILE`).
- `src/main.rs` — clap CLI: `serve`, `healthcheck`, `version`, HTTP client subcommands (`request`, `show`, `list`, `decide`, `cancel`, `await`).
- `tests/store.rs` — real-SQLite store semantics; `tests/dispatch.rs` — MCP dispatch round-trips; `tests/notify.rs` — ntfy against a mock axum server; `tests/routes.rs` — HTTP routes/auth.
- `AGENT-USAGE.md` — the agent usage contract (when to use visor, tool flow, rules), wrapped in `agent-infra:visor:start`/`end` markers so it can be copied into any agent's global instructions.

## Invariants / traps

- **Bearer on everything except `GET /healthz`** (including `/openapi.json`, `/`, `/mcp`, `/v1/*`). `MCP_TOKEN_FILE` wins over `MCP_TOKEN`; fail-closed; constant-time compare.
- **State machine:** `pending → approved | denied` via decide (only while pending and not past expiry; past expiry marks `expired` and errors `expired`); `pending → cancelled` (same owner only); `pending → expired` when `now >= expires_at` (computed on every read, plus a 10 s background sweep). Deciding/cancelling a non-pending record → `not_pending` with the current status.
- **Fingerprint** = lowercase hex sha256 of `action + "\n" + detail.unwrap_or("")`. `verify_approval` is `approved` only when `status == "approved"` AND (no `action` given OR the fingerprint matches).
- Limits: `action` 1–200; `detail` ≤ 4000; `reason` ≤ 500; `owner`/`by` 1–100; `note` ≤ 500; `ttl_seconds` 30–86400 (default 3600); `MAX_PENDING` default 1000 → `too_many_pending`.
- **ntfy body never contains `detail`** — only id, action (≤200), owner, reason (≤200); headers `Title: agent-infra approval needed`, `Priority: high`; 5 s timeout; failure logs a warning (no URL/topic/body) and leaves `notified = 0`; the request never fails or blocks on ntfy. `request_approval` returns `notified: false` (the notification is background).
- `GET /healthz` → `{"status":"ok","version":"<v>","uptime_s":N}`; keep this shape.
- `/mcp` is stateless: `GET`/`DELETE` → 405; JSON responses (`with_json_response(true)`, `legacy_session_mode(false)`).
- Never log tokens, Authorization headers, query strings or request bodies.
- The bearer token is the authority: anyone holding it can decide. The human path is the CLI on a trusted host. Accepted risk AR-1 in `docs/threat-models/visor.md`.
- Start scripts/README/API.md must stay true; update them in the same change that alters a tool, arg or endpoint.
- **Agent usage contract stays in sync:** the MCP server `instructions` (`src/server.rs` `with_instructions`), the `HELP` text, the tool descriptions (`tool_defs`) and `AGENT-USAGE.md` must carry the same when-to-use triggers; change them together.
- Commit messages: `[ai]` + lifecycle report for non-trivial changes. Do not commit `.env`.

## Deploy (summary — full runbook in `docs/DEPLOYMENT.md`)

Server (`ssh server`, 192.0.2.10, user `deploy`) — build the `linux/amd64` image on the Mac (`docker buildx build --platform linux/amd64 -t agent-infra-visor:latest --load .`), `docker save | gzip`, rsync to `/home/deploy/docker/agent-infra-visor/`, `docker load`, `docker compose up -d --no-build`. Host `.env` (mode 600): `MCP_TOKEN`, `LAN_IP`, `PORT=8796`, `PUBLIC_BASE_URL`, optional `NTFY_URL`/`NTFY_TOPIC`. LAN-only bind `192.0.2.10:8796:8796`. Full runbook: `docs/DEPLOYMENT.md`.

## Pointers

- API contract: `API.md` · Install prompt: `INSTALL.md` · Agent usage: `AGENT-USAGE.md` · Decisions: `docs/decision-log.md`
- Threat model: `docs/threat-models/visor.md`
- Suite conventions: https://github.com/niels-emmer/agent-infra/blob/main/docs/CONVENTIONS.md
