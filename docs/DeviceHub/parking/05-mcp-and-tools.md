# MCP and tools — parking

| | |
|---|---|
| Status | Draft for review |
| Parent | [Parking README](README.md) |
| Rule | Read-only MCP. No SQL. No writes. Wraps Rust APIs only |

## 1. Why MCP

MCP gives the agent a typed, discoverable boundary to three independently owned
capabilities:

```text
investigator
  ├── iot-mcp        → device + sensor facts
  ├── parking-mcp    → lot + slot + reservation facts
  └── docs-mcp       → manuals + past incidents (RAG)
```

Each server is a thin adapter over Rust HTTP endpoints. None connects to the
database. None can mutate state.

## 2. Server boundaries

| Server | Owns | Source API | Never does |
|---|---|---|---|
| `iot-mcp` | device health, readings, sensor windows | `hub-api /v1/devices/*` | write telemetry, control devices |
| `parking-mcp` | lot, slot state, reservations, events | `hub-api /v1/parking/*` | change reservations or slots |
| `docs-mcp` | manuals, procedures, past incidents | `agent-service /docs/*` | index telemetry, answer without citations |
| action path | action requests + approval | `hub-api /v1/agent/actions` | is **not** an MCP tool |

Actions are deliberately outside MCP: a write must pass the Rust policy gate and a
human approval, not a model-selected tool call.

## 3. Tool catalog

### 3.1 `iot-mcp`

| Tool | Input | Output |
|---|---|---|
| `get_device_health` | `device_id` | status, last_seen, heartbeat age, firmware |
| `get_device_status` | `device_id` | online/offline, boot_id, config version |
| `get_sensor_history` | `device_id`, `from`, `to`, `limit` | frames or aggregates |
| `get_latest_readings` | `device_id` | latest frame + age |
| `get_slot_occupancy` | `slot_id` | **physical** state + last transition |
| `compare_sensor_observations` | `slot_id`, `window` | per-channel stats and disagreement |

### 3.2 `parking-mcp`

| Tool | Input | Output |
|---|---|---|
| `get_parking_lot` | `lot_id` | lot, zones, slot counts |
| `get_slot_state` | `slot_id` | **physical + logical** + reservation |
| `get_active_reservations` | `lot_id`, `at` | active reservations |
| `get_reservation_history` | `slot_id` or `user_id`, `from`, `to` | reservation rows |
| `get_occupancy_summary` | `lot_id`, `at` | counts by state, confidence |
| `get_parking_events` | `slot_id`, `from`, `to` | ordered slot events |

### 3.3 `docs-mcp`

| Tool | Input | Output |
|---|---|---|
| `search_maintenance_manuals` | `query`, `device_model`, `k` | chunks + citations |
| `retrieve_sensor_documentation` | `sensor_model` | manual sections |
| `search_previous_incidents` | `query`, `incident_type`, `k` | past incidents + outcomes |
| `get_maintenance_procedure` | `procedure_id` | steps + safety notes |

### 3.4 Overlap resolution

| Question | Tool | Why |
|---|---|---|
| What does the sensor see? | `iot.get_slot_occupancy` | Physical fact only |
| What does the system think? | `parking.get_slot_state` | Physical + logical |
| How full is the lot? | `parking.get_occupancy_summary` | Aggregate |
| Did the sensor disagree? | `iot.compare_sensor_observations` | Channel-level evidence |

## 4. Tool contract

Every response uses one envelope:

```json
{
  "data": {},
  "evidence_ids": ["evt_...", "doc_..."],
  "as_of": "2026-11-23T10:15:02Z",
  "truncated": false,
  "next_cursor": null
}
```

Rules:

- `evidence_ids` are stable IDs the agent must cite.
- `as_of` is the data cutoff, not the request time.
- `truncated` is honest; the agent must not infer missing rows.
- Errors use a typed code, never a stack trace.

### 4.1 Error codes

| Code | Meaning |
|---|---|
| `INVALID_ARGUMENT` | Bad range, unknown enum, bad UUID |
| `NOT_FOUND` | Unknown or out-of-tenant subject |
| `FORBIDDEN` | Scope or tenant mismatch |
| `RATE_LIMITED` | Per-run or per-tool budget exceeded |
| `TIMEOUT` | Upstream exceeded the tool deadline |
| `UPSTREAM_ERROR` | Hub or docs service failed |

### 4.2 Limits

| Limit | Value |
|---|---|
| Max time range per call | 24 h |
| Max rows per page | 200 |
| Max pages per tool call | 5 |
| Tool timeout | 5 s |
| Tools per investigation | 12 |
| Tool calls per minute | 30 |

Limits are enforced server-side, not by prompt.

## 5. Authentication and authorization

| Principal | Token | Scope |
|---|---|---|
| Investigator run | per-run JWT | tenant, incident, read-only tool list |
| MCP server → hub | service token | fixed endpoint allow-list |
| MCP server → docs | service token | `docs:read` |
| Operator | user session | approve/reject only |

Rules:

- Token TTL ≤ 15 minutes.
- Audience = specific MCP server.
- Tenant comes from the token, never from tool input.
- A tool cannot escape its server's scope.
- Every tool call is logged with run ID, input hash, output hash, latency.

## 6. Resources

Read-only MCP resources:

| Resource | Content |
|---|---|
| `incident://{id}/summary` | Type, severity, subject, status |
| `lot://{id}/schema` | Zone and slot layout |
| `manual://{id}/index` | Section headings |
| `policy://actions` | Action catalog and risk tiers |

Resources are snapshots. The agent must still call tools for live evidence.

## 7. Testing

- List tools from an independent MCP client.
- Schema validation for every input.
- Contract tests for every output envelope.
- Forbidden-call tests: write endpoints must return `FORBIDDEN`.
- Tenant-isolation tests: cross-tenant IDs return `NOT_FOUND`.
- Timeout tests: upstream delay returns `TIMEOUT`.
- Prompt-injection test: tool output cannot alter the allow-list.

## 8. Open questions

- Separate processes per MCP server, or one process with three namespaces?
- Streamable HTTP or stdio for local development?
- Do we expose `get_occupancy_summary` to docs-mcp for incident reports?
