# Security

## Reporting

Report suspected vulnerabilities privately via GitHub's "Report a vulnerability" (Security → Advisories) rather than a public issue.

## Model

visor is a **LAN-only** service, bearer-token protected, with no user accounts or personal data. The token is the only credential and grants full control of the approval store — including recording decisions. Threat model: [docs/threat-models/visor.md](docs/threat-models/visor.md).

- Do not expose the service to the public internet.
- Never commit `.env` or tokens. Tokens in the repo are only ever test fixtures.
- Never put secrets in `action`, `reason` or `detail` — records are readable by every token holder, and the ntfy notification carries id, action, owner and reason (never `detail`).
- Container: non-root uid 10001, read-only rootfs, `cap_drop: ALL`, `no-new-privileges`, own Docker network.
