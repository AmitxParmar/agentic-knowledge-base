//! Database pool, tenant context and migrations.

use std::str::FromStr;
use std::time::Duration;

use devicehub_common::Settings;
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions, Postgres};
use sqlx::Transaction;
use uuid::Uuid;

/// Connect with the deployment tenant installed on every pooled connection.
///
/// The runtime role must be a non-`BYPASSRLS` application role. A superuser
/// (such as the default local `postgres`) bypasses RLS even with
/// `FORCE ROW LEVEL SECURITY`; use `connect_options_for_tenant` with the app
/// role in production and in the cross-tenant tests.
pub async fn connect(settings: &Settings) -> Result<PgPool, sqlx::Error> {
    connect_for_tenant(
        &settings.database_url,
        settings.tenant_id,
        settings.db_max_connections,
    )
    .await
}

/// Same as [`connect`] for callers that already parsed connection options,
/// such as tests that swap the runtime role.
pub async fn connect_for_tenant(
    url: &str,
    tenant_id: Uuid,
    max_connections: u32,
) -> Result<PgPool, sqlx::Error> {
    connect_options_for_tenant(PgConnectOptions::from_str(url)?, tenant_id, max_connections).await
}

/// Build a pool whose connections set the tenant-scoped RLS GUC on acquisition.
pub async fn connect_options_for_tenant(
    options: PgConnectOptions,
    tenant_id: Uuid,
    max_connections: u32,
) -> Result<PgPool, sqlx::Error> {
    let tenant = tenant_id.to_string();
    PgPoolOptions::new()
        .max_connections(max_connections)
        .acquire_timeout(Duration::from_secs(5))
        .after_connect(move |conn, _meta| {
            let tenant = tenant.clone();
            Box::pin(async move {
                // Session-scoped because the deployment has one principal
                // tenant per process. Transactions also copy this into a
                // transaction-local setting via `begin`, so a connection can
                // never be reused without the tenant being explicit.
                sqlx::query("select set_config('app.tenant_id', $1, false)")
                    .bind(tenant)
                    .execute(&mut *conn)
                    .await?;
                Ok(())
            })
        })
        .connect_with(options)
        .await
}

/// Begin a transaction and copy the session tenant into `SET LOCAL`.
///
/// This is the per-transaction half of ADR-0009. The session value comes from
/// server configuration, never from request input.
pub async fn begin(pool: &PgPool) -> Result<Transaction<'_, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "select set_config(
             'app.tenant_id',
             coalesce(current_setting('app.tenant_id', true), ''),
             true
         )",
    )
    .execute(&mut *tx)
    .await?;
    Ok(tx)
}

/// Apply embedded migrations through the owner URL, then close that pool.
///
/// Safe to run on every boot, and on both the API and the worker, because SQLx
/// takes an advisory lock. The runtime pool is separate so the application role
/// never needs DDL privileges.
pub async fn migrate_for(settings: &Settings) -> anyhow::Result<()> {
    let url = settings
        .migration_database_url
        .as_deref()
        .unwrap_or(&settings.database_url);
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(5))
        .connect(url)
        .await?;
    let result = sqlx::migrate!("./migrations").run(&pool).await;
    pool.close().await;
    Ok(result?)
}

/// Apply embedded migrations on an existing pool. Used by tests that connect
/// directly and by callers that already hold a privileged pool.
pub async fn migrate(pool: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    sqlx::migrate!("./migrations").run(pool).await
}
