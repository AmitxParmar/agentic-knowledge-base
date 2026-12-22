"""`iot-mcp` — device and sensor facts (parking/05-mcp-and-tools.md §3.1).

Read-only: every tool is a GET against the hub. Nothing here can write
telemetry, change a threshold, or steer a device.
"""

from __future__ import annotations

from datetime import UTC, datetime
from typing import Any

from mcp.server.mcpserver import MCPServer

from src.mcp_servers.hub import MAX_ROWS, HubClient, ToolError, check_window, envelope
from src.mcp_servers.tokens import Principal

SERVER_NAME = "iot-mcp"

TOOLS = (
    "get_device_health",
    "get_latest_readings",
    "get_sensor_history",
)


def build(principal: Principal, hub: HubClient) -> MCPServer:
    """Register only the tools this run's token grants."""
    server = MCPServer(
        name=SERVER_NAME,
        instructions=(
            "Read-only device and sensor facts. Values are what the sensor "
            "reported, not what the parking system believes."
        ),
    )

    if principal.allows("get_device_health"):

        @server.tool(name="get_device_health")
        async def get_device_health(device_id: str) -> dict[str, Any]:
            """Online status, last heartbeat and firmware for one device."""
            device = await hub.get(f"/v1/devices/{device_id}")
            data = {
                "device_id": device["id"],
                "external_id": device["external_id"],
                "name": device["name"],
                "kind": device["kind"],
                "model": device.get("model"),
                "firmware": device.get("fw_version"),
                "status": device["status"],
                "online": device["online"],
                "last_seen_at": device.get("last_seen_at"),
                "heartbeat_age_seconds": _age_seconds(device.get("last_seen_at")),
            }
            return envelope(
                data,
                evidence_ids=[f"dev_{device['id']}"],
                as_of=device.get("updated_at") or device.get("last_seen_at"),
            )

    if principal.allows("get_latest_readings"):

        @server.tool(name="get_latest_readings")
        async def get_latest_readings(device_id: str) -> dict[str, Any]:
            """The newest telemetry frame and how old it is."""
            rows = await hub.get(f"/v1/devices/{device_id}/telemetry", {"limit": 1})
            if not rows:
                return envelope(
                    {"device_id": device_id, "frame": None, "age_seconds": None},
                    evidence_ids=[f"dev_{device_id}"],
                )
            frame = rows[0]
            return envelope(
                {
                    "device_id": device_id,
                    "frame": _frame(frame),
                    "age_seconds": _age_seconds(frame["ts"]),
                },
                evidence_ids=[f"evt_{frame['id']}"],
                as_of=frame["ts"],
            )

    if principal.allows("get_sensor_history"):

        @server.tool(name="get_sensor_history")
        async def get_sensor_history(
            device_id: str,
            from_time: datetime,
            to_time: datetime,
            limit: int = 50,
        ) -> dict[str, Any]:
            """Telemetry frames in a window (max 24 h, max 200 rows)."""
            check_window(from_time, to_time, field="from_time/to_time")
            if limit < 1:
                raise ToolError("INVALID_ARGUMENT", "limit must be >= 1")
            page = min(limit, MAX_ROWS)
            rows = await hub.get(
                f"/v1/devices/{device_id}/telemetry",
                {"from": from_time.isoformat(), "to": to_time.isoformat(), "limit": page},
            )
            frames = [_frame(row) for row in rows]
            return envelope(
                {"device_id": device_id, "frames": frames},
                evidence_ids=[f"evt_{row['id']}" for row in rows],
                as_of=rows[0]["ts"] if rows else to_time,
                truncated=len(rows) >= page,
            )

    return server


def _frame(row: dict[str, Any]) -> dict[str, Any]:
    """Keep the sensor fields; the raw payload stays behind the hub."""
    return {
        "telemetry_id": row["id"],
        "boot_id": row["boot_id"],
        "seq": row["seq"],
        "ts": row["ts"],
        "distance_cm": row.get("distance_cm"),
        "line_l": row.get("line_l"),
        "line_c": row.get("line_c"),
        "line_r": row.get("line_r"),
        "motion_state": row.get("motion_state"),
        "battery_mv": row.get("battery_mv"),
        "clock_skew": row.get("clock_skew"),
    }


def _age_seconds(ts: str | None) -> float | None:
    """Heartbeat age, so the model does not have to subtract timestamps."""
    if not ts:
        return None
    seen = datetime.fromisoformat(ts.replace("Z", "+00:00"))
    return round((datetime.now(UTC) - seen).total_seconds(), 1)
