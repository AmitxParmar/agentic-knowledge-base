//! Controlled actions (M7).
//!
//! The rule is `07-approval-and-actions.md` §1: the agent requests, Rust
//! validates, a human approves, Rust executes. This module owns every step
//! except the human one, which is a row in `core.action_approval`.
//!
//! Nothing here is reachable from a model directly: `create` needs an agent
//! principal, `decide` needs an operator/admin principal, and `execute` only
//! starts from `status = 'approved'`, which only `decide` writes.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::outbox;
use crate::parking;

/// 07 §7: 15 minutes by default, an hour at most.
pub const DEFAULT_TTL_SECONDS: i64 = 900;
pub const MAX_TTL_SECONDS: i64 = 3600;
/// Upper bound on one page of the action queue.
pub const MAX_LIST_LIMIT: i64 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Risk {
    Low,
    Consequential,
}

impl Risk {
    pub fn as_str(self) -> &'static str {
        match self {
            Risk::Low => "low",
            Risk::Consequential => "consequential",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionType {
    BlockSlot,
    UnblockSlot,
    AdjustReservation,
    CreateMaintenanceTicket,
    NotifyOperator,
    RequestSensorCheck,
}

/// One catalog entry. The risk tier and target type are fixed here, so a request
/// body can never claim a lower risk than its type allows (07 §4 check 6).
#[derive(Debug, Clone, Copy)]
pub struct ActionSpec {
    pub action_type: ActionType,
    pub name: &'static str,
    pub risk: Risk,
    pub target_type: &'static str,
}

pub const CATALOG: &[ActionSpec] = &[
    ActionSpec {
        action_type: ActionType::BlockSlot,
        name: "BLOCK_SLOT",
        risk: Risk::Consequential,
        target_type: "slot",
    },
    ActionSpec {
        action_type: ActionType::UnblockSlot,
        name: "UNBLOCK_SLOT",
        risk: Risk::Consequential,
        target_type: "slot",
    },
    ActionSpec {
        action_type: ActionType::AdjustReservation,
        name: "ADJUST_RESERVATION",
        risk: Risk::Consequential,
        target_type: "reservation",
    },
    // V1 keeps the low-risk types on one target each: a device for a ticket, an
    // incident for a notification, a device for a sensor check.
    ActionSpec {
        action_type: ActionType::CreateMaintenanceTicket,
        name: "CREATE_MAINTENANCE_TICKET",
        risk: Risk::Low,
        target_type: "device",
    },
    ActionSpec {
        action_type: ActionType::NotifyOperator,
        name: "NOTIFY_OPERATOR",
        risk: Risk::Low,
        target_type: "incident",
    },
    ActionSpec {
        action_type: ActionType::RequestSensorCheck,
        name: "REQUEST_SENSOR_CHECK",
        risk: Risk::Low,
        target_type: "device",
    },
];

pub fn lookup(name: &str) -> Option<&'static ActionSpec> {
    CATALOG.iter().find(|spec| spec.name == name)
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ActionRequest {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub incident_id: Option<Uuid>,
    #[sqlx(rename = "type")]
    pub action_type: String,
    pub risk: String,
    pub target_type: String,
    pub target_id: Uuid,
    pub parameters: Value,
    pub rationale: String,
    pub requested_by_kind: String,
    pub requested_by: String,
    pub status: String,
    pub idempotency_key: String,
    pub expires_at: DateTime<Utc>,
    pub result: Option<Value>,
    pub claimed_at: Option<DateTime<Utc>>,
    pub attempts: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ApprovalRow {
    pub id: i64,
    pub action_id: Uuid,
    pub decision: String,
    pub approver_role: String,
    pub approver_id: String,
    pub note: Option<String>,
    pub evidence_hash: Option<String>,
    pub at: DateTime<Utc>,
}

/// Request body for `POST /v1/agent/actions`. `type` and `target_id` are the
/// only required facts; risk and target type come from the catalog.
#[derive(Debug, Clone, Deserialize)]
pub struct CreateRequest {
    #[serde(rename = "type")]
    pub action_type: String,
    pub target_id: Uuid,
    #[serde(default)]
    pub parameters: Value,
    pub rationale: String,
    pub idempotency_key: String,
    pub incident_id: Option<Uuid>,
    pub expires_in_seconds: Option<i64>,
}

#[derive(Debug)]
pub enum ActionError {
    UnknownType,
    InvalidParameters(&'static str),
    InvalidRationale,
    MissingIdempotencyKey,
    TargetNotFound,
    NotFound,
    AlreadyDecided,
    NotAllowed,
    KeyReused,
    Db(sqlx::Error),
}

impl From<sqlx::Error> for ActionError {
    fn from(err: sqlx::Error) -> Self {
        ActionError::Db(err)
    }
}

impl ActionError {
    /// Typed code for the API. No database message ever reaches the caller.
    pub fn code(&self) -> &'static str {
        match self {
            ActionError::UnknownType => "unknown_action_type",
            ActionError::InvalidParameters(reason) => reason,
            ActionError::InvalidRationale => "invalid_rationale",
            ActionError::MissingIdempotencyKey => "missing_idempotency_key",
            ActionError::TargetNotFound => "target_not_found",
            ActionError::NotFound => "action_not_found",
            ActionError::AlreadyDecided => "already_decided",
            ActionError::NotAllowed => "not_allowed",
            ActionError::KeyReused => "idempotency_key_reused",
            ActionError::Db(_) => "internal_error",
        }
    }
}

#[derive(Debug, Serialize)]
pub enum CreateOutcome {
    Created(ActionRequest),
    /// Same idempotency key: the first request is returned untouched.
    Replayed(ActionRequest),
}

#[derive(Debug, Serialize)]
pub enum ExecuteOutcome {
    Completed(ActionRequest),
    Failed(ActionRequest),
    Expired(ActionRequest),
}

#[derive(Debug, Serialize)]
pub enum DecideOutcome {
    Approved {
        action: ActionRequest,
        /// Boxed: an execution result carries the whole action row.
        outcome: Box<ExecuteOutcome>,
    },
    Rejected(ActionRequest),
    Expired(ActionRequest),
}

#[derive(Debug, Serialize)]
pub enum CancelOutcome {
    Cancelled(ActionRequest),
}

/// Gathers everything the log and the decision need, without a user table.
#[derive(Debug, Clone, Copy)]
pub struct Actor<'a> {
    pub kind: &'a str,
    pub id: &'a str,
}

const ACTION_COLUMNS: &str = "id, tenant_id, incident_id, type, risk, target_type, target_id, \
     parameters, rationale, requested_by_kind, requested_by, status, idempotency_key, \
     expires_at, result, claimed_at, attempts, created_at, updated_at";

// ── policy gate ──────────────────────────────────────────────────────────────

/// Checks 3 and 4 of §4: the type is in the catalog and its parameters pass the
/// frozen schema. No string in `parameters` is ever interpolated into SQL.
fn validate_parameters(spec: &ActionSpec, parameters: &Value) -> Result<(), ActionError> {
    let empty = parameters.is_null() || parameters.as_object().is_some_and(|o| o.is_empty());
    let text = |key: &str, max: usize| -> Result<(), ActionError> {
        match parameters.get(key).and_then(Value::as_str) {
            Some(value) if !value.trim().is_empty() && value.len() <= max => Ok(()),
            _ => Err(ActionError::InvalidParameters("invalid_parameters")),
        }
    };

    match spec.action_type {
        ActionType::BlockSlot | ActionType::UnblockSlot => {
            if empty {
                Ok(())
            } else {
                // A block is a lifecycle change; it takes no extra arguments.
                Err(ActionError::InvalidParameters("unexpected_parameters"))
            }
        }
        ActionType::AdjustReservation => match parameters.get("status").and_then(Value::as_str) {
            // V1 can cancel a live reservation; moving one needs the booking
            // engine's overlap rules, so it is not offered yet.
            Some("CANCELLED") => Ok(()),
            _ => Err(ActionError::InvalidParameters(
                "unsupported_reservation_status",
            )),
        },
        ActionType::CreateMaintenanceTicket => text("summary", 200),
        ActionType::NotifyOperator => text("message", 500),
        ActionType::RequestSensorCheck => text("reason", 200),
    }
}

/// Check 5: the target exists, and it supplies the tenant the action inherits.
async fn target_tenant(
    tx: &mut Transaction<'_, Postgres>,
    target_type: &str,
    target_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    let sql = match target_type {
        "slot" => "select tenant_id from parking.slot where id = $1",
        "reservation" => "select tenant_id from parking.reservation where id = $1",
        "lot" => "select tenant_id from parking.lot where id = $1",
        "device" => "select tenant_id from core.device where id = $1",
        "incident" => "select tenant_id from core.incident where id = $1",
        _ => return Ok(None),
    };
    sqlx::query_scalar::<_, Uuid>(sql)
        .bind(target_id)
        .fetch_optional(&mut **tx)
        .await
}

async fn audit(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    actor: Actor<'_>,
    action: &str,
    target_type: Option<&str>,
    target_id: Option<Uuid>,
    detail: Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into core.audit_log
             (tenant_id, actor_kind, actor_id, action, target_type, target_id, detail)
         values ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(tenant_id)
    .bind(actor.kind)
    .bind(actor.id)
    .bind(action)
    .bind(target_type)
    .bind(target_id)
    .bind(detail)
    .execute(&mut **tx)
    .await
    .map(|_| ())
}

async fn emit_action(
    tx: &mut Transaction<'_, Postgres>,
    action: &ActionRequest,
    event_type: &str,
    payload: Value,
) -> Result<(), sqlx::Error> {
    outbox::append(
        tx,
        outbox::NewEvent {
            event_type,
            tenant_id: action.tenant_id,
            producer: "hub-actions",
            occurred_at: Utc::now(),
            correlation_id: Some(action.id),
            causation_id: None,
            subject_type: "action",
            subject_id: action.id,
            payload,
        },
    )
    .await
    .map(|_| ())
}

async fn load(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<Option<ActionRequest>, sqlx::Error> {
    sqlx::query_as::<_, ActionRequest>(&format!(
        "select {ACTION_COLUMNS} from core.action_request where id = $1"
    ))
    .bind(id)
    .fetch_optional(&mut **tx)
    .await
}

// ── create ───────────────────────────────────────────────────────────────────

/// `POST /v1/agent/actions`: insert a request. Never executes anything.
pub async fn create(
    pool: &PgPool,
    actor: Actor<'_>,
    req: &CreateRequest,
) -> Result<CreateOutcome, ActionError> {
    let spec = lookup(&req.action_type).ok_or(ActionError::UnknownType)?;
    if req.idempotency_key.trim().is_empty() {
        return Err(ActionError::MissingIdempotencyKey);
    }
    if req.rationale.trim().is_empty() || req.rationale.len() > 500 {
        return Err(ActionError::InvalidRationale);
    }
    validate_parameters(spec, &req.parameters)?;
    // Step 1: an absent parameter object is stored as `{}`, never JSON null.
    let parameters = if req.parameters.is_null() {
        json!({})
    } else {
        req.parameters.clone()
    };

    let ttl = req
        .expires_in_seconds
        .unwrap_or(DEFAULT_TTL_SECONDS)
        .clamp(60, MAX_TTL_SECONDS);
    let mut tx = crate::db::begin(pool).await?;

    let tenant_id = target_tenant(&mut tx, spec.target_type, req.target_id)
        .await?
        .ok_or(ActionError::TargetNotFound)?;

    let inserted = sqlx::query_as::<_, ActionRequest>(&format!(
        "insert into core.action_request
             (id, tenant_id, incident_id, type, risk, target_type, target_id, parameters,
              rationale, requested_by_kind, requested_by, status, idempotency_key, expires_at)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, 'pending_approval', $12,
                 now() + make_interval(secs => $13))
         on conflict (tenant_id, idempotency_key) do nothing
         returning {ACTION_COLUMNS}"
    ))
    .bind(Uuid::new_v4())
    .bind(tenant_id)
    .bind(req.incident_id)
    .bind(spec.name)
    .bind(spec.risk.as_str())
    .bind(spec.target_type)
    .bind(req.target_id)
    .bind(&parameters)
    .bind(req.rationale.trim())
    .bind(actor.kind)
    .bind(actor.id)
    .bind(req.idempotency_key.trim())
    .bind(ttl as f64)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(action) = inserted else {
        // Duplicate request: the first one wins, and only if it is the same ask.
        let existing = sqlx::query_as::<_, ActionRequest>(&format!(
            "select {ACTION_COLUMNS} from core.action_request
             where tenant_id = $1 and idempotency_key = $2"
        ))
        .bind(tenant_id)
        .bind(req.idempotency_key.trim())
        .fetch_one(&mut *tx)
        .await?;

        if existing.action_type != spec.name || existing.target_id != req.target_id {
            return Err(ActionError::KeyReused);
        }
        tx.commit().await?;
        return Ok(CreateOutcome::Replayed(existing));
    };

    audit(
        &mut tx,
        tenant_id,
        actor,
        "action.requested",
        Some(spec.target_type),
        Some(req.target_id),
        json!({
            "action_id": action.id,
            "type": spec.name,
            "risk": spec.risk.as_str(),
            "incident_id": req.incident_id,
        }),
    )
    .await?;

    emit_action(
        &mut tx,
        &action,
        "parking.action.requested",
        json!({
            "action_id": action.id,
            "type": action.action_type,
            "risk": action.risk,
            "target_type": action.target_type,
            "target_id": action.target_id,
            "incident_id": action.incident_id,
        }),
    )
    .await?;

    tx.commit().await?;
    Ok(CreateOutcome::Created(action))
}

// ── decision ─────────────────────────────────────────────────────────────────

/// `POST /v1/actions/{id}/decision`. Records the decision, then runs the
/// approved action once. A rejected or expired request never reaches `execute`.
pub async fn decide(
    pool: &PgPool,
    principal_role: &str,
    approver: Actor<'_>,
    id: Uuid,
    approve: bool,
    note: Option<&str>,
    evidence_hash: Option<&str>,
) -> Result<DecideOutcome, ActionError> {
    // 07 §5: an agent never approves. Enforced here as well as in the router,
    // and the table's CHECK constraint is the last backstop.
    if !matches!(principal_role, "operator" | "admin") {
        return Err(ActionError::NotAllowed);
    }

    let mut tx = crate::db::begin(pool).await?;

    // One row, locked: two operators deciding at once cannot both win.
    let action = sqlx::query_as::<_, ActionRequest>(&format!(
        "select {ACTION_COLUMNS} from core.action_request where id = $1 for update"
    ))
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ActionError::NotFound)?;

    if action.status != "pending_approval" {
        return Err(ActionError::AlreadyDecided);
    }
    if action.expires_at <= Utc::now() {
        let expired = sqlx::query_as::<_, ActionRequest>(&format!(
            "update core.action_request set status = 'expired', updated_at = now()
             where id = $1 returning {ACTION_COLUMNS}"
        ))
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        audit(
            &mut tx,
            action.tenant_id,
            Actor {
                kind: "system",
                id: "expiry",
            },
            "action.expired",
            Some(&action.target_type),
            Some(action.target_id),
            json!({ "action_id": action.id }),
        )
        .await?;
        emit_action(
            &mut tx,
            &expired,
            "parking.action.decided",
            json!({
                "action_id": expired.id,
                "decision": "expired",
                "status": expired.status,
            }),
        )
        .await?;
        tx.commit().await?;
        return Ok(DecideOutcome::Expired(expired));
    }

    // One decision per action, enforced by `unique (action_id)` as well.
    let approval = sqlx::query_as::<_, ApprovalRow>(
        "insert into core.action_approval
             (action_id, tenant_id, decision, approver_role, approver_id, note, evidence_hash)
         values ($1, $2, $3, $4, $5, $6, $7)
         on conflict (action_id) do nothing
         returning id, action_id, decision, approver_role, approver_id, note, evidence_hash, at",
    )
    .bind(id)
    .bind(action.tenant_id)
    .bind(if approve { "approved" } else { "rejected" })
    .bind(principal_role)
    .bind(approver.id)
    .bind(note)
    .bind(evidence_hash)
    .fetch_optional(&mut *tx)
    .await?;

    if approval.is_none() {
        return Err(ActionError::AlreadyDecided);
    }

    let next_status = if approve { "approved" } else { "rejected" };
    let action = sqlx::query_as::<_, ActionRequest>(&format!(
        "update core.action_request set status = $2, updated_at = now()
         where id = $1 returning {ACTION_COLUMNS}"
    ))
    .bind(id)
    .bind(next_status)
    .fetch_one(&mut *tx)
    .await?;

    audit(
        &mut tx,
        action.tenant_id,
        approver,
        if approve {
            "action.approved"
        } else {
            "action.rejected"
        },
        Some(&action.target_type),
        Some(action.target_id),
        json!({ "action_id": action.id, "role": principal_role, "note": note }),
    )
    .await?;

    emit_action(
        &mut tx,
        &action,
        "parking.action.decided",
        json!({
            "action_id": action.id,
            "decision": if approve { "approved" } else { "rejected" },
            "status": action.status,
            "role": principal_role,
            "note": note,
        }),
    )
    .await?;

    tx.commit().await?;

    if !approve {
        return Ok(DecideOutcome::Rejected(action));
    }
    let outcome = execute(pool, id).await?;
    Ok(DecideOutcome::Approved {
        action,
        outcome: Box::new(outcome),
    })
}

// ── execution ────────────────────────────────────────────────────────────────

/// Applied effect of one action, inside the execution transaction.
async fn apply(
    tx: &mut Transaction<'_, Postgres>,
    action: &ActionRequest,
) -> Result<Value, &'static str> {
    let flipped = match action.action_type.as_str() {
        "BLOCK_SLOT" => Some(("blocked", "active")),
        "UNBLOCK_SLOT" => Some(("active", "blocked")),
        _ => None,
    };

    if let Some((to, from)) = flipped {
        let rows = sqlx::query(
            "update parking.slot set lifecycle = $3
             where id = $1 and tenant_id = $2 and lifecycle = $4",
        )
        .bind(action.target_id)
        .bind(action.tenant_id)
        .bind(to)
        .bind(from)
        .execute(&mut **tx)
        .await
        .map_err(|_| "apply_failed")?
        .rows_affected();
        // Zero rows means the slot moved on since the request was decided.
        if rows != 1 {
            return Err("target_state_changed");
        }
        parking::refresh_slot_logical_in_tx(tx, action.target_id)
            .await
            .map_err(|_| "apply_failed")?;
        return Ok(json!({ "lifecycle": to }));
    }

    if action.action_type == "ADJUST_RESERVATION" {
        let wanted = action
            .parameters
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("CANCELLED");
        // P1 keeps the implemented adjustment to cancellation, so every
        // reservation write goes through the same state-machine/projection
        // path. Moving a booking needs its own contract.
        if wanted != "CANCELLED" {
            return Err("unsupported_adjustment");
        }
        let cancelled = parking::cancel_in_tx(tx, action.tenant_id, action.target_id)
            .await
            .map_err(|_| "apply_failed")?;
        return match cancelled {
            Some(_) => Ok(json!({ "status": "CANCELLED" })),
            None => Err("target_state_changed"),
        };
    }

    // Low-risk types have no external system in this repository. The record is
    // the effect: the row and its audit trail are the dispatch record.
    Ok(json!({ "recorded": true, "type": action.action_type }))
}

/// Post-condition check (§8). `false` marks the action failed.
async fn verify(
    tx: &mut Transaction<'_, Postgres>,
    action: &ActionRequest,
    applied: &Value,
) -> Result<bool, sqlx::Error> {
    let expected = match action.action_type.as_str() {
        "BLOCK_SLOT" => Some("blocked"),
        "UNBLOCK_SLOT" => Some("active"),
        _ => None,
    };
    if let Some(expected) = expected {
        let lifecycle: Option<String> =
            sqlx::query_scalar("select lifecycle from parking.slot where id = $1")
                .bind(action.target_id)
                .fetch_optional(&mut **tx)
                .await?;
        return Ok(lifecycle.as_deref() == Some(expected));
    }

    if action.action_type == "ADJUST_RESERVATION" {
        let wanted = action
            .parameters
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("CANCELLED");
        let status: Option<String> =
            sqlx::query_scalar("select status from parking.reservation where id = $1")
                .bind(action.target_id)
                .fetch_optional(&mut **tx)
                .await?;
        return Ok(status.as_deref() == Some(wanted));
    }

    Ok(applied.get("recorded") == Some(&Value::Bool(true)))
}

/// Runs one approved action: claim, re-gate, apply, audit, verify.
///
/// The claim is a conditional `UPDATE`, so two executors racing cannot both
/// proceed. Everything after the claim happens in one transaction.
pub async fn execute(pool: &PgPool, id: Uuid) -> Result<ExecuteOutcome, ActionError> {
    let system = Actor {
        kind: "system",
        id: "executor",
    };
    let mut tx = crate::db::begin(pool).await?;

    let claimed = sqlx::query_as::<_, ActionRequest>(&format!(
        "update core.action_request
         set status = 'executing', claimed_at = now(), updated_at = now()
         where id = $1 and status = 'approved'
         returning {ACTION_COLUMNS}"
    ))
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(action) = claimed else {
        // Not approved (yet), or already claimed: nothing to do here.
        let current = load(&mut tx, id).await?.ok_or(ActionError::NotFound)?;
        tx.commit().await?;
        return Ok(ExecuteOutcome::Failed(current));
    };

    // Policy gate, second pass. The world may have moved between approval and now.
    if action.expires_at <= Utc::now() {
        let expired = finish(&mut tx, &action, "expired", None).await?;
        audit_expiry(&mut tx, &action, system).await?;
        emit_action(
            &mut tx,
            &expired,
            "parking.action.expired",
            json!({
                "action_id": expired.id,
                "status": expired.status,
                "reason": "expired_before_execution",
            }),
        )
        .await?;
        tx.commit().await?;
        return Ok(ExecuteOutcome::Expired(expired));
    }

    let applied = match apply(&mut tx, &action).await {
        Ok(applied) => applied,
        Err(reason) => {
            let failed = finish(
                &mut tx,
                &action,
                "failed",
                Some(json!({ "reason": reason })),
            )
            .await?;
            audit_failure(&mut tx, &action, system, reason).await?;
            emit_action(
                &mut tx,
                &failed,
                "parking.action.failed",
                json!({
                    "action_id": failed.id,
                    "status": failed.status,
                    "reason": reason,
                }),
            )
            .await?;
            tx.commit().await?;
            return Ok(ExecuteOutcome::Failed(failed));
        }
    };

    if !verify(&mut tx, &action, &applied).await? {
        let failed = finish(
            &mut tx,
            &action,
            "failed",
            Some(json!({ "reason": "verification_failed" })),
        )
        .await?;
        audit_failure(&mut tx, &action, system, "verification_failed").await?;
        emit_action(
            &mut tx,
            &failed,
            "parking.action.failed",
            json!({
                "action_id": failed.id,
                "status": failed.status,
                "reason": "verification_failed",
            }),
        )
        .await?;
        tx.commit().await?;
        return Ok(ExecuteOutcome::Failed(failed));
    }

    let done = finish(&mut tx, &action, "completed", Some(applied)).await?;
    audit(
        &mut tx,
        action.tenant_id,
        system,
        "action.completed",
        Some(&action.target_type),
        Some(action.target_id),
        json!({ "action_id": action.id, "result": done.result }),
    )
    .await?;
    emit_action(
        &mut tx,
        &done,
        "parking.action.completed",
        json!({
            "action_id": done.id,
            "status": done.status,
            "result": done.result,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(ExecuteOutcome::Completed(done))
}

async fn finish(
    tx: &mut Transaction<'_, Postgres>,
    action: &ActionRequest,
    status: &str,
    result: Option<Value>,
) -> Result<ActionRequest, sqlx::Error> {
    sqlx::query_as::<_, ActionRequest>(&format!(
        "update core.action_request set status = $2, result = $3, updated_at = now()
         where id = $1 returning {ACTION_COLUMNS}"
    ))
    .bind(action.id)
    .bind(status)
    .bind(result)
    .fetch_one(&mut **tx)
    .await
}

async fn audit_expiry(
    tx: &mut Transaction<'_, Postgres>,
    action: &ActionRequest,
    system: Actor<'_>,
) -> Result<(), sqlx::Error> {
    audit(
        tx,
        action.tenant_id,
        system,
        "action.expired",
        Some(&action.target_type),
        Some(action.target_id),
        json!({ "action_id": action.id }),
    )
    .await
}

async fn audit_failure(
    tx: &mut Transaction<'_, Postgres>,
    action: &ActionRequest,
    system: Actor<'_>,
    reason: &str,
) -> Result<(), sqlx::Error> {
    audit(
        tx,
        action.tenant_id,
        system,
        "action.failed",
        Some(&action.target_type),
        Some(action.target_id),
        json!({ "action_id": action.id, "reason": reason }),
    )
    .await
}

// ── cancel and reads ─────────────────────────────────────────────────────────

/// `POST /v1/actions/{id}/cancel`. Only a request that has not run may be pulled.
pub async fn cancel(
    pool: &PgPool,
    actor: Actor<'_>,
    id: Uuid,
) -> Result<CancelOutcome, ActionError> {
    let mut tx = crate::db::begin(pool).await?;
    let action = sqlx::query_as::<_, ActionRequest>(&format!(
        "select {ACTION_COLUMNS} from core.action_request where id = $1 for update"
    ))
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ActionError::NotFound)?;

    if !matches!(action.status.as_str(), "pending_approval" | "approved") {
        return Err(ActionError::AlreadyDecided);
    }

    let cancelled = sqlx::query_as::<_, ActionRequest>(&format!(
        "update core.action_request set status = 'cancelled', updated_at = now()
         where id = $1 returning {ACTION_COLUMNS}"
    ))
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    audit(
        &mut tx,
        action.tenant_id,
        actor,
        "action.cancelled",
        Some(&action.target_type),
        Some(action.target_id),
        json!({ "action_id": action.id }),
    )
    .await?;
    emit_action(
        &mut tx,
        &cancelled,
        "parking.action.cancelled",
        json!({
            "action_id": cancelled.id,
            "status": cancelled.status,
        }),
    )
    .await?;

    tx.commit().await?;
    Ok(CancelOutcome::Cancelled(cancelled))
}

/// M8 T10: reclaim executing actions whose claim is stale. No scheduler in hub; call manually/cron.
pub async fn reclaim_stale(
    pool: &PgPool,
    older_than: chrono::Duration,
    actor: Actor<'_>,
) -> Result<Vec<ActionRequest>, ActionError> {
    let cutoff = Utc::now() - older_than;
    let mut tx = crate::db::begin(pool).await?;
    let rows = sqlx::query_as::<_, ActionRequest>(&format!(
        "update core.action_request
         set status = 'approved', claimed_at = null, attempts = attempts + 1, updated_at = now()
         where status = 'executing' and claimed_at < $1
         returning {ACTION_COLUMNS}"
    ))
    .bind(cutoff)
    .fetch_all(&mut *tx)
    .await?;
    for action in &rows {
        audit(
            &mut tx,
            action.tenant_id,
            actor,
            "action.reclaimed",
            Some(&action.target_type),
            Some(action.target_id),
            json!({ "action_id": action.id, "previous_status": "executing" }),
        )
        .await?;
        emit_action(
            &mut tx,
            action,
            "parking.action.reclaimed",
            json!({
                "action_id": action.id,
                "status": action.status,
                "previous_status": "executing",
            }),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(rows)
}

pub async fn get(pool: &PgPool, id: Uuid) -> Result<Option<ActionRequest>, sqlx::Error> {
    sqlx::query_as::<_, ActionRequest>(&format!(
        "select {ACTION_COLUMNS} from core.action_request where id = $1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Decision rows for one action, oldest first.
pub async fn approvals(pool: &PgPool, id: Uuid) -> Result<Vec<ApprovalRow>, sqlx::Error> {
    sqlx::query_as::<_, ApprovalRow>(
        "select id, action_id, decision, approver_role, approver_id, note, evidence_hash, at
         from core.action_approval where action_id = $1 order by at",
    )
    .bind(id)
    .fetch_all(pool)
    .await
}

pub async fn list(
    pool: &PgPool,
    status: Option<&str>,
    limit: i64,
) -> Result<Vec<ActionRequest>, sqlx::Error> {
    let limit = limit.clamp(1, MAX_LIST_LIMIT);
    sqlx::query_as::<_, ActionRequest>(&format!(
        "select {ACTION_COLUMNS} from core.action_request
         where ($1::text is null or status = $1)
         order by created_at desc limit $2"
    ))
    .bind(status)
    .bind(limit)
    .fetch_all(pool)
    .await
}
