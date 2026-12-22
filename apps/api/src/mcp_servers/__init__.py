"""Read-only MCP tool servers for DeviceHub (ADR-0018).

The servers are thin adapters: every fact comes from the Rust hub over HTTP, and
no module here imports a database driver or a repository. The tool catalog and
the response/error contract live in ``docs/DeviceHub/parking/05-mcp-and-tools.md``.
"""
