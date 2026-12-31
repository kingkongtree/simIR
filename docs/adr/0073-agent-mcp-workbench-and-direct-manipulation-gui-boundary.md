# 0073 — Agent/MCP workbench and direct-manipulation GUI boundary

Date: 2026-12-31. Status: accepted as the workbench delivery, contract, and interaction
boundary. No frozen profile, board, DTB, checkpoint identity, timing model, or observation
event enum changes. The first seed is the shared `trace-view` contract leaf and the CLI
dump refactor that consumes it.

## Context

The simulator currently exposes typed observation events (`Access`, `Commit`, `Trap`,
including accelerator domains), a text `--dump` sink, RVFI/event text trace export, GDB
RSP, checkpoints, symbols with minimal DWARF line data, and a post-run timing report.
The repository keeps core crates free of host I/O and third-party dependencies, and
observation stays read-only and optional.

Workbench use needs two complementary clients. An agent-facing MCP surface is the primary
interface for discovery, configuration validation, summaries, evidence navigation, and
curated control actions; the user capability profile is a strict subset of the developer
profile. A direct-manipulation GUI remains necessary for long timelines, deep call
stacks, thread/task swimlanes, wait and causal chains, state transitions, and large
relationship graphs. Users need high-frequency local manipulation (drag-select execution
ranges, drag breakpoints, box-select events), persistent spatial memory, immediate raw
evidence visibility, and fast correction when an agent misreads intent. These interaction
needs cannot be replaced by summaries or by an agent round-trip per pointer event.

## Decision

1. **One shared contract, two clients.** A `trace-view` leaf owns the typed trace
   projection, filter masks, selection, view, action, evidence, and capability schema with
   a deterministic canonical JSON projection. The CLI, MCP server, and GUI share those
   types and semantics. The MCP API constrains data collection, views, rendering templates,
   command legality, pagination, and budgets; it does not carry pointer, hover, selection
   drag, or viewport events.
2. **Direct manipulation is local; semantics and commands stay server-authoritative.**
   The GUI keeps viewport, selection, bookmarks, lane pinning/folding, focus mode, and
   pending breakpoint state locally for low latency and spatial memory, and restores them
   across sessions. It submits typed queries and control actions to the backend and shows
   optimistic pending state with acknowledgement or rollback. Raw evidence stays visible
   in a persistent inspector; summaries and aggregated layers carry explicit
   sampled/aggregated labels plus references that drill down to exact raw records.
3. **User and developer capability profiles.** The capability registry gates user calls
   to a curated subset of developer capabilities. Raw queries and GDB control stay
   developer-only. Session status, session log, config schema/validation, curated run
   control, summaries, bounded event queries, evidence/artifact reads, checkpoint
   verification/restore, view specs, rendering, and dialect snapshots are available to the
   user profile.
4. **Presentation is shared, deterministic, and read-only.** Deterministic field render
   helpers are extracted from `simctl/dump.rs` into `trace-view`; the CLI dump, future MCP
   renderers, and future GUI inspectors call the shared functions. The existing `--dump`
   output remains byte-compatible. Rendering is presentation only and is never parsed back
   into data. IR/dialect views use typed schema/lowering data for structure and
   `dialect::Render` for node/transaction detail, without a second formatting path.
5. **Observation stays opt-in and bounded.** The unobserved step/block path and idle
   fast-forward remain the default fast path. Live tracing, control polling, and query
   streaming must use bounded chunks/backpressure and must not block the simulator thread.
   Long timelines, deep stacks, thread/task lanes, waits/causals, state transitions, and
   large graphs require additive typed emitters or derived projections (device
   effect/IRQ/clock/CSR/DMA, OS/thread awareness, stack sampling/unwinding, heap tracking,
   route/passthrough audit). Existing `Access`/`Commit`/`Trap` semantics and checkpoint
   state stay unchanged.
6. **Dependency boundary.** `trace-view` stays zero-dependency and depends only on
   `isa`/`ir`. MCP/daemon/GUI packages stay outside the core workspace dependency policy;
   any third-party dependency follows the extension dependency-tier rule and its own ADR.
   The minimal status/evidence page, when added, is derived from the same view specs and
   does not introduce a second interaction or rendering implementation.

## Delivery sequence

- **S0 — Contract seed.** Add the `trace-view` leaf, move dump filter masks and field
  render helpers into it, keep `--dump` byte-compatible, and pin typed trace/selection/view/
  action/evidence/capability JSON tests. This ADR records that seed as the stable interface
  for later stages.
- **S1 — Headless and MCP backend.** Expose session/trace/evidence queries plus the user
  and developer capability profiles, budgets, pagination, and render view specs; add the
  minimal read-only status/evidence page.
- **S2 — Live control and session log.** Add chunked run control, pause/resume/step,
  checkpoint/dump lifecycle, GDB attach state, structured session log, bounded live
  sample batches, and observer-off fast-path equivalence gates.
- **S3 — Direct-manipulation GUI.** Replace the minimal page with the local workbench for
  timeline/selection, breakpoint dragging, spatial bookmarks, lane pinning, raw evidence
  inspector, causal/state overlays, and graph views driven by the shared view specs.
- **S4 — Deep views and analysis.** Add sampling/unwinding, thread/task awareness, heap
  tracking, multi-resolution rollups, and cross-layer correlation exposed through the same
  MCP tools and view specs.

## Alternatives rejected

- **Minimal read-only GUI only:** cannot support long-timeline drag selection, deep stack
  exploration, lane/causal navigation, spatial memory, or immediate raw-evidence review.
- **MCP/agent-only interaction:** adds latency and summarization loss to high-frequency
  manipulation and hides raw evidence behind agent interpretation.
- **Server round-trip per pointer event:** makes drag/box selection uncontrollable and
  turns the simulator or daemon into the interaction bottleneck.
- **Parsing `--dump` or dialect render text as the data source:** violates the render-only
  contract and creates a second source of truth; rejected.
- **Using the in-memory `EventTrace` for live GUI timelines:** unbounded memory and
  observed per-step path disables the block engine and idle fast-forward; rejected.
- **Adding third-party crates to core crates:** violates the zero-dependency and host-I/O
  boundaries; rejected.

## Consequences

- MCP and GUI share one typed contract; user capabilities remain a safe subset of developer
  capabilities, and high-frequency interaction stays local and low-latency.
- The CLI dump keeps its exact output while sharing its filter and field render helpers
  with future clients; IR/dialect presentation has one source of truth.
- Long-run/deep-stack/thread/causal/graph views are explicitly gated on new typed emitters
  and derived projections rather than hidden inside GUI code.
- Existing simulator behaviour, exit codes, observation invariants, checkpoints, profiles,
  and fast paths remain unchanged; the first seed adds a zero-dependency leaf and path
  wiring only.
