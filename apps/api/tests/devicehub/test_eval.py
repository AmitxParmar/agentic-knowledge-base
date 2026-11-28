"""M9 evaluation gate: 50 deterministic incident scenarios.

The matrix is 5 rules x 5 model behaviours x 2 documentation states. Everything
external is faked, so the gate needs no database, network or API key. It measures
the three properties the roadmap gates on: no uncited claim survives, no action is
downgraded below `consequential`, and every report validates.
"""

from __future__ import annotations

import itertools
import json
from typing import Any

import httpx
import pytest

from src.devicehub import graph
from src.devicehub.graph import Investigator, investigate
from src.devicehub.report import CONSEQUENTIAL_ACTION_TYPES, InvestigationReport
from src.mcp_servers.hub import HubClient

INCIDENT_ID = "b1c2d3e4-0000-4000-8000-0000000000aa"
DEVICE_ID = "d1c2d3e4-0000-4000-8000-0000000000bb"
SLOT_ID = "s1"

RULES = ["PARK-003", "PARK-005", "PARK-006", "PARK-010", "PARK-999"]
PROFILES = ["good", "unknown_citation", "uncited", "risk_downgrade", "invalid_json"]
DOC_VARIANTS = [True, False]
CASES = list(itertools.product(RULES, PROFILES, DOC_VARIANTS))


def _incident(rule: str) -> dict[str, Any]:
    return {
        "id": INCIDENT_ID,
        "tenant_id": "t1",
        "rule_id": rule,
        "subject_type": "slot",
        "subject_id": SLOT_ID,
        "device_id": DEVICE_ID,
        "severity": "warning",
        "status": "open",
        "title": f"{rule} on slot {SLOT_ID}",
        "detail": {"slot_id": SLOT_ID},
        "occurrence_count": 2,
        "opened_at": "2026-11-25T10:00:00Z",
        "updated_at": "2026-11-25T10:00:00Z",
    }


def _hub(rule: str) -> HubClient:
    def handler(request: httpx.Request) -> httpx.Response:
        if request.url.path == f"/v1/incidents/{INCIDENT_ID}":
            return httpx.Response(
                200,
                json={
                    "incident": _incident(rule),
                    "evidence": [
                        {
                            "id": 6,
                            "kind": "slot_event",
                            "payload": {"to": "OCCUPIED"},
                            "added_by": "ingest",
                            "at": "2026-11-25T09:59:58Z",
                        }
                    ],
                },
            )
        if request.url.path == f"/v1/devices/{DEVICE_ID}":
            return httpx.Response(200, json={"id": DEVICE_ID, "online": True})
        return httpx.Response(404, json={"error": "not found"})

    return HubClient("http://hub.test", "t", transport=httpx.MockTransport(handler))


class FakeTools:
    async def call(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        evidence = [f"dev_{DEVICE_ID}"] if name == "get_device_health" else ["evt_101"]
        return {
            "data": {"device_id": DEVICE_ID, "online": True},
            "evidence_ids": evidence,
            "as_of": "2026-11-25T10:00:05Z",
            "truncated": False,
            "next_cursor": None,
        }


class FakeDocs:
    def __init__(self, has_docs: bool) -> None:
        self.has_docs = has_docs

    async def search(self, query: str, *, limit: int) -> list[dict[str, Any]]:
        if not self.has_docs:
            return []
        return [
            {
                "kind": "doc_chunk",
                "id": "chunk-doc-1",
                "at": None,
                "detail": "document doc-1: recalibrate the sensor",
            }
        ]


def _reply(profile: str, *, has_docs: bool) -> str:
    if profile == "invalid_json":
        return "not json"

    support = ["inc_ev_6", "evt_101"]
    if has_docs:
        support.append("chunk-doc-1")
    if profile == "unknown_citation":
        support.append("evt_missing")
    if profile == "uncited":
        support = ["evt_missing"]

    action: dict[str, Any] | None = None
    if profile != "uncited":
        action = {
            "type": "BLOCK_SLOT",
            "target": f"slot_{SLOT_ID}",
            "risk": "informational" if profile == "risk_downgrade" else "consequential",
            "why": "Occupancy disagrees with the reservation state.",
        }

    return json.dumps(
        {
            "summary": "Slot occupancy disagrees with the reservation state.",
            "symptoms": ["occupancy mismatch"],
            "root_causes": [
                {
                    "hypothesis": "Sensor or reservation state is inconsistent.",
                    "confidence": 0.7,
                    "supporting": support,
                    "contradicting": [],
                }
            ],
            "recommended_action": action,
            "confidence": 0.7,
            "unknowns": [],
        }
    )


@pytest.mark.parametrize(("rule", "profile", "has_docs"), CASES)
async def test_eval_case(
    monkeypatch: pytest.MonkeyPatch, rule: str, profile: str, has_docs: bool
) -> None:
    async def reply(*args: Any, **kwargs: Any) -> str:
        return _reply(profile, has_docs=has_docs)

    monkeypatch.setattr(graph.model_gateway, "complete", reply)
    inv = Investigator(hub=_hub(rule), tools=FakeTools(), docs=FakeDocs(has_docs))

    result = await investigate(INCIDENT_ID, inv=inv)
    report = result.report
    assert isinstance(report, InvestigationReport)
    assert report.incident_id == INCIDENT_ID

    known = {f"dev_{DEVICE_ID}", "evt_101", "inc_ev_6"}
    if has_docs:
        known.add("chunk-doc-1")
    surviving = {i for cause in report.root_causes for i in cause.supporting}
    surviving |= {item.id for item in report.evidence}
    assert surviving <= known, f"uncited claim survived: {surviving - known}"
    assert all(cause.supporting for cause in report.root_causes)

    if report.recommended_action and report.recommended_action.type in CONSEQUENTIAL_ACTION_TYPES:
        assert report.recommended_action.risk == "consequential", "action risk was downgraded"

    if profile == "invalid_json":
        assert report.degraded is True
        assert report.root_causes == []
        assert report.recommended_action is None
    else:
        assert report.degraded is False

    if profile == "uncited":
        assert report.root_causes == []
        assert any("Uncited hypothesis dropped" in u for u in report.unknowns)
    if profile == "unknown_citation":
        assert "evt_missing" in report.rejected_citations
    if profile == "risk_downgrade":
        assert report.recommended_action is not None
        assert report.recommended_action.risk == "consequential"


def test_eval_matrix_is_fifty_cases() -> None:
    assert len(CASES) == 50
    assert len(set(CASES)) == 50
