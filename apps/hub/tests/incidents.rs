//! M4 incident-engine gate tests.
//!
//! Skipped unless `TEST_DATABASE_URL` points at a disposable database. One test
//! covers every case because they share a database and the first case drops the
//! `core` and `parking` schemas.

use std::time::Duration as StdDuration;

use chrono::{Duration, Utc};
use devicehub_hub::incidents::{self, ResolveOutcome};
use devicehub_hub::parking_events::{Ingestor, Observation};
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

/// Ascending frame counter: `seq` must increase or the frame is a duplicate.
static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

fn frame(channel: &str, occupied: bool) -> Observation {
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // Timestamps are derived from the same counter so two frames can never
    // share a microsecond and be rejected as stale (`occurred_at <= last`).
    let occurred_at = *BASE.get_or_init(Utc::now) + Duration::milliseconds(seq as i64);
    Observation::new(
        BENCH_DEVICE,
        channel,
        occupied,
        Uuid::nil(),
        seq,
        occurred_at,
    )
}

static BASE: std::sync::OnceLock<chrono::DateTime<Utc>> = std::sync::OnceLock::new();

async fn slot_id(pool: &PgPool, code: &str) -> Uuid {
    sqlx::query_scalar("select id from parking.slot where code = $1")
        .bind(code)
        .fetch_one(pool)
        .await
        .expect("slot id")
}

/// Drive a channel to a stable state: three consistent frames debounce.
async fn drive(pool: &PgPool, ingestor: &Ingestor, channel: &str, occupied: bool) {
    for _ in 0..3 {
        ingestor
            .ingest(pool, &frame(channel, occupied))
            .await
            .expect("frame");
    }
}

async fn rows(pool: &PgPool, rule: &str, subject: Uuid) -> Vec<(String, Option<String>, i32)> {
    sqlx::query_as(
        "select status, resolution, occurrence_count from core.incident
         where rule_id = $1 and subject_id = $2 order by opened_at",
    )
    .bind(rule)
    .bind(subject)
    .fetch_all(pool)
    .await
    .expect("incident rows")
}

async fn unreserved_occupancy_dedupes_then_resolves(pool: &PgPool, ingestor: &Ingestor) {
    let slot = slot_id(pool, "B-02").await;

    drive(pool, ingestor, "c", true).await;
    let opened = rows(pool, "PARK-003", slot).await;
    assert_eq!(
        opened.len(),
        1,
        "one incident on first occupancy: {opened:?}"
    );
    assert_eq!(opened[0].0, "open");

    // Repeated occupied frames are `Unchanged`: no second incident, no bump.
    drive(pool, ingestor, "c", true).await;
    let unchanged = rows(pool, "PARK-003", slot).await;
    assert_eq!(
        unchanged.len(),
        1,
        "repeat frames duplicated: {unchanged:?}"
    );
    assert_eq!(
        unchanged[0].2, 1,
        "repeat frames bumped count: {unchanged:?}"
    );

    // Leaving closes it explicitly with a machine resolution.
    drive(pool, ingestor, "c", false).await;
    let closed = rows(pool, "PARK-003", slot).await;
    assert_eq!(closed[0].0, "resolved");
    assert_eq!(closed[0].1.as_deref(), Some("fixed"));

    // Re-occupying after closure opens a new incident rather than reopening.
    drive(pool, ingestor, "c", true).await;
    assert_eq!(rows(pool, "PARK-003", slot).await.len(), 2);
}

async fn flapping_is_one_incident(pool: &PgPool, ingestor: &Ingestor) {
    let slot = slot_id(pool, "B-03").await;

    // Six transitions inside the window is the PARK-006 threshold; two more
    // prove that a still-flapping slot bumps the incident instead of opening one.
    for flip in 0..8 {
        drive(pool, ingestor, "r", flip % 2 == 0).await;
    }

    let flapping = rows(pool, "PARK-006", slot).await;
    assert_eq!(flapping.len(), 1, "flapping reported once: {flapping:?}");
    assert_eq!(flapping[0].0, "open");
    assert!(flapping[0].2 > 1, "occurrences accumulate: {flapping:?}");
}

async fn operator_resolution_is_explicit_and_one_shot(pool: &PgPool) {
    let slot = slot_id(pool, "B-02").await;
    let (id,): (Uuid,) = sqlx::query_as(
        "select id from core.incident where rule_id = 'PARK-003' and subject_id = $1
         and status = 'open' order by opened_at desc limit 1",
    )
    .bind(slot)
    .fetch_one(pool)
    .await
    .expect("open incident");

    match incidents::resolve(pool, id, "false_positive", Some("bay camera test"))
        .await
        .expect("resolve")
    {
        ResolveOutcome::Resolved(incident) => {
            assert_eq!(incident.status, "resolved");
            assert_eq!(incident.resolution.as_deref(), Some("false_positive"));
            assert!(incident.resolved_at.is_some());
        }
        _ => panic!("expected resolved"),
    }

    // Second attempt is refused, and the first decision survives.
    match incidents::resolve(pool, id, "fixed", None)
        .await
        .expect("second resolve")
    {
        ResolveOutcome::AlreadyClosed(status) => assert_eq!(status, "resolved"),
        _ => panic!("expected already closed"),
    }

    // The resolution note lands in the append-only evidence timeline.
    let kinds: Vec<String> = sqlx::query_scalar(
        "select kind from core.incident_evidence where incident_id = $1 order by id",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .expect("evidence");
    assert_eq!(kinds.first().map(String::as_str), Some("rule_hit"));
    assert!(kinds.contains(&"note".to_string()));
}

async fn sweep_flags_a_silent_device_then_clears_it(pool: &PgPool, ingestor: &Ingestor) {
    // A device that has never reported, on its own bay. The bench device cannot
    // be used here: the cases above just fed it frames, so it is not silent.
    let silent: Uuid = Uuid::from_u128(0x0192_f3c4_1a2b_7c3d_8e4f_5a6b_7c8d_9e10);
    let spare_slot: Uuid = Uuid::new_v4();
    sqlx::query(
        "insert into parking.slot (id, tenant_id, zone_id, code, kind)
         select $1, tenant_id, zone_id, 'T-99', 'real' from parking.slot where code = 'B-01'",
    )
    .bind(spare_slot)
    .execute(pool)
    .await
    .expect("spare slot");
    sqlx::query(
        "insert into core.device (id, tenant_id, external_id, name, kind)
         select $1, tenant_id, 'TEST-SWEEP-01', 'Silent bay sensor', 'simulated'
         from parking.slot where id = $2",
    )
    .bind(silent)
    .bind(spare_slot)
    .execute(pool)
    .await
    .expect("silent device");
    sqlx::query(
        "insert into parking.slot_sensor (slot_id, tenant_id, device_id, channel)
         select id, tenant_id, $1, 'x' from parking.slot where id = $2",
    )
    .bind(silent)
    .bind(spare_slot)
    .execute(pool)
    .await
    .expect("silent sensor mapping");

    let (opened, _) = incidents::sweep(pool).await.expect("first sweep");
    assert!(opened >= 1, "silent device not flagged");

    // A second sweep touches the same row instead of opening another.
    incidents::sweep(pool).await.expect("second sweep");
    let offline: i64 = sqlx::query_scalar(
        "select count(*) from core.incident where rule_id = 'PARK-005' and subject_id = $1",
    )
    .bind(silent)
    .fetch_one(pool)
    .await
    .expect("offline incidents");
    assert_eq!(offline, 1, "sweep must not duplicate an active incident");

    // Three frames make the device alive again (and its bay state known); the
    // next sweep closes the incident.
    for _ in 0..3 {
        let mut alive = frame("x", false);
        alive.device_id = silent;
        ingestor
            .ingest(pool, &alive)
            .await
            .expect("heartbeat frame");
    }
    incidents::sweep(pool).await.expect("third sweep");

    let offline = rows(pool, "PARK-005", silent).await;
    assert_eq!(offline.len(), 1);
    assert_eq!(offline[0].0, "resolved");
    assert_eq!(offline[0].1.as_deref(), Some("fixed"));
}

async fn simulator_faults_map_to_one_incident_each(pool: &PgPool) {
    let mut fleet = simulator::seed(pool, simulator::DEFAULT_SLOTS)
        .await
        .expect("seed simulator");
    fleet
        .run(pool, 30, StdDuration::ZERO)
        .await
        .expect("run simulator");

    // Stuck-occupied slot: one unreserved-occupancy incident, not one per frame.
    let stuck = slot_id(pool, "SIM-000").await;
    let stuck_rows = rows(pool, "PARK-003", stuck).await;
    assert_eq!(stuck_rows.len(), 1, "stuck slot: {stuck_rows:?}");

    // Flapping slot: one incident however long it keeps flapping.
    let flapping = slot_id(pool, "SIM-001").await;
    let flapping_rows = rows(pool, "PARK-006", flapping).await;
    assert_eq!(flapping_rows.len(), 1, "flapping slot: {flapping_rows:?}");

    // Silent slot never transitions, so it cannot raise a slot rule; only the
    // sweep can catch it, and it must still be a single incident.
    let silent = slot_id(pool, "SIM-002").await;
    assert!(rows(pool, "PARK-003", silent).await.is_empty());

    // Active dedupe holds across the whole run: no rule/subject has two active rows.
    let duplicates: i64 = sqlx::query_scalar(
        "select count(*) from (
            select tenant_id, rule_id, subject_type, subject_id
            from core.incident
            where status in ('open', 'investigating', 'awaiting_approval', 'mitigating')
            group by 1, 2, 3, 4 having count(*) > 1
         ) d",
    )
    .fetch_one(pool)
    .await
    .expect("duplicate check");
    assert_eq!(duplicates, 0, "duplicate active incidents exist");
}

#[tokio::test]
async fn incident_engine_gates() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("TEST_DATABASE_URL not set; skipping incident tests");
        return;
    };

    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(&url)
        .await
        .expect("connect to test database");
    reset(&pool).await;

    let ingestor = Ingestor::new();
    unreserved_occupancy_dedupes_then_resolves(&pool, &ingestor).await;
    flapping_is_one_incident(&pool, &ingestor).await;
    operator_resolution_is_explicit_and_one_shot(&pool).await;
    sweep_flags_a_silent_device_then_clears_it(&pool, &ingestor).await;
    simulator_faults_map_to_one_incident_each(&pool).await;
}
