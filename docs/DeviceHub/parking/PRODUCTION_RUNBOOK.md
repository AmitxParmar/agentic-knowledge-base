# Production runbook — parking slice

| | |
|---|---|
| Status | Implemented for the local stack (P5 / M10) |
| Date | 2026-12-20 |
| Scope | MQTT posture, secrets/CI, backup drill, containerized web |
| Parent | [M10 Production Readiness](M10_PRODUCTION_READINESS.md) · [Security and tenancy](10-security-and-tenancy.md) |

Commands below run from the repo root. They assume the local Compose stack:

```bash
docker compose -f deploy/compose.dev.yaml up -d --build
```

## 1. MQTT posture

| Control | Where |
|---|---|
| Per-device ACLs (device publishes only its own topics; hub reads all devices) | `deploy/mosquitto/acl` |
| Anonymous clients refused | `deploy/mosquitto/mosquitto.conf` (`allow_anonymous false`) |
| Persistent session (`clean_session=false`, stable client id) | `apps/hub/src/worker/mod.rs` |
| Broker persistence, queue bounds, 2 KiB message limit | `deploy/mosquitto/mosquitto.conf` |
| ACL regression check | `deploy/verify-mqtt-acl.sh` |

```bash
./deploy/verify-mqtt-acl.sh
# ok   device publish to own topic is delivered
# ok   cross-device publish is dropped
# ok   anonymous publish is refused
# ok   device cannot read another device's command
```

Mosquitto still acknowledges a denied QoS 1 publish; the check therefore
subscribes as the hub and asserts the message is **not delivered**. The hub
re-subscribes on every ConnAck, so a broker that lost session state converges.

### TLS (production)

The dev listener is plaintext on localhost. For any non-localhost deployment:

1. Put `server.crt`, `server.key` and `ca.crt` in a broker-only volume and
   uncomment the `listener 8883` block in `mosquitto.conf`.
2. Set `MQTT_TLS=true` and `MQTT_PORT=8883` on the hub.
3. Do not publish port 1883 off the host; only 8883 should be reachable.
4. Rotate the certificate with the broker credentials procedure below.

### Credential rotation

```bash
# Local: regenerate the broker password file, then recreate the broker and hub.
HUB_MQTT_PASSWORD='<new-hub-password>' DEVICE_PASSWORD='<new-device-password>' \
  docker compose -f deploy/compose.dev.yaml up -d --force-recreate \
  mosquitto-init mosquitto hub

# Device-side: update the firmware/provisioning secret, then reconnect.
# Verify: ./deploy/verify-mqtt-acl.sh
```

Rotate the device password when a device is lost or a secret may have leaked.
The password file stores hashes; plaintext is only at issuance.

## 2. Secrets

| Secret | Local | Deployed |
|---|---|---|
| `HUB_API_TOKEN`, `HUB_OPERATOR_TOKEN` | `deploy/.env` (git-ignored) | Render/Vercel env |
| MQTT hub/device passwords | `deploy/.env` | broker secret + device provisioning |
| Database URL | `deploy/.env` | Render env; runtime role is not `BYPASSRLS` |
| Model/observability keys | `deploy/.env` | provider/gateway env |

Rules:

- No secret in a client bundle, prompt, tool output or log. Demo tokens are
  named `dev-*` / `*-change-me` and are only valid on localhost.
- Set `APP_ENV=production` only with real tokens: the hub refuses to boot with
  a demo bearer token in production (ADR-0021). Leave `APP_ENV` unset or
  `development` for local Compose.
- Rotate on exposure; assume demo values are public.
- `.env` files are excluded from Git and from Docker build context
  (`.gitignore`, `.dockerignore`).

Checks:

```bash
./scripts/check-no-secrets.sh        # tracked env files + live-key prefixes
docker compose -f deploy/compose.dev.yaml config --quiet
```

Both run in CI (`security` job). The Rust job also runs `cargo fmt`,
`cargo clippy --workspace --all-targets -- -D warnings` and
`cargo test --workspace` against a disposable Postgres service.

## 3. Backup and restore drill

```bash
./deploy/backup-restore.sh
```

The script dumps `research_workspace` with `pg_dump -Fc` into `backups/`,
restores it into a throwaway `restore_check_*` database, compares row counts for
`core.device`, `core.telemetry_event`, `core.outbox`, `parking.slot` and
`parking.slot_event`, compares the SQLx and Alembic heads, then drops the
scratch database. `KEEP_DUMP=0` removes the dump on success.

Last local drill (2026-12-20): dump 108 KiB; restore matched
`core.device=2`, `parking.slot=15`, `parking.slot_event=19`,
`sqlx_head=12`, `alembic_head=b5e8d2f4c9a1`.

Production: use the managed provider's point-in-time restore, then run the same
row-count and migration-head comparisons against the restored instance. Never
restore over a live database.

## 4. Containerized web

`web` is now a Compose service (`apps/web/Dockerfile`, Next.js standalone).

```bash
docker compose -f deploy/compose.dev.yaml up -d --build web
curl -s -o /dev/null -w '%{http_code}\n' http://localhost:3000/parking
curl -s http://localhost:3000/api/parking/lots
```

Runtime env stays server-side (`HUB_API_URL=http://hub:8080`,
`HUB_API_TOKEN`, `HUB_OPERATOR_TOKEN`); the browser uses same-origin proxies.
`NEXT_PUBLIC_API_BASE_URL` is baked at build time and only points at the Python
API. Host development still works with `pnpm --filter web dev` on port 3000;
stop the container first to free the port.

## 5. Known gaps

- Real `core.app_user` / `core.membership` authentication is post-P5 (P4 §7).
- TLS certificates are deployment-specific and not committed; the 8883 block
  is commented until a certificate exists.
- IR occupancy thresholds/direction remain `[HW-TBD]`; real telemetry stays
  fail-closed until `parking.slot_sensor.occupied_below` is measured and set
  (see [INGEST_HOT_PATH](INGEST_HOT_PATH.md)).
- ClickHouse remains an S2 decision, not part of this stack.
