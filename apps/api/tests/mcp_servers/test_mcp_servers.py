"""M5 gate: the read-only MCP servers, driven through the MCP client.

Every tool call goes through the SDK's in-memory client against a fake hub
(``httpx.MockTransport``), so this test proves the registered surface, the
envelope, the scoping and the error codes without a live hub or network.
"""

from __future__ import annotations

import json
from datetime import UTC, datetime, timedelta
from typing import Any

import httpx
import pytest
from mcp.client import Client
from mcp.types import TextContent

from src.mcp_servers.hub import HubClient
from src.mcp_servers.servers import iot, parking
from src.mcp_servers.tokens import TokenError, mint_token, verify_token

SECRET = "test-secret-0123456789-0123456789-abcd"  # 32+ bytes keeps PyJWT quiet

DEVICE = {
    "id": 7,
    "external_id": "PARK-A1",
    "name": "A1 entry sensor",
    "kind": "sensor",
    "model": "HC-SR04",
    "fw_version": "1.2.0",
    "status": "online",
    "last_seen_at": "2026-11-25T10:00:00Z",
    "online": True,
    "telemetry": {},
    "updated_at": "2026-11-25T10:00:05Z",
}


def _frame(seq: int) -> dict[str, Any]:
    return {
        "id": 100 + seq,
        "device_id": DEVICE["id"],
        "boot_id": "b1",
        "seq": seq,
        "ts": f"2026-11-25T10:0{seq}:00Z",
        "ingested_at": "2026-11-25T10:00:01Z",
        "distance_cm": 42.0,
        "line_l": 1,
        "line_c": 0,
        "line_r": 1,
        "motion_state": "idle",
        "left_pwm": 0,
        "right_pwm": 0,
        "battery_mv": 7400,
        "config_version": 3,
        "clock_skew": 0.2,
        "payload": {"secret": "raw"},
    }


STATES = [
    {
        "slot_id": "A1",
        "code": "A-01",
        "zone": "north",
        "physical": "occupied",
        "logical": "free",
        "version": 2,
        "updated_at": "2026-11-25T10:02:00Z",
    },
    {
        "slot_id": "A2",
        "code": "A-02",
        "zone": "north",
        "physical": "free",
        "logical": "free",
        "version": 1,
        "updated_at": "2026-11-25T10:01:00Z",
    },
]

LOTS = [{"id": "lot-1", "name": "North", "status": "active", "slots": 2}]


def _hub_handler(request: httpx.Request) -> httpx.Response:
    """Minimal stand-in for the hub's read endpoints."""
    path = request.url.path
    if path == "/v1/devices/7":
        return httpx.Response(200, json=DEVICE)
    if path == "/v1/devices/404":
        return httpx.Response(404, json={"error": "device not found"})
    if path == "/v1/devices/7/telemetry":
        limit = int(request.url.params.get("limit", "50"))
        if limit == 1:
            return httpx.Response(200, json=[_frame(5)])
        return httpx.Response(200, json=[_frame(i) for i in range(min(limit, 3))])
    if path == "/v1/parking/lots":
        return httpx.Response(200, json=LOTS)
    if path == "/v1/parking/lots/lot-1/states":
        return httpx.Response(200, json=STATES)
    if path == "/v1/parking/lots/nope/states":
        return httpx.Response(404, json={"error": "lot not found"})
    if path == "/v1/parking/availability":
        return httpx.Response(
            200,
            json=[
                {"slot_id": "A1", "available": False},
                {"slot_id": "A2", "available": True},
            ],
        )
    return httpx.Response(404, json={"error": "unknown path"})


def _hub(**kwargs: Any) -> HubClient:
    transport = httpx.MockTransport(_hub_handler)
    return HubClient("http://hub.test", "hub-token", transport=transport, **kwargs)


@pytest.fixture(autouse=True)
def _configured(monkeypatch: pytest.MonkeyPatch) -> None:
    from app.settings import settings

    monkeypatch.setattr(settings, "MCP_TOKEN_SECRET", SECRET)


def _principal(audience: str, *scopes: str, ttl: int = 60) -> Any:
    return verify_token(
        mint_token(
            subject="run-1",
            tenant="tenant-a",
            audience=audience,
            scopes=list(scopes),
            ttl_seconds=ttl,
        ),
        audience=audience,
    )


def _client(server: Any) -> Client:
    """In-memory client; raise_exceptions makes a refused tool call raise."""
    return Client(server, raise_exceptions=True)


def _text(result: Any) -> str:
    return next(block.text for block in result.content if isinstance(block, TextContent))


async def _error(client: Client, name: str, arguments: dict[str, Any]) -> str:
    """A refused call comes back as an error result, not an exception."""
    result = await client.call_tool(name, arguments)
    assert result.is_error is True, result
    return _text(result)


def _payload(result: Any) -> dict[str, Any]:
    """Unwrap a CallToolResult into the tool's envelope."""
    if result.structured_content:
        return result.structured_content
    return json.loads(_text(result))


# ── token scoping ────────────────────────────────────────────────────────────


async def test_token_scopes_decide_which_tools_exist() -> None:
    server = iot.build(_principal("iot-mcp", "get_device_health"), _hub())
    async with _client(server) as client:
        tools = {tool.name for tool in (await client.list_tools()).tools}
    assert tools == {"get_device_health"}


async def test_parking_serves_its_own_tools_only() -> None:
    principal = _principal("parking-mcp", *parking.TOOLS)
    server = parking.build(principal, _hub())
    async with _client(server) as client:
        tools = {tool.name for tool in (await client.list_tools()).tools}
    assert tools == set(parking.TOOLS)
    assert not tools & set(iot.TOOLS)


def test_token_for_another_server_is_refused() -> None:
    token = mint_token(subject="r", tenant="t", audience="iot-mcp", scopes=["get_device_health"])
    with pytest.raises(TokenError):
        verify_token(token, audience="parking-mcp")


def test_expired_token_is_refused() -> None:
    token = mint_token(subject="r", tenant="t", audience="iot-mcp", scopes=[], ttl_seconds=1)
    with pytest.raises(TokenError):
        verify_token(token, audience="parking-mcp")


def test_ttl_above_ceiling_is_refused() -> None:
    with pytest.raises(TokenError):
        mint_token(subject="r", tenant="t", audience="iot-mcp", scopes=[], ttl_seconds=3600)


# ── iot-mcp ──────────────────────────────────────────────────────────────────


async def test_device_health_envelope() -> None:
    server = iot.build(_principal("iot-mcp", "get_device_health"), _hub())
    async with _client(server) as client:
        out = _payload(await client.call_tool("get_device_health", {"device_id": "7"}))
    assert set(out) == {"data", "evidence_ids", "as_of", "truncated", "next_cursor"}
    assert out["data"]["device_id"] == 7
    assert out["data"]["online"] is True
    assert out["evidence_ids"] == ["dev_7"]
    assert out["as_of"] == "2026-11-25T10:00:05Z"


async def test_latest_readings_hides_raw_payload() -> None:
    server = iot.build(_principal("iot-mcp", "get_latest_readings"), _hub())
    async with _client(server) as client:
        out = _payload(await client.call_tool("get_latest_readings", {"device_id": "7"}))
    assert out["data"]["frame"]["seq"] == 5
    assert "payload" not in out["data"]["frame"]
    assert out["evidence_ids"] == ["evt_105"]


async def test_sensor_history_marks_truncation() -> None:
    server = iot.build(_principal("iot-mcp", "get_sensor_history"), _hub())
    start = datetime(2026, 11, 25, 9, 0, tzinfo=UTC)
    end = start + timedelta(hours=1)
    args = {"device_id": "7", "from_time": start.isoformat(), "to_time": end.isoformat()}
    async with _client(server) as client:
        out = _payload(await client.call_tool("get_sensor_history", {**args, "limit": 5}))
        small = _payload(await client.call_tool("get_sensor_history", {**args, "limit": 2}))
    # A full page means "there may be more"; a short page is complete.
    assert out["truncated"] is False
    assert len(out["data"]["frames"]) == 3
    assert small["truncated"] is True
    assert len(small["data"]["frames"]) == 2


async def test_history_window_longer_than_24h_is_invalid() -> None:
    server = iot.build(_principal("iot-mcp", "get_sensor_history"), _hub())
    start = datetime(2026, 11, 20, 9, 0, tzinfo=UTC)
    end = start + timedelta(hours=30)
    async with _client(server) as client:
        text = await _error(
            client,
            "get_sensor_history",
            {"device_id": "7", "from_time": start.isoformat(), "to_time": end.isoformat()},
        )
    assert "INVALID_ARGUMENT" in text


async def test_missing_device_maps_to_not_found() -> None:
    server = iot.build(_principal("iot-mcp", "get_device_health"), _hub())
    async with _client(server) as client:
        text = await _error(client, "get_device_health", {"device_id": "404"})
    assert "NOT_FOUND" in text


# ── parking-mcp ──────────────────────────────────────────────────────────────


async def test_lot_and_slot_reads() -> None:
    server = parking.build(_principal("parking-mcp", "get_parking_lot", "get_slot_state"), _hub())
    async with _client(server) as client:
        lot = _payload(await client.call_tool("get_parking_lot", {"lot_id": "lot-1"}))
        slot = _payload(
            await client.call_tool("get_slot_state", {"lot_id": "lot-1", "slot_id": "A2"})
        )
    assert lot["data"]["name"] == "North"
    assert slot["data"]["physical"] == "free"
    assert slot["evidence_ids"] == ["slot_A2"]


async def test_slot_missing_from_lot_is_not_found() -> None:
    server = parking.build(_principal("parking-mcp", "get_slot_state"), _hub())
    async with _client(server) as client:
        text = await _error(client, "get_slot_state", {"lot_id": "lot-1", "slot_id": "Z9"})
    assert "NOT_FOUND" in text


async def test_lot_states_truncate_on_limit() -> None:
    server = parking.build(_principal("parking-mcp", "get_lot_states"), _hub())
    async with _client(server) as client:
        one = _payload(await client.call_tool("get_lot_states", {"lot_id": "lot-1", "limit": 1}))
        all_ = _payload(await client.call_tool("get_lot_states", {"lot_id": "lot-1"}))
    assert one["truncated"] is True and len(one["data"]["slots"]) == 1
    assert all_["truncated"] is False and len(all_["data"]["slots"]) == 2


async def test_occupancy_summary_counts_disagreements() -> None:
    server = parking.build(_principal("parking-mcp", "get_occupancy_summary"), _hub())
    async with _client(server) as client:
        out = _payload(await client.call_tool("get_occupancy_summary", {"lot_id": "lot-1"}))
    assert out["data"]["slots"] == 2
    assert out["data"]["by_physical"] == {"occupied": 1, "free": 1}
    assert out["data"]["physical_logical_disagreements"] == 1


async def test_availability_returns_free_slots_only() -> None:
    server = parking.build(_principal("parking-mcp", "get_availability"), _hub())
    start = datetime(2026, 11, 25, 9, 0, tzinfo=UTC)
    end = start + timedelta(hours=2)
    async with _client(server) as client:
        out = _payload(
            await client.call_tool(
                "get_availability",
                {"lot_id": "lot-1", "from_time": start.isoformat(), "to_time": end.isoformat()},
            )
        )
    assert out["data"]["available"] == 1
    assert [row["slot_id"] for row in out["data"]["slots"]] == ["A2"]


# ── transport errors ─────────────────────────────────────────────────────────


async def test_hub_timeout_maps_to_timeout_code() -> None:
    def handler(request: httpx.Request) -> httpx.Response:
        raise httpx.ReadTimeout("slow", request=request)

    hub = HubClient("http://hub.test", "t", transport=httpx.MockTransport(handler))
    server = iot.build(_principal("iot-mcp", "get_device_health"), hub)
    async with _client(server) as client:
        text = await _error(client, "get_device_health", {"device_id": "7"})
    assert "TIMEOUT" in text
