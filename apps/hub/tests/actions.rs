//! M7 controlled-action gate tests.
//!
//! Skipped unless `TEST_DATABASE_URL` points at a disposable database. One test
//! covers every case because they share a database and the first case drops the
//! `core` and `parking` schemas.
//!
//! The point of this file is the gate, not the happy path: nothing may execute
//! without a decision row, an agent may never decide, a second approval must not
//! act twice, and a target that changed after approval must fail safely.

use chrono::{Duration, Utc};
use devicehub_hub::actions::{
    self, ActionError, Actor, CancelOutcome, CreateOutcome, CreateRequest, DecideOutcome,
    ExecuteOutcome,
};
use devicehub_hub::parking::{self, HoldRequest};
use sqlx::postgres::{PgPool, PgPoolOptions};
use uuid::Uuid;

const TENANT: Uuid = Uuid::from_u128(0x0192_a000_0000_7000_8000_0000_0000_0001);
/// Bench slots from `0003_parking.sql`.
const B01: Uuid = Uuid::from_u128(0x0192_b000_0000_7000_8000_0000_0000_0011);
const B02: Uuid = Uuid::from_u128(0x0192_b000_0000_7000_8000_0000_0000_0012);
const B03: Uuid = Uuid::from_u128(0x0192_b000_0000_7000_8000_0000_0000_0013);

const RESET: [&str; 3] = [
    "drop schema if exists parking cascade",
    "drop schema if exists core cascade",
    "drop table if exists _sqlx_migrations",
];

const AGENT: Actor<'static> = Actor {
    kind: "agent",
    id: "run-1",
};
const OPERATOR: Actor<'static> = Actor {
    kind: "operator",
    id: "operator-1",
};

async fn reset(pool: &PgPool) {
    for statement in RESET {
        sqlx::query(statement)
            .execute(pool)
            .await
            .expect("reset test database");
    }
    devicehub_hub::db::migrate(pool).await.expect("migrate");
}

fn request(action_type: &str, target_id: Uuid, key: &str) -> CreateRequest {
    CreateRequest {
        action_type: action_type.to_string(),
        target_id,
        parameters: serde_json::json!({}),
        rationale: "A-01 reads occupied without a reservation".to_string(),
        idempotency_key: key.to_string(),
        incident_id: None,
        expires_in_seconds: None,
    }
}

async fn lifecycle(pool: &PgPool, slot: Uuid) -> String {
    sqlx::query_scalar("select lifecycle from parking.slot where id = $1")
        .bind(slot)
        .fetch_one(pool)
        .await
        .expect("slot lifecycle")
}

async fn audit_count(pool: &PgPool, action_label: &str) -> i64 {
    sqlx::query_scalar("select count(*) from core.audit_log where action = $1")
        .bind(action_label)
        .fetch_one(pool)
        .await
        .expect("audit count")
}

async fn outbox_count(pool: &PgPool, event_type: &str) -> i64 {
    sqlx::query_scalar("select count(*) from core.outbox where event_type = $1")
        .bind(event_type)
        .fetch_one(pool)
        .await
        .expect("outbox count")
}

#[tokio::test]
async fn action_gates() {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("TEST_DATABASE_URL not set; skipping action tests");
        return;
    };
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .expect("connect");
    reset(&pool).await;

    // ── a request on its own changes nothing ────────────────────────────────
    let created = actions::create(&pool, AGENT, &request("BLOCK_SLOT", B01, "k1"))
        .await
        .expect("create");
    let CreateOutcome::Created(action) = created else {
        panic!("first create must insert");
    };
    assert_eq!(action.status, "pending_approval");
    assert_eq!(action.risk, "consequential", "risk comes from the catalog");
    assert_eq!(action.tenant_id, TENANT, "tenant comes from the target");
    assert_eq!(lifecycle(&pool, B01).await, "active");

    // Running the executor directly is a no-op: there is no decision row.
    let unapproved = actions::execute(&pool, action.id).await.expect("execute");
    match unapproved {
        ExecuteOutcome::Failed(row) => assert_eq!(row.status, "pending_approval"),
        other => panic!("expected a no-op, got {other:?}"),
    }
    assert_eq!(lifecycle(&pool, B01).await, "active");
    assert_eq!(actions::approvals(&pool, action.id).await.unwrap().len(), 0);
    assert_eq!(audit_count(&pool, "action.requested").await, 1);
    assert_eq!(audit_count(&pool, "action.completed").await, 0);
    assert_eq!(
        outbox_count(&pool, "parking.action.requested").await,
        1,
        "the request event is atomic with the action row"
    );
    assert_eq!(outbox_count(&pool, "parking.action.decided").await, 0);

    // ── idempotency ─────────────────────────────────────────────────────────
    let replay = actions::create(&pool, AGENT, &request("BLOCK_SLOT", B01, "k1"))
        .await
        .expect("replay");
    match replay {
        CreateOutcome::Replayed(row) => assert_eq!(row.id, action.id),
        other => panic!("expected a replay, got {other:?}"),
    }
    let reused = actions::create(&pool, AGENT, &request("BLOCK_SLOT", B02, "k1")).await;
    assert!(matches!(reused, Err(ActionError::KeyReused)), "{reused:?}");

    // ── an agent may not decide ─────────────────────────────────────────────
    let by_agent = actions::decide(&pool, "agent", AGENT, action.id, true, None, None).await;
    assert!(
        matches!(by_agent, Err(ActionError::NotAllowed)),
        "{by_agent:?}"
    );
    assert_eq!(lifecycle(&pool, B01).await, "active");

    // ── approval executes exactly once ──────────────────────────────────────
    let approved = actions::decide(
        &pool,
        "operator",
        OPERATOR,
        action.id,
        true,
        Some("ok"),
        None,
    )
    .await
    .expect("approve");
    match approved {
        DecideOutcome::Approved { outcome, .. } => match *outcome {
            ExecuteOutcome::Completed(done) => {
                assert_eq!(done.status, "completed");
                assert_eq!(
                    done.result,
                    Some(serde_json::json!({ "lifecycle": "blocked" }))
                );
            }
            other => panic!("expected completion, got {other:?}"),
        },
        other => panic!("expected approval, got {other:?}"),
    }
    assert_eq!(lifecycle(&pool, B01).await, "blocked");
    assert_eq!(actions::approvals(&pool, action.id).await.unwrap().len(), 1);

    // A second decision is refused, and it must not act again.
    let twice = actions::decide(&pool, "admin", OPERATOR, action.id, true, None, None).await;
    assert!(
        matches!(twice, Err(ActionError::AlreadyDecided)),
        "{twice:?}"
    );
    assert_eq!(actions::approvals(&pool, action.id).await.unwrap().len(), 1);
    assert_eq!(lifecycle(&pool, B01).await, "blocked");
    assert_eq!(audit_count(&pool, "action.completed").await, 1);

    // ── the inverse action ──────────────────────────────────────────────────
    let unblock = actions::create(&pool, AGENT, &request("UNBLOCK_SLOT", B01, "k2"))
        .await
        .expect("create unblock");
    let CreateOutcome::Created(unblock) = unblock else {
        panic!("unblock must be new");
    };
    let decided = actions::decide(&pool, "operator", OPERATOR, unblock.id, true, None, None)
        .await
        .expect("approve unblock");
    assert!(matches!(
        decided,
        DecideOutcome::Approved { outcome, .. } if matches!(*outcome, ExecuteOutcome::Completed(_))
    ));
    assert_eq!(lifecycle(&pool, B01).await, "active");

    // ── target changed after approval fails safely ──────────────────────────
    let stale = actions::create(&pool, AGENT, &request("BLOCK_SLOT", B03, "k3"))
        .await
        .expect("create stale");
    let CreateOutcome::Created(stale) = stale else {
        panic!("stale must be new");
    };
    // Somebody else blocks the slot while the request waits for a human.
    sqlx::query("update parking.slot set lifecycle = 'blocked' where id = $1")
        .bind(B03)
        .execute(&pool)
        .await
        .expect("simulate concurrent change");

    let decided = actions::decide(&pool, "operator", OPERATOR, stale.id, true, None, None)
        .await
        .expect("approve stale");
    match decided {
        DecideOutcome::Approved { outcome, .. } => match *outcome {
            ExecuteOutcome::Failed(failed) => {
                assert_eq!(failed.status, "failed");
                assert_eq!(
                    failed
                        .result
                        .as_ref()
                        .and_then(|v| v.get("reason"))
                        .and_then(|v| v.as_str()),
                    Some("target_state_changed")
                );
            }
            other => panic!("expected a safe failure, got {other:?}"),
        },
        other => panic!("expected approval, got {other:?}"),
    }
    assert_eq!(audit_count(&pool, "action.failed").await, 1);

    // ── rejection and cancellation never execute ────────────────────────────
    let reject = actions::create(&pool, AGENT, &request("BLOCK_SLOT", B02, "k4"))
        .await
        .expect("create reject");
    let CreateOutcome::Created(reject) = reject else {
        panic!("reject must be new");
    };
    let decided = actions::decide(
        &pool,
        "operator",
        OPERATOR,
        reject.id,
        false,
        Some("no"),
        None,
    )
    .await
    .expect("reject");
    assert!(matches!(decided, DecideOutcome::Rejected(ref row) if row.status == "rejected"));
    assert_eq!(lifecycle(&pool, B02).await, "active");

    let cancel = actions::create(&pool, AGENT, &request("BLOCK_SLOT", B02, "k5"))
        .await
        .expect("create cancel");
    let CreateOutcome::Created(cancel) = cancel else {
        panic!("cancel must be new");
    };
    let cancelled = actions::cancel(&pool, AGENT, cancel.id)
        .await
        .expect("cancel");
    assert!(matches!(cancelled, CancelOutcome::Cancelled(ref row) if row.status == "cancelled"));
    let after = actions::decide(&pool, "operator", OPERATOR, cancel.id, true, None, None).await;
    assert!(
        matches!(after, Err(ActionError::AlreadyDecided)),
        "{after:?}"
    );
    assert_eq!(lifecycle(&pool, B02).await, "active");

    // ── expiry ──────────────────────────────────────────────────────────────
    let expiring = actions::create(&pool, AGENT, &request("BLOCK_SLOT", B02, "k6"))
        .await
        .expect("create expiring");
    let CreateOutcome::Created(expiring) = expiring else {
        panic!("expiring must be new");
    };
    // Move the whole lifespan back; `expires_at > created_at` is a table check.
    sqlx::query(
        "update core.action_request
         set created_at = now() - interval '10 minutes',
             expires_at = now() - interval '1 minute'
         where id = $1",
    )
    .bind(expiring.id)
    .execute(&pool)
    .await
    .expect("expire the request");
    let decided = actions::decide(&pool, "operator", OPERATOR, expiring.id, true, None, None)
        .await
        .expect("decide expired");
    assert!(matches!(decided, DecideOutcome::Expired(ref row) if row.status == "expired"));
    assert_eq!(lifecycle(&pool, B02).await, "active");

    // ── a reservation can be cancelled, a missing target cannot be targeted ──
    let hold = parking::hold(
        &pool,
        &HoldRequest {
            slot_id: B01,
            starts_at: Utc::now() + Duration::minutes(5),
            ends_at: Utc::now() + Duration::hours(1),
            idempotency_key: "hold-1".to_string(),
            user_id: None,
            vehicle_plate: None,
        },
    )
    .await
    .expect("hold");
    let parking::HoldOutcome::Created(reservation) = hold else {
        panic!("expected a fresh hold on an available slot");
    };

    let mut adjust = request("ADJUST_RESERVATION", reservation.id, "k7");
    adjust.parameters = serde_json::json!({ "status": "CANCELLED" });
    let CreateOutcome::Created(adjust) = actions::create(&pool, AGENT, &adjust)
        .await
        .expect("create adjust")
    else {
        panic!("adjust must be new");
    };
    let decided = actions::decide(&pool, "operator", OPERATOR, adjust.id, true, None, None)
        .await
        .expect("approve adjust");
    assert!(matches!(
        decided,
        DecideOutcome::Approved { outcome, .. } if matches!(*outcome, ExecuteOutcome::Completed(_))
    ));
    let status: String = sqlx::query_scalar("select status from parking.reservation where id = $1")
        .bind(reservation.id)
        .fetch_one(&pool)
        .await
        .expect("reservation status");
    assert_eq!(status, "CANCELLED");

    let missing = actions::create(&pool, AGENT, &request("BLOCK_SLOT", Uuid::new_v4(), "k8")).await;
    assert!(
        matches!(missing, Err(ActionError::TargetNotFound)),
        "{missing:?}"
    );

    // ── parameters are typed and ranged ─────────────────────────────────────
    let mut extra = request("BLOCK_SLOT", B02, "k9");
    extra.parameters = serde_json::json!({ "sql": "drop table parking.slot" });
    let bad = actions::create(&pool, AGENT, &extra).await;
    assert!(
        matches!(bad, Err(ActionError::InvalidParameters(_))),
        "{bad:?}"
    );

    let mut unknown = request("DROP_TABLE", B02, "k10");
    unknown.action_type = "DROP_TABLE".to_string();
    let bad = actions::create(&pool, AGENT, &unknown).await;
    assert!(matches!(bad, Err(ActionError::UnknownType)), "{bad:?}");

    // ── every step is audited ───────────────────────────────────────────────
    assert_eq!(audit_count(&pool, "action.requested").await, 7);
    // k1, k2, k3 and k7 were approved; k4 was rejected, k5 cancelled, k6 expired.
    assert_eq!(audit_count(&pool, "action.approved").await, 4);
    assert_eq!(audit_count(&pool, "action.rejected").await, 1);
    assert_eq!(audit_count(&pool, "action.cancelled").await, 1);
    assert_eq!(audit_count(&pool, "action.expired").await, 1);

    // ── the domain-event contract mirrors the audit trail ───────────────────
    assert_eq!(outbox_count(&pool, "parking.action.requested").await, 7);
    assert_eq!(outbox_count(&pool, "parking.action.decided").await, 6);
    assert_eq!(outbox_count(&pool, "parking.action.completed").await, 3);
    assert_eq!(outbox_count(&pool, "parking.action.failed").await, 1);
    assert_eq!(outbox_count(&pool, "parking.action.cancelled").await, 1);
}

#[tokio::test]
async fn reclaim_stale_action() {
    let Some(url) = std::env::var("TEST_DATABASE_URL").ok() else {
        eprintln!("skipping: TEST_DATABASE_URL is not set");
        return;
    };
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .expect("connect");
    reset(&pool).await;

    let CreateOutcome::Created(action) =
        actions::create(&pool, AGENT, &request("BLOCK_SLOT", B01, "r1"))
            .await
            .expect("create")
    else {
        panic!("new");
    };
    // Force into stale executing.
    sqlx::query(
        "update core.action_request
         set status = 'executing', claimed_at = now() - interval '20 minutes'
         where id = $1",
    )
    .bind(action.id)
    .execute(&pool)
    .await
    .expect("force executing");

    let system = Actor {
        kind: "system",
        id: "test",
    };
    let reclaimed = actions::reclaim_stale(&pool, Duration::minutes(15), system)
        .await
        .expect("reclaim");
    assert_eq!(reclaimed.len(), 1);
    assert_eq!(reclaimed[0].status, "approved");
    assert!(reclaimed[0].claimed_at.is_none());

    let audit: i64 = sqlx::query_scalar(
        "select count(*) from core.audit_log where action = 'action.reclaimed' and tenant_id = $1",
    )
    .bind(TENANT)
    .fetch_one(&pool)
    .await
    .expect("audit");
    assert_eq!(audit, 1);
    assert_eq!(outbox_count(&pool, "parking.action.reclaimed").await, 1);
}
