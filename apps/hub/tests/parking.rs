//! M2 booking-engine gate tests.
//!
//! Skipped unless `TEST_DATABASE_URL` points at a disposable database, same as
//! `tests/migrate.rs`. The cases run in one test because they share a database
//! and each resets the `core` and `parking` schemas first.

use chrono::{Duration, Utc};
use devicehub_hub::parking::{self, Action, HoldOutcome, HoldRequest, TransitionOutcome};
use sqlx::postgres::{PgPool, PgPoolOptions};
use uuid::Uuid;

const RESET: [&str; 3] = [
    "drop schema if exists parking cascade",
    "drop schema if exists core cascade",
    "drop table if exists _sqlx_migrations",
];

async fn reset(pool: &PgPool) {
    for statement in RESET {
        sqlx::query(statement)
            .execute(pool)
            .await
            .expect("reset test database");
    }
    devicehub_hub::db::migrate(pool).await.expect("migrate");
}

fn hold_request(slot_id: Uuid, key: &str) -> HoldRequest {
    let starts_at = Utc::now() + Duration::hours(1);
    HoldRequest {
        slot_id,
        starts_at,
        ends_at: starts_at + Duration::hours(2),
        idempotency_key: key.to_string(),
        user_id: None,
    }
}

/// Slot ids in the seeded bench lot for the next hour window.
async fn bench_slots(pool: &PgPool) -> Vec<Uuid> {
    let lot = parking::lots(pool).await.expect("lots").remove(0);
    parking::availability(
        pool,
        lot.id,
        Utc::now() + Duration::hours(1),
        Utc::now() + Duration::hours(2),
    )
    .await
    .expect("availability")
    .into_iter()
    .map(|slot| slot.slot_id)
    .collect()
}

#[tokio::test]
async fn booking_engine_gates() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("TEST_DATABASE_URL not set; skipping parking tests");
        return;
    };

    let pool = PgPoolOptions::new()
        .max_connections(60)
        .connect(&url)
        .await
        .expect("connect to test database");

    fifty_concurrent_holds_have_one_winner(&pool).await;
    expired_hold_cannot_be_confirmed(&pool).await;
    repeated_request_returns_the_same_reservation(&pool).await;
    held_slot_is_not_available(&pool).await;

    for statement in RESET {
        let _ = sqlx::query(statement).execute(&pool).await;
    }
}

async fn fifty_concurrent_holds_have_one_winner(pool: &PgPool) {
    reset(pool).await;
    let slots = bench_slots(pool).await;
    assert_eq!(slots.len(), 3, "seed creates three bench slots");
    let slot_id = slots[0];

    let mut handles = Vec::new();
    for attempt in 0..50 {
        let pool = pool.clone();
        let req = hold_request(slot_id, &format!("race-{attempt}"));
        handles.push(tokio::spawn(
            async move { parking::hold(&pool, &req).await },
        ));
    }

    let mut winners = 0;
    let mut conflicts = 0;
    for handle in handles {
        match handle.await.expect("task").expect("hold query") {
            HoldOutcome::Created(_) => winners += 1,
            HoldOutcome::SlotTaken => conflicts += 1,
            HoldOutcome::Replayed(_) | HoldOutcome::SlotNotFound | HoldOutcome::KeyReused => {
                panic!("unexpected outcome for a distinct idempotency key")
            }
        }
    }

    assert_eq!(winners, 1, "exactly one hold may win the slot");
    assert_eq!(conflicts, 49);

    let rows: i64 = sqlx::query_scalar("select count(*) from parking.reservation")
        .fetch_one(pool)
        .await
        .expect("count reservations");
    assert_eq!(rows, 1);
}

async fn expired_hold_cannot_be_confirmed(pool: &PgPool) {
    reset(pool).await;
    let slot_id = bench_slots(pool).await[0];

    let HoldOutcome::Created(held) = parking::hold(pool, &hold_request(slot_id, "expire-me"))
        .await
        .expect("hold")
    else {
        panic!("first hold must be created");
    };

    sqlx::query(
        "update parking.reservation
         set hold_expires_at = now() - interval '1 second'
         where id = $1",
    )
    .bind(held.id)
    .execute(pool)
    .await
    .expect("age the hold");

    match parking::transition(pool, held.id, Action::Confirm)
        .await
        .expect("confirm")
    {
        TransitionOutcome::Rejected { reason, .. } => assert_eq!(reason, "hold_expired"),
        _ => panic!("an expired hold must not confirm"),
    }
}

async fn repeated_request_returns_the_same_reservation(pool: &PgPool) {
    reset(pool).await;
    let slots = bench_slots(pool).await;
    let req = hold_request(slots[0], "same-key");

    let HoldOutcome::Created(first) = parking::hold(pool, &req).await.expect("first hold") else {
        panic!("first hold must be created");
    };
    let HoldOutcome::Replayed(second) = parking::hold(pool, &req).await.expect("retry") else {
        panic!("retry must replay the first result");
    };
    assert_eq!(first.id, second.id);

    let rows: i64 = sqlx::query_scalar("select count(*) from parking.reservation")
        .fetch_one(pool)
        .await
        .expect("count reservations");
    assert_eq!(rows, 1);

    // The same key for a different slot is a client error, not a second booking.
    assert!(matches!(
        parking::hold(pool, &hold_request(slots[1], "same-key"))
            .await
            .expect("reused key"),
        HoldOutcome::KeyReused
    ));
}

async fn held_slot_is_not_available(pool: &PgPool) {
    reset(pool).await;
    let slot_id = bench_slots(pool).await[0];

    parking::hold(pool, &hold_request(slot_id, "blocks-availability"))
        .await
        .expect("hold");

    let lot = parking::lots(pool).await.expect("lots").remove(0);
    let from = Utc::now() + Duration::hours(1);
    let slots = parking::availability(pool, lot.id, from, from + Duration::hours(2))
        .await
        .expect("availability");

    let held = slots.iter().find(|s| s.slot_id == slot_id).expect("slot");
    assert!(!held.available);
    assert_eq!(slots.iter().filter(|s| s.available).count(), 2);

    let swept = parking::expire(pool).await.expect("expire sweep");
    assert_eq!(swept, (0, 0), "a fresh hold is not swept");
}
