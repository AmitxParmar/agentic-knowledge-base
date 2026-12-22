"""Hub HTTP client and the tool response contract (05-mcp-and-tools.md §4).

Every tool returns one envelope. Errors carry a typed code from the same
document; no stack trace or upstream body ever reaches the model.
"""

from __future__ import annotations

from datetime import UTC, datetime, timedelta
from typing import Any

import httpx
from mcp.server.mcpserver.exceptions import ToolError as _SdkToolError

from app.settings import settings

MAX_ROWS = 200
MAX_RANGE = timedelta(hours=24)

#: Upstream status → contract error code.
_STATUS_CODES = {
    400: "INVALID_ARGUMENT",
    401: "FORBIDDEN",
    403: "FORBIDDEN",
    404: "NOT_FOUND",
    409: "INVALID_ARGUMENT",
    429: "RATE_LIMITED",
}


#: ToolError subclasses the SDK error so a mistyped call surfaces as a tool
#: error rather than a server crash.
class ToolError(_SdkToolError):
    """A refused tool call. ``code`` is the contract code, never prose."""

    def __init__(self, code: str, detail: str = "") -> None:
        self.code = code
        super().__init__(f"{code}: {detail}" if detail else code)


class HubClient:
    """Authenticated read-only GETs against the hub. Carries no DB access."""

    def __init__(
        self,
        base_url: str,
        token: str,
        *,
        timeout: float = 5.0,
        transport: httpx.AsyncBaseTransport | None = None,
    ) -> None:
        self._client = httpx.AsyncClient(
            base_url=base_url.rstrip("/"),
            timeout=timeout,
            transport=transport,
            headers={"Authorization": f"Bearer {token}", "Accept": "application/json"},
        )

    async def get(self, path: str, params: dict[str, Any] | None = None) -> Any:
        """GET one hub resource, mapping transport and status to contract codes."""
        try:
            response = await self._client.get(path, params=params)
        except httpx.TimeoutException as exc:
            raise ToolError("TIMEOUT", "hub did not answer in time") from exc
        except httpx.HTTPError as exc:
            raise ToolError("UPSTREAM_ERROR", "hub is unreachable") from exc

        if response.status_code >= 400:
            code = _STATUS_CODES.get(response.status_code, "UPSTREAM_ERROR")
            detail = ""
            try:
                detail = str(response.json().get("error", ""))
            except ValueError:
                detail = ""
            raise ToolError(code, detail or f"hub returned {response.status_code}")

        try:
            return response.json()
        except ValueError as exc:
            raise ToolError("UPSTREAM_ERROR", "hub returned non-JSON") from exc

    async def aclose(self) -> None:
        await self._client.aclose()


def client_from_settings() -> HubClient:
    """Build the hub client from configuration; fail closed without a token."""
    if not settings.HUB_API_TOKEN:
        raise ToolError("FORBIDDEN", "HUB_API_TOKEN is not configured")
    return HubClient(
        settings.HUB_API_URL,
        settings.HUB_API_TOKEN,
        timeout=settings.MCP_TOOL_TIMEOUT_SECONDS,
    )


def envelope(
    data: Any,
    *,
    evidence_ids: list[str] | None = None,
    as_of: datetime | str | None = None,
    truncated: bool = False,
    next_cursor: str | None = None,
) -> dict[str, Any]:
    """Wrap a tool result. ``as_of`` is the data cutoff, not the request time."""
    cutoff = as_of if as_of is not None else datetime.now(UTC)
    if isinstance(cutoff, datetime):
        cutoff = cutoff.astimezone(UTC).isoformat().replace("+00:00", "Z")
    return {
        "data": data,
        "evidence_ids": evidence_ids or [],
        "as_of": cutoff,
        "truncated": truncated,
        "next_cursor": next_cursor,
    }


def check_window(start: datetime, end: datetime, *, field: str = "from/to") -> None:
    """Reject inverted or over-long windows (max 24 h per §4.2)."""
    if end <= start:
        raise ToolError("INVALID_ARGUMENT", f"{field} must be increasing")
    if end - start > MAX_RANGE:
        raise ToolError("INVALID_ARGUMENT", "range exceeds 24 hours")
