//! P2 outbox contract tests.
//!
//! Skipped unless `TEST_DATABASE_URL` points at a disposable database. One test
//! covers append, claim/lease, retry and dispatch because they share a schema.

use chrono::Utc;
use devicehub_hub::outbox::{self, NewEvent};
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use tokio::sync::broadcast;
use uuid::Uuid;

const RESET: [&str; 3] = [
    "drop schema if exists parking cascade",
    "drop schema if exists core cascade",
    "drop table if exists _sqlx_migrations",
];

#[tokio::test]
async fn outbox_claim_and_dispatch_contract() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("TEST_DATABASE_URL not set; skipping outbox tests");
        return;
    };

    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .expect("connect to test database");

    for statement in RESET {
        sqlx::query(statement)
            .execute(&pool)
            .await
            .expect("reset test database");
    }
    devicehub_hub::db::migrate(&pool).await.expect("migrate");

    let tenant_id: Uuid = sqlx::query_scalar("select id from core.tenant limit 1")
        .fetch_one(&pool)
        .await
        .expect("tenant");
    let subject_id = Uuid::new_v4();

    let mut tx = pool.begin().await.expect("begin");
    let event_id = outbox::append(
        &mut tx,
        NewEvent {
            event_type: "parking.reservation.held",
            tenant_id,
            producer: "test",
            occurred_at: Utc::now(),
            correlation_id: Some(subject_id),
            causation_id: None,
            subject_type: "reservation",
            subject_id,
            payload: json!({ "reservation_id": subject_id }),
        },
    )
    .await
    .expect("append");
    tx.commit().await.expect("commit");

    let claimed = outbox::claim(&pool, 10, 5).await.expect("claim");
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].event_id, event_id);
    assert_eq!(claimed[0].attempts, 1);
    assert!(claimed[0].dispatched_at.is_none());

    // The lease prevents a second dispatcher from taking the same row.
    assert!(outbox::claim(&pool, 10, 5)
        .await
        .expect("second claim")
        .is_empty());

    outbox::mark_failed(&pool, claimed[0].id, "publish failed", 60)
        .await
        .expect("mark failed");
    sqlx::query(
        "update core.outbox set next_attempt_at = now() - interval '1 second' where id = $1",
    )
    .bind(claimed[0].id)
    .execute(&pool)
    .await
    .expect("release lease");

    let retried = outbox::claim(&pool, 10, 5).await.expect("retry claim");
    assert_eq!(retried.len(), 1);
    assert_eq!(retried[0].attempts, 2);
    assert_eq!(retried[0].last_error.as_deref(), Some("publish failed"));

    outbox::mark_dispatched(&pool, retried[0].id)
        .await
        .expect("mark dispatched");
    assert!(outbox::claim(&pool, 10, 5)
        .await
        .expect("post-dispatch claim")
        .is_empty());

    let dispatched: bool =
        sqlx::query_scalar("select dispatched_at is not null from core.outbox where id = $1")
            .bind(retried[0].id)
            .fetch_one(&pool)
            .await
            .expect("dispatched flag");
    assert!(dispatched);

    // P3 dispatcher: claim, publish to the stream, and mark delivered.
    let mut tx = pool.begin().await.expect("begin second event");
    let second_event_id = outbox::append(
        &mut tx,
        NewEvent {
            event_type: "parking.reservation.confirmed",
            tenant_id,
            producer: "test",
            occurred_at: Utc::now(),
            correlation_id: Some(subject_id),
            causation_id: None,
            subject_type: "reservation",
            subject_id,
            payload: json!({ "reservation_id": subject_id, "status": "CONFIRMED" }),
        },
    )
    .await
    .expect("append second event");
    tx.commit().await.expect("commit second event");

    let lag = outbox::lag(&pool).await.expect("lag before dispatch");
    assert_eq!(lag.pending, 1);
    assert_eq!(lag.retrying, 0);
    assert!(lag.oldest_recorded_at.is_some());

    let (domain_events, mut receiver) = broadcast::channel(8);
    let report = outbox::dispatch_once(&pool, &domain_events, 10, 5)
        .await
        .expect("dispatch");
    assert_eq!(report.claimed, 1);
    assert_eq!(report.dispatched, 1);
    assert_eq!(report.failed, 0);

    let published = receiver.try_recv().expect("published domain event");
    assert_eq!(published.event_id, second_event_id);
    assert_eq!(published.event_type, "parking.reservation.confirmed");
    assert_eq!(published.subject_id, subject_id);
    assert_eq!(
        outbox::stream_event_name(&published.event_type),
        "reservation.updated"
    );

    let replay = outbox::fetch_after(&pool, published.id - 1, 10)
        .await
        .expect("fetch after");
    assert_eq!(replay.len(), 1);
    assert_eq!(replay[0].event_id, second_event_id);

    assert!(outbox::claim(&pool, 10, 5)
        .await
        .expect("post-dispatch claim")
        .is_empty());

    let lag = outbox::lag(&pool).await.expect("lag after dispatch");
    assert_eq!(lag.pending, 0);
    assert_eq!(lag.retrying, 0);
    assert!(lag.oldest_recorded_at.is_none());

    // Delivered rows are pruned; the newer delivered row stays.
    sqlx::query(
        "update core.outbox set dispatched_at = now() - interval '200 hours' where id = $1",
    )
    .bind(retried[0].id)
    .execute(&pool)
    .await
    .expect("age delivered row");
    let deleted = outbox::prune_dispatched(&pool, 168)
        .await
        .expect("prune delivered rows");
    assert_eq!(deleted, 1);
    let old_rows: i64 = sqlx::query_scalar("select count(*) from core.outbox where id = $1")
        .bind(retried[0].id)
        .fetch_one(&pool)
        .await
        .expect("count pruned row");
    assert_eq!(old_rows, 0);
    let fresh_rows: i64 = sqlx::query_scalar("select count(*) from core.outbox where id = $1")
        .bind(published.id)
        .fetch_one(&pool)
        .await
        .expect("count fresh row");
    assert_eq!(fresh_rows, 1);

    for statement in RESET {
        let _ = sqlx::query(statement).execute(&pool).await;
    }
}
