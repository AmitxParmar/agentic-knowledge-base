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
    let third = frame("l", true, 3);
    let third_at = third.occurred_at;
    assert!(matches!(
        ingestor.ingest(pool, &third).await.expect("f3"),
        Outcome::Transitioned { to, version: 1, .. } if to == "OCCUPIED"
    ));

    assert_eq!(physical(pool, "l").await, "OCCUPIED");
    assert_eq!(events_for(pool, "l").await, 1);

    // The state row now carries the sensor timestamp, so the next frame can be
    // judged stale without scanning the event log.
    let last_sensor: Option<chrono::DateTime<Utc>> = sqlx::query_scalar(
        "select st.last_sensor_event_at from parking.slot_state st
         join parking.slot_sensor s on s.slot_id = st.slot_id
         where s.device_id = $1 and s.channel = 'l'",
    )
    .bind(BENCH_DEVICE)
    .fetch_one(pool)
    .await
    .expect("last sensor timestamp");
    assert_eq!(
        last_sensor.map(|ts| ts.timestamp_micros()),
        Some(third_at.timestamp_micros())
    );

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

async fn unchanged_frame_skips_write(pool: &PgPool, ingestor: &Ingestor) {
    let version_before: i64 = sqlx::query_scalar(
        "select st.version from parking.slot_state st
         join parking.slot_sensor s on s.slot_id = st.slot_id
         where s.device_id = $1 and s.channel = 'l'",
    )
    .bind(BENCH_DEVICE)
    .fetch_one(pool)
    .await
    .expect("version");

    // The slot already reads OCCUPIED: a fresh OCCUPIED frame is a no-op and
    // must not append an event or bump the compare-and-set version.
    assert_eq!(
        ingestor
            .ingest(pool, &frame("l", true, 100))
            .await
            .expect("unchanged"),
        Outcome::Unchanged
    );

    let version_after: i64 = sqlx::query_scalar(
        "select st.version from parking.slot_state st
         join parking.slot_sensor s on s.slot_id = st.slot_id
         where s.device_id = $1 and s.channel = 'l'",
    )
    .bind(BENCH_DEVICE)
    .fetch_one(pool)
    .await
    .expect("version");
    assert_eq!(version_before, version_after);

    // The reservation test added a reservation event; count only physical ones.
    let sensor_events: i64 = sqlx::query_scalar(
        "select count(*) from parking.slot_event e
         join parking.slot_sensor s on s.slot_id = e.slot_id
         where s.device_id = $1 and s.channel = 'l'
           and e.source in ('sensor', 'simulator')",
    )
    .bind(BENCH_DEVICE)
    .fetch_one(pool)
    .await
    .expect("sensor events");
    assert_eq!(sensor_events, 1);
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
    unchanged_frame_skips_write(&pool, &ingestor).await;
    states_listing_covers_the_lot(&pool).await;
    simulator_exercises_faults(&pool).await;
}

#[test]
fn calibrated_channels_map_to_sensor_observations() {
    use chrono::TimeZone;
    use devicehub_common::wire::{LineSensors, TelemetryV1};
    use devicehub_hub::parking_events::observations_from_telemetry;

    let device_id = Uuid::new_v4();
    let boot_id = Uuid::new_v4();
    let at = Utc.with_ymd_and_hms(2026, 12, 20, 12, 0, 0).unwrap();
    let telemetry = TelemetryV1 {
        schema_version: 1,
        device_id,
        boot_id,
        seq: 7,
        ts: at,
        ts_mono_ms: None,
        fw_version: None,
        distance_cm: None,
        line: Some(LineSensors {
            l: 100,
            c: Some(600),
            r: 900,
        }),
        motion: None,
        power: None,
        config_version: None,
    };

    // l: 100 < 200 occupied; c: 600 < 500 not occupied; r: 900 < 800 not
    // occupied. Unknown channel and uncalibrated channel are skipped.
    let mappings = vec![
        ("l".to_string(), 200),
        ("c".to_string(), 500),
        ("r".to_string(), 800),
        ("x".to_string(), 100),
    ];
    let observations = observations_from_telemetry(&telemetry, at, &mappings);
    assert_eq!(observations.len(), 3);
    assert_eq!(observations[0].channel, "l");
    assert!(observations[0].occupied);
    assert!(!observations[1].occupied);
    assert!(!observations[2].occupied);
    assert_eq!(observations[0].source, "sensor");
    assert_eq!(observations[0].seq, 7);
    assert_eq!(observations[0].boot_id, boot_id);
    assert_eq!(observations[0].occurred_at, at);

    // No line payload, or no calibrated channels at all, drives nothing.
    let no_line = TelemetryV1 {
        line: None,
        ..telemetry.clone()
    };
    assert!(observations_from_telemetry(&no_line, at, &mappings).is_empty());
    assert!(observations_from_telemetry(&telemetry, at, &[]).is_empty());

    // A device with only l/r sensors never gets a c observation.
    let two_sensor = TelemetryV1 {
        line: Some(LineSensors {
            l: 100,
            c: None,
            r: 100,
        }),
        ..telemetry.clone()
    };
    let mapped = observations_from_telemetry(&two_sensor, at, &mappings);
    assert_eq!(mapped.len(), 2);
    assert_eq!(mapped[0].channel, "l");
    assert_eq!(mapped[1].channel, "r");
}
