# ADR-0019 — Role-bearing demo tokens for approvals

| | |
|---|---|
| Status | Accepted (M7) |
| Date | 2026-11-25 |
| Supersedes | — |
| Related | ADR-0005 (agent requests, Rust executes), `07-approval-and-actions.md`, `SECURITY.md` |

## Context

M7 requires that only a human role may approve an action, and that an agent can
never approve its own request. The hub currently has one demo bearer token
(`HUB_API_TOKEN`) and no users, sessions, roles, or tenants — `api/auth.rs` says
so explicitly: it is a portfolio-demo gate, not the `SECURITY.md` design.

Building real users and sessions now would be a large auth project in front of
the phase that actually needed the gate, and it would duplicate the M10 work.

## Decision

The **presented token decides the role**:

| Env var | Role | May do |
|---|---|---|
| `HUB_API_TOKEN` | `agent` | Read `/v1/*`, create action requests |
| `HUB_OPERATOR_TOKEN` (optional) | `operator` | Everything above, plus approve/reject |
| `HUB_ADMIN_TOKEN` (optional) | `admin` | Everything above, plus approve/reject |

Consequences of that choice:

1. **Fail closed.** If `HUB_OPERATOR_TOKEN` and `HUB_ADMIN_TOKEN` are unset, no
   request can be approved. That is intended: an unconfigured deployment cannot
   change parking state, it does not fall back to auto-approval.
2. **Roles are not identities.** `core.action_approval.approver_id` records the
   role plus, where the caller supplied it, the `X-Agent-Run-Id` header. There is
   no user id until M10. A real `SECURITY.md` deployment replaces this file, not
   the tables: `approver_id` is already text for exactly that reason.
3. **The check is duplicated on purpose.** `Role::can_approve()` gates the route,
   and `actions::decide` re-checks the role string before opening a transaction.
   The table `CHECK` constraint on `approver_role` is the third backstop.
4. **`X-Agent-Run-Id` is metadata, never authorization.** It only names the actor
   in audit rows.

## Alternatives considered

- **Header-supplied role** (`X-Role: operator`) — rejected: a secret you can
  assert with a header is not a secret, and any client could approve anything.
- **Full user table + sessions now** — rejected for M7: it is M10's scope, and
  the approval gate does not need identities to be correct.
- **Auto-approve low-risk actions without any token** — rejected: `07` §2 allows
  it only for actions that cannot change slot or reservation state, and V1 has no
  external effect system, so there is nothing to auto-approve *to* yet.

## What this does not cover (carried forward)

- No tenancy: the hub is single-tenant, so "tenant matches" is enforced by the
  target row, not by a caller claim.
- No rotation, no per-token expiry, no revocation list.
- No two-person approval (`07` §12 open question); one decision row per action is
  currently the whole rule.

These are acceptable only because the hub is not exposed beyond a demo. Replacing
this ADR is a prerequisite for any deployment that faces the internet.
