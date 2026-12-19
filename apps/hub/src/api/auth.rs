//! Demo bearer-token check and the caller's role.
//!
//! This is *not* the `SECURITY.md` user-authentication design: there are no
//! users, sessions, or tenants in Phase 2. It exists so the read API is not
//! world-readable during the demo, and it must be replaced before anything
//! is exposed beyond a portfolio demo.
//!
//! What it does add for M7 is a role: which token was presented decides what the
//! caller may do, and an agent token can never approve its own request.

use std::sync::Arc;

use axum::{
    extract::{Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::state::AppState;

/// Who is calling. Ordered by authority; `Agent` is what the investigator is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Agent,
    Operator,
    Admin,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Agent => "agent",
            Role::Operator => "operator",
            Role::Admin => "admin",
        }
    }

    /// Approvers are the only roles that may record a decision (07 §5).
    pub fn can_approve(self) -> bool {
        matches!(self, Role::Operator | Role::Admin)
    }
}

/// The authenticated caller, inserted into request extensions by the middleware.
/// `id` becomes `core.audit_log.actor_id`.
#[derive(Debug, Clone)]
pub struct Principal {
    pub role: Role,
    /// Stable id for audit rows: the reported run id, or the role name for
    /// token-only callers (there are no user ids until M10).
    pub id: String,
}

/// Resolve a presented token to a role. Longest-match is irrelevant here: the
/// tokens are distinct secrets, and an unset optional token never matches.
fn role_for(settings: &devicehub_common::Settings, token: &str) -> Option<Role> {
    if settings.admin_token.as_deref() == Some(token) {
        return Some(Role::Admin);
    }
    if settings.operator_token.as_deref() == Some(token) {
        return Some(Role::Operator);
    }
    if token == settings.api_token {
        return Some(Role::Agent);
    }
    None
}

pub async fn require_token(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    let presented = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));

    let Some(token) = presented else {
        return (StatusCode::UNAUTHORIZED, "missing bearer token").into_response();
    };
    let Some(role) = role_for(&state.settings, token) else {
        return (StatusCode::FORBIDDEN, "invalid token").into_response();
    };

    // Limit after authentication so unauthenticated traffic cannot fill the
    // bucket map, and key by the token so roles do not share one budget.
    let decision = state.rate_limiter.check(token);
    if !decision.allowed {
        tracing::warn!(
            role = role.as_str(),
            retry_after_secs = decision.retry_after.as_secs(),
            "request rate limited"
        );
        let mut response = (
            StatusCode::TOO_MANY_REQUESTS,
            axum::Json(serde_json::json!({ "error": "rate_limited" })),
        )
            .into_response();
        let retry_after = decision.retry_after.as_secs().max(1).to_string();
        if let Ok(value) = HeaderValue::from_str(&retry_after) {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        return response;
    }

    // Optional `X-Agent-Run-Id` names the run for auditing; it is never trusted
    // for authorization, only recorded.
    let run_id = request
        .headers()
        .get("x-agent-run-id")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty())
        .map(str::to_string);

    let principal = Principal {
        role,
        id: run_id.unwrap_or_else(|| format!("{}:demo-token", role.as_str())),
    };
    request.extensions_mut().insert(Arc::new(principal));

    next.run(request).await
}
