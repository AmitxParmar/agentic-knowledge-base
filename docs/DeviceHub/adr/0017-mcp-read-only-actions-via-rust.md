# ADR-0017: Read-only MCP; actions go through Rust and human approval
Status: Accepted · Date: 2026-11-23

## Context

MCP makes tools discoverable and easy for a model to call. It also makes a
write-capable tool one prompt injection away from an unsafe write.

ADR-0005 already says the LLM can only *request* actions; Rust validates, a human
approves, and the backend executes. Parking adds actions that are not device
commands (block a slot, adjust a reservation, create a ticket), so the rule needs an
explicit boundary.

## Decision

- MCP servers are **read-only**.
- Actions are **not** MCP tools. They use `POST /v1/agent/actions` on the Rust API.
- The Rust policy gate classifies risk, validates parameters and requires a human
  decision for consequential actions.
- Each agent run gets a short-lived, scoped token; each MCP server has its own
  audience and endpoint allow-list.
- MCP servers wrap Rust HTTP endpoints; they never connect to the database.
- No MCP tool can change slot state, reservation state, thresholds or approvals.

## Alternatives considered

- **Write tools in MCP.** Simpler for the agent, but bypasses the approval and policy
  path and widens the prompt-injection surface.
- **Agent writes directly to Postgres.** Rejected: violates the Rust/Python boundary
  and loses auditability.
- **Auto-approve low-risk writes.** Rejected for V1 except notification-only actions.

## Consequences

Positive:

- One write path, one policy gate, one audit trail.
- Tool allow-list is easy to reason about and test.
- Prompt injection cannot directly mutate state.

Negative:

- Two-step flow: request then approve.
- More endpoints and UI states.
- Some investigations end without a fix when approval is unavailable.

Mitigations:

- Clear action catalog and risk tiers.
- Approval UI with evidence and rationale.
- Expiry and idempotency so stale requests cannot execute later.

## Revisit when

- A simulated-only environment with a measured evaluation shows a safe autonomy tier.
- The action catalog grows enough to need per-action scopes.
