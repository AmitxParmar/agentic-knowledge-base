# M8 — Durable workflows

| | |
|---|---|
| Status | Closed — code, unit gates and manual restart gates passed |
| Date | 2026-11-28; manual gates 2026-11-29 |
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
| `uv run pytest tests/devicehub -q` | 25 passed originally; 82 passed after gate fixes |
| `uv run pytest tests/devicehub/test_durability.py -q -k checkpoint` | pass |
| `uv run pytest tests/devicehub/test_durability.py -q -k fenced` | pass |
| `uv run pytest tests/devicehub/test_durability.py -q -k lease` | pass |
| `uv run pytest tests/devicehub/test_durability.py -q -k cancel` | pass |
| `uv run pytest tests/devicehub/test_durability.py -q -k outcome` | pass |
| `uv run ruff check src/devicehub tests/devicehub app/workers.py app/main.py ...` | pass |
| `uv run ruff format ...` | 6 files reformatted |
| `cargo check -p devicehub-hub` | pass |
| `cargo test -p devicehub-hub --test actions` | **not run** (no `TEST_DATABASE_URL`) |

## Manual gates passed (2026-11-29)

Live stack: Neon Postgres, Upstash Redis, Rust hub API, local FastAPI and arq
worker. The hub worker (`all` binary) was stopped in favour of the `api` binary
to avoid incident-sweep load during the checks.

| Gate | Evidence |
|---|---|
| Kill worker mid-run → restart → one report | Run `7249cf54-d6fe-4a95-b8b2-10772bc17d43` was killed at `status=running`, `attempts=1`. It stayed `running` with a lease, was requeued after lease expiry, and finished `completed` with one report (`attempts=4`, trace `fd548886…`, `citation_valid=true`). |
| Parked approval survives restart; cron patches outcome | Action `554e59cc-8940-4be6-b377-5060db367336` (`BLOCK_SLOT`, `rejected` by operator token) was attached to the run. The run stayed `waiting_approval` across a worker `SIGKILL` and restart, then `cron:poll_waiting_approvals` patched it to `completed` with an `action_outcome` evidence row and an `unknowns` entry. |

### Bugs found and fixed by the manual gates

- `jobs.py` called `HubClient.close()`; the client exposes `aclose()`. This
  aborted the first live run in a `TaskGroup` `ExceptionGroup`.
- `enqueue_investigation()` reused a deterministic arq job id. After a killed
  worker, `requeue_stale()` could not enqueue the same id again. Job ids are now
  unique per enqueue; DB dedupe still guarantees one run per incident.
- `research/checkpoint.py` hex-decoded only `bytes`/`bytearray` tags, but
  `JsonPlusSerializer.dumps_typed()` returns bytes for `msgpack` too. Resuming
  from a checkpoint therefore failed. All hex strings are decoded now.
- `_fetch_action()` did not unwrap the hub's `{"action": …, "approvals": …}`
  detail response, so the cron outcome patch recorded an empty detail and no
  terminal `unknowns`. It now unwraps and carries `decided_at`.

## Gaps / M10

- No SSE/progress streaming.
- No Next.js run/approval UI.
- Hub stale-action reclaim has no scheduler.
- Approval wait polls hub every 30s; replace with `parking.action.decided` bus.
- Checkpoint table retention/growth policy.
- Live remote Postgres cold connections can exceed the 5 s MCP tool timeout;
  the gate was re-run with a warm hub connection.
