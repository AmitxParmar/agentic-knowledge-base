# Durability and observability — parking

| | |
|---|---|
| Status | Draft for review |
| Parent | [Parking README](README.md) |
| Rule | One queue. One checkpoint store. One outbox. No duplicate workflows |

## 1. Durable investigation flow

```text
incident.opened
  → outbox row
  → job enqueued (arq / Redis)
  → worker claims lease
  → LangGraph run
  → Postgres checkpoint after each node
  → report written once
  → outbox event
```

If any step dies, the next attempt resumes from the last checkpoint.

## 2. Queue ownership

| Concern | Choice | Why |
|---|---|---|
| Job queue | Existing **arq** worker (Redis) | Already in the repo; no second queue |
| Workflow state | LangGraph **Postgres** checkpoints | Durable, inspectable |
| Domain events | `core.outbox` | Transactional with the write |
| Locks | PostgreSQL row locks + leases | No Redis lock semantics needed |
| Scheduling | arq cron | One scheduler |

Do not add Celery, RabbitMQ, Kafka or a second Redis queue for V1.

## 3. Job model

| Field | Meaning |
|---|---|
| `job_id` | Deterministic: `investigation:{incident_id}:{attempt}` |
| `incident_id` | Subject |
| `tenant_id` | Scope |
| `attempt` | Retry counter |
| `lease_until` | Worker ownership deadline |
| `status` | queued / running / waiting_approval / done / failed |

Rules:

- Enqueue is idempotent on `job_id`.
- A worker claims with a lease, not a boolean.
- A crashed worker's lease expires; another worker resumes.
- One active investigation per incident; a second request returns the existing run.

## 4. Checkpoints and resume

| Node | Checkpoint |
|---|---|
| `load_incident` | incident snapshot |
| `collect_device_evidence` | evidence IDs + cursor |
| `collect_parking_evidence` | evidence IDs + cursor |
| `retrieve_docs` | chunk IDs |
| `hypothesize` | hypotheses |
| `verify_evidence` | accepted/rejected claims |
| `compose_report` | report draft |
| `request_action` | action ID |
| `finalize` | final report |

Resume rules:

- Never re-run a completed tool call unless its evidence is stale.
- Never duplicate an action request; reuse the stored action ID.
- Never write a second report for one run ID.
- `waiting_approval` is a valid checkpoint, not a failure.

## 5. Retries

| Failure | Retry |
|---|---|
| Tool timeout | Up to 2, then record a gap |
| Model 5xx | Gateway fallback, then 1 retry |
| Invalid JSON | 1 repair attempt, then degraded mode |
| Worker crash | Resume from checkpoint |
| DB deadlock | Retry the transaction once |
| Outbox dispatch failure | Retry with backoff |

No infinite retries. Each run has a max attempt count and a deadline.

## 6. Cancellation

- Operator can cancel an investigation.
- Cancellation is checked between nodes.
- A cancelled run keeps its evidence and partial report.
- An approved action is not cancelled by investigation cancellation.

## 7. Deployment availability

| Environment | Behaviour |
|---|---|
| Local | Always on |
| Render free tier | Sleeps; misses MQTT frames; demo only before M4 |
| M4+ | Always-on host required for continuous detection |

If the hub sleeps, incidents are detected on the next wake from stored state, not
from missed frames. That limitation must be visible in the UI.

## 8. Observability

### 8.1 Traces

| Layer | Signal |
|---|---|
| MQTT ingest | receive → validate → dedupe → insert |
| State engine | map → debounce → transition → rule |
| API | request → DB → response |
| Agent | node → tool call → model call |
| Actions | request → approval → execute → verify |

Propagate `traceparent` from the outbox event into the agent run and action request.

### 8.2 Metrics

| Metric | Type |
|---|---|
| `telemetry_ingested_total` | counter |
| `telemetry_rejected_total` | counter by reason |
| `slot_transition_total` | counter by type |
| `incident_opened_total` | counter by rule, severity |
| `investigation_duration_seconds` | histogram |
| `tool_call_duration_seconds` | histogram by tool |
| `tool_call_errors_total` | counter by code |
| `llm_tokens_total` | counter by model, direction |
| `action_pending_total` | gauge |
| `action_decision_seconds` | histogram |
| `outbox_lag_seconds` | gauge — P5 exposes it as `outbox.oldest_age_seconds` on `/v1/stats` and logs a warning at `OUTBOX_LAG_WARN_SECONDS` |

### 8.3 Langfuse

- One trace per investigation.
- Spans: graph node, tool call, model call, retrieval.
- Attributes: run ID, incident ID, model, prompt version, token counts.
- No raw prompts or chain-of-thought in user-facing surfaces.

### 8.4 SLOs

| SLO | Target |
|---|---|
| Telemetry → slot state p95 | ≤ 2 s |
| Transition → incident p95 | ≤ 5 s |
| Incident → investigation started p95 | ≤ 10 s |
| Investigation p95 | ≤ 60 s |
| Action decision → execution p95 | ≤ 30 s |
| Outbox lag p95 | ≤ 2 s |

## 9. Evaluation

| Dataset | Content |
|---|---|
| Incidents | 50 labelled scenarios |
| Faults | offline, flapping, mismatch, no-show, aggregate |
| Docs | manuals, SOPs, postmortems |
| Actions | expected safe/unsafe proposals |

Metrics:

- Root cause top-1.
- Evidence relevance.
- Citation validity.
- Unsafe action requests.
- False-positive and missed-incident rates.
- Tool accuracy.
- Tokens and cost.
- p95 latency.

Single-agent vs multi-agent comparison happens only after the single-agent gate.

## 10. Chaos tests

| Test | Expected |
|---|---|
| Kill hub during ingest | No duplicate rows; resume |
| Disconnect broker | Bridge buffers; reconnect replays |
| Restart agent worker | Investigation resumes |
| Delay telemetry | Late frame does not rewind state |
| Duplicate frames | Dedupe holds |
| Concurrent bookings | One winner |
| MCP timeout | Gap recorded, report still valid |
| Model outage | Degraded report |
| Approve then kill executor | Idempotent retry |

## 11. Open questions

- Is arq reliable enough for long-running investigations, or do we need a
  PostgreSQL job table with leases?
- How long do we keep Langfuse traces?
- Do we need per-tenant rate limits before M10?
