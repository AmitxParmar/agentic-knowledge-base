# Roadmap — parking milestones

| | |
|---|---|
| Status | P1–P4 accepted; P5 / M10 in progress — RLS, outbox guardrails and rate limiting implemented |
| Parent | [Parking README](README.md) |
| Operating plan | [MASTER_PLAN](MASTER_PLAN.md) |
| Rule | Finish one milestone end to end before starting the next |

Existing DeviceHub slices stay `S0–S5`. Parking uses `M0–M10` to avoid the
phase-number collision in the original plan.

## 1. Milestones

| ID | Milestone | Deliverable | Accepted when |
|---|---|---|---|
| **M0** | Telemetry plane | Existing DeviceHub | Done: live board → hub → Neon → dashboard |
| **M1** | Domain and data | This doc set + migrations design | ERD, state machines, retention and RLS reviewed |
| **M2** | Booking engine | Lot/zone/slot CRUD, holds, reservations | 50 concurrent bookings → one winner |
| **M3** | Events and simulator | Slot transitions, debounce, 200-slot simulator | Synthetic fleet drives states without duplicate events |
| **M4** | Incident engine | 10 deterministic rules, lifecycle, evidence | Known faults open one incident each, no duplicates |
| **M5** | MCP read-only | IoT + parking servers (docs deferred) | Independent MCP client lists and calls every tool |
| **M6** | Investigator | One LangGraph agent + RAG + report (in-process) | Reference incident report cites event + doc chunk |
| **M7** | Approval and actions | Action catalog, decision API, audit (UI deferred) | No action executes without a decision row |
| **M8** | Durability | Queue, checkpoints, leases, resume | Done: kill/restart and approval-restart gates passed |
| **M9** | Observability and eval | Langfuse spans, run metrics, 50 scenarios | Done: live p95 29.537 s; 50 scenarios pass |
| **M10** | Production readiness | Security, CI/CD, docs, demo | **In progress** — local-Docker slice; RLS, rate limits, production secret guard, MQTT posture, secrets/CI, backup drill and web container implemented |
| **P1** | Reservation prototype core | Read APIs, logical slot projection, atomic reservation event | Implemented — gates pass; see [P1 record](P1_RESERVATION_PROTOTYPE.md) |
| **P2** | Reservation event contract | `core.outbox`, reservation/action events, claim/retry | Implemented — gates pass; see [P2 record](P2_RESERVATION_EVENT_CONTRACT.md) |
| **P3** | User prototype | Availability, booking, reservation status, operator incidents/approvals | Complete — UI, dispatcher/domain SSE and live smoke pass; see [P3 record](P3_USER_PROTOTYPE.md) |
| **P4** | System design closure | Final state machine, event catalog, tenant/user/auth model, invariants, sequence diagrams | Accepted — design only; see [P4 record](P4_SYSTEM_DESIGN_CLOSURE.md) |
| **P5** | Production hardening | RLS, production MQTT, rate limits, secrets, CI/CD, backup verification | In progress — RLS, rate limits, production secret guard, MQTT posture, secrets/CI, backup drill and web container implemented; see [M10 record](M10_PRODUCTION_READINESS.md) and [runbook](PRODUCTION_RUNBOOK.md) |

## 2. Gates

| Gate | Blocks | Evidence required |
|---|---|---|
| **G1 Data** | M2 | Migration review, RLS test, no duplicate tables — **RLS implemented in P5; cross-tenant test passes** |
| **G2 Concurrency** | M3 | Exclusion constraint test under load |
| **G3 Determinism** | M5 | Rules fire without LLM; replay is stable |
| **G4 Tool safety** | M6 | MCP tools are read-only; scoped token test |
| **G5 Evidence** | M7 | Report cites IDs; no uncited claim |
| **G6 Approval** | M8 | Execution blocked without approval |
| **G7 Durability** | M9 | **Pass** — crash/restart test passed on live stack (see M8 record) |
| **G8 Evaluation** | Multi-agent | 50 scenarios pass; measurable gain still required before multi-agent |

## 3. Milestone detail

### M1 — Domain and data

- Accept product scope, domain model, data model, event contracts.
- Migration chain `0001`–`0009` reviewed: core/seed, parking, events, incidents,
  actions, P1 fields, and the P2 outbox.
- Add ADR-0016 (parking domain) and ADR-0017 (MCP read-only).
- No code changes.

### M2 — Booking engine

- `parking.lot`, `zone`, `slot`, `slot_sensor`, `lot_sensor`.
- Hold → confirm → cancel → expire.
- Check-in / check-out.
- Row locking, exclusion constraint, idempotency keys.
- Availability API.

### M3 — Events and simulator

Status: [implemented, gates pass](M3_EVENTS_SIMULATOR.md).

- Device → slot mapping and calibration.
- Debounce and physical transitions.
- 200-slot simulator with fault injection.
- Slot event log and state compare-and-set.
- No incidents yet.

### M4 — Incident engine

Status: [implemented, gates pass](M4_INCIDENT_ENGINE.md) — 3 of 10 rules, no SSE yet.

- Rules `PARK-003` (unreserved occupancy), `PARK-005` (sensor offline), `PARK-006` (flapping).
- Dedupe via active partial unique index; occurrences instead of duplicate rows.
- Severity fixed per rule; lifecycle, timeline, evidence capture.
- Incident API: list, detail, explicit resolve.
- Remaining rules need logical slot state / lot count sensors (M5+).

### M5 — MCP read-only

Status: [implemented, subset](M5_MCP_READ_ONLY.md) — `iot-mcp` + `parking-mcp`,
8 tools, stdio.

- ~~Three~~ Two servers with typed tools (`docs-mcp` needs a docs endpoint first).
- Per-run scoped tokens; scopes decide which tools even exist.
- Timeouts, limits, error codes, response envelope.
- Independent client test (16 tests) + stdio smoke.
- No write tools.

### M6 — Investigator

- Single LangGraph graph with budgets.
- MCP tools + RAG over manuals and past incidents.
- Structured report schema.
- Degraded deterministic mode.
- Evaluation seed set.

Status: [implemented, subset](M6_INVESTIGATOR.md) — graph, citation validator,
degraded mode and allowlist in place; evaluation seed set deferred, nothing
persisted or exposed yet.

### M7 — Approval and actions

- `core.action_request` + `core.action_approval`.
- Risk tiers and policy gate.
- Operator approve/reject.
- Execution, verification, audit.
- No agent execution path.

Status: [implemented, subset](M7_APPROVAL_ACTIONS.md) — catalog, policy gate,
operator/token decisions, conditional-claim execution and audit in the Rust hub;
approval UI and a background executor are deferred.

### M8 — Durability

- arq job per investigation.
- LangGraph Postgres checkpoints.
- Leases, retries, cancellation.
- Parked approval wait + cron outcome patch.
- Idempotent report write.

Plan: [m8/PLAN.md](m8/PLAN.md) · Tasks: [m8/TODO.md](m8/TODO.md) · Record: [M8_DURABLE_WORKFLOWS.md](M8_DURABLE_WORKFLOWS.md).
Status: [closed](M8_DURABLE_WORKFLOWS.md) — manual kill/restart and approval-restart
gates passed on the live stack; four gate-found bugs fixed.

### M9 — Observability and evaluation

- Langfuse trace per investigation with tool/model spans (existing Logfire wiring).
- Run metrics: tool calls, duration, degraded, citation validity, trace id.
- SLO snapshot from run timestamps; no separate metrics store.
- 50-case deterministic eval matrix (5 rules × 5 model behaviours × 2 doc states).
- No OTel collector/Grafana in this slice; chaos remains the M8 restart tests.

Status: [closed](M9_OBSERVABILITY_EVAL.md) — code and eval gates pass; live
Alembic head is `b5e8d2f4c9a1` and live p95 is 29.537 s (≤ 60 s). Multi-agent
deferred pending measured gain.

### M10 — Production readiness

- Device credentials and broker ACLs.
- Tenant isolation tests.
- Rate limits and secrets.
- CI/CD and deployment docs.
- Architecture, sequence and demo artifacts.

**Decide first:** always-on host, tenant model, backup/restore. Choices and thin
local-Docker slice: [M10_PRODUCTION_READINESS](M10_PRODUCTION_READINESS.md).

## 4. Mapping from the original 11 phases

| Original | New |
|---|---|
| Phase 1 | M1 |
| Phase 2 | M2 |
| Phase 3 | M3 |
| Phase 4 | M4 |
| Phase 5 | M5 |
| Phase 6 | M6 |
| Phase 7 | M8 gate (multi-agent optional) |
| Phase 8 | M7 |
| Phase 9 | M8 |
| Phase 10 | M9 |
| Phase 11 | M10 |

## 5. Explicitly not in V1

- Payments, billing, invoicing.
- ANPR, RFID, cameras, barrier control.
- Mobile apps, SSO, public signup.
- Kubernetes, multi-region.
- ClickHouse before a measured PostgreSQL limit.
- Multi-agent before G8.
- LLM writes to slot, reservation, threshold or approval state.

## 6. Authorization

This roadmap is documentation. No milestone is authorized for implementation
until its scope and acceptance criteria are reviewed and approved.

## 7. Prototype completion track (P1–P5)

The M10 hardening checklist remains valid, but it is paused while the prototype
is completed. These phases are inserted before resuming M10 and do not replace
M0–M10.

| Phase | Outcome |
|---|---|
| **P1** | Reservation prototype core: read APIs, stable response shape, optional vehicle, past-time guard, logical slot projection, atomic reservation/slot events |
| **P2** | Reservation event contract: `core.outbox`, `parking.reservation.*`, action outcome events, claim/retry; [dispatcher/SSE wiring](P2_RESERVATION_EVENT_CONTRACT.md) completed in P3 |
| **P3** | User prototype: parking availability page, booking flow, reservation status, basic operator incident/approval view, worker dispatcher, `/v1/parking/stream` ([record](P3_USER_PROTOTYPE.md)) |
| **P4** | System design closure: final state machine, event catalog, tenant/user/auth model, invariants, sequence diagrams — [P4 record](P4_SYSTEM_DESIGN_CLOSURE.md) |
| **P5** | Resume M10 production hardening |

P1, P2 and P3 are implemented. P3 is verified by typecheck, lint, production
build, Rust DB gates, and a live dispatcher/SSE smoke. P4 is accepted and
reconciles the state machine, event envelope, tenant/user/auth model,
invariants and sequence diagrams with the code. P5 started after explicit user
authorization ("continue hardening"); RLS, rate limiting, MQTT posture,
secrets/CI, the backup drill and the web container are implemented and
documented in the [runbook](PRODUCTION_RUNBOOK.md). Remaining P5 work
(real auth, deployment TLS/certs, off-host backups, measured IR thresholds) is tracked in the [M10 record](M10_PRODUCTION_READINESS.md).
