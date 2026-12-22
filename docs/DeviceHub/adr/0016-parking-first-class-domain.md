# ADR-0016: Parking is a first-class product domain
Status: Accepted · Date: 2026-11-23

## Context

DeviceHub began as a telemetry and device-management platform demonstrated with one
bench robot. The next product goal is a parking reservation and operations platform
with real concurrency, occupancy reconciliation and agentic investigation.

Treating parking as a demo module inside the robot scope would force two bad choices:
duplicate device/telemetry models, or hide a real product behind a toy UI.

## Decision

Parking is a first-class domain inside DeviceHub, built on the existing device plane.

- New product name: **Parking Operations & Intelligence Platform (POIP)**.
- Reuse `core.*` for tenants, users, devices, telemetry, incidents, audit and outbox.
- Add `parking.*` for lot, zone, slot, mapping, calibration, reservation, state and events.
- Extend `core.incident` with a subject; add `core.action_request` and
  `core.action_approval` for non-device actions.
- Keep one investigator agent; multi-agent remains gated by evaluation (ADR-0011).
- V1 boundary: three bench slots mapped to three IR channels, 200 simulated slots, no vehicle identity,
  no payments, no ANPR/RFID/cameras, no barrier control.

The Knowledge Base remains independently demonstrable and is not renamed or
refactored by this decision.

## Alternatives considered

- **Keep parking as a demo module.** Rejected: no real booking lifecycle, no
  concurrency, no meaningful incident domain.
- **Separate repository and product.** Rejected for V1: duplicate infrastructure,
  split docs, slower learning; the deployable units stay few (ADR-0001).
- **Parking-only rewrite.** Rejected: loses the working telemetry plane and
  violates the preservation rule.

## Consequences

Positive:

- Real reservation conflicts, occupancy reconciliation and evidence-based investigation.
- One data model for devices and parking.
- Clear portfolio narrative: telemetry → operations → intelligence.

Negative / risks:

- Larger scope; requires disciplined milestones (`M0–M10`).
- `core.incident` must be extended without breaking device incidents.
- Hardware claims must stay honest: three IR channels are not a full parking lot.
- More tables and policies mean more migration and RLS work.

Mitigations:

- Milestone gates and explicit non-goals.
- Simulator-first acceptance for scale.
- `[HW-TBD]` markers and a hardware inventory update.

## Revisit when

- Parking needs its own deployment, team or compliance boundary.
- A measured PostgreSQL limit justifies ClickHouse (ADR-0004).
- Hardware expands beyond three IR channels.
