# UI/MCP release readiness verification

Date: 2026-12-31. Scope: v0.7.0 release evidence for the MCP-first UI/interaction
surface, knowledge/recipes, direct-manipulation GUI backend and interaction controller,
maintainer role boundary, and commercial gateway policy. The v0.7.1 work is restricted to
frontend layout/design, browser rendering and real Mac/Linux verification; TOOL-07 remains
open for that frontend scope.

## Delivered surface

| Area | Evidence |
|---|---|
| Shared contracts | [trace-view schema](../../src/rust/trace-view/schema.rs) owns filter/render, trace records, selection/view/action/evidence/capability, `WorkbenchState` (viewport, bookmarks, optimistic breakpoints, pinned lanes, `raw_visible`); [knowledge-view](../../src/rust/knowledge-view/lib.rs) owns audience/scope/citation/query/recipe and [gateway policy](../../src/rust/knowledge-view/gateway.rs) |
| Offline MCP | [mcp.rs](../../src/rust/simctl/mcp.rs): stdio JSON-RPC 2.0, closed capability catalog, profile-filtered tools/resources/templates, bounded envelopes/errors/cursors, server-side render, workflow prompts |
| Live MCP | [mcp/live.rs](../../src/rust/simctl/mcp/live.rs): single-hart ELF worker child process, chunked observer-off fast path, pause/resume/step/checkpoint/restore/verify/dump, atomic manifest and JSONL log; [mcp_live.rs](../../src/rust/simctl/tests/mcp_live.rs) covers control and observer-off/on progress equivalence |
| Knowledge/recipes | [tools/kb/knowledge.py](../../tools/kb/knowledge.py), [recipes/](../../tools/kb/recipes/add-guest-test.json), [external_refs.json](../../tools/kb/external_refs.json), four-category strict-citation eval in [check-kb-knowledge.sh](../../scripts/check-kb-knowledge.sh) |
| Maintainer profile | Local open-source `developer` superset (32 capabilities vs 25/23), 7 repo-confined read-only internal tools in [mcp/internals.rs](../../src/rust/simctl/mcp/internals.rs); no license/entitlement check per [ADR 0076](../adr/0076-maintainer-profile-and-license-boundary.md) |
| Commercial boundary | Local core always complete/offline; hosted paid requires paid tier + explicit consent + audit id; trace upload denied locally and requires consent hosted; optional model non-authoritative with required citations; no billing in local MCP |
| GUI view resources and interaction backend | `simir://session/{id}/views/{view}` for all 9 `ViewKind` values, `raw_required=true`, `SelectionSpec`, bounded `ViewSpec`; client-owned spatial state via `WorkbenchState`; [trace-view/workbench.rs](../../src/rust/trace-view/workbench.rs) validates viewport, drag/box/filter selection, lane pins, bookmarks/jumps, optimistic breakpoint pending/applied/rejected transitions, and workspace restore invariants (raw evidence mandatory) |

## Verification gates

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace --release` (748 unit, 74 integration, 1 doc-test; 21 ignored)
- `bash scripts/check-docs.sh` (`OK (75 files)`; self-test R1-R13)
- `bash scripts/check-kb-hybrid.sh` and `bash scripts/check-kb-knowledge.sh`
- `scripts/check.sh` full repository gate

## Known limits and open tracking

- Direct-manipulation GUI frontend (long timeline canvas, browser drag/box/breakpoint
  gestures, deep stack/lanes/causal/state/graph panels, layout/design, and real Mac/Linux
  verification) moved to **v0.7.2** by ADR 0078 and stays tracked by TOOL-07; v0.7.1 is the
  backend-only audio/video transport/scene/frame/sonify integration release (TOOL-11). v0.7.0
  delivers the typed state/view resources, MCP backend and tested interaction controller.
- Live MCP runner supports single-hart ELF sessions; SMP/boot/stop_marker/append and live
  GDB attach remain explicit `unavailable`/hint paths using the CLI.
- Hosted paid MCP gateway/billing is an external service boundary; this repository ships
  the policy/evaluation contract only and performs no licensing check in local code.
- No license, NOTICE, TRADEMARK, frozen profile/board/event/checkpoint/timing semantics or
  core dependency-tier policy changed.
