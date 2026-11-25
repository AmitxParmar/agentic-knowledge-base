//! Parking booking engine (M2): hold → confirm → check-in → check-out.
//!
//! "No double booking" is enforced by the exclusion constraint in
//! `0003_parking.sql`. This module only maps its violations to outcomes, so a
//! race between two requests is resolved by PostgreSQL, not by a check in Rust.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

/// How long a driver has to confirm a hold.
pub const HOLD_TTL_MINUTES: i64 = 10;
/// Arrival is accepted from this many minutes before `starts_at` …
pub const CHECK_IN_WINDOW_MINUTES: i64 = 15;
/// … and a confirmation still untouched this long after `starts_at` is a no-show.
pub const NO_SHOW_GRACE_MINUTES: i64 = 15;

const RESERVATION_COLUMNS: &str = "id, slot_id, user_id, status, starts_at, ends_at, \
     hold_expires_at, checked_in_at, checked_out_at, created_at";

#[derive(Debug, Deserialize)]
pub struct HoldRequest {
    pub slot_id: Uuid,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub idempotency_key: String,
    pub user_id: Option<Uuid>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct Reservation {
    pub id: Uuid,
    pub slot_id: Uuid,
    pub user_id: Option<Uuid>,
    pub status: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub hold_expires_at: Option<DateTime<Utc>>,
    pub checked_in_at: Option<DateTime<Utc>>,
    pub checked_out_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct SlotAvailability {
    pub slot_id: Uuid,
    pub code: String,
    pub zone: String,
    pub kind: String,
    pub lifecycle: String,
    pub available: bool,
}

#[derive(Debug, Serialize, FromRow)]
pub struct LotSummary {
    pub id: Uuid,
    pub name: String,
    pub status: String,
    pub slots: i64,
}

#[derive(Debug, Clone, Copy)]
pub enum Action {
    Confirm,
    Cancel,
    CheckIn,
    CheckOut,
}

impl Action {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "confirm" => Some(Self::Confirm),
            "cancel" => Some(Self::Cancel),
            "check-in" => Some(Self::CheckIn),
            "check-out" => Some(Self::CheckOut),
            _ => None,
        }
    }
}

pub enum HoldOutcome {
    Created(Reservation),
    /// Same `idempotency_key` as an earlier request: return the first result.
    Replayed(Reservation),
    SlotTaken,
    SlotNotFound,
    KeyReused,
}

pub enum TransitionOutcome {
    Applied(Reservation),
    NotFound,
    /// The row exists but the current status forbids this transition.
    Rejected {
        status: String,
        reason: &'static str,
    },
}

/// Single tenant until auth lands; the columns are already tenant-scoped.
async fn tenant_id(db: &PgPool) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar("select id from core.tenant order by created_at limit 1")
        .fetch_one(db)
        .await
}

/// Same key as an earlier request: replay it, or reject it if the request body
/// changed.
fn replay(existing: Reservation, req: &HoldRequest) -> HoldOutcome {
    // Compared in microseconds: Postgres drops the nanoseconds chrono carries,
    // so a round-tripped timestamp would never equal the request's.
    let same_request = existing.slot_id == req.slot_id
        && existing.starts_at.timestamp_micros() == req.starts_at.timestamp_micros()
        && existing.ends_at.timestamp_micros() == req.ends_at.timestamp_micros();
    if same_request {
        HoldOutcome::Replayed(existing)
    } else {
        HoldOutcome::KeyReused
    }
}

async fn by_key(db: &PgPool, tenant: Uuid, key: &str) -> Result<Option<Reservation>, sqlx::Error> {
    sqlx::query_as::<_, Reservation>(&format!(
        "select {RESERVATION_COLUMNS} from parking.reservation
         where tenant_id = $1 and idempotency_key = $2"
    ))
    .bind(tenant)
    .bind(key)
    .fetch_optional(db)
    .await
}

pub async fn hold(db: &PgPool, req: &HoldRequest) -> Result<HoldOutcome, sqlx::Error> {
    let tenant = tenant_id(db).await?;

    // Checked up front because both the idempotency index and the overlap
    // constraint can fire on a retry; the error order is not dependable.
    if let Some(existing) = by_key(db, tenant, &req.idempotency_key).await? {
        return Ok(replay(existing, req));
    }

    let sql = format!(
        "insert into parking.reservation
             (id, tenant_id, slot_id, user_id, status, starts_at, ends_at,
              hold_expires_at, idempotency_key)
         values ($1, $2, $3, $4, 'HELD', $5, $6,
                 now() + make_interval(mins => $7), $8)
         returning {RESERVATION_COLUMNS}"
    );

    let attempt = sqlx::query_as::<_, Reservation>(&sql)
        .bind(Uuid::new_v4())
        .bind(tenant)
        .bind(req.slot_id)
        .bind(req.user_id)
        .bind(req.starts_at)
        .bind(req.ends_at)
        .bind(HOLD_TTL_MINUTES as i32)
        .bind(&req.idempotency_key)
        .fetch_one(db)
        .await;

    match attempt {
        Ok(reservation) => Ok(HoldOutcome::Created(reservation)),
        Err(sqlx::Error::Database(err)) if err.code().as_deref() == Some("23P01") => {
            Ok(HoldOutcome::SlotTaken)
        }
        Err(sqlx::Error::Database(err)) if err.code().as_deref() == Some("23503") => {
            Ok(HoldOutcome::SlotNotFound)
        }
        // Lost the race against an identical concurrent request.
        Err(sqlx::Error::Database(err)) if err.code().as_deref() == Some("23505") => {
            match by_key(db, tenant, &req.idempotency_key).await? {
                Some(existing) => Ok(replay(existing, req)),
                None => Err(sqlx::Error::Database(err)),
            }
        }
        Err(err) => Err(err),
    }
}

pub async fn transition(
    db: &PgPool,
    id: Uuid,
    action: Action,
) -> Result<TransitionOutcome, sqlx::Error> {
    let sql = match action {
        Action::Confirm => format!(
            "update parking.reservation
             set status = 'CONFIRMED', hold_expires_at = null
             where id = $1 and status = 'HELD' and hold_expires_at > now()
             returning {RESERVATION_COLUMNS}"
        ),
        Action::Cancel => format!(
            "update parking.reservation set status = 'CANCELLED'
             where id = $1 and status in ('HELD', 'CONFIRMED')
             returning {RESERVATION_COLUMNS}"
        ),
        Action::CheckIn => format!(
            "update parking.reservation
             set status = 'CHECKED_IN', checked_in_at = now()
             where id = $1 and status = 'CONFIRMED'
               and now() >= starts_at - make_interval(mins => $2)
               and now() < ends_at
             returning {RESERVATION_COLUMNS}"
        ),
        Action::CheckOut => format!(
            "update parking.reservation
             set status = 'COMPLETED', checked_out_at = now()
             where id = $1 and status = 'CHECKED_IN'
             returning {RESERVATION_COLUMNS}"
        ),
    };

    let mut query = sqlx::query_as::<_, Reservation>(&sql).bind(id);
    if matches!(action, Action::CheckIn) {
        query = query.bind(CHECK_IN_WINDOW_MINUTES as i32);
    }

    if let Some(reservation) = query.fetch_optional(db).await? {
        return Ok(TransitionOutcome::Applied(reservation));
    }

    let status =
        sqlx::query_scalar::<_, String>("select status from parking.reservation where id = $1")
            .bind(id)
            .fetch_optional(db)
            .await?;

    Ok(match status {
        None => TransitionOutcome::NotFound,
        Some(status) => {
            let reason = match action {
                Action::Confirm if status == "HELD" => "hold_expired",
                _ => "invalid_transition",
            };
            TransitionOutcome::Rejected { status, reason }
        }
    })
}

/// Worker sweep: expire stale holds and mark missed arrivals. Returns
/// `(holds_expired, no_shows)`.
pub async fn expire(db: &PgPool) -> Result<(u64, u64), sqlx::Error> {
    let expired = sqlx::query(
        "update parking.reservation set status = 'EXPIRED'
         where status = 'HELD' and hold_expires_at <= now()",
    )
    .execute(db)
    .await?
    .rows_affected();

    let no_shows = sqlx::query(
        "update parking.reservation set status = 'NO_SHOW'
         where status = 'CONFIRMED'
           and now() > starts_at + make_interval(mins => $1)",
    )
    .bind(NO_SHOW_GRACE_MINUTES as i32)
    .execute(db)
    .await?
    .rows_affected();

    Ok((expired, no_shows))
}

pub async fn availability(
    db: &PgPool,
    lot_id: Uuid,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<Vec<SlotAvailability>, sqlx::Error> {
    sqlx::query_as::<_, SlotAvailability>(
        r#"
        select s.id as slot_id, s.code, z.name as zone, s.kind, s.lifecycle,
               s.lifecycle = 'active' and not exists (
                   select 1 from parking.reservation r
                   where r.slot_id = s.id
                     and r.status in ('HELD', 'CONFIRMED', 'CHECKED_IN')
                     and tstzrange(r.starts_at, r.ends_at, '[)')
                         && tstzrange($2, $3, '[)')
               ) as available
        from parking.slot s
        join parking.zone z on z.id = s.zone_id
        where z.lot_id = $1
        order by z.name, s.code
        "#,
    )
    .bind(lot_id)
    .bind(from)
    .bind(to)
    .fetch_all(db)
    .await
}

pub async fn lots(db: &PgPool) -> Result<Vec<LotSummary>, sqlx::Error> {
    sqlx::query_as::<_, LotSummary>(
        r#"
        select l.id, l.name, l.status,
               (select count(*) from parking.slot s
                join parking.zone z on z.id = s.zone_id
                where z.lot_id = l.id) as slots
        from parking.lot l
        order by l.name
        "#,
    )
    .fetch_all(db)
    .await
}
