# Threat model — visor

Scope: a LAN-only, single-bearer-token approval broker for local agents. No user accounts;
records are coordination data that may describe sensitive actions.

## Assets
- The bearer token — anyone holding it can create, read, **decide** and cancel approvals.
- Approval records (`action`, `detail`, `reason`, `owner`, decisions) — may describe pending
  risky operations and their context.
- The fingerprint integrity of an approved action (the proof that `verify_approval` checks).
- Availability: agents rely on visor to ask a human and wait.
- The SQLite DB at `/data/visor.db`.

## Trust boundaries
- Internet ↔ LAN: not exposed; compose binds only the host LAN IP, no NPM/public.
- Any LAN host ↔ visor: bearer token required on every path except `/healthz`.
- visor ↔ ntfy (optional): outbound plain-HTTP POST on the LAN; no inbound channel.
- Container ↔ host: non-root uid 10001, read-only rootfs, cap_drop ALL, no-new-privileges, own
  bridge network.

## STRIDE

| Threat | Vector | Mitigation |
| --- | --- | --- |
| Spoofing | Stolen/leaked bearer token | Random 256-bit token (`openssl rand -hex 32`); never logged; constant-time compare; token in host `.env` + client env file (0600). |
| Spoofing | Agent approves its own request | Accepted by design — the token is the authority and `by` is self-declared (AR-1); the human path is the CLI on a trusted host, and the audit record shows who decided. |
| Tampering | Deciding a request that already expired or was decided | State machine enforced in one transaction: `pending` only, expiry checked on read + sweep, `not_pending`/`expired` errors; a late decision cannot change a terminal status. |
| Tampering | Approving something other than what was requested | `fingerprint = sha256(action + "\n" + detail)`; `verify_approval(id, action, detail?)` returns `approved: true` only for the matching fingerprint. Callers must verify with the exact action they are about to take. |
| Tampering | Cancel by another owner | `cancel_approval` requires the requesting `owner` to match. |
| Repudiation | Who approved/denied what? | Each decision stores `decided_by`, `decided_at`, `decision_note`; records are durable in SQLite. |
| Information disclosure | Approval `detail` leaking to the notification channel | The ntfy body carries only id + action (≤200) + owner + reason (≤200) — **never `detail`**; ntfy URL/topic are not logged. |
| Information disclosure | Records readable by any token holder | Accepted — the token is a single trust domain; usage contract says never put secrets in action/detail/reason (AR-1). |
| Denial of service | Pending-approval flood | `MAX_PENDING` (default 1000) with stale rows expired first → `too_many_pending`; TTL bounds 30–86400 s; `await_approval` capped at 25 s per call; body cap 1 MiB; container `mem_limit`/`pids_limit`/`cpus`. |
| Denial of service | Slow/hostile ntfy endpoint | The POST is spawned in the background with a 5 s timeout; the request never blocks or fails on it; failure logs a warning (no body, no token) and leaves `notified=false`. |
| Elevation of privilege | — | No shell, no file endpoints; container isolated. |

## Accepted risks

- **AR-1 — One shared bearer token and self-declared `by`/`owner`:** any token holder can decide
  or cancel an approval. Accepted for v1 because the token is only given to trusted local agents
  and the human path is local CLI; per-agent tokens / human-only decision capability is the
  natural escalation (Keyward + a separate principal).
- **AR-2 — ntfy is plain HTTP on the LAN and the topic is only as secret as the operator makes
  it.** The body never includes `detail`, but action/reason text does travel. The URL/topic is
  never logged.
- **AR-3 — `await_approval` is polling (250 ms) and holds a tool call up to 25 s**; a decision
  made between awaits is picked up by the next `get_approval`/`await_approval`. No push
  channel to the waiting agent.
- **AR-4 — Records are kept indefinitely.** No automatic retention/pruning of decided rows in
  v1; the volume is small and the host backup policy covers `/data`.

## Residual
No separate human identity or MFA on decisions (see AR-1); no push delivery of the decision
to the waiting agent; notification delivery is best-effort (ntfy may be down).
