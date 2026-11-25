# Product scope — Parking Operations & Intelligence Platform

| | |
|---|---|
| Status | Draft for review |
| Parent | [Parking README](README.md) |
| Replaces | Nothing. Extends [DeviceHub PRD](../PRD.md) and [PROJECT_SCOPE](../PROJECT_SCOPE.md) |
| Domain | Parking lots, slots, reservations, occupancy, incidents, investigation |

## 1. Problem

Parking operators run two systems that disagree:

1. **Bookings** say a slot is reserved.
2. **Sensors** say a slot is empty, occupied, or unknown.

The gap produces double bookings, blocked slots, no-shows, phantom occupancy and
sensor faults. Operators need one place that shows the disagreement, explains the
likely cause, and proposes a safe next step.

## 2. Goals

| ID | Goal | Check |
|---|---|---|
| G1 | Reserve a slot without double booking | Concurrent test: one winner, one conflict |
| G2 | Keep physical and logical state separate | Both states visible with timestamps |
| G3 | Detect incidents deterministically | Rules fire before any LLM call |
| G4 | Investigate with cited evidence | Report cites slot events, telemetry, docs |
| G5 | Require human approval for writes | No agent write without approval row |
| G6 | Stay honest about hardware | Every unverified claim marked `[HW-TBD]` |
| G7 | Remain operable under failure | Restart, replay, resume, no duplicates |

## 3. Personas

| Persona | Needs | V1 role |
|---|---|---|
| **Driver** | Find, hold, confirm, cancel a slot | `viewer` + own reservations |
| **Operator** | See lot state, resolve incidents, approve actions | `operator` |
| **Admin** | Lots, slots, devices, users, thresholds | `admin` |
| **Viewer** | Read-only dashboards | `viewer` |
| **Device** | Publish telemetry under its own identity | MQTT principal |
| **Agent** | Read evidence, request actions | scoped service principal |

## 4. V1 functional scope

### 4.1 Parking domain

- Create lot → zone → slot hierarchy.
- Map one occupancy sensor to one slot; map entrance sensor to lot.
- Slot kinds: `real` and `virtual` (simulated).
- Slot status: `active`, `blocked`, `maintenance`.
- Availability search by lot, zone and time window.

### 4.2 Reservations

- Temporary hold with expiry.
- Confirm, cancel, check-in, check-out.
- Expire stale holds; mark no-show after grace period.
- Booking history per slot and per user.
- No payments. No vehicle identity verification.

### 4.3 Occupancy

- Derive physical state from sensor transitions.
- Derive logical state from reservations and operator actions.
- Expose both; never merge them into one boolean.
- Reconciliation detects disagreement.

### 4.4 Incidents

- Create incidents from deterministic rules.
- Deduplicate active incidents per condition.
- Attach evidence: telemetry window, slot events, reservation, doc citation.
- Lifecycle and timeline.
- Operator can resolve or mark false positive.

### 4.5 Investigation

- One LangGraph investigator.
- Read-only MCP tools.
- RAG over manuals, SOPs and past incidents.
- Structured report with confidence and unknowns.
- Optional action request; human approval required.

## 5. Explicit non-goals (V1)

- Vehicle identification, ANPR, RFID, camera streams.
- Autonomous navigation or barrier/gate control.
- Payments, invoicing, billing, subscriptions.
- Public self-serve signup, SSO/SCIM.
- Mobile apps.
- Multi-region or Kubernetes.
- Multi-agent delegation before the evaluation gate.
- LLM control of slot state, thresholds, safety or approvals.
- ClickHouse before a measured PostgreSQL limit.

## 6. Hardware truth

| Component | Reality | Allowed claim |
|---|---|---|
| IR channels | 3 analog channels, raw 0–1023 | One channel per bench slot, placement `[HW-TBD]` |
| Ultrasonic | 1 HC-SR04 | Entrance presence only, not vehicle ID |
| Motors | Present on bench robot | Not used for parking V1 |
| Simulator | Software | Up to 200 slots target |
| Vehicle identity | None | No “wrong car” claim |

Any doc, UI or demo that implies full-lot sensing without hardware must say
**simulated**.

## 7. Success criteria

### Functional

- [ ] Two concurrent bookings for one slot produce one confirmation and one conflict.
- [ ] Slot physical and logical states are independently queryable.
- [ ] A sensor fault opens an incident with evidence.
- [ ] An investigation report cites at least one slot event and one doc chunk.
- [ ] A consequential action cannot execute without an approval row.
- [ ] A worker restart resumes an investigation without duplicate reports.

### Non-functional

- [ ] Ingest → slot state visible in ≤ 2 s (p95) on the bench device.
- [ ] Incident opens ≤ 5 s after the triggering event.
- [ ] Investigation report ≤ 60 s (p95) for the reference scenario.
- [ ] No duplicate booking under 50 concurrent attempts.
- [ ] No agent tool can write to `core.*` or `parking.*` directly.

## 8. Assumptions and risks

| Risk | Mitigation |
|---|---|
| One IR per slot is unproven | Bench test first; mark `[HW-TBD]` |
| Free-tier hub sleeps | Always-on from M4; document gaps before |
| 200 slots × 5 Hz overloads Neon | 1 Hz default; batch; benchmark before scale-up |
| Sensor noise causes flapping | Debounce + `SENSOR_FLAPPING` incident |
| Agent overclaims | Evidence IDs required; confidence + unknowns |
| Scope creep into payments | Non-goals enforced in review |

## 9. Definition of done

V1 is done when a driver can book a slot, a sensor can disagree with that booking,
an incident is opened and investigated with citations, and an operator can approve
one safe corrective action with a full audit trail.
