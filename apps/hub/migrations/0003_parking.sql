-- Parking domain, M2 booking engine.
--
-- Owned by the Rust hub. Additive: extends nothing in `core`, adds `parking.*`,
-- and duplicates no device or telemetry model.
--
-- "No double booking" is a database guarantee, not an application check: the
-- exclusion constraint below is what makes two concurrent holds lose or win
-- deterministically.

create extension if not exists btree_gist;

create schema if not exists parking;

create table parking.lot (
    id uuid primary key,
    tenant_id uuid not null references core.tenant (id),
    name text not null,
    timezone text not null default 'UTC',
    status text not null default 'active' check (status in ('active', 'disabled')),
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
    code text not null,
    kind text not null check (kind in ('real', 'virtual')),
    lifecycle text not null default 'active'
        check (lifecycle in ('active', 'blocked', 'maintenance')),
    created_at timestamptz not null default now(),
    unique (zone_id, code)
);

-- One device channel drives at most one slot. The bench Arduino exposes l/c/r.
create table parking.slot_sensor (
    slot_id uuid primary key references parking.slot (id) on delete cascade,
    tenant_id uuid not null references core.tenant (id),
    device_id uuid not null references core.device (id),
    channel text not null,
    role text not null default 'occupancy' check (role in ('occupancy')),
    unique (device_id, channel)
);

create table parking.lot_sensor (
    lot_id uuid not null references parking.lot (id) on delete cascade,
    tenant_id uuid not null references core.tenant (id),
    device_id uuid not null references core.device (id),
    channel text not null default 'us',
    role text not null default 'entrance' check (role in ('entrance')),
    primary key (lot_id, device_id, channel),
    unique (device_id, channel)
);

create table parking.reservation (
    id uuid primary key,
    tenant_id uuid not null references core.tenant (id),
    slot_id uuid not null references parking.slot (id),
    -- shortcut: no core.app_user existed when M2 was built; populate when auth
    -- lands (M10), then add the foreign key.
    user_id uuid,
    status text not null check (status in (
        'HELD', 'CONFIRMED', 'CHECKED_IN',
        'COMPLETED', 'EXPIRED', 'CANCELLED', 'NO_SHOW'
    )),
    starts_at timestamptz not null,
    ends_at timestamptz not null,
    hold_expires_at timestamptz,
    checked_in_at timestamptz,
    checked_out_at timestamptz,
    idempotency_key text not null,
    created_at timestamptz not null default now(),
    check (ends_at > starts_at),
    unique (tenant_id, idempotency_key)
);

alter table parking.reservation
    add constraint reservation_no_overlap
    exclude using gist (
        slot_id with =,
        tstzrange(starts_at, ends_at, '[)') with &&
    )
    where (status in ('HELD', 'CONFIRMED', 'CHECKED_IN'));

create index reservation_slot_time_idx on parking.reservation (slot_id, starts_at desc);
create index reservation_tenant_status_idx on parking.reservation (tenant_id, status, starts_at);
create index reservation_expiry_idx on parking.reservation (hold_expires_at)
    where status = 'HELD';
create index slot_tenant_zone_idx on parking.slot (tenant_id, zone_id);

-- Demo bench: one lot, one zone, three slots on the three IR channels.
-- Idempotent, and harmless on a database that already has them.
insert into parking.lot (id, tenant_id, name)
values (
    '0192b000-0000-7000-8000-000000000001',
    '0192a000-0000-7000-8000-000000000001',
    'Bench Lot'
)
on conflict (id) do nothing;

insert into parking.zone (id, tenant_id, lot_id, name, level)
values (
    '0192b000-0000-7000-8000-000000000002',
    '0192a000-0000-7000-8000-000000000001',
    '0192b000-0000-7000-8000-000000000001',
    'Bench Row',
    'L1'
)
on conflict (id) do nothing;

insert into parking.slot (id, tenant_id, zone_id, code, kind)
values
    ('0192b000-0000-7000-8000-000000000011', '0192a000-0000-7000-8000-000000000001',
     '0192b000-0000-7000-8000-000000000002', 'B-01', 'real'),
    ('0192b000-0000-7000-8000-000000000012', '0192a000-0000-7000-8000-000000000001',
     '0192b000-0000-7000-8000-000000000002', 'B-02', 'real'),
    ('0192b000-0000-7000-8000-000000000013', '0192a000-0000-7000-8000-000000000001',
     '0192b000-0000-7000-8000-000000000002', 'B-03', 'real')
on conflict (id) do nothing;

insert into parking.slot_sensor (slot_id, tenant_id, device_id, channel)
values
    ('0192b000-0000-7000-8000-000000000011', '0192a000-0000-7000-8000-000000000001',
     '0192f3c4-1a2b-7c3d-8e4f-5a6b7c8d9e0f', 'l'),
    ('0192b000-0000-7000-8000-000000000012', '0192a000-0000-7000-8000-000000000001',
     '0192f3c4-1a2b-7c3d-8e4f-5a6b7c8d9e0f', 'c'),
    ('0192b000-0000-7000-8000-000000000013', '0192a000-0000-7000-8000-000000000001',
     '0192f3c4-1a2b-7c3d-8e4f-5a6b7c8d9e0f', 'r')
on conflict (slot_id) do nothing;
