"""`parking-mcp` — lot, slot state, reservations and occupancy (§3.2).

Read-only: the hub's booking writes are deliberately not exposed as tools
(ADR-0017). Tools that need endpoints which do not exist yet are not written.
"""

from __future__ import annotations

from collections import Counter
from datetime import datetime
from typing import Any

from mcp.server.mcpserver import MCPServer

from src.mcp_servers.hub import HubClient, ToolError, check_window, envelope
from src.mcp_servers.tokens import Principal

SERVER_NAME = "parking-mcp"

TOOLS = (
    "get_parking_lot",
    "get_lot_states",
    "get_slot_state",
    "get_occupancy_summary",
    "get_availability",
)


def build(principal: Principal, hub: HubClient) -> MCPServer:
    """Register only the tools this run's token grants."""
    server = MCPServer(
        name=SERVER_NAME,
        instructions=(
            "Read-only parking facts. `physical` is what the sensor reported; "
            "`logical` is what the booking system believes. Report both."
        ),
    )

    async def _states(lot_id: str) -> list[dict[str, Any]]:
        return await hub.get(f"/v1/parking/lots/{lot_id}/states")

    if principal.allows("get_parking_lot"):

        @server.tool(name="get_parking_lot")
        async def get_parking_lot(lot_id: str) -> dict[str, Any]:
            """Lot header plus its slot count."""
            lots = await hub.get("/v1/parking/lots")
            lot = next((row for row in lots if row["id"] == lot_id), None)
            if lot is None:
                raise ToolError("NOT_FOUND", "lot not found")
            return envelope(lot, evidence_ids=[f"lot_{lot['id']}"])

    if principal.allows("get_lot_states"):

        @server.tool(name="get_lot_states")
        async def get_lot_states(lot_id: str, limit: int = 200) -> dict[str, Any]:
            """Physical and logical state of every slot in a lot."""
            rows = await _states(lot_id)
            page = rows[: max(1, limit)]
            return envelope(
                {"lot_id": lot_id, "slots": page},
                evidence_ids=[f"slot_{row['slot_id']}" for row in page],
                as_of=page[0]["updated_at"] if page else None,
                truncated=len(page) < len(rows),
            )

    if principal.allows("get_slot_state"):

        @server.tool(name="get_slot_state")
        async def get_slot_state(lot_id: str, slot_id: str) -> dict[str, Any]:
            """One slot: physical state, logical state and version."""
            rows = await _states(lot_id)
            slot = next((row for row in rows if row["slot_id"] == slot_id), None)
            if slot is None:
                raise ToolError("NOT_FOUND", "slot not in lot")
            return envelope(slot, evidence_ids=[f"slot_{slot_id}"], as_of=slot["updated_at"])

    if principal.allows("get_occupancy_summary"):

        @server.tool(name="get_occupancy_summary")
        async def get_occupancy_summary(lot_id: str) -> dict[str, Any]:
            """Counts by physical and logical state, with the disagreement count."""
            rows = await _states(lot_id)
            physical = Counter(row["physical"] for row in rows)
            logical = Counter(row["logical"] for row in rows)
            disagree = sum(1 for row in rows if row["physical"] != row["logical"])
            return envelope(
                {
                    "lot_id": lot_id,
                    "slots": len(rows),
                    "by_physical": dict(physical),
                    "by_logical": dict(logical),
                    "physical_logical_disagreements": disagree,
                },
                evidence_ids=[f"lot_{lot_id}"],
                as_of=max((row["updated_at"] for row in rows), default=None),
            )

    if principal.allows("get_availability"):

        @server.tool(name="get_availability")
        async def get_availability(
            lot_id: str, from_time: datetime, to_time: datetime
        ) -> dict[str, Any]:
            """Slots free for a booking window (max 24 h)."""
            check_window(from_time, to_time, field="from_time/to_time")
            rows = await hub.get(
                "/v1/parking/availability",
                {
                    "lot_id": lot_id,
                    "from": from_time.isoformat(),
                    "to": to_time.isoformat(),
                },
            )
            free = [row for row in rows if row["available"]]
            return envelope(
                {"lot_id": lot_id, "available": len(free), "slots": free},
                evidence_ids=[f"slot_{row['slot_id']}" for row in free],
                as_of=to_time,
            )

    return server
