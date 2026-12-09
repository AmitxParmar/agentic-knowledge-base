//! P2 outbox contract tests.
//!
//! Skipped unless `TEST_DATABASE_URL` points at a disposable database. One test
//! covers append, claim/lease, retry and dispatch because they share a schema.

use chrono::Utc;
use devicehub_hub::outbox::{self, NewEvent};
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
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

    for statement in RESET {
        let _ = sqlx::query(statement).execute(&pool).await;
    }
}
