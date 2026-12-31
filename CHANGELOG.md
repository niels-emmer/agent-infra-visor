# Changelog

## [0.1.0] — 2026-12-31

- Initial release: durable approval broker for agents — SQLite-backed approvals with a
  sha256 fingerprint of the exact action, pending/approved/denied/expired/cancelled state
  machine, expiry on read + 10 s sweep, `MAX_PENDING` cap, optional ntfy notification
  (never carries `detail`), 8 MCP tools (`help`, `request_approval`, `get_approval`,
  `await_approval`, `list_approvals`, `decide_approval`, `cancel_approval`,
  `verify_approval`), REST API, OpenAPI + `x-mcp-tools`, CLI, hardened container.
