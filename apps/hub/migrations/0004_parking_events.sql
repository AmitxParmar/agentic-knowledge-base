-- Parking event engine, M3: physical slot state and its append-only history.
--
-- Additive to 0003. `slot_state` is the current truth, `slot_event` the ordered
-- log. Every transition writes both in one transaction, and `version` is the
-- compare-and-set token, so a stale writer cannot overwrite a newer state.

create schema if not exists parking;

create table parking.slot_state (
    slot_id uuid primary key references parking.slot (id) on delete cascade,
    tenant_id uuid not null references core.tenant (id),
    physical text not null default 'UNKNOWN'
        check (physical in ('FREE', 'OCCUPIED', 'UNKNOWN')),
    logical text not null default 'AVAILABLE'
        check (logical in ('AVAILABLE', 'HELD', 'CONFIRMED', 'OCCUPIED_LOGICAL',
                           'BLOCKED', 'MAINTENANCE')),
    reservation_id uuid references parking.reservation (id),
    last_event_id uuid,
    version bigint not null default 0,
    updated_at timestamptz not null default now()
);

create table parking.slot_event (
    id uuid primary key,
    tenant_id uuid not null references core.tenant (id),
    slot_id uuid not null references parking.slot (id),
    event_type text not null,
    source text not null check (source in ('sensor', 'reservation', 'operator', 'system', 'simulator')),
    occurred_at timestamptz not null,
    recorded_at timestamptz not null default now(),
    correlation_id uuid,
    causation_id uuid,
    payload jsonb not null default '{}'
);

create index slot_event_slot_time_idx on parking.slot_event (slot_id, occurred_at desc);
create index slot_event_tenant_type_idx on parking.slot_event (tenant_id, event_type, occurred_at desc);

-- Existing slots start UNKNOWN until a sensor says otherwise. Idempotent, so a
-- database that already ran this migration (or was seeded later) is unaffected.
insert into parking.slot_state (slot_id, tenant_id)
select id, tenant_id from parking.slot
on conflict (slot_id) do nothing;
