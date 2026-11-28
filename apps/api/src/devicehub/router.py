"""DeviceHub investigation run endpoints (M8)."""

from __future__ import annotations

import uuid
from datetime import datetime

from fastapi import APIRouter, Depends, HTTPException
from pydantic import BaseModel
from sqlalchemy.ext.asyncio import AsyncSession

from src.auth.stub import get_user_id
from src.devicehub import runs
from src.devicehub.jobs import enqueue_investigation
from src.shared.database import get_session

router = APIRouter()


class InvestigationCreateRequest(BaseModel):
    incident_id: uuid.UUID


class InvestigationRunResponse(BaseModel):
    run_id: uuid.UUID
    incident_id: uuid.UUID
    status: str
    action_id: uuid.UUID | None = None
    attempts: int = 0
    report: dict | None = None
    metrics: dict | None = None
    error: str | None = None
    started_at: datetime | None = None
    finished_at: datetime | None = None


def _resp(run: runs.InvestigationRun) -> InvestigationRunResponse:
    return InvestigationRunResponse(
        run_id=run.id,
        incident_id=run.incident_id,
        status=run.status,
        action_id=run.action_id,
        attempts=run.attempts,
        report=run.report,
        metrics=getattr(run, "metrics", None),
        error=run.error,
        started_at=getattr(run, "started_at", None),
        finished_at=getattr(run, "finished_at", None),
    )


@router.post("/investigations", response_model=InvestigationRunResponse, status_code=202)
async def create_investigation(
    body: InvestigationCreateRequest,
    _user_id: uuid.UUID = Depends(get_user_id),
    session: AsyncSession = Depends(get_session),
) -> InvestigationRunResponse:
    run, created = await runs.ensure_run(session, incident_id=body.incident_id)
    await session.commit()
    if created:
        await enqueue_investigation(run.id)
    return _resp(run)


@router.get("/investigations/{run_id}", response_model=InvestigationRunResponse)
async def get_investigation(
    run_id: uuid.UUID,
    _user_id: uuid.UUID = Depends(get_user_id),
    session: AsyncSession = Depends(get_session),
) -> InvestigationRunResponse:
    run = await runs.get_run(session, run_id)
    if run is None:
        raise HTTPException(status_code=404, detail="investigation run not found")
    return _resp(run)


@router.post("/investigations/{run_id}/cancel", response_model=InvestigationRunResponse)
async def cancel_investigation(
    run_id: uuid.UUID,
    _user_id: uuid.UUID = Depends(get_user_id),
    session: AsyncSession = Depends(get_session),
) -> InvestigationRunResponse:
    run = await runs.mark_cancelled(session, run_id=run_id)
    if run is None:
        raise HTTPException(status_code=404, detail="investigation run not found")
    await session.commit()
    return _resp(run)
