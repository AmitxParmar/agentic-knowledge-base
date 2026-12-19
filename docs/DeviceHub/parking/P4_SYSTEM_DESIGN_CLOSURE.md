# P4 — System design closure

| | |
|---|---|
| Status | **Accepted** — P5 RLS slice started 2026-12-09 |
| Parent | [Master phase plan](MASTER_PLAN.md) |
| Preceded by | [P1](P1_RESERVATION_PROTOTYPE.md), [P2](P2_RESERVATION_EVENT_CONTRACT.md), [P3](P3_USER_PROTOTYPE.md) |
| Next | [P5 / M10 hardening](M10_PRODUCTION_READINESS.md) — RLS, rate limits, MQTT posture, secrets/CI, backup drill and web container implemented; see [runbook](PRODUCTION_RUNBOOK.md) |
| Rule | Code and migrations are the source of truth; this document closes the open design questions around them |

## 0. Why this phase exists

P1–P3 made the prototype usable end to end, but the design documents were
written before the code. A few drafts still disagree with the implementation:

- the check-in window in the domain model is wider than the SQL guard;
- the slot logical-state diagram does not state the priority used by the
  projection;
- the event envelope in `04-events-and-incidents.md` shows a nested `subject`,
  while `core.outbox` stores typed `subject_type` / `subject_id` columns;
- the data model references `core.app_user` and `core.membership`, which do not
  exist yet;
- the outbox, dispatcher and browser stream were designed in P2/P3 but not
  consolidated into one operating model.

P4 resolves those gaps without adding code, migrations, auth, RLS or production
infrastructure. The decisions below are the baseline P5 must harden.

## 1. Scope and non-goals

In scope:

- final reservation state machine and guards;
- final slot physical/logical model and projection priority;
- final event catalog and envelope;
- UUID strategy;
- tenant, user and authentication model for the current deployment and P5;
- invariants and sequence diagrams;
- the exact P5 hardening boundary.

Out of scope:

- application code, SQL migrations, RLS policies, rate-limit middleware, auth
  implementation, MQTT TLS/ACL work, ClickHouse, hardware, or new UI;
- new agents, new parking product features, or new event types;
- accepting P4 on the user's behalf. P5 started only after the user authorized
  continuation ("continue hardening", 2026-12-09).

## 2. Decisions taken

| # | Decision | Choice | Consequence |
|---|---|---|---|
| P4-D1 | Reservation state machine | The seven statuses and transitions already enforced by `parking.rs` are final for V1 | Docs are corrected; no schema change |
| P4-D2 | Time windows | Hold TTL 10 min; check-in from `starts_at - 15 min` to `ends_at`; no-show after `starts_at + 15 min` | Matches the SQL guards; the domain-model `+30 min` text is retired |
| P4-D3 | Logical slot projection | Priority is lifecycle `BLOCKED` / `MAINTENANCE`, then `CHECKED_IN`, then `CONFIRMED`, then unexpired `HELD`, then `AVAILABLE` | One deterministic projection; `slot_state.version` remains physical-only |
| P4-D4 | `BLOCKED` with an active reservation | Do not auto-cancel the reservation; require the operator path or an approved `ADJUST_RESERVATION` action | No silent data loss; the physical/logical disagreement remains visible as an incident |
| P4-D5 | Event catalog | P2/P3 reservation and action events are the implemented outbox catalog; slot and incident events remain local/future until a consumer needs them | No speculative outbox rows; new event types need a written contract |
| P4-D6 | Event envelope | Typed `subject_type` / `subject_id` columns, JSON `payload`, `event_id` UUIDv4, `schema_version = 1` | Consumers ignore unknown fields; the nested `subject` example is retired |
| P4-D7 | UUID strategy | Keep UUIDv4 in P5; do not add UUIDv7 or migrate existing rows | No migration risk; UUIDv7 remains a post-P5 ordering/index-locality option |
| P4-D8 | Tenant model | One seeded tenant for P5; tenant is resolved server-side from the principal or deployment configuration, never from a request body | RLS can land before real user auth |
| P4-D9 | User/auth model | Keep ADR-0019 role-bearing demo tokens for P5; do not add `core.app_user` / `core.membership` yet; real user sessions and the KB JWT integration are post-P5 | P5 is hardening, not an identity-provider project; `reservation.user_id` stays nullable |
| P4-D10 | Outbox delivery | At-least-once dispatch; `core.outbox.id` is the parking SSE cursor; `Last-Event-ID` replays, `resync` tells the UI to refetch; polling remains the fallback | Single-process `all` is the SSE deployment; split API/worker needs a shared bus or polling |
| P4-D11 | Incident cooldowns | V1 relies on the active-incident dedupe key; no extra per-rule cooldown and no rule suppression | Fewer hidden interactions; revisit if flapping proves noisy |
| P4-D12 | Device secrets | P5 stores hashes in the database and syncs broker credentials; KMS-managed keys are post-P5 | Local Mosquitto files remain demo-only; no shared production broker credential |
| P4-D13 | Terminal statuses | `COMPLETED`, `EXPIRED`, `CANCELLED`, `NO_SHOW` are immutable; public cancel is `HELD` / `CONFIRMED` only, while the approved operator action may also cancel `CHECKED_IN` | Route-level and action-level authority stay distinct |
| P4-D14 | P5 scope | P5 is production hardening only: RLS, MQTT production posture, rate limits, secrets, CI/CD, backups, dispatcher operations, cross-tenant tests | No new product surface while hardening |
| P4-D15 | Polymorphic subject | Keep `subject_type` / `subject_id` without a generated column or per-type join table; integrity is enforced by the writer and tests | Matches the existing outbox/incident pattern; no migration |

## 3. Final reservation state machine

```mermaid
stateDiagram-v2
  [*] --> HELD : create hold
  HELD --> CONFIRMED : confirm before hold expiry
  HELD --> CANCELLED : user/operator cancel
  HELD --> EXPIRED : hold timeout
  CONFIRMED --> CHECKED_IN : check-in in window
  CONFIRMED --> CANCELLED : user/operator cancel
  CONFIRMED --> NO_SHOW : no-show grace elapsed
  CHECKED_IN --> COMPLETED : check-out
  CHECKED_IN --> CANCELLED : approved operator action
  COMPLETED --> [*]
  EXPIRED --> [*]
  CANCELLED --> [*]
  NO_SHOW --> [*]
```

| Transition | Actor | Guard | Outbox event | Logical projection after commit |
|---|---|---|---|---|
| create `HELD` | user or operator | slot exists; future window; no overlap; idempotency key | `parking.reservation.held` | `HELD` if unexpired and no higher-priority reservation |
| `HELD → CONFIRMED` | user or operator | `status = HELD` and `hold_expires_at > now()` | `parking.reservation.confirmed` | `CONFIRMED` |
| `HELD/CONFIRMED → CANCELLED` | user or operator | public route allows only these statuses | `parking.reservation.cancelled` | recomputed |
| `HELD → EXPIRED` | worker sweep | `hold_expires_at <= now()` | `parking.reservation.expired` | recomputed |
| `CONFIRMED → CHECKED_IN` | user or operator | `now() >= starts_at - 15 min` and `now() < ends_at` | `parking.reservation.checked_in` | `OCCUPIED_LOGICAL` |
| `CONFIRMED → NO_SHOW` | worker sweep | `now() > starts_at + 15 min` | `parking.reservation.no_show` | recomputed |
| `CHECKED_IN → COMPLETED` | user or operator | `status = CHECKED_IN` | `parking.reservation.checked_out` | recomputed |
| `CHECKED_IN → CANCELLED` | approved action only | action target is the reservation; action is approved | `parking.reservation.cancelled` with `cancelled_by_action` | recomputed |

Rules:

- A hold replay with the same idempotency key returns the original reservation;
  it is not a new transition.
- A new hold whose `starts_at` is not in the future is rejected; an idempotent
  replay of a previously valid hold is still allowed.
- A terminal reservation never transitions again.
- `hold_expires_at` is cleared on confirmation.
- The public cancel route and the approved action path are deliberately
  different: the route cannot cancel a checked-in reservation, while the
  operator action can.
- No direct `HELD → CHECKED_IN` path exists.

## 4. Slot state model

### 4.1 Physical state

`parking.slot_state.physical` is written only by the occupancy engine from
validated telemetry:

```text
UNKNOWN ↔ FREE ↔ OCCUPIED
```

- `version` is the compare-and-set token for physical transitions.
- A late frame never rewinds a newer version; it remains evidence.
- Offline/stale sensors become `UNKNOWN`; `UNKNOWN` is not “free”.
- The physical engine never writes reservation status.

### 4.2 Logical state

`parking.slot_state.logical` is a coarse current projection, not a time-window
availability answer. The priority is fixed:

1. slot lifecycle `blocked` → `BLOCKED`;
2. slot lifecycle `maintenance` → `MAINTENANCE`;
3. active `CHECKED_IN` → `OCCUPIED_LOGICAL`;
4. active `CONFIRMED` → `CONFIRMED`;
5. active, unexpired `HELD` → `HELD`;
6. otherwise → `AVAILABLE`.

`reservation_id` points at the winning reservation, or is null for lifecycle and
available states. `updated_at` moves when the projection is rewritten.

`slot_state.version` is **not** advanced by a reservation projection. It belongs
only to the physical sensor compare-and-set. Reservation writes update
`logical`, `reservation_id` and `updated_at` without touching the physical
version.

### 4.3 Blocking a slot with a reservation

`BLOCKED` / `MAINTENANCE` wins the projection immediately. The reservation is
not silently cancelled. The disagreement is visible, and resolution is an
operator decision or an approved `ADJUST_RESERVATION` cancellation. This keeps
audit and customer impact explicit.

## 5. Final event catalog

### 5.1 Transactional outbox events implemented today

| Event | Producer | Subject | Payload highlights | Browser frame |
|---|---|---|---|---|
| `parking.reservation.held` | `hub-booking` | reservation | status, slot, window, hold expiry, plate | `reservation.updated` |
| `parking.reservation.confirmed` | `hub-booking` | reservation | status, window | `reservation.updated` |
| `parking.reservation.cancelled` | `hub-booking` | reservation | status, reason | `reservation.updated` |
| `parking.reservation.expired` | `hub-booking` | reservation | status, reason | `reservation.updated` |
| `parking.reservation.checked_in` | `hub-booking` | reservation | status, check-in time | `reservation.updated` |
| `parking.reservation.checked_out` | `hub-booking` | reservation | status, check-out time | `reservation.updated` |
| `parking.reservation.no_show` | `hub-booking` | reservation | status, reason | `reservation.updated` |
| `parking.action.requested` | `hub-actions` | action | type, risk, target, incident | `action.updated` |
| `parking.action.decided` | `hub-actions` | action | decision, status | `action.updated` |
| `parking.action.completed` | `hub-actions` | action | status, result | `action.updated` |
| `parking.action.failed` | `hub-actions` | action | status, reason | `action.updated` |
| `parking.action.cancelled` | `hub-actions` | action | status | `action.updated` |
| `parking.action.expired` | `hub-actions` | action | status, reason | `action.updated` |
| `parking.action.reclaimed` | `hub-actions` | action | status, previous status | `action.updated` |

Each reservation event is written in the same transaction as the reservation
update, the `parking.slot_event` row and the logical projection. Action events
follow the same rule inside the action transaction.

### 5.2 Local event log only

`parking.slot_event` remains the parking/occupancy event log. Physical
consumers filter `source in ('sensor', 'simulator')`; reservation events carry
`source = 'reservation'`.

| Event family | Current transport | Outbox? |
|---|---|---|
| `parking.slot.occupied`, `parking.slot.vacated` | `parking.slot_event` + `/v1/stream` device state | No |
| `parking.reservation.*` | `parking.slot_event` + `core.outbox` | Yes |
| `parking.incident.*` | incident tables only | No |
| `investigation.progress` | agent run events | No |

`UNKNOWN` is a physical state, not an emitted `slot_event` today. The missing
outbox rows are intentional. A consumer that needs them must first define the
event contract, then add the append. P4 does not invent them.

### 5.3 Event names on the wire

The outbox keeps the precise `parking.*` type. The parking SSE stream uses a
small stable vocabulary:

- `parking.reservation.*` → `reservation.updated`
- `parking.action.*` → `action.updated`
- `parking.incident.*` → `incident.updated` (reserved; not emitted yet)
- unknown/future families → `parking.event`
- replay gap → `resync`

The full outbox envelope is the frame data, so a client can read `event_type`,
`subject_type`, `subject_id` and `payload` without a second lookup.

## 6. Envelope and delivery semantics

```json
{
  "id": 42,
  "event_id": "8f14e45f-ceea-467f-a8c2-0b1f3f9d4a11",
  "tenant_id": "0192a000-0000-7000-8000-000000000001",
  "event_type": "parking.reservation.confirmed",
  "schema_version": 1,
  "producer": "hub-booking",
  "occurred_at": "2026-12-09T10:00:00.000Z",
  "recorded_at": "2026-12-09T10:00:00.010Z",
  "correlation_id": "4c1f8d2e-6b0a-4f0e-9f32-7a4d2d2f1b77",
  "causation_id": "1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d",
  "subject_type": "reservation",
  "subject_id": "4c1f8d2e-6b0a-4f0e-9f32-7a4d2d2f1b77",
  "payload": {
    "reservation_id": "4c1f8d2e-6b0a-4f0e-9f32-7a4d2d2f1b77",
    "slot_id": "0192b000-0000-7000-8000-000000000012",
    "status": "CONFIRMED",
    "logical": "CONFIRMED",
    "reason": null
  }
}
```

Rules:

- `id` is the database outbox id and the SSE cursor. `event_id` is the stable
  business-event id used by consumers for deduplication.
- `correlation_id` ties the event to the reservation or action. For reservation
  events, `causation_id` is the local `parking.slot_event` id.
- `occurred_at` is event time; `recorded_at` is database time.
- `schema_version` increments when a field is removed or re-typed. Adding an
  optional field does not require a version bump; consumers ignore unknowns.
- Delivery is at-least-once. A consumer must dedupe on `event_id`.
- The dispatcher claims with `for update skip locked`, publishes, then marks
  dispatched. `next_attempt_at` is the lease/retry timer.
- A quiet stream (no subscribers) is not a delivery failure; the row remains
  replayable and the UI can refetch.
- `Last-Event-ID` replays from `core.outbox.id`. If the gap exceeds the replay
  window, the stream sends `resync` and the client refetches current queries.
- Live fan-out uses the in-process broadcast channel. The `all` binary shares it
  between API and worker. A split API/worker deployment would need a shared bus
  or must rely on polling; that is a post-P5 deployment decision.
- Outbox retention is not implemented yet. P5 must add a retention job (the data
  model proposes 7 days after dispatch) and a dispatcher-lag signal.

## 7. Tenant, user and authentication model

### 7.1 Principals in P5

| Principal | Credential | Tenant source | P5 status |
|---|---|---|---|
| Browser user | Server-only demo token behind the Next.js proxy | Deployment/seed tenant | Demo only; real session auth is post-P5 |
| Operator / admin | Server-only `HUB_OPERATOR_TOKEN` / `HUB_ADMIN_TOKEN` | Deployment/seed tenant | ADR-0019 remains |
| Agent / MCP | Bearer token; MCP adds short-lived HS256 claims | Token claim or deployment tenant | ADR-0018 remains |
| Device | MQTT username `d_<device_id>` + per-device secret | Device registry | Per-device credential hardening is P5 |
| Worker | Database role, no browser token | Explicit job tenant | P5 RLS role |

No request body, MQTT payload, document or model output may supply `tenant_id`.
The tenant is resolved by the server before the transaction sets
`app.tenant_id`.

### 7.2 Target user model (post-P5)

The target schema remains:

```sql
create table core.app_user (
  id uuid primary key,
  email text not null unique,
  display_name text not null,
  status text not null default 'active'
    check (status in ('active', 'disabled')),
  created_at timestamptz not null default now()
);

create table core.membership (
  user_id uuid not null references core.app_user (id),
  tenant_id uuid not null references core.tenant (id),
  role text not null check (role in
    ('owner', 'admin', 'operator', 'viewer', 'driver')),
  created_at timestamptz not null default now(),
  primary key (user_id, tenant_id)
);
```

But P5 does **not** create these tables. Creating an unused identity system would
be speculative, and the existing demo tokens already enforce the only approval
rule that matters today. `parking.reservation.user_id` stays nullable, and
`core.action_approval.approver_id` stays `text` so it can hold a demo principal
id such as `operator:demo-token` now and a user UUID string later without a
schema rewrite.

### 7.3 Why the KB JWT is not adopted in P5

The Knowledge Base JWT carries `sub` (user id) and `ws` (workspace id). It has no
parking role, and its workspace namespace is not the DeviceHub `tenant_id`
namespace. Bridging the two requires a membership mapping, role claims and a
session flow — a product identity project, not a hardening checklist item.

P5 therefore keeps the hub boundary on ADR-0019 server-side tokens and states the
limitation explicitly: the hub is not internet-facing user auth. Real user
sessions, login, refresh, and KB-to-hub identity mapping are a post-P5 gate.

## 8. Invariants

These are the testable rules P5 must preserve:

1. **No overlapping active reservation** for one slot. Active means `HELD`,
   `CONFIRMED` or `CHECKED_IN`; PostgreSQL enforces it with an exclusion
   constraint.
2. `ends_at > starts_at` for every reservation.
3. A new hold starts in the future; an idempotent replay may return an older
   valid hold.
4. Only `HELD` can be confirmed, and confirmation clears `hold_expires_at`.
   An expired row may retain its historical expiry as evidence.
5. A hold that has expired cannot be confirmed.
6. Check-in is allowed only from `CONFIRMED` and only in
   `[starts_at - 15 min, ends_at)`.
7. Check-out is allowed only from `CHECKED_IN`.
8. `NO_SHOW` is allowed only from `CONFIRMED` after `starts_at + 15 min`.
9. Terminal statuses never transition again.
10. Public cancel is limited to `HELD` and `CONFIRMED`; an approved
    `ADJUST_RESERVATION` action may also cancel `CHECKED_IN`.
11. One `parking.slot_state` row per slot.
12. Physical and logical state are separate; a disagreement is an incident, not
    a write.
13. Logical-state priority is lifecycle, `CHECKED_IN`, `CONFIRMED`, unexpired
    `HELD`, `AVAILABLE`.
14. `slot_state.version` is advanced only by physical sensor transitions.
15. Reservation writes, the local slot event, the outbox event and the logical
    projection commit atomically.
16. `parking.slot_event` and `core.outbox` are append-only.
17. Outbox consumers dedupe by `event_id`; the SSE cursor is `core.outbox.id`.
18. Every tenant-owned row has `tenant_id`; tenant comes from the principal or
    server configuration, never from input.
19. The agent never writes parking or core state; it may only request a
    catalogued action.
20. A consequential action needs a human decision; the executor re-validates
    after approval and executes at most once.
21. `vehicle_plate` is self-declared text, not a detected or authorised identity.
22. The browser receives only the documented event envelope and progress-stage
    vocabulary; never chain-of-thought, raw prompts or secrets.
23. All timestamps are UTC `timestamptz`.
24. PostgreSQL remains the source of truth for control and safety; ClickHouse is
    not introduced in P5.

## 9. Sequence diagrams

### 9.1 Hold, dispatcher and live UI

```mermaid
sequenceDiagram
  participant B as Browser
  participant N as Next.js proxy
  participant H as hub-api
  participant D as Postgres
  participant W as hub-worker
  participant S as Parking SSE

  B->>N: POST /api/parking/reservations
  N->>H: POST /v1/parking/reservations + token
  H->>D: begin; insert reservation; slot_event; outbox; projection; commit
  D-->>H: committed
  H-->>N: 201 reservation
  N-->>B: 201 reservation
  W->>D: claim core.outbox for update skip locked
  W->>S: publish DomainEvent
  W->>D: mark dispatched
  S-->>B: reservation.updated (id = outbox id)
  B->>N: invalidate/refetch parking queries
```

### 9.2 Hold expiry and no-show

```mermaid
sequenceDiagram
  participant W as hub-worker sweep
  participant D as Postgres
  participant S as Parking SSE
  participant B as Browser

  loop every heartbeat sweep
    W->>D: update HELD where hold_expires_at <= now()
    D-->>W: expired rows
    W->>D: append reservation.expired event + projection
    W->>D: update CONFIRMED where now() > starts_at + 15 min
    D-->>W: no-show rows
    W->>D: append reservation.no_show event + projection
  end
  W->>S: dispatch outbox rows
  S-->>B: reservation.updated
```

### 9.3 Incident, investigation and approval

```mermaid
sequenceDiagram
  participant E as Occupancy engine
  participant I as Incident engine
  participant A as Investigator (agent)
  participant H as hub-api
  participant O as Operator
  participant X as hub action executor
  participant D as Postgres

  E->>I: slot transition
  I->>D: open/touch incident + evidence
  A->>H: load incident/evidence (existing M6 MCP flow)
  A->>H: POST /v1/agent/actions (request only)
  H->>D: insert action_request (pending_approval)
  O->>H: POST /v1/actions/{id}/decision with operator token
  H->>D: record decision; emit action.decided
  alt approved
    H->>X: execute approved action
    X->>D: claim; re-validate; apply; verify; complete
    X->>D: append action.completed + audit
  else rejected
    H-->>O: rejected; no execution
  end
```

Action expiry and stale-execution reclaim are separate sweeps; they never execute
an action that was not approved.

### 9.4 SSE reconnect

```mermaid
sequenceDiagram
  participant B as Browser
  participant N as Next.js proxy
  participant H as hub-api
  participant D as Postgres

  B->>N: GET /api/parking/stream (Last-Event-ID: 42)
  N->>H: GET /v1/parking/stream (Last-Event-ID: 42)
  H->>D: select core.outbox where id > 42 order by id limit 101
  alt gap fits replay window
    D-->>H: rows 43..n
    H-->>B: replay frames
  else gap too large
    H-->>B: resync
    B->>N: refetch current parking queries
  end
  H-->>B: live frames after replay
```

## 10. P5 hardening boundary

P5 may do:

- RLS policies on every tenant-owned table, a non-`BYPASSRLS` application role,
  `SET LOCAL app.tenant_id` per transaction, and a cross-tenant test suite.
- Per-device MQTT TLS, ACLs, credential issuance/rotation/revocation, and removal
  of shared broker credentials.
- Server-side rate limits for booking/availability/actions/MCP.
- Secret handling and rotation, including removal of demo defaults from any
  non-local deployment.
- CI/CD, container checks, dependency scans, backup/restore verification on a
  scratch database.
- Outbox retention and dispatcher-lag observability.
- Documentation and demo updates.

P5 must not do:

- real user login, sessions, `core.app_user` / `core.membership`, or KB JWT
  integration;
- UUIDv7 migration;
- ClickHouse;
- new agents, new parking features, new outbox event families or new UI flows;
- hardware changes or Arduino firmware work.

P5 exit gate:

1. RLS enabled and tested on every tenant table; cross-tenant reads, writes and
   streams fail closed. — **Implemented 2026-12-09**
2. No endpoint accepts `tenant_id` from a request body, topic or model output.
3. Rate limits return the documented error and are covered by tests.
4. MQTT production credentials are per device; the shared `hub` user is gone.
5. Secret scan and log-redaction check are clean.
6. Backup restore is verified on a scratch database.
7. P1–P3 reservation, outbox, SSE and UI smoke checks still pass.
8. CI is green and the known limits are documented.

P4 was accepted by explicit user authorization. P5 has started; this record
remains design-only and does not contain the implementation.

## 11. Reconciliation findings

| Finding | Resolution |
|---|---|
| Domain model says check-in until `starts_at + 30 min`; SQL uses `now() < ends_at` | Code wins; P4-D2 and the domain model are updated |
| Domain model shows `CHECKED_IN → CANCELLED` without saying who may do it | Public cancel excludes `CHECKED_IN`; approved action only |
| Domain model does not state logical priority | P4-D3 records lifecycle → checked-in → confirmed → held → available |
| Data model references `core.app_user` and `core.membership` | They do not exist; P5 defers them to post-P5 auth |
| `04-events-and-incidents.md` showed nested `subject` in the event example | `core.outbox` uses typed `subject_type` / `subject_id`; P4-D6 updates the example |
| Data model says outbox retention 7 days; no retention job exists | Recorded as a P5 operational task |
| Data model migration order was older than the actual `0001`–`0009` chain | Corrected against the migration directory; no migration rewrite |
| ADR-0019 says no users until M10 | P4 narrows that: demo tokens remain through P5; real users are post-P5 |
| `parking.slot_event` and `core.outbox` both hold reservation events | Intentional: local engine log plus one domain outbox; no second queue |
| Split API/worker deployment would not share the in-process SSE channel | Accepted limitation; `all` is the SSE deployment, polling is the fallback |

## 12. Open questions remaining

These are post-P5 unless a P5 gate explicitly needs them:

- When to adopt real user sessions and map KB workspace ids to tenant ids.
- Whether UUIDv7 ordering is worth a later migration.
- Whether split API/worker needs `LISTEN/NOTIFY` or another shared bus.
- When raw telemetry and rollups move to ClickHouse.
- Whether two-person approval is required for consequential actions.
- Per-tenant encryption keys.
- Bench hardware details still marked `[HW-TBD]`.

None of these block P5 hardening.
