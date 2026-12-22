//! Incident endpoints (M4).
//!
//! Read and resolve only. Nothing here can approve a command or change device
//! state; resolution records a human decision, it does not act on the world.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use uuid::Uuid;

use crate::incidents::{self, ResolveOutcome};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    pub status: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct ResolveRequest {
    pub resolution: String,
    pub note: Option<String>,
}

/// `GET /v1/incidents?status=open&limit=50`
pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
) -> impl IntoResponse {
    match incidents::list(
        &state.db,
        query.status.as_deref(),
        query.limit.unwrap_or(50),
    )
    .await
    {
        Ok(rows) => (StatusCode::OK, Json(rows)).into_response(),
        Err(err) => internal_error(err),
    }
}

/// `GET /v1/incidents/{id}` — incident plus its append-only evidence timeline.
pub async fn detail(State(state): State<AppState>, Path(id): Path<Uuid>) -> impl IntoResponse {
    match incidents::detail(&state.db, id).await {
        Ok(Some((incident, evidence))) => (
            StatusCode::OK,
            Json(serde_json::json!({ "incident": incident, "evidence": evidence })),
        )
            .into_response(),
        Ok(None) => not_found(),
        Err(err) => internal_error(err),
    }
}

/// `POST /v1/incidents/{id}/resolve` with one of the four documented resolutions.
pub async fn resolve(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(req): Json<ResolveRequest>,
) -> impl IntoResponse {
    // Validated in Rust: the database check is the backstop, not the API.
    if !matches!(
        req.resolution.as_str(),
        "fixed" | "false_positive" | "duplicate" | "accepted_risk"
    ) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "invalid_resolution" })),
        )
            .into_response();
    }

    match incidents::resolve(&state.db, id, &req.resolution, req.note.as_deref()).await {
        Ok(ResolveOutcome::Resolved(incident)) => (StatusCode::OK, Json(incident)).into_response(),
        Ok(ResolveOutcome::NotFound) => not_found(),
        Ok(ResolveOutcome::AlreadyClosed(status)) => (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "error": "incident_not_active", "status": status })),
        )
            .into_response(),
        Err(err) => internal_error(err),
    }
}

fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(serde_json::json!({ "error": "incident_not_found" })),
    )
        .into_response()
}

fn internal_error(err: sqlx::Error) -> Response {
    tracing::error!(%err, "incident query failed");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(serde_json::json!({ "error": "internal_error" })),
    )
        .into_response()
}
