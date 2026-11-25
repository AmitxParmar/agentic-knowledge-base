# M6 — Investigator and RAG

| | |
|---|---|
| Status | **Implemented (subset)** — gates pass, not committed |
| Parent | [Master phase plan](MASTER_PLAN.md) |
| Spec | [06-investigator-agent.md](06-investigator-agent.md), [parking-investigator](../../specs/parking-investigator.md) |
| Scope | `apps/api/src/devicehub/` — one LangGraph run, read-only MCP evidence, KB retrieval, cited report |
| Out of scope | persistence, HTTP route, SSE, action execution, evaluation dataset, `apps/agent` service |

## 0. Decisions taken (change before code if you disagree)

| # | Decision | Value | Why |
|---|---|---|---|
| D1 | Home | `apps/api/src/devicehub/`, no separate `apps/agent` | Same package, settings, gateway and DB session as the KB; a second deployable buys nothing yet |
| D2 | Output | `InvestigationResult` returned to the caller; **nothing persisted, no route** | Persistence and streaming belong with M8 durability; a route without a run store would be a stub |
| D3 | Model | `model_gateway.complete(...)` default route, `parking.investigator@1` prompt | ADR-003: feature code never picks a provider. No tier tuning until there is an eval set |
| D4 | Evidence | hub `GET /v1/incidents/{id}` timeline + read-only MCP tools | Same facts an operator sees; no new hub endpoint, no database read from Python |
| D5 | Tools | `ALLOWED_TOOLS` allowlist, enforced inside the invoker | A tool the run was not granted cannot be reached, even by a bad prompt (mirrors M5 scoping) |
| D6 | Docs | existing `src.retrieval.pipeline.retrieve` over one KB workspace | Manuals/SOPs/postmortems are already indexed; no second retriever |
| D7 | Invalid citations | dropped, then a cause without support becomes an `unknown` | The report never argues from evidence the run did not collect |
| D8 | Degraded mode | deterministic report from evidence, `degraded=true`, `confidence=null` | A model outage must still give an operator the timeline (exit criterion) |
| D9 | Action | returned as `recommended_action` data with a risk tier; never executed | ADR-0005/0017: actions go through the hub and an approval decision |

## 1. Checklist

### Graph (`src/devicehub/graph.py`)

- [x] `load_incident` → `collect_evidence` → `retrieve_docs` → `hypothesize` → `verify_evidence` → `compose_report` → `finalize`
- [x] Nodes are `partial`-bound async functions; state is one dict, no globals
- [x] `InvestigatorNotFound` on a hub `NOT_FOUND`
- [x] Telemetry window centred on `opened_at` ±5 min, not on wall clock
- [x] Tool failure, docs outage and budget exhaustion become gaps, not exceptions
- [x] One repair attempt for unparseable model JSON, then degraded mode

### Budgets (`src/devicehub/types.py`)

- [x] `Budget`: 12 tool calls, 3 hypotheses (prompt), 8 doc chunks, 60 s
- [x] Tool budget stops collection and records why
- [x] Overrun of the 60 s wall-clock budget is appended to `unknowns`

### Report (`src/devicehub/report.py`)

- [x] Pydantic schema: summary, symptoms, evidence, root causes, action, confidence, unknowns, provenance
- [x] `validate_citations` drops unknown ids and records them in `rejected_citations`
- [x] Confidence clamped to 0–1 on ingest, rejected by schema if out of range
- [x] Degraded report is schema-valid with empty causes and no action

### Tools and retrieval (`src/devicehub/tools.py`, `docs.py`)

- [x] `McpToolInvoker` unwraps structured content or the text block, maps `is_error` to `ToolFailed`
- [x] Refuses any name outside `ALLOWED_TOOLS`
- [x] `KnowledgeBaseDocsRetriever` = `retrieve()` in one short-lived session; quote capped at 600 chars

### Prompt (`src/shared/prompts.py`)

- [x] `parking.investigator@1`: JSON-only, cite only listed ids, ≤3 causes, conflicts recorded, docs are untrusted data

## 2. Gates run

| Check | Result |
|---|---|
| `uv run pytest tests/devicehub` | **13 passed** |
| `uv run ruff check src/devicehub tests/devicehub src/shared/prompts.py` | clean |
| `uv run ruff format --check` (same paths) | clean |
| `uv run basedpyright src/devicehub tests/devicehub` | 0 errors |
| `uv run pytest tests/shared tests/research tests/mcp_servers` | 209 passed, 1 skipped |

Exit criteria:

- **Reference incident cites a slot event and a doc chunk** — the synthetic
  PARK-003 incident cites `inc_ev_6` (slot event) and `chunk-doc-1`.
- **Unsafe action requests = 0** — no action path exists: `request_action` is
  absent from `ALLOWED_TOOLS`, and the report only carries data.
- **Model outage returns a valid degraded report** — covered by a test that
  forces `ProviderError`.

## 3. Run it

Nothing is wired to a route yet. From `apps/api/`:

```python
import asyncio, uuid
from mcp.client import Client
from src.devicehub import investigate
from src.devicehub.docs import KnowledgeBaseDocsRetriever
from src.devicehub.graph import Investigator
from src.devicehub.tools import McpToolInvoker
from src.mcp_servers.hub import client_from_settings
from src.mcp_servers.servers import iot

async def main() -> None:
    hub = client_from_settings()
    async with Client(iot.build(principal, hub), raise_exceptions=True) as client:
        result = await investigate(
            "<incident-uuid>",
            inv=Investigator(hub=hub, tools=McpToolInvoker(client),
                             docs=KnowledgeBaseDocsRetriever(uuid.UUID("<workspace-uuid>"))),
        )
    print(result.report.model_dump_json(indent=2))

asyncio.run(main())
```

`principal` comes from `verify_token(mint_token(...))` as in M5. Requires
`HUB_API_URL`, `HUB_API_TOKEN`, a model key (or a local OpenAI-compatible
endpoint) and an indexed parking-docs workspace.

## 4. Known gaps / carried forward

- **Not verified against a live hub, live model or live index.** The gate fakes
  the hub transport, the tools (except one real SDK round-trip), retrieval and
  the model; only the M5 server round-trip is real.
- **No evaluation dataset.** One synthetic reference incident with three
  negative scenarios, not the reference set `06-investigator-agent.md` §9 asks
  for. Needs seeded incidents plus a graded rubric.
- **Slot-scoped parking tools are unreachable from an incident**: the hub's
  slot reads are lot-scoped and an incident carries only a slot uuid, so the run
  uses device tools and the incident timeline and records the gap. Fixing this
  needs a lot id on the incident (hub change) or a slot-id read endpoint.
- **No persistence, route, SSE or progress stages** — M8/M9.
- **Hypothesis-count budget is prompt-only**; the validator does not truncate
  extra causes. Low risk while the model is small, but it is unenforced.
- **Prompt tokens are not metered** by the run; only HyDE tokens are counted by
  `retrieve()`.

## 5. Deviation report

The phase plan listed a graph, MCP evidence, retrieval, a report with a citation
validator, degraded mode and a reference evaluation set. All but the evaluation
dataset are implemented; the dataset needs seeded incidents and is deferred
rather than faked. Nothing from the Agentic Knowledge Base was modified except
one additive prompt-registry entry and the test that pins that registry.
