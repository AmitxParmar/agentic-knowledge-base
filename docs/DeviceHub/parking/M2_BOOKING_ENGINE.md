# M2 — Booking engine

| | |
|---|---|
| Status | **Implemented** — gates pass, not committed |
| Parent | [Master phase plan](MASTER_PLAN.md) |
| Scope | `parking.*` tables + reservation lifecycle + availability API |
| Out of scope | Motor/commands, incidents, sensors→slot mapping, agent, simulator, ClickHouse |

## 0. Decisions taken (change before code if you disagree)

| # | Decision | Value | Why |
|---|---|---|---|
| D1 | Hold TTL | 10 min | Long enough to pay/enter, short enough to free a blocked slot |
| D2 | Check-in window | `starts_at - 15 min` … `ends_at` | Early arrival allowed, late arrival is a no-show |
| D3 | No-show grace | 15 min after `starts_at` | Same number as D2, one number to remember |
| D4 | Driver identity | Deferred; `user_id` nullable, no FK | No `core.app_user` table exists yet; do not invent auth in M2 |
| D5 | No double booking enforced by | DB exclusion constraint, not application checks | A race between two requests must lose at the DB |

## 1. Checklist

### Schema

- [x] `0003_parking.sql`: `parking.lot`, `zone`, `slot`, `slot_sensor`, `lot_sensor`
- [x] `0003_parking.sql`: `parking.reservation` + `unique (tenant_id, idempotency_key)`
- [x] `btree_gist` + `reservation_no_overlap` exclusion constraint (HELD/CONFIRMED/CHECKED_IN)
- [x] Idempotent seed: 1 lot → 1 zone → 3 bench slots mapped to `l` / `c` / `r`

### Engine (`apps/hub/src/parking.rs`)

- [x] `hold` — insert `HELD`, `hold_expires_at = now() + 10 min`
- [x] `hold` replays the same result for a repeated `idempotency_key`
- [x] `confirm` — `HELD` → `CONFIRMED`, refused when the hold already expired
- [x] `cancel` — `HELD` / `CONFIRMED` → `CANCELLED`
- [x] `check-in` — `CONFIRMED` → `CHECKED_IN` inside the window
- [x] `check-out` — `CHECKED_IN` → `COMPLETED`
- [x] `expire` — hold past TTL → `EXPIRED`; confirmed past grace → `NO_SHOW`
- [x] `expire` runs on the existing worker sweep tick

### HTTP

- [x] `POST /v1/parking/reservations` (hold)
- [x] `POST /v1/parking/reservations/{id}/{action}` (`confirm`, `cancel`, `check-in`, `check-out`)
- [x] `GET /v1/parking/availability?lot_id=&from=&to=`
- [x] `GET /v1/parking/lots` (needed to discover a `lot_id`; not in the original list)
- [x] `POST` allowed in CORS; routes behind the existing bearer token

### Gate evidence

- [x] 50 concurrent holds on one slot → exactly 1 `HELD`, 49 `409`
- [x] Expired hold cannot be confirmed
- [x] Duplicate request returns the same reservation, not a second row
- [x] `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test` pass
- [x] Knowledge Base and the telemetry routes unchanged (no Python or web file touched)
- [ ] `uv run pytest` — not run; no Python file changed in this phase

## 2. API shapes

```http
POST /v1/parking/reservations
{"slot_id":"<uuid>","starts_at":"2026-11-24T10:00:00Z","ends_at":"2026-11-24T12:00:00Z","idempotency_key":"<text>"}
→ 201 {"id","slot_id","status":"HELD","hold_expires_at",...}
→ 409 {"error":"slot_taken"} | {"error":"invalid_window"}
→ 200 same body as 201 when the key was already used
```

```http
POST /v1/parking/reservations/{id}/confirm
→ 200 {"status":"CONFIRMED"} | 409 {"error":"hold_expired"} | 404
```

```http
GET /v1/parking/availability?lot_id=<uuid>&from=...&to=...
→ 200 [{"slot_id","code","zone","kind","lifecycle","available":true}]
```

## 3. Stop report

```text
Phase:   M2 — Booking engine
Branch:  main (uncommitted working tree)
Commit:  none yet
Changed: apps/hub/migrations/0003_parking.sql        (new)
         apps/hub/src/parking.rs                     (new)
         apps/hub/src/api/parking.rs                 (new)
         apps/hub/src/api/mod.rs                     (+5 routes, POST in CORS)
         apps/hub/src/lib.rs                         (+1 module)
         apps/hub/src/worker/mod.rs                  (+ expiry sweep on the heartbeat tick)
         apps/hub/tests/parking.rs                   (new)
         apps/hub/tests/migrate.rs                   (+ parking schema reset, + slot count)
Tests run:
  cargo fmt --check                      clean
  cargo clippy --all-targets -D warnings clean
  cargo test (TEST_DATABASE_URL=local Postgres 16)
     migrations_apply_and_seed_once      ok
     booking_engine_gates                ok   (4 gates, 3.6 s)
     other binaries                      0 tests
Gate evidence (cargo test):
  50 concurrent holds, same slot        winners=1, conflicts=49, rows=1
  expired hold -> confirm               Rejected { reason: hold_expired }
  same idempotency_key twice            same id, 1 row
  same key, different slot              KeyReused
  held slot                             available=false, other 2 true
Gate evidence (live hub, curl):
  no token                              401
  POST reservations                     201 (200 on retry)
  second key, same slot                 409 slot_taken
  confirm                               200
  check-in outside window               409
  availability after confirm            B-01 false, B-02/B-03 true
  unknown action / bad window            400
Known gaps:
  - No web UI. The dashboard still shows telemetry only.
  - No roles: driver vs operator scoping needs auth (M10).
  - parking.lot_sensor, slot_sensor are seeded but unused until M3.
  - RLS deferred (M10); single seeded tenant is resolved per query.
  - Holds are swept by the worker; the API alone does not expire them.
Decisions needed:
  - Keep 10 min hold / 15 min window / 15 min grace? (D1-D3)
  - Web booking UI in M3 or later?
```

## 4. Follow-ups this phase created

| Item | Belongs to |
|---|---|
| Sensor → slot occupancy mapping, debounce | M3 |
| Booking UI on `/devicehub` | M3 or M4 |
| Driver/operator roles and RLS | M10 |
| Slot events and incident rules | M4 |

## 5. P1 extension

The reservation prototype core added after M2 is recorded separately in
[P1_RESERVATION_PROTOTYPE](P1_RESERVATION_PROTOTYPE.md). It adds read APIs,
`vehicle_plate`, past-start rejection, `slot_state.logical` projection and an
atomic local reservation event. It does not change M2's concurrency guarantee or
remove any M2 endpoint. Full web booking remains P3.
