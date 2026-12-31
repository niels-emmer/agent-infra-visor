# Install visor into your agent

## Ask your agent

Copy this prompt (replace `192.0.2.10` with your server's LAN address):

```
Install the agent-infra visor MCP server for me.

Read these first:
- https://raw.githubusercontent.com/niels-emmer/agent-infra-visor/main/INSTALL.md
- https://raw.githubusercontent.com/niels-emmer/agent-infra-visor/main/API.md
- https://raw.githubusercontent.com/niels-emmer/agent-infra-visor/main/AGENT-USAGE.md

Server: http://192.0.2.10:8796/mcp  (MCP Streamable HTTP)
Auth:   Authorization: Bearer $VISOR_MCP_TOKEN   (token in ~/.config/opencode/agent-infra.env)

Add it to my OpenCode MCP config as mcp.servers.visor (type remote), then verify
with initialize + tools/list and call the `help` tool. Tell me what it can do.

Then make the usage rules always-on: copy the block from AGENT-USAGE.md into my
agent's global instructions. For OpenCode, write it to
`~/.config/opencode/instructions/agent-infra-visor.md` and add that path to the
`instructions` array in `~/.config/opencode/opencode.json`. For other hosts, append
the delimited block to my global `AGENTS.md` (or `CLAUDE.md` for Claude Code),
replacing any existing block between the `agent-infra:visor:start`/`agent-infra:visor:end`
markers. Confirm the instruction file is loaded and call `help`.
```

## Manual steps

1. On the Mac, make sure the token is in `~/.config/opencode/agent-infra.env` (mode 600):
   `VISOR_MCP_TOKEN=<the host MCP_TOKEN>`.
   `~/.zshenv` sources `agent-infra.env` (`set -a; . …; set +a`) so the OpenCode service sees it.
2. Add to `~/.config/opencode/opencode.json` under `mcp.servers`:

   ```json
   "visor": {
     "type": "remote",
     "url": "http://192.0.2.10:8796/mcp",
     "headers": { "Authorization": "Bearer {env:VISOR_MCP_TOKEN}" },
     "disabled": false
   }
   ```

3. Restart the OpenCode service from a fresh shell (`opencode service restart`) when convenient — the
   running session is unaffected by config edits until then.
4. Verify:

   ```sh
   curl -fsS http://192.0.2.10:8796/healthz
   curl -s -o /dev/null -w '%{http_code}\n' -X POST http://192.0.2.10:8796/mcp -H 'Content-Type: application/json' -d '{}'   # 401
   ```

   Then `initialize` + `tools/list` with the bearer token (see API.md) should list 8 tools.

5. Ask your agent to call the `help` tool and try `list_approvals` before requesting anything.
6. Install the usage rules so the agent asks for approval before risky actions:
   - **OpenCode:** copy the block from `AGENT-USAGE.md` to `~/.config/opencode/instructions/agent-infra-visor.md` and add that path to the `instructions` array in `~/.config/opencode/opencode.json`.
   - **Other hosts:** append the delimited block (`agent-infra:visor:start` … `agent-infra:visor:end`) to your global `AGENTS.md` (or `CLAUDE.md` for Claude Code), replacing any existing block between the markers.

## Notes for agents

- Only `GET /healthz` is unauthenticated.
- Token is sent as `Authorization: Bearer …`; never log it.
- Tool list: `help`, `request_approval`, `get_approval`, `await_approval`, `list_approvals`, `decide_approval`, `cancel_approval`, `verify_approval`.
- Calls are stateless; no session handling required.
- Usage contract: `AGENT-USAGE.md` (mirrored in MCP `instructions` and tool descriptions).
- Never put secrets in `action`, `reason` or `detail` — records are readable by every token holder, and the ntfy notification carries id, action, owner and reason (never `detail`).

## Offboarding (removing the service)

1. **OpenCode:** remove `mcp.servers.visor` from `~/.config/opencode/opencode.json`; delete the `VISOR_MCP_TOKEN` line from `~/.config/opencode/agent-infra.env`; restart the OpenCode service.
2. **NanoClaw:** `ncl groups config remove-mcp-server --id <group-id> --name visor`; delete `visor.token` from the group folder; sync `container.json`; restart the group.
3. **Keyward:** remove the `visor` backend from `KEYWARD_BACKENDS` and delete `/run/secrets/visor_token`; restart keyward. Scoped principals that reference `visor:*` or `visor:<tool>` are revoked or updated.
4. **Atlas:** unregister the service (`DELETE /v1/services/{id}`).
5. **Host:** `cd /home/deploy/docker/agent-infra-visor && docker compose down`; delete the deploy dir; `docker volume rm agent-infra-visor-data` (delete the data first if you want it gone); `docker rmi agent-infra-visor:latest`.
6. **Usage rules:** delete `~/.config/opencode/instructions/agent-infra-visor.md` and its path from the `instructions` array in `~/.config/opencode/opencode.json`, or delete the `agent-infra:visor:start` … `agent-infra:visor:end` block from your global `AGENTS.md` / `CLAUDE.md`.
7. **Bookkeeping:** remove the rows from gbrain `notes/home-lan-services` and the `agent-infra-visor` entry from the environment snapshot.
