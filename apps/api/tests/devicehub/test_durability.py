"""M8 durability gates."""

from __future__ import annotations

import json
import uuid
from typing import Any

import httpx
import pytest
from langgraph.checkpoint.memory import MemorySaver

from src.devicehub import graph
from src.devicehub.graph import Investigator, investigate
from src.mcp_servers.hub import HubClient

INCIDENT_ID = "b1c2d3e4-0000-4000-8000-000000000001"
DEVICE_ID = "d1c2d3e4-0000-4000-8000-000000000002"
INCIDENT = {
    "id": INCIDENT_ID,
    "tenant_id": "t1",
    "rule_id": "PARK-003",
    "subject_type": "slot",
    "subject_id": "s1",
    "device_id": DEVICE_ID,
    "severity": "warning",
    "status": "open",
    "title": "A-01 occupied without a reservation",
    "detail": {"slot_id": "s1"},
    "occurrence_count": 1,
    "opened_at": "2026-11-25T10:00:00Z",
    "updated_at": "2026-11-25T10:00:00Z",
}
TIMELINE = [
    {
        "id": 6,
        "kind": "slot_event",
        "payload": {"to": "OCCUPIED"},
        "added_by": "ingest",
        "at": "2026-11-25T09:59:58Z",
    }
]
DOC = {"kind": "doc_chunk", "id": "chunk-doc-1", "at": None, "detail": "doc: recalibrate sensor"}


def _hub() -> HubClient:
    def handler(request: httpx.Request) -> httpx.Response:
        if request.url.path == f"/v1/incidents/{INCIDENT_ID}":
            return httpx.Response(200, json={"incident": INCIDENT, "evidence": TIMELINE})
        if request.url.path == f"/v1/devices/{DEVICE_ID}":
            return httpx.Response(
                200,
                json={"id": DEVICE_ID, "status": "online", "last_seen_at": "2026-11-25T10:00:00Z"},
            )
        return httpx.Response(404, json={"error": "not found"})

    return HubClient("http://hub.test", "t", transport=httpx.MockTransport(handler))


class FakeTools:
    def __init__(self):
        self.calls = 0

    async def call(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        self.calls += 1
        return {
            "data": {"device_id": DEVICE_ID, "online": True},
            "evidence_ids": [f"dev_{DEVICE_ID}" if name == "get_device_health" else "evt_101"],
            "as_of": "2026-11-25T10:00:05Z",
            "truncated": False,
            "next_cursor": None,
        }


class FakeDocs:
    async def search(self, query: str, *, limit: int) -> list[dict[str, Any]]:
        return [DOC]


def _reply() -> str:
    return json.dumps(
        {
            "summary": "Slot occupied without reservation.",
            "symptoms": ["occupied"],
            "root_causes": [
                {
                    "hypothesis": "sensor fault",
                    "confidence": 0.7,
                    "supporting": ["inc_ev_6", "chunk-doc-1"],
                    "contradicting": [],
                }
            ],
            "recommended_action": None,
            "confidence": 0.7,
            "unknowns": [],
        }
    )


@pytest.mark.asyncio
async def test_checkpoint_same_thread_reads_same_final_state(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    async def reply(*args: Any, **kwargs: Any) -> str:
        return _reply()

    monkeypatch.setattr(graph.model_gateway, "complete", reply)
    inv = Investigator(hub=_hub(), tools=FakeTools(), docs=FakeDocs())
    saver = MemorySaver()
    run_id = str(uuid.uuid4())

    r1 = await investigate(INCIDENT_ID, inv=inv, run_id=run_id, checkpointer=saver)
    r2 = await investigate(INCIDENT_ID, inv=inv, run_id=run_id, checkpointer=saver)

    assert r1.report.model_dump() == r2.report.model_dump()


@pytest.mark.asyncio
async def test_fenced_write_only_one_finisher_wins() -> None:
    from unittest.mock import AsyncMock, MagicMock

    from src.devicehub import runs

    run_id = uuid.uuid4()
    session1, session2 = AsyncMock(), AsyncMock()
    session1.execute.return_value = MagicMock(rowcount=1)
    session2.execute.return_value = MagicMock(rowcount=0)
    ok1 = await runs.finish_run_fenced(
        session1, run_id=run_id, owner="w1", status="completed", report={"r": 1}
    )
    ok2 = await runs.finish_run_fenced(
        session2, run_id=run_id, owner="w2", status="completed", report={"r": 2}
    )
    assert (ok1, ok2) == (True, False)


@pytest.mark.asyncio
async def test_lease_reclaim_marks_expired_running_queued() -> None:
    from unittest.mock import AsyncMock, MagicMock

    from src.devicehub import runs

    run_id = uuid.uuid4()
    session = AsyncMock()
    result = MagicMock()
    result.fetchall.return_value = [(run_id,)]
    session.execute.return_value = result
    ids = await runs.requeue_stale(session)
    assert ids == [run_id]


@pytest.mark.asyncio
async def test_cancel_stops_graph_without_report(monkeypatch: pytest.MonkeyPatch) -> None:
    from src.devicehub.graph import InvestigationCancelled

    async def reply(*args: Any, **kwargs: Any) -> str:
        return _reply()

    monkeypatch.setattr(graph.model_gateway, "complete", reply)
    inv = Investigator(hub=_hub(), tools=FakeTools(), docs=FakeDocs(), should_stop=lambda: _true())
    with pytest.raises(InvestigationCancelled):
        await investigate(INCIDENT_ID, inv=inv)


async def _true() -> bool:
    return True


@pytest.mark.asyncio
async def test_finish_persists_metrics_and_finished_at() -> None:
    from unittest.mock import AsyncMock, MagicMock

    from src.devicehub import runs

    session = AsyncMock()
    session.execute.return_value = MagicMock(rowcount=1)
    metrics = {"tool_calls": 2, "citation_valid": True, "trace_id": "t-1"}
    ok = await runs.finish_run_fenced(
        session,
        run_id=uuid.uuid4(),
        owner="w1",
        status="completed",
        report={"summary": "ok"},
        metrics=metrics,
    )
    assert ok is True
    params = session.execute.await_args.args[1]
    assert json.loads(params["metrics"]) == metrics


@pytest.mark.asyncio
async def test_slo_summary_reads_percentile() -> None:
    from types import SimpleNamespace
    from unittest.mock import AsyncMock, MagicMock

    from src.devicehub import runs

    session = AsyncMock()
    result = MagicMock()
    result.one.return_value = SimpleNamespace(
        completed=3, failed=1, cancelled=1, active=2, p95_seconds=41.2345
    )
    session.execute.return_value = result

    summary = await runs.slo_summary(session)
    assert summary == {
        "completed": 3,
        "failed": 1,
        "cancelled": 1,
        "active": 2,
        "p95_investigation_seconds": 41.234,
    }


def test_job_id_is_unique_per_enqueue() -> None:
    from src.devicehub.jobs import _job_id

    rid = uuid.uuid4()
    assert _job_id(rid) != _job_id(rid)


def test_action_payload_unwraps_hub_detail() -> None:
    from src.devicehub.jobs import _normalize_action_payload

    action = _normalize_action_payload(
        {
            "action": {"id": "a1", "status": "rejected", "type": "BLOCK_SLOT"},
            "approvals": [{"decision": "rejected", "at": "2026-11-29T13:30:22Z"}],
        }
    )
    assert action["status"] == "rejected"
    assert action["decided_at"] == "2026-11-29T13:30:22Z"


def test_run_metrics_capture_citation_and_trace() -> None:
    from types import SimpleNamespace

    from src.devicehub.jobs import _failure_metrics, _success_metrics

    result = SimpleNamespace(
        tool_calls=2,
        elapsed_seconds=1.5,
        report=SimpleNamespace(degraded=False, rejected_citations=[]),
    )
    assert _success_metrics(result, "t-1") == {
        "tool_calls": 2,
        "duration_seconds": 1.5,
        "degraded": False,
        "citation_valid": True,
        "rejected_citations": [],
        "trace_id": "t-1",
    }
    failed = _failure_metrics(0.0, None, ValueError("boom"))
    assert failed["error_type"] == "ValueError"
    assert failed["citation_valid"] is False


@pytest.mark.asyncio
async def test_trace_is_noop_without_keys(monkeypatch: pytest.MonkeyPatch) -> None:
    from src.observability import setup

    monkeypatch.setattr(setup.settings, "LANGFUSE_PUBLIC_KEY", "")
    with setup.traced_observation("investigation-run", as_type="agent") as obs:
        obs.update(output={"ok": True})
    assert obs.trace_id is None


async def test_outcome_patch_adds_evidence() -> None:
    from unittest.mock import AsyncMock, MagicMock

    from src.devicehub import runs
    from src.devicehub.models import InvestigationRun

    run_id = uuid.uuid4()
    run = InvestigationRun(
        id=run_id,
        incident_id=uuid.uuid4(),
        dedupe_key="k",
        status="waiting_approval",
        report={"evidence": [], "unknowns": []},
    )
    session = AsyncMock()
    session.get.return_value = run
    result = MagicMock(rowcount=1)
    session.execute.return_value = result
    ok = await runs.append_action_outcome_fenced(
        session, run_id=run_id, action={"id": "a1", "status": "rejected"}
    )
    assert ok is True
    # verify update was called
    assert session.execute.await_count == 1
