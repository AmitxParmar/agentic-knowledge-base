//! Parking incident engine (M4).
//!
//! Deterministic rules over slot state, slot events and device presence. A rule
//! is a pure decision about *whether* to open an incident; this module owns the
//! bookkeeping: dedupe, occurrence count, evidence, and explicit resolution.
//!
//! Nothing here calls a model, writes reservation state, or approves anything.
//! V1 implements the three rules the simulator can provoke on real data:
//! `PARK-003` unreserved occupancy, `PARK-005` sensor offline, `PARK-006` sensor
//! flapping. The rest of the catalog needs logical slot state or the lot count
//! sensor, neither of which exists yet (see `M4_INCIDENT_ENGINE.md`).

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

/// Transitions within the window that make a slot look broken.
pub const SENSOR_FLAPPING_EVENTS: i64 = 6;
pub const SENSOR_FLAPPING_WINDOW_SECONDS: i64 = 120;
/// Silence after which a device that feeds slots is considered offline.
pub const SENSOR_OFFLINE_MINUTES: i64 = 10;

/// Statuses that count as "active" for dedupe. Must match the partial index
/// `incident_active_dedupe` in `0005_incidents.sql`.
const ACTIVE: &str = "('open', 'investigating', 'awaiting_approval', 'mitigating')";

/// One rule's identity, default severity and the subject it keys on. Ids match
/// `04-events-and-incidents.md`. Each rule has exactly one kind of subject, so
/// the dedupe key is always `(tenant, rule, subject_id)`.
#[derive(Debug, Clone, Copy)]
pub struct Rule {
    pub id: &'static str,
    pub incident_type: &'static str,
    pub severity: &'static str,
    pub subject_type: &'static str,
}

impl Rule {
    /// `PARK-003` — a slot reads occupied with nothing booked on it.
    pub const UNRESERVED_OCCUPANCY: Rule = Rule {
        id: "PARK-003",
        incident_type: "UNRESERVED_OCCUPANCY",
        severity: "high",
        subject_type: "slot",
    };
    /// `PARK-005` — a device that feeds slots has stopped reporting.
    pub const SENSOR_OFFLINE: Rule = Rule {
        id: "PARK-005",
        incident_type: "SENSOR_OFFLINE",
        severity: "high",
        subject_type: "device",
    };
    /// `PARK-006` — a sensor keeps flipping, so its state cannot be trusted.
    pub const SENSOR_FLAPPING: Rule = Rule {
        id: "PARK-006",
        incident_type: "SENSOR_FLAPPING",
        severity: "medium",
        subject_type: "slot",
    };

    /// Human title; the subject label keeps two incidents distinguishable.
    fn title(self, subject: &str) -> String {
        let what = match self.incident_type {
            "UNRESERVED_OCCUPANCY" => "occupied without a reservation",
            "SENSOR_OFFLINE" => "sensor offline",
            _ => "sensor flapping",
        };
        format!("{subject} {what}")
    }
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Incident {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub rule_id: String,
    pub subject_type: String,
    pub subject_id: Uuid,
    pub device_id: Option<Uuid>,
    pub severity: String,
    pub status: String,
    pub title: String,
    pub detail: Value,
    pub occurrence_count: i32,
    pub opened_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub resolution: Option<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Evidence {
    pub id: i64,
    pub kind: String,
    pub payload: Value,
    pub added_by: String,
    pub at: DateTime<Utc>,
}

/// Result of a rule hit: the incident it landed on, and whether it was new.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Raised {
    pub incident_id: Uuid,
    pub created: bool,
    pub occurrences: i32,
}

const INCIDENT_COLUMNS: &str = "id, tenant_id, rule_id, subject_type, subject_id, device_id,
     severity, status, title, detail, occurrence_count, opened_at, updated_at,
     resolved_at, resolution";

/// Open an incident, or bump the one already active for this rule and subject.
///
/// The insert targets the partial unique index, so two concurrent rule hits
/// cannot produce two active incidents: one inserts, the other updates.
pub async fn open_or_touch(
    db: &PgPool,
    tenant_id: Uuid,
    rule: Rule,
    subject_id: Uuid,
    device_id: Option<Uuid>,
    subject_label: &str,
    detail: Value,
) -> Result<Raised, sqlx::Error> {
    let subject_type = rule.subject_type;
    let (incident_id, occurrences): (Uuid, i32) = sqlx::query_as(&format!(
        "insert into core.incident
            (id, tenant_id, domain, rule_id, subject_type, subject_id, device_id,
             severity, status, title, detail, occurrence_count, opened_at, updated_at)
         values ($1, $2, 'parking', $3, $4, $5, $6, $7, 'open', $8, $9, 1, now(), now())
         on conflict (tenant_id, rule_id, subject_type, subject_id) where status in {ACTIVE}
         do update set occurrence_count = core.incident.occurrence_count + 1,
                       updated_at = now(),
                       detail = excluded.detail
         returning id, occurrence_count"
    ))
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(rule.id)
    .bind(subject_type)
    .bind(subject_id)
    .bind(device_id)
    .bind(rule.severity)
    .bind(rule.title(subject_label))
    .bind(detail.clone())
    .fetch_one(db)
    .await?;

    // Evidence explains the first hit only; later hits are counted, not stored
    // again, so a flapping sensor cannot grow an unbounded evidence log.
    let created = occurrences == 1;
    if created {
        append_evidence(
            db,
            incident_id,
            tenant_id,
            "rule_hit",
            json!({
                "rule_id": rule.id,
                "type": rule.incident_type,
                "severity": rule.severity,
                "subject_type": subject_type,
                "subject_id": subject_id,
                "detail": detail,
            }),
            "rule-engine",
        )
        .await?;
    }

    Ok(Raised {
        incident_id,
        created,
        occurrences,
    })
}

/// Append one evidence row. Evidence is never updated or deleted here.
pub async fn append_evidence(
    db: &PgPool,
    incident_id: Uuid,
    tenant_id: Uuid,
    kind: &str,
    payload: Value,
    added_by: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into core.incident_evidence (incident_id, tenant_id, kind, payload, added_by)
         values ($1, $2, $3, $4, $5)",
    )
    .bind(incident_id)
    .bind(tenant_id)
    .bind(kind)
    .bind(payload)
    .bind(added_by)
    .execute(db)
    .await?;
    Ok(())
}

/// Evaluate the rules that a slot transition can trigger.
///
/// Called after the transition is committed: a rule failure must never roll
/// back real occupancy. The caller logs the error and the sweep retries.
pub async fn on_transition(
    db: &PgPool,
    tenant_id: Uuid,
    slot_id: Uuid,
    device_id: Uuid,
    slot_code: &str,
    to: &str,
    occurred_at: DateTime<Utc>,
) -> Result<Vec<Raised>, sqlx::Error> {
    let mut raised = Vec::new();

    if to == "OCCUPIED" {
        // A car is physically there. Is one expected right now?
        let expected: Option<Uuid> = sqlx::query_scalar(
            "select id from parking.reservation
             where slot_id = $1
               and status in ('CONFIRMED', 'CHECKED_IN')
               and starts_at <= now() and ends_at >= now()
             limit 1",
        )
        .bind(slot_id)
        .fetch_optional(db)
        .await?;

        if expected.is_none() {
            raised.push(
                open_or_touch(
                    db,
                    tenant_id,
                    Rule::UNRESERVED_OCCUPANCY,
                    slot_id,
                    Some(device_id),
                    slot_code,
                    json!({
                        "slot_id": slot_id,
                        "physical": "OCCUPIED",
                        "reservation_id": null,
                        "occurred_at": occurred_at,
                    }),
                )
                .await?,
            );
        }
    }

    if to == "FREE" {
        // The mismatch resolved itself; close the incident as `fixed` rather
        // than leaving a stale high-severity row open.
        let fixed = close_active(
            db,
            Rule::UNRESERVED_OCCUPANCY,
            slot_id,
            "fixed",
            "car left; slot reads free again",
        )
        .await?;
        if fixed > 0 {
            tracing::info!(%slot_id, "unreserved occupancy cleared");
        }
    }

    // Flapping: too many transitions on this slot inside the window.
    let transitions: i64 = sqlx::query_scalar(
        "select count(*) from parking.slot_event
         where slot_id = $1 and source in ('sensor', 'simulator')
           and occurred_at > now() - make_interval(secs => $2)",
    )
    .bind(slot_id)
    .bind(SENSOR_FLAPPING_WINDOW_SECONDS as i32)
    .fetch_one(db)
    .await?;

    if transitions >= SENSOR_FLAPPING_EVENTS {
        raised.push(
            open_or_touch(
                db,
                tenant_id,
                Rule::SENSOR_FLAPPING,
                slot_id,
                Some(device_id),
                slot_code,
                json!({
                    "slot_id": slot_id,
                    "transitions": transitions,
                    "threshold": SENSOR_FLAPPING_EVENTS,
                    "window_seconds": SENSOR_FLAPPING_WINDOW_SECONDS,
                }),
            )
            .await?,
        );
    }

    Ok(raised)
}

/// Resolve the active incident for one rule and subject, if any.
///
/// Only active rows are touched, so a resolved incident keeps its original
/// resolution and timestamp.
async fn close_active(
    db: &PgPool,
    rule: Rule,
    subject_id: Uuid,
    resolution: &str,
    note: &str,
) -> Result<u64, sqlx::Error> {
    let closed: Vec<(Uuid, Uuid)> = sqlx::query_as(&format!(
        "update core.incident
         set status = 'resolved', resolution = $4, resolved_at = now(), updated_at = now()
         where rule_id = $1 and subject_type = $2 and subject_id = $3
           and status in {ACTIVE}
         returning id, tenant_id"
    ))
    .bind(rule.id)
    .bind(rule.subject_type)
    .bind(subject_id)
    .bind(resolution)
    .fetch_all(db)
    .await?;

    note_closures(db, &closed, resolution, note).await?;
    Ok(closed.len() as u64)
}

/// One short note per closure, so the timeline explains the gap.
async fn note_closures(
    db: &PgPool,
    closed: &[(Uuid, Uuid)],
    resolution: &str,
    note: &str,
) -> Result<(), sqlx::Error> {
    for (id, tenant_id) in closed {
        append_evidence(
            db,
            *id,
            *tenant_id,
            "note",
            json!({ "closed_by": "rule-engine", "resolution": resolution, "note": note }),
            "rule-engine",
        )
        .await?;
    }
    Ok(())
}

/// Background check for silence and cooled-down flapping.
///
/// Runs on the worker heartbeat tick. Returns `(opened, resolved)`.
pub async fn sweep(db: &PgPool) -> Result<(u64, u64), sqlx::Error> {
    // A device counts as present if its telemetry or any of its slot events is
    // inside the window; the simulator only produces the latter.
    let silent: Vec<(Uuid, Uuid, Option<DateTime<Utc>>, String)> = sqlx::query_as(
        "select d.id, d.tenant_id, greatest(s.last_event_ts, e.last_event_at) as last_seen, d.external_id
         from core.device d
         join (select distinct device_id from parking.slot_sensor) m on m.device_id = d.id
         left join core.device_latest_state s on s.device_id = d.id
         left join lateral (
             select max(ev.occurred_at) as last_event_at
             from parking.slot_event ev
             join parking.slot_sensor ss on ss.slot_id = ev.slot_id
             where ss.device_id = d.id
               and ev.source in ('sensor', 'simulator')
         ) e on true
         where coalesce(greatest(s.last_event_ts, e.last_event_at), to_timestamp(0))
               < now() - make_interval(mins => $1)",
    )
    .bind(SENSOR_OFFLINE_MINUTES as i32)
    .fetch_all(db)
    .await?;

    let mut opened = 0u64;
    let mut silent_ids: Vec<Uuid> = Vec::with_capacity(silent.len());
    for (device_id, tenant_id, last_seen, external_id) in silent {
        silent_ids.push(device_id);
        let raised = open_or_touch(
            db,
            tenant_id,
            Rule::SENSOR_OFFLINE,
            device_id,
            Some(device_id),
            &external_id,
            json!({
                "device_id": device_id,
                "last_seen": last_seen,
                "threshold_minutes": SENSOR_OFFLINE_MINUTES,
            }),
        )
        .await?;
        if raised.created {
            opened += 1;
        }
    }

    // A device that is talking again clears its own offline incident.
    let back: Vec<(Uuid, Uuid)> = sqlx::query_as(&format!(
        "update core.incident
         set status = 'resolved', resolution = 'fixed', resolved_at = now(), updated_at = now()
         where rule_id = 'PARK-005' and status in {ACTIVE} and not (subject_id = any($1))
         returning id, tenant_id"
    ))
    .bind(&silent_ids)
    .fetch_all(db)
    .await?;
    note_closures(db, &back, "fixed", "device is reporting again").await?;

    // Flapping incidents close themselves once the slot stops churning.
    let cooled: Vec<(Uuid, Uuid)> = sqlx::query_as(&format!(
        "update core.incident i
         set status = 'resolved', resolution = 'fixed', resolved_at = now(), updated_at = now()
         where i.rule_id = 'PARK-006' and i.status in {ACTIVE}
           and (select count(*) from parking.slot_event e
                where e.slot_id = i.subject_id
                  and e.source in ('sensor', 'simulator')
                  and e.occurred_at > now() - make_interval(secs => $1)) < $2
         returning i.id, i.tenant_id"
    ))
    .bind(SENSOR_FLAPPING_WINDOW_SECONDS as i32)
    .bind(SENSOR_FLAPPING_EVENTS)
    .fetch_all(db)
    .await?;
    note_closures(db, &cooled, "fixed", "transitions back below threshold").await?;

    Ok((opened, back.len() as u64 + cooled.len() as u64))
}

/// Incidents for the dashboard, newest first.
pub async fn list(
    db: &PgPool,
    status: Option<&str>,
    limit: i64,
) -> Result<Vec<Incident>, sqlx::Error> {
    sqlx::query_as::<_, Incident>(&format!(
        "select {INCIDENT_COLUMNS} from core.incident
         where ($1::text is null or status = $1)
         order by opened_at desc
         limit $2"
    ))
    .bind(status)
    .bind(limit.clamp(1, 200))
    .fetch_all(db)
    .await
}

/// One incident with its evidence timeline.
pub async fn detail(
    db: &PgPool,
    id: Uuid,
) -> Result<Option<(Incident, Vec<Evidence>)>, sqlx::Error> {
    let Some(incident) = sqlx::query_as::<_, Incident>(&format!(
        "select {INCIDENT_COLUMNS} from core.incident where id = $1"
    ))
    .bind(id)
    .fetch_optional(db)
    .await?
    else {
        return Ok(None);
    };

    let evidence = sqlx::query_as::<_, Evidence>(
        "select id, kind, payload, added_by, at from core.incident_evidence
         where incident_id = $1 order by at, id",
    )
    .bind(id)
    .fetch_all(db)
    .await?;

    Ok(Some((incident, evidence)))
}

/// Resolution outcome for the API: an operator always closes explicitly.
pub enum ResolveOutcome {
    Resolved(Box<Incident>),
    NotFound,
    AlreadyClosed(String),
}

/// Operator resolution. Requires one of the four documented resolutions.
pub async fn resolve(
    db: &PgPool,
    id: Uuid,
    resolution: &str,
    note: Option<&str>,
) -> Result<ResolveOutcome, sqlx::Error> {
    let Some(current) = sqlx::query_as::<_, Incident>(&format!(
        "select {INCIDENT_COLUMNS} from core.incident where id = $1"
    ))
    .bind(id)
    .fetch_optional(db)
    .await?
    else {
        return Ok(ResolveOutcome::NotFound);
    };

    if !matches!(
        current.status.as_str(),
        "open" | "investigating" | "awaiting_approval" | "mitigating"
    ) {
        return Ok(ResolveOutcome::AlreadyClosed(current.status));
    }

    let incident = sqlx::query_as::<_, Incident>(&format!(
        "update core.incident
         set status = 'resolved', resolution = $2, resolved_at = now(), updated_at = now()
         where id = $1 and status in {ACTIVE}
         returning {INCIDENT_COLUMNS}"
    ))
    .bind(id)
    .bind(resolution)
    .fetch_optional(db)
    .await?;

    let Some(incident) = incident else {
        // Lost a race with the sweep or another operator.
        return Ok(ResolveOutcome::AlreadyClosed("resolved".to_string()));
    };

    append_evidence(
        db,
        id,
        incident.tenant_id,
        "note",
        json!({ "closed_by": "operator", "resolution": resolution, "note": note }),
        "operator",
    )
    .await?;

    Ok(ResolveOutcome::Resolved(Box::new(incident)))
}
