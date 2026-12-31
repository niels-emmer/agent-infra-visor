# Architecture

```
agent client ──POST /mcp (bearer)──┐
CLI / script ──/v1 (bearer)───────┤  axum app (src/app.rs)
                                  ├─ /healthz  (open)
                                  ├─ /openapi.json, /  (bearer)
                                  ├─ /v1/approvals…  (bearer)
                                  └─ /mcp  →  StreamableHttpService<VisorServer>  (rmcp)
                                                   │
                                             VisorServer::dispatch  (src/server.rs)
                                                   │
                                             Store (src/store.rs)  →  SQLite /data/visor.db
                                                   │
                                             notify::spawn_notify (src/notify.rs) → ntfy (optional)
```

- **Store**: one `rusqlite::Connection` behind a mutex (single writer). Writes run in a
  `BEGIN IMMEDIATE` transaction: expire stale rows, check the pending cap, insert/update.
  Expiry is computed on every read (`status = 'pending' AND expires_at <= now` → `expired`)
  plus a 10 s background sweep.
- **Fingerprint**: lowercase hex sha256 of `action + "\n" + detail.unwrap_or("")`, stored on
  the row so `verify_approval` can prove the exact action was approved.
- **ntfy**: when `NTFY_URL` and `NTFY_TOPIC` are set, a new pending approval spawns a
  background POST to `{NTFY_URL}/{NTFY_TOPIC}` (5 s timeout). The body carries only id,
  action (≤200), owner and reason (≤200) — never `detail`. Success sets `notified = 1`;
  failure logs a warning and leaves it 0. The request never blocks on ntfy.
- **MCP**: the stateless rmcp `StreamableHttpService` gets a fresh `VisorServer` per request;
  the bearer check runs in the axum handler; `RequestAuth` is inserted into request extensions
  (unused by visor today, kept uniform for the suite).
- **OpenAPI**: `tool_defs()` is the single source for both `tools/list` and `x-mcp-tools`.
- **State**: `AppState { store, token, started, openapi, mcp, ntfy_url, ntfy_topic }` — built
  once in `build_state`.
- **CLI**: `serve`/`healthcheck`/`version` are local; `request`/`show`/`list`/`decide`/
  `cancel`/`await` are thin HTTP clients over `/v1`.
