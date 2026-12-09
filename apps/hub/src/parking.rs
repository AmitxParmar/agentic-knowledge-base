//! Parking booking engine (M2, extended by P1): hold → confirm → check-in → check-out.
//!
//! "No double booking" is enforced by the exclusion constraint in
//! `0003_parking.sql`. This module only maps its violations to outcomes, so a
//! race between two requests is resolved by PostgreSQL, not by a check in Rust.
//!
//! P1 adds reservation reads and keeps the reservation write, the coarse
//! `slot_state.logical` projection and the local reservation event in one
//! transaction. `slot_state.version` remains the sensor compare-and-set token.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::outbox;

/// How long a driver has to confirm a hold.
pub const HOLD_TTL_MINUTES: i64 = 10;
/// Arrival is accepted from this many minutes before `starts_at` …
pub const CHECK_IN_WINDOW_MINUTES: i64 = 15;
/// … and a confirmation still untouched this long after `starts_at` is a no-show.
pub const NO_SHOW_GRACE_MINUTES: i64 = 15;
/// Hard cap for the prototype reservation list.
pub const LIST_LIMIT_MAX: i64 = 200;

const RESERVATION_COLUMNS: &str =
    "id, slot_id, user_id, vehicle_plate, status, starts_at, ends_at, \
     hold_expires_at, checked_in_at, checked_out_at, created_at, updated_at";

const RESERVATION_VIEW_COLUMNS: &str = "r.id, r.slot_id, s.code as slot_code, z.name as zone, \
     l.id as lot_id, l.name as lot_name, r.user_id, r.vehicle_plate, r.status, r.starts_at, \
     r.ends_at, r.hold_expires_at, r.checked_in_at, r.checked_out_at, r.created_at, r.updated_at";

#[derive(Debug, Deserialize)]
pub struct HoldRequest {
    pub slot_id: Uuid,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub idempotency_key: String,
    pub user_id: Option<Uuid>,
    #[serde(default)]
    pub vehicle_plate: Option<String>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct Reservation {
    pub id: Uuid,
    pub slot_id: Uuid,
    pub user_id: Option<Uuid>,
    pub vehicle_plate: Option<String>,
    pub status: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub hold_expires_at: Option<DateTime<Utc>>,
    pub checked_in_at: Option<DateTime<Utc>>,
    pub checked_out_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Read model for the prototype reservation screen. Existing create/transition
/// responses stay on `Reservation`; this only adds the join fields needed to
/// display a reservation without a second lookup.
#[derive(Debug, Serialize, FromRow)]
pub struct ReservationView {
    pub id: Uuid,
    pub slot_id: Uuid,
    pub slot_code: String,
    pub zone: String,
    pub lot_id: Uuid,
    pub lot_name: String,
    pub user_id: Option<Uuid>,
    pub vehicle_plate: Option<String>,
    pub status: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub hold_expires_at: Option<DateTime<Utc>>,
    pub checked_in_at: Option<DateTime<Utc>>,
    pub checked_out_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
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

    fn event_type(self) -> &'static str {
        match self {
            Self::Confirm => "parking.reservation.confirmed",
            Self::Cancel => "parking.reservation.cancelled",
            Self::CheckIn => "parking.reservation.checked_in",
            Self::CheckOut => "parking.reservation.checked_out",
        }
    }

    fn reason(self) -> Option<&'static str> {
        match self {
            Self::Cancel => Some("cancelled_by_request"),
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
    StartsInPast,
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

#[derive(Debug)]
pub struct ReservationFilter<'a> {
    pub user_id: Option<Uuid>,
    pub status: Option<&'a str>,
    pub lot_id: Option<Uuid>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub limit: i64,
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
        && existing.user_id == req.user_id
        && existing.vehicle_plate.as_deref() == req.vehicle_plate.as_deref()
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

    // A replay of a previously valid hold is handled above; a new booking is
    // never allowed to start in the past.
    if req.starts_at <= Utc::now() {
        return Ok(HoldOutcome::StartsInPast);
    }

    let sql = format!(
        "insert into parking.reservation
             (id, tenant_id, slot_id, user_id, vehicle_plate, status, starts_at, ends_at,
              hold_expires_at, idempotency_key)
         values ($1, $2, $3, $4, $5, 'HELD', $6, $7,
                 now() + make_interval(mins => $8), $9)
         returning {RESERVATION_COLUMNS}"
    );

    let mut tx = crate::db::begin(db).await?;
    let attempt = sqlx::query_as::<_, Reservation>(&sql)
        .bind(Uuid::new_v4())
        .bind(tenant)
        .bind(req.slot_id)
        .bind(req.user_id)
        .bind(&req.vehicle_plate)
        .bind(req.starts_at)
        .bind(req.ends_at)
        .bind(HOLD_TTL_MINUTES as i32)
        .bind(&req.idempotency_key)
        .fetch_one(&mut *tx)
        .await;

    match attempt {
        Ok(reservation) => {
            project_reservation(&mut tx, &reservation, "parking.reservation.held", None).await?;
            tx.commit().await?;
            Ok(HoldOutcome::Created(reservation))
        }
        Err(sqlx::Error::Database(err)) if err.code().as_deref() == Some("23P01") => {
            tx.rollback().await?;
            Ok(HoldOutcome::SlotTaken)
        }
        Err(sqlx::Error::Database(err)) if err.code().as_deref() == Some("23503") => {
            tx.rollback().await?;
            Ok(HoldOutcome::SlotNotFound)
        }
        // Lost the race against an identical concurrent request.
        Err(sqlx::Error::Database(err)) if err.code().as_deref() == Some("23505") => {
            tx.rollback().await?;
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
             set status = 'CONFIRMED', hold_expires_at = null, updated_at = now()
             where id = $1 and status = 'HELD' and hold_expires_at > now()
             returning {RESERVATION_COLUMNS}"
        ),
        Action::Cancel => format!(
            "update parking.reservation
             set status = 'CANCELLED', updated_at = now()
             where id = $1 and status in ('HELD', 'CONFIRMED')
             returning {RESERVATION_COLUMNS}"
        ),
        Action::CheckIn => format!(
            "update parking.reservation
             set status = 'CHECKED_IN', checked_in_at = now(), updated_at = now()
             where id = $1 and status = 'CONFIRMED'
               and now() >= starts_at - make_interval(mins => $2)
               and now() < ends_at
             returning {RESERVATION_COLUMNS}"
        ),
        Action::CheckOut => format!(
            "update parking.reservation
             set status = 'COMPLETED', checked_out_at = now(), updated_at = now()
             where id = $1 and status = 'CHECKED_IN'
             returning {RESERVATION_COLUMNS}"
        ),
    };

    let mut tx = crate::db::begin(db).await?;
    let mut query = sqlx::query_as::<_, Reservation>(&sql).bind(id);
    if matches!(action, Action::CheckIn) {
        query = query.bind(CHECK_IN_WINDOW_MINUTES as i32);
    }

    if let Some(reservation) = query.fetch_optional(&mut *tx).await? {
        project_reservation(&mut tx, &reservation, action.event_type(), action.reason()).await?;
        tx.commit().await?;
        return Ok(TransitionOutcome::Applied(reservation));
    }

    let status =
        sqlx::query_scalar::<_, String>("select status from parking.reservation where id = $1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    tx.rollback().await?;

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

/// Approved `ADJUST_RESERVATION` cancellation, inside the action executor's
/// transaction. Keeps the logical projection and event on the same path as the
/// public transition route.
pub async fn cancel_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    tenant: Uuid,
    id: Uuid,
) -> Result<Option<Reservation>, sqlx::Error> {
    let reservation = sqlx::query_as::<_, Reservation>(&format!(
        "update parking.reservation
         set status = 'CANCELLED', updated_at = now()
         where id = $1 and tenant_id = $2
           and status in ('HELD', 'CONFIRMED', 'CHECKED_IN')
         returning {RESERVATION_COLUMNS}"
    ))
    .bind(id)
    .bind(tenant)
    .fetch_optional(&mut **tx)
    .await?;

    if let Some(reservation) = &reservation {
        project_reservation(
            tx,
            reservation,
            "parking.reservation.cancelled",
            Some("cancelled_by_action"),
        )
        .await?;
    }
    Ok(reservation)
}

/// Recompute the logical projection after an operator changes `slot.lifecycle`.
pub async fn refresh_slot_logical_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    slot_id: Uuid,
) -> Result<(), sqlx::Error> {
    let Some(tenant) =
        sqlx::query_scalar::<_, Uuid>("select tenant_id from parking.slot where id = $1")
            .bind(slot_id)
            .fetch_optional(&mut **tx)
            .await?
    else {
        return Ok(());
    };

    let projection = projected_logical(tx, slot_id).await?;
    write_logical_projection(
        tx,
        slot_id,
        tenant,
        &projection.logical,
        projection.reservation_id,
        None,
    )
    .await
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LogicalProjection {
    logical: String,
    reservation_id: Option<Uuid>,
}

/// Coarse current projection, not a time-window availability answer.
///
/// `CHECKED_IN` wins over `CONFIRMED`, which wins over `HELD`. A slot's
/// lifecycle wins over all reservations.
async fn projected_logical(
    tx: &mut Transaction<'_, Postgres>,
    slot_id: Uuid,
) -> Result<LogicalProjection, sqlx::Error> {
    let lifecycle =
        sqlx::query_scalar::<_, String>("select lifecycle from parking.slot where id = $1")
            .bind(slot_id)
            .fetch_optional(&mut **tx)
            .await?;

    match lifecycle.as_deref() {
        Some("blocked") => {
            return Ok(LogicalProjection {
                logical: "BLOCKED".to_string(),
                reservation_id: None,
            });
        }
        Some("maintenance") => {
            return Ok(LogicalProjection {
                logical: "MAINTENANCE".to_string(),
                reservation_id: None,
            });
        }
        _ => {}
    }

    let active = sqlx::query_as::<_, (Uuid, String)>(
        "select id,
                case status
                    when 'CHECKED_IN' then 'OCCUPIED_LOGICAL'
                    when 'CONFIRMED' then 'CONFIRMED'
                    else 'HELD'
                end as logical
         from parking.reservation
         where slot_id = $1
           and status in ('HELD', 'CONFIRMED', 'CHECKED_IN')
           and ends_at > now()
           and (status <> 'HELD' or hold_expires_at > now())
         order by case status
                      when 'CHECKED_IN' then 0
                      when 'CONFIRMED' then 1
                      else 2
                  end,
                  starts_at
         limit 1",
    )
    .bind(slot_id)
    .fetch_optional(&mut **tx)
    .await?;

    Ok(match active {
        Some((id, logical)) => LogicalProjection {
            logical,
            reservation_id: Some(id),
        },
        None => LogicalProjection {
            logical: "AVAILABLE".to_string(),
            reservation_id: None,
        },
    })
}

async fn write_logical_projection(
    tx: &mut Transaction<'_, Postgres>,
    slot_id: Uuid,
    tenant: Uuid,
    logical: &str,
    reservation_id: Option<Uuid>,
    event_id: Option<Uuid>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into parking.slot_state
             (slot_id, tenant_id, logical, reservation_id, last_event_id)
         values ($1, $2, $3, $4, $5)
         on conflict (slot_id) do update
         set logical = excluded.logical,
             reservation_id = excluded.reservation_id,
             last_event_id = coalesce(excluded.last_event_id, parking.slot_state.last_event_id),
             updated_at = now()",
    )
    .bind(slot_id)
    .bind(tenant)
    .bind(logical)
    .bind(reservation_id)
    .bind(event_id)
    .execute(&mut **tx)
    .await?;

    // `version` deliberately stays untouched: it belongs to the physical
    // sensor compare-and-set, not to reservation projection.
    Ok(())
}

fn reservation_event_payload(
    reservation: &Reservation,
    logical: &str,
    reason: Option<&str>,
) -> serde_json::Value {
    json!({
        "reservation_id": reservation.id,
        "slot_id": reservation.slot_id,
        "status": reservation.status,
        "logical": logical,
        "time_range": {
            "starts_at": reservation.starts_at,
            "ends_at": reservation.ends_at,
        },
        "starts_at": reservation.starts_at,
        "ends_at": reservation.ends_at,
        "hold_expires_at": reservation.hold_expires_at,
        "checked_in_at": reservation.checked_in_at,
        "checked_out_at": reservation.checked_out_at,
        "vehicle_plate": reservation.vehicle_plate,
        "reason": reason,
    })
}

/// Append the local parking event and the domain event, then move the logical
/// projection, all in the reservation's transaction.
async fn project_reservation(
    tx: &mut Transaction<'_, Postgres>,
    reservation: &Reservation,
    event_type: &str,
    reason: Option<&str>,
) -> Result<(), sqlx::Error> {
    let tenant = sqlx::query_scalar::<_, Uuid>("select tenant_id from parking.slot where id = $1")
        .bind(reservation.slot_id)
        .fetch_one(&mut **tx)
        .await?;

    let projection = projected_logical(tx, reservation.slot_id).await?;
    let payload = reservation_event_payload(reservation, &projection.logical, reason);
    let event_id = Uuid::new_v4();

    sqlx::query(
        "insert into parking.slot_event
             (id, tenant_id, slot_id, event_type, source, occurred_at,
              correlation_id, causation_id, payload)
         values ($1, $2, $3, $4, 'reservation', now(), $5, $5, $6)",
    )
    .bind(event_id)
    .bind(tenant)
    .bind(reservation.slot_id)
    .bind(event_type)
    .bind(reservation.id)
    .bind(&payload)
    .execute(&mut **tx)
    .await?;

    outbox::append(
        tx,
        outbox::NewEvent {
            event_type,
            tenant_id: tenant,
            producer: "hub-booking",
            occurred_at: Utc::now(),
            correlation_id: Some(reservation.id),
            causation_id: Some(event_id),
            subject_type: "reservation",
            subject_id: reservation.id,
            payload,
        },
    )
    .await?;

    write_logical_projection(
        tx,
        reservation.slot_id,
        tenant,
        &projection.logical,
        projection.reservation_id,
        Some(event_id),
    )
    .await
}

/// Worker sweep: expire stale holds and mark missed arrivals. Returns
/// `(holds_expired, no_shows)`.
pub async fn expire(db: &PgPool) -> Result<(u64, u64), sqlx::Error> {
    let mut tx = crate::db::begin(db).await?;

    let expired = sqlx::query_as::<_, Reservation>(&format!(
        "update parking.reservation
         set status = 'EXPIRED', updated_at = now()
         where status = 'HELD' and hold_expires_at <= now()
         returning {RESERVATION_COLUMNS}"
    ))
    .fetch_all(&mut *tx)
    .await?;

    for reservation in &expired {
        project_reservation(
            &mut tx,
            reservation,
            "parking.reservation.expired",
            Some("hold_expired"),
        )
        .await?;
    }

    let no_shows = sqlx::query_as::<_, Reservation>(&format!(
        "update parking.reservation
         set status = 'NO_SHOW', updated_at = now()
         where status = 'CONFIRMED'
           and now() > starts_at + make_interval(mins => $1)
         returning {RESERVATION_COLUMNS}"
    ))
    .bind(NO_SHOW_GRACE_MINUTES as i32)
    .fetch_all(&mut *tx)
    .await?;

    for reservation in &no_shows {
        project_reservation(
            &mut tx,
            reservation,
            "parking.reservation.no_show",
            Some("no_show_grace_elapsed"),
        )
        .await?;
    }

    tx.commit().await?;
    Ok((expired.len() as u64, no_shows.len() as u64))
}

pub async fn get(db: &PgPool, id: Uuid) -> Result<Option<ReservationView>, sqlx::Error> {
    sqlx::query_as::<_, ReservationView>(&format!(
        "select {RESERVATION_VIEW_COLUMNS}
         from parking.reservation r
         join parking.slot s on s.id = r.slot_id
         join parking.zone z on z.id = s.zone_id
         join parking.lot l on l.id = z.lot_id
         where r.id = $1"
    ))
    .bind(id)
    .fetch_optional(db)
    .await
}

pub async fn list(
    db: &PgPool,
    filter: &ReservationFilter<'_>,
) -> Result<Vec<ReservationView>, sqlx::Error> {
    let limit = filter.limit.clamp(1, LIST_LIMIT_MAX);
    sqlx::query_as::<_, ReservationView>(&format!(
        "select {RESERVATION_VIEW_COLUMNS}
         from parking.reservation r
         join parking.slot s on s.id = r.slot_id
         join parking.zone z on z.id = s.zone_id
         join parking.lot l on l.id = z.lot_id
         where ($1::uuid is null or r.user_id = $1)
           and ($2::text is null or r.status = $2)
           and ($3::uuid is null or z.lot_id = $3)
           and ($4::timestamptz is null or r.ends_at > $4)
           and ($5::timestamptz is null or r.starts_at < $5)
         order by r.starts_at desc, r.created_at desc
         limit $6"
    ))
    .bind(filter.user_id)
    .bind(filter.status)
    .bind(filter.lot_id)
    .bind(filter.from)
    .bind(filter.to)
    .bind(limit)
    .fetch_all(db)
    .await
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
