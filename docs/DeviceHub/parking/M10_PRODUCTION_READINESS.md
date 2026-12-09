# M10 — Production readiness

| | |
|---|---|
| Status | Paused after P4 — thin local-Docker slice done; P5 hardening not started |
| Date | 2026-11-29 |
| Parent | [MASTER_PLAN](MASTER_PLAN.md) |
| Prerequisites | M8 closed; M9 closed; no new host added |

## 1. Decisions made first

| # | Decision | Choice | Consequence |
|---|---|---|---|
| D1 | Always-on host | **No new cloud host.** Local Docker Compose backend for cloning/development; existing cloud paths stay intact. | Nothing new to provision. Production hosting remains outside this slice. |
| D2 | Tenant model | **Single seeded tenant** + identity-derived `tenant_id` per ADR-0009. | Matches current data. No true multi-tenant promise in M10. RLS/cross-tenant tests remain M10 work, not implemented here. |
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

## 4. Still deferred in M10 (not done in this slice)

- Per-device production MQTT TLS, rotation, broker ACL hardening.
- PostgreSQL RLS + cross-tenant test suite (ADR-0009).
- Rate limits, secret store, CI/CD, security checklist, demo.
- Full production UI containerization.
- Self-managed backups beyond documented `pg_dump`.
- Real user authentication and `core.app_user` / `core.membership` (post-P5;
  see [P4 §7](P4_SYSTEM_DESIGN_CLOSURE.md#7-tenant-user-and-authentication-model)).

The P4 design record supplies the sequence diagrams and the invariants that M10
previously listed as deferred. P5 still has to implement and verify them.

## 5. Verification

- `docker compose -f deploy/compose.dev.yaml config --quiet` (to run after edits).
- `docker compose -f deploy/compose.dev.yaml up --build`.
- Existing checks from M8/M9 remain green; this slice adds no app code.

No secrets are committed. Demo-only tokens are explicitly named `*-change-me` or
`dev-*` and are not suitable off localhost.

## 6. Prototype-completion pause

The local-Docker slice remains valid, but full M10 hardening is paused behind the
[P1–P4 prototype track](P1_RESERVATION_PROTOTYPE.md). P4 is complete for review
and is design-only. Resume the RLS, TLS/ACL, rate-limit, secret, CI/CD and backup
checklist as **P5** only after P4 is accepted.
