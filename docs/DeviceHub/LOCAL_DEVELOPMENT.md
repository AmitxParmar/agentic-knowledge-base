# LOCAL_DEVELOPMENT

Docker Compose, environment variables, migrations and run commands.

> **Status:** this document mixes two things and labels them explicitly. **Current** rows describe the repository as it exists today (updated 2026-11-29). **Planned** rows describe the target experience and are not implemented. Command names such as `just …` are conventions to implement in later phases, not existing commands. `docker compose -f deploy/compose.dev.yaml …` is current. Anything hardware-specific is `[HW-TBD]`. See [REPOSITORY_INTEGRATION](REPOSITORY_INTEGRATION.md) for the path, port, and environment mapping.

## 1. Prerequisites

| Tool | Purpose | Status in this environment (2026-11-16) |
|---|---|---|
| Docker + Docker Compose v2 | Infra and services | ✅ Docker 29.7.2, Compose v5.5.1 |
| Rust (stable, via `rustup`) | `hub-api`, `hub-worker`, simulator, bridge | ✅ cargo/rustc 1.98.0, rustup 1.29.0 — **no Rust code exists yet** |
| `just` | Task runner | ❌ not installed; no `justfile` in the repo |
| `sqlx-cli` | PostgreSQL migrations | ❌ not installed |
| Python 3.11+ and `uv` | existing `apps/api`; DeviceHub graph | ✅ uv 0.13.1; `apps/api/.venv` runs Python 3.13 |
| Node 20+ and `pnpm` | `apps/web`, `apps/docs` | ✅ Node 26.7.0, pnpm 9.0.0 |
| PostgreSQL | existing Knowledge Base storage | ⚠️ no local instance; `DATABASE_URL` points at a managed Postgres (Neon) |
| Redis | arq queue and caches | ⚠️ no local instance; `REDIS_URL` points at a managed instance (Upstash) |
| Arduino CLI or IDE `[HW-TBD]` | Flash firmware | ⚠️ `arduino-cli` present; board unknown, nothing flashed |
| `mosquitto_pub` / `mosquitto_sub` (optional) | Manual MQTT checks | ❌ not installed |
| `k6` (optional) | Load tests | ❌ not installed |

No listener was found on 5432, 6379, or 1883 at inspection time.

## 2. Compose services

**Current local stack:** `deploy/compose.dev.yaml` provides a no-cloud backend
for cloning and local development. No managed Postgres, Redis, or MQTT service
is required. Web/docs still run on the host in this slice.

```bash
cp deploy/.env.example deploy/.env   # optional overrides; do not commit deploy/.env
docker compose -f deploy/compose.dev.yaml up --build
```

| Service | Image/source | Port(s) | Status |
|---|---|---|---|
| `postgres` | `pgvector/pgvector:pg16` | 5432 | local `research_workspace` DB; `public` + `core` + `parking` schemas |
| `redis` | `redis:7-alpine` | 6379 | arq queue |
| `mosquitto-init` | `eclipse-mosquitto:2` | — | one-shot; generates per-device credentials from `HUB_MQTT_PASSWORD`/`DEVICE_PASSWORD` |
| `mosquitto` | `eclipse-mosquitto:2` | 1883 | per-device ACLs; plain TCP locally; TLS required off-laptop |
| `hub` | repo root `Dockerfile` | 8080 | Rust `all`; applies `core`/`parking` SQLx migrations on boot |
| `api` | `apps/api/Dockerfile` | 8000 | `alembic upgrade head`, then arq + uvicorn; `HUB_API_URL=http://hub:8080` |
| `web` | `apps/web/Dockerfile` | 3000 | Next.js standalone container; host `pnpm --filter web dev` remains an alternative |
| `docs` | existing `apps/docs` | 3001 | **host-run** `pnpm --filter docs dev` |

Migration ownership is unchanged: Python Alembic owns `public`; Rust SQLx owns
`core`/`parking`. The API container applies Alembic; the hub applies SQLx. One
local database with separate schemas is simpler than two containers; the cloud
deployment may still use separate databases.

No ClickHouse, OTel collector, Prometheus, or Grafana is added in this slice.
The web image is for the local stack; production hosting/TLS is still outside
this slice.

For host-only Rust iteration, keep infra in Compose and run
`cargo run -p devicehub-hub --bin all` on the host.

## 3. Environment variables

Copy the relevant example to `.env` (git-ignored); names only are committed.

- `deploy/.env.example` → `deploy/.env` for Compose overrides.
- `apps/api/.env.example` → `apps/api/.env` for host-run Python.
- `apps/hub/.env.example` → `apps/hub/.env` for host-run Rust.
- `apps/web/.env.example` → `apps/web/.env.local` for host-run web.
- `apps/bridge/.env.example` → `apps/bridge/.env` for the serial bridge.

The working file is `apps/api/.env` (untracked, ignored); `.env.example` files
contain demo-only placeholders, never real secrets.

| Variable | Example (dev) | Used by | Notes |
|---|---|---|---|
| `DATABASE_URL` | `postgresql+asyncpg://postgres:postgres@localhost:5432/research_workspace` | api, worker | Local Compose uses `postgres`; app role (RLS planned for M10) |
| `DATABASE_MIGRATOR_URL` | `postgres://hub_admin:…@localhost:5432/devicehub` | migrations | Owner role |
| `CLICKHOUSE_URL` | `http://localhost:8123` | api, worker | |
| `CLICKHOUSE_USER` / `CLICKHOUSE_PASSWORD` | `hub` / `…` | api, worker | |
| `MQTT_HOST` / `MQTT_PORT` | `mosquitto` / `1883` | hub-worker | Local Compose uses `mosquitto`; host-run uses `127.0.0.1`; TLS uses port `8883` |
| `MQTT_USERNAME` / `MQTT_PASSWORD` | `hub` / `…` | hub-worker | Service ACL; generated locally by `mosquitto-init` |
| `MQTT_TLS` | `false` | hub-worker | `true` for cloud brokers on `8883` |
| `HUB_DATABASE_URL` | `postgres://devicehub_app:devicehub_app_change_me@postgres:5432/research_workspace` (Compose) | hub | Rust `core`/`parking` DB. Compose uses the non-`BYPASSRLS` `devicehub_app` role; host-run `.env.example` still shows the local `postgres` owner for convenience |
| `HUB_MIGRATION_DATABASE_URL` | `postgres://postgres:postgres@postgres:5432/research_workspace` | hub | Optional owner URL used only for migrations; Compose sets it separately from the runtime role |
| `HUB_TENANT_ID` | `0192a000-0000-7000-8000-000000000001` | hub | Deployment tenant for the single-tenant P5 slice; defaults to the seeded demo tenant and is never taken from a request |
| `OUTBOX_RETENTION_HOURS` | `168` | hub | Delivered outbox rows older than this are pruned; undispatched rows are kept |
| `OUTBOX_LAG_WARN_SECONDS` | `60` | hub | Warn when the oldest undispatched outbox row is older than this |
| `HUB_API_TOKEN` | `dev-hub-agent-token` | hub, api, web | Same bearer token for `/v1/*` |
| `HUB_OPERATOR_TOKEN` | `dev-hub-operator-token` | hub, web | Approver role for action decisions and incident resolution; never expose to the browser |
| `JWT_SIGNING_KEY` | random 32+ bytes | api | Rotate via `kid` |
| `SERVICE_HMAC_SECRET` | random | api, agent | Signs internal calls |
| `DEVICE_COMMAND_KEY_SEED` | random | api | Derives per-device command keys |
| `HUB_API_URL` | `http://localhost:8080` | agent, web | |
| `AGENT_SERVICE_URL` | `http://localhost:8090` | api | |
| `LLM_PROVIDER` / `LLM_API_KEY` / `LLM_MODEL` | — | agent | Never logged |
| `EMBEDDING_MODEL` | — | agent | Must match `docs.chunk.embedding_model` |
| `LANGFUSE_HOST` / `LANGFUSE_PUBLIC_KEY` / `LANGFUSE_SECRET_KEY` | — | agent | Optional |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | `http://localhost:4317` | all | Optional |
| `RUST_LOG` | `info,hub=debug` | rust | |
| `HEARTBEAT_TIMEOUT_SECS` | `15` | worker | |
| `INGEST_BATCH_SIZE` / `INGEST_FLUSH_MS` | `1000` / `200` | worker | Benchmarked knobs |
| `INGEST_QUEUE_CAPACITY` | `10000` | worker | Backpressure bound |
| `NEXT_PUBLIC_API_BASE_URL` | `http://localhost:8080` | web | |

Rules: no real secrets in git; dev-only defaults live in `.env.example`; production values come from a secret store.

## 4. First-time setup

### Current — Agentic Knowledge Base (verified)

```bash
pnpm install                                   # JS workspace
cd apps/api
uv sync                                        # creates/uses apps/api/.venv
uv run alembic upgrade head                    # existing migrations (public schema)
uv run python scripts/seed.py                  # optional demo data
uv run uvicorn app.main:app --reload --port 8000
uv run arq app.workers.WorkerSettings          # second terminal
pnpm --filter web dev                          # from repo root, port 3000
```

`DATABASE_URL` and `REDIS_URL` point at managed services in the default host-run
path. For a no-cloud local stack, use the Compose setup in §2 instead.

### Current — local Docker Compose (no cloud Postgres/Redis/MQTT)

```bash
cp deploy/.env.example deploy/.env
docker compose -f deploy/compose.dev.yaml up --build
```

This starts local Postgres with pgvector, Redis, Mosquitto, the Rust hub, the
Python API/worker, and the Next.js web container. Migrations run automatically;
`0002_seed.sql` seeds one tenant and one bench device. The hub listens on
`http://localhost:8080`, API on `http://localhost:8000`, web on
`http://localhost:3000`, Postgres on `5432`, Redis on `6379`, MQTT on `1883`.

Docs stay on the host:

```bash
pnpm install
pnpm --filter docs dev         # http://localhost:3001
```

For web hot reload, stop the container and run the host dev server:

```bash
docker compose -f deploy/compose.dev.yaml stop web
pnpm --filter web dev          # http://localhost:3000
```

DeviceHub dashboard routes live in `apps/web` under `/devicehub`. `just`
commands are not current; use `docker compose …` and `pnpm …` above.

## 5. Migrations

| Store | Tool | Location | Command | Status |
|---|---|---|---|---|
| PostgreSQL `public` (existing KB) | Alembic | `apps/api/alembic/versions/` | `uv run alembic upgrade head`; API container runs it on boot | exists — do not rewrite |
| PostgreSQL `core` + `parking` | SQLx | `apps/hub/migrations/` | hub `all`/`api` applies `sqlx::migrate!` on boot | exists |
| ClickHouse | ordered `.sql` + small runner | `migrations/clickhouse/` | — | **not before S2** |

The existing `public` schema and Alembic chain must not be altered to accommodate DeviceHub; see [REPOSITORY_INTEGRATION](REPOSITORY_INTEGRATION.md) §4. `just` migration targets are not current commands. Use `docker compose … up --build` for a fresh local DB; use `uv run alembic upgrade head` for host-run. A `migrate-reset` style command, if added, must never point at the existing Knowledge Base database.

Rules: forward-only migrations; each is reviewed with `EXPLAIN` where it adds indexes; RLS policies are created in the same migration as the table; CI applies all migrations to an empty database.

## 6. Running things

Current: `docker compose -f deploy/compose.dev.yaml up --build`, `cargo run -p devicehub-hub --bin all`, `uv run uvicorn app.main:app --reload --port 8000`, `uv run arq app.workers.WorkerSettings`, `pnpm dev`. The `just …` examples in this section are **planned** target shapes, not current commands.

### Backend (host)
```bash
just api          # cargo run -p hub-api
just worker       # cargo run -p hub-worker
just test         # cargo test --workspace (+ integration tests with testcontainers)
just lint         # cargo fmt --check, clippy -D warnings
```

### Agent
```bash
just agent        # uv run uvicorn agent.main:app --reload --port 8090
just agent-test
just agent-ingest docs/manuals/        # chunk + embed device docs into pgvector
just agent-eval                         # run the evaluation scenarios, report to Langfuse
```

### Web
```bash
just web          # pnpm dev (port 3000)
just web-test
```

### Simulated fleet
```bash
just sim --devices 100 --rate 10hz --tenants 2                    # steady load
just sim --devices 1000 --rate 5hz --faults dup=0.01,late=0.02,malformed=0.005 --seed 42
just sim --scenario scenarios/reconnect-storm.yaml
```
Seeded runs are reproducible. The simulator registers its own devices through the API and uses real credentials.

### Physical robot `[HW-TBD]`
```bash
just firmware-build            # arduino-cli compile (board FQBN set in firmware/board.env)
just firmware-flash PORT=/dev/ttyUSB0
just bridge --serial /dev/ttyUSB0 --baud 115200 --device-id <uuid> --mqtt-url mqtt://localhost:1883
```
Bench protocol first: wheels lifted or motors disconnected, motor power switch off, kill switch reachable. Verify obstacle stop, `stop`, and comms-loss stop before any floor test.

### Manual MQTT checks
```bash
mosquitto_sub -h localhost -u hub -P "$HUB_MQTT_PASSWORD" -t 'dh/v1/d/+/telemetry' -v
mosquitto_pub -h localhost -u d_<device_id> -P "$DEVICE_PASSWORD" \
  -t dh/v1/d/<device_id>/telemetry -f samples/telemetry-v1.json
```

### Load and benchmarks
```bash
just bench-ingest --duration 5m --rate 5000 --out benchmarks/results/
just bench-queries
```
Each run writes a JSON file recording hardware, OS, dataset size, event rate, config knobs, and p50/p95/p99, CPU, memory. Results without conditions are not published.

## 7. Ports at a glance

`3000` web (exists) · `3001` docs site (exists) · `3002` Langfuse · `3003` Grafana · `4317` OTLP · `5432` Postgres · `8000` existing API / agent plane · `8080` hub-api · `8123` ClickHouse · `1883/8883` MQTT · `9090` Prometheus · `9101` worker metrics

## 8. Troubleshooting

| Symptom | Check |
|---|---|
| Device cannot connect | Credential synced to broker? `just broker-sync`; check broker logs for auth failure |
| No telemetry in dashboard | `mosquitto_sub` sees messages? Worker `dead_letter_total` rising? Identity mismatch? |
| Telemetry in Postgres but not ClickHouse | Profile `analytics` running? Worker sink retries metric |
| Agent never starts | `just up ai`; `AGENT_SERVICE_URL`; HMAC secret matches both sides |
| `sqlx` offline errors | `just sqlx-prepare` and commit `.sqlx/` |
| Serial port busy | Close the Arduino IDE serial monitor; only the bridge owns the port |
| Robot runs after disconnect | Stop: this is a firmware bug. Power off and verify the comms-loss stop on the bench |

## 9. CI

CI runs: format, clippy, Rust tests with ephemeral services, migration check on an empty DB, Python lint/tests/evals (smoke subset), web lint/typecheck/tests, container builds, dependency scans, and a short Compose integration test (simulator → ingest → API). The full benchmark and full eval suite run on demand or nightly.

## 10. DeviceHub dashboard (implemented, T9)

> Sections 6 and 8 above describe the planned system (`just …`, ClickHouse, `hub-api`). This section documents what actually runs today.

Routes live in the existing Next.js app:

- `/devicehub` — fleet list with presence and the newest frame
- `/devicehub/[deviceId]` — readings, distance/line charts, live SSE feed, recent frames

Server-side environment (never prefix with `NEXT_PUBLIC_`):

| Variable | Example | Notes |
|---|---|---|
| `HUB_API_URL` | `http://localhost:8080` | Hub base URL; on Render it is the service's public URL |
| `HUB_API_TOKEN` | same value as the hub's `HUB_API_TOKEN` | Bearer token for `/v1/*` |
| `HUB_OPERATOR_TOKEN` | same value as the hub's `HUB_OPERATOR_TOKEN` | Server-only approver token for `/api/parking/actions/*/decision` and `/api/parking/incidents/*/resolve` |

The browser never talks to the hub directly. `EventSource` cannot send an
`Authorization` header, so `app/api/devicehub/*` proxies attach the token and
forward the hub's status and body unchanged. `Last-Event-ID` is forwarded, so a
reconnect replays the gap. Parking uses the same boundary through
`app/api/parking/*`; approval routes attach `HUB_OPERATOR_TOKEN` server-side.
Parking also proxies `/v1/parking/stream` at `/api/parking/stream`; the worker
dispatches `core.outbox` rows and the stream replays by outbox id.

```bash
# terminal 1 — hub (from the repo root; env from apps/hub/.env)
cargo run -p devicehub-hub --bin all

# terminal 2 — web
cd apps/web && pnpm dev
```

Open `http://localhost:3000/parking` for availability/booking and
`http://localhost:3000/parking/operator` for incidents and approvals. The
operator page needs `HUB_OPERATOR_TOKEN` in `apps/web/.env.local`.

Cold start: a Render free instance sleeps after ~15 minutes of no inbound HTTP.
The dashboard shows "Waking the device hub" for timeouts and offers a retry
rather than retrying silently, because a cold start can take a minute.

