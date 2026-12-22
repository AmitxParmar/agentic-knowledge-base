-- M4: incidents for the parking slice.
--
-- `docs/DeviceHub/DATA_MODEL.md` defines core.incident with `device_id not null`;
-- `parking/03-data-model.md` §4.1 relaxes it so a slot or reservation can be the
-- subject. The table does not exist in this repository yet, so it is created
-- directly in the relaxed shape instead of create-then-alter.

create table core.incident (
    id uuid primary key,
    tenant_id uuid not null references core.tenant (id),
    -- Which product the incident belongs to: a device fault or a parking rule.
    domain text not null default 'parking' check (domain in ('device', 'parking')),
    rule_id text not null,
    -- Polymorphic subject; integrity is the writer's job, not one FK.
    subject_type text not null check (subject_type in ('device', 'slot', 'lot', 'reservation')),
    subject_id uuid not null,
    -- Kept for sensor incidents so device pages still work; null for slot rules.
    device_id uuid references core.device (id) on delete set null,
    severity text not null check (severity in ('info', 'low', 'medium', 'high', 'critical')),
    status text not null check (status in
        ('open', 'investigating', 'awaiting_approval', 'mitigating', 'resolved', 'closed')),
    title text not null,
    -- Inputs and thresholds that fired, so the rule is auditable without a model.
    detail jsonb not null default '{}',
    -- How many times the rule fired while the incident stayed active.
    occurrence_count integer not null default 1 check (occurrence_count > 0),
    opened_at timestamptz not null default now(),
    updated_at timestamptz not null default now(),
    resolved_at timestamptz,
    resolution text check (resolution in ('fixed', 'false_positive', 'duplicate', 'accepted_risk')),
    -- A resolved incident must say when; an active one must not pretend to be.
    constraint incident_resolution_matches_status check
        ((status in ('resolved', 'closed')) = (resolved_at is not null))
);

-- Dedupe: at most one active incident per rule and subject. The insert path
-- targets this index, so a repeated rule hit touches the incident instead of
-- opening a second one.
create unique index incident_active_dedupe
    on core.incident (tenant_id, rule_id, subject_type, subject_id)
    where status in ('open', 'investigating', 'awaiting_approval', 'mitigating');

create index incident_tenant_status_idx
    on core.incident (tenant_id, status, severity, opened_at desc);

-- Append-only: evidence explains why an incident exists and must outlive the
-- 48 h telemetry sweep, so rows are copied in, never referenced.
create table core.incident_evidence (
    id bigserial primary key,
    incident_id uuid not null references core.incident (id) on delete cascade,
    tenant_id uuid not null,
    kind text not null check (kind in (
        'rule_hit', 'telemetry_window', 'tool_result', 'doc_citation',
        'command_outcome', 'slot_event', 'reservation', 'occupancy_snapshot',
        'action_outcome', 'note'
    )),
    payload jsonb not null,
    added_by text not null,
    at timestamptz not null default now()
);

create index incident_evidence_incident_idx
    on core.incident_evidence (incident_id, at);
