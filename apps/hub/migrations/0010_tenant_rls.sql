-- P5: tenant isolation with PostgreSQL row-level security.
--
-- ADR-0009: the tenant comes from the authenticated principal or deployment
-- configuration, never from a request body, MQTT topic or model output. P5 is
-- still single-tenant, so the hub sets `app.tenant_id` from `HUB_TENANT_ID` on
-- every connection and copies it into `SET LOCAL` in each write transaction.
--
-- `FORCE ROW LEVEL SECURITY` matters because an application role may own the
-- tables. Superusers and roles with BYPASSRLS still bypass these policies; the
-- runtime role must be a non-BYPASSRLS application role.

create or replace function core.current_tenant_id()
returns uuid
language sql
stable
as $$
    select nullif(current_setting('app.tenant_id', true), '')::uuid
$$;

-- Dead letters were the one tenant-owned table without a tenant column because
-- they also cover "unknown device" messages. They are operational data, but
-- still belong to the deployment tenant and must obey the same isolation.
alter table core.dead_letter
    add column tenant_id uuid;

update core.dead_letter dl
set tenant_id = coalesce(
    (select d.tenant_id from core.device d where d.id = dl.device_id),
    (select t.id from core.tenant t order by t.created_at limit 1)
)
where dl.tenant_id is null;

alter table core.dead_letter
    alter column tenant_id set not null;

alter table core.dead_letter
    add constraint dead_letter_tenant_fk
    foreign key (tenant_id) references core.tenant (id);

-- ── core ────────────────────────────────────────────────────────────────────

alter table core.tenant enable row level security;
alter table core.tenant force row level security;
create policy tenant_isolation on core.tenant
    using (id = core.current_tenant_id())
    with check (id = core.current_tenant_id());

alter table core.device enable row level security;
alter table core.device force row level security;
create policy tenant_isolation on core.device
    using (tenant_id = core.current_tenant_id())
    with check (tenant_id = core.current_tenant_id());

alter table core.device_latest_state enable row level security;
alter table core.device_latest_state force row level security;
create policy tenant_isolation on core.device_latest_state
    using (tenant_id = core.current_tenant_id())
    with check (tenant_id = core.current_tenant_id());

alter table core.telemetry_event enable row level security;
alter table core.telemetry_event force row level security;
create policy tenant_isolation on core.telemetry_event
    using (tenant_id = core.current_tenant_id())
    with check (tenant_id = core.current_tenant_id());

alter table core.dead_letter enable row level security;
alter table core.dead_letter force row level security;
create policy tenant_isolation on core.dead_letter
    using (tenant_id = core.current_tenant_id())
    with check (tenant_id = core.current_tenant_id());

alter table core.incident enable row level security;
alter table core.incident force row level security;
create policy tenant_isolation on core.incident
    using (tenant_id = core.current_tenant_id())
    with check (tenant_id = core.current_tenant_id());

alter table core.incident_evidence enable row level security;
alter table core.incident_evidence force row level security;
create policy tenant_isolation on core.incident_evidence
    using (tenant_id = core.current_tenant_id())
    with check (tenant_id = core.current_tenant_id());

alter table core.action_request enable row level security;
alter table core.action_request force row level security;
create policy tenant_isolation on core.action_request
    using (tenant_id = core.current_tenant_id())
    with check (tenant_id = core.current_tenant_id());

alter table core.action_approval enable row level security;
alter table core.action_approval force row level security;
create policy tenant_isolation on core.action_approval
    using (tenant_id = core.current_tenant_id())
    with check (tenant_id = core.current_tenant_id());

alter table core.audit_log enable row level security;
alter table core.audit_log force row level security;
create policy tenant_isolation on core.audit_log
    using (tenant_id = core.current_tenant_id())
    with check (tenant_id = core.current_tenant_id());

alter table core.outbox enable row level security;
alter table core.outbox force row level security;
create policy tenant_isolation on core.outbox
    using (tenant_id = core.current_tenant_id())
    with check (tenant_id = core.current_tenant_id());

-- ── parking ─────────────────────────────────────────────────────────────────

alter table parking.lot enable row level security;
alter table parking.lot force row level security;
create policy tenant_isolation on parking.lot
    using (tenant_id = core.current_tenant_id())
    with check (tenant_id = core.current_tenant_id());

alter table parking.zone enable row level security;
alter table parking.zone force row level security;
create policy tenant_isolation on parking.zone
    using (tenant_id = core.current_tenant_id())
    with check (tenant_id = core.current_tenant_id());

alter table parking.slot enable row level security;
alter table parking.slot force row level security;
create policy tenant_isolation on parking.slot
    using (tenant_id = core.current_tenant_id())
    with check (tenant_id = core.current_tenant_id());

alter table parking.slot_sensor enable row level security;
alter table parking.slot_sensor force row level security;
create policy tenant_isolation on parking.slot_sensor
    using (tenant_id = core.current_tenant_id())
    with check (tenant_id = core.current_tenant_id());

alter table parking.lot_sensor enable row level security;
alter table parking.lot_sensor force row level security;
create policy tenant_isolation on parking.lot_sensor
    using (tenant_id = core.current_tenant_id())
    with check (tenant_id = core.current_tenant_id());

alter table parking.reservation enable row level security;
alter table parking.reservation force row level security;
create policy tenant_isolation on parking.reservation
    using (tenant_id = core.current_tenant_id())
    with check (tenant_id = core.current_tenant_id());

alter table parking.slot_state enable row level security;
alter table parking.slot_state force row level security;
create policy tenant_isolation on parking.slot_state
    using (tenant_id = core.current_tenant_id())
    with check (tenant_id = core.current_tenant_id());

alter table parking.slot_event enable row level security;
alter table parking.slot_event force row level security;
create policy tenant_isolation on parking.slot_event
    using (tenant_id = core.current_tenant_id())
    with check (tenant_id = core.current_tenant_id());

-- Local Compose creates the runtime role before the hub runs migrations. Grant
-- only what the hub needs; migrations still run through the owner URL. On an
-- existing database the role may not exist yet, so this block is conditional.
do $$
begin
    if exists (select 1 from pg_roles where rolname = 'devicehub_app') then
        execute 'grant usage on schema core to devicehub_app';
        execute 'grant usage on schema parking to devicehub_app';
        execute 'grant select, insert, update, delete on all tables in schema core to devicehub_app';
        execute 'grant select, insert, update, delete on all tables in schema parking to devicehub_app';
        execute 'grant usage, select on all sequences in schema core to devicehub_app';
        execute 'grant usage, select on all sequences in schema parking to devicehub_app';
        execute 'alter default privileges in schema core grant select, insert, update, delete on tables to devicehub_app';
        execute 'alter default privileges in schema parking grant select, insert, update, delete on tables to devicehub_app';
        execute 'alter default privileges in schema core grant usage, select on sequences to devicehub_app';
        execute 'alter default privileges in schema parking grant usage, select on sequences to devicehub_app';
    end if;
end
$$;
