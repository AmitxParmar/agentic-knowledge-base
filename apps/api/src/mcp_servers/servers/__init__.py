"""Server registry: one entry per MCP server (ADR-0018)."""

from __future__ import annotations

from types import ModuleType

from src.mcp_servers.servers import iot, parking

SERVERS: dict[str, ModuleType] = {
    iot.SERVER_NAME: iot,
    parking.SERVER_NAME: parking,
}
