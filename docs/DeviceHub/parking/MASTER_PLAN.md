# Parking — master phase plan

| | |
|---|---|
| Status | Planning index; M0–M9 implemented, P1–P4 accepted, P5 in progress |
| Parent | [Parking README](README.md) |
| Detail | [09-roadmap](09-roadmap.md) |
| Rule | One phase = one branch = one coding agent |

This is the single control file for the next phases. Each phase is planned and
approved separately. Do not implement a later phase early.

## 1. Current state

| | |
|---|---|
| M0 | Telemetry plane live — done |
| M1 | Domain, data, events, MCP, agent, approval docs — drafted (uncommitted) |
| M2 | Booking engine — [implemented, gates pass](M2_BOOKING_ENGINE.md) |
| M3 | Event engine + simulator — [implemented, gates pass](M3_EVENTS_SIMULATOR.md) |
| M4 | Incident engine — [implemented, gates pass](M4_INCIDENT_ENGINE.md), 3 of 10 rules |
| M5 | Read-only MCP — [implemented, subset](M5_MCP_READ_ONLY.md), no `docs-mcp` |
| M6 | Investigator — [implemented, subset](M6_INVESTIGATOR.md), no eval set |
| M7 | Approval and actions — [implemented, subset](M7_APPROVAL_ACTIONS.md), no UI/worker |
| M8 | Durable workflows — [closed, manual gates passed](M8_DURABLE_WORKFLOWS.md) |
| M9 | Observability and evaluation — [closed, live DB gates passed](M9_OBSERVABILITY_EVAL.md) |
| Next | P5 / M10 — [production readiness](M10_PRODUCTION_READINESS.md); RLS, rate limiting, production secret guard, MQTT posture, secrets/CI, backup drill and web container implemented |
| P1 | Reservation prototype core — [implemented, gates pass](P1_RESERVATION_PROTOTYPE.md); M10 hardening paused for prototype completion |
| P2 | Reservation event contract — [implemented, gates pass](P2_RESERVATION_EVENT_CONTRACT.md) |
| P3 | User prototype — [complete](P3_USER_PROTOTYPE.md); UI, outbox dispatcher and domain SSE wired |
| P4 | System design closure — [accepted](P4_SYSTEM_DESIGN_CLOSURE.md); state machine, events, auth/tenant model, invariants and sequence diagrams |
| P5 | Production hardening — [in progress](M10_PRODUCTION_READINESS.md); RLS, rate limiting, production secret guard, MQTT posture, secrets/CI, backup drill and web container implemented; [runbook](PRODUCTION_RUNBOOK.md) |

## 2. How to run this with coding agents

1. Pick **one** phase.
2. Create a branch/worktree: `feat/parking-m<N>-<name>`.
3. Give the agent: `AGENTS.md` + this file + the phase doc + relevant ADRs.
4. Agent implements only the allowed paths.
5. Agent runs focused tests and reports evidence.
6. You review the gate.
7. Only then start the next phase.

### Phase contract (copy into each task)

```text
Phase: M<N> — <name>
Goal: <one sentence>
Allowed paths: <exact folders/files>
Deliverables: <3–6 bullets>
Exit gate: <measurable checks>
Decide first: <open choices for this phase>
Out of scope: <what must not be touched>
Stop: report diff, tests, risks, open questions
```

### Parallel work

| Safe to parallelize | Not safe |
|---|---|
| Docs per phase | Two agents editing the same migration |
| Read-only tests | Two agents changing one schema |
| UI mockups after API contract | Agent + approval executor at once |
| Eval dataset design | Two agents changing the same state machine |

Keep one **schema owner** at a time.

## 3. Phase summary

| Phase | Goal | Exit gate |
|---|---|---|
| **M2** | Booking engine | 50 concurrent bookings → one winner |
| **M3** | Events + simulator | 200 slots drive state, no duplicates |
| **M4** | Incidents | Fault scenarios → one incident each |
| **M5** | Read-only MCP | Independent client calls every tool |
| **M6** | Investigator + RAG | Cited report for reference incident |
| **M7** | Approval + actions | No execution without a decision row |
| **M8** | Durable workflows | Kill worker → resume → one report |
| **M9** | Observability + eval | SLOs measured; 50 scenarios pass |
| **M10** | Production readiness | End-to-end demo + known limits |
| **P1** | Reservation prototype core | Read back, logical projection and atomic reservation event pass |
| **P2** | Reservation event contract | Atomic outbox events and claim/retry contract pass |
| **P3** | User prototype | Availability, booking, status, operator UI, outbox dispatcher and domain SSE pass build and DB gates |
| **P4** | System design closure | State machine, event catalog, tenant/user/auth model, invariants and sequence diagrams agree with the code and migrations |

## 4. Phase details

### M2 — Booking engine

Detail: [M2_BOOKING_ENGINE](M2_BOOKING_ENGINE.md).

- Lot, zone, slot, sensor-channel mapping.
- Hold → confirm → cancel → expire; check-in/out.
- Exclusion constraint, row locks, idempotency keys.
- Availability API.

**Decide first:** hold TTL, check-in grace and no-show grace are closed in P4;
driver role scope remains post-P5.

**Exit:** 50 concurrent attempts on one slot produce one confirmation; expired hold
cannot be confirmed; duplicate request returns the same reservation.

### M3 — Event engine and simulator

Detail: [M3_EVENTS_SIMULATOR](M3_EVENTS_SIMULATOR.md).

- Telemetry → device/channel → slot mapping.
- Debounce, physical transitions, `parking.slot_event`.
- Compare-and-set on `slot_state.version`.
- 200-slot simulator with disconnects, duplicates, delay, faults.

**Decide first:** debounce N/T, simulator rate, late-frame window.

**Exit:** synthetic fleet changes state correctly; late frames do not rewind;
duplicate frames do not duplicate events.

### M4 — Incident engine

Detail: [M4_INCIDENT_ENGINE](M4_INCIDENT_ENGINE.md).

- `core.incident` + `core.incident_evidence`, dedupe by active partial unique index.
- V1 rules: `PARK-003` unreserved occupancy, `PARK-005` sensor offline, `PARK-006` flapping.
- Lifecycle `open` → `resolved` with a recorded resolution; sweep closes ended conditions.
- Incident API (list, detail + evidence, resolve). SSE deferred.

**Decide first:** cooldowns, evidence window, which rules are V1.

**Exit:** each fault scenario opens exactly one incident; resolution is explicit;
no duplicate active incident.

Status: [implemented, gates pass](M4_INCIDENT_ENGINE.md); 3 of 10 rules, no SSE.

### M5 — Read-only MCP

Detail: [M5_MCP_READ_ONLY](M5_MCP_READ_ONLY.md), [ADR-0018](../adr/0018-python-mcp-servers-over-hub-http.md).

- `iot-mcp`, `parking-mcp` in Python over hub HTTP (`docs-mcp` deferred: no docs
  endpoint exists to call).
- Typed tools, response envelope, limits, errors.
- Per-run scoped token; tenant from the token, never from tool input.
- Independent client test.

**Decide first:** stdio vs streamable HTTP; one process or three.

**Exit:** every tool lists and calls; cross-tenant returns `NOT_FOUND`; no write
tool exists.

Status: [implemented, subset](M5_MCP_READ_ONLY.md); stdio, 8 tools, `docs-mcp`
deferred, tenant isolation is delegated to deployment.

### M6 — Investigator and RAG

Detail: [M6_INVESTIGATOR](M6_INVESTIGATOR.md).

- One LangGraph graph with budgets.
- MCP evidence + manual/postmortem retrieval.
- Structured report, citation validator, degraded mode.
- Reference evaluation set.

**Decide first:** `apps/agent` vs `apps/api/src/devicehub`; model tier.

**Exit:** reference incident report cites a slot event and a doc chunk; unsafe
action requests = 0; model outage returns a valid degraded report.

Status: [implemented, subset](M6_INVESTIGATOR.md); in-process only (no route,
no persistence), 13 gates pass, evaluation dataset deferred.

### M7 — Approval and controlled actions

Detail: [M7_APPROVAL_ACTIONS](M7_APPROVAL_ACTIONS.md), [ADR-0019](../adr/0019-role-bearing-demo-tokens.md).

- `core.action_request` + `core.action_approval`.
- Action catalog, risk tiers, policy gate.
- Operator approve/reject; executor; verification; audit.

**Decide first:** low-risk auto-approval, two-person approval, expiry window.

**Exit:** no execution without a decision row; duplicate approval does not
double-execute; target change after approval fails safely.

Status: [implemented, subset](M7_APPROVAL_ACTIONS.md); 6 catalog types, decision
by operator token, in-request executor, no approval UI, no background worker.

### M8 — Durable workflows

Detail: [m8/PLAN.md](m8/PLAN.md) · [m8/TODO.md](m8/TODO.md) · [M8_DURABLE_WORKFLOWS.md](M8_DURABLE_WORKFLOWS.md)

- arq job per investigation; Postgres checkpoints.
- Leases, retries, cancellation, parked approval wait + cron outcome patch.
- One report per run.

**Decide first:** arq vs Postgres job table if arq cannot hold long runs.

**Exit:** kill worker mid-run → resume → one report; approval wait survives restart.

Status: **closed** — kill/restart and approval-restart gates passed on the live
stack; four durability bugs found by those gates were fixed and unit-tested.

### M9 — Observability and evaluation

Detail: [m9/PLAN.md](m9/PLAN.md) · [M9_OBSERVABILITY_EVAL.md](M9_OBSERVABILITY_EVAL.md)

- Langfuse trace per run with tool and model spans (existing Logfire wiring).
- Run metrics: tool calls, duration, degraded, citation validity, trace id.
- SLO snapshot from `investigation_runs` timestamps.
- 50-case deterministic eval matrix; no unsafe action risk downgrade.
- Multi-agent decision: keep one investigator (no measured gain).

**Decide first:** trace backend, trace retention, eval labeling rules.

**Exit:** SLOs measured; no uncited claim survives the eval; no consequential
action is downgraded; multi-agent decision documented (keep one agent unless
measured gain).

Status: **closed** — [M9_OBSERVABILITY_EVAL.md](M9_OBSERVABILITY_EVAL.md);
50-case eval passes, live Alembic heads are clean, and live p95 is 29.537 s
(≤ 60 s) on a warm run. Multi-agent remains deferred pending measured gain.

### M10 — Production readiness

Detail: [M10_PRODUCTION_READINESS](M10_PRODUCTION_READINESS.md).

- Per-device MQTT credentials and ACLs.
- RLS and cross-tenant tests.
- Rate limits, secrets, CI/CD.
- Architecture, sequence diagrams, demo, limitations.

**Decide first:** always-on host, tenant model, backup/restore.

M10 choices (2026-11-29): no new cloud host; local Docker Compose backend;
single seeded tenant; local Postgres volume + `pg_dump`/`pg_restore`, Neon PITR
for existing cloud. Full production hardening remains deferred; see M10 record.

**Exit:** end-to-end demo; security checklist passes; known limits documented.

## 5. Cross-phase rules

1. Reuse `core.*`; add `parking.*`. No duplicate device/telemetry/incident models.
2. One writer per table. Python never writes Rust tables.
3. MCP is read-only. Actions go through Rust + human approval.
4. No LLM in thresholds, state transitions or approvals.
5. Every phase ends with tests and a short report.
6. No opportunistic refactors outside the phase.
7. Knowledge Base stays independently demonstrable.

## 6. Handoff report template

```text
Phase: M<N>
Branch:
Commit:
Changed:
Tests run:
Gate evidence:
Known gaps:
Decisions needed:
Next phase ready? yes/no
```

## 7. Decision log

| Phase | Decision | Date | ADR |
|---|---|---|---|
| M2 | Hold TTL 10 min, 15 min check-in/grace, exclusion constraint over app checks | 2026-11-24 | — |
| M3 | Debounce 3 samples, 30 s lateness, counters in memory (`shortcut:`), no `calibration` table | 2026-11-25 | — |
| M4 | 3 V1 rules, rules after commit + heartbeat sweep, active partial unique dedupe, machine `fixed` closure, no SSE | 2026-11-25 | — |
| M5 | Python MCP servers over hub HTTP, stdio, token scopes gate tool registration, `docs-mcp` deferred | 2026-11-25 | [0018](../adr/0018-python-mcp-servers-over-hub-http.md) |
| M6 | In-process investigator, report is data (no persistence/route), allowlist inside the invoker, uncited causes become unknowns, no eval set | 2026-11-25 | — |
| M7 | Role from presented token (fail closed), no auto-approval, in-request executor with conditional claim, low-risk types record only, incident status untouched | 2026-11-25 | [0019](../adr/0019-role-bearing-demo-tokens.md) |
| M8 | simple approval-wait cron patch (no interrupt) | 2026-11-28 | — |
| M9 | reuse Langfuse/Logfire, metrics on the run row, 50-case faked eval, one SQL SLO, keep one agent | 2026-11-28 | — |
| M10 | | | |
| P1 | Reservation reads, optional vehicle, past-start guard, coarse logical projection, atomic local reservation events; `ADJUST_RESERVATION` cancellation-only | 2026-12-02 | — |
| P2 | One `core.outbox`; atomic reservation/action events; claim/lease/retry contract; dispatcher/SSE wiring deferred to P3 | 2026-12-02 | — |
| P3 | Separate `features/parking` UI; same-origin proxies; server-only operator token; dispatcher plus dedicated outbox-cursor SSE, polling fallback | 2026-12-09 | — |

## 8. Stop conditions

Stop and ask when:

- A migration would change or drop existing data.
- A phase needs a new dependency without an ADR.
- A phase would touch the Knowledge Base.
- A gate cannot be measured.
- Two phases would edit the same schema at once.

## 9. Prototype completion track (inserted before M10 hardening)

M10 production hardening is paused so the prototype can become usable end to
end. This track is additive to M0–M10; it does not delete or rewrite any phase
record.

| Phase | Goal | Detail |
|---|---|---|
| **P1** | Reservation prototype core: read APIs, stable schema, vehicle field, past-time guard, logical slot projection, atomic reservation events | [P1_RESERVATION_PROTOTYPE](P1_RESERVATION_PROTOTYPE.md) |
| **P2** | Reservation event contract: `core.outbox`, `parking.reservation.*`, `parking.action.*`, claim/lease/retry, dispatch/SSE decision | [P2_RESERVATION_EVENT_CONTRACT](P2_RESERVATION_EVENT_CONTRACT.md) |
| **P3** | User prototype: parking availability page, hold/confirm/cancel, reservation status, operator incident/approval view — [P3_USER_PROTOTYPE](P3_USER_PROTOTYPE.md) | Complete: UI, outbox dispatcher, domain SSE and live smoke pass |
| **P4** | System design closure: final state machine, event catalog, tenant/user/auth model, invariants, sequence diagrams — [P4_SYSTEM_DESIGN_CLOSURE](P4_SYSTEM_DESIGN_CLOSURE.md) | Complete for review |
| **P5** | Resume M10 production hardening: RLS, production MQTT, rate limits, secrets, CI/CD, backup verification | In progress — RLS/tenant context, outbox guardrails and rate limiting done; remaining items tracked in M10 |

P1 and P2 share the existing working tree. They preserve the M2 API shape
additively: existing `POST /v1/parking/reservations` and transition routes keep
working, and existing M2–M10 documents are not modified destructively.

P4 is design-only and does not start P5. It closes the state-machine, event,
tenant/user/auth, invariant and sequence-diagram questions against the code and
migrations. P5 remains the M10 hardening phase and needs explicit acceptance.
