"""MCP tool access for the investigator.

The agent can only call names in `ALLOWED_TOOLS`. That list is read-only by
construction: it is the M5 catalog minus anything that would change state, and
`request_action` is deliberately absent (actions go through the hub + approval,
ADR-0005/0017).
"""

from __future__ import annotations

import json
from typing import Any

from src.devicehub.types import ToolFailed

#: Read-only tools this agent may call. Adding a write tool here is a policy bug.
ALLOWED_TOOLS = frozenset(
    {
        "get_device_health",
        "get_latest_readings",
        "get_sensor_history",
        "get_parking_lot",
        "get_lot_states",
        "get_slot_state",
        "get_occupancy_summary",
        "get_availability",
    }
)


def _unwrap(result: Any) -> dict[str, Any]:
    """Tool results arrive as structured content or as a text block."""
    if getattr(result, "structured_content", None):
        return result.structured_content
    text = next((block.text for block in result.content if getattr(block, "text", None)), "{}")
    return json.loads(text)


class McpToolInvoker:
    """Wraps an open MCP `Client`, so one run reuses one connection."""

    def __init__(self, client: Any) -> None:
        self._client = client

    async def call(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        if name not in ALLOWED_TOOLS:
            raise ToolFailed(f"tool {name!r} is not allowed")
        result = await self._client.call_tool(name, arguments)
        if result.is_error:
            text = next((b.text for b in result.content if getattr(b, "text", None)), "")
            raise ToolFailed(text or f"{name} failed")
        return _unwrap(result)
