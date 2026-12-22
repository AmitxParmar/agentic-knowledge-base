# Parking Operations & Intelligence Platform (POIP)

A first-class parking domain built **on top of** the existing DeviceHub infrastructure.
It is a new product line, not a feature toggle inside the bench-robot demo.

| | |
|---|---|
| Status | P1–P4 accepted; P5 / M10 hardening in progress — RLS and outbox guardrails implemented |
| Parent | [DeviceHub AI](../README.md) |
| Domain | Parking reservations, slot occupancy, incidents, agentic investigation |
| Reuses | Rust hub, MQTT ingest, Neon Postgres, SSE, Next.js dashboard, Python KB/RAG |
| Rule | Rust owns truth and safety · Python owns reasoning · Next.js owns presentation |

## 1. Why this exists

The bench robot proves telemetry, ingest and device truth. Parking adds the missing
business layer: **reservations that can conflict**, **occupancy that can disagree with
reservations**, and **incidents worth investigating**.

That gives real material for:

- PostgreSQL transactions, exclusion constraints and row locking.
- Event-driven state transitions and reconciliation.
- Deterministic incident rules before any LLM.
- Read-only MCP tools over independently owned services.
- One bounded investigator agent with evidence and citations.
- Human approval before any consequential write.

## 2. V1 boundary (enforced)

| Area | V1 |
|---|---|
| Real hardware | 3 IR channels + 1 entrance ultrasonic `[HW-TBD]` placement |
| Real slots | 3 bench slots, one IR channel per slot (to verify) |
| Simulated slots | 200 target, 500 stretch after benchmark |
| Tenancy | Single deployment; `tenant_id` + RLS from day one |
| Vehicle identity | Not detected. Reservation mismatch only; no ANPR/RFID |
| Payments / billing | Out of scope |
| Mobile app / SSO | Out of scope |
| Agent | One investigator; multi-agent only after evaluation gate |
| MCP | Read-only tools; consequential writes via Rust + approval |
| Storage | PostgreSQL hot telemetry 48 h; slot events 365 d; evidence pinned |
| ClickHouse | Deferred until a measured PostgreSQL limit (ADR-0004) |
| Always-on | Required from M4; free-tier sleep is demo-only before that |

## 3. Architecture

```mermaid
flowchart LR
  IR[3 IR channels] --> BR[Rust bridge]
  US[Entrance ultrasonic] --> BR
  BR -->|MQTT TLS| MQ[EMQX]
  MQ --> HUB[Rust hub]
  HUB --> PG[(Neon PostgreSQL)]
  HUB -->|SSE| WEB[Next.js dashboard]
  SIM[Simulator 200 slots] -->|MQTT| MQ
  AG[Python investigator] -->|read-only MCP| MCP[MCP servers]
  MCP -->|REST| HUB
  AG -->|RAG| DOC[(docs.*)]
  AG -->|request action| HUB
  HUB -->|approval| WEB
```

## 4. Document map

| # | Document | Covers |
|---|---|---|
| — | [Master phase plan](MASTER_PLAN.md) | **Start here.** Per-phase contracts for coding agents |
| 01 | [Product scope](01-product-scope.md) | Goals, personas, V1 in/out, acceptance |
| 02 | [Domain model](02-domain-model.md) | Entities, ERD, state machines, invariants |
| 03 | [Data model](03-data-model.md) | Reuse `core.*`, add `parking.*`, retention |
| 04 | [Events and incidents](04-events-and-incidents.md) | Event contracts, rules, incident lifecycle |
| 05 | [MCP and tools](05-mcp-and-tools.md) | Server boundaries, tool catalog, auth |
| 06 | [Investigator agent](06-investigator-agent.md) | Single agent, RAG, report schema, budgets |
| 07 | [Approval and actions](07-approval-and-actions.md) | Action catalog, risk, human approval, audit |
| 08 | [Durability and observability](08-durability-and-observability.md) | Queue, checkpoints, traces, SLOs, chaos |
| 09 | [Roadmap](09-roadmap.md) | Milestones M0–M10 and gates |
| 10 | [Security and tenancy](10-security-and-tenancy.md) | Authn/authz, RLS, MQTT, prompt injection |
| — | [Agentic AI implementation plan](AGENTIC_AI_IMPLEMENTATION_PLAN.md) | Complete backend plan |
| P1 | [Reservation prototype core](P1_RESERVATION_PROTOTYPE.md) | Prototype-completion phase inserted before M10 hardening |
| P2 | [Reservation event contract](P2_RESERVATION_EVENT_CONTRACT.md) | Outbox, domain events, claim/retry contract |
| P3 | [User prototype](P3_USER_PROTOTYPE.md) | Availability, booking, reservation status, operator incidents/approvals |
| P4 | [System design closure](P4_SYSTEM_DESIGN_CLOSURE.md) | Final state machine, event catalog, tenant/user/auth model, invariants, sequence diagrams |
| P5 | [Production readiness](M10_PRODUCTION_READINESS.md) · [runbook](PRODUCTION_RUNBOOK.md) | Hardening: RLS, MQTT posture, secrets/CI, backup drill, containerized web |

## 5. Milestones

Existing DeviceHub slices `S0–S5` stay valid. Parking uses separate milestones
to avoid the phase-number collision.

| Milestone | Outcome |
|---|---|
| M0 | Existing telemetry plane (done) |
| M1 | Domain, data and scope docs accepted |
| M2 | Booking engine with concurrency safety |
| M3 | Event engine + simulator |
| M4 | Deterministic incidents |
| M5 | Read-only MCP servers |
| M6 | Single investigator + RAG |
| M7 | Approval + controlled actions |
| M8 | Durable workflows (implemented, manual gates pending) |
| M9 | Observability and evaluation ([implemented, thin](M9_OBSERVABILITY_EVAL.md)) |
| M10 | Production readiness and portfolio (hardening resumes as P5 after P4 acceptance) |
| P1 | Reservation prototype core (implemented) |
| P2 | Reservation event contract (implemented) |
| P3 | User prototype (complete: UI, dispatcher and domain SSE) |
| P4 | System design closure (complete for review; design only) |

## 6. Non-negotiables

1. Reuse `core.*`; never duplicate devices, telemetry or incidents.
2. No LLM in thresholds, slot state, or approval decisions.
3. Agent reads evidence only through Rust APIs or MCP wrappers.
4. Every consequential action is human-approved, idempotent and audited.
5. No real-lot claim beyond hardware that actually exists.
6. Knowledge Base stays independently demonstrable.
