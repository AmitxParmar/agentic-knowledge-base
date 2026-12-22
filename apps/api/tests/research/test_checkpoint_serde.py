"""Round-trip checks for the minimal async Postgres checkpointer."""

from __future__ import annotations

import pytest

from src.research.checkpoint import _deserialize, _serialize


@pytest.mark.parametrize(
    "value",
    [
        {"a": 1, "nested": ["x", 2]},
        "deadbeef",
        123,
        None,
        b"abc",
    ],
)
def test_checkpoint_serde_round_trip(value: object) -> None:
    assert _deserialize(_serialize(value)) == value
