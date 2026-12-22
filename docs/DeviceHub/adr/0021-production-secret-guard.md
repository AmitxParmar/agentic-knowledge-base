# ADR-0021 — Fail-closed production secret guard

| | |
|---|---|
| Status | Accepted (P5) |
| Date | 2026-12-23 |
| Supersedes | — |
| Related | ADR-0019 (role-bearing demo tokens), ADR-0020 (rate limiting), `SECURITY.md`, [PRODUCTION_RUNBOOK](../parking/PRODUCTION_RUNBOOK.md) |

## Context

Local development uses knowingly fake credentials (`dev-hub-agent-token`,
`dev-hub-operator-token`, `*-change-me`) so the stack boots without a secret
store. P5 keeps ADR-0019 demo tokens until post-P5 user authentication. A
production deployment that accidentally inherits the local env file would
otherwise accept the published demo tokens.

P5.3 asks for a cheap fail-closed check at boot, not a secret manager. The hub
is the process that authenticates `/v1/*` and `/v1/parking/*` requests, so a
hub panic is enough to stop serving with fake credentials.

## Decision

When `APP_ENV=production`, the hub's `Settings::from_map` rejects any
`HUB_API_TOKEN`, `HUB_OPERATOR_TOKEN` or `HUB_ADMIN_TOKEN` that looks like a
documented demo value:

- starts with `dev-`
- ends with `-change-me` or `_change_me`

The error names the environment variable and deliberately does not echo the
token value. `APP_ENV` defaults to `development` when unset, preserving local
and test behaviour. Unset optional operator/admin tokens still mean fail
closed (ADR-0019), not an error.

There is no new dependency and no secret-manager integration. Deployment
values still come from the platform environment; the
[runbook](../parking/PRODUCTION_RUNBOOK.md) lists the source and rotation path
for each secret.

## Alternatives considered

- **Only document "do not use demo tokens in production"** — rejected: docs do
  not stop a copy-pasted `deploy/.env`.
- **Require `APP_ENV=production` for every boot** — rejected: local Compose and
  tests need the default development path.
- **Integrate a secrets manager now** — deferred: this slice needs the guard,
  not a provider-specific client. The runbook documents the deployment
  environment contract.
- **Reject demo database/MQTT credentials too** — deferred: the current task
  covers bearer tokens; database role passwords and broker credentials are
  rotated separately.

## Consequences

**Positive**

- A production hub with a local `.env` fails at startup with a clear error.
- Demo-token rejection is covered by a Rust unit test and does not depend on
  CI or deployment review.
- Error output never includes the rejected secret.

**Negative / risks**

- Tokens not matching the demo naming convention are accepted; this is a
  guardrail, not a strength check. Real deployments must still generate
  high-entropy secrets.
- The Python API and web container do not run this Rust check. The hub stops
  serving them, and their own production auth remains post-P5.

## Revisit when

- Real user sessions replace ADR-0019 demo tokens (P6), or a managed secret
  store becomes the deployment source of truth.
