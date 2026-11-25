# Agentic AI implementation plan — parking backend

| | |
|---|---|
| Status | Draft for review |
| Parent | [Parking README](README.md) |
| Scope | Backend agentic system only (Python + Rust boundary) |
| Rule | One agent · read-only tools · cited evidence · human approval for writes |

This is the complete backend plan for the agentic layer. Product scope, data model,
events and UI are separate documents.

## 1. Components

```text
┌────────────────────────── Rust (truth + safety) ──────────────────────────┐
│ hub-api       REST, SSE, policy gate, action executor, audit               │
│ hub-worker    MQTT ingest, slot state, rules, outbox                       │
│ Postgres      core.*, parking.*                                            │
└────────────────────────────────────────────────────────────────────────────┘
                ▲ REST (scoped token)          ▲ REST (action request)
                │                              │
┌───────────────┴──────────────┐   ┌───────────┴───────────────────────────┐
│ Python agent-service         │   │ Python MCP servers                    │
│ LangGraph investigator       │──▶│ iot-mcp · parking-mcp · docs-mcp      │
│ checkpoints · RAG · reports  │   │ read-only adapters over Rust APIs     │
└───────────────┬──────────────┘   └───────────────────────────────────────┘
                │ SQL
        agent.* · docs.*
```

The agent service is **new**. The existing Knowledge Base API is reused for
retrieval primitives, not treated as the parking investigator.

## 2. Responsibilities

| Component | Owns | Must not |
|---|---|---|
| `hub-worker` | ingest, state, rules, incidents, outbox | call an LLM |
| `hub-api` | auth, policy, actions, SSE, audit | let the agent write |
| `agent-service` | graph, tools, prompts, RAG, reports | read `core.*`/`parking.*` |
| `iot-mcp` | device/sensor reads | change telemetry |
| `parking-mcp` | lot/slot/reservation reads | change reservations |
| `docs-mcp` | manual and incident retrieval | answer without citations |
| `web` | presentation, approval UI | hold business rules or secrets |

## 3. End-to-end investigation flow

```text
1. Rule opens incident (Rust)
2. Outbox row → SSE + job enqueue
3. Worker claims job, creates agent.run
4. Graph loads incident + scoped token
5. IoT tools: device health, sensor window
6. Parking tools: slot state, reservations, events
7. Docs tools: manuals, SOPs, past incidents
8. Model proposes hypotheses
9. Verifier checks citations + contradictions
10. Report written; evidence linked
11. Optional action request → policy gate
12. Operator approves/rejects
13. Executor applies + verifies + audits
14. Incident resolved/closed
```

Every step is checkpointed. A crash resumes at the last completed node.

## 4. Tool layer

### 4.1 Tool contract

- Typed input schema (JSON Schema, generated from Python models).
- One response envelope: `data`, `evidence_ids`, `as_of`, `truncated`, `next_cursor`.
- Typed errors: `INVALID_ARGUMENT`, `NOT_FOUND`, `FORBIDDEN`, `RATE_LIMITED`,
  `TIMEOUT`, `UPSTREAM_ERROR`.
- Server-side limits: 24 h range, 200 rows/page, 5 s timeout, 12 calls/run.

### 4.2 Tool boundaries

| Tool group | Server | Read-only |
|---|---|---|
| Device health, sensor history, physical occupancy | `iot-mcp` | yes |
| Slot state, reservations, occupancy summary, events | `parking-mcp` | yes |
| Manuals, procedures, past incidents | `docs-mcp` | yes |
| Action request | `hub-api` (not MCP) | no, approval-gated |

### 4.3 Why actions are not MCP tools

A model-selected write tool is one prompt injection away from an unsafe write.
Actions go through a separate endpoint with:

- fixed catalog
- typed parameters
- risk tier
- policy gate
- human decision
- idempotent executor
- audit

## 5. RAG design

### 5.1 Corpus

| Source | Example |
|---|---|
| Sensor manuals | HC-SR04 range behavior, IR calibration |
| Wiring notes | Pin map, voltage, `[HW-TBD]` items |
| Maintenance SOPs | Cleaning, recalibration, replacement |
| Past incidents | Postmortems with resolution |
| Lot rules | Grace periods, blocked-slot policy |

### 5.2 Pipeline

```text
document → parse → chunk 500–800 tokens → embed → index
query → rewrite? → BM25 + vector → rerank → top 8 → citations
```

- Store in `docs.document`, `docs.chunk`, `docs.embedding`.
- Filter by tenant and device/sensor model.
- Reject chunks below the score threshold.
- Always return `document_id`, `chunk_id`, `quote`.

### 5.3 What is not embedded

Telemetry frames, slot state and reservations. Those are exact rows with IDs.
Embedding them would make citations weaker and answers less auditable.

## 6. Agent graph

```text
load_incident
  → collect_device_evidence
  → collect_parking_evidence
  → retrieve_docs
  → hypothesize
  → verify_evidence
  → compose_report
  → request_action? (optional)
  → finalize
```

| Property | Value |
|---|---|
| Framework | LangGraph |
| Checkpointer | PostgreSQL |
| Thread ID | `investigation:{incident_id}` |
| Max tool calls | 12 |
| Max hypotheses | 3 |
| Hard deadline | 60 s |
| Model access | `model_gateway.py` only |
| Output | JSON report + evidence IDs |

### 6.1 Verification node

Rejects a claim when:

- it cites an unknown evidence ID
- it cites a doc chunk outside the retrieved set
- it contradicts a newer slot event
- it infers a cause the rules already excluded

Rejected claims move to `unknowns` or are dropped.

### 6.2 Structured output

The model returns JSON matching the report schema. Invalid JSON triggers one repair
attempt, then degraded mode. No free-text report is accepted.

## 7. Report contract

Required fields:

- `incident_id`
- `summary`
- `symptoms`
- `evidence[]`
- `root_causes[]` with `confidence`, `supporting`, `contradicting`
- `recommended_action` or `null`
- `confidence`
- `unknowns[]`
- `model`, `prompt_version`

Enforced by Pydantic + JSON Schema. Persisted in `agent.run.report`.

## 8. Model gateway

- All calls go through `src/shared/model_gateway.py`.
- No Groq/OpenRouter/OpenAI SDK in feature code.
- Fallback chain is owned by the gateway.
- Temperature and token limits are policy values.
- Every call records model, prompt version, tokens and latency.
- Prompt text is never shown to the client.

## 9. Degraded mode

Triggers:

- model outage
- timeout
- invalid JSON twice
- budget exhausted

Behaviour:

1. Build a deterministic report from collected evidence.
2. Set `degraded: true` and `confidence: null`.
3. State what could not be determined.
4. Never invent a cause.
5. Keep the incident actionable.

## 10. Durable execution

| Concern | Choice |
|---|---|
| Job queue | Existing arq/Redis |
| Workflow state | LangGraph Postgres checkpoints |
| Event delivery | `core.outbox` |
| Claim | Row lock + lease |
| Idempotency | `investigate:{incident_id}:{attempt}` |
| Resume | After approval, crash, or timeout |
| Duplicate prevention | One active run per incident |

No second queue, no second scheduler, no in-memory-only state.

## 11. Human approval

```text
agent → POST /v1/agent/actions
      → policy gate
      → pending_approval
      → operator approves/rejects
      → executor applies
      → verify + audit
```

The agent cannot call decision or execution endpoints. Approval requires
`operator` or `admin`. Every step is audited.

## 12. Observability

| Layer | Signal |
|---|---|
| Ingest | accepted/rejected, lag |
| State | transitions, debounce, unknown |
| Rules | opened, deduped, resolved |
| Tools | latency, errors, truncation |
| Model | tokens, cost, latency, fallback |
| Graph | node duration, retries, resume |
| Actions | pending, decision time, execution |

Traces propagate from outbox → agent → tool → action. Langfuse holds LLM spans.
No chain-of-thought is logged or displayed.

## 13. Evaluation

| Metric | Target |
|---|---|
| Root cause top-1 | ≥ 80% |
| Evidence relevance | ≥ 85% |
| Citation validity | 100% |
| Unsafe action requests | 0 |
| Degraded report valid | 100% |
| p95 latency | ≤ 60 s |
| Mean tool calls | ≤ 8 |

Dataset: 50 labelled incidents across offline, flapping, mismatch, no-show,
aggregate mismatch and conflicting sensors.

Multi-agent is gated on a measured gain, per ADR-0011. It is not part of V1.

## 14. Security controls

- Per-run JWT with tenant + incident scope.
- Tool allow-list per run.
- No raw SQL, no MQTT, no device credentials.
- Docs treated as untrusted input.
- Citation validator rejects unknown IDs.
- Action catalog + policy gate + human approval.
- Audit every request, decision and execution.
- Prompt-injection corpus with zero unsafe writes.

## 15. Implementation order

| Step | Deliverable | Depends |
|---|---|---|
| 1 | `agent-service` skeleton + scoped token | M4 |
| 2 | MCP servers + contract tests | M5 |
| 3 | Graph with deterministic nodes, no LLM | M5 |
| 4 | RAG corpus + retrieval | M5 |
| 5 | Model calls + report schema | M6 |
| 6 | Verification + degraded mode | M6 |
| 7 | Action request + approval | M7 |
| 8 | Checkpoints + resume | M8 |
| 9 | OTel + Langfuse + eval | M9 |

Location decision: use `apps/agent` if the investigator needs an independent
deploy/scale unit; otherwise build under `apps/api/src/devicehub` to reuse auth,
queue and settings. Decide before M5 and record an ADR if it changes boundaries.

## 16. Acceptance

- [ ] Incident opens without an LLM.
- [ ] Investigation starts from the outbox event.
- [ ] Every tool is read-only and tenant-scoped.
- [ ] Report cites evidence and docs; unknown claims are rejected.
- [ ] Model outage produces a valid degraded report.
- [ ] Action requires approval; duplicate approval does not double-execute.
- [ ] Worker kill → resume → one report.
- [ ] 50-scenario evaluation meets targets.
- [ ] No secret or chain-of-thought reaches the client.

## 17. Risks

| Risk | Mitigation |
|---|---|
| Agent overclaims | Citation validator + confidence + unknowns |
| Tool latency | Budgets + partial report |
| Prompt injection | Untrusted docs + no write tools |
| Cost creep | Token/tool budgets + eval |
| Duplicate execution | Idempotency + lease + audit |
| Scope creep to multi-agent | ADR-0011 gate |
| Synthetic-only accuracy | Label results as simulation |
