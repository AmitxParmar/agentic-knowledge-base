"""The parking investigator graph (06-investigator-agent.md §3).

One LangGraph run per incident:

    load_incident → collect_evidence → retrieve_docs → hypothesize
                 → verify_evidence → compose_report → finalize

Every node is a plain async function over a small dict state. Nothing here can
change device or slot state: reads come from the hub HTTP API and read-only MCP
tools, and a recommended action is returned as data for a human to approve.
"""

from __future__ import annotations

import json
import logging
import time
from dataclasses import dataclass, field
from datetime import UTC, datetime, timedelta
from functools import partial
from typing import Any, TypedDict, cast

from langgraph.graph import END, StateGraph  # type: ignore[import-untyped]

from src.devicehub.report import (
    CONSEQUENTIAL_ACTION_TYPES,
    EvidenceItem,
    InvestigationReport,
    report_from_model,
    validate_citations,
)
from src.devicehub.types import (
    Budget,
    DocsRetriever,
    ToolFailed,
    ToolInvoker,
    incident_evidence,
    tool_evidence,
)
from src.mcp_servers.hub import HubClient, ToolError
from src.observability.setup import traced_observation
from src.shared import model_gateway
from src.shared.prompts import get_prompt

logger = logging.getLogger(__name__)

#: Evidence is collected around the incident's open time, not around "now".
MARGIN = timedelta(minutes=5)
#: Telemetry rows requested for one incident window.
_HISTORY_LIMIT = 50


class InvestigatorNotFound(Exception):
    """The incident does not exist (or is not visible to this tenant)."""


class InvestigationCancelled(Exception):
    """Run was cancelled; no report should be written."""


class InvestigationState(TypedDict):
    """Run state: one dict, filled in graph order, so no node needs globals."""

    incident_id: str
    incident: dict[str, Any]
    evidence: list[dict[str, Any]]
    chunks: list[dict[str, Any]]
    gaps: list[str]
    tool_calls: int
    started: float
    payload: dict[str, Any]
    report: dict[str, Any]
    degraded: bool
    cancelled: bool


@dataclass
class Investigator:
    """Run dependencies. Swappable so tests never need a hub, DB or model."""

    hub: HubClient
    tools: ToolInvoker
    docs: DocsRetriever
    budget: Budget = field(default_factory=Budget)
    model: str | None = None
    should_stop: Any = None  # async () -> bool


def _iso(value: Any, fallback: datetime) -> str:
    """Hub timestamps arrive as strings; fall back to a computed bound."""
    if not value:
        return fallback.isoformat()
    return str(value)


def _opened_at(incident: dict[str, Any]) -> datetime:
    raw = incident.get("opened_at")
    if not raw:
        return datetime.now(UTC)
    return datetime.fromisoformat(str(raw).replace("Z", "+00:00"))


# ── nodes ────────────────────────────────────────────────────────────────────


async def _load_incident(inv: Investigator, state: InvestigationState) -> dict[str, Any]:
    """Fetch the incident and its evidence timeline. 404 stops the run."""
    try:
        detail = await inv.hub.get(f"/v1/incidents/{state['incident_id']}")
    except ToolError as exc:
        if exc.code == "NOT_FOUND":
            raise InvestigatorNotFound(state["incident_id"]) from exc
        raise

    incident = detail["incident"]
    evidence = [incident_evidence(row) for row in detail.get("evidence", [])]
    return {"incident": incident, "evidence": evidence, "started": time.monotonic()}


async def _collect_evidence(inv: Investigator, state: InvestigationState) -> dict[str, Any]:
    """Device facts via read-only tools. A failure is a gap, never a crash."""
    incident = state["incident"]
    evidence = list(state["evidence"])
    gaps = list(state["gaps"])
    calls = state["tool_calls"]

    device_id = incident.get("device_id")
    if not device_id:
        gaps.append("Incident names no device; sensor history was not collected.")
        return {"evidence": evidence, "gaps": gaps, "tool_calls": calls}

    opened = _opened_at(incident)
    steps: list[tuple[str, dict[str, Any]]] = [
        ("get_device_health", {"device_id": str(device_id)}),
        (
            "get_sensor_history",
            {
                "device_id": str(device_id),
                "from_time": (opened - MARGIN).isoformat(),
                "to_time": (opened + MARGIN).isoformat(),
                "limit": _HISTORY_LIMIT,
            },
        ),
    ]

    for name, arguments in steps:
        # Step 1: stop spending at the budget, and say so.
        if calls >= inv.budget.tool_calls:
            gaps.append(f"Tool budget reached before {name}; evidence is partial.")
            break
        try:
            with traced_observation(f"tool:{name}", as_type="tool", input=arguments) as obs:
                envelope = await inv.tools.call(name, arguments)
                obs.update(output={"evidence_ids": envelope.get("evidence_ids", [])})
        except ToolFailed as exc:
            gaps.append(f"{name} failed: {exc}")
            continue
        calls += 1
        evidence.extend(tool_evidence(envelope))

    return {"evidence": evidence, "gaps": gaps, "tool_calls": calls}


async def _retrieve_docs(inv: Investigator, state: InvestigationState) -> dict[str, Any]:
    """Manuals/SOPs/postmortems for the incident's subject. No docs is allowed."""
    gaps = list(state["gaps"])
    query = " ".join(
        part for part in (state["incident"].get("title"), state["incident"].get("rule_id")) if part
    )
    try:
        chunks = await inv.docs.search(query, limit=inv.budget.doc_chunks)
    except Exception as exc:  # retrieval outage must not kill the run
        logger.warning("investigator: docs retrieval failed: %s", exc)
        return {"chunks": [], "gaps": [*gaps, f"Documentation retrieval failed: {exc}"]}
    if not chunks:
        gaps.append("No documentation matched this incident.")
    return {"chunks": chunks, "gaps": gaps}


def _prompt(state: InvestigationState) -> list[dict[str, str]]:
    """Two messages: the versioned system prompt and the evidence bundle."""
    system = get_prompt("parking.investigator").text
    incident = state["incident"]
    evidence_lines = [
        f"- {item['id']} ({item['kind']}) at {item.get('at')}: {item.get('detail') or ''}"
        for item in state["evidence"]
    ]
    doc_lines = [
        f"- {chunk['id']} ({chunk['kind']}): {chunk.get('detail') or ''}"
        for chunk in state["chunks"]
    ]
    user = "\n".join(
        [
            f"Incident: {incident.get('title')}",
            f"Rule: {incident.get('rule_id')}  Severity: {incident.get('severity')}",
            f"Occurrences: {incident.get('occurrence_count')}  Opened: {incident.get('opened_at')}",
            f"Detail: {json.dumps(incident.get('detail'))}",
            "",
            "Evidence:",
            *(evidence_lines or ["- none"]),
            "",
            "Documentation:",
            *(doc_lines or ["- none"]),
            "",
            "Gaps already known:",
            *(state["gaps"] or ["- none"]),
        ]
    )
    return [{"role": "system", "content": system}, {"role": "user", "content": user}]


async def _hypothesize(inv: Investigator, state: InvestigationState) -> dict[str, Any]:
    """One model call. Invalid output gets one repair attempt, then degraded mode."""
    messages = _prompt(state)
    for attempt in (1, 2):
        try:
            with traced_observation(
                "model:investigator", as_type="generation", input={"messages": len(messages)}
            ) as obs:
                raw = await model_gateway.complete(
                    messages,
                    model=inv.model,
                    temperature=0.0,
                    max_tokens=1500,
                    prompt_version=get_prompt("parking.investigator").label,
                )
                obs.update(output={"chars": len(raw)})
            payload = json.loads(raw)
            if not isinstance(payload, dict):
                raise ValueError("model did not return a JSON object")
            return {"payload": payload, "degraded": False}
        except Exception as exc:
            logger.warning("investigator: model attempt %s failed: %s", attempt, exc)
            if attempt == 2:
                return {
                    "payload": {},
                    "degraded": True,
                    "gaps": [*state["gaps"], f"Model unavailable or invalid: {exc}"],
                }
    return {"payload": {}, "degraded": True}


def _verify_evidence(inv: Investigator, state: InvestigationState) -> dict[str, Any]:
    """Build the report and strip every citation the run did not produce."""
    known = {item["id"] for item in state["evidence"]} | {chunk["id"] for chunk in state["chunks"]}
    if state["degraded"]:
        report = _degraded_report(state)
    else:
        report = report_from_model(
            state["payload"],
            incident_id=state["incident_id"],
            evidence=[EvidenceItem(**item) for item in state["evidence"]],
            model=inv.model or "gateway/default",
        )
    return {"report": validate_citations(report, known).model_dump()}


def _compose_report(inv: Investigator, state: InvestigationState) -> dict[str, Any]:
    """Final wording fix-ups: no claim of a performed action, gaps listed."""
    report = dict(state["report"])
    unknowns = list(report.get("unknowns") or [])
    for gap in state["gaps"]:
        if gap not in unknowns:
            unknowns.append(gap)
    report["unknowns"] = unknowns

    # Step 1: an action is a request; it can never read as already done, and a
    # known consequential type can never be presented as informational.
    action = report.get("recommended_action")
    if action and (
        action.get("risk") not in {"informational", "consequential"}
        or action.get("type") in CONSEQUENTIAL_ACTION_TYPES
    ):
        report["recommended_action"] = {**action, "risk": "consequential"}
    return {"report": report}


def _finalize(inv: Investigator, state: InvestigationState) -> dict[str, Any]:
    """Stamp provenance. The report is the run's only output."""
    report = {**state["report"], "prompt_version": "parking-investigator@1"}
    return {"report": report}


def _degraded_report(state: InvestigationState) -> InvestigationReport:
    """Deterministic report from evidence alone (06-investigator-agent.md §8)."""
    incident = state["incident"]
    return InvestigationReport(
        incident_id=state["incident_id"],
        summary=f"{incident.get('title')} (rule {incident.get('rule_id')}); report generated without a model.",
        symptoms=[str(incident.get("title"))],
        evidence=[EvidenceItem(**item) for item in state["evidence"]],
        root_causes=[],
        recommended_action=None,
        confidence=None,
        unknowns=[
            "Root cause could not be analysed: the model was unavailable or returned invalid output.",
            "Operator should review the evidence timeline directly.",
        ],
        model=None,
        degraded=True,
    )


# ── wiring ───────────────────────────────────────────────────────────────────


def build_graph(inv: Investigator, *, checkpointer: Any = None) -> Any:
    """Compile the graph. Pass a checkpointer + thread_id config for M8 durability."""
    builder = StateGraph(InvestigationState)

    async def _guard(name: str, fn: Any, state: InvestigationState) -> dict[str, Any]:
        if inv.should_stop and await inv.should_stop():
            return {"cancelled": True}
        out = fn(inv, state)
        if hasattr(out, "__await__"):
            return await out
        return out

    nodes = [
        ("load_incident", _load_incident),
        ("collect_evidence", _collect_evidence),
        ("retrieve_docs", _retrieve_docs),
        ("hypothesize", _hypothesize),
        ("verify_evidence", _verify_evidence),
        ("compose_report", _compose_report),
        ("finalize", _finalize),
    ]
    for name, fn in nodes:
        builder.add_node(name, partial(_guard, name, fn))

    def _route(state: InvestigationState) -> str:
        return "cancelled" if state.get("cancelled") else "next"

    builder.set_entry_point("load_incident")
    order = [n for n, _ in nodes]
    for cur, nxt in zip(order, [*order[1:], "__end__"], strict=False):
        target = END if nxt == "__end__" else nxt
        builder.add_conditional_edges(cur, _route, {"next": target, "cancelled": END})
    return builder.compile(checkpointer=checkpointer)


# ponytail: keep old name; callers/tests may import it.
_build = build_graph


@dataclass
class InvestigationResult:
    """What a caller gets back: the report plus the run's accounting."""

    report: InvestigationReport
    evidence: list[dict[str, Any]]
    gaps: list[str]
    tool_calls: int
    elapsed_seconds: float


async def investigate(
    incident_id: str,
    *,
    inv: Investigator,
    run_id: str | None = None,
    checkpointer: Any = None,
    graph: Any = None,
) -> InvestigationResult:
    """Run the graph once for one incident. If run_id+checkpointer are given, LangGraph
    resumes from the last checkpoint for that thread.
    """
    initial: InvestigationState = {
        "incident_id": incident_id,
        "incident": {},
        "evidence": [],
        "chunks": [],
        "gaps": [],
        "tool_calls": 0,
        "started": time.monotonic(),
        "payload": {},
        "report": {},
        "degraded": False,
        "cancelled": False,
    }
    compiled = graph or build_graph(inv, checkpointer=checkpointer)
    config = {"configurable": {"thread_id": run_id}} if run_id else None
    final = cast(InvestigationState, await compiled.ainvoke(initial, config=config))
    if final.get("cancelled"):
        raise InvestigationCancelled(incident_id)

    elapsed = time.monotonic() - final["started"]
    if elapsed > inv.budget.seconds and final.get("report"):
        final["report"].setdefault("unknowns", []).append(
            f"Run exceeded the {inv.budget.seconds:.0f} s budget."
        )

    return InvestigationResult(
        report=InvestigationReport.model_validate(final["report"]),
        evidence=final["evidence"],
        gaps=final["gaps"],
        tool_calls=final["tool_calls"],
        elapsed_seconds=round(elapsed, 3),
    )
