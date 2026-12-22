# Data model — parking

| | |
|---|---|
| Status | P4 accepted; P5 RLS and tenant context implemented |
| Parent | [Parking README](README.md) |
| Reuses | [DeviceHub DATA_MODEL](../DATA_MODEL.md) |
| Rule | Extend `core.*`; add `parking.*`; never duplicate devices or telemetry |

## 1. Ownership

| Schema | Owner | Contents |
|---|---|---|
| `core.*` | Rust | tenant, device, telemetry, incident, command, audit, outbox (user target is post-P5) |
| `parking.*` | Rust | lot, zone, slot, mapping, calibration, reservation, state, events |
| `agent.*` | Python | runs, checkpoints, run events |
| `docs.*` | Python | manuals, chunks, embeddings |

Agents never connect to `core.*` or `parking.*`. They read through Rust APIs (or MCP
wrappers) and write only `agent.*` / `docs.*`.

## 2. Reuse map (no duplicates)

| Proposed earlier | Use instead |
|---|---|
| `devices` | `core.device` |
| `sensor_telemetry` | `core.telemetry_event` (hot) + ClickHouse later |
| `incidents` | `core.incident` (extended) |
| `incident_evidence` | `core.incident_evidence` (extended kinds) |
| `investigations` | `core.investigation` + `agent.run` |
| `investigation_approvals` | `core.action_approval` |
| `outbox_events` | `core.outbox` (one outbox) |
| `users` | `core.app_user` + `core.membership` (target; post-P5) |
| `parking_events` | `parking.slot_event` (domain transitions) |

## 3. New schema `parking`

DDL is a design sketch. Migrations are the source of truth once written.

```sql
create schema if not exists parking;

create table parking.lot (
  id uuid primary key,
  tenant_id uuid not null references core.tenant (id),
  name text not null,
  timezone text not null default 'UTC',
  status text not null default 'active'
    check (status in ('active','disabled')),
  created_at timestamptz not null default now(),
  unique (tenant_id, name)
);

create table parking.zone (
  id uuid primary key,
  tenant_id uuid not null references core.tenant (id),
  lot_id uuid not null references parking.lot (id) on delete cascade,
  name text not null,
  level text,
  unique (lot_id, name)
);

create table parking.slot (
  id uuid primary key,
  tenant_id uuid not null references core.tenant (id),
  zone_id uuid not null references parking.zone (id) on delete cascade,
  code text not null,                        -- human label, e.g. A-01
  kind text not null check (kind in ('real','virtual')),
  lifecycle text not null default 'active'
    check (lifecycle in ('active','blocked','maintenance')),
  created_at timestamptz not null default now(),
  unique (zone_id, code)
);

create table parking.slot_sensor (
  slot_id uuid primary key references parking.slot (id) on delete cascade,
  tenant_id uuid not null references core.tenant (id),
  device_id uuid not null references core.device (id),
  channel text not null,                      -- l | c | r | sim-<n>
  role text not null default 'occupancy'
    check (role in ('occupancy')),
  unique (device_id, channel)                 -- one channel belongs to one slot
);

create table parking.lot_sensor (
  lot_id uuid not null references parking.lot (id) on delete cascade,
  tenant_id uuid not null references core.tenant (id),
  device_id uuid not null references core.device (id),
  channel text not null default 'us',
  role text not null default 'entrance'
    check (role in ('entrance')),
  primary key (lot_id, device_id, channel),
  unique (device_id, channel)
);

create table parking.calibration (
  id uuid primary key,
  tenant_id uuid not null references core.tenant (id),
  slot_id uuid not null references parking.slot (id) on delete cascade,
  device_id uuid not null references core.device (id),
  channel text not null,
  version int not null,
  thresholds jsonb not null,                  -- raw IR 0..1023, debounce
  created_at timestamptz not null default now(),
  unique (slot_id, device_id, channel, version)
);

create table parking.reservation (
  id uuid primary key,
  tenant_id uuid not null references core.tenant (id),
  slot_id uuid not null references parking.slot (id),
  user_id uuid,                               -- null = walk-in / operator; FK added with real auth (post-P5)
  status text not null check (status in
    ('HELD','CONFIRMED','CHECKED_IN','COMPLETED','EXPIRED','CANCELLED','NO_SHOW')),
  starts_at timestamptz not null,
  ends_at timestamptz not null,
  hold_expires_at timestamptz,
  checked_in_at timestamptz,
  checked_out_at timestamptz,
  vehicle_plate text,                         -- self-declared, not verified
  idempotency_key text not null,
  created_at timestamptz not null default now(),
  check (ends_at > starts_at),
  unique (tenant_id, idempotency_key)
);

create table parking.slot_state (
  slot_id uuid primary key references parking.slot (id) on delete cascade,
  tenant_id uuid not null references core.tenant (id),
  physical text not null default 'UNKNOWN'
    check (physical in ('FREE','OCCUPIED','UNKNOWN')),
  logical text not null default 'AVAILABLE'
    check (logical in ('AVAILABLE','HELD','CONFIRMED','OCCUPIED_LOGICAL','BLOCKED','MAINTENANCE')),
  reservation_id uuid references parking.reservation (id),
  last_event_id uuid,
  version bigint not null default 0,
  updated_at timestamptz not null default now()
);

create table parking.slot_event (
  id uuid primary key,
  tenant_id uuid not null references core.tenant (id),
  slot_id uuid not null references parking.slot (id),
  event_type text not null,                   -- parking.slot.occupied, ...
  source text not null check (source in ('sensor','reservation','operator','system','simulator')),
  occurred_at timestamptz not null,
  recorded_at timestamptz not null default now(),
  correlation_id uuid,
  causation_id uuid,
  payload jsonb not null default '{}'
);
```

One device can provide several channels. The bench Arduino exposes `l`, `c` and `r`;
each channel maps to at most one slot. The entrance ultrasonic maps through
`parking.lot_sensor`, not `parking.slot_sensor`.

### 3.1 Overlap protection

```sql
create extension if not exists btree_gist;

alter table parking.reservation
  add constraint reservation_no_overlap
  exclude using gist (
    slot_id with =,
    tstzrange(starts_at, ends_at, '[)') with &&
  )
  where (status in ('HELD','CONFIRMED','CHECKED_IN'));
```

This is the database guarantee behind “no double booking”. Application checks are
not sufficient.

### 3.2 Indexes

```sql
create index slot_tenant_zone_idx on parking.slot (tenant_id, zone_id);
create index reservation_slot_time_idx on parking.reservation (slot_id, starts_at desc);
create index reservation_tenant_status_idx on parking.reservation (tenant_id, status, starts_at);
create index slot_event_slot_time_idx on parking.slot_event (slot_id, occurred_at desc);
create index slot_event_tenant_type_idx on parking.slot_event (tenant_id, event_type, occurred_at desc);
```

## 4. Extensions to `core`

### 4.1 Incidents are no longer device-only

`core.incident.device_id` is `not null` today. Parking incidents may be about a slot
or a reservation with no device. Add a subject and relax the column.

```sql
alter table core.incident
  add column domain text not null default 'device'
    check (domain in ('device','parking')),
  add column subject_type text not null default 'device'
    check (subject_type in ('device','slot','lot','reservation')),
  add column subject_id uuid,
  add column resolution text
    check (resolution in ('fixed','false_positive','duplicate','accepted_risk')),
  alter column device_id drop not null;
```

`subject_id` is polymorphic; integrity is enforced by the writer and tests, not a
single FK. Keep `device_id` populated for sensor incidents.

### 4.2 Evidence kinds

```sql
alter table core.incident_evidence
  drop constraint incident_evidence_kind_check;

alter table core.incident_evidence
  add constraint incident_evidence_kind_check
  check (kind in (
    'rule_hit','telemetry_window','tool_result','doc_citation',
    'command_outcome','slot_event','reservation','occupancy_snapshot',
    'action_outcome','note'
  ));
```

### 4.3 Non-device actions

`core.command` requires a `device_id`. Parking actions (block a slot, adjust a
reservation) are not device commands. Add a separate action table.

```sql
create table core.action_request (
  id uuid primary key,
  tenant_id uuid not null references core.tenant (id),
  incident_id uuid references core.incident (id) on delete set null,
  type text not null check (type in (
    'BLOCK_SLOT', 'UNBLOCK_SLOT', 'ADJUST_RESERVATION',
    'CREATE_MAINTENANCE_TICKET', 'NOTIFY_OPERATOR', 'REQUEST_SENSOR_CHECK'
  )),
  risk text not null check (risk in ('low','consequential')),
  target_type text not null check (target_type in ('slot','device','lot','reservation','incident')),
  target_id uuid not null,
  parameters jsonb not null default '{}',
  rationale text not null,
  requested_by_kind text not null check (requested_by_kind in ('agent','operator','admin')),
  requested_by text not null,
  status text not null check (status in
    ('pending_approval','approved','executing','completed','failed','rejected','expired','cancelled')),
  idempotency_key text not null,
  expires_at timestamptz not null,
  result jsonb,
  claimed_at timestamptz,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  unique (tenant_id, idempotency_key),
  check (expires_at > created_at)
);

create table core.action_approval (
  id bigserial primary key,
  action_id uuid not null unique references core.action_request (id) on delete cascade,
  tenant_id uuid not null references core.tenant (id),
  decision text not null check (decision in ('approved','rejected')),
  approver_role text not null check (approver_role in ('operator','admin')),
  approver_id text not null,
  evidence_hash text,
  note text,
  at timestamptz not null default now()
);
```

Keep `core.approval` for device commands. Two lifecycles, one rule: no execution
without a decision row.

### 4.4 Membership role

The target `core.membership` role check has `owner`, `admin`, `operator`, `viewer`.
Parking adds `driver` for a user who can manage only their own reservations.

P4 defers `core.app_user` and `core.membership` to the post-P5 auth phase. P5
keeps ADR-0019 server-side role tokens, `parking.reservation.user_id` stays
nullable, and `core.action_approval.approver_id` stays `text` so it can hold a
demo principal id now and a user UUID string later.

```sql
alter table core.membership
  drop constraint membership_role_check;

alter table core.membership
  add constraint membership_role_check
  check (role in ('owner','admin','operator','viewer','driver'));
```

A `viewer` stays read-only. A `driver` can book but cannot approve or manage lots.

### 4.5 Outbox

Reuse `core.outbox`. Parking domain events use `event_type` values such as
`parking.slot.occupied`, `parking.reservation.confirmed`, `parking.incident.opened`.
No second outbox table.

P2 implements the table and the atomic append/claim/retry contract in
[P2](P2_RESERVATION_EVENT_CONTRACT.md). P3 adds the worker dispatcher and
`/v1/parking/stream`; the table's `next_attempt_at` is the dispatcher lease.
P4 records the final envelope and delivery semantics in
[P4](P4_SYSTEM_DESIGN_CLOSURE.md). Retention is still a P5 operational task.

### 4.6 Tenant isolation

P5 enables and forces RLS on every `core.*` and `parking.*` tenant table. Each
policy compares the row's `tenant_id` (or `core.tenant.id`) with
`core.current_tenant_id()`, which reads `app.tenant_id` from deployment
configuration. `core.dead_letter` gained a tenant column because even
"unknown device" operational rows belong to one deployment tenant. See
[10-security-and-tenancy](10-security-and-tenancy.md#4-tenant-isolation-p5-implemented).

## 5. Retention

| Data | Retention | Reason |
|---|---|---|
| `core.telemetry_event` | 48 h (existing sweep) | Raw sensor hot window |
| `parking.slot_event` | 365 d | State history and incidents |
| `core.incident_evidence` | Pinned | Must outlive telemetry sweep |
| `core.audit_log` | 365 d | Approval and operator audit |
| `core.outbox` | 7 d after dispatch | Replay window |
| `parking.reservation` | 2 y | Disputes and history |

Rule: an incident that references a telemetry window copies or pins the needed
evidence before the sweep. Evidence must never point at rows that will be deleted.

## 6. Migration order

1. `0001_core.sql` — core schema, tenant, device, telemetry, audit.
2. `0002_seed.sql` — one demo tenant and bench device.
3. `0003_parking.sql` — parking schema, lot/zone/slot, reservations, bench seed.
4. `0004_parking_events.sql` — physical slot state and append-only event log.
5. `0005_incidents.sql` — incident and evidence tables in the relaxed shape.
6. `0006_actions.sql` — action request, approval, and audit.
7. `0007_action_attempts.sql` — stale-execution attempts.
8. `0008_reservation_prototype.sql` — P1 read/update fields and vehicle plate.
9. `0009_outbox.sql` — one transactional outbox for parking domain events.

Each migration is additive and reversible where PostgreSQL allows. No table is
dropped or renamed in V1.

## 7. Open questions

- Do we need slot geometry for the dashboard, or is a code label enough?
- Is 365 days of `slot_event` safe on Neon's free tier at 200 slots?
- Do virtual slots need a calibration row, or is null allowed?

Closed in [P4](P4_SYSTEM_DESIGN_CLOSURE.md):

- `subject_id` stays polymorphic with writer/test integrity; no generated column
  or per-type join table in V1.
- UUIDs stay UUIDv4; UUIDv7 is a post-P5 option.
- `core.app_user` / `core.membership` are not created in P5.
