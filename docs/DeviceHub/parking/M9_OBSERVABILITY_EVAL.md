# M9 — Observability and evaluation

| | |
|---|---|
| Status | Closed — code, eval gates and live DB gates passed |
| Date | 2026-11-28; live DB gates 2026-11-29 |
| Parent | [MASTER_PLAN](MASTER_PLAN.md) |
| Plan | [m9/PLAN.md](m9/PLAN.md) |

## Summary

Investigation runs now record their own metrics, emit one Langfuse trace with
tool and model spans, and are covered by a 50-case deterministic evaluation
matrix. SLOs are read from run timestamps with one SQL query. No new
infrastructure was added.

The eval found a real safety gap: a consequential action type (`BLOCK_SLOT`)
could be presented as `informational`. `_compose_report` now forces the Rust
catalog's consequential tier back to `consequential`.

## Decisions

| # | Decision | Why |
|---|---|---|
| D1 | Reuse Logfire/Langfuse; no OTel collector or dashboards | One trace per run measures the SLOs |
| D2 | `started_at`, `finished_at`, `metrics` on `investigation_runs` | Run facts belong with the run |
| D3 | 50-case matrix in pytest, all external calls faked | Deterministic, no DB/network/key |
| D4 | SLO snapshot in one SQL query | No second metrics store |
| D5 | Keep one investigator | No measured multi-agent gain (G8) |

## Delivered

- `apps/api/src/devicehub/models.py` — `started_at`, `finished_at`, `metrics`
- `apps/api/alembic/versions/b5e8d2f4c9a1_add_investigation_metrics_m9.py`
- `apps/api/src/devicehub/runs.py` — metrics on finish, `slo_summary()`
- `apps/api/src/devicehub/jobs.py` — run trace, success/failure metrics
- `apps/api/src/devicehub/graph.py` — tool/model spans; risk-tier guard
- `apps/api/src/devicehub/report.py` — `CONSEQUENTIAL_ACTION_TYPES`
- `apps/api/src/devicehub/router.py` — metrics and timestamps in the run response
- `apps/api/src/observability/setup.py` — no-op observation exposes `trace_id`
- `apps/api/tests/devicehub/test_eval.py` — 50 scenarios
- `apps/api/tests/devicehub/test_durability.py` — metrics, SLO, no-op trace

## Gates run

| Gate | Result |
|---|---|
| `uv run pytest tests/devicehub -q` | **82 passed** (was 80 before gate fixes) |
| `uv run pytest tests/devicehub/test_eval.py -q` | 51 passed (50 cases + matrix check) |
| `uv run pytest tests/observability -q` | 5 passed |
| `uv run pytest tests/research/test_checkpoint_serde.py -q` | 5 passed (added by M8 gate fix) |
| `uv run ruff check src/devicehub tests/devicehub src/observability src/research/checkpoint.py` | pass |
| `uv run ruff format --check ...` | pass |
| `uv run alembic upgrade head` | **pass** — `d7e2f9a4b1c3 → e8b1c4d2f3a5 → b5e8d2f4c9a1` |
| `uv run alembic heads` | `b5e8d2f4c9a1 (head)` |
| SLO query against a live DB | **pass** — see below |

## SLO snapshot

`runs.slo_summary(session)` returns completed, failed, cancelled, active and
p95 investigation seconds (`finished_at - started_at`). Targets remain those in
`08-durability-and-observability.md` §8.4.

Live result after a clean warm run (`4966f54f-b63c-4691-86fc-9898d7077cad`):

```text
{'completed': 1, 'failed': 0, 'cancelled': 0, 'active': 0,
 'p95_investigation_seconds': 29.537}
p95_le_60: True
```

The run's own metrics were `duration_seconds=15.001`, `tool_calls=2`,
`citation_valid=true`, `degraded=false`. An earlier cold-connection run showed
a 76.108 s wall duration with only 14.413 s of in-graph work; remote Neon cold
startup is the dominant outlier, not the investigator.

## Manual gates passed (2026-11-29)

- M8 kill/restart and approval-restart gates: see
  [M8_DURABLE_WORKFLOWS.md](M8_DURABLE_WORKFLOWS.md#manual-gates-passed-2026-11-29).
- M9: `alembic upgrade head`, `alembic heads` and `slo_summary()` run against the
  live Neon database; p95 ≤ 60 s on a clean warm run.

## Gaps / M10

- SSE/progress streaming and the Next.js run/approval UI.
- Hub stale-action reclaim still needs an operator/cron SQL step.
- Approval wait still polls the hub every 30 s; `parking.action.decided` bus
  remains deferred.
- Checkpoint retention/growth policy.
- OTel collector, Grafana/Prometheus, ClickHouse stay deferred (ADR-0004).
