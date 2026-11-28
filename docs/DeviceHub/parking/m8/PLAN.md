# M8 — Durable investigation runs: design

Parent: [MASTER_PLAN](../MASTER_PLAN.md) · Tasks: [TODO.md](TODO.md) ·
Decisions: [README.md](README.md) §"Decisions to lock"

## 1. What already exists (verified in this repository)

These are facts to build on, not assumptions:

| Thing                                        | Where                                                                                                        | Relevance                                                                                                                           |
| -------------------------------------------- | ------------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------- |
| Investigator run, in-process, no persistence | `apps/api/src/devicehub/graph.py` — `investigate(incident_id, *, inv)`                                       | The unit that becomes a job. `_build(inv)` compiles a fresh graph per call and passes no checkpointer, so nothing survives the call |
| arq worker, ingestion only                   | `apps/api/app/workers.py` — `functions = [run_ingestion_job]`, `job_timeout = 600`, `max_tries = 3`          | The queue we join. Values are worker-wide, so the investigator may need its own `WorkerSettings` class                              |
| Async Postgres checkpointer                  | `apps/api/src/research/checkpoint.py` — `langgraph_checkpoints`, `JsonPlusSerializer`, `setup()` / `close()` | Reusable as-is; `langgraph-checkpoint-postgres` is excluded in `pyproject.toml` on purpose                                          |
| Action lifecycle in Rust                     | `apps/hub/src/actions.rs`, `core.action_request` with `claimed_at`, index `(status, expires_at)`             | Read via `GET /v1/actions/{id}`; we do not touch its tables                                                                         |
| Decision API                                 | `POST /v1/actions/{id}/decision` executes in-request (M7 D3)                                                 | Approval truth is Rust's; M8 only _observes_ the decision                                                                           |
| Budgets                                      | `src/devicehub/types.py` — 12 tool calls, 8 chunks, 60 s                                                     | The 60 s wall clock and the 600 s arq timeout already conflict; the job timeout must exceed the budget                              |

## 2. Ownership map

```
Next.js            (nothing in M8)
   │
Rust hub ────────── action_request / action_approval / audit_log   ← Rust owns
   ▲  GET /v1/incidents/{id}, GET /v1/actions/{id}
   │
Python API ──────── enqueue job, read run status
   │
arq worker ──────── investigation_run  +  langgraph_checkpoints    ← Python owns
```

Python never reads a Rust table and Rust never reads a Python table. The two
sides meet only at the hub HTTP API.

## 3. Data model (Python, new alembic migration)

```sql
create table investigation_run (
    id            uuid primary key,            -- also the LangGraph thread_id
    incident_id   uuid not null,               -- hub incident, not a FK
    status        text not null check (status in (
        'queued','running','waiting_approval','completed','failed','cancelled')),
    dedupe_key    text not null,               -- one report per incident+trigger
    action_id     uuid,                        -- the action this run is waiting on
    lease_owner   text,                        -- worker instance id
    lease_until   timestamptz,                 -- expiry; reclaim after this
    attempts      int  not null default 0,
    report        jsonb,                       -- the InvestigationReport, once
    error         text,
    created_at    timestamptz not null default now(),
    updated_at    timestamptz not null default now(),
    unique (incident_id, dedupe_key)           -- idempotent report write
);
create index investigation_run_lease_idx on investigation_run (status, lease_until);
```

- `dedupe_key` is `"incident:<id>:v1"` for now: re-running the same incident
  returns the existing report instead of a second one. A retry after a crash
  reuses the row because the key is the same.
- The report is written **once**, under the lease: `update … where id = $1 and
lease_owner = $2 and status = 'running'`. Zero rows updated means the lease was
  lost — the job logs and exits without writing.
- Checkpoint rows key on `thread_id = run.id`, so resuming is
  `config = {"configurable": {"thread_id": run_id}}` plus the same graph.

## 4. Job contract

```
POST /v1/investigations            -> 202 {run_id, status:"queued"}   (enqueues)
GET  /v1/investigations/{run_id}   -> run row (+ report when completed)
POST /v1/investigations/{run_id}/cancel -> 202, sets cancelled
```

- The job function signature mirrors ingestion: `run_investigation(ctx, *, run_id)`.
- Gates on start: load the run, claim the lease (`update … where status in
('queued','running') and (lease_owner is null or lease_until < now())`), bump
  `attempts`. Claim failure = another worker owns it → return quietly.
- `lease_until` is renewed between graph nodes (heartbeat), not by a background
  task — the graph is the only thing running, and a second task muddies shutdown.
- Budget: the graph's 60 s budget stays. The job timeout must be at least
  `budget + checkpoint overhead`; with a parked run it must also allow the wait,
  which is why a parked run **ends the job** and a later job resumes it (see §6).

## 5. Cancellation

The run row is the flag. `finalize`-adjacent nodes and the entry of
`collect_evidence` re-read `status`; `cancelled` exits the graph through a
`cancelled` branch that writes no report and no action request. arq's `abort()`
is not used, because it kills the task mid-node and leaves the checkpoint mid
super-step.

## 6. Approval wait (simple)

No LangGraph interrupt/resume. The report is already written once.

1. `compose_report`/`finalize` produces the report. If an action was requested
   (`action_id` known), the run row becomes `waiting_approval` with `action_id`
   set and the report stored. The job ends.
2. An arq cron (every 30 s) selects `waiting_approval` runs with `action_id`,
   calls `GET /v1/actions/{id}`, and:
   - `pending_approval` → leave parked;
   - terminal (`approved`/`completed`/`rejected`/`expired`/`cancelled`/`failed`)
     → fenced update appends `action_outcome` evidence and sets `completed`
     (or keeps report with outcome). No model call.
3. Decision while worker is down is picked up on next cron tick. Satisfies exit
   criterion 2 with one DB patch, not a graph resume.

## 7. Hub changes (small, additive)

Only what the M7 gap list already owes:

- `migrations/0007_action_attempts.sql`: `attempts int not null default 0` on
  `core.action_request`.
- `actions::reclaim_stale(pool, older_than)` — `update … set status='approved',
claimed_at=null where status='executing' and claimed_at < now() - $1`, audited
  as `action.reclaimed`, called from an hourly arq cron in the hub **only if** a
  hub-side scheduler exists; otherwise it stays a documented SQL statement until
  M9. (Decide during T10; do not add a scheduler just for this.)

No endpoint changes: `GET /v1/actions/{id}` already returns what the poller needs.

## 8. Failure matrix

| Crash / fault                                   | Expected outcome                                                     | Verified by |
| ----------------------------------------------- | -------------------------------------------------------------------- | ----------- |
| Worker killed between nodes                     | Checkpoint holds the last super-step; restart resumes; one report    | T6 gate     |
| Worker killed during `hypothesize` (model call) | Node re-runs; model call is not free but is safe; one report         | T6 gate     |
| Lease lost while a second worker resumes        | Second worker claims; first fails the fenced write and exits         | T8 gate     |
| Two `POST /v1/investigations` for one incident  | Second returns the existing run (`dedupe_key`), no second job effect | T4 gate     |
| Restart while `waiting_approval`                | Parked row survives; cron resumes after the decision                 | T12 gate    |
| Decision arrives while worker down              | Same as above — the decision is Rust-side truth, read later          | T12 gate    |
| Run cancelled mid-flight                        | No report, no action request, status `cancelled`                     | T9 gate     |
| Model outage                                    | Existing M6 degraded path; still one report                          | regression  |

## 9. Gates

```bash
cd apps/api
uv run pytest tests/devicehub -q                 # investigator + durability
uv run pytest tests/shared tests/research -q     # KB regression
uv run ruff check . && uv run ruff format --check .
uv run basedpyright
cd ../hub && cargo test -p devicehub-hub         # hub regression
```

Kill test (the phase's real gate), run manually and recorded in the phase report:

```bash
# 1. enqueue a run, note the run id
# 2. while it is running: kill -9 the arq worker process
# 3. restart: arq app.workers.WorkerSettings
# 4. assert: one investigation_run row, one report, status completed
```

## 10. Out of scope

SSE streaming of run progress; a Next.js run/approval UI; the M9 event bus and
OTel spans; Langfuse prompt versioning; multi-tenant run isolation; ClickHouse;
any new agent or agent graph; any change to the Rust executor's in-request
behaviour beyond the stale-claim sweep.

## 11. Risks

| Risk                                                              | Mitigation                                                                                                   |
| ----------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------ |
| LangGraph resume semantics differ between parked and crashed runs | Keep one `Command(resume=…)` path and test both via the same helper                                          |
| Checkpoint writes grow unbounded                                  | Note the table's size in the phase report; retention is an M9 decision, not M8                               |
| arq cron and the parked-run design interact badly on restart      | T12 gate exercises exactly this; fall back to option A and say so if it breaks                               |
| A resumed run re-asks the model and gets a different hypothesis   | Accept for V1; the report is written once by whichever run finishes first, and the fenced write prevents two |
