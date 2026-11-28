"""M8 T3: run store helpers are fenced and deduped."""

from __future__ import annotations

import uuid
from unittest.mock import AsyncMock, MagicMock

import pytest

from src.devicehub import runs
from src.devicehub.models import InvestigationRun


def _result(rowcount: int = 1, rows: list | None = None):
    r = MagicMock()
    r.rowcount = rowcount
    r.fetchall.return_value = rows or []
    return r


@pytest.mark.asyncio
async def test_ensure_run_dedupes_same_incident() -> None:
    incident_id = uuid.uuid4()
    existing = InvestigationRun(incident_id=incident_id, dedupe_key=runs.dedupe_key(incident_id))
    session = AsyncMock()
    # first select finds existing
    scalars = MagicMock()
    scalars.scalar_one_or_none.return_value = existing
    session.execute.return_value = scalars

    run, created = await runs.ensure_run(session, incident_id=incident_id)
    assert run is existing
    assert created is False
    session.add.assert_not_called()


@pytest.mark.asyncio
async def test_ensure_run_creates_new() -> None:
    incident_id = uuid.uuid4()
    session = AsyncMock()
    session.add = MagicMock()
    scalars = MagicMock()
    scalars.scalar_one_or_none.return_value = None
    session.execute.return_value = scalars
    session.flush = AsyncMock()

    run, created = await runs.ensure_run(session, incident_id=incident_id)
    assert created is True
    assert run.incident_id == incident_id
    assert run.status == "queued"
    session.add.assert_called_once()
    session.flush.assert_awaited()


@pytest.mark.asyncio
async def test_claim_success_and_failure() -> None:
    session = AsyncMock()
    session.execute.return_value = _result(rowcount=1)
    ok = await runs.claim_run(session, run_id=uuid.uuid4(), owner="w1")
    assert ok is True

    session.execute.return_value = _result(rowcount=0)
    ok = await runs.claim_run(session, run_id=uuid.uuid4(), owner="w1")
    assert ok is False


@pytest.mark.asyncio
async def test_fenced_finish_returns_zero_on_lost_lease() -> None:
    session = AsyncMock()
    session.execute.return_value = _result(rowcount=0)
    ok = await runs.finish_run_fenced(
        session, run_id=uuid.uuid4(), owner="w-stale", status="completed", report={"ok": True}
    )
    assert ok is False

    session.execute.return_value = _result(rowcount=1)
    ok = await runs.finish_run_fenced(
        session, run_id=uuid.uuid4(), owner="w1", status="completed", report={"ok": True}
    )
    assert ok is True


@pytest.mark.asyncio
async def test_append_outcome_only_when_waiting() -> None:
    run_id = uuid.uuid4()
    run = InvestigationRun(
        id=run_id,
        incident_id=uuid.uuid4(),
        dedupe_key="k",
        status="completed",
        report={"evidence": []},
    )
    session = AsyncMock()
    session.get.return_value = run
    ok = await runs.append_action_outcome_fenced(
        session, run_id=run_id, action={"id": "a1", "status": "completed"}
    )
    assert ok is False
