# ADR-0018: Python MCP servers over the hub HTTP API
Status: Accepted · Date: 2026-11-25

## Context

ADR-0017 fixed the shape of the tool boundary: MCP is read-only, actions go
through the Rust API and human approval, and MCP servers wrap HTTP endpoints
instead of touching the database. It did not say where those servers run or which
SDK they use.

The investigator is a Python/LangGraph service (`AGENTIC_AI_IMPLEMENTATION_PLAN`
§1). The tool surface must sit next to it, speak the Model Context Protocol, and
have no database driver of its own.

## Decision

- MCP servers live in the Python agent plane: `apps/api/src/mcp_servers/`, one
  module per server, launched as `python -m src.mcp_servers <server>` over
  **stdio** for local runs. The package is not named `src/mcp/` because `src` is
  on `sys.path` in this repo (`pyproject.toml` `pythonpath`), so a local `mcp`
  package shadows the installed `mcp` SDK and breaks every import of it.
- The official `mcp` Python SDK provides the protocol, tool schemas and the
  client used in tests. On 2.x the class is `MCPServer`
  (`mcp.server.mcpserver`); `FastMCP` no longer exists.
- Each server reaches data only through `HUB_API_URL` using the shared hub bearer
  token; it carries no Postgres credentials and imports no repository layer.
- Every tool call is authorized by a short-lived HS256 token whose claims are
  `sub`, `aud` (the server name), `tenant`, `scope` (tool names) and `exp`.
  Tenants come from the token, never from tool input.
- Responses use the envelope from `parking/05-mcp-and-tools.md` §4:
  `{data, evidence_ids, as_of, truncated, next_cursor}`.
- Tools that would need a hub endpoint which does not exist yet are not written.
  The catalog grows with the API, not ahead of it.

## Alternatives considered

- **Rust MCP servers in `apps/hub`.** Keeps everything in one binary, but couples
  the agent's tool surface to device-plane deploys, adds an MCP crate to the
  process that must stay small and always-on (ADR-0014), and duplicates the
  agent-plane's token and envelope code.
- **A separate Node/TypeScript MCP service.** Third runtime for one concern; the
  agent that consumes the tools is Python.
- **Direct SQL from MCP tools.** Rejected by ADR-0017 and by the Rust/Python
  boundary in AGENTS.md.
- **Skipping the SDK and speaking JSON-RPC by hand.** No dependency, but the
  protocol (initialize, capabilities, tool schemas, cursors) is exactly the part
  worth not hand-rolling.

## Consequences

Positive:

- One deployable tool surface, versioned with the agent that uses it.
- Tool code has no database access, so the boundary is enforceable by review.
- The SDK's client makes the "independent client lists and calls every tool" gate
  cheap to test.

Negative:

- An extra Python dependency (`mcp`) in the agent plane.
- Two hops per tool call (MCP client → Python tool → Rust API), so the 5 s tool
  deadline must cover both.
- stdio is local-only; hosted transports need a later decision.

## Revisit when

- The agent needs to run tools from a remote client (streamable HTTP becomes the
  transport).
- Tool latency measured in M9 shows the extra hop is material.
- The catalog needs per-action scopes beyond tool-name scopes.
