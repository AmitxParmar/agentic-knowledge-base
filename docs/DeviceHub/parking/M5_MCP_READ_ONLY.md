# M5 — Read-only MCP servers

| | |
|---|---|
| Status | **Implemented (subset)** — gates pass, not committed |
| Parent | [Master phase plan](MASTER_PLAN.md) |
| ADR | [ADR-0018](../adr/0018-python-mcp-servers-over-hub-http.md) |
| Scope | `src/mcp_servers/` — per-run tokens, hub-backed read-only tools, stdio CLI |
| Out of scope | `docs-mcp`, streamable HTTP, any write/action tool, the investigator agent |

## 0. Decisions taken (change before code if you disagree)

| # | Decision | Value | Why |
|---|---|---|---|
| D1 | Language/process | Python, in `apps/api/src/mcp_servers/` | The consumer is the Python investigator; Rust stays the device plane (ADR-0018) |
| D2 | Transport | stdio, one process per server (`python -m src.mcp_servers <name>`) | Local-only phase; hosted transport is a separate decision |
| D3 | `docs-mcp` | **not built** | It needs a docs/search HTTP surface the Python API does not expose. Writing tools for a non-existent endpoint would be unverifiable |
| D4 | Authorization | per-run HS256 JWT (`sub`, `aud`, `tenant`, `scope`, `exp`), TTL ≤ 15 min, verified at startup | Tenant is never a tool argument, so no call can widen its own access |
| D5 | Scoping | a tool is **registered** only if the token's `scope` names it | A prompt cannot call a tool that the run was not granted |
| D6 | Data access | `HUB_API_URL` + `HUB_API_TOKEN` bearer only | No Postgres driver, no repository import — the boundary is visible in the imports |
| D7 | Errors | typed codes (`INVALID_ARGUMENT`, `NOT_FOUND`, `FORBIDDEN`, `RATE_LIMITED`, `TIMEOUT`, `UPSTREAM_ERROR`) | `05-mcp-and-tools.md` §4; no upstream body or stack trace reaches the model |
| D8 | Package name | `mcp_servers`, not `mcp` | `src` is on `sys.path`, so `src/mcp/` shadows the installed `mcp` SDK |
| D9 | SDK class | `mcp.server.mcpserver.MCPServer` | `mcp` 2.3.0 renamed `FastMCP`; the old path raises with a migration message |

## 1. Checklist

### Auth (`src/mcp_servers/tokens.py`)

- [x] `Principal` (subject, tenant, audience, scopes) + `mint_token` / `verify_token`
- [x] `aud` must be this server, `exp` required, `tenant` required, TTL capped at 900 s
- [x] Missing `MCP_TOKEN_SECRET` → `TokenError` (fail closed), never an unauthenticated server

### Hub boundary (`src/mcp_servers/hub.py`)

- [x] `HubClient` — GET only, bearer header, timeout from settings, optional injected transport
- [x] status → contract code map; timeout / transport / non-JSON → `TIMEOUT` / `UPSTREAM_ERROR`
- [x] `envelope()` and `check_window()` (24 h maximum, increasing bounds)

### Tools

- [x] `iot-mcp`: `get_device_health`, `get_latest_readings`, `get_sensor_history`
- [x] `parking-mcp`: `get_parking_lot`, `get_lot_states`, `get_slot_state`, `get_occupancy_summary`, `get_availability`
- [x] Only endpoints that exist are used; raw telemetry `payload` is not forwarded
- [x] No write tool on either server

### Entry point (`src/mcp_servers/__main__.py`)

- [x] `python -m src.mcp_servers <server> --token …` (or `MCP_RUN_TOKEN`)
- [x] Verifies the token and builds the hub client **before** serving; refuses with exit 2
- [x] Serves stdio and closes the hub client on exit

### Gate evidence (`apps/api/tests/mcp_servers/test_mcp_servers.py`, 16 tests)

- [x] Tool listing through the SDK client returns exactly the token's scopes, per server
- [x] Every tool call made through MCP against a fake hub: envelope keys, `evidence_ids`, `as_of`
- [x] `truncated` on a full page, not on a short one
- [x] Error mapping: 404 → `NOT_FOUND`, >24 h window → `INVALID_ARGUMENT`, read timeout → `TIMEOUT`
- [x] Token refusals: wrong `aud`, expired, TTL above the ceiling
- [x] Live stdio smoke: `uv run python -m src.mcp_servers` lists only granted tools; no token → exit 2
- [x] `ruff check`, `ruff format --check`, `basedpyright` clean on the new files

## 2. Tool surface as built

```text
iot-mcp
  get_device_health(device_id)                      → device status, online, heartbeat_age_seconds
  get_latest_readings(device_id)                    → newest frame + age_seconds
  get_sensor_history(device_id, from_time, to_time, limit=50)

parking-mcp
  get_parking_lot(lot_id)                           → lot header + slot count
  get_lot_states(lot_id, limit=200)                 → physical + logical per slot
  get_slot_state(lot_id, slot_id)                   → one slot with version
  get_occupancy_summary(lot_id)                     → counts + physical/logical disagreements
  get_availability(lot_id, from_time, to_time)      → slots free for the window
```

Every tool returns `{data, evidence_ids, as_of, truncated, next_cursor}`.

## 3. Run it

```bash
cd apps/api
# one process per server, token minted in-process for the run
uv run python -m src.mcp_servers parking-mcp --token "$(uv run python -c '
from src.mcp_servers.tokens import mint_token
print(mint_token(subject="run-1", tenant="demo", audience="parking-mcp", scopes=["get_lot_states"]))')"
```

Requires `MCP_TOKEN_SECRET`, `HUB_API_TOKEN` and a reachable `HUB_API_URL`.

## 4. Known gaps / carried forward

- `docs-mcp` has no endpoint to call; it needs a docs search API first (D3).
- Tenant scoping stops at the token: the hub's read endpoints are single-tenant, so
  cross-tenant isolation is enforced by deployment, not by a per-call filter. The
  `NOT_FOUND` exit gate is met by resource scoping only.
- Hosted transport (streamable HTTP), per-tool rate limits, and the 5 s deadline
  covering both hops are unmeasured until M9.
- Not verified against a live hub in this phase: the gate uses a fake transport.

## 5. Deviation report

Phase plan listed three servers; two were built. Reason: D3. Everything else in
the M5 exit criteria — tools list and call, typed envelope, limits, per-run token,
no write tool — is met.
