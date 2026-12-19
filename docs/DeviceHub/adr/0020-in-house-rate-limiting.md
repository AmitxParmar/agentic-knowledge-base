# ADR-0020 — In-house token-bucket rate limiting

| | |
|---|---|
| Status | Accepted (P5) |
| Date | 2026-12-12 |
| Supersedes | — |
| Related | ADR-0014 (single-process deploy), ADR-0019 (role-bearing tokens), `SECURITY.md` |

## Context

M10/P5 lists rate limits before the hub can be exposed beyond a demo. The API is
one Axum process (ADR-0014) with a small set of bearer tokens (ADR-0019). There
is no Redis in the runtime path and no per-IP extraction wired into the router.

A new dependency (`tower-governor` or similar) would require its own ADR and
would still need a per-token key, because the meaningful budget is per caller,
not per socket.

## Decision

Ship a small token-bucket limiter in `apps/hub/src/rate_limit.rs` and apply it
in the existing bearer-token middleware, after the token is authenticated.

- One bucket per presented token, keyed by an FNV-1a hash; tokens are not stored.
- `RATE_LIMIT_RPS` (default 50) refills the bucket, `RATE_LIMIT_BURST`
  (default 100) caps it.
- `RATE_LIMIT_RPS=0` disables limiting for benchmarks and tests.
- A denied request returns `429` with `Retry-After` and `{"error":"rate_limited"}`.
- Buckets idle for 10 minutes are pruned once the map crosses 1024 entries, so
  memory is bounded without a background task.
- The limiter lives in `AppState`, so the `api` and `all` binaries get it
  without new wiring.

## Alternatives considered

- **Add `tower-governor`** — rejected for P5: a new dependency for ~100 lines of
  code, and its default key extractors assume per-IP, which this deployment does
  not have behind the reverse proxy.
- **Redis/Upstash counters** — rejected: adds a network dependency and a failure
  mode for a single-process demo; not justified until there is more than one
  instance.
- **Per-role buckets only** — rejected: all agents sharing one budget would let
  one noisy run starve the others. Per-token isolates callers at the same cost.

## Consequences

**Positive**

- No dependency, no schema change, no background task.
- Bounded memory and a deterministic, unit-tested refill algorithm.
- Unauthenticated traffic never touches the bucket map.

**Negative / risks**

- Limits are per process. Multiple instances would each allow the full rate;
  a shared store is required before horizontal scaling.
- A token shared by several clients shares one budget (intended, but callers must
  know it).
- SSE reconnects count as requests; a reconnect loop can exhaust a bucket.
  Increasing `RATE_LIMIT_BURST` or using a dedicated stream token is the knob.
- The mutex is global for the process. At the current request volume this is
  cheaper than sharding; revisit if profiling shows contention.

## Revisit when

- The hub runs more than one instance.
- A load test shows the limiter mutex as a bottleneck.
- Per-IP limits are required (needs `ConnectInfo` and a trusted proxy config).
