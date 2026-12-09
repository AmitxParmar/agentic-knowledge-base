//! Parking endpoints (M2). Booking writes are the only `POST`s in the hub;
//! they are behind the same bearer token as the read API.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use uuid::Uuid;

use crate::parking::{
    self, Action, HoldOutcome, HoldRequest, ReservationFilter, TransitionOutcome,
};
use crate::parking_events;
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct AvailabilityQuery {
    pub lot_id: Uuid,
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct ReservationListQuery {
    pub user_id: Option<Uuid>,
    pub status: Option<String>,
    pub lot_id: Option<Uuid>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub limit: Option<i64>,
}

fn valid_reservation_status(status: &str) -> bool {
    matches!(
        status,
        "HELD" | "CONFIRMED" | "CHECKED_IN" | "COMPLETED" | "EXPIRED" | "CANCELLED" | "NO_SHOW"
    )
}

pub async fn list_lots(State(state): State<AppState>) -> impl IntoResponse {
    match parking::lots(&state.db).await {
        Ok(lots) => (StatusCode::OK, Json(lots)).into_response(),
        Err(err) => internal_error(err),
    }
}

pub async fn list_availability(
    State(state): State<AppState>,
    Query(query): Query<AvailabilityQuery>,
) -> impl IntoResponse {
    if query.to <= query.from {
        return bad_request("invalid_window");
    }

    match parking::availability(&state.db, query.lot_id, query.from, query.to).await {
        Ok(slots) => (StatusCode::OK, Json(slots)).into_response(),
        Err(err) => internal_error(err),
    }
}

/// Physical state of every slot in a lot (M3).
pub async fn list_lot_states(
    State(state): State<AppState>,
    Path(lot_id): Path<Uuid>,
) -> impl IntoResponse {
    match parking_events::lot_states(&state.db, lot_id).await {
        Ok(states) if states.is_empty() => not_found("lot_not_found"),
        Ok(states) => (StatusCode::OK, Json(states)).into_response(),
        Err(err) => internal_error(err),
    }
}

pub async fn get_reservation(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> impl IntoResponse {
    match parking::get(&state.db, id).await {
        Ok(Some(reservation)) => (StatusCode::OK, Json(reservation)).into_response(),
        Ok(None) => not_found("reservation_not_found"),
        Err(err) => internal_error(err),
    }
}

pub async fn list_reservations(
    State(state): State<AppState>,
    Query(query): Query<ReservationListQuery>,
) -> impl IntoResponse {
    if query
        .from
        .zip(query.to)
        .is_some_and(|(from, to)| to <= from)
    {
        return bad_request("invalid_window");
    }
    if query
        .status
        .as_deref()
        .is_some_and(|status| !valid_reservation_status(status))
    {
        return bad_request("unknown_status");
    }

    let filter = ReservationFilter {
        user_id: query.user_id,
        status: query.status.as_deref(),
        lot_id: query.lot_id,
        from: query.from,
        to: query.to,
        limit: query.limit.unwrap_or(50),
    };

    match parking::list(&state.db, &filter).await {
        Ok(reservations) => (StatusCode::OK, Json(reservations)).into_response(),
        Err(err) => internal_error(err),
    }
}

pub async fn hold(
    State(state): State<AppState>,
    Json(mut req): Json<HoldRequest>,
) -> impl IntoResponse {
    if req.ends_at <= req.starts_at || req.ends_at <= Utc::now() {
        return bad_request("invalid_window");
    }
    if req.starts_at <= Utc::now() {
        return bad_request("starts_at_in_past");
    }
    if req.idempotency_key.trim().is_empty() {
        return bad_request("missing_idempotency_key");
    }

    if let Some(plate) = req.vehicle_plate.take() {
        let plate = plate.trim();
        if plate.is_empty() {
            req.vehicle_plate = None;
        } else if plate.chars().count() > 32 {
            return bad_request("vehicle_plate_too_long");
        } else {
            req.vehicle_plate = Some(plate.to_string());
        }
    }

    match parking::hold(&state.db, &req).await {
        Ok(HoldOutcome::Created(reservation)) => {
            (StatusCode::CREATED, Json(reservation)).into_response()
        }
        Ok(HoldOutcome::Replayed(reservation)) => {
            (StatusCode::OK, Json(reservation)).into_response()
        }
        Ok(HoldOutcome::SlotTaken) => conflict("slot_taken"),
        Ok(HoldOutcome::SlotNotFound) => not_found("slot_not_found"),
        Ok(HoldOutcome::KeyReused) => conflict("idempotency_key_reused"),
        Ok(HoldOutcome::StartsInPast) => bad_request("starts_at_in_past"),
        Err(err) => internal_error(err),
    }
}

pub async fn transition(
    State(state): State<AppState>,
    Path((id, action)): Path<(Uuid, String)>,
) -> impl IntoResponse {
    let Some(action) = Action::parse(&action) else {
        return bad_request("unknown_action");
    };

    match parking::transition(&state.db, id, action).await {
        Ok(TransitionOutcome::Applied(reservation)) => {
            (StatusCode::OK, Json(reservation)).into_response()
        }
        Ok(TransitionOutcome::NotFound) => not_found("reservation_not_found"),
        Ok(TransitionOutcome::Rejected { status, reason }) => (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "error": reason, "status": status })),
        )
            .into_response(),
        Err(err) => internal_error(err),
    }
}

fn bad_request(code: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(serde_json::json!({ "error": code })),
    )
        .into_response()
}

fn conflict(code: &str) -> Response {
    (
        StatusCode::CONFLICT,
        Json(serde_json::json!({ "error": code })),
    )
        .into_response()
}

fn not_found(code: &str) -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(serde_json::json!({ "error": code })),
    )
        .into_response()
}

fn internal_error(err: sqlx::Error) -> Response {
    tracing::error!(%err, "parking query failed");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(serde_json::json!({ "error": "internal_error" })),
    )
        .into_response()
}
