#!/usr/bin/env bash
# End-to-end local demo for the parking slice (P5.8).
#
#   docker compose -f deploy/compose.dev.yaml up -d --build
#   ./deploy/demo.sh
#
# Exercises the browser-facing web proxy, the reservation state machine, the
# agent request -> operator approval path, parking SSE, MQTT ACLs and the
# backup/restore drill. Low-risk REQUEST_SENSOR_CHECK is used so the demo
# leaves parking state unchanged; the demo reservation is cancelled.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

HUB_URL="${HUB_URL:-http://localhost:8080}"
WEB_URL="${WEB_URL:-http://localhost:3000}"
API_TOKEN="${HUB_API_TOKEN:-dev-hub-agent-token}"

TMP="$(mktemp -d)"
SSE_PID=""
cleanup() {
  if [ -n "$SSE_PID" ]; then
    kill "$SSE_PID" >/dev/null 2>&1 || true
    wait "$SSE_PID" >/dev/null 2>&1 || true
  fi
  rm -rf "$TMP"
}
trap cleanup EXIT

say() { printf '\n==> %s\n' "$*"; }
fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }

command -v curl >/dev/null || fail "curl is required"
command -v python3 >/dev/null || fail "python3 is required"

status_of() {
  python3 -c 'import json,sys; print(json.load(sys.stdin)["status"])'
}

say "1. Health and containerized web UI"
curl -fsS "$HUB_URL/healthz" >/dev/null
curl -fsS "$HUB_URL/readyz" >/dev/null
curl -fsS -o /dev/null "$WEB_URL/parking"
curl -fsS -o /dev/null "$WEB_URL/parking/operator"
echo "hub and web are up"

say "2. Subscribe to the parking SSE stream"
timeout 15 curl -sN \
  -H "Authorization: Bearer $API_TOKEN" \
  "$HUB_URL/v1/parking/stream" >"$TMP/sse.txt" &
SSE_PID=$!
sleep 0.5

say "3. Pick a lot/slot through the web proxy and book a future hold"
LOTS="$(curl -fsS "$WEB_URL/api/parking/lots")"
LOT_ID="$(python3 -c '
import json, sys
lots = json.load(sys.stdin)
print(next(lot["id"] for lot in lots if lot["slots"] > 0))
' <<<"$LOTS")"

START_AT="$(python3 -c 'import datetime as d; print((d.datetime.now(d.timezone.utc) + d.timedelta(days=1)).strftime("%Y-%m-%dT%H:%M:%SZ"))')"
END_AT="$(python3 -c 'import datetime as d; print((d.datetime.now(d.timezone.utc) + d.timedelta(days=1, hours=2)).strftime("%Y-%m-%dT%H:%M:%SZ"))')"

AVAIL="$(curl -fsS --get "$WEB_URL/api/parking/availability" \
  --data-urlencode "lot_id=$LOT_ID" \
  --data-urlencode "from=$START_AT" \
  --data-urlencode "to=$END_AT")"
SLOT_ID="$(python3 -c '
import json, sys
slots = json.load(sys.stdin)
print(next(slot["slot_id"] for slot in slots if slot["available"]))
' <<<"$AVAIL")"

IDEM="demo-hold-$(date +%s)-$RANDOM"
HOLD_BODY="$(python3 -c '
import json, sys
print(json.dumps({
    "slot_id": sys.argv[1],
    "starts_at": sys.argv[2],
    "ends_at": sys.argv[3],
    "idempotency_key": sys.argv[4],
    "vehicle_plate": "DEMO-123",
}))
' "$SLOT_ID" "$START_AT" "$END_AT" "$IDEM")"
HOLD="$(curl -fsS -X POST "$WEB_URL/api/parking/reservations" \
  -H 'Content-Type: application/json' -d "$HOLD_BODY")"
RESERVATION_ID="$(python3 -c 'import json,sys; print(json.load(sys.stdin)["id"])' <<<"$HOLD")"
[ "$(status_of <<<"$HOLD")" = "HELD" ] || fail "hold did not return HELD"
echo "reservation $RESERVATION_ID held"

say "4. Confirm and cancel the reservation (legal state transitions)"
CONFIRMED="$(curl -fsS -X POST "$WEB_URL/api/parking/reservations/$RESERVATION_ID/confirm")"
[ "$(status_of <<<"$CONFIRMED")" = "CONFIRMED" ] || fail "confirm did not return CONFIRMED"
CANCELLED="$(curl -fsS -X POST "$WEB_URL/api/parking/reservations/$RESERVATION_ID/cancel")"
[ "$(status_of <<<"$CANCELLED")" = "CANCELLED" ] || fail "cancel did not return CANCELLED"
echo "reservation $RESERVATION_ID confirmed then cancelled"

say "5. Agent requests an action; operator approves through the server-side proxy"
DEVICES="$(curl -fsS -H "Authorization: Bearer $API_TOKEN" "$HUB_URL/v1/devices")"
DEVICE_ID="$(python3 -c 'import json,sys; print(json.load(sys.stdin)[0]["id"])' <<<"$DEVICES")"
ACTION_IDEM="demo-action-$(date +%s)-$RANDOM"
ACTION_BODY="$(python3 -c '
import json, sys
print(json.dumps({
    "type": "REQUEST_SENSOR_CHECK",
    "target_id": sys.argv[1],
    "parameters": {"reason": "demo end-to-end check"},
    "rationale": "Demo: verify operator approval without changing parking state",
    "idempotency_key": sys.argv[2],
}))
' "$DEVICE_ID" "$ACTION_IDEM")"
ACTION="$(curl -fsS -X POST "$HUB_URL/v1/agent/actions" \
  -H "Authorization: Bearer $API_TOKEN" \
  -H 'Content-Type: application/json' \
  -d "$ACTION_BODY")"
ACTION_ID="$(python3 -c 'import json,sys; print(json.load(sys.stdin)["id"])' <<<"$ACTION")"

# An agent token must not be able to approve its own request.
AGENT_CODE="$(curl -s -o "$TMP/agent-decision.json" -w '%{http_code}' \
  -X POST "$HUB_URL/v1/actions/$ACTION_ID/decision" \
  -H "Authorization: Bearer $API_TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"decision":"approved"}')"
[ "$AGENT_CODE" = "403" ] || fail "agent approval returned $AGENT_CODE, expected 403"
echo "agent approval refused (403)"

DECISION="$(curl -fsS -X POST "$WEB_URL/api/parking/actions/$ACTION_ID/decision" \
  -H 'Content-Type: application/json' \
  -d '{"decision":"approved","note":"demo operator approval"}')"
python3 -c '
import json, sys
d = json.load(sys.stdin)
assert d["decision"] == "approved", d
assert d["status"] == "completed", d
' <<<"$DECISION"
echo "action $ACTION_ID completed by operator proxy"

say "6. Verify SSE delivered reservation and action frames"
for _ in $(seq 1 20); do
  if grep -q '^event: reservation.updated' "$TMP/sse.txt" &&
    grep -q '^event: action.updated' "$TMP/sse.txt"; then
    break
  fi
  sleep 0.25
done
kill "$SSE_PID" >/dev/null 2>&1 || true
wait "$SSE_PID" >/dev/null 2>&1 || true
SSE_PID=""
grep -q '^event: reservation.updated' "$TMP/sse.txt" || {
  cat "$TMP/sse.txt" >&2
  fail "no reservation.updated SSE frame"
}
grep -q '^event: action.updated' "$TMP/sse.txt" || {
  cat "$TMP/sse.txt" >&2
  fail "no action.updated SSE frame"
}
echo "SSE frames observed"

say "7. Check hub stats (ingest queue + outbox)"
STATS="$(curl -fsS -H "Authorization: Bearer $API_TOKEN" "$HUB_URL/v1/stats")"
python3 -c '
import json, sys
stats = json.load(sys.stdin)
assert "ingest_queue_depth" in stats["counters"], stats
assert all(k in stats["outbox"] for k in ("pending", "retrying", "oldest_age_seconds")), stats
' <<<"$STATS"
echo "stats counters present"

say "8. MQTT ACL verification"
./deploy/verify-mqtt-acl.sh

say "9. Backup/restore drill"
KEEP_DUMP=0 ./deploy/backup-restore.sh

printf '\nDemo passed: reservation %s cancelled, action %s completed, SSE/stats/MQTT/backup checks green.\n' \
  "$RESERVATION_ID" "$ACTION_ID"
