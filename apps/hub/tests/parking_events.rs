//! M3 occupancy-engine gate tests.
//!
//! Skipped unless `TEST_DATABASE_URL` points at a disposable database, same as
//! `tests/parking.rs`. All cases run in one test because they share a database
//! and the first case drops the `core` and `parking` schemas.

use std::time::Duration as StdDuration;

use chrono::{Duration, Utc};
use devicehub_hub::parking::{self, HoldOutcome, HoldRequest};
use devicehub_hub::parking_events::{self, Ingestor, Observation, Outcome};
use devicehub_hub::simulator;
use sqlx::postgres::{PgPool, PgPoolOptions};
use uuid::Uuid;

const RESET: [&str; 3] = [
    "drop schema if exists parking cascade",
    "drop schema if exists core cascade",
    "drop table if exists _sqlx_migrations",
];

/// Seeded bench device from `0003_parking.sql`, with channels `l`, `c`, `r`.
const BENCH_DEVICE: Uuid = Uuid::from_u128(0x0192_f3c4_1a2b_7c3d_8e4f_5a6b_7c8d_9e0f);

async fn reset(pool: &PgPool) {
    for statement in RESET {
        sqlx::query(statement)
            .execute(pool)
            .await
            .expect("reset test database");
    }
    devicehub_hub::db::migrate(pool).await.expect("migrate");
}

/// A frame with an ascending sequence number, so dedupe stays out of the way.
fn frame(channel: &str, occupied: bool, seq: u32) -> Observation {
    Observation::new(
        BENCH_DEVICE,
        channel,
        occupied,
        Uuid::nil(),
        seq,
        Utc::now(),
    )
}

async fn events_for(pool: &PgPool, channel: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from parking.slot_event e
         join parking.slot_sensor s on s.slot_id = e.slot_id
         where s.device_id = $1 and s.channel = $2",
    )
    .bind(BENCH_DEVICE)
    .bind(channel)
    .fetch_one(pool)
    .await
    .expect("count events")
}

async fn physical(pool: &PgPool, channel: &str) -> String {
    sqlx::query_scalar(
        "select st.physical from parking.slot_state st
         join parking.slot_sensor s on s.slot_id = st.slot_id
         where s.device_id = $1 and s.channel = $2",
    )
    .bind(BENCH_DEVICE)
    .bind(channel)
    .fetch_one(pool)
    .await
    .expect("read physical state")
}

async fn sequence_debounces_into_one_event(pool: &PgPool, ingestor: &Ingestor) {
    // Two consistent readings are not enough; the third flips the state.
    assert!(matches!(
        ingestor
            .ingest(pool, &frame("l", true, 1))
            .await
            .expect("f1"),
        Outcome::Debouncing { samples: 1 }
    ));
    assert!(matches!(
        ingestor
            .ingest(pool, &frame("l", true, 2))
            .await
            .expect("f2"),
        Outcome::Debouncing { samples: 2 }
    ));
    assert!(matches!(
        ingestor.ingest(pool, &frame("l", true, 3)).await.expect("f3"),
        Outcome::Transitioned { to, version: 1, .. } if to == "OCCUPIED"
    ));

    assert_eq!(physical(pool, "l").await, "OCCUPIED");
    assert_eq!(events_for(pool, "l").await, 1);

    // A single contrary reading must not undo a debounced state.
    assert!(matches!(
        ingestor
            .ingest(pool, &frame("l", false, 4))
            .await
            .expect("f4"),
        Outcome::Debouncing { samples: 1 }
    ));
    assert_eq!(physical(pool, "l").await, "OCCUPIED");
    assert_eq!(events_for(pool, "l").await, 1);
}

async fn duplicate_frame_is_free(pool: &PgPool, ingestor: &Ingestor) {
    // Same `(device, boot_id, seq)` as the last accepted frame.
    let outcome = ingestor
        .ingest(pool, &frame("l", true, 4))
        .await
        .expect("duplicate");
    assert_eq!(outcome, Outcome::DuplicateFrame);
    assert_eq!(events_for(pool, "l").await, 1);
}

async fn late_frame_never_rewinds(pool: &PgPool, ingestor: &Ingestor) {
    // Well outside the 30 s lateness window: evidence only, no state change.
    let mut stale = frame("l", false, 5);
    stale.occurred_at = Utc::now() - Duration::seconds(600);
    assert_eq!(
        ingestor.ingest(pool, &stale).await.expect("stale"),
        Outcome::Stale
    );
    assert_eq!(physical(pool, "l").await, "OCCUPIED");
    assert_eq!(events_for(pool, "l").await, 1);
}

async fn unknown_channel_is_reported(pool: &PgPool, ingestor: &Ingestor) {
    // No `slot_sensor` row maps `zz` to a slot.
    assert_eq!(
        ingestor
            .ingest(pool, &frame("zz", true, 6))
            .await
            .expect("unknown"),
        Outcome::UnknownSensor
    );
}

async fn reservation_event_does_not_block_sensor_frame(pool: &PgPool, ingestor: &Ingestor) {
    let slot_id: Uuid = sqlx::query_scalar(
        "select slot_id from parking.slot_sensor
         where device_id = $1 and channel = 'l'",
    )
    .bind(BENCH_DEVICE)
    .fetch_one(pool)
    .await
    .expect("bench slot");

    let starts_at = Utc::now() + Duration::hours(1);
    assert!(matches!(
        parking::hold(
            pool,
            &HoldRequest {
                slot_id,
                starts_at,
                ends_at: starts_at + Duration::hours(1),
                idempotency_key: "sensor-after-reservation".to_string(),
                user_id: None,
                vehicle_plate: None,
            },
        )
        .await
        .expect("hold"),
        HoldOutcome::Created(_)
    ));

    let last_physical: chrono::DateTime<Utc> = sqlx::query_scalar(
        "select occurred_at from parking.slot_event
         where slot_id = $1 and source in ('sensor', 'simulator')
         order by occurred_at desc limit 1",
    )
    .bind(slot_id)
    .fetch_one(pool)
    .await
    .expect("last physical event");

    // Between the last physical event and the reservation event. If the stale
    // check counted reservation events, this frame would be rejected.
    let mut next = frame("l", false, 6);
    next.occurred_at = last_physical + Duration::milliseconds(1);
    let outcome = ingestor
        .ingest(pool, &next)
        .await
        .expect("after reservation");
    assert!(
        !matches!(outcome, Outcome::Stale),
        "reservation event made a physical frame look stale: {outcome:?}"
    );
}

async fn states_listing_covers_the_lot(pool: &PgPool) {
    let lot = devicehub_hub::parking::lots(pool)
        .await
        .expect("lots")
        .remove(0);
    let states = parking_events::lot_states(pool, lot.id)
        .await
        .expect("lot states");
    assert_eq!(states.len(), 3);
    assert!(states.iter().all(|state| state.code.starts_with('B')));
}

async fn simulator_exercises_faults(pool: &PgPool) {
    // 200 synthetic slots, a short run, no sleeping so the test stays quick.
    let mut fleet = simulator::seed(pool, simulator::DEFAULT_SLOTS)
        .await
        .expect("seed simulator");
    let report = fleet
        .run(pool, 30, StdDuration::ZERO)
        .await
        .expect("run simulator");

    // Every simulated slot has a state row, so the lot can be listed.
    let count: i64 = sqlx::query_scalar(
        "select count(*) from parking.slot_state st
         join parking.slot s on s.id = st.slot_id
         where s.code like 'SIM-%'",
    )
    .fetch_one(pool)
    .await
    .expect("count sim states");
    assert_eq!(count, simulator::DEFAULT_SLOTS as i64);

    // Slot 0 reports occupied forever: exactly one transition, then unchanged.
    let stuck: String = sqlx::query_scalar(
        "select st.physical from parking.slot_state st
         join parking.slot s on s.id = st.slot_id where s.code = 'SIM-000'",
    )
    .fetch_one(pool)
    .await
    .expect("stuck slot state");
    assert_eq!(stuck, "OCCUPIED");
    let stuck_events: i64 = sqlx::query_scalar(
        "select count(*) from parking.slot_event e
         join parking.slot s on s.id = e.slot_id where s.code = 'SIM-000'",
    )
    .fetch_one(pool)
    .await
    .expect("stuck slot events");
    assert_eq!(stuck_events, 1);

    // The flapping slot alternates and must produce several events.
    let flapping_events: i64 = sqlx::query_scalar(
        "select count(*) from parking.slot_event e
         join parking.slot s on s.id = e.slot_id where s.code = 'SIM-001'",
    )
    .fetch_one(pool)
    .await
    .expect("flapping slot events");
    assert!(
        flapping_events > 2,
        "flapping slot produced {flapping_events}"
    );

    // Duplicates and the one late frame are counted, never applied.
    assert!(report.duplicates > 0, "no duplicate frames: {report:?}");
    assert_eq!(report.stale, 1, "late frame not rejected: {report:?}");
    assert!(report.transitions > 0, "no transitions: {report:?}"); // Every slot is accounted for: occupied, free, or still unknown.
    assert_eq!(
        report.occupied + report.free + report.unknown,
        simulator::DEFAULT_SLOTS as i64,
        "states do not add up: {report:?}"
    );
    // The silent sensor never reports, so it must stay unknown.
    assert_eq!(
        report.unknown, 1,
        "silent slot should stay unknown: {report:?}"
    );
}

#[tokio::test]
async fn occupancy_and_simulator_gates() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("TEST_DATABASE_URL not set; skipping parking events tests");
        return;
    };

    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&url)
        .await
        .expect("connect to test database");
    reset(&pool).await;

    // One ingestor for the bench cases: debounce counters are per process.
    let ingestor = Ingestor::new();
    sequence_debounces_into_one_event(&pool, &ingestor).await;
    duplicate_frame_is_free(&pool, &ingestor).await;
    late_frame_never_rewinds(&pool, &ingestor).await;
    unknown_channel_is_reported(&pool, &ingestor).await;
    reservation_event_does_not_block_sensor_frame(&pool, &ingestor).await;
    states_listing_covers_the_lot(&pool).await;
    simulator_exercises_faults(&pool).await;
}
