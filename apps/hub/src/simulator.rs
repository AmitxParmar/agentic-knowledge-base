//! Synthetic fleet for the parking slice (M3).
//!
//! Seeds `SIM Lot` with `slots` virtual slots on a `simulated` device, then
//! drives them through the real occupancy pipeline (`parking_events::ingest`),
//! including the untidy cases the bench cannot reproduce on demand: a stuck
//! sensor, a flapping sensor, a silent sensor, duplicate frames, and one late
//! frame.
//!
//! Faults are chosen by slot index, so a run is reproducible: slot 0 is always
//! stuck OCCUPIED, slot 1 flaps, slot 2 goes silent, the rest alternate with a
//! 20-tick dwell.

use std::time::Duration;

use chrono::{Duration as ChronoDuration, Utc};
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use crate::parking_events::{Ingestor, Observation, Outcome};

/// Tenant and device ids are fixed so repeated seeds converge.
const TENANT: Uuid = Uuid::from_u128(0x0192_a000_0000_7000_8000_0000_0000_0001);
const LOT: Uuid = Uuid::from_u128(0x0192_c000_0000_7000_8000_0000_0000_0001);
const ZONE: Uuid = Uuid::from_u128(0x0192_c000_0000_7000_8000_0000_0000_0002);
const DEVICE: Uuid = Uuid::from_u128(0x0192_c000_0000_7000_8000_0000_0000_000f);

pub const DEFAULT_SLOTS: usize = 200;
pub const DEFAULT_TICKS: u32 = 40;
pub const DEFAULT_FRAME_INTERVAL_MS: u64 = 500;

#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub ticks: u32,
    pub frames: u64,
    pub transitions: u64,
    pub debounced: u64,
    pub unchanged: u64,
    pub duplicates: u64,
    pub stale: u64,
    pub unknown_sensor: u64,
    pub occupied: i64,
    pub free: i64,
    /// Slots that never produced enough consistent frames to leave `UNKNOWN`.
    pub unknown: i64,
    /// Mean and worst per-frame ingest time, measured in-process.
    pub ingest_avg_ms: f64,
    pub ingest_max_ms: f64,
}

pub struct Fleet {
    pub ingestor: Ingestor,
    pub slots: Vec<Uuid>,
    boot_id: Uuid,
    seq: u32,
}

/// Create (or reuse) the simulated lot, slots and their sensor channels.
pub async fn seed(db: &PgPool, slots: usize) -> Result<Fleet, sqlx::Error> {
    sqlx::query(
        "insert into core.device (id, tenant_id, external_id, name, kind, model)
         values ($1, $2, 'sim-fleet', 'Simulated Fleet', 'simulated', 'simulator')
         on conflict (id) do nothing",
    )
    .bind(DEVICE)
    .bind(TENANT)
    .execute(db)
    .await?;

    sqlx::query(
        "insert into parking.lot (id, tenant_id, name)
         values ($1, $2, 'SIM Lot') on conflict (id) do nothing",
    )
    .bind(LOT)
    .bind(TENANT)
    .execute(db)
    .await?;

    sqlx::query(
        "insert into parking.zone (id, tenant_id, lot_id, name, level)
         values ($1, $2, $3, 'SIM Row', 'L1') on conflict (id) do nothing",
    )
    .bind(ZONE)
    .bind(TENANT)
    .bind(LOT)
    .execute(db)
    .await?;

    let mut slot_ids = Vec::with_capacity(slots);
    for index in 0..slots {
        let slot_id = Uuid::from_u128(0x0192_c100_0000_7000_8000_0000_0000_0000 + index as u128);
        let code = format!("SIM-{index:03}");
        let channel = format!("sim-{index:03}");

        sqlx::query(
            "insert into parking.slot (id, tenant_id, zone_id, code, kind)
             values ($1, $2, $3, $4, 'virtual') on conflict (id) do nothing",
        )
        .bind(slot_id)
        .bind(TENANT)
        .bind(ZONE)
        .bind(&code)
        .execute(db)
        .await?;

        sqlx::query(
            "insert into parking.slot_sensor (slot_id, tenant_id, device_id, channel)
             values ($1, $2, $3, $4) on conflict (slot_id) do nothing",
        )
        .bind(slot_id)
        .bind(TENANT)
        .bind(DEVICE)
        .bind(&channel)
        .execute(db)
        .await?;

        sqlx::query(
            "insert into parking.slot_state (slot_id, tenant_id)
             values ($1, $2) on conflict (slot_id) do nothing",
        )
        .bind(slot_id)
        .bind(TENANT)
        .execute(db)
        .await?;

        slot_ids.push(slot_id);
    }

    Ok(Fleet {
        ingestor: Ingestor::new(),
        slots: slot_ids,
        boot_id: Uuid::new_v4(),
        seq: 0,
    })
}

impl Fleet {
    /// Drive `ticks` rounds of frames, one frame per responsive slot per tick.
    pub async fn run(
        &mut self,
        db: &PgPool,
        ticks: u32,
        frame_interval: Duration,
    ) -> Result<Report, sqlx::Error> {
        let mut report = Report::default();
        let slots = self.slots.clone();

        for tick in 0..ticks {
            for (index, _slot_id) in slots.iter().enumerate() {
                // Fault slots: 0 stuck occupied, 1 flapping, 2 silent.
                // Only the first three slots are faulty; the rest are ordinary.
                if index == 2 {
                    continue;
                }

                let wanted = match index {
                    // Always sees a car: one transition, then nothing.
                    0 => true,
                    // Flaps on a 6-tick period — slow enough to clear the 3-sample
                    // debounce, so it churns events the way a dirty lens does.
                    1 => tick % 6 < 3,
                    // Ordinary slot: parks for 20 ticks, then leaves.
                    _ => ((tick / 20) + index as u32) % 2 == 0,
                };

                self.seq = self.seq.wrapping_add(1);
                let observation = Observation::new(
                    DEVICE,
                    format!("sim-{index:03}"),
                    wanted,
                    self.boot_id,
                    self.seq,
                    Utc::now(),
                );
                self.count(&mut report, self.apply(db, &observation).await?);

                // Every 37th frame is retransmitted, as a lossy link would.
                if self.seq % 37 == 0 {
                    let duplicate = Observation::new(
                        DEVICE,
                        format!("sim-{index:03}"),
                        wanted,
                        self.boot_id,
                        self.seq,
                        observation.occurred_at,
                    );
                    self.count(&mut report, self.apply(db, &duplicate).await?);
                }
            }

            // One very late frame per run: state must not follow it.
            if tick == 5 {
                let late = Observation::new(
                    DEVICE,
                    "sim-003".to_string(),
                    false,
                    self.boot_id,
                    self.seq.wrapping_add(1),
                    Utc::now() - ChronoDuration::seconds(600),
                );
                self.count(&mut report, self.apply(db, &late).await?);
            }

            report.ticks = tick + 1;
            if frame_interval > Duration::ZERO {
                tokio::time::sleep(frame_interval).await;
            }
        }

        self.counts(db, &mut report).await?;
        let metrics = self.ingestor.metrics();
        report.ingest_avg_ms = metrics.avg_millis;
        report.ingest_max_ms = metrics.max_millis;
        Ok(report)
    }

    async fn apply(&self, db: &PgPool, observation: &Observation) -> Result<Outcome, sqlx::Error> {
        let mut observation = observation.clone();
        // Frames from the simulator are labelled as such, not as bench sensors.
        observation.source = "simulator";
        self.ingestor.ingest(db, &observation).await
    }

    fn count(&self, report: &mut Report, outcome: Outcome) {
        report.frames += 1;
        match outcome {
            Outcome::Transitioned { .. } => report.transitions += 1,
            Outcome::Debouncing { .. } => report.debounced += 1,
            Outcome::Unchanged => report.unchanged += 1,
            Outcome::DuplicateFrame => report.duplicates += 1,
            Outcome::Stale => report.stale += 1,
            Outcome::UnknownSensor => report.unknown_sensor += 1,
        }
    }

    /// Final tally for this fleet only, so bench slots never skew the report.
    async fn counts(&self, db: &PgPool, report: &mut Report) -> Result<(), sqlx::Error> {
        let (occupied, free, unknown): (i64, i64, i64) = sqlx::query_as(
            "select count(*) filter (where st.physical = 'OCCUPIED'),
                    count(*) filter (where st.physical = 'FREE'),
                    count(*) filter (where st.physical = 'UNKNOWN')
             from parking.slot_state st
             join parking.slot s on s.id = st.slot_id
             where s.zone_id = $1",
        )
        .bind(ZONE)
        .fetch_one(db)
        .await?;
        report.occupied = occupied;
        report.free = free;
        report.unknown = unknown;
        Ok(())
    }
}
