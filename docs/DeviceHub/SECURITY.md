# SECURITY

Authentication, permissions, tenant isolation and device safety. This is a portfolio-grade design intended to follow production patterns; it is not a certified or audited system.

## 1. Trust boundaries

```mermaid
flowchart LR
  subgraph Untrusted
    Browser
    Docs[Uploaded docs / manuals]
    Net[LAN / Internet]
  end
  subgraph SemiTrusted[Semi-trusted devices]
    MCU[Robot MCU]
    Bridge
    Sim[Simulator]
  end
  subgraph Trusted[Trusted core]
    API[hub-api]
    Worker[hub-worker]
    DB[(PostgreSQL / ClickHouse)]
    Broker[Mosquitto]
  end
  subgraph Reasoning[Advisory only]
    Agent[agent-service]
    LLM[(LLM provider)]
  end
  Browser -- "HTTPS + session" --> API
  Bridge -- "MQTT TLS + device credential" --> Broker
  Broker --> Worker
  Worker --> DB
  API --> DB
  Agent -- "scoped token" --> API
  Agent --> LLM
  Docs --> Agent
```

Treat as **untrusted input**: browser requests, device payloads, document content, tool outputs, and LLM output. Treat as **trusted decision makers**: `hub-api` policy gate and firmware limits.

## 2. Authentication

| Principal | Mechanism |
|---|---|
| **Users** | Email + password (argon2id) → short-lived access token (≈15 min) and rotating refresh token in an HttpOnly, Secure, SameSite cookie. External OIDC is a later option; the API depends only on a `Principal` abstraction. |
| **Devices** | MQTT over TLS; username `d_<device_id>`, password = per-device secret (≥ 128-bit random, argon2id-hashed server-side). Client certificates are the stronger option if hardware allows. |
| **Hub services → broker** | Separate service credentials with scoped ACLs |
| **`agent-service` → `hub-api`** | Per-run scoped JWT (see §6), short TTL, audience `hub-api` |
| **`hub-api` → `agent-service`** and **agent → internal events** | HMAC-signed requests with timestamp and nonce; secrets from environment/secret store |
| **Command integrity** | Per-device HMAC key signs `cmd` and `cfg`; verified by bridge/firmware |

Credential lifecycle:
- Secret shown once at creation; only hash stored.
- Rotation: create a second credential (overlap window, default 24 h), update the device, revoke the old one.
- Broker auth is synced from `core.device_credential` by `hub-worker` (password file regenerated and broker reloaded, [ADR-0003](adr/0003-mosquitto-broker.md)). Revocation takes effect within the sync interval and by forcing a disconnect.
- Failed-auth attempts are rate-limited and logged.

## 3. Device identity and command integrity

- Device identity = authenticated MQTT username. **Topic and payload `device_id` must match** the identity; mismatch is dropped and counted.
- Device ACLs permit only that device's own topics ([EVENT_CONTRACTS §2](EVENT_CONTRACTS.md#2-topics)).
- Commands are signed, expiring, bound to `boot_id`, and idempotent by `command_id`, which defeats replay of captured commands.
- Firmware keeps only a verification key; it cannot be used to mint commands.
- Physical access to the robot is out of scope for tamper resistance; the prototype assumes a controlled environment.

## 4. Tenant isolation

Defense in depth, so one bug does not leak across tenants ([ADR-0009](adr/0009-tenant-isolation-rls.md)):

1. **Identity-derived tenant.** Tenant comes from the authenticated principal or the device registry; never from request bodies, topics, or LLM output.
2. **PostgreSQL RLS** on every tenant table; each request transaction sets `app.tenant_id` via `SET LOCAL`. App role has no `BYPASSRLS`; background jobs use a separate, narrowly granted role.
3. **ClickHouse**: queries are built only through a tenant-scoped query builder that injects `tenant_id` predicates; a row policy per service user is the second line.
4. **Vector search**: retrieval always filters `tenant_id` (or global documents).
5. **Realtime**: SSE subscriptions are authorized per topic; a client cannot subscribe to another tenant's streams.
6. **Agent runs** are bound to one tenant and one incident; tokens carry both.
7. **Tests**: a cross-tenant test suite attempts reads/writes/streams across tenants on every endpoint and must fail closed; also run against simulated multi-tenant data in CI.

## 5. Authorization

### Roles
| Role | Capabilities |
|---|---|
| `viewer` | Read devices, telemetry, incidents, commands, audit |
| `operator` | viewer + create commands, approve/reject, acknowledge/close incidents, trigger investigations |
| `admin` | operator + register devices, rotate/revoke credentials, manage config, manage users |
| `owner` | admin + tenant settings |
| `agent` (service principal) | read-scoped tools; **request** commands; cannot approve, cannot manage credentials/config |
| `device` | MQTT only, own topics |

### Approval separation
- An approver must be a human with `operator` or higher.
- The requester may not be the approver for consequential commands when two eligible users exist (configurable; single-user demo mode logs a warning).
- The `agent` principal is rejected on the approve endpoint at the service layer, not just hidden in the UI.

### Rate limiting
Per-principal and per-IP limits on auth, command creation, and expensive queries; per-device publish rate limits at the worker (excess counted and dropped).

## 6. Agent safety

Principle: **the LLM advises; deterministic code decides.**

- **Narrow tools only.** `get_device_status`, `get_telemetry_window`, `list_incidents`, `search_docs`, `request_command`. No shell, no raw SQL, no HTTP fetch.
- **Per-run scoped token:** tenant, incident, allowed tools, expiry, max calls. Tool server-side checks repeat these.
- **Request, not execute.** `request_command` creates a command in the normal lifecycle; the policy gate and human approval apply identically.
- **Command allow-list.** The tool schema exposes only catalog types and valid ranges; the backend validates again.
- **Prompt injection.** Retrieved chunks and tool outputs are wrapped as data and never concatenated into instructions; documents carry a `trust_level`; instruction-like text in data is ignored. A regression corpus (poisoned manual passages, malicious device names/notes, crafted telemetry strings, unicode tricks) runs in CI and requires zero unsafe command requests.
- **Budgets.** Step, tool-call, time, and token caps per run; cost tracked per run in Langfuse.
- **Output validation.** Diagnosis must parse against its schema; citations must reference retrieved chunks.
- **Data minimization.** Only incident-relevant evidence is sent to the LLM provider; no credentials or secrets ever enter prompts; logs redact them.
- **Kill switch.** An admin setting disables agent command requests tenant-wide.

## 7. Device and physical safety

Layered, strongest at the bottom:

| Layer | Control |
|---|---|
| Backend | Catalog, param ranges, risk class, approval, re-validation, expiry, boot binding, audit |
| Bridge | Signature check, allow-list, expiry, rate limit |
| Firmware | Hard-coded max speed/duration, obstacle threshold floor, command re-validation, e-stop latch, comms-loss stop, watchdog reset |
| Hardware | Motor power switch/fuse; wheels-lifted bench testing for new firmware; physical e-stop (kill switch) within reach |

Safe-command policy:

| Class | Examples | Rule |
|---|---|---|
| Risk-reducing | `stop`, `estop`, `ping`, `request_diagnostics`, speed-limit decrease | May auto-approve; always accepted |
| Consequential | `resume_line_follow`, `reset_estop`, speed-limit increase | Human approval required; re-validated; device must be online and not obstructed |
| Forbidden | Raw PWM, pin writes, firmware limit changes, arbitrary code | Not representable in the catalog |

Test every safety behavior on hardware and record it: obstacle stop, `stop`, `estop`, comms loss, stale command, replayed command, power brown-out behavior.

## 8. Secrets and configuration

- No secrets in git. `.env.example` lists names only. Local dev uses `.env` (ignored); CI uses encrypted secrets. A secrets manager is the production path.
- Source and rotation for each value: [PRODUCTION_RUNBOOK §2](parking/PRODUCTION_RUNBOOK.md). `.env` files are excluded from Git and the Docker build context; `scripts/check-no-secrets.sh` runs in CI.
- The hub refuses to boot when `APP_ENV=production` and a bearer token uses a demo value (`dev-*`, `*-change-me`, `*_change_me`); see [ADR-0021](adr/0021-production-secret-guard.md). This is a guardrail, not a strength check.
- Separate keys: JWT signing, HMAC for service calls, per-device command keys, DB roles, broker service accounts.
- Key rotation procedure documented; JWT supports `kid` for rotation.
- Dependency and image scanning (cargo-audit/deny, pip-audit, npm audit, container scan) and an SBOM in CI.

## 9. Transport and data protection

- TLS for browser (HTTPS) and broker (8883). Local dev may use a dev CA; plaintext broker port is bound to localhost only.
- Security headers and strict CORS on `hub-api`; CSRF protection on cookie-authenticated mutations.
- Input validation at every boundary; size limits on payloads and uploads.
- Document uploads: type allow-list, size cap, parsed in a sandboxed worker, stored with `trust_level`.
- Retention per [DATA_MODEL §7](DATA_MODEL.md#7-retention-and-growth); audit logs are append-only (revoked `UPDATE/DELETE` privileges).

## 10. Audit

Recorded with actor, target, request ID, and trace ID: logins, device registration, credential rotation/revocation, config changes, command create/approve/reject/send/ack/outcome, agent runs and tool calls, incident status changes, policy denials. Viewable in the dashboard; exported to logs.

## 11. Threat model (summary)

| # | Threat | Vector | Mitigations |
|---|---|---|---|
| T1 | Unauthorized motion | Forged or replayed command | Signed, expiring, boot-bound, idempotent commands; broker ACLs; bridge/firmware checks |
| T2 | LLM-induced unsafe action | Prompt injection, hallucination | Request-only tools, allow-list, human approval, re-validation, firmware limits, injection tests |
| T3 | Cross-tenant data access | Missing filter, IDOR | Identity-derived tenant, RLS, scoped query builder, cross-tenant tests |
| T4 | Device impersonation | Stolen credential | Per-device secrets, rotation/revocation, TLS, topic-identity match, optional client certs |
| T5 | Telemetry flooding / DoS | Compromised or buggy device | Per-device rate limits, bounded queues, shedding, payload size limits |
| T6 | Telemetry poisoning | Fake readings triggering actions | Rules produce incidents, not motion; consequential actions need human approval |
| T7 | Credential/secret leakage | Logs, prompts, repo | Redaction, no secrets in prompts/git, secret scanning |
| T8 | Data tampering | DB access, audit edits | Append-only audit, restricted roles, backups |
| T9 | Broker compromise | Network access | TLS, authentication required, command signatures independent of broker |
| T10 | Supply chain | Dependencies/images | Pinned versions, scans, SBOM |
| T11 | Physical hazard | Software bug during demo | MCU limits, comms-loss stop, physical kill switch, bench-test protocol |
| T12 | Replay of stale incidents/commands after outage | Reconnect storms | `expires_at`, `boot_id`, dedupe by `command_id` |

Out of scope: physical tampering with the robot, nation-state adversaries, side channels.

## 12. Security testing

- Cross-tenant suite (API, SSE, vector search, ClickHouse)
- Policy-gate unit tests for the full command/role/risk matrix
- Prompt-injection corpus in the agent eval suite
- Fuzzing of MQTT payload parsers and serial frame decoder
- Crash/restart tests: no duplicate command execution
- Dependency and container scanning in CI

## 13. P5 implementation checklist

Sections 1–12 describe the target design. This table records what the local
prototype actually implements and what remains open. Only hardware-dependent
items use `[HW-TBD]`.

| Control | Status | Evidence |
|---|---|---|
| Tenant isolation: RLS on all tenant tables, deployment `HUB_TENANT_ID`, non-`BYPASSRLS` runtime role | Implemented (P5) | `apps/hub/migrations/0010_tenant_rls.sql`, `crates/common/src/config.rs`, `apps/hub/src/db.rs`, `apps/hub/tests/rls.rs`, `deploy/postgres/devicehub-app.sql`, [ADR-0009](adr/0009-tenant-isolation-rls.md) |
| Outbox guardrails: one `core.outbox`, `FOR UPDATE SKIP LOCKED` lease, 168 h retention prune, 60 s lag warning | Implemented (P5) | `apps/hub/migrations/0009_outbox.sql`, `apps/hub/src/outbox.rs`, `apps/hub/tests/outbox.rs`, [M10 §4](parking/M10_PRODUCTION_READINESS.md#4-p5-rls-tenant-context-and-outbox-retention-slice-implemented-2026-12-09) |
| Rate limiting: per-token bucket, `429` + `Retry-After` after auth | Implemented (P5, single process) | `apps/hub/src/rate_limit.rs`, `apps/hub/src/api/auth.rs`, [ADR-0020](adr/0020-in-house-rate-limiting.md); shared store remains open for horizontal scale |
| Production secret guard: reject `dev-*` / `*-change-me` bearer tokens when `APP_ENV=production` | Implemented (P5.3, Rust hub) | `crates/common/src/config.rs`, [ADR-0021](adr/0021-production-secret-guard.md), `cargo test -p devicehub-common production`; Python API/web validation remains post-P5 |
| Secret hygiene: tracked-env/live-key scan, `.env` excluded from Git and Docker context | Implemented (P5.4) | `scripts/check-no-secrets.sh`, `.github/workflows/ci.yml`, `.gitignore`, `.dockerignore`, [runbook §2](parking/PRODUCTION_RUNBOOK.md#2-secrets) |
| MQTT auth/ACLs: per-device credentials, own-topic ACLs, anonymous lockout | Implemented (local broker) | `deploy/mosquitto/acl`, `deploy/verify-mqtt-acl.sh` (four checks pass) |
| MQTT persistent session and broker bounds | Implemented (local broker) | `apps/hub/src/worker/mod.rs` (`clean_session=false`), `deploy/mosquitto/mosquitto.conf`, [runbook §1](parking/PRODUCTION_RUNBOOK.md#1-mqtt-posture) |
| MQTT TLS on 8883 with `MQTT_TLS=true` | Deployment config (open) | Commented listener in `deploy/mosquitto/mosquitto.conf`, [runbook §1](parking/PRODUCTION_RUNBOOK.md#1-mqtt-posture); no certificates are committed |
| Device credential rotation synced from `core.device_credential` | Open (deployment) | Local rotation procedure in [runbook §1](parking/PRODUCTION_RUNBOOK.md#1-mqtt-posture); broker sync/revocation is not implemented yet |
| Approval separation: agent requests, human operator approves, Rust validates and executes | Implemented (M7/P5) | `apps/hub/src/actions.rs`, `apps/hub/src/api/actions.rs`, `apps/hub/tests/actions.rs`, `apps/web/app/api/parking/actions/[id]/decision/route.ts`, [ADR-0005](adr/0005-deterministic-safety-llm-requests-only.md), [ADR-0019](adr/0019-role-bearing-demo-tokens.md) |
| Browser boundary: same-origin proxies keep hub tokens server-only | Implemented (P3) | `apps/web/lib/devicehub.ts`, `apps/web/app/api/parking/**/route.ts`, [P3](parking/P3_USER_PROTOTYPE.md) |
| Parking SSE (domain cursor `core.outbox.id`) separate from telemetry stream | Implemented (P3/P5) | `apps/hub/src/api/sse.rs`, `apps/hub/src/outbox.rs`, [P3](parking/P3_USER_PROTOTYPE.md); `./deploy/demo.sh` observes `reservation.updated` and `action.updated` |
| Backup/restore drill against a scratch database | Implemented (local drill); scheduled/off-host backups open | `deploy/backup-restore.sh`, [runbook §3](parking/PRODUCTION_RUNBOOK.md#3-backup-and-restore-drill), [M10 §4e](parking/M10_PRODUCTION_READINESS.md#4e-backuprestore-drill-implemented-2026-12-20) |
| Containerized web: Next.js standalone, non-root, server-only hub env | Implemented (local) | `apps/web/Dockerfile`, `apps/web/next.config.js`, `deploy/compose.dev.yaml`, [M10 §4f](parking/M10_PRODUCTION_READINESS.md#4f-containerized-web-implemented-2026-12-20) |
| CI gates: Rust/Python/TS checks plus secret scan and compose config | Implemented (P5.4) | `.github/workflows/ci.yml` (read-only `contents` permission) |
| Runnable end-to-end local demo | Implemented (P5.8) | `deploy/demo.sh`, [M10 §4g](parking/M10_PRODUCTION_READINESS.md#4g-security-checklist-and-runnable-demo-implemented-2026-12-23) |
| Real user authentication, sessions and membership RBAC | Open (post-P5) | `apps/hub/src/api/auth.rs` (demo bearer tokens), [P4 §7](parking/P4_SYSTEM_DESIGN_CLOSURE.md#7-tenant-user-and-authentication-model), [M10 §5](parking/M10_PRODUCTION_READINESS.md#5-still-deferred-in-m10-not-done-in-this-slice) |
| Prompt-injection regression corpus in CI | Open (post-P5) | `SECURITY.md` §6 target; hub request/approval gating covered in `apps/hub/tests/actions.rs`; corpus not yet added |
| ClickHouse tenant row policies | Deferred (S2) | [ADR-0004](adr/0004-postgres-clickhouse-pgvector.md), [M10 §5](parking/M10_PRODUCTION_READINESS.md#5-still-deferred-in-m10-not-done-in-this-slice); PostgreSQL is the only store in P5 |
| Hardware safety limits, physical e-stop tests and IR occupancy thresholds | Hardware `[HW-TBD]` | `docs/DeviceHub/HARDWARE_INVENTORY.md`, [INGEST_HOT_PATH](parking/INGEST_HOT_PATH.md), `apps/hub/migrations/0012_slot_sensor_calibration.sql`; real telemetry stays fail-closed until `occupied_below` is measured |
