"""Report schema and the citation validator (06-investigator-agent.md §6).

The validator is the point of the whole module: a claim that names an evidence id
or chunk id nobody produced is not softened, it is removed, and the report says
so in `unknowns`.
"""

from __future__ import annotations

from typing import Any, Literal

from pydantic import BaseModel, Field

PROMPT_VERSION = "parking-investigator@1"

Risk = Literal["informational", "consequential"]

#: Mirror of the Rust catalog's consequential tier. The hub rejects unknown
#: types; this guard stops the model lowering a known consequential type.
CONSEQUENTIAL_ACTION_TYPES = frozenset({"BLOCK_SLOT", "UNBLOCK_SLOT", "ADJUST_RESERVATION"})


class CitationError(Exception):
    """Report rejected: it cannot be made valid without inventing evidence."""


class EvidenceItem(BaseModel):
    kind: str
    id: str
    at: str | None = None
    detail: str | None = None


class RootCause(BaseModel):
    hypothesis: str
    confidence: float = Field(ge=0.0, le=1.0)
    supporting: list[str] = Field(default_factory=list)
    contradicting: list[str] = Field(default_factory=list)


class RecommendedAction(BaseModel):
    """A request an operator may approve. Never executed here (ADR-0005)."""

    type: str
    target: str
    risk: Risk = "consequential"
    why: str


class InvestigationReport(BaseModel):
    incident_id: str
    summary: str
    symptoms: list[str] = Field(default_factory=list)
    evidence: list[EvidenceItem] = Field(default_factory=list)
    root_causes: list[RootCause] = Field(default_factory=list)
    recommended_action: RecommendedAction | None = None
    confidence: float | None = Field(default=None, ge=0.0, le=1.0)
    unknowns: list[str] = Field(default_factory=list)
    model: str | None = None
    prompt_version: str = PROMPT_VERSION
    degraded: bool = False
    rejected_citations: list[str] = Field(default_factory=list)


def validate_citations(report: InvestigationReport, known_ids: set[str]) -> InvestigationReport:
    """Drop every citation the run did not produce, and record the drops.

    - `evidence` items with unknown ids are removed.
    - Unknown ids in `supporting`/`contradicting` are removed.
    - A root cause left with no support is not a root cause: it becomes an
      unknown, so the report never asserts something uncited.
    """
    rejected: list[str] = []

    kept_evidence = []
    for item in report.evidence:
        if item.id in known_ids:
            kept_evidence.append(item)
        else:
            rejected.append(item.id)

    root_causes: list[RootCause] = []
    unknowns = list(report.unknowns)
    for cause in report.root_causes:
        supporting = [i for i in cause.supporting if i in known_ids]
        contradicting = [i for i in cause.contradicting if i in known_ids]
        rejected.extend(i for i in cause.supporting if i not in known_ids)
        rejected.extend(i for i in cause.contradicting if i not in known_ids)
        if not supporting:
            unknowns.append(f"Uncited hypothesis dropped: {cause.hypothesis}")
            continue
        root_causes.append(
            cause.model_copy(update={"supporting": supporting, "contradicting": contradicting})
        )

    if not root_causes and not report.degraded:
        unknowns.append("No root cause survived citation validation.")

    return report.model_copy(
        update={
            "evidence": kept_evidence,
            "root_causes": root_causes,
            "unknowns": unknowns,
            "rejected_citations": sorted(set(rejected)),
        }
    )


def report_from_model(
    payload: dict[str, Any],
    *,
    incident_id: str,
    evidence: list[EvidenceItem],
    model: str | None,
) -> InvestigationReport:
    """Build a report from model JSON. Raises on schema violations."""
    causes = []
    for raw in payload.get("root_causes") or []:
        # Step 1: a confidence the schema accepts, clamped rather than fatal.
        confidence = float(raw.get("confidence", 0.0))
        causes.append(
            RootCause(
                hypothesis=str(raw.get("hypothesis", "")).strip() or "unspecified",
                confidence=min(max(confidence, 0.0), 1.0),
                supporting=[str(i) for i in raw.get("supporting") or []],
                contradicting=[str(i) for i in raw.get("contradicting") or []],
            )
        )

    action = payload.get("recommended_action") or None
    return InvestigationReport(
        incident_id=incident_id,
        summary=str(payload.get("summary", "")).strip(),
        symptoms=[str(s) for s in payload.get("symptoms") or []],
        evidence=evidence,
        root_causes=causes,
        recommended_action=RecommendedAction(**action) if action else None,
        confidence=payload.get("confidence"),
        unknowns=[str(u) for u in payload.get("unknowns") or []],
        model=model,
    )
