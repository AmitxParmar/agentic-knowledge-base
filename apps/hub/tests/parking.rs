//! M2 booking-engine gate tests.
//!
//! Skipped unless `TEST_DATABASE_URL` points at a disposable database, same as
//! `tests/migrate.rs`. The cases run in one test because they share a database
//! and each resets the `core` and `parking` schemas first.

use chrono::{Duration, Utc};
use devicehub_hub::parking::{
    self, Action, HoldOutcome, HoldRequest, ReservationFilter, TransitionOutcome,
};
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
        vehicle_plate: None,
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
    reservation_reads_and_logical_projection(&pool).await;
    past_start_is_rejected(&pool).await;
    expiry_releases_the_logical_slot(&pool).await;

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
            HoldOutcome::Replayed(_)
            | HoldOutcome::SlotNotFound
            | HoldOutcome::KeyReused
            | HoldOutcome::StartsInPast => {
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

async fn logical(pool: &PgPool, slot_id: Uuid) -> String {
    sqlx::query_scalar("select logical from parking.slot_state where slot_id = $1")
        .bind(slot_id)
        .fetch_one(pool)
        .await
        .expect("logical state")
}

async fn reservation_events(pool: &PgPool, slot_id: Uuid) -> i64 {
    sqlx::query_scalar(
        "select count(*) from parking.slot_event
         where slot_id = $1 and source = 'reservation'",
    )
    .bind(slot_id)
    .fetch_one(pool)
    .await
    .expect("reservation events")
}

async fn outbox_events(pool: &PgPool, subject_id: Uuid) -> Vec<(String, serde_json::Value, bool)> {
    sqlx::query_as(
        "select event_type, payload, dispatched_at is null
         from core.outbox where subject_id = $1 order by id",
    )
    .bind(subject_id)
    .fetch_all(pool)
    .await
    .expect("outbox events")
}

async fn reservation_reads_and_logical_projection(pool: &PgPool) {
    reset(pool).await;
    let lot = parking::lots(pool).await.expect("lots").remove(0);
    let slots = parking::availability(
        pool,
        lot.id,
        Utc::now() + Duration::hours(1),
        Utc::now() + Duration::hours(2),
    )
    .await
    .expect("availability");
    let slot_id = slots[0].slot_id;
    let user_id = Uuid::new_v4();
    let starts_at = Utc::now() + Duration::hours(1);

    let HoldOutcome::Created(held) = parking::hold(
        pool,
        &HoldRequest {
            slot_id,
            starts_at,
            ends_at: starts_at + Duration::hours(2),
            idempotency_key: "read-me".to_string(),
            user_id: Some(user_id),
            vehicle_plate: Some("AB-123".to_string()),
        },
    )
    .await
    .expect("hold") else {
        panic!("fresh hold must be created");
    };

    assert_eq!(logical(pool, slot_id).await, "HELD");
    assert_eq!(reservation_events(pool, slot_id).await, 1);

    let emitted = outbox_events(pool, held.id).await;
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].0, "parking.reservation.held");
    assert_eq!(emitted[0].1["reservation_id"], serde_json::json!(held.id));
    assert_eq!(emitted[0].1["status"], "HELD");
    assert!(emitted[0].2, "new event starts undispatched");

    let view = parking::get(pool, held.id)
        .await
        .expect("get")
        .expect("reservation exists");
    assert_eq!(view.slot_code, slots[0].code);
    assert_eq!(view.vehicle_plate.as_deref(), Some("AB-123"));
    assert_eq!(view.user_id, Some(user_id));

    let list = parking::list(
        pool,
        &ReservationFilter {
            user_id: Some(user_id),
            status: Some("HELD"),
            lot_id: Some(lot.id),
            from: None,
            to: None,
            limit: 50,
        },
    )
    .await
    .expect("list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, held.id);

    let TransitionOutcome::Applied(confirmed) = parking::transition(pool, held.id, Action::Confirm)
        .await
        .expect("confirm")
    else {
        panic!("hold must confirm");
    };
    assert_eq!(confirmed.status, "CONFIRMED");
    assert_eq!(logical(pool, slot_id).await, "CONFIRMED");

    // Move the reservation into its check-in window without creating a second
    // row; this keeps the state-machine test focused.
    sqlx::query(
        "update parking.reservation
         set starts_at = now() - interval '5 minutes',
             ends_at = now() + interval '1 hour'
         where id = $1",
    )
    .bind(held.id)
    .execute(pool)
    .await
    .expect("move into check-in window");

    let TransitionOutcome::Applied(checked_in) =
        parking::transition(pool, held.id, Action::CheckIn)
            .await
            .expect("check in")
    else {
        panic!("confirmed reservation must check in");
    };
    assert_eq!(checked_in.status, "CHECKED_IN");
    assert_eq!(logical(pool, slot_id).await, "OCCUPIED_LOGICAL");

    let TransitionOutcome::Applied(completed) =
        parking::transition(pool, held.id, Action::CheckOut)
            .await
            .expect("check out")
    else {
        panic!("checked-in reservation must check out");
    };
    assert_eq!(completed.status, "COMPLETED");
    assert_eq!(logical(pool, slot_id).await, "AVAILABLE");
    assert_eq!(reservation_events(pool, slot_id).await, 4);

    let emitted = outbox_events(pool, held.id).await;
    assert_eq!(
        emitted
            .iter()
            .map(|(event_type, _, _)| event_type.as_str())
            .collect::<Vec<_>>(),
        vec![
            "parking.reservation.held",
            "parking.reservation.confirmed",
            "parking.reservation.checked_in",
            "parking.reservation.checked_out",
        ]
    );
    assert!(emitted.iter().all(|(_, _, pending)| *pending));
}

async fn past_start_is_rejected(pool: &PgPool) {
    reset(pool).await;
    let slot_id = bench_slots(pool).await[0];
    let starts_at = Utc::now() - Duration::minutes(1);

    let outcome = parking::hold(
        pool,
        &HoldRequest {
            slot_id,
            starts_at,
            ends_at: starts_at + Duration::hours(2),
            idempotency_key: "past".to_string(),
            user_id: None,
            vehicle_plate: None,
        },
    )
    .await
    .expect("past hold");
    assert!(matches!(outcome, HoldOutcome::StartsInPast));

    let rows: i64 = sqlx::query_scalar("select count(*) from parking.reservation")
        .fetch_one(pool)
        .await
        .expect("count reservations");
    assert_eq!(rows, 0);
}

async fn expiry_releases_the_logical_slot(pool: &PgPool) {
    reset(pool).await;
    let slot_id = bench_slots(pool).await[0];

    let HoldOutcome::Created(held) =
        parking::hold(pool, &hold_request(slot_id, "expire-projection"))
            .await
            .expect("hold")
    else {
        panic!("hold must be created");
    };
    sqlx::query(
        "update parking.reservation
         set hold_expires_at = now() - interval '1 second'
         where id = $1",
    )
    .bind(held.id)
    .execute(pool)
    .await
    .expect("age hold");

    assert_eq!(parking::expire(pool).await.expect("expire"), (1, 0));
    assert_eq!(logical(pool, slot_id).await, "AVAILABLE");
    assert_eq!(reservation_events(pool, slot_id).await, 2);
    let emitted = outbox_events(pool, held.id).await;
    assert_eq!(
        emitted
            .iter()
            .map(|(event_type, _, _)| event_type.as_str())
            .collect::<Vec<_>>(),
        vec!["parking.reservation.held", "parking.reservation.expired"]
    );
    assert_eq!(emitted[1].1["reason"], "hold_expired");

    let HoldOutcome::Created(confirmed) =
        parking::hold(pool, &hold_request(slot_id, "no-show-projection"))
            .await
            .expect("hold")
    else {
        panic!("second hold must be created");
    };
    parking::transition(pool, confirmed.id, Action::Confirm)
        .await
        .expect("confirm");
    assert_eq!(logical(pool, slot_id).await, "CONFIRMED");

    sqlx::query(
        "update parking.reservation
         set starts_at = now() - interval '1 hour',
             ends_at = now() + interval '1 hour'
         where id = $1",
    )
    .bind(confirmed.id)
    .execute(pool)
    .await
    .expect("move past grace");
    assert_eq!(parking::expire(pool).await.expect("no-show sweep"), (0, 1));
    assert_eq!(logical(pool, slot_id).await, "AVAILABLE");
    let emitted = outbox_events(pool, confirmed.id).await;
    assert_eq!(
        emitted
            .iter()
            .map(|(event_type, _, _)| event_type.as_str())
            .collect::<Vec<_>>(),
        vec![
            "parking.reservation.held",
            "parking.reservation.confirmed",
            "parking.reservation.no_show",
        ]
    );
    assert_eq!(emitted[2].1["reason"], "no_show_grace_elapsed");
}
