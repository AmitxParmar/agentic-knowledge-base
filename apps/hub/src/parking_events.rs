//! Parking occupancy engine (M3): sensor frame → debounced physical transition.
//!
//! The pipeline is deliberately narrow: map a device channel to a slot, drop
//! duplicate and late frames, require `DEBOUNCE_SAMPLES` consistent readings,
//! then append `slot_event` and move `slot_state` in one transaction.
//!
//! Nothing here interprets reservations, opens incidents, or calls a model.
//! Rules over this state belong to M4.
//!
//! shortcut: debounce counters and the frame dedupe set live in process
//! memory. One hub instance is the current deployment (ADR-0014), and a
//! restarted counter only costs one re-debounce, never a wrong state. Moving
//! them into the database is an M4 decision if the hub is ever scaled out.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use chrono::{DateTime, Duration, Utc};
use devicehub_common::wire::TelemetryV1;
use serde::Serialize;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

/// Consecutive consistent samples before the physical state changes.
pub const DEBOUNCE_SAMPLES: u8 = 3;
/// Frames older than this are evidence, not state.
pub const LATE_FRAME_SECONDS: i64 = 30;

/// One sensor reading for one channel.
#[derive(Debug, Clone)]
pub struct Observation {
    pub device_id: Uuid,
    pub channel: String,
    pub occupied: bool,
    pub boot_id: Uuid,
    pub seq: u32,
    pub occurred_at: DateTime<Utc>,
    pub source: &'static str,
}

impl Observation {
    pub fn new(
        device_id: Uuid,
        channel: impl Into<String>,
        occupied: bool,
        boot_id: Uuid,
        seq: u32,
        occurred_at: DateTime<Utc>,
    ) -> Self {
        Self {
            device_id,
            channel: channel.into(),
            occupied,
            boot_id,
            seq,
            occurred_at,
            source: "sensor",
        }
    }
}

/// Map the calibrated occupancy channels of one telemetry frame to sensor
/// observations.
///
/// `mappings` holds `(channel, occupied_below)` for the device, from
/// `parking.slot_sensor`. Raw IR is 0..1023; a channel with no threshold is
/// not calibrated (`[HW-TBD]`) and is skipped, so an unmeasured threshold can
/// never move a slot. Channels outside `l`/`c`/`r` have no telemetry reading.
pub fn observations_from_telemetry(
    telemetry: &TelemetryV1,
    occurred_at: DateTime<Utc>,
    mappings: &[(String, i32)],
) -> Vec<Observation> {
    let Some(line) = telemetry.line else {
        return Vec::new();
    };
    mappings
        .iter()
        .filter_map(|(channel, occupied_below)| {
            let reading = match channel.as_str() {
                "l" => Some(line.l),
                "c" => line.c,
                "r" => Some(line.r),
                _ => None,
            }?;
            Some(Observation::new(
                telemetry.device_id,
                channel.clone(),
                reading < *occupied_below,
                telemetry.boot_id,
                telemetry.seq,
                occurred_at,
            ))
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    /// The channel is not mapped to any slot.
    UnknownSensor,
    /// Same `(device, boot_id, seq)` as an earlier frame.
    DuplicateFrame,
    /// Older than the current state or past the lateness window.
    Stale,
    /// Accepted, but the slot already reads that way.
    Unchanged,
    /// Accepted, still short of `DEBOUNCE_SAMPLES`.
    Debouncing { samples: u8 },
    Transitioned {
        slot_id: Uuid,
        from: String,
        to: String,
        version: i64,
    },
}

#[derive(Default)]
struct Debounce {
    target: &'static str,
    samples: u8,
}

#[derive(Default)]
struct Memory {
    debounce: HashMap<Uuid, Debounce>,
    last_seq: HashMap<(Uuid, Uuid), i64>,
}

/// Cheap to clone: the counters are shared behind an `Arc` in the caller only
/// if it chooses to. One instance per process keeps the debounce honest.
#[derive(Default)]
pub struct Ingestor {
    memory: Mutex<Memory>,
    metrics: IngestMetrics,
}

/// Process-local ingest counters, cheap enough to update on every frame.
#[derive(Default)]
struct IngestMetrics {
    frames: AtomicU64,
    total_micros: AtomicU64,
    max_micros: AtomicU64,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct IngestSnapshot {
    pub frames: u64,
    pub avg_millis: f64,
    pub max_millis: f64,
}

impl IngestMetrics {
    fn record(&self, elapsed: std::time::Duration) {
        let micros = elapsed.as_micros() as u64;
        self.frames.fetch_add(1, Ordering::Relaxed);
        self.total_micros.fetch_add(micros, Ordering::Relaxed);
        self.max_micros.fetch_max(micros, Ordering::Relaxed);
    }

    fn snapshot(&self) -> IngestSnapshot {
        let frames = self.frames.load(Ordering::Relaxed);
        let total = self.total_micros.load(Ordering::Relaxed);
        IngestSnapshot {
            frames,
            avg_millis: if frames == 0 {
                0.0
            } else {
                total as f64 / frames as f64 / 1000.0
            },
            max_millis: self.max_micros.load(Ordering::Relaxed) as f64 / 1000.0,
        }
    }
}

impl Ingestor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Latency/count snapshot for the frames this process handled.
    pub fn metrics(&self) -> IngestSnapshot {
        self.metrics.snapshot()
    }

    /// Map a frame to a slot and apply it. Idempotent for repeated frames.
    pub async fn ingest(&self, db: &PgPool, obs: &Observation) -> Result<Outcome, sqlx::Error> {
        let started = Instant::now();
        let outcome = self.ingest_inner(db, obs).await;
        self.metrics.record(started.elapsed());
        outcome
    }

    async fn ingest_inner(&self, db: &PgPool, obs: &Observation) -> Result<Outcome, sqlx::Error> {
        if self.seen(obs) {
            return Ok(Outcome::DuplicateFrame);
        }

        let late = Utc::now() - Duration::seconds(LATE_FRAME_SECONDS);
        if obs.occurred_at < late {
            return Ok(Outcome::Stale);
        }

        // Map the channel to a slot. The slot code is carried along because the
        // incident title is built from it and this is the only query that knows
        // both halves of the mapping.
        let Some((slot_id, tenant_id, slot_code)) = sqlx::query_as::<_, (Uuid, Uuid, String)>(
            "select ss.slot_id, ss.tenant_id, s.code
             from parking.slot_sensor ss
             join parking.slot s on s.id = ss.slot_id
             where ss.device_id = $1 and ss.channel = $2",
        )
        .bind(obs.device_id)
        .bind(&obs.channel)
        .fetch_optional(db)
        .await?
        else {
            return Ok(Outcome::UnknownSensor);
        };

        let target = if obs.occupied { "OCCUPIED" } else { "FREE" };

        // Fast path, no lock: most frames are duplicates, debounced, or repeat
        // the current reading. The transaction below re-checks under
        // `for update`, so this only skips work, never correctness.
        let current = sqlx::query_as::<_, (String, Option<DateTime<Utc>>)>(
            "select physical, last_sensor_event_at from parking.slot_state where slot_id = $1",
        )
        .bind(slot_id)
        .fetch_optional(db)
        .await?;
        let (physical, last_sensor_at) = current.unwrap_or_else(|| ("UNKNOWN".to_string(), None));

        if let Some(last) = last_sensor_at {
            if obs.occurred_at <= last {
                return Ok(Outcome::Stale);
            }
        }
        if physical == target {
            self.reset(slot_id);
            return Ok(Outcome::Unchanged);
        }

        let samples = self.sample(slot_id, target);
        if samples < DEBOUNCE_SAMPLES {
            return Ok(Outcome::Debouncing { samples });
        }

        // A real transition: take the row lock and re-check before writing.
        let mut tx = crate::db::begin(db).await?;

        sqlx::query(
            "insert into parking.slot_state (slot_id, tenant_id) values ($1, $2)
             on conflict (slot_id) do nothing",
        )
        .bind(slot_id)
        .bind(tenant_id)
        .execute(&mut *tx)
        .await?;

        let (physical, version, last_sensor_at) =
            sqlx::query_as::<_, (String, i64, Option<DateTime<Utc>>)>(
                "select physical, version, last_sensor_event_at
                 from parking.slot_state where slot_id = $1 for update",
            )
            .bind(slot_id)
            .fetch_one(&mut *tx)
            .await?;

        // Re-check under the lock: a concurrent writer or a newer frame wins,
        // and this one becomes evidence only.
        if let Some(last) = last_sensor_at {
            if obs.occurred_at <= last {
                tx.rollback().await?;
                return Ok(Outcome::Stale);
            }
        }

        if physical == target {
            self.reset(slot_id);
            tx.rollback().await?;
            return Ok(Outcome::Unchanged);
        }

        let event_id = Uuid::new_v4();
        let next_version = version + 1;
        let event_type = if obs.occupied {
            "parking.slot.occupied"
        } else {
            "parking.slot.vacated"
        };

        sqlx::query(
            "insert into parking.slot_event
                (id, tenant_id, slot_id, event_type, source, occurred_at, payload)
             values ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(event_id)
        .bind(tenant_id)
        .bind(slot_id)
        .bind(event_type)
        .bind(obs.source)
        .bind(obs.occurred_at)
        .bind(json!({
            "from": physical,
            "to": target,
            "device_id": obs.device_id,
            "boot_id": obs.boot_id,
            "seq": obs.seq,
        }))
        .execute(&mut *tx)
        .await?;

        let updated = sqlx::query(
            "update parking.slot_state
             set physical = $2, version = $3, last_event_id = $4,
                 last_sensor_event_at = $5, updated_at = now()
             where slot_id = $1 and version = $6",
        )
        .bind(slot_id)
        .bind(target)
        .bind(next_version)
        .bind(event_id)
        .bind(obs.occurred_at)
        .bind(version)
        .execute(&mut *tx)
        .await?;

        if updated.rows_affected() == 0 {
            // Only reachable if the row lock were bypassed; never expected.
            tx.rollback().await?;
            return Ok(Outcome::Stale);
        }

        tx.commit().await?;
        self.reset(slot_id);

        // Rules run after the commit: a rule failure must never undo real
        // occupancy, and the worker sweep re-checks the same conditions.
        if let Err(err) = crate::incidents::on_transition(
            db,
            tenant_id,
            slot_id,
            obs.device_id,
            &slot_code,
            target,
            obs.occurred_at,
        )
        .await
        {
            tracing::warn!(%err, %slot_id, "incident rules failed after transition");
        }

        Ok(Outcome::Transitioned {
            slot_id,
            from: physical,
            to: target.to_string(),
            version: next_version,
        })
    }

    /// True when this frame was already handled. Records the highest seq seen.
    fn seen(&self, obs: &Observation) -> bool {
        let mut memory = self.memory.lock().expect("ingestor mutex");
        let key = (obs.device_id, obs.boot_id);
        let seq = i64::from(obs.seq);
        match memory.last_seq.get(&key) {
            Some(&last) if seq <= last => true,
            _ => {
                memory.last_seq.insert(key, seq);
                false
            }
        }
    }

    fn sample(&self, slot_id: Uuid, target: &'static str) -> u8 {
        let mut memory = self.memory.lock().expect("ingestor mutex");
        let entry = memory.debounce.entry(slot_id).or_default();
        if entry.target != target {
            *entry = Debounce { target, samples: 0 };
        }
        entry.samples += 1;
        entry.samples
    }

    fn reset(&self, slot_id: Uuid) {
        self.memory
            .lock()
            .expect("ingestor mutex")
            .debounce
            .remove(&slot_id);
    }
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct SlotState {
    pub slot_id: Uuid,
    pub code: String,
    pub zone: String,
    pub physical: String,
    pub logical: String,
    pub version: i64,
    pub updated_at: DateTime<Utc>,
}

/// Current physical/logical state of every slot in a lot.
pub async fn lot_states(db: &PgPool, lot_id: Uuid) -> Result<Vec<SlotState>, sqlx::Error> {
    sqlx::query_as::<_, SlotState>(
        "select s.id as slot_id, s.code, z.name as zone,
                st.physical, st.logical, st.version, st.updated_at
         from parking.slot s
         join parking.zone z on z.id = s.zone_id
         join parking.slot_state st on st.slot_id = s.id
         where z.lot_id = $1
         order by s.code",
    )
    .bind(lot_id)
    .fetch_all(db)
    .await
}
