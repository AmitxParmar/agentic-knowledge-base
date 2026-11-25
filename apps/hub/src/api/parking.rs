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

use crate::parking::{self, Action, HoldOutcome, HoldRequest, TransitionOutcome};
use crate::parking_events;
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct AvailabilityQuery {
    pub lot_id: Uuid,
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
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

pub async fn hold(
    State(state): State<AppState>,
    Json(req): Json<HoldRequest>,
) -> impl IntoResponse {
    if req.ends_at <= req.starts_at || req.ends_at <= Utc::now() {
        return bad_request("invalid_window");
    }
    if req.idempotency_key.trim().is_empty() {
        return bad_request("missing_idempotency_key");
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
