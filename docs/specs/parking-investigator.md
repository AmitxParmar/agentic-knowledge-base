# Spec: Parking Investigator Agent

## Purpose

The parking domain's only agent. Given an incident, it collects evidence, retrieves
relevant documentation and past incidents, and produces a citation-backed diagnosis
with an optional action request.

It never changes slot, reservation, threshold or approval state.

## Justification against PRD Non-Goals

- Adds exactly **one** agent. Multi-agent delegation remains excluded by
  `PROJECT_SCOPE.md` §4 and ADR-0011 until an evaluation gate is passed.
- Read-only tools. Consequential writes go through `hub-api` and human approval
  (ADR-0005, ADR-0017).
- No motor, pin, threshold or safety decision is delegated to the LLM.
- Reuses the existing model gateway and RAG primitives; it does not add a provider.

## Dependencies

- `docs/DeviceHub/parking/06-investigator-agent.md` (detailed design)
- `docs/DeviceHub/parking/05-mcp-and-tools.md` (tool contracts)
- `docs/DeviceHub/parking/07-approval-and-actions.md` (action path)
- ADR-0011 (single agent), ADR-0005 (request only), ADR-0003 (model gateway)
- `agent.*` and `docs.*` schemas; read access only to Rust APIs

## Scope

This spec covers the investigator only. MCP server implementation, incident rules,
approval execution and UI are separate specs/documents.

## Inputs

| Input | Description |
|---|---|
| `incident_id` | Incident to investigate |
| `tenant_id` | Derived from the scoped token, never from input |
| `evidence_window` | Incident open time ± margin |
| `budgets` | Tool, token, time and hypothesis limits |

## Outputs

| Output | Description |
|---|---|
| `report` | JSON matching the report schema in the detailed design |
| `evidence_ids` | Slot events, telemetry windows, reservations, doc chunks |
| `confidence` | Calibrated value, or `null` in degraded mode |
| `unknowns` | What could not be determined |
| `action_request` | Optional; `pending_approval`, never executed by the agent |
| progress events | Named stages only; no chain-of-thought or raw prompts |

## Tools

| Tool | Server | Read-only |
|---|---|---|
| `get_device_health`, `get_sensor_history`, `get_slot_occupancy` | `iot-mcp` | yes |
| `get_slot_state`, `get_active_reservations`, `get_parking_events` | `parking-mcp` | yes |
| `search_maintenance_manuals`, `search_previous_incidents` | `docs-mcp` | yes |
| `request_action` | `hub-api` (not MCP) | no; policy + approval |

## Behavior

```text
load incident
  → collect device evidence
  → collect parking evidence
  → retrieve docs
  → hypothesize (≤ 3)
  → verify citations and contradictions
  → compose report
  → optional action request
  → finalize
```

Rules:

- A claim without a valid evidence ID or doc citation is rejected.
- A late or conflicting event is recorded as contradicting evidence, not ignored.
- Budget exhaustion produces a partial report with explicit gaps.
- Invalid model output gets one repair attempt, then degraded mode.

## Non-Goals

- No multi-agent supervisor or handoffs in V1.
- No direct SQL, MQTT, device credentials or write tools.
- No approval or execution by the agent.
- No raw prompt or reasoning trace exposure.
- No telemetry embedding; telemetry is queried as typed rows.

## Acceptance

- [ ] Report cites at least one slot event and one doc chunk for the reference incident.
- [ ] Unknown evidence IDs are rejected by the validator.
- [ ] Model outage produces a valid degraded report.
- [ ] Action request is `pending_approval`; direct execution is impossible.
- [ ] Worker restart resumes without a duplicate report.
- [ ] 50-scenario evaluation meets the targets in the detailed design.
