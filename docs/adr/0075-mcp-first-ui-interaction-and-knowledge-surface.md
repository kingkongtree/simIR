# 0075 — MCP-first UI, interaction flows, and knowledge surface

Date: 2026-12-31. Status: accepted as the MCP-first UI/interaction scope, knowledge and recipe
contract, audience/entitlement separation, and optional commercial/small-model boundary.
No execution, event enum, checkpoint, profile, timing, or core dependency contract changes.

## Context

MCP is the primary user interface for agent users, not only a documentation search port.
Users and agents need complete interaction flows: configure and validate a session, start and
control it, inspect status/log/evidence, query and correlate events, render views, manage
checkpoints/artifacts, and follow bounded procedures for debugging, tuning, profiling,
adding guest tests, and adding boards. The direct-manipulation GUI remains for high-frequency
local interaction, spatial memory, long timelines, deep stacks, lanes, causal chains, state
transitions, and large graphs.

Knowledge is part of the same UX but is not the whole UX. It splits into project-authoritative
docs, version-pinned external references (RISC-V, MLIR, performance, OS/toolchains, IREE,
QEMU, GEM5, etc.), and structured recipes that call backend tools and verify evidence.
Audience depth, permission profile, and entitlement must stay separate axes. A small
dedicated model can assist routing/explanation/synthesis only when grounded in citations and
evaluated; it is not a knowledge store and never overrides deterministic backend facts.

## Decision

1. **MCP-first UI uses one capability catalog and one envelope.** `Capability::ALL` is the
   closed tool catalog; knowledge tools join it explicitly (`simir.knowledge_search`,
   `simir.knowledge_get`, `simir.recipes_list`, `simir.recipe_get`, `simir.explain_error`).
   Tools and resources use the shared `simir.mcp.result/0.1` envelope, bounded
   `PageSpec`/`PageInfo`, stable `ErrorCode` (including `no_evidence` and
   `version_mismatch`), compact row projections, evidence references, and deterministic
   render templates. Summary results always keep drill-down paths to raw evidence.
2. **Complete interaction flows, not isolated commands.** MCP interaction recipes cover:
   configure/validate/start/control; pause/step/checkpoint/restore/verify/dump/GDB state;
   status/log/artifact/evidence review; bounded event queries, correlation, and view
   rendering; diagnose error, tune/profile, extend guest tests, and add boards. Workflow
   orchestration uses typed tools/resources and, when the client supports it, MCP prompts or
   elicitation with typed fallback results; it never relies on CLI string scraping or
   unbounded payloads.
3. **Knowledge layers with provenance and refusal rules.** Project docs are authoritative for
   current simIR behaviour; external references carry version pins, source/license metadata,
   and are labeled external; recipes carry prerequisites, execution/verification steps, and
   evidence checks. Responses carry `KnowledgeCitation` provenance/version/license. Missing
   evidence returns `no_evidence`; incompatible version pins return `version_mismatch`;
   rendered text is presentation only and never parsed back.
4. **Separate audience, permission, and entitlement axes.** Existing capability profiles
   (`user` strict subset of `developer`) gate tools/actions. `AudienceLevel`
   (`novice`, `customizer`, `developer`) controls explanation depth and prerequisite detail
   without changing facts. Entitlement (`free`, paid hosted) gates optional content/service
   tiers only, never local simulator correctness or offline operation.
5. **Agent-facing documentation metadata is a derived sidecar, never a document header.**
   The knowledge index derives stable doc/section identity, audience, prerequisites, tags,
   validation commands, version/source/license metadata, and anchors from maintained
   documents and the recipe registry. Maintained Markdown stays front-matter-free per
   DOCS.md; citations point to doc paths and stable section anchors.
6. **Recipes are executable contracts.** A recipe identifies prerequisites, tool calls,
   expected evidence, validation commands, and fallback/failure branches. Recipe summaries
   use `knowledge-view` contracts; steps are validated by tool/backend tests and evidence
   checks, not by parsing prose or trusting model output.
7. **Small dedicated model is optional and secondary.** It may serve intent routing, query
   rewriting, audience adaptation, and evidence-grounded synthesis over retrieved citations.
   It never replaces the deterministic KB index, backend tools, or citations; no evidence
   means refusal or a tool call. It is versioned, evaluated (factuality, citation accuracy,
   recipe completion, refusal/version mismatch, latency/token cost), runs as an optional
   local/hosted component outside core dependencies, and uses only licensed data.
8. **Commercial MCP capability lives in an external hosted layer.** An optional paid gateway
   may provide curated/updated knowledge packs, validated recipe packs, private board/SoC
   content, hosted small-model tutoring, evaluation/CI reports, and premium support. It
   reuses the same MCP contract and tool names with entitlement/auth/quota/audit/privacy
   controls; free local core and offline fallback remain complete. No trace/guest data is
   uploaded without explicit consent; licensing/trademark boundaries stay explicit.

## Delivery batches

- **Batch A — Contract and catalog:** ADR/issue/TODO registration, `knowledge-view` leaf,
  knowledge capability IDs/error codes, audience/scope/citation/query/recipe contracts, and
  interfaces contract section.
- **Batch B — Knowledge/recipe surface:** sidecar metadata index, recipe registry and
  validation flow, external pinned-reference layer, and four-category KB evaluation
  (factual, recipe/flow, citation correctness, refusal/version mismatch).
- **Batch C — Read-only MCP server:** local stdio JSON-RPC 2.0 `simir mcp`, profile-filtered
  catalog, bounded tools/resources, server-side render views, error hints, budgets/cursors,
  and golden contract tests.
- **Batch D — Workflow and control:** session/config/control tools, structured session log,
  checkpoints/artifacts, workflow prompts/elicitation with typed fallback, observer-off
  equivalence gates.
- **Batch E — Direct-manipulation GUI and optional services:** GUI view specs/resources for
  long timelines, stacks, lanes, causals, states, graphs; optional small model and hosted
  paid gateway behind entitlement, with local fallback and privacy/audit gates.

## Alternatives rejected

- Documentation-only MCP surface with no session/evidence/control flows: does not deliver the
  primary agent UI.
- Embedding knowledge in model weights or replacing KB retrieval with a model: stale,
  unauditable, and cannot enforce version/citation/refusal rules.
- Overloading capability profiles with audience/entitlement: confuses security boundaries
  with explanation style and commercial tiers.
- Making paid capability gate basic local debugging/CLI/MCP: violates offline open-core
  operation and the local-first contract.
- Letting recipes be freeform prose without tool/evidence validation: makes agent execution
  error-prone and unverifiable.

## Consequences

- MCP-first UI and knowledge share one schema family, profile/action gates, bounded page
  envelope, evidence references, and render contract; UI/GUI/CLI remain consistent.
- Knowledge and recipes can evolve through versioned metadata/eval without changing core
  semantics; small-model and commercial layers stay optional and externally gated.
- Knowledge tools are part of the closed catalog and covered by profile/error/envelope
  tests; retrieval/recipe execution remains outside core Rust crates.
