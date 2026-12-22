# M4 — Incident engine

| | |
|---|---|
| Status | **Implemented** — gates pass, not committed |
| Parent | [Master phase plan](MASTER_PLAN.md) |
| Scope | `core.incident` + evidence, 3 deterministic rules, lifecycle, incident API |
| Out of scope | Remaining 7 rules, SSE incident events, agent, MCP, actions, ClickHouse |

## 0. Decisions taken (change before code if you disagree)

| # | Decision | Value | Why |
|---|---|---|---|
| D1 | Rule subset for V1 | `PARK-003` unreserved occupancy, `PARK-005` sensor offline, `PARK-006` flapping | The only three the current data can decide; the other seven need logical slot state, a lot count sensor, or reservation lifecycle that does not exist yet |
| D2 | Where rules are evaluated | after the slot transition commits, plus the worker heartbeat sweep | A rule bug must never roll back real occupancy; the sweep re-checks the same conditions on a clock |
| D3 | Dedupe | partial unique index on `(tenant_id, rule_id, subject_type, subject_id)` where status is active; insert targets it | One active incident per fault by construction, not by hope |
| D4 | Repeat hits | bump `occurrence_count` + `updated_at`; evidence only on the first hit | A flapping sensor must not grow an unbounded evidence log |
| D5 | Lifecycle | `open` → `resolved` (operator, with one of 4 resolutions) or auto-`resolved`/`fixed` when the condition ends | No silent disappearance: every closure has a reason and a timestamp |
| D6 | Flapping threshold | 6 transitions inside 120 s | Below the debounce noise floor (3 samples), above a normal car arriving and leaving |
| D7 | Offline threshold | 10 min without telemetry **or** slot events | Simulator produces slot events only, so presence must be judged from both |
| D8 | SSE | **not added** — incident polling via `GET /v1/incidents` | `04-events-and-incidents.md` wants incident SSE; it needs a second event type in the existing replay stream. Deferred, not pretended |
| D9 | `core.incident` shape | created directly with `domain`, `subject_type`, `subject_id`, nullable `device_id`, `resolution` | `parking/03-data-model.md` §4.1 specified create-then-alter only because it assumed the table already existed |

## 1. Checklist

### Schema (`apps/hub/migrations/0005_incidents.sql`)

- [x] `core.incident` with severity/status checks, `occurrence_count`, `opened_at`/`updated_at`/`resolved_at`, `resolution`
- [x] `incident_resolution_matches_status`: a resolved row must carry `resolved_at`, an active row must not
- [x] `incident_active_dedupe` partial unique index (D3) + `incident_tenant_status_idx`
- [x] `core.incident_evidence`: append-only, M4 kinds (`rule_hit`, `slot_event`, `reservation`, `occupancy_snapshot`, `note`, …)

### Engine (`apps/hub/src/incidents.rs`)

- [x] `Rule` descriptors (`id`, `incident_type`, `severity`, `subject_type`) — one subject type per rule
- [x] `open_or_touch`: insert-or-bump against the dedupe index; `rule_hit` evidence on creation
- [x] `on_transition`: `PARK-003` when a slot turns `OCCUPIED` with no reservation covering now; closes as `fixed` when it turns `FREE`; `PARK-006` when the slot crosses the transition threshold
- [x] `sweep`: `PARK-005` for mapped devices silent past the threshold; closes `PARK-005` when the device reports again; closes `PARK-006` when transitions fall below threshold
- [x] `list`, `detail` (incident + evidence), `resolve` (explicit, one-shot, `AlreadyClosed` otherwise)

### Wiring

- [x] `parking_events::ingest` evaluates rules after `tx.commit()`; failures are logged, never fatal
- [x] `worker::sweep_loop` runs `incidents::sweep` on the existing heartbeat tick
- [x] Routes: `GET /v1/incidents`, `GET /v1/incidents/{id}`, `POST /v1/incidents/{id}/resolve`

### Gate evidence (`apps/hub/tests/incidents.rs`)

- [x] `PARK-003` opens once, repeat frames do not duplicate, leaving resolves `fixed`, re-occupying opens a new row
- [x] `PARK-006` keeps one incident and accumulates occurrences over 8 transitions
- [x] Operator resolve records `false_positive`, second resolve returns `AlreadyClosed`, evidence timeline has `rule_hit` + `note`
- [x] `PARK-005`: sweep flags a silent device once, does not duplicate, closes `fixed` after frames resume
- [x] Simulator run: `SIM-000` → one `PARK-003`, `SIM-001` → one `PARK-006`, `SIM-002` silent → no slot rule; zero duplicate active incidents

## 2. API shape

```text
GET  /v1/incidents?status=open&limit=50     → flat list, newest first
GET  /v1/incidents/{id}                     → { incident, evidence[] }
POST /v1/incidents/{id}/resolve             → { resolution, note? } → incident
                                             resolution ∈ fixed | false_positive | duplicate | accepted_risk
```

Auth: same bearer token as the rest of the hub. Resolving is a record of a human
decision; it cannot command a device.

## 3. Stop report

| Check | Command | Result |
|---|---|---|
| Format | `cargo fmt --check` | clean |
| Lint | `cargo clippy --all-targets -- -D warnings` | clean |
| Tests | `TEST_DATABASE_URL=… cargo test` | `migrations_apply_and_seed_once`, `booking_engine_gates`, `occupancy_and_simulator_gates`, `incident_engine_gates` all ok |
| Smoke | `SIM_TICKS=25 cargo run --bin simulator` + `cargo run --bin api` | 200 slots → 100 occupied / 99 free / 1 unknown; afterwards 101 open `PARK-003`, 1 open `PARK-006`, 710 evidence rows |
| Smoke | `GET /v1/incidents` without token | 401 |
| Smoke | `GET /v1/incidents?status=open&limit=1` | incident JSON incl. `SIM-199 occupied without a reservation` |
| Smoke | `GET /v1/incidents/{id}` | evidence `["rule_hit"]` |
| Smoke | `POST /v1/incidents/{id}/resolve` `false_positive` | 200, status `resolved`; re-resolve → 409 `incident_not_active` |

Gate **G3 (Determinism)** evidenced: rules fire without an LLM, and replaying the
same frames produces the same incident rows (dedupe holds across the run).

Gate **G1 (Data)** still has no RLS test — recorded as waived in
[09-roadmap](09-roadmap.md), unchanged by this phase.

## 4. Follow-ups this phase created

1. SSE incident events on `/v1/stream` (D8) — needs a second broadcast type.
2. The other seven rules need logical slot state written by reservations (`PARK-002`, `PARK-004`, `PARK-009`) and lot count sensors (`PARK-010`).
3. `core.incident` has no RLS yet; M10 owns that, and the API leaks nothing because it is single-tenant today.
4. Incident severity is fixed per rule; context-based escalation is M6 work.
