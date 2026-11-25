-- M7: controlled actions and their approvals.
--
-- The agent only ever inserts a *request*. Execution is gated on a decision row
-- from a human role, so no write path exists that a model can reach on its own
-- (ADR-0005). `core.audit_log` is append-only and holds every step.

create table core.action_request (
    id uuid primary key,
    tenant_id uuid not null references core.tenant (id),
    -- Optional: an action usually explains an incident, but not always.
    incident_id uuid references core.incident (id) on delete set null,
    type text not null check (type in (
        'BLOCK_SLOT', 'UNBLOCK_SLOT', 'ADJUST_RESERVATION',
        'CREATE_MAINTENANCE_TICKET', 'NOTIFY_OPERATOR', 'REQUEST_SENSOR_CHECK'
    )),
    -- Derived from the catalog in Rust, never taken from the request body.
    risk text not null check (risk in ('low', 'consequential')),
    target_type text not null check (target_type in ('slot', 'device', 'lot', 'reservation', 'incident')),
    target_id uuid not null,
    parameters jsonb not null default '{}',
    rationale text not null,
    requested_by_kind text not null check (requested_by_kind in ('agent', 'operator', 'admin')),
    requested_by text not null,
    status text not null check (status in (
        'pending_approval', 'approved', 'executing',
        'completed', 'failed', 'rejected', 'expired', 'cancelled'
    )),
    idempotency_key text not null,
    expires_at timestamptz not null,
    result jsonb,
    claimed_at timestamptz,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now(),
    -- Duplicate request returns the existing row instead of a second one.
    unique (tenant_id, idempotency_key),
    constraint action_expiry_after_creation check (expires_at > created_at)
);

create index action_request_queue_idx on core.action_request (status, expires_at);
create index action_request_incident_idx on core.action_request (incident_id, created_at desc);

create table core.action_approval (
    id bigserial primary key,
    action_id uuid not null references core.action_request (id) on delete cascade,
    tenant_id uuid not null references core.tenant (id),
    decision text not null check (decision in ('approved', 'rejected')),
    -- `agent` is not representable: an agent can never appear in this table.
    approver_role text not null check (approver_role in ('operator', 'admin')),
    approver_id text not null,
    note text,
    -- Hash of the evidence/report the approver saw, so the decision is auditable.
    evidence_hash text,
    at timestamptz not null default now(),
    -- One decision per action: a second approve cannot double-execute.
    unique (action_id)
);

create index action_approval_tenant_at_idx on core.action_approval (tenant_id, at desc);

create table core.audit_log (
    id bigserial primary key,
    tenant_id uuid not null,
    actor_kind text not null check (actor_kind in ('agent', 'operator', 'admin', 'system')),
    actor_id text not null,
    action text not null,
    target_type text,
    target_id uuid,
    detail jsonb not null default '{}',
    at timestamptz not null default now()
);

create index audit_log_tenant_at_idx on core.audit_log (tenant_id, at desc);
create index audit_log_target_idx on core.audit_log (target_type, target_id, at desc);
