"""
settings.py
-----------
Single source of truth for every configurable value.
All env vars use SCREAMING_SNAKE_CASE prefixed by domain (conventions.md).

Load order: .env file → environment → defaults below.
Never import os.getenv anywhere else in the codebase — import `settings` instead.
"""

from functools import lru_cache
from pathlib import Path

from pydantic import Field
from pydantic_settings import BaseSettings, SettingsConfigDict


class Settings(BaseSettings):
    model_config = SettingsConfigDict(env_file=".env", env_file_encoding="utf-8", extra="ignore")

    # ── Database ──────────────────────────────────────────────────────────
    DATABASE_URL: str = Field(
        default="postgresql+asyncpg://postgres:postgres@localhost:5432/research_workspace",
        description="Async SQLAlchemy URL for Postgres",
    )

    # ── Model Gateway (ADR-003) ───────────────────────────────────────────
    # Primary: Groq — fast inference, generous free tier
    # LiteLLM routes to providers by "provider/model" string prefix
    # (e.g. "groq/llama-3.3-70b-versatile", "openrouter/mistralai/...").
    MODEL_GATEWAY_PROVIDER: str = Field(
        default="groq",
        description="Primary provider prefix: 'groq' | 'openrouter'",
    )
    MODEL_GATEWAY_MODEL: str = Field(
        default="llama-3.3-70b-versatile",
        description="Primary model name on the active provider; used for final synthesis",
    )
    MODEL_GATEWAY_SMALL_MODEL: str = Field(
        default="llama-3.1-8b-instant",
        description=(
            "Lower-cost model name on the active provider; used for planning, "
            "query expansion, and verification"
        ),
    )
    MODEL_GATEWAY_SYNTHESIS_MODEL: str = Field(
        default="",
        description=(
            "Optional final-synthesis model override on the active provider; "
            "empty uses MODEL_GATEWAY_MODEL"
        ),
    )

    # Groq
    MODEL_GATEWAY_GROQ_API_KEY: str = Field(default="", description="Groq API key")

    # OpenRouter (fallback) — must be a :free id to stay on free quota.
    # The roster churns weekly; verify at https://openrouter.ai/models?max_price=0
    MODEL_GATEWAY_OPENROUTER_API_KEY: str = Field(default="", description="OpenRouter API key")
    MODEL_GATEWAY_OPENROUTER_MODEL: str = Field(
        default="openai/gpt-oss-20b:free",
        description="Fallback model on OpenRouter (use :free suffix for free tier)",
    )

    # ── Cohere (embeddings + rerank) ──────────────────────────────────────
    # Embeddings use embed-v3 (1024 dims, matches EMBEDDING_DIM); rerank uses
    # rerank-v3. Cohere has a generous free trial tier. See ADR-003 addendum.
    COHERE_API_KEY: str = Field(default="", description="Cohere API key")
    COHERE_EMBED_MODEL: str = Field(
        default="embed-english-v3.0",
        description="Cohere embedding model (1024 dims)",
    )
    COHERE_RERANK_MODEL: str = Field(
        default="rerank-multilingual-v3.0",
        description="Cohere rerank model",
    )
    # When False (default) a Cohere embed/rerank failure raises a typed error and
    # fails the ingestion job loudly. When True, dev/test runs without a Cohere
    # key degrade to hash-based embeddings / cosine rerank so the pipeline still
    # completes. Never ship fallback output to production users.
    ALLOW_EMBEDDING_FALLBACK: bool = Field(
        default=False,
        description="Permit hash/cosine fallbacks when Cohere is unavailable (dev only)",
    )

    # Embedding vector dimensionality — must match chunks.embedding column
    # (migration uses vector(EMBEDDING_DIM)). Cohere embed-v3 produces 1024 dims.
    EMBEDDING_DIM: int = Field(
        default=1024,
        description="Dimension of embedding vectors stored in Postgres",
    )

    # ── Observability ─────────────────────────────────────────────────────
    LOGFIRE_TOKEN: str = Field(default="", description="Logfire ingest token")
    LANGFUSE_PUBLIC_KEY: str = Field(default="", description="Langfuse public key (N3)")
    LANGFUSE_SECRET_KEY: str = Field(default="", description="Langfuse secret key (N3)")
    LANGFUSE_HOST: str = Field(default="https://cloud.langfuse.com")

    # ── Async worker (arq) ────────────────────────────────────────────────
    REDIS_URL: str = Field(
        default="redis://localhost:6379",
        description="Redis DSN for arq job queue",
    )

    # ── App ───────────────────────────────────────────────────────────────
    UPLOAD_DIR: str = Field(
        default=str(Path.cwd() / ".data" / "uploads"),
        description="Writable directory for raw uploaded source files (local fallback)",
    )

    # ── Object storage (Backblaze B2 S3-compatible) ─────────────────────
    # S3-compatible durable storage for uploads. When R2_BUCKET is empty the
    # app falls back to the local UPLOAD_DIR (dev-only — lost on redeploy).
    R2_ENDPOINT: str = Field(
        default="",
        description="S3 endpoint (e.g. https://s3.us-west-004.backblazeb2.com)",
    )
    R2_ACCESS_KEY_ID: str = Field(default="", description="S3 access key id")
    R2_SECRET_ACCESS_KEY: str = Field(default="", description="S3 secret access key")
    R2_BUCKET: str = Field(default="", description="Bucket name; empty = local fallback")
    R2_REGION: str = Field(default="auto", description="S3 region (auto for R2, us-east-1 for B2)")

    @property
    def r2_enabled(self) -> bool:
        return bool(self.R2_ENDPOINT and self.R2_ACCESS_KEY_ID and self.R2_BUCKET)

    APP_ENV: str = Field(default="development", description="development | production")
    APP_DEBUG: bool = Field(default=False)

    # ── CORS ───────────────────────────────────────────────────────────────
    # Comma-separated list of allowed browser origins. In production this is
    # the deployed frontend (Vercel/static), in dev the Next.js dev server.
    CORS_ORIGINS: str = Field(
        default="http://localhost:3000",
        description="Comma-separated allowed CORS origins",
    )

    @property
    def cors_origin_list(self) -> list[str]:
        return [origin.strip() for origin in self.CORS_ORIGINS.split(",") if origin.strip()]

    # ── Hardening / Reliability ──────────────────────────────────────────────
    # Timeouts (seconds)
    MODEL_GATEWAY_TIMEOUT: int = Field(default=30, description="Model gateway total timeout")
    MODEL_GATEWAY_PROVIDER_TIMEOUT: int = Field(
        default=12,
        description=(
            "Per-provider timeout inside LiteLLM. Budget math: one litellm "
            "cycle is primary (12s) + fallback (12s) + backoff (~1s) ≈ 25s, "
            "which fits under AGENT_ITERATION_TIMEOUT (30s) so retries and "
            "fallbacks actually execute under the agent's outer wait_for."
        ),
    )
    MODEL_GATEWAY_CONNECT_TIMEOUT: int = Field(
        default=10, description="Model gateway connect timeout"
    )
    RETRIEVAL_EMBED_TIMEOUT: int = Field(default=20, description="Embedding request timeout")
    RETRIEVAL_RERANK_TIMEOUT: int = Field(default=15, description="Rerank request timeout")
    RETRIEVAL_VECTOR_SEARCH_TIMEOUT: int = Field(default=5, description="Vector search timeout")
    AGENT_RUN_TIMEOUT: int = Field(default=60, description="Agent run total timeout")
    AGENT_ITERATION_TIMEOUT: int = Field(default=30, description="Agent iteration timeout")
    MAX_ANSWER_TOKENS: int = Field(
        default=2048,
        description="Cap on synthesis output tokens — protects UX latency and cost",
    )
    PDF_PARSE_TIMEOUT: int = Field(default=10, description="PDF parsing timeout")

    # Upload limits
    MAX_UPLOAD_SIZE: int = Field(
        default=100 * 1024 * 1024, description="Max upload size in bytes (100 MB)"
    )
    MAX_PDF_PAGES: int = Field(default=100, description="Maximum PDF pages allowed")

    # Concurrency
    EMBED_BATCH_SIZE: int = Field(default=64, description="Embedding batch size (Cohere limit: 96)")
    MAX_CONCURRENT_INDEXING: int = Field(
        default=2, description="Max concurrent indexing jobs per user"
    )
    MAX_CONCURRENT_PDF_PARSES: int = Field(default=2, description="Max concurrent PDF parses")

    # ── Run budgets + caches ─────────────────────────────────────────────
    AGENT_TOKEN_BUDGET: int = Field(
        default=60_000,
        description="Max cumulative LLM tokens per research run; exceeding it routes to final synthesis",
    )
    DEFAULT_DAILY_TOKEN_BUDGET: int | None = Field(
        default=None,
        description=(
            "Instance-wide daily LLM token budget per user; None means unlimited "
            "unless the user row sets its own daily_token_budget."
        ),
    )
    CIRCUIT_BREAKER_THRESHOLD: int = Field(
        default=5, description="Provider failures in the window before the breaker opens"
    )
    CIRCUIT_BREAKER_WINDOW: int = Field(
        default=30, description="Sliding failure-count window in seconds"
    )
    CIRCUIT_BREAKER_COOLDOWN: int = Field(
        default=60, description="Seconds an open breaker skips its provider"
    )
    GUARDRAILS_ENABLED: bool = Field(
        default=True,
        description="Pattern guardrails (ADR-010): injection telemetry + secret redaction",
    )
    EMBED_QUERY_CACHE_SIZE: int = Field(
        default=1024,
        description="In-process LRU size for query embeddings (per worker)",
    )
    RETRIEVAL_CACHE_ENABLED: bool = Field(
        default=True,
        description="Cache retrieval results per (workspace, question) in Redis; evicted on corpus change",
    )
    RETRIEVAL_CACHE_TTL: int = Field(
        default=600,
        description="Retrieval cache TTL in seconds (staleness backstop; corpus change evicts sooner)",
    )

    # Rate limits
    UPLOAD_RATE_LIMIT: int = Field(default=5, description="Uploads per minute per IP")
    CHAT_RATE_LIMIT: int = Field(default=20, description="Chat requests per minute per IP")

    # ── Auth (ADR-008) ────────────────────────────────────────────────────
    # AUTH_MODE=stub keeps the single-tenant dev defaults (header override +
    # fixed ids). AUTH_MODE=jwt requires signed Bearer tokens; the secret
    # must then be set or every request fails closed with 401.
    AUTH_MODE: str = Field(default="stub", description="stub | jwt")
    AUTH_JWT_SECRET: str = Field(
        default="", description="HS256 secret for token minting/verification (required in jwt mode)"
    )
    AUTH_TOKEN_TTL: int = Field(default=43_200, description="Token lifetime in seconds (12h)")

    # ── DeviceHub MCP tools (ADR-0018) ────────────────────────────────────
    # The MCP servers are read-only adapters over the Rust hub HTTP API. They
    # hold no database credentials: HUB_API_TOKEN is the hub service token and
    # MCP_TOKEN_SECRET signs the short-lived per-run tokens the tools verify.
    HUB_API_URL: str = Field(default="http://127.0.0.1:8080", description="Rust hub base URL")
    HUB_API_TOKEN: str = Field(default="", description="Service bearer token for hub reads")
    MCP_TOKEN_SECRET: str = Field(default="", description="HS256 secret for per-run MCP tokens")
    MCP_TOOL_TIMEOUT_SECONDS: float = Field(default=5.0, description="Per tool-call deadline")
    DEVICEHUB_DOCS_WORKSPACE_ID: str = Field(
        default="", description="KB workspace containing parking manuals/postmortems for M6/M8"
    )

    # ── Semantic Cache (ADR-007) ─────────────────────────────────────────
    # Caches completed research answers keyed by query embedding similarity.
    # Safe to enable now that document-change invalidation ships with it.
    SEMANTIC_CACHE_ENABLED: bool = Field(
        default=True,
        description="Enable semantic answer caching (Redis + Cohere embeddings)",
    )
    SEMANTIC_CACHE_TTL: int = Field(
        default=3600,
        description="Semantic cache TTL in seconds (default 1 hour)",
    )
    SEMANTIC_CACHE_THRESHOLD: float = Field(
        default=0.85,
        description="Cosine similarity threshold for semantic cache hit (0.0-1.0)",
    )

    # ── Voice agent (ADR-006) ─────────────────────────────────────────────
    # STT: faster-whisper (already a dependency) — model name is a HuggingFace
    # repo or "small"/"medium"/"large-v3-turbo". small + int8 = sub-second on
    # short utterances; raise for accuracy.
    VOICE_STT_MODEL: str = Field(
        default="small", description="faster-whisper model name for voice STT"
    )
    VOICE_DEVICE: str = Field(default="cpu", description="Inference device: cpu | cuda)")
    VOICE_CPU_THREADS: int = Field(default=4, description="CPU threads for whisper STT")
    VOICE_STT_TIMEOUT: int = Field(default=20, description="Max seconds for one transcription")
    # Silero VAD endpointing thresholds (instinct-tuned, ADR-006):
    VOICE_VAD_THRESHOLD: float = Field(
        default=0.5, description="Silero speech probability threshold"
    )
    VOICE_VAD_SILENCE_MS: int = Field(
        default=800, description="Trailing silence that ends an utterance"
    )
    VOICE_VAD_MIN_SPEECH_MS: int = Field(
        default=250, description="Minimum speech to keep an utterance"
    )
    VOICE_VAD_MAX_SPEECH_MS: int = Field(default=15000, description="Hard cap on one utterance")
    VOICE_VAD_ENERGY_FLOOR: float = Field(
        default=0.01, description="RMS gate before running the neural VAD"
    )
    # TTS: Groq Orpheus (ADR-006, amended 2026-10-16). Hosted via the Model
    # Gateway — free tier, no new key. Voice IDs: autumn | diana | hannah |
    # austin | daniel | troy.
    VOICE_TTS_MODEL: str = Field(
        default="canopylabs/orpheus-v1-english",
        description="Hosted TTS model for the voice channel (Groq Orpheus)",
    )
    VOICE_TTS_VOICE: str = Field(default="hannah", description="Orpheus voice ID for TTS output")
    # Interrupt: when True, an incoming utterance cuts off playing TTS audio.
    VOICE_INTERRUPTIBLE: bool = Field(
        default=True, description="Stop TTS when the user starts speaking again"
    )
    VOICE_RATE_LIMIT: int = Field(default=20, description="Voice turns per minute per IP")

    # Retries
    RETRY_MAX_ATTEMPTS: int = Field(default=3, description="Max retry attempts")
    RETRY_BASE_DELAY: float = Field(default=0.5, description="Base retry delay in seconds")
    RETRY_MAX_DELAY: float = Field(default=4.0, description="Max retry delay in seconds")


@lru_cache(maxsize=1)
def get_settings() -> Settings:
    """Cached singleton — import this, not Settings() directly."""
    return Settings()


# Convenience alias used throughout the codebase
settings = get_settings()
