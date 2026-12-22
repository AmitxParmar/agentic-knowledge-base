"""Investigator inputs: evidence references, doc chunks, budgets and protocols.

Everything the graph touches that is not the model is a small protocol here, so
the tools and retrieval can be swapped (MCP today, an HTTP MCP server later)
without changing the graph.
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Any, Protocol


@dataclass(frozen=True)
class Budget:
    """Run limits from 06-investigator-agent.md §4. Exhaustion is a gap, not a loop."""

    tool_calls: int = 12
    hypotheses: int = 3
    doc_chunks: int = 8
    seconds: float = 60.0


class ToolFailed(Exception):
    """A read-only tool call failed. The caller records a gap and continues."""


class ToolInvoker(Protocol):
    """Calls a named tool and returns the response envelope from M5."""

    async def call(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]: ...


class DocsRetriever(Protocol):
    """Searches manuals, SOPs and past postmortems. Never telemetry."""

    async def search(self, query: str, *, limit: int) -> list[dict[str, Any]]: ...


@dataclass(frozen=True)
class DocChunk:
    """One retrieved passage the report may cite."""

    document_id: str
    chunk_id: str
    quote: str
    score: float

    def as_evidence(self) -> dict[str, Any]:
        return {
            "kind": "doc_chunk",
            "id": self.chunk_id,
            "at": None,
            "detail": f"document {self.document_id}: {self.quote[:160]}",
        }


#: Evidence-id prefixes that M5 tools and the incident timeline produce.
_KIND_BY_PREFIX = {
    "dev_": "device",
    "evt_": "telemetry",
    "slot_": "slot_state",
    "lot_": "lot",
    "inc_ev_": "slot_event",
}


def kind_of(evidence_id: str) -> str:
    """Map an evidence id to a report kind; unknown prefixes stay ``evidence``."""
    for prefix, kind in _KIND_BY_PREFIX.items():
        if evidence_id.startswith(prefix):
            return kind
    return "evidence"


def incident_evidence(row: dict[str, Any]) -> dict[str, Any]:
    """Turn one `core.incident_evidence` row into a citable reference."""
    kind = str(row.get("kind") or "evidence")
    return {
        "kind": "slot_event" if kind == "slot_event" else kind,
        "id": f"inc_ev_{row['id']}",
        "at": row.get("at"),
        "detail": str(row.get("payload"))[:200],
    }


def tool_evidence(envelope: dict[str, Any]) -> list[dict[str, Any]]:
    """Citable references from a tool envelope, using its own evidence ids."""
    as_of = envelope.get("as_of")
    return [
        {"kind": kind_of(str(evidence_id)), "id": str(evidence_id), "at": as_of, "detail": None}
        for evidence_id in envelope.get("evidence_ids", [])
    ]
