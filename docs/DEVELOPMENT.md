# Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --locked
```

Local server:

```sh
cp .env.example .env
sed -i '' 's/^MCP_TOKEN=.*/MCP_TOKEN='"$(openssl rand -hex 32)"'/' .env
set -a; . ./.env; set +a
cargo run -- serve            # 127.0.0.1:8796
```

Integration tests (`tests/store.rs`, `tests/dispatch.rs`, `tests/notify.rs`, `tests/routes.rs`)
use a temp SQLite DB via `tempfile` — no mocks except the ntfy mock axum server, no external
network.

Add a tool in three places: `tool_defs()` (schema), `dispatch_inner()` (handler), `API.md` +
`README.md`. Keep `tool_defs()` as the only tool list so `/openapi.json` stays in sync
automatically.

Dependency updates: `cargo update`, rerun tests + `cargo audit`; Dependabot opens weekly PRs.

Conventions: see the suite `docs/CONVENTIONS.md`. No secrets in repo or tests (the token
fixtures are fake).
