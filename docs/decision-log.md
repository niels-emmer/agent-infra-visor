# Decision log — visor

## 2026-12-31 — initial design

- **What it is.** A durable approval broker: an agent requests approval for a risky or
  irreversible action, visor stores the request as `pending`, notifies a human (ntfy when
  configured), lets the agent wait, and records the decision with a fingerprint of the exact
  approved action. Rejected: a stateless "ask the user in chat" convention (dies with the
  session, no record, no proof) and a blocking panel ask (no history, no retry).
- **Fingerprint = sha256(`action` + `"\n"` + `detail`).** Lets `verify_approval` prove that the
  exact action the agent is about to take is the one the human approved. `action` and `detail`
  participate; `owner`/`reason`/`note` do not (they describe the request, not the action).
- **State machine** `pending → approved | denied | cancelled | expired`; decided only while
  pending and before the deadline; expiry is computed on read **and** swept every 10 s;
  deciding/cancelling a non-pending record returns `not_pending` with the current status.
  Expiry, once computed, is sticky — a late decision cannot resurrect a request.
- **TTL 30–86400 s, default 3600.** A decision left hanging must not stay pending forever;
  the requesting agent can `await_approval` in ≤25 s chunks (same poll semantics as
  signalhub's `wait_for_events`) and re-check or re-request.
- **`MAX_PENDING` (default 1000).** Stale pending rows are expired before counting; a request
  beyond the cap fails with `too_many_pending` — a soft back-pressure against approval floods,
  not silent eviction.
- **Notification = ntfy push + pull queue.** Optional `NTFY_URL` + `NTFY_TOPIC`; when both are
  set a background POST goes out with `Title: agent-infra approval needed`, `Priority: high`
  and a plain-text body containing only the id, action (≤200), owner and reason (≤200) —
  **never `detail`**. The notification is fire-and-forget: the request never fails or blocks on
  ntfy, and `notified` in the response is always `false` (the notification completes after the
  response; `notified` on the stored record records success). Rejected: signalhub integration
  (adds a shared secret to visor) and pull-only (the human would never see the request unless
  the agent surfaced it). Pull remains the guaranteed path: `list_approvals(status=pending)`.
- **Anyone with the token can decide.** There is no separate human identity — the CLI on a
  trusted host is the human path (`visor decide <id> approved --by <name>`), and `by` is
  self-declared. Accepted for v1 (AR-1); per-principal tokens are Keyward's job.
- **Payload caps:** `action` ≤200, `detail` ≤4000, `reason` ≤500, `owner`/`by` ≤100, `note` ≤500.
  Never put secrets in `action`/`detail`/`reason` — records are readable by any token holder and
  ntfy is plain HTTP on the LAN.
- **Single SQLite file** `/data/visor.db`; one mutex connection (same shape as claimd).
- **CLI:** `request`, `show`, `list`, `decide`, `cancel`, `await` are thin HTTP clients over
  `/v1`; `decide` is the documented human path.
