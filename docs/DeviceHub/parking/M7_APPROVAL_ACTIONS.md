# M7 — Approval and controlled actions

| | |
|---|---|
| Status | **Implemented (subset)** — gates pass, not committed |
| Parent | [Master phase plan](MASTER_PLAN.md) |
| Spec | [07-approval-and-actions.md](07-approval-and-actions.md) |
| ADR | [ADR-0005](../adr/0005-deterministic-safety-llm-requests-only.md), [ADR-0019](../adr/0019-role-bearing-demo-tokens.md) |
| Scope | `apps/hub/src/actions.rs`, `src/api/actions.rs`, `migrations/0006_actions.sql` |
| Out of scope | approval UI, background executor, external ticketing/notification systems, Python `request_action` tool |

## 0. Decisions taken (change before code if you disagree)

| # | Decision | Value | Why |
|---|---|---|---|
| D1 | Roles | token decides role: `HUB_API_TOKEN`→agent, `HUB_OPERATOR_TOKEN`→operator, `HUB_ADMIN_TOKEN`→admin | ADR-0019. Real users are M10; the gate must not wait for them |
| D2 | Auto-approval | **none in V1**, including `low` risk | `07` §2 allows it only where nothing can change slot/reservation state, and V1 has no external effect system to be low-risk *towards* |
| D3 | Executor | runs in-request right after an approval decision | One deployable, no queue. arq/worker is M8; the claim is already conditional so a worker can replace the call site |
| D4 | Idempotency | `unique (tenant_id, idempotency_key)`; a replay returns the first row, a different ask under the same key is `idempotency_key_reused` | 07 §7. Reusing a key must not silently retarget an approved action |
| D5 | Expiry | 15 min default, clamped to 60 s–60 min, re-checked at execution | 07 §7 |
| D6 | Verification | `BLOCK_SLOT`/`UNBLOCK_SLOT`/`ADJUST_RESERVATION` read the row back; low-risk types verify the recorded result | 07 §8. Failed verification marks `failed`, it never reports success |
| D7 | Low-risk effects | recorded in `result` + audit, no outbound call | There is no ticket or notification system in this repository; inventing one would be a new dependency (rule 6) |
| D8 | Incident coupling | **not wired**: an action may reference `incident_id`, but the incident status is not moved to `awaiting_approval` | Keeps M7 additive to the M4 lifecycle; see gaps |

## 1. Checklist

### Schema (`migrations/0006_actions.sql`)

- [x] `core.action_request` — catalog type, catalog-derived risk, target, parameters, requester, status, idempotency key, expiry, result
- [x] `core.action_approval` — one row per action (`unique (action_id)`), role restricted to `operator`/`admin`, decision note, evidence hash
- [x] `core.audit_log` — append-only, indexed by tenant/time and target
- [x] `expires_at > created_at` as a table constraint

### Policy gate (`src/actions.rs`)

- [x] Type must be in `CATALOG`; risk and target type come from the catalog, never the body
- [x] Parameters are typed and ranged per type; `BLOCK_SLOT` takes none, so a `{ "sql": … }` payload is refused
- [x] Target must exist; its `tenant_id` becomes the action's tenant (no tenant from input)
- [x] Agent may create; only `operator`/`admin` may decide — checked in the route, in `decide`, and by a `CHECK` constraint
- [x] Expiry re-checked at execution

### Lifecycle

- [x] `pending_approval → approved → executing → completed | failed`, plus `rejected`, `expired`, `cancelled`
- [x] Execution claim is a conditional `UPDATE … where status = 'approved'`, so two executors cannot both proceed
- [x] Apply, audit and verify happen in one transaction
- [x] Target changed after approval → `failed` with `reason: target_state_changed`, no partial state
- [x] Every step writes `core.audit_log` (`action.requested/approved/rejected/cancelled/expired/completed/failed`)

### Routes (`src/api/actions.rs`)

- [x] `POST /v1/agent/actions`, `GET /v1/actions`, `GET /v1/actions/{id}`, `POST /v1/actions/{id}/decision`, `POST /v1/actions/{id}/cancel`
- [x] Typed error codes only (`not_allowed`, `already_decided`, `action_expired`, `target_not_found`, …)
- [x] A decision response carries the final action row, so a caller need not poll

## 2. Gates run

| Check | Result |
|---|---|
| `TEST_DATABASE_URL=…hubtest_actions cargo test -p devicehub-hub --test actions` | **1 passed** (covers all cases below) |
| `TEST_DATABASE_URL=…hubtest_regress cargo test -p devicehub-hub` | 5 DB suites + doc tests pass, no regressions |
| `cargo clippy -p devicehub-hub --all-targets` | clean |
| `cargo fmt --check` | clean |
| Live HTTP smoke (`./target/debug/api` on :8099, real Postgres) | see below |

Exit criteria:

- **No execution without a decision row** — a direct `actions::execute` on a
  pending request is a no-op; the test asserts the slot is still `active` and
  `action.completed` has zero audit rows.
- **Duplicate approval does not double-execute** — second decision is
  `already_decided` (409 over HTTP), one approval row, one `action.completed`.
- **Target changed after approval fails safely** — `failed` with
  `target_state_changed`, no partial state, audited.
- **An agent can never approve** — 403 `not_allowed` over HTTP, `NotAllowed` at
  module level, and the approval table cannot store an `agent` role.

Live smoke (`:8099`, seeded bench database):

```
POST /v1/agent/actions (agent token)      → 201, status=pending_approval, parameters={}
POST /v1/actions/{id}/decision (agent)    → 403 {"error":"not_allowed"}; slot still active
POST /v1/actions/{id}/decision (operator)  → 200 {"decision":"approved","status":"completed",…}
                                            slot.lifecycle = blocked
POST /v1/actions/{id}/decision (twice)    → 409 {"error":"already_decided"}
GET  /v1/actions (no token)               → 401
```

## 3. Run it

```bash
docker run -d --name devicehub-m7-pg -e POSTGRES_PASSWORD=pass -e POSTGRES_DB=hubtest \
  -p 55433:5432 postgres:16
cd apps/hub
TEST_DATABASE_URL="postgres://postgres:pass@127.0.0.1:55433/hubtest" cargo test -p devicehub-hub --test actions

HUB_DATABASE_URL="postgres://postgres:pass@127.0.0.1:55433/hubtest" \
HUB_API_TOKEN=agent-token HUB_OPERATOR_TOKEN=operator-token \
cargo run --bin api
```

Then, with a real slot id:

```bash
curl -X POST localhost:8080/v1/agent/actions -H "Authorization: Bearer agent-token" \
  -H 'content-type: application/json' \
  -d '{"type":"BLOCK_SLOT","target_id":"<slot-uuid>","rationale":"PARK-003","idempotency_key":"run-42-1"}'
curl -X POST localhost:8080/v1/actions/<id>/decision -H "Authorization: Bearer operator-token" \
  -H 'content-type: application/json' -d '{"decision":"approved","note":"checked camera"}'
```

## 4. Known gaps / carried forward

- **No approval UI.** The API is the interface; the Next.js queue is M9/M10 work.
- **Low-risk types record, they do not dispatch.** `CREATE_MAINTENANCE_TICKET`,
  `NOTIFY_OPERATOR` and `REQUEST_SENSOR_CHECK` write `result` and an audit row.
  Wiring a real ticket or notification service is a new dependency → ADR first.
- **`ADJUST_RESERVATION` only cancels.** Moving a booking needs the M2 overlap
  rules and is not offered.
- **No background executor.** `decide` still executes in-request (D3). M8 added
  `0007_action_attempts.sql` and `actions::reclaim_stale(...)` (audited
  `action.reclaimed`); the hub has no scheduler yet, so stale `executing` rows
  are reclaimed by operator/cron SQL until a hub worker exists.
- **Incident status is untouched** (D8): an incident with a pending action still
  reads `open`/`investigating`, and `incident_evidence.kind = 'action_outcome'`
  is not written yet.
- **The agent cannot request actions yet.** M6 returns `recommended_action` as
  data, and the MCP surface is read-only by ADR-0017; a `request_action` tool is a
  deliberate later decision, not an omission here.
- **No auto-approval, no two-person approval** (D2), both `07` §12 questions.

## 5. Deviation report

`07` §6 lists eight executor steps; all are implemented except the outcome
*event* (`parking.action.decided`), which waits for the M9 event bus — the audit
row is the record for now. `07` §9's five endpoints are all present. Nothing from
the Agentic Knowledge Base was touched; this phase is confined to the Rust hub
plus the shared settings crate, and the existing bearer-token behaviour is
unchanged for `HUB_API_TOKEN`.
