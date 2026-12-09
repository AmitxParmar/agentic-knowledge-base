//! Transactional outbox for parking domain events (P2).
//!
//! Domain events are written in the same transaction as the state change they
//! describe. A dispatcher claims due rows with `for update skip locked` and
//! marks them after publish. P2 defines the storage and claim contract; the
//! browser stream/dispatcher is wired with the P3 UI.

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

pub const SCHEMA_VERSION: i32 = 1;
pub const MAX_CLAIM_BATCH: i64 = 100;
pub const MIN_LEASE_SECONDS: i64 = 5;
pub const MAX_LEASE_SECONDS: i64 = 3600;

const OUTBOX_COLUMNS: &str = "o.id, o.event_id, o.tenant_id, o.event_type, o.schema_version, \
     o.producer, o.occurred_at, o.recorded_at, o.correlation_id, o.causation_id, o.subject_type, \
     o.subject_id, o.payload, o.dispatched_at, o.attempts, o.next_attempt_at, o.last_error";

/// Facts needed to append one domain event.
#[derive(Debug, Clone)]
pub struct NewEvent<'a> {
    pub event_type: &'a str,
    pub tenant_id: Uuid,
    pub producer: &'a str,
    pub occurred_at: DateTime<Utc>,
    pub correlation_id: Option<Uuid>,
    pub causation_id: Option<Uuid>,
    pub subject_type: &'a str,
    pub subject_id: Uuid,
    pub payload: Value,
}

#[derive(Debug, Clone, FromRow)]
pub struct OutboxRow {
    pub id: i64,
    pub event_id: Uuid,
    pub tenant_id: Uuid,
    pub event_type: String,
    pub schema_version: i32,
    pub producer: String,
    pub occurred_at: DateTime<Utc>,
    pub recorded_at: DateTime<Utc>,
    pub correlation_id: Option<Uuid>,
    pub causation_id: Option<Uuid>,
    pub subject_type: String,
    pub subject_id: Uuid,
    pub payload: Value,
    pub dispatched_at: Option<DateTime<Utc>>,
    pub attempts: i32,
    pub next_attempt_at: DateTime<Utc>,
    pub last_error: Option<String>,
}

/// Append one event inside an existing write transaction.
///
/// The generated `event_id` is stable for the row. Retrying the caller's
/// transaction produces a new row, so callers must make their state change
/// idempotent first (for example via an idempotency key or one-shot decision).
pub async fn append(
    tx: &mut Transaction<'_, Postgres>,
    event: NewEvent<'_>,
) -> Result<Uuid, sqlx::Error> {
    let event_id = Uuid::new_v4();
    sqlx::query(
        "insert into core.outbox
             (event_id, tenant_id, event_type, schema_version, producer, occurred_at,
              correlation_id, causation_id, subject_type, subject_id, payload)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(event_id)
    .bind(event.tenant_id)
    .bind(event.event_type)
    .bind(SCHEMA_VERSION)
    .bind(event.producer)
    .bind(event.occurred_at)
    .bind(event.correlation_id)
    .bind(event.causation_id)
    .bind(event.subject_type)
    .bind(event.subject_id)
    .bind(event.payload)
    .execute(&mut **tx)
    .await?;
    Ok(event_id)
}

/// Claim due rows for one dispatcher attempt.
///
/// `next_attempt_at` acts as the lease: a crashed dispatcher's rows become
/// claimable again after `lease_seconds` instead of remaining locked forever.
pub async fn claim(
    db: &PgPool,
    limit: i64,
    lease_seconds: i64,
) -> Result<Vec<OutboxRow>, sqlx::Error> {
    let limit = limit.clamp(1, MAX_CLAIM_BATCH);
    let lease = lease_seconds.clamp(MIN_LEASE_SECONDS, MAX_LEASE_SECONDS);
    sqlx::query_as::<_, OutboxRow>(&format!(
        "with claimed as (
             select id
             from core.outbox
             where dispatched_at is null and next_attempt_at <= now()
             order by id
             limit $1
             for update skip locked
         )
         update core.outbox o
         set attempts = o.attempts + 1,
             next_attempt_at = now() + make_interval(secs => $2)
         from claimed c
         where o.id = c.id
         returning {OUTBOX_COLUMNS}"
    ))
    .bind(limit)
    .bind(lease as f64)
    .fetch_all(db)
    .await
}

/// Mark a claimed row as delivered.
pub async fn mark_dispatched(db: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "update core.outbox
         set dispatched_at = now(), last_error = null
         where id = $1 and dispatched_at is null",
    )
    .bind(id)
    .execute(db)
    .await
    .map(|_| ())
}

/// Release a claimed row for a later retry, recording the failure reason.
pub async fn mark_failed(
    db: &PgPool,
    id: i64,
    error: &str,
    retry_after_seconds: i64,
) -> Result<(), sqlx::Error> {
    let retry = retry_after_seconds.clamp(1, MAX_LEASE_SECONDS);
    sqlx::query(
        "update core.outbox
         set next_attempt_at = now() + make_interval(secs => $2),
             last_error = $3
         where id = $1 and dispatched_at is null",
    )
    .bind(id)
    .bind(retry as f64)
    .bind(error)
    .execute(db)
    .await
    .map(|_| ())
}
