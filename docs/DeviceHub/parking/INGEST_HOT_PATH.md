# Ingest hot path — measurement, real telemetry wiring and backpressure

| | |
|---|---|
| Status | Implemented and verified (Phase 0 + Phase 1 + Phase 2 + Phase 3 of the ingest performance plan) |
| Date | 2026-12-20 |
| Scope | `apps/hub` ingest pipeline and parking occupancy wiring; additive schema only |
| Parent | [M10 Production Readiness](M10_PRODUCTION_READINESS.md) · [M3 Events & Simulator](M3_EVENTS_SIMULATOR.md) |

## 1. What changed

Four small, additive slices of the sensor → database pipeline.

### Phase 0 — measurement in the simulator

- `Ingestor::metrics()` returns a snapshot: frames handled, mean and worst
  per-frame ingest time (`avg_millis`, `max_millis`). It wraps
  `ingest` with `Instant`, so every outcome is timed, including duplicates.
- The simulator report now includes `ingest_avg_ms` and `ingest_max_ms`, so a
  run produces a measurable latency baseline with no extra services.

### Phase 1 — real MQTT telemetry drives occupancy (fail-closed until calibrated)

Previously only `simulator.rs` called `parking_events::Ingestor`; real device
telemetry updated `core.*` and the telemetry SSE stream but never moved
`parking.slot_state`.

Now, on every **accepted** telemetry frame:

- `worker::drive_occupancy` loads the device's calibrated channels
  (`parking.slot_sensor.occupied_below is not null`) and calls
  `parking_events::observations_from_telemetry`, which maps channel `l`/`c`/`r`
  to the frame's `line` readings and returns one `Observation` per calibrated
  channel (`reading < occupied_below` → occupied).
- Each observation goes through the same `Ingestor::ingest` pipeline
  (dedupe, lateness, debounce, transition, incidents). It uses the telemetry's
  `boot_id`, `seq`, and clamped `ts`, so duplicate/retried frames stay
  idempotent.
- New nullable column `parking.slot_sensor.occupied_below`
  (`0012_slot_sensor_calibration.sql`, range 0..1023). A channel with no
  threshold is **not calibrated** and is skipped, so unmeasured hardware
  cannot move slot state.

**Hardware threshold is `[HW-TBD]`.** The threshold value and the
occupied-below direction must be measured on the bench (see
[HARDWARE_INVENTORY](../HARDWARE_INVENTORY.md)). No default is seeded. After
measurement, enable a channel explicitly, for example:

```sql
update parking.slot_sensor
   set occupied_below = <measured raw IR threshold>
 where device_id = '<device-uuid>'
   and channel in ('l', 'c', 'r');
```

If a mounted sensor turns out to occupy above the threshold, the comparison
direction must be revisited before enabling it — the column name carries the
assumption on purpose.

### Phase 2 — keep no-op frames off the lock

Before this change, every accepted frame opened a transaction, inserted a
state row if missing, took `SELECT … FOR UPDATE` on `parking.slot_state`, and
ran `SELECT occurred_at FROM parking.slot_event … ORDER BY occurred_at DESC
LIMIT 1` before deciding the frame was unchanged or still debouncing.

Now, in `apps/hub/src/parking_events.rs`:

1. After the duplicate and lateness checks, a **lock-free read** of
   `slot_state.physical` and `last_sensor_event_at` decides:
   - newer timestamp already recorded → `Stale`
   - physical already equals the target → reset debounce, `Unchanged`
   - debounce count still below 3 → `Debouncing { samples }`
   - otherwise proceed to a transaction.
2. New column `parking.slot_state.last_sensor_event_at`
   (`0011_slot_state_sensor_ts.sql`), backfilled from the latest
   `slot_event` per slot. The per-frame `slot_event` scan is gone.
3. On a real transition the transaction still inserts the state row if
   missing, takes `FOR UPDATE`, **re-checks** the timestamp and physical state
   under the lock, appends `slot_event`, and updates `slot_state` with a
   compare-and-set on `version`, also moving `last_sensor_event_at`.

### Phase 3 — bounded queue, single writer, job timeout

`worker::ingest_loop` no longer awaits database work inline while polling
MQTT:

- The poll loop parses the topic and sends an `IngestJob` (telemetry or
  status) over a bounded `tokio::mpsc` channel (`INGEST_QUEUE_CAPACITY = 256`)
  to one writer task.
- If the writer falls behind, `send().await` pauses the MQTT poll loop. That
  stops reading from the broker socket, so backpressure propagates over TCP
  instead of growing an unbounded in-memory queue.
- Each job runs under a 10 s `tokio::time::timeout`; a timed-out job is logged
  and counted, and the writer moves on.
- `/v1/stats` `counters` now also reports `ingest_queue_depth` (jobs queued,
  not in flight) and `ingest_timeouts`.

**SQL batching is deliberately not implemented.** A single writer at the
measured ~2.7 ms/frame already sustains roughly 370 frames/s on the local
stack; row-by-row inserts keep dedupe/outcome handling and tests simple. Batch
inserts are a follow-up only if profiling shows the writer is the limit.

## 2. Why it is still correct

- The fast path **only skips work**; the transaction re-checks both conditions
  under `FOR UPDATE`, so a concurrent writer or newer frame still wins.
- `version` remains the sensor compare-and-set token. Reservation projection
  (`parking.rs`) touches only `logical`, `reservation_id`, and `last_event_id`,
  never `last_sensor_event_at` or `version`.
- Debounce counters stay process-local, matching the single-writer
  assumption in ADR-0014; a restart can only cost one re-debounce, never a
  wrong state.
- `parking.slot_event` stays the append-only history; nothing is deleted.
- Real-device occupancy runs only after `core.telemetry_event` accepted the
  frame, so duplicate and rejected messages never reach `Ingestor`.
- Calibration is fail-closed: NULL threshold means no occupancy decision.

## 3. Concepts this demonstrates

- **Measure before optimizing**: the simulator reports in-process mean and
  max ingest latency alongside frame outcomes.
- **Shorten the critical section**: debounce before the transaction; do not
  take a row lock for frames that cannot change state.
- **Denormalize a scalar to remove a hot query**: `last_sensor_event_at`
  replaces an ordered scan on `slot_event` for every frame.
- **Optimization never replaces the correctness check**: `FOR UPDATE` plus
  timestamp monotonicity and `version` CAS remain the truth.
- **Fail closed when hardware is unknown**: an uncalibrated channel is
  ignored rather than guessed.
- **Backpressure over unbounded buffering**: a bounded channel plus one
  writer and job timeouts.

## 4. How to measure

```bash
# Against a scratch database (migrations run automatically).
HUB_DATABASE_URL=postgres://postgres:postgres@localhost:5432/devicehub_parking_test \
  SIM_SLOTS=20 SIM_TICKS=6 SIM_INTERVAL_MS=0 \
  cargo run -q -p devicehub-hub --bin simulator
```

Sample output on the local scratch database:

```json
{
  "ticks": 6,
  "frames": 118,
  "transitions": 19,
  "debounced": 38,
  "unchanged": 57,
  "duplicates": 3,
  "stale": 1,
  "ingest_avg_ms": 2.71,
  "ingest_max_ms": 22.21
}
```

The timing is in-process ingest latency (parse/outcome to commit), not MQTT
network or broker time. In the live stack, `GET /v1/stats` shows
`ingest_queue_depth` and `ingest_timeouts`.

## 5. Verification

- `cargo fmt -p devicehub-hub`
- `cargo clippy -p devicehub-hub --all-targets -- -D warnings`
- `TEST_DATABASE_URL=… cargo test -p devicehub-hub --tests -- --test-threads=1`
  — all seven test targets pass:
  - `parking_events`: `last_sensor_event_at` is recorded; an unchanged frame
    does not bump `version` or append a sensor event; and
    `calibrated_channels_map_to_sensor_observations` covers threshold mapping,
    two-sensor devices (`c` absent), unknown channels and empty calibration.
- Simulator run above produces the new latency fields.
- Live local stack rebuilt and restarted (`docker compose -f deploy/compose.dev.yaml
  build hub && docker compose -f deploy/compose.dev.yaml up -d --no-deps hub`):
  migrations `0011_slot_state_sensor_ts` and `0012_slot_sensor_calibration` are
  applied, `GET /v1/stats` returns `ingest_queue_depth` and `ingest_timeouts`,
  and `GET /v1/parking/lots` still returns `Bench Lot` and `SIM Lot`.

## 6. Deferred (intentionally)

- **Bench thresholds** (`occupied_below` values and direction): `[HW-TBD]`;
  until set, real telemetry does not change occupancy. Nothing is invented.
- **SQL batch inserts**: deferred until measurement shows the single writer
  is the bottleneck.
- **Cache `device → tenant`**: skipped until profiling shows it matters; it
  is a primary-key lookup today.
- **MQTT persistent session / per-device ACL hardening** remains the next
  M10 production-posture slice.
- Partitioning/rollups for `core.telemetry_event` (Phase 5, only when a
  measured limit appears).
