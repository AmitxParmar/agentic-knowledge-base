-- P2: one transactional outbox for parking domain events.
--
-- The row is written in the same transaction as the reservation/action write.
-- A dispatcher claims pending rows with `for update skip locked`; P2 only
-- defines that contract. The browser stream and dispatcher are P3 work.

create table core.outbox (
    id bigserial primary key,
    event_id uuid not null unique,
    tenant_id uuid not null references core.tenant (id),
    event_type text not null
        check (event_type ~ '^parking\.[a-z_]+\.[a-z_]+$'),
    schema_version integer not null default 1 check (schema_version > 0),
    producer text not null,
    occurred_at timestamptz not null,
    recorded_at timestamptz not null default now(),
    correlation_id uuid,
    causation_id uuid,
    subject_type text not null
        check (subject_type in ('slot', 'reservation', 'action', 'incident', 'device', 'lot')),
    subject_id uuid not null,
    payload jsonb not null,
    command_id uuid,
    dispatched_at timestamptz,
    attempts integer not null default 0 check (attempts >= 0),
    next_attempt_at timestamptz not null default now(),
    last_error text
);

-- Dispatcher scan: oldest due row first, without touching dispatched history.
create index outbox_pending_idx
    on core.outbox (next_attempt_at, id)
    where dispatched_at is null;

create index outbox_tenant_recorded_idx
    on core.outbox (tenant_id, recorded_at desc);

create index outbox_subject_idx
    on core.outbox (subject_type, subject_id, recorded_at desc);
