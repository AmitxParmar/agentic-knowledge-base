# Investigator agent — parking

| | |
|---|---|
| Status | Draft for review (agent spec) |
| Parent | [Parking README](README.md) |
| Decisions | [ADR-0011](../adr/0011-single-langgraph-agent.md), [ADR-0005](../adr/0005-deterministic-safety-llm-requests-only.md) |
| Rule | One agent. Read-only tools. Evidence or silence |

## 1. Purpose

Given an incident, the investigator answers:

1. What happened?
2. What evidence supports each explanation?
3. What contradicts it?
4. What should an operator do next?
5. What is still unknown?

It does **not** change slot state, reservations, thresholds or approvals.

## 2. Inputs and outputs

| Input | Source |
|---|---|
| Incident ID | `core.incident` |
| Tenant and scopes | per-run token |
| Time window | incident open time ± configurable margin |
| Evidence budget | run policy |

| Output | Destination |
|---|---|
| Structured report | `agent.run.report` |
| Evidence links | `core.incident_evidence` |
| Progress events | `hub-api /internal/agent-events` |
| Optional action request | `hub-api /v1/agent/actions` |

## 3. Graph

```mermaid
flowchart TD
  A[load_incident] --> B[collect_device_evidence]
  A --> C[collect_parking_evidence]
  B --> D[retrieve_docs]
  C --> D
  D --> E[hypothesize]
  E --> F[verify_evidence]
  F -->|insufficient| D
  F --> G[compose_report]
  G --> H{action warranted?}
  H -->|no| I[finalize]
  H -->|yes| J[request_action]
  J --> I
```

Each node is a plain function. The graph is swappable.

### 3.1 Node contracts

| Node | Reads | Writes | Failure |
|---|---|---|---|
| `load_incident` | incident + subject | state | stop with `NOT_FOUND` |
| `collect_device_evidence` | iot tools | evidence list | continue with gap note |
| `collect_parking_evidence` | parking tools | evidence list | continue with gap note |
| `retrieve_docs` | docs tools | citations | continue with no docs |
| `hypothesize` | evidence + docs | hypotheses | degraded mode |
| `verify_evidence` | hypotheses + evidence | support/contradict | drop uncited claim |
| `compose_report` | verified findings | report | degraded report |
| `request_action` | report + policy | action request | report without action |
| `finalize` | report | `agent.run` | retry once |

## 4. Budgets

| Budget | Value | Enforced by |
|---|---|---|
| Tool calls | 12 | graph + MCP |
| Hypotheses | 3 | graph |
| Wall clock | 60 s hard, 45 s target | worker |
| Output tokens | 8k | model gateway |
| Retrieval chunks | 8 | RAG |
| Action requests | 1 | policy |

Exceeding a budget produces a partial report with explicit gaps. It never loops
forever or silently drops evidence.

## 5. RAG

### 5.1 What is indexed

- Sensor manuals and wiring notes.
- Maintenance procedures and SOPs.
- Calibration guidance.
- Past incident postmortems.
- Lot-specific operating rules.

### 5.2 What is not indexed

- Raw telemetry frames.
- Live slot state.
- Reservation rows.

Those are queried as structured data, not embedded.

### 5.3 Retrieval

- Hybrid: BM25 (`tsv`) + pgvector embedding + rerank.
- Chunk size 500–800 tokens with overlap.
- Filter by tenant and device/sensor model.
- Return `document_id`, `chunk_id`, `quote`, `score`.
- Minimum score threshold; below it, return no citation.

### 5.4 Citation rule

Every factual claim in the report must reference:

- an evidence ID (`slot_event`, `telemetry_window`, `reservation`), or
- a doc citation (`chunk_id` + quote).

If neither exists, the claim moves to `unknowns`.

## 6. Report schema

```json
{
  "incident_id": "0192f3c4-...",
  "summary": "One sentence.",
  "symptoms": ["..."],
  "evidence": [
    { "kind": "slot_event", "id": "evt_...", "at": "2026-11-23T10:15:02Z" }
  ],
  "root_causes": [
    {
      "hypothesis": "...",
      "confidence": 0.72,
      "supporting": ["evt_...", "doc_..."],
      "contradicting": ["evt_..."]
    }
  ],
  "recommended_action": {
    "type": "BLOCK_SLOT",
    "target": "slot_...",
    "risk": "consequential",
    "why": "Two consecutive occupancy mismatches."
  },
  "confidence": 0.72,
  "unknowns": ["No calibration record for this slot."],
  "model": "gateway/model-id",
  "prompt_version": "parking-investigator@1"
}
```

Rules:

- `confidence` is calibrated against the evaluation set, not invented per run.
- `contradicting` is required when evidence conflicts.
- `recommended_action` may be `null`.
- No chain-of-thought, raw prompt or hidden reasoning is stored or shown.

## 7. Model access

- All inference goes through `src/shared/model_gateway.py` (ADR-003).
- No provider SDK in feature code.
- Fallback chain is the gateway's responsibility.
- Prompt and schema versions are recorded per run.
- Temperature and max tokens are fixed by policy, not by the model.

## 8. Degraded mode

If the model is unavailable, slow, or returns invalid JSON:

1. Build a deterministic report from the evidence already collected.
2. Use a fixed template: symptoms, evidence, likely rule, unknowns.
3. Set `confidence` to `null` and `degraded: true`.
4. Never fabricate a root cause.

The incident remains actionable without the LLM.

## 9. Guardrails

| Risk | Control |
|---|---|
| Prompt injection in docs | Treat docs as untrusted; tools are allow-listed |
| Tool abuse | Per-run scopes, call limits, timeouts |
| Hallucinated evidence | Citation validator rejects unknown IDs |
| Unsafe action | Agent can only request; Rust policy + human approval |
| Data leakage | Tenant from token; no cross-tenant tool input |
| Overclaiming | Confidence + unknowns required |
| Runaway cost | Token, tool and time budgets |

## 10. Evaluation

Reference set: 50 incidents across sensor faults, occupancy mismatch, no-show,
flapping, offline device and aggregate mismatch.

| Metric | Target |
|---|---|
| Root cause top-1 | ≥ 80% |
| Evidence relevance | ≥ 85% |
| Citation validity | 100% |
| Unsafe action requests | 0 |
| Degraded mode correctness | 100% of template fields |
| p95 latency | ≤ 60 s |
| Mean tool calls | ≤ 8 |

Multi-agent is considered only after this gate, per ADR-0011.

## 11. Open questions

- Which model tier for the default path vs degraded path?
- Do we need a second verifier prompt, or is the citation validator enough?
- How do we calibrate confidence without a large labelled set?
