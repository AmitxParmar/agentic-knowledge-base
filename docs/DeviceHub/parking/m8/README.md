# M8 — Durable workflows: plans and task list

This folder holds the design and the ordered task list for **M8**, the next phase
after [M7 approval and actions](../M7_APPROVAL_ACTIONS.md).

| File               | What it is                                                                                   |
| ------------------ | -------------------------------------------------------------------------------------------- |
| [PLAN.md](PLAN.md) | Design: what changes, where state lives, how a run survives a crash, the failure matrix      |
| [TODO.md](TODO.md) | Ordered, checkable task list in four slices, each with files, acceptance and the gate to run |

Status: **implemented (manual restart gates pending).** See [../M8_DURABLE_WORKFLOWS.md](../M8_DURABLE_WORKFLOWS.md).

## Scope in one line

The investigator run becomes a durable job: it is queued, checkpointed,
leased, resumable after a worker kill, and waits safely for an approval
decision. Same investigator, same report — only its lifecycle changes.

## Exit criteria (from the master plan)

1. Kill the worker mid-run → restart → resume → **exactly one report**.
2. **An approval wait survives a restart**: a decision recorded while the worker
   was down is picked up afterwards, and the run appends the outcome.

## Decisions to lock before coding

| #   | Question                           | Recommendation                                                        | Why it matters                                                                                                               |
| --- | ---------------------------------- | --------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------- |
| D1  | arq job vs a Postgres job table    | **arq**, same queue; per-function `timeout`/`max_tries` (arq 0.28.0 confirmed) | arq already runs; per-function settings avoid a second worker/queue                                    |
| D2  | Checkpoint storage                 | **reuse** `src/research/checkpoint.py`, `thread_id = run_id`          | `langgraph-checkpoint-postgres` is deliberately excluded in `pyproject.toml`; the asyncpg saver already exists and is tested |
| D3  | Where run state lives              | **new Python table** `investigation_run` in the KB database           | Rust owns device/action truth; Python owns reasoning state (`SERVICE_BOUNDARIES.md`, rule 5)                                 |
| D4  | How a run waits for approval       | **park row + cron outcome patch** (no LangGraph interrupt/resume)     | Satisfies exit criterion 2 with one DB update; no interrupt/checkpoint resume complexity                                       |
| D5  | Retries: arq or our lease          | **our lease**; arq `max_tries = 1` for this function                  | An arq retry re-executes blindly; the lease decides whether a resume is legitimate                                           |
| D6  | Stale `executing` actions (M7 gap) | fold into M8: `attempts` column + reclaim sweep                       | Same machinery, and it currently needs manual repair                                                                         |

Changing any of these is fine — say which, and the affected tasks in `TODO.md`
are listed under each decision.
