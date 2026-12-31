# Deployment — server

Target: `server` (`ssh server`, 192.0.2.10, user `deploy`, amd64).

Placeholders: `server` = host alias, `deploy` = deploy user, `192.0.2.10` = host LAN IP.
Compose dir: `/home/deploy/docker/agent-infra-visor/`.
URL: `http://192.0.2.10:8796` — LAN only, never behind nginx-proxy-manager.

## Build

The server has no npm/GitHub registry access: build the `linux/amd64` image on the Mac and
ship it.

```sh
docker buildx build --platform linux/amd64 -t agent-infra-visor:latest --load .
docker save agent-infra-visor:latest | gzip > /tmp/agent-infra-visor.tar.gz
rsync -a /tmp/agent-infra-visor.tar.gz server:/home/deploy/docker/agent-infra-visor/
ssh server 'cd /home/deploy/docker/agent-infra-visor && docker load < agent-infra-visor.tar.gz && docker compose up -d --no-build'
```

Fallback if the host reaches `docker.io`/`crates.io`/GitHub: rsync the repo (exclude `.git`,
`target`, `.env`), `docker build -t agent-infra-visor:latest .`, `docker compose up -d --no-build`.

## What runs

- One container `agent-infra-visor`, image `agent-infra-visor:latest`.
- Port: `192.0.2.10:${PORT:-8796}:8796` (LAN IP only; never `0.0.0.0`).
- Network: own bridge `agent-infra-visor-net`. Not `proxy-net`.
- Volume: `agent-infra-visor-data` → `/data` (SQLite WAL at `/data/visor.db`).
- Hardening: non-root uid 10001, `read_only: true`, tmpfs `/tmp` (64 MB, noexec/nosuid/nodev), `cap_drop: ALL`, `no-new-privileges`, `mem_limit: 256m`, `pids_limit: 128`, `cpus: 1.0`, healthcheck `visor healthcheck` on `/healthz`, `restart: unless-stopped`, json-file logs 10m×3.

## Host `.env`

`/home/deploy/docker/agent-infra-visor/.env` (mode 600, gitignored, created once, never rsynced):

```
MCP_TOKEN=<64 hex from `openssl rand -hex 32`>
LAN_IP=192.0.2.10
PORT=8796
PUBLIC_BASE_URL=http://192.0.2.10:8796
MAX_PENDING=1000
NTFY_URL=
NTFY_TOPIC=
```

Set `NTFY_URL` (e.g. `http://192.0.2.10:8080`) and `NTFY_TOPIC` (a random topic) to enable
notifications; leave both empty to disable.

## Deploy / update flow

1. **Gate locally** — `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`.
2. **Check disk** — `ssh server 'df -h / | tail -1'`; keep ≥1.5 GB free.
3. **Sync the repo** (never `.env`):
   ```sh
   rsync -a --delete --include '.env.example' --exclude '.env' --exclude '.env.*' \
     --exclude '.git' --exclude 'target' ./ server:/home/deploy/docker/agent-infra-visor/
   ```
   The host `.env` must already exist; verify its mtime is unchanged after the sync.
4. **Record the previous image id**, build, and start:
   ```sh
   ssh server 'cd /home/deploy/docker/agent-infra-visor && \
     docker image inspect agent-infra-visor:latest --format "{{.Id}}" > /tmp/agent-infra-visor-prev-image-id 2>/dev/null || true; \
     docker build -t agent-infra-visor:latest . && docker compose up -d --no-build'
   ```
5. **Verify** (see checklist).

## Verification checklist

```sh
ssh server 'docker ps --filter name=agent-infra-visor --format "{{.Names}} {{.Status}} {{.Ports}}"'
ssh server 'docker inspect agent-infra-visor --format "user={{.Config.User}} read_only={{.HostConfig.ReadonlyRootfs}} cap_drop={{.HostConfig.CapDrop}} sec={{.HostConfig.SecurityOpt}} nets={{range $k,$v := .NetworkSettings.Networks}}{{$k}} {{end}}"'
ssh server 'ss -tlnp | grep 8796'                    # 192.0.2.10:8796 only
curl -fsS http://192.0.2.10:8796/healthz
curl -s -o /dev/null -w '%{http_code}\n' -X POST http://192.0.2.10:8796/mcp -H 'Content-Type: application/json' -d '{}'   # 401
curl -s -o /dev/null -w '%{http_code}\n' http://192.0.2.10:8796/openapi.json                                              # 401
```

With the token: `initialize` + `tools/list` (8 tools), a `tools/call` (`list_approvals`),
`/openapi.json` → 200.

## Rollback

`docker tag <prev-image-id> agent-infra-visor:latest && cd /home/deploy/docker/agent-infra-visor && docker compose up -d --no-build`.
The 0.1.0 SQLite schema is additive-only, so rollback needs no migration.
