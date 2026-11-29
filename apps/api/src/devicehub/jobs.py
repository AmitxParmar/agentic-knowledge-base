"""arq jobs for durable investigator runs (M8)."""

from __future__ import annotations

import asyncio
import logging
import os
import socket
import time
import uuid
from typing import Any

import arq
import httpx
from arq.connections import RedisSettings
from mcp.client import Client

from app.settings import settings
from src.devicehub import runs
from src.devicehub.docs import KnowledgeBaseDocsRetriever
from src.devicehub.graph import (
    InvestigationCancelled,
    Investigator,
    InvestigatorNotFound,
    build_graph,
    investigate,
)
from src.devicehub.tools import ALLOWED_TOOLS, McpToolInvoker
from src.devicehub.types import ToolFailed
from src.mcp_servers.hub import HubClient
from src.mcp_servers.servers import iot, parking
from src.mcp_servers.tokens import Principal
from src.observability.setup import traced_observation
from src.research.checkpoint import get_saver
from src.shared.database import SessionLocal

logger = logging.getLogger(__name__)


def _job_id(run_id: uuid.UUID) -> str:
    # Unique per enqueue: a killed worker leaves its old arq job id behind, and
    # arq silently refuses to enqueue a second job with the same id.
    return f"investigation:{run_id}:{uuid.uuid4()}"


async def enqueue_investigation(run_id: uuid.UUID) -> None:
    redis = await arq.create_pool(RedisSettings.from_dsn(settings.REDIS_URL))
    try:
        await redis.enqueue_job("run_investigation", run_id=str(run_id), _job_id=_job_id(run_id))
    finally:
        await redis.close()


class _MultiToolInvoker:
    def __init__(self, clients: dict[str, Any]):
        self._clients = clients  # tool_name -> mcp client

    async def call(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        client = self._clients.get(name)
        if client is None:
            raise ToolFailed(f"tool {name!r} is not available")
        return await McpToolInvoker(client).call(name, arguments)


class _NullDocs:
    async def search(self, query: str, *, limit: int) -> list[dict[str, Any]]:
        return []


async def _is_cancelled(run_id: uuid.UUID) -> bool:
    async with SessionLocal() as session:
        run = await runs.get_run(session, run_id)
        return bool(run and run.status == "cancelled")


async def _heartbeat_loop(run_id: uuid.UUID, owner: str, stop: asyncio.Event) -> None:
    while not stop.is_set():
        try:
            await asyncio.wait_for(stop.wait(), timeout=30)
            return
        except TimeoutError:
            pass
        try:
            async with SessionLocal() as session:
                ok = await runs.heartbeat(session, run_id=run_id, owner=owner)
                await session.commit()
                if not ok:
                    return
        except Exception:
            logger.exception("heartbeat failed for %s", run_id)


async def run_investigation(ctx: dict[str, Any], *, run_id: str) -> dict[str, Any]:
    owner = f"{socket.gethostname()}:{os.getpid()}"
    rid = uuid.UUID(str(run_id))

    async with SessionLocal() as session:
        claimed = await runs.claim_run(session, run_id=rid, owner=owner)
        run = await runs.get_run(session, rid)
        await session.commit()
    if not claimed or run is None:
        return {"run_id": run_id, "status": "skipped"}
    if run.status == "cancelled":
        return {"run_id": run_id, "status": "cancelled"}

    stop = asyncio.Event()
    hb = asyncio.create_task(_heartbeat_loop(rid, owner, stop))
    try:
        result = await _execute(rid, owner)
        return result
    finally:
        stop.set()
        await hb


def _success_metrics(result: Any, trace_id: str | None) -> dict[str, Any]:
    report = result.report
    return {
        "tool_calls": result.tool_calls,
        "duration_seconds": result.elapsed_seconds,
        "degraded": report.degraded,
        "citation_valid": not report.rejected_citations,
        "rejected_citations": report.rejected_citations,
        "trace_id": trace_id,
    }


def _failure_metrics(started: float, trace_id: str | None, exc: Exception) -> dict[str, Any]:
    return {
        "duration_seconds": round(time.monotonic() - started, 3),
        "degraded": False,
        "citation_valid": False,
        "error_type": type(exc).__name__,
        "trace_id": trace_id,
    }


async def _execute(rid: uuid.UUID, owner: str) -> dict[str, Any]:
    started = time.monotonic()
    trace_id: str | None = None
    # recheck cancel before expensive work
    if await _is_cancelled(rid):
        return {"run_id": str(rid), "status": "cancelled"}

    async with SessionLocal() as session:
        run = await runs.get_run(session, rid)
        await session.commit()
    if run is None:
        return {"run_id": str(rid), "status": "missing"}

    hub = HubClient(settings.HUB_API_URL, settings.HUB_API_TOKEN)
    principal = Principal(
        subject=f"run:{rid}",
        tenant="devicehub",
        audience="devicehub-job",
        scopes=frozenset(ALLOWED_TOOLS),
    )
    iot_server = iot.build(principal, hub)
    parking_server = parking.build(principal, hub)
    docs = (
        KnowledgeBaseDocsRetriever(uuid.UUID(settings.DEVICEHUB_DOCS_WORKSPACE_ID))
        if settings.DEVICEHUB_DOCS_WORKSPACE_ID
        else _NullDocs()
    )
    saver = await get_saver()

    try:
        async with (
            Client(iot_server, raise_exceptions=True) as ic,
            Client(parking_server, raise_exceptions=True) as pc,
        ):
            clients = {name: ic for name in iot.TOOLS} | {name: pc for name in parking.TOOLS}
            inv = Investigator(
                hub=hub,
                tools=_MultiToolInvoker(clients),
                docs=docs,
                should_stop=lambda: _is_cancelled(rid),
            )
            graph_obj = build_graph(inv, checkpointer=saver)
            with traced_observation(
                "investigation-run",
                as_type="agent",
                input={"incident_id": str(run.incident_id)},
                metadata={"run_id": str(rid)},
            ) as obs:
                inv_result = await investigate(
                    str(run.incident_id), inv=inv, run_id=str(rid), graph=graph_obj
                )
                obs.update(
                    output={
                        "degraded": inv_result.report.degraded,
                        "root_causes": len(inv_result.report.root_causes),
                    }
                )
                trace_id = getattr(obs, "trace_id", None)
    except InvestigationCancelled:
        return {"run_id": str(rid), "status": "cancelled"}
    except InvestigatorNotFound as exc:
        async with SessionLocal() as session:
            await runs.finish_run_fenced(
                session,
                run_id=rid,
                owner=owner,
                status="failed",
                error=str(exc),
                metrics=_failure_metrics(started, trace_id, exc),
            )
            await session.commit()
        return {"run_id": str(rid), "status": "failed"}
    except Exception as exc:
        logger.exception("investigation %s failed", rid)
        async with SessionLocal() as session:
            await runs.finish_run_fenced(
                session,
                run_id=rid,
                owner=owner,
                status="failed",
                error=f"{type(exc).__name__}: {exc}",
                metrics=_failure_metrics(started, trace_id, exc),
            )
            await session.commit()
        return {"run_id": str(rid), "status": "failed"}
    finally:
        await hub.aclose()

    if await _is_cancelled(rid):
        return {"run_id": str(rid), "status": "cancelled"}

    report = inv_result.report.model_dump(mode="json")
    if await _is_cancelled(rid):
        return {"run_id": str(rid), "status": "cancelled"}
    action_id = await _maybe_create_action(rid, str(run.incident_id), report)
    status = "waiting_approval" if action_id else "completed"
    metrics = _success_metrics(inv_result, trace_id)
    async with SessionLocal() as session:
        ok = await runs.finish_run_fenced(
            session,
            run_id=rid,
            owner=owner,
            status=status,
            report=report,
            metrics=metrics,
            action_id=action_id,
        )
        await session.commit()
    return {"run_id": str(rid), "status": status if ok else "lost-lease"}


def _extract_uuid(value: str | None) -> uuid.UUID | None:
    if not value:
        return None
    try:
        return uuid.UUID(str(value))
    except Exception:
        import re

        m = re.search(
            r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}",
            str(value),
        )
        return uuid.UUID(m.group(0)) if m else None


async def _maybe_create_action(
    run_id: uuid.UUID, incident_id: str, report: dict[str, Any]
) -> uuid.UUID | None:
    rec = report.get("recommended_action") or {}
    if rec.get("risk") != "consequential" or not rec.get("type"):
        return None
    target_id = _extract_uuid(rec.get("target"))
    if target_id is None:
        return None
    body = {
        "type": rec["type"],
        "target_id": str(target_id),
        "parameters": {},
        "rationale": str(rec.get("why") or "investigator recommendation")[:500],
        "idempotency_key": f"investigation:{run_id}:action",
        "incident_id": incident_id,
    }
    headers = (
        {"Authorization": f"Bearer {settings.HUB_API_TOKEN}"} if settings.HUB_API_TOKEN else {}
    )
    try:
        async with httpx.AsyncClient(
            base_url=settings.HUB_API_URL.rstrip("/"), headers=headers, timeout=10.0
        ) as client:
            r = await client.post("/v1/agent/actions", json=body)
            if r.status_code not in (200, 201, 202):
                logger.warning("action request failed: %s %s", r.status_code, r.text[:200])
                return None
            data = r.json()
            aid = data.get("id") or data.get("action_id") or (data.get("action") or {}).get("id")
            return uuid.UUID(str(aid)) if aid else None
    except Exception:
        logger.exception("action request failed for run %s", run_id)
        return None


async def reclaim_stale_runs(ctx: dict[str, Any]) -> dict[str, Any]:
    from src.devicehub import runs

    async with SessionLocal() as session:
        ids = await runs.requeue_stale(session)
        await session.commit()
    for rid in ids:
        await enqueue_investigation(rid)
    return {"requeued": [str(i) for i in ids]}


async def poll_waiting_approvals(ctx: dict[str, Any]) -> dict[str, Any]:
    from src.devicehub import runs

    patched = 0
    async with SessionLocal() as session:
        waiting = await runs.list_waiting_for_action(session)
        for run in waiting:
            action = await _fetch_action(run.action_id)
            if action is None or action.get("status") == "pending_approval":
                continue
            if await runs.append_action_outcome_fenced(session, run_id=run.id, action=action):
                patched += 1
        await session.commit()
    return {"patched": patched}


def _normalize_action_payload(data: dict[str, Any]) -> dict[str, Any]:
    """Hub GET /v1/actions/{id} wraps the row in ``action`` + ``approvals``."""
    raw_action = data.get("action")
    action: dict[str, Any] = (
        dict(raw_action) if isinstance(raw_action, dict) else dict(data)
    )
    raw_approvals = data.get("approvals")
    approvals = raw_approvals if isinstance(raw_approvals, list) else []
    if approvals:
        first = approvals[0]
        if isinstance(first, dict) and not action.get("decided_at"):
            action["decided_at"] = first.get("at")
    return action


async def _fetch_action(action_id: uuid.UUID | None) -> dict[str, Any] | None:
    if action_id is None:
        return None
    base = settings.HUB_API_URL
    token = settings.HUB_API_TOKEN
    if not base:
        return None
    headers = {"Authorization": f"Bearer {token}"} if token else {}
    async with httpx.AsyncClient(
        base_url=base.rstrip("/"), headers=headers, timeout=10.0
    ) as client:
        r = await client.get(f"/v1/actions/{action_id}")
        if r.status_code != 200:
            return None
        return _normalize_action_payload(r.json())
