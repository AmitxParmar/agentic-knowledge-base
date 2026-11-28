# M8 — Durable workflows

| | |
|---|---|
| Status | Implemented (code + unit gates); manual restart gates pending |
| Date | 2026-11-28 |
| Parent | [MASTER_PLAN](MASTER_PLAN.md) |
| Plan | [m8/PLAN.md](m8/PLAN.md) · [m8/TODO.md](m8/TODO.md) |

## Summary

Investigation runs are durable jobs in the existing arq worker. Python owns `investigation_runs`; Rust still owns action truth. The graph runs with a LangGraph checkpointer and fenced report writes. Approval wait uses a simple parked row + cron outcome patch (no LangGraph interrupt).

## Decisions

| # | Decision | Why |
|---|---|---|
| D1 | arq, same queue, per-function `timeout=120,max_tries=1` (arq 0.28.0) | No second worker/queue |
| D2 | Reused `research.checkpoint.get_saver()`; `thread_id = run_id` | Existing asyncpg saver |
| D3 | `investigation_runs` in KB DB (Alembic) | Python owns reasoning state |
| D4 | Parked row + cron outcome patch, no interrupt/resume | Satisfies approval-wait restart with one DB patch |
| D5 | Lease in DB; arq max_tries=1 | Lease decides legitimacy |
| D6 | Hub `reclaim_stale` + `0007_action_attempts.sql`; no hub scheduler | Documented SQL/manual reclaim until hub worker |

## Delivered

- `apps/api/src/devicehub/models.py` — `InvestigationRun`
- `apps/api/alembic/versions/e8b1c4d2f3a5_add_investigation_runs_m8.py`
- `apps/api/src/devicehub/runs.py` — ensure/claim/heartbeat/fenced finish/cancel/reclaim/outcome patch
- `apps/api/src/devicehub/jobs.py` — enqueue, `run_investigation`, reclaim cron, approval outcome cron
- `apps/api/src/devicehub/router.py` — `POST/GET /investigations`, cancel
- `apps/api/app/workers.py` — investigation func + cron jobs
- `apps/api/src/devicehub/graph.py` — checkpointer support, cancel guard
- `apps/hub/migrations/0007_action_attempts.sql`, `actions::reclaim_stale`
- Tests: `test_runs.py`, `test_investigations_api.py`, `test_durability.py`

## Gates run

| Gate | Result |
|---|---|
| `uv run pytest tests/devicehub -q` | 25 passed |
| `uv run pytest tests/devicehub/test_durability.py -q -k checkpoint` | pass |
| `uv run pytest tests/devicehub/test_durability.py -q -k fenced` | pass |
| `uv run pytest tests/devicehub/test_durability.py -q -k lease` | pass |
| `uv run pytest tests/devicehub/test_durability.py -q -k cancel` | pass |
| `uv run pytest tests/devicehub/test_durability.py -q -k outcome` | pass |
| `uv run ruff check src/devicehub tests/devicehub app/workers.py app/main.py ...` | pass |
| `uv run ruff format ...` | 6 files reformatted |
| `cargo check -p devicehub-hub` | pass |
| `cargo test -p devicehub-hub --test actions` | **not run** (no `TEST_DATABASE_URL`) |

## Manual gates pending

- Kill worker mid-run → restart → one report.
- Parked waiting_approval run survives worker restart; terminal action outcome patched by cron.

## Gaps / M9

- No SSE/progress streaming.
- No Next.js run/approval UI.
- Hub stale-action reclaim has no scheduler.
- Approval wait polls hub every 30s; replace with `parking.action.decided` bus in M9.
- Checkpoint table retention/growth policy.
- Full kill/restart and approval-restart manual tests should be recorded before calling M8 closed.
