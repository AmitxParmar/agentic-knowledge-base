"""Per-run tool tokens (ADR-0017 §5, ADR-0018).

An investigation gets a short-lived signed token naming the server it may call
(``aud``), the tenant it may read, and the tools it may use (``scope``). The
tenant is never a tool argument, so a tool call cannot widen its own access.

Failures raise :class:`TokenError`; callers translate that into a refusal to
start or a refused tool call, never into a broader grant.
"""

from __future__ import annotations

from dataclasses import dataclass
from datetime import UTC, datetime, timedelta

import jwt as pyjwt

from app.settings import settings

_ALGORITHM = "HS256"
MAX_TTL_SECONDS = 15 * 60


class TokenError(Exception):
    """Token missing, malformed, expired, or not valid for this server."""


@dataclass(frozen=True)
class Principal:
    """Who is calling, for which tenant, and what they may use."""

    subject: str
    tenant: str
    audience: str
    scopes: frozenset[str]

    def allows(self, tool: str) -> bool:
        return tool in self.scopes


def _secret() -> str:
    secret = settings.MCP_TOKEN_SECRET
    if not secret:
        raise TokenError("MCP_TOKEN_SECRET is not configured")
    return secret


def mint_token(
    *,
    subject: str,
    tenant: str,
    audience: str,
    scopes: list[str] | set[str],
    ttl_seconds: int = MAX_TTL_SECONDS,
) -> str:
    """Mint a scoped token. The TTL ceiling is enforced here, not by callers."""
    if not audience or not subject or not tenant:
        raise TokenError("subject, tenant and audience are required")
    if not 0 < ttl_seconds <= MAX_TTL_SECONDS:
        raise TokenError(f"ttl_seconds must be between 1 and {MAX_TTL_SECONDS}")

    now = datetime.now(UTC)
    claims = {
        "sub": subject,
        "tenant": tenant,
        "aud": audience,
        "scope": " ".join(sorted(scopes)),
        "iat": now,
        "exp": now + timedelta(seconds=ttl_seconds),
    }
    return pyjwt.encode(claims, _secret(), algorithm=_ALGORITHM)


def verify_token(token: str, *, audience: str) -> Principal:
    """Verify signature, expiry, audience and shape for one server."""
    try:
        claims = pyjwt.decode(
            token,
            _secret(),
            algorithms=[_ALGORITHM],
            audience=audience,
            options={"require": ["exp", "sub", "aud"]},
        )
    except pyjwt.PyJWTError as exc:
        raise TokenError("invalid or expired token") from exc

    tenant = claims.get("tenant")
    if not tenant:
        raise TokenError("token is not tenant-scoped")

    scope = str(claims.get("scope", "")).split()
    return Principal(
        subject=str(claims["sub"]),
        tenant=str(tenant),
        audience=audience,
        scopes=frozenset(scope),
    )
