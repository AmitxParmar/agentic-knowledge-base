# M10 — Production readiness

| | |
|---|---|
| Status | P5 local hardening closed — RLS, rate limiting, production secret guard, MQTT posture, secrets/CI, backup drill, containerized UI, security checklist and runnable demo are in place; real auth, deployment TLS certs, scheduled backups and hardware calibration remain deferred/open |
| Date | 2026-11-29 (P5 slices 2026-12-09 … 2026-12-23) |
| Parent | [MASTER_PLAN](MASTER_PLAN.md) |
| Prerequisites | M8 closed; M9 closed; P1–P4 closed; no new host added |

## 1. Decisions made first

| # | Decision | Choice | Consequence |
|---|---|---|---|
| D1 | Always-on host | **No new cloud host.** Local Docker Compose backend for cloning/development; existing cloud paths stay intact. | Nothing new to provision. Production hosting remains outside this slice. |
| D2 | Tenant model | **Single seeded tenant** + identity-derived `tenant_id` per ADR-0009. | P5 now implements RLS with a non-`BYPASSRLS` runtime role and a cross-tenant test. No true multi-tenant product promise. |
| D3 | Backup/restore | **Local Postgres volume + `pg_dump`/`pg_restore`; Neon PITR for existing cloud.** No self-managed backup service. | Document restore; verify on a scratch DB before any destructive restore. |

## 2. What this slice implements (no app refactor)

- `deploy/compose.dev.yaml` now starts local **Postgres pgvector**, **Redis**,
  **Mosquitto**, **Rust hub**, and **Python API/worker**. No Postgres/Redis/MQTT
  cloud service is required for local development.
- One local database `research_workspace` with separate `public`, `core`, and
  `parking` schemas. Migration ownership unchanged: Alembic `public`; SQLx
  `core`/`parking`. The API container runs `alembic upgrade head`; the hub runs
  `sqlx::migrate!`.
- `mosquitto-init` generates per-device MQTT credentials into a named volume;
  existing ACLs are reused. Demo-only defaults; not production secrets.
- Committed examples: `deploy/.env.example`, `apps/api/.env.example`,
  `apps/hub/.env.example`; updated `apps/web/.env.example` and
  `apps/bridge/.env.example`. `.env` remains ignored.
- Web/docs are still host-run (`pnpm --filter web dev` / `pnpm --filter docs
  dev`); full UI containerization is not claimed.
- `docs/DeviceHub/LOCAL_DEVELOPMENT.md` updated to current Compose commands and
  correct env names (`HUB_DATABASE_URL`, `MQTT_HOST`/`MQTT_PORT`, etc.).

## 3. Backup / restore (local)

```bash
# backup
docker compose -f deploy/compose.dev.yaml exec -T postgres \
  pg_dump -U postgres -d research_workspace -Fc > research_workspace.dump

# restore to a scratch database first; never blindly restore over a working DB
docker compose -f deploy/compose.dev.yaml exec -T postgres \
  createdb -U postgres restore_check
docker compose -f deploy/compose.dev.yaml exec -T postgres \
  pg_restore -U postgres -d restore_check < research_workspace.dump
```

For Neon, use its managed point-in-time restore, then verify `alembic current`
and `sqlx::migrate!` head. `migrate-reset` must never point at the existing
Knowledge Base database.

## 4. P5 RLS, tenant-context and outbox-retention slice (implemented 2026-12-09)

P4 was accepted by the user's instruction to continue hardening. This P5 slice
implements the tenant boundary and the first outbox operational guardrails:

| Change | Location |
|---|---|
| RLS enabled and forced on all 19 tenant tables, plus `core.current_tenant_id()` | `apps/hub/migrations/0010_tenant_rls.sql` |
| `tenant_id` added to `core.dead_letter`; worker dead letters are tenant-scoped | migration + `apps/hub/src/worker/mod.rs` |
| Deployment tenant `HUB_TENANT_ID` (defaults to the seeded demo tenant) | `crates/common/src/config.rs` |
| Every runtime connection sets `app.tenant_id`; every hub write transaction copies it into `SET LOCAL` | `apps/hub/src/db.rs`, callers in `parking`, `actions`, `parking_events` |
| Optional owner-only `HUB_MIGRATION_DATABASE_URL`; runtime role is non-`BYPASSRLS` | `apps/hub/src/db.rs`, binaries, Compose |
| Local `devicehub_app` role created by `postgres-init` and granted only the DML it needs | `deploy/postgres/devicehub-app.sql`, `deploy/compose.dev.yaml` |
| Cross-tenant reads, writes, outbox claims and replay fail closed | `apps/hub/tests/rls.rs` |
| Delivered outbox rows are pruned after `OUTBOX_RETENTION_HOURS` (168 h default); undispatched rows are never pruned | `outbox::prune_dispatched`, worker retention sweep |
| Outbox lag is logged every 60 s; warning when the oldest undispatched row exceeds `OUTBOX_LAG_WARN_SECONDS` (60 s default) | `outbox::lag`, worker sweep |

The tenant is deployment configuration, never a request body, topic or model
output. The runtime role does not own the schema and has no `BYPASSRLS`; the
migration role is separate in local Compose. A superuser connection still
bypasses RLS, so production and tests must use the application role.

## 4a. P5 rate-limit slice (implemented 2026-12-12)

Per-token token-bucket limiting runs in the bearer-token middleware, after
authentication:

| Change | Location |
|---|---|
| Limiter, refill, `Retry-After` decision, lazy prune | `apps/hub/src/rate_limit.rs` |
| One bucket per presented token, built into `AppState` | `apps/hub/src/state.rs` |
| `429` + `Retry-After` after auth, before any handler | `apps/hub/src/api/auth.rs` |
| `RATE_LIMIT_RPS` (default 50) and `RATE_LIMIT_BURST` (default 100); `0` disables | `crates/common/src/config.rs`, `.env.example` files |
| Decision and limits | [ADR-0020](../adr/0020-in-house-rate-limiting.md) |

Unit tests cover burst exhaustion, refill, per-key isolation, disabled mode and
the prune threshold. This is per process, not per IP; horizontal scaling needs a
shared store (ADR-0020 revisit condition).

## 4b. Ingest slice (implemented 2026-12-20)

Phase 0 + Phase 1 + Phase 2 + Phase 3 of the sensor → database plan:
[INGEST_HOT_PATH.md](INGEST_HOT_PATH.md).

| Change | Location |
|---|---|
| Ingest latency snapshot (`frames`, `avg_millis`, `max_millis`) and simulator report fields | `parking_events.rs`, `simulator.rs` |
| Real telemetry drives occupancy via calibrated channels (`occupied_below`, fail-closed, `[HW-TBD]` values) | `0012_slot_sensor_calibration.sql`, `parking_events.rs`, `worker/mod.rs` |
| Lock-free fast path for duplicate/stale/unchanged/debouncing frames | `parking_events.rs` |
| `slot_state.last_sensor_event_at` replacing the per-frame `slot_event` scan | `0011_slot_state_sensor_ts.sql`, `parking_events.rs` |
| Transaction re-checks under `FOR UPDATE` and keeps `version` CAS | `parking_events.rs` |
| Bounded 256-job queue, single writer, 10 s job timeout | `worker/mod.rs` |
| `ingest_queue_depth` and `ingest_timeouts` in `/v1/stats` counters | `state.rs` |

SQL batch inserts are deferred until profiling shows the single writer is the
limit (~370 frames/s measured locally). Real occupancy stays disabled until the
bench IR thresholds are measured and set (`[HW-TBD]`).

## 4c. MQTT production posture (implemented 2026-12-20)

| Change | Location |
|---|---|
| Per-device ACL regression check (own publish delivered; cross-device, anonymous and cross-device command all denied) | `deploy/verify-mqtt-acl.sh` |
| Persistent hub session (`clean_session=false`, stable client id); broker logs `c0` | `worker/mod.rs` |
| Broker persistence, 7-day persistent-client expiry, 1000 queued / 20 inflight messages, 2 KiB message limit, no zero-length client ids | `deploy/mosquitto/mosquitto.conf` |
| TLS listener example (8883) and rotation procedure | `mosquitto.conf`, [PRODUCTION_RUNBOOK](PRODUCTION_RUNBOOK.md) |

The dev listener stays plaintext on localhost. Production must terminate TLS on
8883 and set `MQTT_TLS=true`; no certificate is committed.

## 4d. Secrets and CI (implemented 2026-12-20)

| Change | Location |
|---|---|
| Tracked-env and live-key-prefix scan | `scripts/check-no-secrets.sh` |
| Production boot rejects `dev-*` / `*-change-me` bearer tokens when `APP_ENV=production` (error names the variable, not the value) | `crates/common/src/config.rs`, [ADR-0021](../adr/0021-production-secret-guard.md) |
| CI `security` job: secret scan + `docker compose config --quiet` | `.github/workflows/ci.yml` |
| CI read-only `contents` permission; fixed the malformed `eval` job header | `.github/workflows/ci.yml` |
| `.env` files excluded from Git and from the Docker build context | `.gitignore`, `.dockerignore` |
| Rotation and storage rules | [PRODUCTION_RUNBOOK](PRODUCTION_RUNBOOK.md) §2 |

Existing CI already runs Python lint/typecheck/tests, TypeScript lint/typecheck,
and Rust fmt/clippy/workspace tests against a disposable Postgres service.

## 4e. Backup/restore drill (implemented 2026-12-20)

`deploy/backup-restore.sh` dumps `research_workspace`, restores into a throwaway
database, compares row counts and SQLx/Alembic heads, and drops the scratch
database. Local drill result: 108 KiB dump, restore matched `core.device=2`,
`parking.slot=15`, `parking.slot_event=19`, `sqlx_head=12`,
`alembic_head=b5e8d2f4c9a1`. Production still uses managed PITR; this drill
proves the dump is restorable.

## 4f. Containerized web (implemented 2026-12-20)

| Change | Location |
|---|---|
| Next.js standalone image (multi-stage, non-root user) | `apps/web/Dockerfile`, `apps/web/next.config.js` |
| `web` Compose service on 3000 with server-only hub env | `deploy/compose.dev.yaml` |
| Secret-safe Docker build context | `.dockerignore` |
| Host `pnpm --filter web dev` still available | `apps/web/package.json` |

Verified: `/`, `/parking`, `/parking/operator` and `/api/parking/lots` return
200 from the container; the proxy returns `Bench Lot` and `SIM Lot`.

## 4g. Security checklist and runnable demo (implemented 2026-12-23)

| Change | Location |
|---|---|
| Per-control P5 implementation checklist with status and code/test/doc evidence | [SECURITY §13](../SECURITY.md#13-p5-implementation-checklist) |
| Runnable local demo: health/pages, web proxy booking, hold→confirm→cancel, agent action request, agent approval refused (403), operator proxy approval, SSE frames, stats, MQTT ACLs, backup/restore drill | `deploy/demo.sh` |
| MQTT ACL probes use explicit client ids so broker rejection cannot mask a negative publish test | `deploy/verify-mqtt-acl.sh` |

Verified locally: `./deploy/demo.sh` completed all steps, including
`reservation.updated` and `action.updated` SSE frames, four MQTT ACL checks,
and the backup/restore drill (`sqlx_head=12`, `alembic_head=b5e8d2f4c9a1`).

## 5. Still deferred in M10 (not done in this slice)

- Real user authentication and `core.app_user` / `core.membership` (post-P5;
  see [P4 §7](P4_SYSTEM_DESIGN_CLOSURE.md#7-tenant-user-and-authentication-model)).
- Deployment-specific TLS certificates for MQTT/HTTP and off-host secret store
  wiring (procedure is documented; certificates/values are not committed).
- Scheduled/off-host backups beyond the verified local `pg_dump` drill.
- Measured IR thresholds and occupied direction (`[HW-TBD]`); real telemetry
  stays fail-closed until `parking.slot_sensor.occupied_below` is set.
- Shared rate-limit store and horizontal scaling (ADR-0020 revisit condition).
- ClickHouse (S2 decision only; PostgreSQL remains the source of truth).

## 6. Verification

- `docker compose -f deploy/compose.dev.yaml config --quiet`.
- `docker compose -f deploy/compose.dev.yaml up -d --build`.
- `./deploy/demo.sh` — end-to-end local demo passes: booking via the web proxy,
  action request → agent 403 → operator approval via server-only proxy, SSE
  frames, stats, MQTT ACLs and backup/restore.
- `./deploy/verify-mqtt-acl.sh` — all four ACL checks pass; broker shows the
  hub connected with `c0` (persistent session).
- `./deploy/backup-restore.sh` — dump/restore/count/migration-head comparison
  passes.
- `./scripts/check-no-secrets.sh` — no tracked env files or obvious live keys.
- `cargo test -p devicehub-common` — production rejects demo tokens; development
  and real production tokens still boot.
- `docker compose -f deploy/compose.dev.yaml build web` and
  `curl -s -o /dev/null -w '%{http_code}' http://localhost:3000/parking` → 200.
- `TEST_DATABASE_URL=postgres://postgres:postgres@localhost:5432/<scratch> \
  cargo test -p devicehub-hub --tests -- --test-threads=1`
- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `curl -H "Authorization: Bearer $HUB_API_TOKEN" http://localhost:8080/v1/stats`
  returns the in-process counters (including `ingest_queue_depth` /
  `ingest_timeouts`) plus the `outbox` pending / retrying / oldest-age block.
- Existing checks from M8/M9 remain green. The RLS test creates a disposable
  non-`BYPASSRLS` role, seeds a second tenant, and proves cross-tenant reads,
  writes and outbox claims/replay fail closed. The outbox test covers lag and
  delivered-row pruning.

No secrets are committed. Demo-only tokens are explicitly named `*-change-me` or
`dev-*` and are not suitable off localhost; a production hub refuses to boot
with them (ADR-0021).

## 7. Prototype-completion record

The [P1–P4 prototype track](P1_RESERVATION_PROTOTYPE.md) is complete. P4 was
design-only; P5 resumes the RLS, TLS/ACL, rate-limit, secret, CI/CD and backup
checklist. The remaining P5 work is tracked in §5.
