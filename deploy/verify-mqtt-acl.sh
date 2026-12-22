#!/usr/bin/env bash
# Verify the local broker's per-device ACLs and anonymous lockout.
#
#   ./deploy/verify-mqtt-acl.sh
#
# Runs mosquitto_pub/sub inside the broker container so the host does not need
# MQTT clients. Exit status is non-zero if any expectation fails.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
COMPOSE=(docker compose -f deploy/compose.dev.yaml)

DEVICE_ID="${DEVICE_ID:-0192f3c4-1a2b-7c3d-8e4f-5a6b7c8d9e0f}"
DEVICE_USER="${DEVICE_USER:-d_${DEVICE_ID}}"
OTHER_ID="${OTHER_ID:-00000000-0000-0000-0000-000000000000}"
DEVICE_PASSWORD="${DEVICE_PASSWORD:-devicepass}"
HUB_PASSWORD="${HUB_MQTT_PASSWORD:-hubpass}"

broker() {
  "${COMPOSE[@]}" exec -T mosquitto sh -c "$1"
}

fail=0
check() {
  local name="$1" expected="$2" actual="$3"
  if [ "$actual" = "$expected" ]; then
    printf 'ok   %s\n' "$name"
  else
    printf 'FAIL %s (expected %s, got %s)\n' "$name" "$expected" "$actual" >&2
    fail=1
  fi
}

# 1. A device may publish to its own event topic and the hub can read it.
# Pass explicit client ids: the broker rejects empty ids, and a failed publisher
# would otherwise look like a "denied" publish in the negative checks.
own=$(broker "
  rm -f /tmp/acl_own.out
  (timeout 6 mosquitto_sub -h localhost -p 1883 -u hub -P '$HUB_PASSWORD' \
     -i acl-own-sub -t 'dh/v1/d/$DEVICE_ID/event' -C 1 -W 4 > /tmp/acl_own.out 2>/dev/null &)
  sleep 1
  mosquitto_pub -q 1 -h localhost -p 1883 -u '$DEVICE_USER' -P '$DEVICE_PASSWORD' \
    -i acl-own-pub -t 'dh/v1/d/$DEVICE_ID/event' -m acl-probe
  sleep 2
  cat /tmp/acl_own.out
")
check "device publish to own topic is delivered" "acl-probe" "$own"

# 2. The same device may not publish to another device's topic. Mosquitto still
#    acknowledges the QoS 1 publish, so assert that nothing is delivered.
cross=$(broker "
  rm -f /tmp/acl_cross.out
  (timeout 6 mosquitto_sub -h localhost -p 1883 -u hub -P '$HUB_PASSWORD' \
     -i acl-cross-sub -t 'dh/v1/d/$OTHER_ID/telemetry' -C 1 -W 4 > /tmp/acl_cross.out 2>/dev/null &)
  sleep 1
  mosquitto_pub -q 1 -h localhost -p 1883 -u '$DEVICE_USER' -P '$DEVICE_PASSWORD' \
    -i acl-cross-pub -t 'dh/v1/d/$OTHER_ID/telemetry' -m acl-cross
  sleep 2
  cat /tmp/acl_cross.out
")
check "cross-device publish is dropped" "" "$cross"

# 3. Anonymous clients cannot connect at all.
if broker "mosquitto_pub -h localhost -p 1883 -i acl-anon-pub -t 'dh/v1/d/$OTHER_ID/telemetry' -m anon >/dev/null 2>&1"; then
  check "anonymous publish is refused" "refused" "accepted"
else
  check "anonymous publish is refused" "refused" "refused"
fi

# 4. A device cannot read another device's command topic.
leak=$(broker "
  rm -f /tmp/acl_leak.out
  (timeout 6 mosquitto_sub -h localhost -p 1883 -u '$DEVICE_USER' -P '$DEVICE_PASSWORD' \
     -i acl-leak-sub -t 'dh/v1/d/$OTHER_ID/cmd' -C 1 -W 4 > /tmp/acl_leak.out 2>/dev/null &)
  sleep 1
  mosquitto_pub -q 1 -h localhost -p 1883 -u hub -P '$HUB_PASSWORD' \
    -i acl-leak-pub -t 'dh/v1/d/$OTHER_ID/cmd' -m acl-leak
  sleep 2
  cat /tmp/acl_leak.out
")
check "device cannot read another device's command" "" "$leak"

if [ "$fail" -ne 0 ]; then
  echo "MQTT ACL verification failed" >&2
  exit 1
fi
echo "MQTT ACL verification passed"
