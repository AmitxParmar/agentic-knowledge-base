//! P5 cross-tenant RLS gate.
//!
//! Skipped unless `TEST_DATABASE_URL` points at a disposable database. The
//! owner connection creates a non-`BYPASSRLS` login role, seeds a second tenant,
//! then opens two application pools with different `app.tenant_id` values.
//!
//! The test is intentionally one function: it resets and owns the shared
//! `core`/`parking` schemas, so run DB tests with `--test-threads=1`.

use std::str::FromStr;

use chrono::{Duration, Utc};
use devicehub_hub::{db, outbox};
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};
use uuid::Uuid;

const SEED_TENANT: Uuid = Uuid::from_u128(0x0192_a000_0000_7000_8000_0000_0000_0001);
const OTHER_TENANT: Uuid = Uuid::from_u128(0x0192_a000_0000_7000_8000_0000_0000_0002);
const OTHER_DEVICE: Uuid = Uuid::from_u128(0x0192_d000_0000_7000_8000_0000_0000_0001);
const OTHER_LOT: Uuid = Uuid::from_u128(0x0192_d000_0000_7000_8000_0000_0000_0002);
const OTHER_ZONE: Uuid = Uuid::from_u128(0x0192_d000_0000_7000_8000_0000_0000_0003);
const OTHER_SLOT: Uuid = Uuid::from_u128(0x0192_d000_0000_7000_8000_0000_0000_0004);
const OTHER_RESERVATION: Uuid = Uuid::from_u128(0x0192_d000_0000_7000_8000_0000_0000_0005);

const APP_ROLE: &str = "devicehub_rls_test";
const APP_PASSWORD: &str = "devicehub_rls_test_password";

const RESET: [&str; 3] = [
    "drop schema if exists parking cascade",
    "drop schema if exists core cascade",
    "drop table if exists _sqlx_migrations",
];

#[tokio::test]
async fn tenant_rls_fails_closed_across_reads_writes_and_streams() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("TEST_DATABASE_URL not set; skipping RLS tests");
        return;
    };

    let owner = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .expect("connect owner");

    for statement in RESET {
        sqlx::query(statement)
            .execute(&owner)
            .await
            .expect("reset test database");
    }
    db::migrate(&owner).await.expect("migrate");
    create_app_role(&owner).await;
    seed_other_tenant(&owner).await;
    seed_outbox_rows(&owner).await;

    let options = PgConnectOptions::from_str(&url)
        .expect("parse test url")
        .username(APP_ROLE)
        .password(APP_PASSWORD);
    let seed_app = db::connect_options_for_tenant(options.clone(), SEED_TENANT, 4)
        .await
        .expect("connect seed tenant");
    let other_app = db::connect_options_for_tenant(options, OTHER_TENANT, 4)
        .await
        .expect("connect other tenant");

    assert_rls_coverage(&owner).await;
    assert_tenant_context(&seed_app, SEED_TENANT).await;
    assert_seed_tenant_view(&seed_app).await;
    assert_other_tenant_view(&other_app).await;
    assert_cross_tenant_writes_fail(&seed_app).await;
    assert_streams_are_tenant_scoped(&seed_app, &other_app).await;
    assert_missing_context_fails_closed(&seed_app).await;

    seed_app.close().await;
    other_app.close().await;

    for statement in RESET {
        let _ = sqlx::query(statement).execute(&owner).await;
    }
    // Best effort: a disposable role is left behind only if the test user
    // cannot drop it after the schemas are gone.
    let _ = sqlx::query(&format!("drop role if exists {APP_ROLE}"))
        .execute(&owner)
        .await;
    owner.close().await;
}

async fn create_app_role(owner: &PgPool) {
    let exists: bool =
        sqlx::query_scalar("select exists(select 1 from pg_roles where rolname = $1)")
            .bind(APP_ROLE)
            .fetch_one(owner)
            .await
            .expect("role lookup");

    let statement = if exists {
        format!("alter role {APP_ROLE} with login password '{APP_PASSWORD}'")
    } else {
        format!(
            "create role {APP_ROLE} login password '{APP_PASSWORD}' \
             nosuperuser nobypassrls nocreatedb nocreaterole"
        )
    };
    sqlx::query(&statement)
        .execute(owner)
        .await
        .expect("create app role");

    for statement in [
        format!("grant usage on schema core, parking to {APP_ROLE}"),
        format!(
            "grant select, insert, update, delete on all tables in schema core, parking \
             to {APP_ROLE}"
        ),
        format!("grant usage, select on all sequences in schema core, parking to {APP_ROLE}"),
        format!("grant execute on function core.current_tenant_id() to {APP_ROLE}"),
    ] {
        sqlx::query(&statement)
            .execute(owner)
            .await
            .expect("grant app role");
    }
}

async fn seed_other_tenant(owner: &PgPool) {
    let starts = Utc::now() + Duration::hours(2);
    let ends = starts + Duration::hours(1);

    for (sql, bindings) in [
        (
            "insert into core.tenant (id, name) values ($1, 'Other tenant')",
            vec![OTHER_TENANT],
        ),
        (
            "insert into core.device (id, tenant_id, external_id, name, kind)
             values ($1, $2, 'other-01', 'Other device', 'simulated')",
            vec![OTHER_DEVICE, OTHER_TENANT],
        ),
        (
            "insert into parking.lot (id, tenant_id, name)
             values ($1, $2, 'Other lot')",
            vec![OTHER_LOT, OTHER_TENANT],
        ),
        (
            "insert into parking.zone (id, tenant_id, lot_id, name)
             values ($1, $2, $3, 'Other row')",
            vec![OTHER_ZONE, OTHER_TENANT, OTHER_LOT],
        ),
        (
            "insert into parking.slot (id, tenant_id, zone_id, code, kind)
             values ($1, $2, $3, 'O-01', 'virtual')",
            vec![OTHER_SLOT, OTHER_TENANT, OTHER_ZONE],
        ),
        (
            "insert into parking.slot_state (slot_id, tenant_id)
             values ($1, $2)",
            vec![OTHER_SLOT, OTHER_TENANT],
        ),
    ] {
        let mut query = sqlx::query(sql);
        for id in bindings {
            query = query.bind(id);
        }
        query.execute(owner).await.expect("seed other tenant");
    }

    sqlx::query(
        "insert into parking.reservation
             (id, tenant_id, slot_id, status, starts_at, ends_at, hold_expires_at,
              idempotency_key)
         values ($1, $2, $3, 'HELD', $4, $5, now() + interval '10 minutes', 'other-key')",
    )
    .bind(OTHER_RESERVATION)
    .bind(OTHER_TENANT)
    .bind(OTHER_SLOT)
    .bind(starts)
    .bind(ends)
    .execute(owner)
    .await
    .expect("seed other reservation");

    sqlx::query(
        "insert into core.telemetry_event
             (tenant_id, device_id, boot_id, seq, ts, schema_version, payload)
         values ($1, $2, $3, 1, now(), 1, '{}'::jsonb)",
    )
    .bind(OTHER_TENANT)
    .bind(OTHER_DEVICE)
    .bind(Uuid::new_v4())
    .execute(owner)
    .await
    .expect("seed other telemetry");

    sqlx::query(
        "insert into core.dead_letter (tenant_id, source, reason, raw)
         values ($1, 'test', 'other_tenant', '\\x00'::bytea)",
    )
    .bind(OTHER_TENANT)
    .execute(owner)
    .await
    .expect("seed other dead letter");

    sqlx::query(
        "insert into core.incident
             (id, tenant_id, domain, rule_id, subject_type, subject_id, severity,
              status, title, detail)
         values ($1, $2, 'parking', 'PARK-003', 'slot', $3, 'high', 'open',
                 'Other incident', '{}'::jsonb)",
    )
    .bind(Uuid::new_v4())
    .bind(OTHER_TENANT)
    .bind(OTHER_SLOT)
    .execute(owner)
    .await
    .expect("seed other incident");
}

async fn seed_outbox_rows(owner: &PgPool) {
    for (tenant, subject, event_type) in [
        (
            SEED_TENANT,
            Uuid::from_u128(0x0192_e000_0000_7000_8000_0000_0000_0001),
            "parking.reservation.held",
        ),
        (OTHER_TENANT, OTHER_RESERVATION, "parking.reservation.held"),
    ] {
        sqlx::query(
            "insert into core.outbox
                 (event_id, tenant_id, event_type, producer, occurred_at,
                  subject_type, subject_id, payload)
             values ($1, $2, $3, 'rls-test', now(), 'reservation', $4, '{}'::jsonb)",
        )
        .bind(Uuid::new_v4())
        .bind(tenant)
        .bind(event_type)
        .bind(subject)
        .execute(owner)
        .await
        .expect("seed outbox");
    }
}

async fn assert_rls_coverage(owner: &PgPool) {
    let tables: Vec<(String, String)> = sqlx::query_as(
        "select n.nspname, c.relname
         from pg_class c
         join pg_namespace n on n.oid = c.relnamespace
         where n.nspname in ('core', 'parking')
           and c.relkind = 'r'
         order by 1, 2",
    )
    .fetch_all(owner)
    .await
    .expect("list tenant tables");

    assert_eq!(
        tables.len(),
        19,
        "unexpected tenant table count; add a policy for every new table"
    );
    assert!(
        tables
            .iter()
            .any(|(schema, table)| schema == "core" && table == "outbox"),
        "core.outbox must be covered"
    );

    let policies: i64 = sqlx::query_scalar(
        "select count(*)
         from pg_policies
         where schemaname in ('core', 'parking')
           and policyname = 'tenant_isolation'",
    )
    .fetch_one(owner)
    .await
    .expect("count policies");
    assert_eq!(policies, 19, "one tenant_isolation policy per table");

    let forced: i64 = sqlx::query_scalar(
        "select count(*)
         from pg_class c
         join pg_namespace n on n.oid = c.relnamespace
         where n.nspname in ('core', 'parking')
           and c.relkind = 'r'
           and c.relrowsecurity
           and c.relforcerowsecurity",
    )
    .fetch_one(owner)
    .await
    .expect("count forced rls");
    assert_eq!(forced, 19, "RLS must be enabled and forced");
}

async fn assert_tenant_context(app: &PgPool, tenant: Uuid) {
    let setting: Option<String> =
        sqlx::query_scalar("select current_setting('app.tenant_id', true)")
            .fetch_one(app)
            .await
            .expect("tenant setting");
    let expected = tenant.to_string();
    assert_eq!(setting.as_deref(), Some(expected.as_str()));
}

async fn assert_seed_tenant_view(app: &PgPool) {
    let tenants: i64 = sqlx::query_scalar("select count(*) from core.tenant")
        .fetch_one(app)
        .await
        .expect("tenant count");
    assert_eq!(tenants, 1, "only the deployment tenant is visible");

    let other_devices: i64 = sqlx::query_scalar("select count(*) from core.device where id = $1")
        .bind(OTHER_DEVICE)
        .fetch_one(app)
        .await
        .expect("other device");
    assert_eq!(other_devices, 0);

    let other_slots: i64 =
        sqlx::query_scalar("select count(*) from parking.slot where tenant_id = $1")
            .bind(OTHER_TENANT)
            .fetch_one(app)
            .await
            .expect("other slots");
    assert_eq!(other_slots, 0);

    let other_reservations: i64 =
        sqlx::query_scalar("select count(*) from parking.reservation where id = $1")
            .bind(OTHER_RESERVATION)
            .fetch_one(app)
            .await
            .expect("other reservation");
    assert_eq!(other_reservations, 0);
}

async fn assert_other_tenant_view(app: &PgPool) {
    let devices: i64 = sqlx::query_scalar("select count(*) from core.device")
        .fetch_one(app)
        .await
        .expect("other device count");
    assert_eq!(devices, 1, "tenant B sees only its own device");

    let seed_devices: i64 =
        sqlx::query_scalar("select count(*) from core.device where external_id = 'nano-01'")
            .fetch_one(app)
            .await
            .expect("seed device hidden");
    assert_eq!(seed_devices, 0);
}

async fn assert_cross_tenant_writes_fail(app: &PgPool) {
    let insert = sqlx::query(
        "insert into core.outbox
             (event_id, tenant_id, event_type, producer, occurred_at,
              subject_type, subject_id, payload)
         values ($1, $2, 'parking.reservation.held', 'rls-test', now(),
                 'reservation', $3, '{}'::jsonb)",
    )
    .bind(Uuid::new_v4())
    .bind(OTHER_TENANT)
    .bind(OTHER_RESERVATION)
    .execute(app)
    .await;
    assert_sqlstate(insert.expect_err("cross-tenant insert must fail"), "42501");

    let update = sqlx::query("update parking.slot set code = 'HACK' where id = $1")
        .bind(OTHER_SLOT)
        .execute(app)
        .await
        .expect("cross-tenant update");
    assert_eq!(update.rows_affected(), 0);

    let delete = sqlx::query("delete from core.outbox where tenant_id = $1")
        .bind(OTHER_TENANT)
        .execute(app)
        .await
        .expect("cross-tenant delete");
    assert_eq!(delete.rows_affected(), 0);
}

async fn assert_streams_are_tenant_scoped(seed_app: &PgPool, other_app: &PgPool) {
    let seed_replay = outbox::fetch_after(seed_app, 0, 100)
        .await
        .expect("seed replay");
    assert_eq!(seed_replay.len(), 1);
    assert_eq!(seed_replay[0].tenant_id, SEED_TENANT);

    let other_replay = outbox::fetch_after(other_app, 0, 100)
        .await
        .expect("other replay");
    assert_eq!(other_replay.len(), 1);
    assert_eq!(other_replay[0].tenant_id, OTHER_TENANT);

    let seed_claim = outbox::claim(seed_app, 10, 5).await.expect("seed claim");
    assert_eq!(seed_claim.len(), 1);
    assert_eq!(seed_claim[0].tenant_id, SEED_TENANT);

    let other_claim = outbox::claim(other_app, 10, 5).await.expect("other claim");
    assert_eq!(other_claim.len(), 1);
    assert_eq!(other_claim[0].tenant_id, OTHER_TENANT);
}

async fn assert_missing_context_fails_closed(app: &PgPool) {
    let mut conn = app.acquire().await.expect("acquire");
    sqlx::query("reset app.tenant_id")
        .execute(&mut *conn)
        .await
        .expect("clear tenant");

    let devices: i64 = sqlx::query_scalar("select count(*) from core.device")
        .fetch_one(&mut *conn)
        .await
        .expect("query without context");
    assert_eq!(devices, 0, "RLS must deny when tenant context is absent");

    // Leave the pooled connection in the configured state before returning it.
    sqlx::query("select set_config('app.tenant_id', $1, false)")
        .bind(SEED_TENANT.to_string())
        .execute(&mut *conn)
        .await
        .expect("restore tenant");
}

fn assert_sqlstate(err: sqlx::Error, expected: &str) {
    let code = err
        .as_database_error()
        .and_then(|db| db.code())
        .map(|code| code.into_owned());
    assert_eq!(code.as_deref(), Some(expected), "unexpected error: {err}");
}
