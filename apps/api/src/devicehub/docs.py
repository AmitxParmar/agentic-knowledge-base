"""Documentation retrieval for the investigator (documents, not telemetry).

Reuses the existing RAG pipeline (`src.retrieval.pipeline.retrieve`) against the
knowledge-base workspace that holds parking manuals, SOPs and postmortems. It is
workspace-scoped and tenant-scoped by configuration; the graph only sees the
`DocsRetriever` protocol, so tests never need a database or an embedding key.
"""

from __future__ import annotations

import uuid

from src.devicehub.types import DocChunk
from src.retrieval.pipeline import retrieve
from src.shared.database import SessionLocal

#: Quote length kept in a citation; the full chunk text stays in the store.
_QUOTE_CHARS = 600


class KnowledgeBaseDocsRetriever:
    """Searches one KB workspace containing the parking documentation."""

    def __init__(self, workspace_id: uuid.UUID, *, top_k: int = 8) -> None:
        self._workspace_id = workspace_id
        self._top_k = top_k

    async def search(self, query: str, *, limit: int) -> list[dict]:
        # Step 1: one short-lived session per search; the pipeline owns the query.
        async with SessionLocal() as session:
            chunks, _hyde_tokens = await retrieve(
                query, self._workspace_id, session, top_k=min(limit, self._top_k)
            )
        return [
            DocChunk(
                document_id=str(chunk.document_id),
                chunk_id=str(chunk.chunk_id),
                quote=(chunk.context_text or chunk.chunk_text)[:_QUOTE_CHARS],
                score=float(chunk.relevance_score),
            ).as_evidence()
            for chunk in chunks
        ]
