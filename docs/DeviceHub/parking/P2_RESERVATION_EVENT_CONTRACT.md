# P2 — Reservation event contract

| | |
|---|---|
| Status | **Implemented and committed** — P3 dispatcher/domain SSE follow-on complete; P4 closure recorded |
| Parent | [Master phase plan](MASTER_PLAN.md) |
| Track | Prototype completion, inserted before M10 production hardening |
| Prerequisite | [P1](P1_RESERVATION_PROTOTYPE.md) gate |
| Scope | `core.outbox`, atomic `parking.reservation.*` and `parking.action.*` events, claim/retry contract |
| Out of scope | New queue, ClickHouse, hardware. Browser UI and dispatcher/SSE were completed in P3 |

## 0. Why this phase exists

P1 made reservation writes atomic with the local `parking.slot_event` log and
the logical slot projection. That log is good for the parking engine, but it is
not the domain-event contract: consumers need one stable envelope, an outbox
written in the same transaction, and an explicit claim/retry path.

P2 closes that gap without adding a second event system.

## 1. Decisions taken first

| # | Decision | Choice | Consequence |
|---|---|---|---|
| P2-D1 | One outbox | Reuse the designed `core.outbox` table. No second outbox, queue, Kafka or RabbitMQ. | Matches ADR-0004/0007 and the durability rule "one outbox". |
| P2-D2 | Atomic append | Every reservation/action domain event is appended inside the same transaction as the state change. | A committed reservation or decision always has its event; a rollback leaves neither. |
| P2-D3 | Local log stays | Reservation events keep the `parking.slot_event` row for the physical engine and additionally append to `core.outbox`. | Existing incident/stale logic is unchanged; domain consumers read the outbox, not `slot_event`. |
| P2-D4 | Envelope columns | Store the envelope as typed columns (`event_id`, `event_type`, `tenant_id`, `occurred_at`, `recorded_at`, correlation/causation, subject) plus a JSON `payload`. | Consumers do not parse routing fields out of free-form JSON; payload evolution stays additive. |
| P2-D5 | Action events | Emit `requested`, `decided`, `completed`, `failed`, `cancelled`, `expired` and `reclaimed`. | The approval flow has an event trail matching its audit trail. |
| P2-D6 | Dispatch contract | A dispatcher claims due rows with `for update skip locked`; `next_attempt_at` is the lease and retry timer. | Multiple dispatchers cannot take the same row; a crashed dispatcher's rows become claimable again. |
| P2-D7 | SSE decision | SSE remains the browser transport per ADR-0012. The dispatcher and SSE mapping are P3 work, because the UI and the `Last-Event-ID` cursor contract do not exist yet. | P2 does not ship a half-wired second realtime path. Outbox rows stay pending until P3 wires a dispatcher. |
| P2-D8 | ID convention | Domain `event_id` uses the repository's existing UUID v4 convention. | No new UUID feature/dependency; UUIDv7 remains a P4 data-model cleanup. |

## 2. Schema

`apps/hub/migrations/0009_outbox.sql` adds `core.outbox`:

```sql
create table core.outbox (
    id bigserial primary key,
    event_id uuid not null unique,
    tenant_id uuid not null references core.tenant (id),
    event_type text not null,
    schema_version integer not null default 1,
    producer text not null,
    occurred_at timestamptz not null,
    recorded_at timestamptz not null default now(),
    correlation_id uuid,
    causation_id uuid,
    subject_type text not null,
    subject_id uuid not null,
    payload jsonb not null,
    command_id uuid,
    dispatched_at timestamptz,
    attempts integer not null default 0,
    next_attempt_at timestamptz not null default now(),
    last_error text
);
```

Indexes:

- pending scan: `(next_attempt_at, id) where dispatched_at is null`
- tenant history: `(tenant_id, recorded_at desc)`
- subject history: `(subject_type, subject_id, recorded_at desc)`

## 3. Event catalog in P2

Reservation events, producer `hub-booking`:

| Event | Trigger |
|---|---|
| `parking.reservation.held` | hold created |
| `parking.reservation.confirmed` | hold confirmed |
| `parking.reservation.cancelled` | public cancel or approved cancellation action |
| `parking.reservation.expired` | hold TTL sweep |
| `parking.reservation.checked_in` | check-in |
| `parking.reservation.checked_out` | check-out |
| `parking.reservation.no_show` | no-show sweep |

Action events, producer `hub-actions`:

| Event | Trigger |
|---|---|
| `parking.action.requested` | action request inserted |
| `parking.action.decided` | approved, rejected or expired before execution |
| `parking.action.completed` | execution and verification succeeded |
| `parking.action.failed` | execution or verification failed |
| `parking.action.cancelled` | request cancelled before execution |
| `parking.action.expired` | approved action expired before execution |
| `parking.action.reclaimed` | stale executor claim reset to approved |

Every event carries the P2 envelope. Payloads are additive; the current
reservation payload includes `reservation_id`, `slot_id`, `status`, `logical`,
`time_range`, timestamps, `vehicle_plate` and optional `reason`.

## 4. Dispatch contract

`apps/hub/src/outbox.rs` provides:

- `append(tx, NewEvent)` — insert in the caller's transaction.
- `claim(db, limit, lease_seconds)` — `for update skip locked`, increments
  `attempts`, sets the next lease.
- `mark_dispatched(db, id)` — terminal success.
- `mark_failed(db, id, error, retry_after_seconds)` — release for retry.

P3 owns the loop that calls `claim`, publishes over SSE, then marks the row.
The worker starts `outbox::run_dispatcher`; `dispatch_once` claims a batch,
sends each `DomainEvent` to the parking broadcast channel, and marks the row
delivered. `fetch_after` supplies `Last-Event-ID` replay from the same table.

## 5. Preservation and non-goals

- No Python, web, docs-site or Knowledge Base changes.
- No new dependency, queue, broker topic, ClickHouse table or agent.
- P2 itself did not add the dispatcher loop or frontend; P3 did, using this
  contract and the existing SSE boundary.
- No change to the reservation state machine, no-double-booking constraint or
  physical `slot_state.version` rule.
- `parking.slot_event` remains the local physical/reservation log; physical
  consumers continue to filter `source in ('sensor', 'simulator')`.
- No deletion or rewrite of M2–M10 or P1 records.

## 6. Acceptance gate

- `cargo fmt --check` passes.
- `cargo clippy --all-targets -- -D warnings` passes.
- Migration suite passes with `0009_outbox.sql`.
- A held reservation produces one undispatched `parking.reservation.held` row
  in `core.outbox` in the same transaction.
- Hold → confirm → check-in → check-out produces the four expected reservation
  events in order.
- Expiry and no-show produce the expected event with a reason.
- Action request, decision, completion, failure, cancellation and reclaim each
  produce their event.
- Outbox claim/lease/retry/dispatch contract passes against PostgreSQL.
- Existing M2–M4 and M7 suites remain green.

## 7. Evidence

```text
Phase:   P2 — Reservation event contract
Branch:  feat/parking-m9-observability-eval
Commit:  committed; P3 dispatcher/SSE follow-on added on the same branch
Changed:
  apps/hub/migrations/0009_outbox.sql                (new)
  apps/hub/src/outbox.rs                             (new: append/claim/retry/dispatch contract)
  apps/hub/src/lib.rs                                (module)
  apps/hub/src/parking.rs                            (domain event alongside slot_event)
  apps/hub/src/actions.rs                            (action event trail)
  apps/hub/tests/outbox.rs                           (new claim/lease gate)
  apps/hub/tests/parking.rs                          (reservation event gates)
  apps/hub/tests/actions.rs                          (action event gates)
  docs/DeviceHub/parking/P2_RESERVATION_EVENT_CONTRACT.md (this record)
Tests run:
  cargo fmt --check                                  clean
  cargo clippy -p devicehub-hub --all-targets -D warnings clean
  migrations_apply_and_seed_once                     ok
  outbox_claim_and_dispatch_contract                 ok
  booking_engine_gates                               ok
  action_gates + reclaim_stale_action                ok (2 passed)
Gate evidence:
  reservation hold -> held event                     one pending outbox row
  full reservation lifecycle                         held, confirmed, checked_in,
                                                     checked_out in order
  expired hold / no-show                             reason recorded
  action lifecycle                                   requested, decided, completed,
                                                     failed, cancelled, reclaimed
  claim while leased                                 no second claim
  mark_failed -> lease release -> claim               attempts=2
  mark_dispatched                                    row excluded from future claims
Live smoke:
  API bin against disposable Postgres, port 18081
  POST hold                                          201
  core.outbox for that reservation                   parking.reservation.held
                                                     dispatched=null, status=HELD
Known gaps:
  - P3 wired the dispatcher and `/v1/parking/stream`; live fan-out assumes the
    single-process `all` bin (ADR-0014). Split API/worker processes would need a
    shared bus or polling fallback.
  - UUIDv7 is intentionally deferred; the P4 closure keeps UUIDv4.
  - No outbox retention job yet; P5 owns it.
Decisions confirmed:
  - P2-D7 accepted: P3 owns dispatcher/SSE wiring.
Next phase ready:
  P3 complete. P4 is complete for review. P5 starts only after P4 acceptance;
  do not resume M10 hardening yet.
```

## 8. Follow-on

| Phase | Scope | Starts only after |
|---|---|---|
| **P2** | Reservation event contract | This document reviewed |
| **P3** | User prototype: availability page, booking flow, reservation status, operator view, dispatcher/SSE wiring | Complete on the same branch |
| **P4** | System design closure: final event catalogue, UUID strategy, auth/user model, invariants — [P4 record](P4_SYSTEM_DESIGN_CLOSURE.md) | P3 UI proves the flows; complete for review |
| **P5** | Resume M10 production hardening | P4 accepted |
