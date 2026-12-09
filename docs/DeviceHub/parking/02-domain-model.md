# Domain model — parking

| | |
|---|---|
| Status | P4 closure applied — awaiting acceptance |
| Parent | [Parking README](README.md) |
| Depends | [Product scope](01-product-scope.md) |
| Data | [Data model](03-data-model.md) |

## 1. Ubiquitous language

| Term | Meaning | Not this |
|---|---|---|
| **Lot** | A physical parking area | A zone or a slot |
| **Zone** | A level or area inside a lot | A slot group in code |
| **Slot** | One parkable position | A sensor |
| **Real slot** | Backed by a sensor | A reserved-only slot |
| **Virtual slot** | No sensor; simulator or manual | A fake booking |
| **Physical state** | What the sensor says now | Reservation status |
| **Logical state** | What the booking system expects | Sensor state |
| **Hold** | Temporary, expiring claim | Confirmed booking |
| **Confirmed** | Committed reservation | Checked-in |
| **Blocked** | Operator removed the slot from sale | Sensor fault |
| **Unknown** | No trustworthy reading | Empty |
| **Incident** | A detected disagreement or fault | A user complaint |

## 2. Bounded contexts

| Context | Owns | Writes |
|---|---|---|
| **Parking catalog** | lot, zone, slot, slot-device map | `parking.*` |
| **Booking** | holds, reservations, check-in/out | `parking.reservation` |
| **Occupancy** | physical state, slot events | `parking.slot_state`, `parking.slot_event` |
| **Incident** | detection, lifecycle, evidence | `core.incident*` |
| **Investigation** | agent runs, reports | `agent.*` |
| **Actions** | action requests, approvals, execution | `core.action_request`, `core.action_approval` |
| **Devices** | device identity, telemetry | `core.device*` (existing) |

Single-writer rule: each table has one owning context. Cross-context reads go through
APIs, never shared-table writes.

## 3. Entity relationships

```mermaid
erDiagram
  TENANT ||--o{ PARKING_LOT : owns
  PARKING_LOT ||--o{ ZONE : contains
  ZONE ||--o{ SLOT : contains
  SLOT ||--o{ SLOT_SENSOR : sensed_by
  DEVICE ||--o{ SLOT_SENSOR : provides
  LOT ||--o{ LOT_SENSOR : entrance
  DEVICE ||--o{ LOT_SENSOR : provides
  SLOT ||--|| SLOT_STATE : has
  SLOT ||--o{ RESERVATION : booked_by
  SLOT ||--o{ SLOT_EVENT : emits
  SLOT ||--o{ INCIDENT : subject_of
  INCIDENT ||--o{ INCIDENT_EVIDENCE : accumulates
  INCIDENT ||--o| INVESTIGATION : investigated_by
  INVESTIGATION ||--o{ ACTION_REQUEST : requests
  ACTION_REQUEST ||--o| APPROVAL : gated_by
  TENANT ||--o{ AUDIT_LOG : records
```

`DEVICE`, `INCIDENT`, `INCIDENT_EVIDENCE`, `ACTION_APPROVAL` and `AUDIT_LOG`
exist in the DeviceHub `core` schema. Parking extends them instead of duplicating
them.

## 4. Entities

| Entity | Key fields | Notes |
|---|---|---|
| `parking.lot` | `id`, `tenant_id`, `name`, `timezone`, `status` | Timezone matters for daily rules |
| `parking.zone` | `id`, `lot_id`, `name`, `level` | Optional grouping |
| `parking.slot` | `id`, `zone_id`, `code`, `kind`, `lifecycle` | `kind`: real/virtual |
| `parking.slot_sensor` | `slot_id`, `device_id`, `channel` | One occupancy channel per slot |
| `parking.lot_sensor` | `lot_id`, `device_id`, `channel` | Entrance ultrasonic |
| `parking.calibration` | `slot_id`, `device_id`, `channel`, `version`, `thresholds` | Raw IR is 0–1023 |
| `parking.reservation` | `id`, `slot_id`, `user_id`, `status`, `time_range` | `user_id` nullable for walk-in |
| `parking.slot_state` | `slot_id`, `physical`, `logical`, `reservation_id`, `version` | One row per slot |
| `parking.slot_event` | `id`, `slot_id`, `type`, `source`, `occurred_at` | Append-only |
| `core.incident` | `id`, `subject_type`, `subject_id`, `rule_id`, `dedupe_key` | Extended for parking |
| `core.incident_evidence` | `incident_id`, `kind`, `payload` | Append-only |
| `core.action_request` | `id`, `type`, `target`, `risk`, `status` | New; see approval doc |
| `core.action_approval` | `action_id`, `decision`, `approver_role`, `approver_id` | One decision per action; `approver_id` stays text until real auth |

## 5. State machines

### 5.1 Reservation

```mermaid
stateDiagram-v2
  [*] --> HELD
  HELD --> CONFIRMED : confirm
  HELD --> EXPIRED : hold timeout
  HELD --> CANCELLED : cancel
  CONFIRMED --> CHECKED_IN : check-in
  CONFIRMED --> CANCELLED : cancel
  CONFIRMED --> NO_SHOW : grace elapsed
  CHECKED_IN --> COMPLETED : check-out
  CHECKED_IN --> CANCELLED : operator cancel
  COMPLETED --> [*]
  EXPIRED --> [*]
  CANCELLED --> [*]
  NO_SHOW --> [*]
```

Rules:

- Hold default 10 minutes; configurable per lot.
- Check-in is allowed from `starts_at - 15 min` until `ends_at`, which is the
  SQL guard used by the hub.
- `NO_SHOW` is set by the worker after `starts_at + 15 min`; a confirmed
  reservation never becomes a no-show before that grace.
- Terminal states (`COMPLETED`, `EXPIRED`, `CANCELLED`, `NO_SHOW`) never
  transition again.
- Public cancel is limited to `HELD` and `CONFIRMED`; an approved
  `ADJUST_RESERVATION` action may also cancel `CHECKED_IN`.
- A cancelled or expired reservation frees the logical projection immediately;
  physical occupancy remains whatever the sensor reports.

### 5.2 Slot physical state

```mermaid
stateDiagram-v2
  [*] --> UNKNOWN
  UNKNOWN --> FREE : sensor says clear
  UNKNOWN --> OCCUPIED : sensor says present
  FREE --> OCCUPIED : occupied
  OCCUPIED --> FREE : vacated
  FREE --> UNKNOWN : sensor offline
  OCCUPIED --> UNKNOWN : sensor offline
```

Rules:

- `UNKNOWN` is a real state, not “assume free”.
- Debounce: a transition must persist for N samples (default 3) or T ms.
- Offline after heartbeat timeout (existing `HEARTBEAT_TIMEOUT_SECS`).

### 5.3 Slot logical state

```mermaid
stateDiagram-v2
  [*] --> AVAILABLE
  AVAILABLE --> HELD : hold created
  HELD --> CONFIRMED : confirmed
  HELD --> AVAILABLE : expiry/cancel
  CONFIRMED --> OCCUPIED_LOGICAL : check-in
  OCCUPIED_LOGICAL --> AVAILABLE : check-out
  AVAILABLE --> BLOCKED : operator
  BLOCKED --> AVAILABLE : operator
  AVAILABLE --> MAINTENANCE : operator
  MAINTENANCE --> AVAILABLE : operator
```

Logical states are derived from reservations and operator actions. They are **not**
written by the agent.

Priority is fixed and deterministic:

1. slot lifecycle `blocked` → `BLOCKED`;
2. slot lifecycle `maintenance` → `MAINTENANCE`;
3. active `CHECKED_IN` → `OCCUPIED_LOGICAL`;
4. active `CONFIRMED` → `CONFIRMED`;
5. active, unexpired `HELD` → `HELD`;
6. otherwise → `AVAILABLE`.

`slot_state.version` is advanced only by physical sensor transitions, never by a
reservation projection. `BLOCKED` or `MAINTENANCE` does not auto-cancel an active
reservation; resolution is an operator decision or an approved action.

### 5.4 Incident lifecycle

Use existing `core.incident.status` values:

```text
open → investigating → awaiting_approval → mitigating → resolved → closed
```

Add `resolution` (`fixed`, `false_positive`, `duplicate`, `accepted_risk`) instead of
a new `FALSE_POSITIVE` status. Keeps one status machine.

## 6. Invariants

1. **No overlapping active reservations** for one slot.
   Enforced by a PostgreSQL exclusion constraint on `slot_id` + `tstzrange`.
2. **One slot state row per slot.**
3. **One occupancy channel per slot.** One device may provide several channels
   (the bench Arduino provides `l`, `c`, `r`).
4. **Physical and logical state are separate columns.** Disagreement is an incident, not a write.
5. **Slot events are append-only.** No updates, no deletes.
6. **Every tenant-owned row has `tenant_id`.** RLS enforcement is the P5 gate.
7. **All timestamps are UTC `timestamptz`.** Lot timezone is presentation and rules only.
8. **A reservation never changes another reservation's row.** State changes are events.
9. **The agent never writes slot or reservation state.** It reads and requests.
10. **A hold that expires cannot be confirmed.** Expiry is checked inside the transaction.

## 7. Closed decisions

| Question | Decision |
|---|---|
| Physical vs logical occupancy | Two separate columns, never merged |
| Slot lifecycle vs runtime state | `slot.lifecycle` (active/blocked/maintenance) vs `slot_state` (physical/logical) |
| Vehicle identity | Not modelled as a detected fact in V1; optional self-declared plate only |
| Reservation owner | `user_id` nullable for walk-in / operator-created |
| Multi-tenancy | Single deployment, multi-tenant schema from day one |
| Agent and slot state | Agent reads; Rust writes |

## 8. Open questions

- Is one IR channel per slot reliable enough at bench scale? Bench test required.
- Do virtual slots need a simulator identity or share the seed device?

Closed in [P4](P4_SYSTEM_DESIGN_CLOSURE.md):

- Check-in window: `starts_at - 15 min` to `ends_at`.
- No-show grace: 15 minutes after `starts_at`.
- `BLOCKED` does not auto-cancel a reservation; operator/action resolution.
- Logical projection priority is lifecycle → checked-in → confirmed → held →
  available.
