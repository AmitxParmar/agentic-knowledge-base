# M3 — Event engine and simulator

| | |
|---|---|
| Status | **Implemented** — gates pass, not committed |
| Parent | [Master phase plan](MASTER_PLAN.md) |
| Scope | sensor frame → slot state, `parking.slot_event`, 200-slot simulator, states API |
| Out of scope | Calibration table, incidents, MCP, agent, commands, ClickHouse |

## 0. Decisions taken (change before code if you disagree)

| # | Decision | Value | Why |
|---|---|---|---|
| D1 | Debounce | 3 consecutive consistent samples | One noisy read must not move a slot; 3 is the smallest number that survives a single bad frame |
| D2 | Late-frame window | 30 s | Older frames are evidence, never state; matches `04-events-and-incidents.md` |
| D3 | Debounce + dedupe storage | process memory, not a table | `shortcut:` one hub instance (ADR-0014); a restart costs one re-debounce, never a wrong state |
| D4 | Duplicate detection | highest `(device, boot_id, seq)` per boot | Matches `core.telemetry_event` uniqueness, no extra table |
| D5 | Concurrency | `select … for update` on `slot_state` + `version` CAS on update | A frame and a sweep must not interleave |
| D6 | `parking.calibration` | **not created** | Thresholds are `[HW-TBD]`; inventing them would fake hardware truth |
| D7 | Fault injection | by slot index: 0 stuck, 1 flapping, 2 silent, rest normal | Run is reproducible; bench sensors cannot produce these on demand |

## 1. Checklist

### Schema

- [x] `0004_parking_events.sql`: `parking.slot_state` (`physical`, `logical`, `version`, `last_event_id`)
- [x] `0004_parking_events.sql`: `parking.slot_event` (`event_type`, `source`, `occurred_at`, `payload`)
- [x] `slot_event_slot_time_idx`, `slot_event_tenant_type_idx`
- [x] Idempotent backfill: state row for every existing slot

### Engine (`apps/hub/src/parking_events.rs`)

- [x] `Ingestor::ingest` — channel → slot via `parking.slot_sensor`
- [x] Duplicate frame → `DuplicateFrame`, no event
- [x] Frame outside the lateness window, or older than the last event → `Stale`
- [x] Same target as current state → `Unchanged` (debounce counter reset)
- [x] `< DEBOUNCE_SAMPLES` → `Debouncing { samples }`
- [x] Transition: append `slot_event` + CAS `slot_state` in one transaction
- [x] `lot_states` — physical/logical state per slot in a lot

### Simulator (`apps/hub/src/simulator.rs`, `src/bin/simulator.rs`)

- [x] Seed `SIM Lot` → 1 zone → 200 `virtual` slots on one `simulated` device (`sim-000`…`sim-199`)
- [x] Drive frames through the real ingest path, not a shortcut
- [x] Faults: stuck occupied, flapping (6-tick period), silent sensor
- [x] Retransmitted frames (every 37th) and one very late frame per run
- [x] Report: frames, transitions, debounced, unchanged, duplicates, stale, state tally

### HTTP

- [x] `GET /v1/parking/lots/{id}/states` behind the existing bearer token
- [x] Unknown lot → `404 {"error":"lot_not_found"}`

### Gate evidence

- [x] 3 consistent samples → 1 event; a 4th contrary sample → no rewind
- [x] Duplicate frame → 0 extra events
- [x] Late frame (600 s) → `Stale`, state unchanged
- [x] Unknown channel → `UnknownSensor`
- [x] Simulator run → 200 states, stuck slot 1 event, flapping slot > 2 events
- [x] `cargo fmt`, `cargo clippy -D warnings`, `cargo test` pass
- [x] Knowledge Base, telemetry routes, web app untouched (no Python or web file changed)
- [ ] `uv run pytest` — not run; no Python file changed in this phase

## 2. API shape

```http
GET /v1/parking/lots/{lot_id}/states
→ 200 [{"slot_id","code","zone","physical","logical","version","updated_at"}]
→ 404 {"error":"lot_not_found"}
```

```bash
# drive the fleet (migrates first, safe on a fresh database)
HUB_DATABASE_URL=postgres://... cargo run --bin simulator
SIM_SLOTS=200 SIM_TICKS=40 SIM_INTERVAL_MS=500 HUB_DATABASE_URL=... cargo run --bin simulator
→ {"ticks":30,"frames":6132,"transitions":404,"debounced":808,"unchanged":4757,
   "duplicates":162,"stale":1,"unknown_sensor":0,"occupied":100,"free":99,"unknown":1}
```

## 3. Stop report

```text
Phase:   M3 — Event engine and simulator
Branch:  main (uncommitted working tree)
Commit:  none yet
Changed: apps/hub/migrations/0004_parking_events.sql  (new)
         apps/hub/src/parking_events.rs               (new)
         apps/hub/src/simulator.rs                    (new)
         apps/hub/src/bin/simulator.rs                (new)
         apps/hub/src/api/parking.rs                  (+ states handler)
         apps/hub/src/api/mod.rs                      (+ 1 route)
         apps/hub/src/lib.rs                          (+ 2 modules)
         apps/hub/tests/parking_events.rs             (new)
         docs/DeviceHub/parking/M3_EVENTS_SIMULATOR.md (new)
         docs/DeviceHub/parking/{MASTER_PLAN,09-roadmap}.md (status)
Tests run:
  cargo fmt --check                      clean
  cargo clippy --all-targets -D warnings clean
  cargo test (TEST_DATABASE_URL=local Postgres 16)
     migrations_apply_and_seed_once      ok
     booking_engine_gates                ok   (M2 unchanged)
     occupancy_and_simulator_gates       ok   (6 gates, 12 s)
Live hub (curl, db seeded by the simulator binary):
  no token                              401
  GET lots/{SIM}/states                 200, 200 states
  SIM-000                               OCCUPIED, version 1
  unknown lot                           404
Known gaps:
  - No MQTT → ingest wiring: IR thresholds are [HW-TBD], so a real frame
    still cannot be trusted to mean "occupied". Sensor frames only arrive
    from the simulator or tests today.
  - Debounce/dedupe counters are per process; two hubs would double-count.
  - `calibration` not modelled (D6). No per-sensor polarity or distance.
  - `parking.lot_sensor` (count sensor per lot) still unused.
  - slot_event has no retention/downsampling policy; fine at 200 slots.
  - logical state (`AVAILABLE`/`OCCUPIED`/…) is not yet driven by reservations.
Decisions needed:
  - Debounce N=3 and 30 s lateness window stay? (D1, D2)
  - Add `parking.calibration` once the IR sensor is confirmed, or keep
    thresholds in device firmware?
Open gate:
  - G1 (Data) asks for an RLS test; RLS is deferred to M10 and is not
    implemented, so G1 is waived in writing for M2/M3 rather than silently
    passed. Tracked in 09-roadmap.md.
```

## 4. Follow-ups this phase created

| Item | Belongs to |
|---|---|
| MQTT topic → `Ingestor::ingest` (needs confirmed IR thresholds) | M3.1 / hardware |
| `parking.calibration` + polarity/height per sensor | after `[HW-TBD]` resolves |
| Logical state driven by reservations (double-parked detection) | M4 |
| Incident rules on `slot_event` | M4 |
| Move debounce counters into Postgres if the hub scales out | M10 |
