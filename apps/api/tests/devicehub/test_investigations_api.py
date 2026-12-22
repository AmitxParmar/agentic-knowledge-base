"""M8 T4: investigation run API enqueues once per dedupe key."""

from __future__ import annotations

import uuid
from types import SimpleNamespace
from unittest.mock import AsyncMock

import pytest
from fastapi import FastAPI
from fastapi.testclient import TestClient

from src.auth.stub import get_user_id
from src.devicehub import router as dh_router
from src.shared.database import get_session


@pytest.fixture()
def client(monkeypatch: pytest.MonkeyPatch):
    app = FastAPI()
    app.include_router(dh_router.router)
    session = AsyncMock()
    session.commit = AsyncMock()
    app.dependency_overrides[get_user_id] = lambda: uuid.uuid4()
    app.dependency_overrides[get_session] = lambda: session

    run_id = uuid.uuid4()
    incident_id = uuid.uuid4()
    run = SimpleNamespace(
        id=run_id,
        incident_id=incident_id,
        status="queued",
        action_id=None,
        attempts=0,
        report=None,
        error=None,
    )
    calls = {"n": 0}

    async def fake_ensure(_session, *, incident_id):
        calls["n"] += 1
        return run, calls["n"] == 1

    async def fake_get(_session, rid):
        return run if rid == run_id else None

    enqueued: list[uuid.UUID] = []

    async def fake_enqueue(rid):
        enqueued.append(rid)

    monkeypatch.setattr(dh_router.runs, "ensure_run", fake_ensure)
    monkeypatch.setattr(dh_router.runs, "get_run", fake_get)
    monkeypatch.setattr(dh_router, "enqueue_investigation", fake_enqueue)
    return TestClient(app), run_id, incident_id, enqueued


def test_second_post_returns_same_run_and_no_second_enqueue(client) -> None:
    c, run_id, incident_id, enqueued = client
    r1 = c.post("/investigations", json={"incident_id": str(incident_id)})
    r2 = c.post("/investigations", json={"incident_id": str(incident_id)})
    assert r1.status_code == 202
    assert r2.status_code == 202
    assert r1.json()["run_id"] == str(run_id)
    assert r2.json()["run_id"] == str(run_id)
    assert enqueued == [run_id]


def test_get_unknown_returns_404(client) -> None:
    c, *_ = client
    r = c.get(f"/investigations/{uuid.uuid4()}")
    assert r.status_code == 404
