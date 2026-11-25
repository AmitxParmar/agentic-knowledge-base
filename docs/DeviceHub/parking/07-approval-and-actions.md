# Approval and controlled actions — parking

| | |
|---|---|
| Status | Draft for review |
| Parent | [Parking README](README.md) |
| Decisions | [ADR-0005](../adr/0005-deterministic-safety-llm-requests-only.md) |
| Rule | The agent requests. Rust validates. A human approves. Rust executes |

## 1. Principle

The LLM never writes parking state. It produces a **proposal**:

```text
agent → action request → policy gate → human decision → executor → audit → verify
```

Every arrow is server-side. No tool call can skip a step.

## 2. Action catalog

| Type | Target | Effect | Risk |
|---|---|---|---|
| `BLOCK_SLOT` | slot | Remove slot from sale | consequential |
| `UNBLOCK_SLOT` | slot | Return slot to sale | consequential |
| `ADJUST_RESERVATION` | reservation | Move or cancel a booking | consequential |
| `CREATE_MAINTENANCE_TICKET` | slot/device | External ticket | low |
| `NOTIFY_OPERATOR` | lot/incident | Message only | low |
| `REQUEST_SENSOR_CHECK` | device | Dispatch inspection | low |

Rules:

- `consequential` requires a human decision.
- `low` may auto-approve **only** when it cannot change slot or reservation state.
- No action type accepts raw SQL, URLs, MQTT topics or device credentials.
- Parameters are typed and ranged.

## 3. Request lifecycle

```text
pending_approval
  ├── approved → executing → completed → verified
  │                        └→ failed
  ├── rejected
  ├── expired
  └── cancelled
```

| State | Meaning |
|---|---|
| `pending_approval` | Waiting for an operator |
| `approved` | Decision recorded; not yet executed |
| `executing` | Claimed by one executor |
| `completed` | Applied; verification pending or done |
| `failed` | Apply failed; no partial state |
| `rejected` | Human said no |
| `expired` | `expires_at` passed |
| `cancelled` | Requester or operator withdrew |

## 4. Policy gate

Runs before a row is created and again before execution.

Checks:

1. Principal is an agent with the right scope.
2. Tenant matches the incident and target.
3. Action type is in the catalog.
4. Parameters pass the schema and ranges.
5. Target exists and is in a valid state.
6. Risk tier matches the action type.
7. `expires_at` is in the future.
8. Idempotency key is new or matches an existing request.

Any failure returns a typed error. No row is created.

## 5. Approval

| Role | Can approve |
|---|---|
| `operator` | Consequential actions for their tenant |
| `admin` | All actions for their tenant |
| `viewer` | Nothing |
| `agent` | Nothing |

The decision row records:

- action ID
- decision
- approver user ID
- timestamp
- optional note
- evidence snapshot hash

An approver cannot approve their own request if the request was user-created and
the policy marks it as conflicting. Agents never approve.

## 6. Execution

The executor:

1. Claims one row with `for update skip locked`.
2. Re-reads the action and target state.
3. Re-runs the policy gate.
4. Applies the change in one transaction.
5. Writes `core.audit_log`.
6. Emits `parking.action.decided` / outcome event.
7. Verifies the expected post-condition.
8. Marks `completed` or `failed`.

If the process dies after step 4 but before step 8, the idempotency key and audit
row let the retry detect the applied change instead of applying it twice.

## 7. Idempotency and expiry

| Guard | Rule |
|---|---|
| Idempotency | `unique (tenant_id, idempotency_key)` |
| Expiry | Default 15 min; max 60 min |
| Claim | Row lock + lease, not a boolean flag |
| Retry | Same key; no duplicate effect |
| Duplicate request | Returns the existing action, not a new one |

## 8. Verification

| Action | Post-condition |
|---|---|
| `BLOCK_SLOT` | `slot.lifecycle = blocked` and logical state not `AVAILABLE` |
| `UNBLOCK_SLOT` | `slot.lifecycle = active` and state recomputed |
| `ADJUST_RESERVATION` | Old reservation terminal; new reservation valid |
| `CREATE_MAINTENANCE_TICKET` | External ticket ID stored |
| `NOTIFY_OPERATOR` | Delivery record stored |

A failed verification marks the action `failed` and reopens the incident.

## 9. API

| Endpoint | Caller | Purpose |
|---|---|---|
| `POST /v1/agent/actions` | agent | Create a request |
| `GET /v1/actions/{id}` | agent, operator | Read status |
| `POST /v1/actions/{id}/decision` | operator, admin | Approve or reject |
| `POST /v1/actions/{id}/cancel` | requester, operator | Cancel |
| `GET /v1/actions` | operator | Queue and history |

The agent never calls a decision or execution endpoint.

## 10. Audit

Every step writes to `core.audit_log`:

```json
{
  "actor_kind": "agent",
  "actor_id": "run_...",
  "action": "action.requested",
  "target_type": "slot",
  "target_id": "slot_...",
  "detail": { "action_id": "...", "risk": "consequential" },
  "request_id": "..."
}
```

Approval, rejection, execution, verification and failure are separate rows.

## 11. Failure modes

| Failure | Behaviour |
|---|---|
| Approver unavailable | Request expires; incident stays open |
| Agent crashes | Request persists; approval can still happen |
| Executor crashes | Lease expires; another worker retries idempotently |
| Target changed after approval | Re-validation fails; action returns `failed` |
| Duplicate request | Existing action returned |
| Policy changed mid-flight | Re-validation uses current policy |

## 12. Open questions

- Should `BLOCK_SLOT` be auto-approved when it is risk-reducing for a confirmed fault?
- Do we need two-person approval for `ADJUST_RESERVATION`?
- How long is the approval window before an incident must be re-investigated?
