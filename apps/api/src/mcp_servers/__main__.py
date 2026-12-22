"""Run one read-only MCP server over stdio (ADR-0018).

    python -m src.mcp_servers iot-mcp --token <per-run-jwt>

The token is verified before the server starts: a token for another audience,
an expired one, or one without `MCP_TOKEN_SECRET` configured fails closed here
rather than being ignored at call time.
"""

from __future__ import annotations

import argparse
import asyncio
import os
import sys

from mcp.server.mcpserver import MCPServer

from src.mcp_servers.hub import HubClient, ToolError, client_from_settings
from src.mcp_servers.servers import SERVERS
from src.mcp_servers.tokens import TokenError, verify_token


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="python -m src.mcp_servers")
    parser.add_argument("server", choices=sorted(SERVERS))
    parser.add_argument(
        "--token",
        default=os.environ.get("MCP_RUN_TOKEN", ""),
        help="per-run token (or set MCP_RUN_TOKEN)",
    )
    args = parser.parse_args(argv)

    module = SERVERS[args.server]
    try:
        principal = verify_token(args.token, audience=args.server)
        hub = client_from_settings()
    except (TokenError, ToolError) as exc:
        print(f"refusing to start {args.server}: {exc}", file=sys.stderr)
        return 2

    asyncio.run(_serve(module.build(principal, hub), hub))
    return 0


async def _serve(server: MCPServer, hub: HubClient) -> None:
    """Serve stdio until the peer closes, then release the hub connection."""
    try:
        await server.run_stdio_async()
    finally:
        await hub.aclose()


if __name__ == "__main__":
    raise SystemExit(main())
