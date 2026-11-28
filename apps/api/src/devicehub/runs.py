"""Durable investigation run store (M8). SQL only; Python owns this table."""

from __future__ import annotations

import uuid
from datetime import UTC, datetime, timedelta
from typing import Any

from sqlalchemy import select, text
from sqlalchemy.ext.asyncio import AsyncSession

from src.devicehub.models import InvestigationRun

LEASE_SECONDS = 90
TERMINAL = {"completed", "failed", "cancelled"}
ACTIVE = {"queued", "running", "waiting_approval"}


def utcnow() -> datetime:
    return datetime.now(UTC)


def dedupe_key(incident_id: uuid.UUID) -> str:
    return f"incident:{incident_id}:v1"


async def get_run(session: AsyncSession, run_id: uuid.UUID) -> InvestigationRun | None:
    return await session.get(InvestigationRun, run_id)


async def get_run_for_incident(
    session: AsyncSession, incident_id: uuid.UUID
) -> InvestigationRun | None:
    stmt = (
        select(InvestigationRun)
        .where(InvestigationRun.incident_id == incident_id)
        .order_by(InvestigationRun.created_at.desc())
        .limit(1)
    )
    return (await session.execute(stmt)).scalar_one_or_none()


async def ensure_run(
    session: AsyncSession, *, incident_id: uuid.UUID, key: str | None = None
) -> tuple[InvestigationRun, bool]:
    """Return (run, created). Same incident+dedupe returns existing row."""
    key = key or dedupe_key(incident_id)
    stmt = (
        select(InvestigationRun)
        .where(InvestigationRun.incident_id == incident_id, InvestigationRun.dedupe_key == key)
        .limit(1)
    )
    existing = (await session.execute(stmt)).scalar_one_or_none()
    if existing is not None:
        return existing, False
    run = InvestigationRun(incident_id=incident_id, status="queued", dedupe_key=key)
    session.add(run)
    try:
        await session.flush()
        return run, True
    except Exception:
        await session.rollback()
        existing = (await session.execute(stmt)).scalar_one_or_none()
        if existing is None:
            raise
        return existing, False


async def claim_run(
    session: AsyncSession, *, run_id: uuid.UUID, owner: str, lease_seconds: int = LEASE_SECONDS
) -> bool:
    """Claim a queued/running expired-lease run. Returns True if this worker owns it."""
    now = utcnow()
    until = now + timedelta(seconds=lease_seconds)
    result = await session.execute(
        text(
            """
            update investigation_runs
            set status = 'running',
                lease_owner = :owner,
                lease_until = :until,
                attempts = attempts + 1,
                started_at = coalesce(started_at, :now),
                updated_at = :now
            where id = :run_id
              and status in ('queued', 'running')
              and (lease_owner is null or lease_until < :now)
            """
        ),
        {"run_id": run_id, "owner": owner, "until": until, "now": now},
    )
    await session.flush()
    return result.rowcount == 1


async def heartbeat(
    session: AsyncSession, *, run_id: uuid.UUID, owner: str, lease_seconds: int = LEASE_SECONDS
) -> bool:
    now = utcnow()
    until = now + timedelta(seconds=lease_seconds)
    result = await session.execute(
        text(
            """
            update investigation_runs
            set lease_until = :until, updated_at = :now
            where id = :run_id and lease_owner = :owner and status = 'running'
            """
        ),
        {"run_id": run_id, "owner": owner, "until": until, "now": now},
    )
    await session.flush()
    return result.rowcount == 1


async def finish_run_fenced(
    session: AsyncSession,
    *,
    run_id: uuid.UUID,
    owner: str,
    status: str,
    report: dict[str, Any] | None = None,
    metrics: dict[str, Any] | None = None,
    error: str | None = None,
    action_id: uuid.UUID | None = None,
) -> bool:
    """Write terminal/waiting state only if lease is still ours. 0 rows = lost lease."""
    now = utcnow()
    result = await session.execute(
        text(
            """
            update investigation_runs
            set status = :status,
                report = cast(:report as jsonb),
                metrics = cast(:metrics as jsonb),
                error = :error,
                action_id = coalesce(:action_id, action_id),
                lease_owner = null,
                lease_until = null,
                finished_at = :now,
                updated_at = :now
            where id = :run_id and lease_owner = :owner and status = 'running'
            """
        ),
        {
            "run_id": run_id,
            "owner": owner,
            "status": status,
            "report": None if report is None else json_dumps(report),
            "metrics": None if metrics is None else json_dumps(metrics),
            "error": error,
            "action_id": action_id,
            "now": now,
        },
    )
    await session.flush()
    return result.rowcount == 1


def json_dumps(value: dict[str, Any]) -> str:
    import json

    return json.dumps(value, separators=(",", ":"), default=str)


async def mark_cancelled(session: AsyncSession, *, run_id: uuid.UUID) -> InvestigationRun | None:
    run = await get_run(session, run_id)
    if run is None or run.status in TERMINAL:
        return run
    run.status = "cancelled"
    run.lease_owner = None
    run.lease_until = None
    run.finished_at = utcnow()
    run.updated_at = utcnow()
    await session.flush()
    return run


async def requeue_stale(session: AsyncSession, *, limit: int = 20) -> list[uuid.UUID]:
    """Reclaim expired leases. Returns run ids to re-enqueue."""
    now = utcnow()
    result = await session.execute(
        text(
            """
            update investigation_runs
            set status = 'queued', lease_owner = null, lease_until = null, updated_at = :now
            where status = 'running' and lease_until < :now
            returning id
            """
        ),
        {"now": now},
    )
    rows = [r[0] for r in result.fetchall()]
    await session.flush()
    return rows[:limit]


async def list_waiting_for_action(
    session: AsyncSession, *, limit: int = 50
) -> list[InvestigationRun]:
    stmt = (
        select(InvestigationRun)
        .where(
            InvestigationRun.status == "waiting_approval", InvestigationRun.action_id.is_not(None)
        )
        .order_by(InvestigationRun.updated_at.asc())
        .limit(limit)
    )
    return list((await session.execute(stmt)).scalars().all())


async def append_action_outcome_fenced(
    session: AsyncSession, *, run_id: uuid.UUID, action: dict[str, Any]
) -> bool:
    """Patch report with action outcome; only once, only if waiting_approval."""
    run = await get_run(session, run_id)
    if run is None or run.status != "waiting_approval" or not isinstance(run.report, dict):
        return False
    report = dict(run.report)
    evidence = list(report.get("evidence") or [])
    evidence.append(
        {
            "kind": "action_outcome",
            "id": f"action_{action.get('id', run.action_id)}",
            "at": action.get("decided_at") or action.get("updated_at"),
            "detail": str(
                {k: action.get(k) for k in ("status", "type", "target_id") if k in action}
            )[:200],
        }
    )
    report["evidence"] = evidence
    if action.get("status") in {"rejected", "expired", "cancelled", "failed"}:
        unknowns = list(report.get("unknowns") or [])
        msg = f"Action {action.get('id')} ended as {action.get('status')}."
        if msg not in unknowns:
            unknowns.append(msg)
        report["unknowns"] = unknowns
    result = await session.execute(
        text(
            """
            update investigation_runs
            set report = cast(:report as jsonb), status = 'completed',
                lease_owner = null, lease_until = null, updated_at = :now
            where id = :run_id and status = 'waiting_approval'
            """
        ),
        {"run_id": run_id, "report": json_dumps(report), "now": utcnow()},
    )
    await session.flush()
    return result.rowcount == 1


async def slo_summary(session: AsyncSession) -> dict[str, Any]:
    """One-row SLO snapshot from run timestamps. No new metrics store (M9)."""
    result = await session.execute(
        text(
            """
            select
              count(*) filter (where status = 'completed') as completed,
              count(*) filter (where status = 'failed') as failed,
              count(*) filter (where status = 'cancelled') as cancelled,
              count(*) filter (where status in ('queued','running','waiting_approval')) as active,
              percentile_cont(0.95) within group (
                order by extract(epoch from (finished_at - started_at))
              ) filter (where started_at is not null and finished_at is not null) as p95_seconds
            from investigation_runs
            """
        )
    )
    row = result.one()
    p95 = getattr(row, "p95_seconds", None)
    return {
        "completed": int(getattr(row, "completed", 0) or 0),
        "failed": int(getattr(row, "failed", 0) or 0),
        "cancelled": int(getattr(row, "cancelled", 0) or 0),
        "active": int(getattr(row, "active", 0) or 0),
        "p95_investigation_seconds": None if p95 is None else round(float(p95), 3),
    }
