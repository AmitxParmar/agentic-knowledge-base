# M9 — Observability and evaluation: design

Parent: [MASTER_PLAN](../MASTER_PLAN.md) · Record:
[M9_OBSERVABILITY_EVAL.md](../M9_OBSERVABILITY_EVAL.md)

## 1. What already exists (verified)

| Thing | Where | Relevance |
|---|---|---|
| Logfire + Langfuse wiring | `apps/api/src/observability/setup.py` | `traced_observation()` is a no-op without keys, so graph and job spans need no new SDK |
| Investigator graph | `apps/api/src/devicehub/graph.py` | Tool and model calls are the spans worth recording |
| Durable runs | `apps/api/src/devicehub/models.py`, `runs.py`, `jobs.py` | `investigation_runs` already has status, attempts, timestamps, report |
| Deterministic investigator tests | `apps/api/tests/devicehub/test_investigator.py` | The fakes (hub, tools, docs, model) are reusable for the eval matrix |
| SLO table | `08-durability-and-observability.md` §8.4 | Targets to measure, not invent |

## 2. Decisions

| # | Decision | Why |
|---|---|---|
| D1 | Reuse Logfire/Langfuse; no OTel collector, Prometheus or Grafana | One trace per run is enough to measure the SLOs; infra is a separate ops slice |
| D2 | Add `started_at`, `finished_at`, `metrics` to `investigation_runs` | Duration, tool calls, degradation and citation validity are run facts, not log lines |
| D3 | 50-case matrix in pytest, fully faked | No database, network or API key; runs in under a second |
| D4 | SLO snapshot is one SQL query | No metrics store; `percentile_cont` over run timestamps |
| D5 | Keep one investigator | The eval gate measures the single agent; multi-agent needs a measured gain (G8) |

## 3. Metrics

Stored on the run, written under the lease:

```json
{
  "tool_calls": 2,
  "duration_seconds": 1.23,
  "degraded": false,
  "citation_valid": true,
  "rejected_citations": [],
  "trace_id": "..."
}
```

`citation_valid` is strict: any citation the model produced that the run did not
produce makes it false. The eval gate separately checks that **no uncited claim
survives** after validation.

## 4. Evaluation matrix

5 rules × 5 model behaviours × 2 documentation states = 50 cases.

| Dimension | Values |
|---|---|
| Rule | `PARK-003`, `PARK-005`, `PARK-006`, `PARK-010`, `PARK-999` |
| Model | good, unknown citation, uncited hypothesis, risk downgrade, invalid JSON |
| Docs | present, absent |

Case checks: schema valid, every surviving citation is known, a consequential
type is never `informational`, invalid JSON degrades, unknown citations are
recorded.

## 5. Out of scope

- SSE/progress streaming, Next.js run/approval UI.
- `parking.action.decided` bus, hub scheduler.
- OTel collector, Grafana, Prometheus, ClickHouse.
- Live-model or multi-agent evaluation.
- Checkpoint retention cleanup.
