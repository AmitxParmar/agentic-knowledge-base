# P1 — Reservation prototype core

| | |
|---|---|
| Status | **Implemented and committed** — gates pass; P2 recorded separately |
| Parent | [Master phase plan](MASTER_PLAN.md) |
| Track | Prototype completion, inserted before M10 production hardening |
| Scope | Reservation reads, stable response shape, self-declared vehicle, past-time guard, logical slot projection, atomic reservation/slot events |
| Out of scope | Web UI, real auth/RLS, `core.outbox`, event consumers, new agents, hardware, ClickHouse |

## 0. Why this phase exists

M2 built the booking state machine and the concurrency guarantee, but the
prototype is not yet usable end to end:

- reservations can be created and transitioned, but not read back or listed;
- `vehicle_plate` exists in the data-model design but not in the schema/API;
- `parking.slot_state.logical` exists but reservation writes never project into it;
- the write and the slot-state/event record are not one transaction;
- there is no documented prototype boundary between M2 and M10.

This phase is the first item in the recommended order:

1. **Finish reservation prototype core** ← this phase
2. Close the reservation event contract (`core.outbox`, consumers)
3. Finish the user prototype (parking UI, booking flow, operator view)
4. Finish system-design diagrams and invariants
5. Pause M10 production hardening until the prototype is complete

M10 remains valid but is **paused for prototype completion**, not cancelled. The
M10 local-Docker slice stays as-is.

## 1. Decisions taken first

| # | Decision | Choice | Consequence |
|---|---|---|---|
| P1-D1 | Driver identity | Keep `user_id` optional and caller-supplied. No `core.app_user`, no login, no session. | This is an explicit auth placeholder. Read APIs accept `user_id` as a filter; real identity remains ADR-0009/M10 work. |
| P1-D2 | Vehicle identity | Add optional, self-declared `vehicle_plate`. No ANPR/RFID and no uniqueness claim. | The plate is display/search metadata only. It never authorizes entry or changes a reservation. |
| P1-D3 | Past bookings | Reject `starts_at <= now()` for new holds. | A replay of a previously valid idempotent request still returns its original row. |
| P1-D4 | Logical slot state | Project `CHECKED_IN > CONFIRMED > HELD` over non-ended reservations, with `BLOCKED`/`MAINTENANCE` winning from `slot.lifecycle`. | `slot_state.logical` is a coarse reservation projection, not a time-window availability answer. `availability` remains the window query. |
| P1-D5 | Physical CAS | Reservation projection writes `logical`, `reservation_id` and `updated_at` but does **not** advance `slot_state.version`. | `version` remains the sensor/physical compare-and-set token. Sensor transitions cannot be discarded because a reservation changed. |
| P1-D6 | Events in this phase | Append `parking.reservation.*` to `parking.slot_event` with `source = 'reservation'` in the same transaction as the reservation write and logical projection. | This is a local, atomic prototype event log, not the final domain-event contract. `core.outbox` and dispatch are P2. |
| P1-D7 | Existing contracts | All changes are additive to M2. Existing `POST` routes keep their shape; new fields are optional. | Existing hub/MCP/agent paths remain compatible. |
| P1-D8 | `ADJUST_RESERVATION` scope | The approved-action path remains cancellation-only in P1. Moving a reservation needs its own contract. | Every reservation write goes through one state-machine/projection path; no silent status jump. |

### 1.1 Why reservation events do not use a new table yet

`parking.slot_event` already permits `source = 'reservation'`. P1 uses that local
log atomically and leaves `core.outbox`, event schemas, dispatch, and SSE for P2.
Physical consumers (stale-frame check, flapping, sensor-offline, cooldown) must
read only `source in ('sensor', 'simulator')` so reservation events cannot look
like sensor liveness or physical transitions.

## 2. Deliverables

### 2.1 Schema (`0008_reservation_prototype.sql`)

- [x] `parking.reservation.vehicle_plate text` (nullable, max 32 characters)
- [x] `parking.reservation.updated_at timestamptz not null default now()`
- [x] `reservation_user_time_idx` for reservation reads
- [x] No destructive change, no table rename, no new service

### 2.2 Reservation engine (`apps/hub/src/parking.rs`)

- [x] `Reservation` response includes `vehicle_plate` and `updated_at`
- [x] `hold` accepts optional `vehicle_plate`
- [x] `hold` rejects a new booking whose `starts_at` is in the past
- [x] `hold`, `transition` and `expire` run reservation write + logical projection + event in one DB transaction
- [x] `slot_state.logical` and `reservation_id` follow P1-D4
- [x] read model returns slot code, zone, lot id and lot name with the reservation
- [x] `GET` by id and filtered list
- [x] approved `ADJUST_RESERVATION` cancellation uses the same projection path
- [x] `BLOCK_SLOT` / `UNBLOCK_SLOT` refresh the logical projection

### 2.3 HTTP (`apps/hub/src/api/parking.rs`, `apps/hub/src/api/mod.rs`)

- [x] `GET /v1/parking/reservations/{id}`
- [x] `GET /v1/parking/reservations?user_id=&status=&lot_id=&from=&to=&limit=`
- [x] `POST /v1/parking/reservations` accepts optional `vehicle_plate`
- [x] `starts_at_in_past` and `vehicle_plate_too_long` are `400`
- [x] list limit is capped (default 50, max 200)
- [x] no new token/role model in P1

### 2.4 Tests

- [x] hold → read/list → confirm → check-in → check-out updates logical state
- [x] hold projection is `HELD`; confirm is `CONFIRMED`; check-in is `OCCUPIED_LOGICAL`; check-out is `AVAILABLE`
- [x] cancel and expiry return the slot to the correct projected state
- [x] past `starts_at` is rejected
- [x] idempotent replay still returns the first reservation
- [x] reservation events are in the same transaction as the reservation row
- [x] physical event consumers ignore reservation events

## 3. API contract

### Create hold

```http
POST /v1/parking/reservations
{
  "slot_id": "<uuid>",
  "starts_at": "2026-12-02T10:00:00Z",
  "ends_at": "2026-12-02T12:00:00Z",
  "idempotency_key": "<text>",
  "user_id": "<uuid|null>",
  "vehicle_plate": "<text|null>"
}
```

`vehicle_plate`, `user_id` and `idempotency_key` semantics:

- `vehicle_plate` is optional, trimmed, and at most 32 characters.
- `user_id` is optional and is not authenticated in P1.
- `idempotency_key` remains required and tenant-scoped.

### Read one

```http
GET /v1/parking/reservations/{id}
```

### List

```http
GET /v1/parking/reservations?user_id=<uuid>&status=HELD&lot_id=<uuid>&from=...&to=...&limit=50
```

All filters are optional. `from`/`to` select reservations overlapping the window.
`limit` defaults to 50 and is capped at 200.

### Stable response shape

```json
{
  "id": "<uuid>",
  "slot_id": "<uuid>",
  "slot_code": "B-01",
  "zone": "Bench Row",
  "lot_id": "<uuid>",
  "lot_name": "Bench Lot",
  "user_id": "<uuid|null>",
  "vehicle_plate": "<text|null>",
  "status": "HELD",
  "starts_at": "...",
  "ends_at": "...",
  "hold_expires_at": "...|null",
  "checked_in_at": "...|null",
  "checked_out_at": "...|null",
  "created_at": "...",
  "updated_at": "..."
}
```

Existing create/transition responses remain the M2 reservation shape plus the two
new fields (`vehicle_plate`, `updated_at`). They do not gain join fields in P1.

## 4. State-machine rules

Reservation status transitions remain the M2 machine:

```text
HELD -> CONFIRMED -> CHECKED_IN -> COMPLETED
HELD -> EXPIRED
HELD | CONFIRMED -> CANCELLED
CONFIRMED -> NO_SHOW
```

Logical projection:

| Condition | `slot_state.logical` |
|---|---|
| `slot.lifecycle = blocked` | `BLOCKED` |
| `slot.lifecycle = maintenance` | `MAINTENANCE` |
| non-ended `CHECKED_IN` reservation | `OCCUPIED_LOGICAL` |
| non-ended `CONFIRMED` reservation | `CONFIRMED` |
| non-ended, unexpired `HELD` reservation | `HELD` |
| no such reservation | `AVAILABLE` |

`PARK-001`/`PARK-002` remain unimplemented. This phase makes their inputs
available; it does not add rules, incidents, or agent tools.

## 5. Preservation and non-goals

- No Python, web, docs site or Knowledge Base code changes.
- No new dependency.
- No `core.outbox` migration in P1.
- No RLS, login, SSO, sessions, roles or `core.app_user`.
- No ANPR/RFID, barrier, payment or real-lot claims.
- No change to the existing exclusion constraint or no-double-booking guarantee.
- No deletion or rewrite of M2–M10 phase records.

## 6. Acceptance gate

- `cargo fmt --check` passes.
- `cargo clippy --all-targets -- -D warnings` passes.
- Focused parking tests pass against a disposable Postgres.
- A hold can be read back by id and listed by `user_id`.
- A full hold → confirm → check-in → check-out path shows the expected logical
  state and leaves reservation events in `parking.slot_event`.
- An expired hold and no-show reservation release the logical slot.
- A reservation event does not increase flapping/offline counts or cause a sensor
  frame to be treated as stale.
- Existing M2 tests and the Knowledge Base remain untouched.

## 7. Evidence

Filled after implementation:

```text
Phase:   P1 — Reservation prototype core
Branch:  feat/parking-m9-observability-eval (existing working tree)
Commit:  uncommitted
Changed:
  apps/hub/migrations/0008_reservation_prototype.sql  (new)
  apps/hub/src/parking.rs                             (reads, projection, atomic event)
  apps/hub/src/api/parking.rs                         (GET by id, filtered list, validation)
  apps/hub/src/api/mod.rs                             (GET routes)
  apps/hub/src/actions.rs                             (cancel path + lifecycle projection)
  apps/hub/src/parking_events.rs                      (physical-only stale check)
  apps/hub/src/incidents.rs                           (physical-only flapping/offline queries)
  apps/hub/tests/parking.rs                           (P1 gates)
  apps/hub/tests/parking_events.rs                    (reservation event isolation)
  apps/hub/tests/actions.rs                           (new HoldRequest field)
  docs/DeviceHub/parking/P1_RESERVATION_PROTOTYPE.md  (this record)
  docs/DeviceHub/parking/{README,MASTER_PLAN,09-roadmap}.md (indexes, additive)
  docs/DeviceHub/parking/M10_PRODUCTION_READINESS.md  (pause note, additive)
Tests run:
  cargo fmt --check                                      clean
  cargo clippy -p devicehub-hub --all-targets -D warnings clean
  migrations_apply_and_seed_once                         ok
  booking_engine_gates                                   ok
  occupancy_and_simulator_gates                          ok
  incident_engine_gates                                  ok
  action_gates + reclaim_stale_action                    ok (2 passed)
Gate evidence:
  POST held B-01 with vehicle_plate=P1-SMOKE           201
  GET /v1/parking/reservations/{id}                     200, joined slot/zone/lot
  GET /v1/parking/reservations?status=HELD&lot_id=     200, one row
  GET /v1/parking/lots/{id}/states                      B-01 logical=HELD
  hold -> confirm -> check-in -> check-out              HELD -> CONFIRMED ->
                                                        OCCUPIED_LOGICAL -> AVAILABLE
  expired hold / no-show                                logical returns to AVAILABLE
  reservation event between physical events             physical frame not stale
  old M2/M3/M4/M7 DB suites                             green
Live smoke:
  API bin against disposable Postgres, port 18080; /healthz=200
Known gaps:
  - No web UI or Next proxy routes (P3).
  - core.outbox contract is P2; dispatcher/SSE remains P3.
  - user_id remains a caller-supplied placeholder; no app_user/login (post-P5; see P4).
  - Logical projection is coarse/current, not a per-window availability answer.
  - PARK-001/PARK-002 still unimplemented.
  - ADJUST_RESERVATION remains cancellation-only in P1.
Decisions needed:
  - Confirm the P1-D4 logical projection rule before P2/P3 depend on it.
  - Confirm cancellation-only ADJUST_RESERVATION for the prototype.
Next phase ready:
  P2 only after P1 review. Do not resume M10 hardening yet.
```

## 8. Follow-on order

| Phase | Scope | Starts only after |
|---|---|---|
| **P1** | Reservation prototype core | This document reviewed |
| **P2** | Reservation event contract: `core.outbox`, `parking.reservation.*`, `parking.action.decided`, dispatcher/SSE decision | P1 gate |
| **P3** | User prototype: parking availability page, hold/confirm/cancel flow, reservation status, operator incident/approval view | P2 contract stable |
| **P4** | System design closure: state diagrams, event catalog, tenant/user/auth model, invariants, sequence diagrams — [P4 record](P4_SYSTEM_DESIGN_CLOSURE.md) | P3 UI proves the flows; complete for review |
| **P5** | Resume M10 production hardening | P4 accepted |
