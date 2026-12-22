-- Local-only runtime role for the DeviceHub hub (P5).
--
-- Demo password, matching `deploy/compose.dev.yaml`. Never reuse this role or
-- password outside local Compose. The role is deliberately non-superuser and
-- has no BYPASSRLS, so the RLS policies in `0010_tenant_rls.sql` apply.
--
-- Safe to rerun. Existing tables are granted here; fresh databases are granted
-- by the migration after it creates the schemas. Default privileges cover
-- tables added by later migrations.

do $$
begin
    if not exists (select 1 from pg_roles where rolname = 'devicehub_app') then
        create role devicehub_app login password 'devicehub_app_change_me'
            nosuperuser nobypassrls nocreatedb nocreaterole;
    else
        alter role devicehub_app with login password 'devicehub_app_change_me'
            nosuperuser nobypassrls nocreatedb nocreaterole;
    end if;
end
$$;

do $$
begin
    if exists (select 1 from pg_namespace where nspname = 'core') then
        execute 'grant usage on schema core to devicehub_app';
        execute 'grant select, insert, update, delete on all tables in schema core to devicehub_app';
        execute 'grant usage, select on all sequences in schema core to devicehub_app';
        execute 'alter default privileges in schema core grant select, insert, update, delete on tables to devicehub_app';
        execute 'alter default privileges in schema core grant usage, select on sequences to devicehub_app';
    end if;

    if exists (select 1 from pg_namespace where nspname = 'parking') then
        execute 'grant usage on schema parking to devicehub_app';
        execute 'grant select, insert, update, delete on all tables in schema parking to devicehub_app';
        execute 'grant usage, select on all sequences in schema parking to devicehub_app';
        execute 'alter default privileges in schema parking grant select, insert, update, delete on tables to devicehub_app';
        execute 'alter default privileges in schema parking grant usage, select on sequences to devicehub_app';
    end if;
end
$$;
