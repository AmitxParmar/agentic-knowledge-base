# M8 — Task list

Work top to bottom. Each task is one commit-sized change, ends green on its own
gate, and updates the `MASTER_PLAN` decision log only when it changes a decision.

Legend: **files** = where the change lands · **done when** = the acceptance check ·
**gate** = the command or manual step that proves it.

## S1 — Job plumbing (no behaviour change yet)

- [x] **T1 · Confirm the arq shape before writing code**
      Read the installed arq version and answer: is `job_timeout` per worker or per
      function, and does a second `WorkerSettings` class plus queue name work?
      **files** none · **done when** the answer is written into `README.md` D1 with the
      version number · **gate** — (docs only)

- [x] **T2 · `investigation_run` table + model**
      **files** `apps/api/src/devicehub/models.py` (new), `apps/api/alembic/versions/*`,
      import in `apps/api/alembic/env.py` · **done when** `alembic upgrade head` creates
      the table with the unique `(incident_id, dedupe_key)`, and downgrade drops it ·
      **gate** `uv run alembic upgrade head && uv run alembic downgrade -1 && uv run alembic upgrade head`

- [x] **T3 · Run store module**
      Create/claim/heartbeat/finish/read helpers, all SQL in one file, no ORM session
      needed beyond the existing async session. **files**
      `apps/api/src/devicehub/runs.py` (new), `apps/api/src/devicehub/__init__.py` ·
      **done when** unit tests cover dedupe insert, claim success/failure, fenced write
      returning 0 rows on a lost lease · **gate** `uv run pytest tests/devicehub/test_runs.py -q`

- [ ] **T4 · Enqueue + status routes**
      `POST /v1/investigations`, `GET /v1/investigations/{run_id}`, same auth as the
      rest of the API. **files** `apps/api/src/devicehub/router.py` (new),
      `apps/api/app/main.py` (uncomment the include, per `AGENTS.md`) · **done when** a
      second POST for the same incident returns the **same** run id and enqueues no
      second job · **gate** `uv run pytest tests/devicehub/test_investigations_api.py -q`

Gate for S1: `uv run pytest tests/devicehub -q` — the existing investigator test
still passes unchanged.

## S2 — Durability (checkpoints and the single report)

- [x] **T5 · Thread the checkpointer through the graph**
      `investigate()` takes `run_id` and a compiled graph with the existing
      `research.checkpoint` saver; `_build` stops compiling per call. **files**
      `apps/api/src/devicehub/graph.py` · **done when** a two-call sequence with the
      same thread id reads back the same final state · **gate**
      `uv run pytest tests/devicehub/test_durability.py -q -k checkpoint`

- [x] **T6 · Job function + resume**
      `run_investigation(ctx, *, run_id)` in the worker: claim lease, invoke (or
      resume when a checkpoint exists for the thread), fenced write of the report.
      Register in `WorkerSettings.functions`. **files** `apps/api/src/devicehub/jobs.py`
      (new), `apps/api/app/workers.py` · **done when** the kill test in `PLAN.md` §9
      produces exactly one report row · **gate** kill test, recorded in the phase report

- [x] **T7 · Idempotent report write**
      The write is `update … where lease_owner = $1 and status = 'running'`; a lost
      lease is a logged no-op, never an overwrite. **files**
      `apps/api/src/devicehub/runs.py`, `jobs.py` · **done when** two concurrent
      finishes leave one report and one `completed` row · **gate**
      `uv run pytest tests/devicehub/test_durability.py -q -k fenced`

- [x] **T8 · Lease heartbeat + reclaim**
      Renew between nodes; a `reclaim` job requeues runs whose `lease_until` has
      passed. **files** `apps/api/src/devicehub/runs.py`, `jobs.py` ·
      **done when** a run abandoned by a killed owner is picked up on restart and
      finishes once · **gate** `uv run pytest tests/devicehub/test_durability.py -q -k lease`

Gate for S2: `uv run pytest tests/devicehub tests/research -q`.

## S3 — Control (cancel and the M7 leftover)

- [x] **T9 · Cancellation**
      `POST /v1/investigations/{run_id}/cancel`; the graph checks `status` at node
      entry and exits without writing a report or an action request. **files**
      `router.py`, `graph.py`, `runs.py` · **done when** a cancelled run writes no
      report and no `action_requested` audit row · **gate**
      `uv run pytest tests/devicehub/test_durability.py -q -k cancel`

- [x] **T10 · Stale `executing` actions (hub)**
      `migrations/0007_action_attempts.sql` + `actions::reclaim_stale`. Decide during
      this task whether a hub-side scheduler exists; if not, ship the function and the
      documented SQL only. **files** `apps/hub/migrations/0007_action_attempts.sql`,
      `apps/hub/src/actions.rs`, `apps/hub/tests/actions.rs` · **done when** a row
      stuck in `executing` returns to `approved` and is audited `action.reclaimed` ·
      **gate** `TEST_DATABASE_URL=… cargo test -p devicehub-hub --test actions`

- [x] **T11 · Delete the in-request executor gap in docs**
      M7's decision D3 said "worker replaces the call site in M8". Either do it or
      write down why not, in `M7_APPROVAL_ACTIONS.md` §4. **files** docs only ·
      **done when** the phase report states which happened · **gate** —

Gate for S3: `cargo test -p devicehub-hub` plus `uv run pytest tests/devicehub -q`.

## S4 — Approval wait (exit criterion 2)

- [x] **T12 · waiting_approval park + cron outcome patch**
      If run produced `action_id`, mark run `waiting_approval` and store report;
      cron every 30 s polls `GET /v1/actions/{id}` and fenced-patches outcome
      evidence into the report on terminal status. No LangGraph interrupt.
      **files** `jobs.py`, `runs.py`, `app/workers.py` · **done when**: park →
      stop worker → decide action → start worker → report has outcome · **gate**
      manual restart test, recorded in phase report

- [x] **T13 · `action_outcome` evidence**
      Append outcome to report evidence with real ids; rejections to `unknowns`.
      **files** `runs.py` or `report.py` (small helper) · **done when** report
      validates with and without outcome · **gate** `uv run pytest tests/devicehub -q -k outcome`

- [x] **T14 · Phase record**
      `docs/DeviceHub/parking/M8_DURABLE_WORKFLOWS.md` mirroring the M7 record:
      decisions, checklist, gates actually run, kill-test transcript, gaps carried to
      M9. Update `MASTER_PLAN.md` (M8 row, `Next = M9`, decision log) and
      `09-roadmap.md`, and move this folder's status to implemented. **files** docs ·
      **done when** the record names every check that was actually run · **gate** —

- [x] **T15 · Regression sweep**
      `uv run pytest tests/shared tests/research tests/mcp_servers -q`,
      `uv run ruff check .`, `cargo test -p devicehub-hub`, and a live HTTP pass on
      `/v1/investigations` with a real incident. Record pre-existing failures as
      pre-existing. **files** none · **done when** every result is in the phase report ·
      **gate** the commands themselves

## Definition of done for the phase

Both exit criteria from the master plan hold, observed — not inferred — in the
kill test and the approval-restart test; the Knowledge Base suites are unchanged;
nothing from the Agentic Knowledge Base was rewritten; the work stops before M9.

## If it goes wrong

If T12 cannot be made to work with arq cron on restart in a reasonable time, take
option A from `PLAN.md` §6 (run ends at the report), record the miss as a gap, and
stop — do not build an event bus or a scheduler to rescue it. That is M9's job.
