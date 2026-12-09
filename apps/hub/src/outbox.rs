//! Transactional outbox for parking domain events (P2/P3).
//!
//! Domain events are written in the same transaction as the state change they
//! describe. A dispatcher claims due rows with `for update skip locked`,
//! publishes them to the parking SSE stream, and marks them delivered.

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::{FromRow, PgPool, Postgres, Transaction};
use tokio::sync::broadcast;
use uuid::Uuid;

pub const SCHEMA_VERSION: i32 = 1;
pub const MAX_CLAIM_BATCH: i64 = 100;
pub const MAX_FETCH_BATCH: i64 = 500;
pub const MIN_LEASE_SECONDS: i64 = 5;
pub const MAX_LEASE_SECONDS: i64 = 3600;

pub const DISPATCH_BATCH: i64 = 50;
pub const DISPATCH_LEASE_SECONDS: i64 = 30;
pub const DISPATCH_INTERVAL: Duration = Duration::from_secs(1);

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

/// Public envelope pushed to the parking SSE stream and replayed by cursor.
///
/// Dispatch bookkeeping (`attempts`, `next_attempt_at`, `last_error`) is
/// intentionally absent: consumers see the event, not the delivery internals.
#[derive(Debug, Clone, Serialize)]
pub struct DomainEvent {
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
}

impl From<&OutboxRow> for DomainEvent {
    fn from(row: &OutboxRow) -> Self {
        Self {
            id: row.id,
            event_id: row.event_id,
            tenant_id: row.tenant_id,
            event_type: row.event_type.clone(),
            schema_version: row.schema_version,
            producer: row.producer.clone(),
            occurred_at: row.occurred_at,
            recorded_at: row.recorded_at,
            correlation_id: row.correlation_id,
            causation_id: row.causation_id,
            subject_type: row.subject_type.clone(),
            subject_id: row.subject_id,
            payload: row.payload.clone(),
        }
    }
}

/// One dispatcher pass. A claimed row is either marked delivered or left for
/// the next lease after a storage error.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DispatchReport {
    pub claimed: usize,
    pub dispatched: usize,
    pub failed: usize,
}

/// Current undispatched work, used by the worker's lag log.
#[derive(Debug, Clone, Copy, FromRow)]
pub struct LagSnapshot {
    pub pending: i64,
    pub retrying: i64,
    pub oldest_recorded_at: Option<DateTime<Utc>>,
}

/// Browser event name for a domain event type.
///
/// The outbox keeps the precise `parking.*` type; the stream uses the small,
/// stable vocabulary from the SSE contract.
pub fn stream_event_name(event_type: &str) -> &'static str {
    if event_type.starts_with("parking.reservation.") {
        "reservation.updated"
    } else if event_type.starts_with("parking.action.") {
        "action.updated"
    } else if event_type.starts_with("parking.incident.") {
        "incident.updated"
    } else {
        "parking.event"
    }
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

/// Read events after a cursor for `Last-Event-ID` replay.
pub async fn fetch_after(
    db: &PgPool,
    after_id: i64,
    limit: i64,
) -> Result<Vec<OutboxRow>, sqlx::Error> {
    let limit = limit.clamp(1, MAX_FETCH_BATCH);
    sqlx::query_as::<_, OutboxRow>(&format!(
        "select {OUTBOX_COLUMNS}
         from core.outbox o
         where o.id > $1
         order by o.id asc
         limit $2"
    ))
    .bind(after_id)
    .bind(limit)
    .fetch_all(db)
    .await
}

/// Pending and retrying rows. The oldest timestamp is the replay backlog age.
pub async fn lag(db: &PgPool) -> Result<LagSnapshot, sqlx::Error> {
    sqlx::query_as::<_, LagSnapshot>(
        "select
             count(*) filter (where dispatched_at is null) as pending,
             count(*) filter (where dispatched_at is null and attempts > 0) as retrying,
             min(recorded_at) filter (where dispatched_at is null) as oldest_recorded_at
         from core.outbox",
    )
    .fetch_one(db)
    .await
}

/// Drop delivered rows older than the retention window. Undispatched rows are
/// never deleted, regardless of age, so a backed-up consumer keeps its backlog.
pub async fn prune_dispatched(db: &PgPool, retention_hours: i64) -> Result<u64, sqlx::Error> {
    let hours = retention_hours.clamp(1, 24 * 365) as i32;
    sqlx::query(
        "delete from core.outbox
         where dispatched_at is not null
           and dispatched_at < now() - make_interval(hours => $1)",
    )
    .bind(hours)
    .execute(db)
    .await
    .map(|result| result.rows_affected())
}

/// Claim one batch, publish each row to the in-process parking stream, then
/// mark it delivered.
///
/// `broadcast::send` fails when no browser is subscribed. That is not a
/// delivery failure: the row is durable and remains replayable by cursor, and
/// the UI can always refetch current state. It is still marked dispatched so a
/// quiet prototype does not accumulate retries forever.
pub async fn dispatch_once(
    db: &PgPool,
    events: &broadcast::Sender<DomainEvent>,
    limit: i64,
    lease_seconds: i64,
) -> Result<DispatchReport, sqlx::Error> {
    let rows = claim(db, limit, lease_seconds).await?;
    let mut report = DispatchReport {
        claimed: rows.len(),
        ..DispatchReport::default()
    };

    for row in rows {
        let id = row.id;
        let event = DomainEvent::from(&row);
        let _ = events.send(event);

        match mark_dispatched(db, id).await {
            Ok(()) => report.dispatched += 1,
            Err(err) => {
                report.failed += 1;
                tracing::error!(outbox_id = id, %err, "outbox dispatch mark failed");
            }
        }
    }

    Ok(report)
}

/// Background dispatcher. One instance is started by the worker.
pub async fn run_dispatcher(db: PgPool, events: broadcast::Sender<DomainEvent>) {
    let mut ticker = tokio::time::interval(DISPATCH_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        ticker.tick().await;
        match dispatch_once(&db, &events, DISPATCH_BATCH, DISPATCH_LEASE_SECONDS).await {
            Ok(report) if report.claimed > 0 => {
                tracing::info!(
                    claimed = report.claimed,
                    dispatched = report.dispatched,
                    failed = report.failed,
                    "outbox dispatch"
                );
            }
            Ok(_) => {}
            Err(err) => tracing::error!(%err, "outbox dispatch claim failed"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::stream_event_name;

    #[test]
    fn maps_domain_events_to_browser_names() {
        assert_eq!(
            stream_event_name("parking.reservation.held"),
            "reservation.updated"
        );
        assert_eq!(
            stream_event_name("parking.action.decided"),
            "action.updated"
        );
        assert_eq!(
            stream_event_name("parking.incident.opened"),
            "incident.updated"
        );
        assert_eq!(stream_event_name("parking.other"), "parking.event");
    }
}
