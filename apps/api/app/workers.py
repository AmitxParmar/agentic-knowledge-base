"""
worker/main.py
--------------
Purpose:    arq worker entry point. Runs ingestion jobs asynchronously (N4).
            Upload requests return immediately; this processes them in the background.
Dependencies: arq, settings, ingestion/pipeline
Scope:      Job registration only. Pipeline logic lives in src/ingestion/pipeline.py.

Start with: arq app.workers.WorkerSettings
"""

from __future__ import annotations

from typing import Any, ClassVar

import logfire
from arq import cron
from arq.connections import RedisSettings
from arq.worker import func

import src.shared.models  # noqa: F401
from app.settings import settings
from src.devicehub.jobs import poll_waiting_approvals, reclaim_stale_runs, run_investigation
from src.ingestion.pipeline import run_ingestion_job
from src.observability.setup import flush_langfuse
from src.research.checkpoint import close as close_checkpoint_pool


async def startup(ctx: dict[str, Any]) -> None:
    """
    Runs once when worker boots.
    Steps:
      1. Configure logfire for structured logging (no FastAPI app in worker context)
      2. Store worker metadata in context for job access if needed
    """
    # Initialize logfire for worker process (no FastAPI app, so configure directly)
    if settings.LOGFIRE_TOKEN:
        _ = logfire.configure(token=settings.LOGFIRE_TOKEN)
    else:
        # Dev mode: console-only logging
        _ = logfire.configure(send_to_logfire=False)

    # Log worker startup
    _ = logfire.info("worker.started", env=settings.APP_ENV)


async def shutdown(ctx: dict[str, Any]) -> None:
    """
    Runs once when worker stops.
    Steps:
      1. Clean up any open resources
      2. Log shutdown event
      3. Flush pending Langfuse spans so tail traces aren't lost
    """
    _ = logfire.info("worker.stopped")
    await close_checkpoint_pool()
    flush_langfuse()


class WorkerSettings:
    """
    arq worker configuration.
    """

    functions: ClassVar = [
        run_ingestion_job,
        func(run_investigation, max_tries=1, timeout=120),
    ]
    cron_jobs: ClassVar = [
        cron(reclaim_stale_runs, minute={0, 15, 30, 45}),
        cron(poll_waiting_approvals, second={0, 30}),
    ]

    on_startup: ClassVar = startup
    on_shutdown: ClassVar = shutdown
    redis_settings: ClassVar[RedisSettings] = RedisSettings.from_dsn(settings.REDIS_URL)

    max_jobs: int = 4
    job_timeout: int = 600
    max_tries: int = 3
