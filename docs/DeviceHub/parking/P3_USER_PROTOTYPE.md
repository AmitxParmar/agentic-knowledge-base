# P3 — User prototype (UI)

| | |
|---|---|
| Status | UI implemented; outbox dispatcher/domain SSE follow-up pending |
| Parent | [Parking README](README.md) |
| Preceded by | [P1 reservation core](P1_RESERVATION_PROTOTYPE.md), [P2 event contract](P2_RESERVATION_EVENT_CONTRACT.md) |
| Next | [P4 system design closure](MASTER_PLAN.md#9-prototype-completion-track-inserted-before-m10-hardening) |
| Rule | Next.js owns presentation · Rust owns booking, state and approval truth |

## 1. Scope delivered

P3 turns the P1/P2 APIs into a usable prototype without changing the existing
Agentic Knowledge Base or the DeviceHub dashboard.

| Flow | Route | What the user can do |
|---|---|---|
| Availability | `/parking` | Pick a lot and window; see bookable, physical and logical state side by side |
| Booking | `/parking` | Select a slot, provide an optional plate, create a 10-minute hold |
| Reservation status | `/parking/reservations/{id}` | See hold expiry and run only the legal next transition |
| Operator view | `/parking/operator` | Read incidents, resolve them, and approve or reject pending actions |

The site header now includes **Parking**. Existing DeviceHub routes and the
Knowledge Base routes are unchanged.

## 2. Decisions

| ID | Decision | Reason |
|---|---|---|
| **P3-D1** | Keep parking in its own feature module: `features/parking`, `app/parking`, `app/api/parking` | Mirrors the existing `features/devicehub` layout without coupling parking presentation to fleet telemetry |
| **P3-D2** | Browser never calls `apps/hub` directly; every request uses a same-origin proxy | Reuses the existing server-only bearer-token boundary and keeps `HUB_API_TOKEN`/`HUB_OPERATOR_TOKEN` out of the bundle |
| **P3-D3** | Operator decisions use a separate server-only `HUB_OPERATOR_TOKEN` | Approvals need an operator role; an agent token must not be able to approve |
| **P3-D4** | Reservation actions are limited to the status page's legal transitions | The hub still validates every transition; the UI is not the authority |
| **P3-D5** | The operator UI cannot create actions | Agent proposals arrive through the existing action API; the operator only decides |
| **P3-D6** | Prototype freshness uses TanStack Query polling | The domain SSE/outbox dispatcher is a P3 follow-up and does not block the HTTP flows |
| **P3-D7** | No user authentication or tenant selector in P3 | P1 deliberately kept `user_id` optional; auth and RLS remain P4/P5 work |
| **P3-D8** | No new database migration in P3 | P3 reads and writes only the P1/P2 schema |

## 3. Web structure

```text
apps/web/
  app/parking/
    page.tsx                         availability + booking
    operator/page.tsx                incidents + approvals
    reservations/[id]/page.tsx       reservation status
  app/api/parking/
    lots/route.ts
    availability/route.ts
    lots/[id]/states/route.ts
    reservations/route.ts            GET list, POST hold
    reservations/[id]/route.ts
    reservations/[id]/[action]/route.ts
    incidents/route.ts
    incidents/[id]/resolve/route.ts
    actions/route.ts
    actions/[id]/decision/route.ts
  features/parking/
    api/                             client, query keys, queries, mutations
    components/                      board, booking, status, incident, approval UI
    hooks/use-booking-window.ts      validated booking-window view model
    utils/                           time and status presentation
    types.ts
```

`apps/web/lib/devicehub.ts` now supports an optional operator role on proxy
requests. The token is attached server-side; only the resulting status and body
reach the browser.

## 4. Environment

Add to `apps/web/.env.local`:

```bash
HUB_API_URL=http://localhost:8080
HUB_API_TOKEN=dev-hub-agent-token
HUB_OPERATOR_TOKEN=dev-hub-operator-token
```

`HUB_OPERATOR_TOKEN` must match the hub's operator token. If it is unset, read
views still work and approval/resolution mutations fail closed with a clear
"operator token not configured" message.

## 5. Behaviour and limits

- A hold can be created only for an available slot and a valid future window.
- The status page polls, so an expired hold and later worker transition appear
  without a reload.
- Confirm, cancel, check-in and check-out are offered only for statuses where
  the hub accepts them.
- Incident resolution and action decisions go through the operator token.
- Approving an action runs the existing M7 hub path; this UI does not add a new
  executor.
- The action queue is intentionally empty until an investigator/action request
  exists. The UI does not fabricate one.
- Domain event SSE and the `core.outbox` dispatcher are **not** wired in this
  slice. Rows remain pending by design; P2 records the claim/lease/retry
  contract.

## 6. Verification performed

| Check | Command | Result |
|---|---|---|
| Types | `mise exec node@26.7.0 -- pnpm --filter web check-types` | Pass |
| Lint | `mise exec node@26.7.0 -- pnpm --filter web lint` | Pass, zero warnings |
| Production build | `mise exec node@26.7.0 -- pnpm --filter web build` | Pass; all parking pages and API routes emitted |
| Rust baseline | Existing P1/P2 gates | Unchanged from P2; no Rust source edited in P3 |

Not performed in this slice: live browser click-through against a running hub,
screen-reader audit, and visual regression snapshots. The build confirms route
compilation only.

## 7. Preservation statement

P3 is additive. No existing Knowledge Base route, DeviceHub route, P1/P2 Rust
behaviour, migration or document was removed or rewritten. M10 hardening
remains paused until P4 and P5 are reviewed.
