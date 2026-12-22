"""Parking investigator (M6) — evidence, budgets and the tool seam.

The agent never touches a database or a device. It reads an incident through the
hub HTTP API, calls read-only MCP tools, retrieves documentation, and produces a
report whose every claim carries an evidence id or a doc chunk id.
"""

from __future__ import annotations

from src.devicehub.graph import (
    InvestigationResult,
    InvestigatorNotFound,
    investigate,
)
from src.devicehub.report import (
    CitationError,
    InvestigationReport,
    RecommendedAction,
    RootCause,
)

__all__ = [
    "CitationError",
    "InvestigationReport",
    "InvestigationResult",
    "InvestigatorNotFound",
    "RecommendedAction",
    "RootCause",
    "investigate",
]
