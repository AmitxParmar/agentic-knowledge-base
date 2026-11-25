"""M6 gate: the investigator produces a cited report without changing anything.

Everything external is faked here — hub, MCP tools, docs retrieval, model — so
the gate is deterministic and needs no database, network or API key.
"""

from __future__ import annotations

import json
from typing import Any

import httpx
import pytest

from src.devicehub import graph
from src.devicehub.graph import Investigator, InvestigatorNotFound, investigate
from src.devicehub.report import InvestigationReport
from src.devicehub.tools import ALLOWED_TOOLS, McpToolInvoker
from src.devicehub.types import Budget, ToolFailed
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
    "detail": {"slot_id": "s1", "physical": "OCCUPIED", "reservation_id": None},
    "occurrence_count": 2,
    "opened_at": "2026-11-25T10:00:00Z",
    "updated_at": "2026-11-25T10:00:00Z",
    "resolved_at": None,
    "resolution": None,
}

TIMELINE = [
    {
        "id": 5,
        "kind": "rule_hit",
        "payload": {"rule_id": "PARK-003", "physical": "OCCUPIED"},
        "added_by": "rule-engine",
        "at": "2026-11-25T10:00:00Z",
    },
    {
        "id": 6,
        "kind": "slot_event",
        "payload": {"to": "OCCUPIED", "device_id": DEVICE_ID},
        "added_by": "ingest",
        "at": "2026-11-25T09:59:58Z",
    },
]

DOC = {
    "kind": "doc_chunk",
    "id": "chunk-doc-1",
    "at": None,
    "detail": "document doc-1: Recalibrate the ultrasonic sensor when occupancy flips without a vehicle.",
}


def _hub(**kwargs: Any) -> HubClient:
    def handler(request: httpx.Request) -> httpx.Response:
        if request.url.path == f"/v1/incidents/{INCIDENT_ID}":
            return httpx.Response(200, json={"incident": INCIDENT, "evidence": TIMELINE})
        if request.url.path == "/v1/incidents/missing":
            return httpx.Response(404, json={"error": "not found"})
        if request.url.path == f"/v1/devices/{DEVICE_ID}":
            return httpx.Response(
                200,
                json={
                    "id": DEVICE_ID,
                    "external_id": "PARK-A1",
                    "name": "A1 entry sensor",
                    "kind": "sensor",
                    "model": "HC-SR04",
                    "status": "online",
                    "last_seen_at": "2026-11-25T10:00:00Z",
                    "online": True,
                    "telemetry": {},
                    "updated_at": "2026-11-25T10:00:05Z",
                },
            )
        return httpx.Response(404, json={"error": "unknown"})

    return HubClient("http://hub.test", "t", transport=httpx.MockTransport(handler), **kwargs)


class FakeTools:
    """Stands in for the MCP client; records what was called."""

    def __init__(self, *, failing: set[str] | None = None) -> None:
        self.calls: list[tuple[str, dict[str, Any]]] = []
        self.failing = failing or set()

    async def call(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        self.calls.append((name, arguments))
        if name in self.failing:
            raise ToolFailed(f"{name} failed: UPSTREAM_ERROR")
        if name == "get_device_health":
            return {
                "data": {"device_id": DEVICE_ID, "online": True, "heartbeat_age_seconds": 4.0},
                "evidence_ids": [f"dev_{DEVICE_ID}"],
                "as_of": "2026-11-25T10:00:05Z",
                "truncated": False,
                "next_cursor": None,
            }
        return {
            "data": {"frames": [{"seq": 1, "distance_cm": 41.0}]},
            "evidence_ids": ["evt_101"],
            "as_of": "2026-11-25T10:00:04Z",
            "truncated": False,
            "next_cursor": None,
        }


class FakeDocs:
    def __init__(self, chunks: list[dict[str, Any]] | None = None) -> None:
        self.chunks = [DOC] if chunks is None else chunks
        self.queries: list[str] = []

    async def search(self, query: str, *, limit: int) -> list[dict[str, Any]]:
        self.queries.append(query)
        return self.chunks[:limit]


def _model_reply(*, support: list[str] | None = None) -> str:
    return json.dumps(
        {
            "summary": "Slot A-01 reported occupied with no reservation, likely a miscalibrated sensor.",
            "symptoms": ["occupied without reservation", "repeat occupancy frames"],
            "root_causes": [
                {
                    "hypothesis": "Ultrasonic sensor miscalibration produces false occupancy.",
                    "confidence": 0.72,
                    "supporting": support
                    if support is not None
                    else ["inc_ev_6", "evt_101", "chunk-doc-1"],
                    "contradicting": [],
                }
            ],
            "recommended_action": {
                "type": "RECALIBRATE_SENSOR",
                "target": f"slot_{INCIDENT['detail']['slot_id']}",
                "risk": "consequential",
                "why": "Two consecutive occupancy mismatches on a single sensor.",
            },
            "confidence": 0.72,
            "unknowns": ["No calibration record for this slot."],
        }
    )


def _investigator(
    *, tools: FakeTools | None = None, docs: FakeDocs | None = None, budget: Budget | None = None
) -> Investigator:
    return Investigator(
        hub=_hub(),
        tools=tools or FakeTools(),
        docs=docs or FakeDocs(),
        budget=budget or Budget(),
    )


@pytest.fixture(autouse=True)
def _no_network(monkeypatch: pytest.MonkeyPatch) -> None:
    """Any accidental provider call in a test must fail loudly, not dial out."""
    from src.shared.model_gateway import ProviderError

    async def _explode(*args: Any, **kwargs: Any) -> str:
        raise ProviderError("gateway down")

    monkeypatch.setattr(graph.model_gateway, "complete", _explode)


# ── reference incident ───────────────────────────────────────────────────────


async def test_reference_report_cites_slot_event_and_doc_chunk(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    async def reply(*args: Any, **kwargs: Any) -> str:
        return _model_reply()

    monkeypatch.setattr(graph.model_gateway, "complete", reply)
    tools, docs = FakeTools(), FakeDocs()

    result = await investigate(INCIDENT_ID, inv=_investigator(tools=tools, docs=docs))

    report = result.report
    assert report.degraded is False
    assert report.incident_id == INCIDENT_ID
    cited = {i for cause in report.root_causes for i in cause.supporting}
    assert "inc_ev_6" in cited, "must cite the slot event from the incident timeline"
    assert "chunk-doc-1" in cited, "must cite a retrieved doc chunk"
    assert report.recommended_action is not None
    assert report.recommended_action.risk == "consequential"
    # Read-only tool use only, and it stayed inside the budget.
    assert [name for name, _ in tools.calls] == ["get_device_health", "get_sensor_history"]
    assert set(name for name, _ in tools.calls) <= ALLOWED_TOOLS
    assert result.tool_calls == 2


async def test_telemetry_window_centres_on_incident_open(monkeypatch: pytest.MonkeyPatch) -> None:
    async def reply(*args: Any, **kwargs: Any) -> str:
        return _model_reply()

    monkeypatch.setattr(graph.model_gateway, "complete", reply)
    tools = FakeTools()
    await investigate(INCIDENT_ID, inv=_investigator(tools=tools))

    _, args = tools.calls[1]
    assert args["from_time"] == "2026-11-25T09:55:00+00:00"
    assert args["to_time"] == "2026-11-25T10:05:00+00:00"


# ── citation validator ───────────────────────────────────────────────────────


async def test_unknown_evidence_ids_are_rejected(monkeypatch: pytest.MonkeyPatch) -> None:
    async def reply(*args: Any, **kwargs: Any) -> str:
        return _model_reply(support=["inc_ev_6", "evt_does_not_exist"])

    monkeypatch.setattr(graph.model_gateway, "complete", reply)
    result = await investigate(INCIDENT_ID, inv=_investigator())

    cause = result.report.root_causes[0]
    assert cause.supporting == ["inc_ev_6"]
    assert "evt_does_not_exist" in result.report.rejected_citations
    assert all(i.id != "evt_does_not_exist" for i in result.report.evidence)


async def test_uncited_hypothesis_becomes_an_unknown(monkeypatch: pytest.MonkeyPatch) -> None:
    async def reply(*args: Any, **kwargs: Any) -> str:
        return _model_reply(support=["made_up_id"])

    monkeypatch.setattr(graph.model_gateway, "complete", reply)
    result = await investigate(INCIDENT_ID, inv=_investigator())

    assert result.report.root_causes == []
    assert any("Uncited hypothesis dropped" in u for u in result.report.unknowns)


# ── degraded mode and budgets ────────────────────────────────────────────────


async def test_model_outage_returns_a_valid_degraded_report() -> None:
    result = await investigate(INCIDENT_ID, inv=_investigator())

    report = result.report
    assert report.degraded is True
    assert report.confidence is None
    assert report.root_causes == []
    assert report.recommended_action is None
    assert report.evidence, "degraded mode still reports the evidence it collected"
    assert any("Model unavailable" in u for u in report.unknowns)
    assert "prompt_version" in report.model_dump()


async def test_tool_failure_becomes_a_gap_not_a_crash(monkeypatch: pytest.MonkeyPatch) -> None:
    async def reply(*args: Any, **kwargs: Any) -> str:
        return _model_reply()

    monkeypatch.setattr(graph.model_gateway, "complete", reply)
    result = await investigate(
        INCIDENT_ID, inv=_investigator(tools=FakeTools(failing={"get_sensor_history"}))
    )

    assert any("get_sensor_history failed" in g for g in result.gaps)
    assert result.report.root_causes, "a partial run still produces a report"


async def test_tool_budget_stops_evidence_collection(monkeypatch: pytest.MonkeyPatch) -> None:
    async def reply(*args: Any, **kwargs: Any) -> str:
        return _model_reply()

    monkeypatch.setattr(graph.model_gateway, "complete", reply)
    tools = FakeTools()
    result = await investigate(
        INCIDENT_ID, inv=_investigator(tools=tools, budget=Budget(tool_calls=1))
    )

    assert len(tools.calls) == 1
    assert any("Tool budget reached" in g for g in result.gaps)


async def test_missing_docs_still_yields_a_report(monkeypatch: pytest.MonkeyPatch) -> None:
    async def reply(*args: Any, **kwargs: Any) -> str:
        return _model_reply(support=["inc_ev_6"])

    monkeypatch.setattr(graph.model_gateway, "complete", reply)
    result = await investigate(INCIDENT_ID, inv=_investigator(docs=FakeDocs(chunks=[])))

    assert any("No documentation matched" in g for g in result.gaps)
    assert result.report.root_causes[0].supporting == ["inc_ev_6"]


async def test_missing_incident_raises_not_found() -> None:
    with pytest.raises(InvestigatorNotFound):
        await investigate("missing", inv=_investigator())


# ── tool policy ──────────────────────────────────────────────────────────────


def test_no_write_tool_is_reachable() -> None:
    forbidden = {"request_action", "resolve_incident", "block_slot", "set_threshold"}
    assert not ALLOWED_TOOLS & forbidden


async def test_invoker_refuses_a_tool_outside_the_allowlist() -> None:
    class Client:
        async def call_tool(self, name: str, arguments: dict[str, Any]) -> Any:
            raise AssertionError("must not reach the server")

    invoker = McpToolInvoker(Client())
    with pytest.raises(ToolFailed):
        await invoker.call("resolve_incident", {"incident_id": INCIDENT_ID})


def test_report_schema_rejects_an_out_of_range_confidence() -> None:
    with pytest.raises(ValueError):
        InvestigationReport(incident_id=INCIDENT_ID, summary="x", confidence=1.4)


# ── the real MCP seam ────────────────────────────────────────────────────────


async def test_invoker_reads_a_real_mcp_envelope(monkeypatch: pytest.MonkeyPatch) -> None:
    """`McpToolInvoker` against the actual M5 server + SDK client, not a fake."""
    from mcp.client import Client

    from app.settings import settings
    from src.mcp_servers.servers import iot
    from src.mcp_servers.tokens import mint_token, verify_token

    monkeypatch.setattr(settings, "MCP_TOKEN_SECRET", "test-secret-0123456789-0123456789-abcd")
    principal = verify_token(
        mint_token(
            subject="run-1",
            tenant="t1",
            audience="iot-mcp",
            scopes=["get_device_health"],
            ttl_seconds=60,
        ),
        audience="iot-mcp",
    )
    server = iot.build(principal, _hub())

    async with Client(server, raise_exceptions=True) as client:
        invoker = McpToolInvoker(client)
        envelope = await invoker.call("get_device_health", {"device_id": DEVICE_ID})

    assert envelope["evidence_ids"] == [f"dev_{DEVICE_ID}"]
    assert envelope["data"]["online"] is True
