# v0.7.1 audio/video backend HCI review and release readiness

Date: 2026-12-31. Scope: TOOL-11 backend-only v0.7.1 release; independent HCI/product reviewer
pass over ADR 0078, ADR 0073/0075, `docs/dev/interfaces.md §4.6-4.8`,
`src/rust/trace-view/workbench.rs`, `tools/sonify`, and `tools/viz/viz_stream.py`.
The reviewer pass used an adversarial product/HCI rubric (spatial memory, direct
manipulation, raw-evidence invariant, feedback/degradation, error UX, accessibility,
frontend/backend boundary); no external human reviewer was involved.

## Findings and dispositions

| ID | Sev | Finding | Disposition |
|---|---|---|---|
| HCI-1 | P1 | `Transport.seek_ms` used a monotonic approximation instead of a real transport mapping; frame scrub also lacked inverse mapping. | Fixed: `seq_for_ms`/`seq_for_tick`/`seek_frame` implement the shared clock; tests cover exact `ms`/`tick`/`frame` snap and artistic-grid rounding. |
| HCI-2 | P1 | `render_svg` used modulo placement for span start times, wrapping long/sparse timelines and misrepresenting intervals. | Fixed: absolute scale based on scene end/current frame time with clamped x/width; deterministic SVG tests cover lanes/trap rows. |
| HCI-3 | P1 | CLI failures emitted unstructured `SystemExit` strings, unusable for a typed frontend error UX. | Fixed: structured `simir.viz.error/0.1` JSON (`code/message/hint`) on stderr; invalid tempo/fps/limits/paths tested. |
| HCI-4 | P1 | Row-filter drops were excluded from dropped-span accounting and could leave `sampled=false` despite lost scene spans. | Fixed: drop accounting uses pre-filter total; `sampled`, `dropped.rows/spans`, per-span `stride` and `limits` are explicit; tests verify bounded sampling. |
| HCI-5 | P2 | Color alone distinguished roles, risking accessibility/contrast failure in the v0.7.2 frontend. | Partially fixed in backend: scene emits `accessibility` metadata (`color_alone=false`, role labels); pattern/shape/contrast acceptance is frozen for v0.7.2 frontend. |
| HCI-6 | P2 | Transport action surface and mute/solo/loop semantics were not enumerated for frontend contract. | Fixed: `transport.json` exposes validated `actions` list; Python tests validate play/pause/seek/loop/speed/mute/solo/viewport transitions. |
| HCI-7 | P2 | Frame stream can be misread as full-fidelity video for very long runs. | Accepted with explicit contract: bounded `--max-frames`, keyframe+delta reconstruction, `sampled` flag, manifest `raw_evidence_retained`; live scheduler/backpressure and LOD presentation are v0.7.2 frontend. |
| HCI-8 | P2 | Per-cycle pipeline stages, runtime routing decisions and Transformer node bindings are not available from current TraceRecord. | Accepted as explicit `degraded` metadata (no fabricated detail); future emitters/importers remain separate observability work. |

## Expert verdict

Backend contract is **RELEASE_READY for v0.7.1** after fixes HCI-1..HCI-4 and HCI-6; HCI-5 and
HCI-7/HCI-8 are frozen as explicit v0.7.2 frontend acceptance and degraded-metadata limits.
No frontend layout/rendering is claimed in v0.7.1; TOOL-07 remains open for v0.7.2 frontend
validation/release.

## Release evidence

- `bash scripts/check.sh` exit 0 (Rust workspace, docs R1-R13, KB hybrid/knowledge, sonify
  5 tests, viz 6 tests)
- Rust: 823 tests (748 unit, 74 integration, 1 doctest; 21 opt-in ignored)
- `tools/viz`: 6 tests (scene/edges/determinism, LOD/window/drop, frame delta reconstruction,
  audio/transport ms alignment, transport actions/errors, HTML/SVG export)
- `tools/sonify`: 5 tests (MIDI/Faust/Mojo, artistic/diagnostic, stream transport)
- Deterministic scene SHA-256 and transport/audio mapping checked in tests; raw `source_seq`
  retained with explicit sampled/dropped/degraded metadata.
- No changes to LICENSE/NOTICE/TRADEMARK, frozen ISA/profile/board/event/checkpoint/timing
  semantics or core zero-dependency policy; no local license/entitlement checks.
