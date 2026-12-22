//! Action endpoints (M7).
//!
//! The role on the presented token decides what is reachable: an agent token can
//! create and read, an operator/admin token can decide. `POST /decision` is the
//! only route that can lead to execution, and it refuses anything but a human
//! role, so no agent call path exists that changes parking state (ADR-0005).

use std::sync::Arc;

use axum::{
    extract::{Extension, Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use uuid::Uuid;

use crate::actions::{
    self, ActionError, Actor, CancelOutcome, CreateOutcome, CreateRequest, DecideOutcome,
    ExecuteOutcome,
};
use crate::api::auth::{Principal, Role};
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    pub status: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct DecisionRequest {
    pub decision: String,
    pub note: Option<String>,
    /// Hash of the report/evidence the approver reviewed, recorded verbatim.
    pub evidence_hash: Option<String>,
}

fn actor_of(principal: &Principal) -> Actor<'_> {
    Actor {
        kind: principal.role.as_str(),
        id: &principal.id,
    }
}

fn error(err: ActionError) -> Response {
    let status = match err {
        ActionError::NotFound => StatusCode::NOT_FOUND,
        ActionError::NotAllowed => StatusCode::FORBIDDEN,
        ActionError::AlreadyDecided | ActionError::KeyReused => StatusCode::CONFLICT,
        ActionError::Db(ref inner) => {
            tracing::error!(error = %inner, "action store failure");
            StatusCode::INTERNAL_SERVER_ERROR
        }
        _ => StatusCode::BAD_REQUEST,
    };
    (status, Json(serde_json::json!({ "error": err.code() }))).into_response()
}

/// `POST /v1/agent/actions` — create a request. Always `pending_approval`.
pub async fn create(
    State(state): State<AppState>,
    Extension(principal): Extension<Arc<Principal>>,
    Json(req): Json<CreateRequest>,
) -> Response {
    match actions::create(&state.db, actor_of(&principal), &req).await {
        Ok(CreateOutcome::Created(action)) => (StatusCode::CREATED, Json(action)).into_response(),
        // A replay is not a new action, so it is not a 201.
        Ok(CreateOutcome::Replayed(action)) => (StatusCode::OK, Json(action)).into_response(),
        Err(err) => error(err),
    }
}

/// `GET /v1/actions/{id}` — status plus the decision rows.
pub async fn detail(State(state): State<AppState>, Path(id): Path<Uuid>) -> Response {
    let action = match actions::get(&state.db, id).await {
        Ok(Some(action)) => action,
        Ok(None) => {
            return (StatusCode::NOT_FOUND, Json(ActionError::NotFound.code())).into_response()
        }
        Err(err) => return error(ActionError::Db(err)),
    };
    let approvals = match actions::approvals(&state.db, id).await {
        Ok(rows) => rows,
        Err(err) => return error(ActionError::Db(err)),
    };
    (
        StatusCode::OK,
        Json(serde_json::json!({ "action": action, "approvals": approvals })),
    )
        .into_response()
}

/// `GET /v1/actions?status=pending_approval&limit=50` — the operator queue.
pub async fn list(State(state): State<AppState>, Query(query): Query<ListQuery>) -> Response {
    match actions::list(
        &state.db,
        query.status.as_deref(),
        query.limit.unwrap_or(50),
    )
    .await
    {
        Ok(rows) => (StatusCode::OK, Json(rows)).into_response(),
        Err(err) => error(ActionError::Db(err)),
    }
}

/// `POST /v1/actions/{id}/decision` — approve or reject, then execute if approved.
pub async fn decision(
    State(state): State<AppState>,
    Extension(principal): Extension<Arc<Principal>>,
    Path(id): Path<Uuid>,
    Json(req): Json<DecisionRequest>,
) -> Response {
    // Belt and braces: the role check is here as well as in the token layer.
    if !principal.role.can_approve() {
        return error(ActionError::NotAllowed);
    }

    let approve = match req.decision.as_str() {
        "approved" | "approve" => true,
        "rejected" | "reject" => false,
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": "invalid_decision" })),
            )
                .into_response()
        }
    };

    let decided = actions::decide(
        &state.db,
        principal.role.as_str(),
        actor_of(&principal),
        id,
        approve,
        req.note.as_deref(),
        req.evidence_hash.as_deref(),
    )
    .await;

    // The response carries the final action row, so a caller never has to poll
    // to learn whether the approved change actually landed.
    match decided {
        Ok(DecideOutcome::Approved { outcome, .. }) => {
            let (status, action) = match *outcome {
                ExecuteOutcome::Completed(row) => ("completed", row),
                ExecuteOutcome::Failed(row) => ("failed", row),
                ExecuteOutcome::Expired(row) => ("expired", row),
            };
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "decision": "approved",
                    "status": status,
                    "action": action,
                })),
            )
                .into_response()
        }
        Ok(DecideOutcome::Rejected(action)) => (
            StatusCode::OK,
            Json(serde_json::json!({ "decision": "rejected", "status": "rejected", "action": action })),
        )
            .into_response(),
        Ok(DecideOutcome::Expired(action)) => (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "error": "action_expired", "action": action })),
        )
            .into_response(),
        Err(err) => error(err),
    }
}

/// `POST /v1/actions/{id}/cancel` — withdraw a request that has not run.
pub async fn cancel(
    State(state): State<AppState>,
    Extension(principal): Extension<Arc<Principal>>,
    Path(id): Path<Uuid>,
) -> Response {
    // An operator may pull anybody's request; an agent only its own.
    if principal.role == Role::Agent {
        match actions::get(&state.db, id).await {
            Ok(Some(action)) if action.requested_by == principal.id => {}
            Ok(Some(_)) => return error(ActionError::NotAllowed),
            Ok(None) => return error(ActionError::NotFound),
            Err(err) => return error(ActionError::Db(err)),
        }
    }

    match actions::cancel(&state.db, actor_of(&principal), id).await {
        Ok(CancelOutcome::Cancelled(action)) => (
            StatusCode::OK,
            Json(serde_json::json!({ "action": action })),
        )
            .into_response(),
        Err(err) => error(err),
    }
}
