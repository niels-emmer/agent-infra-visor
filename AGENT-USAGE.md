<!-- agent-infra:visor:start -->
# visor — when your agent should use it

visor is a durable approval broker: it stores a request for human consent, notifies a human (ntfy when configured), lets the agent wait, records the decision and fingerprints the exact approved action. This block is the always-on usage contract — copy it into your agent's global instructions (see [INSTALL.md](INSTALL.md)).

## When to use

- BEFORE a risky or irreversible action — push, deploy, publish, spend, delete, or anything you cannot undo: request approval and wait for the human decision.
- Instead of asking in chat or blocking on a CYD panel `ask` that dies with the session: visor keeps the request, the decision and the fingerprint.
- When you need proof that the exact action was approved: `verify_approval`.
- A human decides with `decide_approval` (or the CLI on a trusted host).

## Tool flow

1. `request_approval(action, owner, reason?, detail?, ttl_seconds?)` — returns `{id, status:"pending", fingerprint, created_at, expires_at, notified}`. `notified` is always `false` in the response — the ntfy notification is sent in the background after the response; check `get_approval` for the current value. Keep `id`.
2. `await_approval(id, timeout_seconds?)` — wait up to 25 s for a decision; returns the record as soon as status != pending, else `{id, status:"pending", timed_out:true}`. Use instead of polling `get_approval` in a loop.
3. `get_approval(id)` — the full record.
4. `decide_approval(id, decision, by, note?)` — a human records `approved` or `denied`.
5. `cancel_approval(id, owner)` — the requesting owner withdraws a pending request.
6. `list_approvals(status?, owner?, since?, limit?)` — newest first.
7. `verify_approval(id, action?, detail?)` — `approved` is true only when the record is `approved` AND the fingerprint of `action`/`detail` matches the stored one.
8. `help` — the full guide.

## Rules

- **Never put secrets in `action`, `reason` or `detail`** — records are readable by every agent holding the token, and the ntfy notification carries id, action, owner and reason (never `detail`).
- `action` 1–200 chars; `detail` ≤ 4000; `reason` ≤ 500; `owner`/`by` 1–100; `note` ≤ 500.
- `ttl_seconds` default 3600, min 30, max 86400. A pending request expires on its own.
- `too_many_pending` → wait for a decision or cancel one; do not retry in a loop.
- `not_pending` / `expired` → the record already moved on; read `get_approval` for the current status.
- The bearer token is the authority: anyone holding it can decide. The human path is the CLI on a trusted host.

## If visor is not connected

Say visor is unavailable and do not pretend an action was approved. Do not proceed with the risky action; report the gap and use your fallback (ask the user directly, or wait).
<!-- agent-infra:visor:end -->
