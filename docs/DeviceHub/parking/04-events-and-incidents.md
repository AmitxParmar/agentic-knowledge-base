# Events and incidents — parking

| | |
|---|---|
| Status | Draft for review |
| Parent | [Parking README](README.md) |
| Reuses | [DeviceHub EVENT_CONTRACTS](../EVENT_CONTRACTS.md) |
| Rule | Deterministic rules open incidents; the LLM never does |

## 1. Two event planes

| Plane | Transport | Examples |
|---|---|---|
| **Device telemetry** | MQTT `dh/v1/d/{id}/telemetry` | distance, IR channels, seq, boot_id |
| **Domain events** | `core.outbox` → dispatcher → SSE / consumers | slot occupied, reservation confirmed, incident opened |

Device telemetry keeps the existing v1 envelope. Parking does **not** add new MQTT
topics in V1. Domain events are internal and transactional.

## 2. Domain event envelope

```json
{
  "event_id": "0192f3c4-...",
  "event_type": "parking.slot.occupied",
  "schema_version": 1,
  "tenant_id": "0192f3c4-...",
  "occurred_at": "2026-11-23T10:15:02.481Z",
  "recorded_at": "2026-11-23T10:15:02.612Z",
  "producer": "hub-worker",
  "correlation_id": "0192f3c4-...",
  "causation_id": "0192f3c4-...",
  "subject": { "type": "slot", "id": "0192f3c4-..." },
  "payload": { "from": "FREE", "to": "OCCUPIED", "source": "sensor" }
}
```

Rules:

- `event_id` is stable across retries. P2 uses the existing UUIDv4 convention;
  UUIDv7 remains a P4 data-model cleanup.
- `occurred_at` is event time; `recorded_at` is database time.
- Consumers must ignore unknown fields.
- Removing or re-typing a field requires `schema_version + 1`.
- MQTT payloads never carry `tenant_id`; it is derived from device identity.
- Internal outbox events carry `tenant_id` for routing. It is set server-side and
  must never be accepted from a client, topic or model output.

P2 writes the reservation and action events below to `core.outbox` in the same
transaction as the state change. P3 adds the worker dispatcher and the
`/v1/parking/stream` browser transport. See
[P2](P2_RESERVATION_EVENT_CONTRACT.md) and [P3](P3_USER_PROTOTYPE.md).

## 3. Event catalog

| Event | Producer | Payload |
|---|---|---|
| `parking.slot.occupied` | occupancy | `from`, `to`, `device_id`, `boot_id`, `seq` |
| `parking.slot.vacated` | occupancy | same |
| `parking.slot.unknown` | occupancy | `reason`: offline / stale / invalid |
| `parking.reservation.held` | booking | `reservation_id`, `slot_id`, `hold_expires_at` |
| `parking.reservation.confirmed` | booking | `reservation_id`, `time_range` |
| `parking.reservation.cancelled` | booking | `reason` |
| `parking.reservation.expired` | booking | `reason` |
| `parking.reservation.checked_in` | booking | `at` |
| `parking.reservation.checked_out` | booking | `at` |
| `parking.reservation.no_show` | booking | `grace_until` |
| `parking.incident.opened` | incident | `incident_id`, `type`, `severity` |
| `parking.incident.updated` | incident | `status`, `resolution` |
| `parking.action.requested` | actions | `action_id`, `type`, `risk` |
| `parking.action.decided` | actions | `action_id`, `decision` |
| `parking.action.completed` | actions | `action_id`, `status`, `result` |
| `parking.action.failed` | actions | `action_id`, `status`, `reason` |
| `parking.action.cancelled` | actions | `action_id`, `status` |
| `parking.action.expired` | actions | `action_id`, `status`, `reason` |
| `parking.action.reclaimed` | actions | `action_id`, `status`, `previous_status` |

## 4. Detection pipeline

```text
MQTT telemetry
  → validate schema + device identity
  → map device → slot
  → debounce (N samples / T ms)
  → physical transition
  → append slot_event
  → update slot_state (transaction)
  → evaluate rules
  → open / update incident
  → outbox event
  → SSE to dashboard
```

Ordering rules:

- Dedupe on `(device_id, boot_id, seq)` — already enforced by the hub.
- Late frames are accepted only inside the lateness window (default 30 s).
- A late frame never rewinds a newer physical state; it is stored as evidence.
- Each transition uses a compare-and-set on `slot_state.version`.

## 5. Rules

| Rule ID | Condition | Incident type | Severity |
|---|---|---|---|
| `PARK-001` | Physical `OCCUPIED`, active reservation exists, logical not reserved | `OCCUPANCY_MISMATCH` | medium |
| `PARK-002` | Physical `FREE`, logical `CONFIRMED`/`OCCUPIED_LOGICAL` | `RESERVATION_MISMATCH` | medium |
| `PARK-003` | Physical `OCCUPIED` and no active reservation | `UNRESERVED_OCCUPANCY` | high |
| `PARK-004` | Confirmed reservation, no check-in after grace | `RESERVATION_NO_SHOW` | low |
| `PARK-005` | Device heartbeat missing > timeout | `SENSOR_OFFLINE` | high |
| `PARK-006` | ≥ N transitions in T seconds | `SENSOR_FLAPPING` | medium |
| `PARK-007` | Transition not allowed by the state machine | `IMPOSSIBLE_TRANSITION` | high |
| `PARK-008` | Two sensors disagree about one slot | `CONFLICTING_SENSORS` | high |
| `PARK-009` | Lot occupancy ≠ sum of slot states | `AGGREGATE_MISMATCH` | medium |
| `PARK-010` | Slot `BLOCKED` but physically occupied | `BLOCKED_SLOT_OCCUPIED` | low |

Rules are pure functions over:

- current `slot_state`
- recent `slot_event` window
- active `reservation`
- device presence
- rule config (thresholds, grace, debounce)

Rules never call an LLM and never write reservation state.

## 6. Deduplication

Active incident key:

```text
(tenant_id, rule_id, subject_type, subject_id)
```

A partial unique index on open statuses prevents duplicate active incidents:

```sql
create unique index incident_active_dedupe
  on core.incident (tenant_id, rule_id, subject_type, subject_id)
  where status in ('open','investigating','awaiting_approval','mitigating');
```

Before creating the index, backfill existing device incidents:

```sql
update core.incident
set subject_type = 'device', subject_id = device_id
where subject_id is null;
```

Resolution is explicit: `fixed`, `false_positive`, `duplicate`, `accepted_risk`.

## 7. Incident lifecycle

```text
open
  → investigating          (agent run starts)
  → awaiting_approval      (agent requested a consequential action)
  → mitigating             (approved action executing)
  → resolved               (verified)
  → closed                 (resolution recorded)
```

Branches:

- `open → closed` with `false_positive`.
- `open → closed` with `duplicate`.
- `awaiting_approval → investigating` when the proposed action is rejected.

The operator can always resolve manually. The agent cannot.

## 8. Evidence

| Kind | Content |
|---|---|
| `rule_hit` | rule ID, inputs, threshold values |
| `telemetry_window` | frame IDs or copied JSON, time range |
| `slot_event` | transition IDs and timestamps |
| `reservation` | reservation snapshot |
| `occupancy_snapshot` | lot/zone/slot states at detection |
| `doc_citation` | document ID, chunk ID, quote |
| `tool_result` | MCP tool name, input, output hash |
| `action_outcome` | action ID, decision, result |

Evidence is append-only. Telemetry evidence is copied or pinned before the 48 h sweep.

## 9. SSE contract

| Event | Payload |
|---|---|
| `reservation.updated` | full outbox envelope: `event_type`, `subject_id`, `payload` |
| `slot.updated` | slot ID, physical, logical, version |
| `incident.opened` | incident ID, type, severity |
| `incident.updated` | status, resolution |
| `investigation.progress` | stage, tool name, evidence count |
| `action.updated` | full outbox envelope: `event_type`, `subject_id`, `payload` |

P3 wires `reservation.updated` and `action.updated` on the dedicated
`/v1/parking/stream`, using `core.outbox.id` as the monotonic event id. The
telemetry `/v1/stream` and its `device.state` cursor are unchanged. A cursor
older than the replay window receives `resync`, which tells the client to
refetch current state. `slot.updated`, incident frames and investigation frames
remain future work.

The browser reconnects with `Last-Event-ID`. No chain-of-thought or raw prompts are
ever sent.

## 10. Latency targets

| Path | Target |
|---|---|
| telemetry → slot state | ≤ 2 s p95 |
| state transition → incident | ≤ 5 s p95 |
| incident → investigation started | ≤ 10 s p95 |
| incident → dashboard | ≤ 1 s p95 |

## 11. Open questions

- Is 30 s the right lateness window for the bench device?
- Do we need per-rule cooldowns in addition to dedupe?
- Should `SENSOR_FLAPPING` suppress `OCCUPANCY_MISMATCH` while active?
