# ADR 0078 — Integrated HCI and full-stack audio/video trace presentation; backend v0.7.1 and frontend v0.7.2

- Status: accepted
- Date: 2026-12-31

## Context

v0.7.0 shipped the MCP-first backend, shared trace/workbench contracts and direct-manipulation
interaction controller, while the GUI frontend was documented as v0.7.1 work. The owner then
requested a combined human-computer interaction and full-stack design for interactive
audio/video trace presentation (pipeline/stages, SIMD/dataflow, bus/MMIO routing,
Transformer graphs, and live/replay rendering), with the remaining backend work released as
v0.7.1 and frontend verification/release moved to v0.7.2 (owner wrote `v0.72`, normalized to
`v0.7.2` following the repository versioning convention).

## Decision

- Treat **MCP/agent + direct-manipulation GUI as one product surface**, not two products:
  agent/MCP remains the primary discovery/config/summary interface; the GUI owns low-latency
  spatial temporal manipulation and always-visible raw evidence. User capabilities remain a
  strict subset of developer capabilities; local simulator behavior stays unchanged.
- **HCI model** (contract-backed, client-owned transient state):
  - Workspace regions: transport/status bar (playhead `seq/cycle/tick/ms/frame`, playback
    speed, mode, follow-live, drop/sample badges), track/lane list with pin/mute/solo,
    timeline/views (status, events, timeline, call stack, thread lanes, wait/causal,
    state transitions, relationship graph, evidence), persistent raw inspector, and
    agent↔GUI handoff (`ViewSpec`/`SelectionSpec` links and contextual ask).
  - Direct manipulation: drag/box/filter selection, drag breakpoint with pending→applied/
    rejected optimistic state, bookmark/jump/back, lane pin, zoom anchor/overview, seek/loop,
    keyboard shortcuts, undo/cancel. All transient gestures are local; only typed intents
    (query, control, bookmark state sync) cross the backend boundary.
  - Evidence invariants: raw evidence visibility is mandatory (`raw_visible=true` and
    `selection.raw_required=true`), derived projections carry `source_seq`/`frame_id`
    provenance, and sampled/decimated/dropped flags are explicit. Summaries never replace
    raw evidence.
- **Unified transport clock contract** (`simir.transport.state/0.2` candidate, v0.7.1):
  one authoritative virtual timeline mapping `session + clock_domain -> seq/cycle/tick/ms/
  frame`; audio and video are projections of the same typed events and lane/track ids.
  Playback/scrub/seek/loop/pause/resume update one transport state; audio schedules with a
  bounded lookahead, video renders at display cadence/LOD. Drift correction, keyframe seek
  and reconnect semantics are specified by the backend contract, not ad-hoc frontend code.
- **Projection contracts**:
  - Audio: existing `simir.sonify.stream/0.1` JSONL feed (diagnostic/artistic modes, stable
    track/channel hash shared with offline MIDI); optional Faust/Mojo offline outputs.
  - Video: v0.7.1 backend delivers `simir.viz.scene/0.1` (rows/lanes/stages/spans/edges/
    legend/provenance) and `simir.viz.frame/0.1` delta/keyframe protocol with deterministic
    `frame<->transport` mapping, bounded windowing/LOD/decimation and raw evidence refs.
    Rendering backends (MinorFlow-style single-page offline viewer, WebGL/Canvas online
    viewer) consume the same models; offline export via PNG/ffmpeg/WebCodecs is optional and
    structurally gated when external encoders are absent.
  - Available sources for v0.7.1: canonical `TraceRecord` (commit/access/trap, lanes, SIMD
    chords, memory/device, traps), `dialect.json` lowering labels, static platform/routing
    topology and session artifacts. Missing precise producers (per-cycle pipeline stages,
    runtime routing decisions, Transformer node mappings) are exposed as explicit
    `degraded/unavailable` scene metadata and tracked as later emitter/importer work; they are
    not fabricated from timestamps.
- **Release split**:
  - **v0.7.1** (TOOL-11, backend-only): unified transport/clock, audio/video projection
    backend (scene/frame stream + offline export path + sonify integration), HCI action
    coordination with live session/WorkbenchController, bounded sampling/backpressure, and
    deterministic structural/evidence tests. No frontend UI release in this tag.
  - **v0.7.2** (TOOL-07 remains open): browser GUI layout/design, Canvas/WebGL renderer,
    WebAudio/Faust-WASM/MIDI audio engine, interactive transport/playhead/mute/solo/seek/
    selection/evidence UI, real Mac/Linux validation and frontend release.
- **Backend/frontend boundary**: local-only; GUI uses the same MCP/session/artifact sources
  and transport/projection contracts; no per-frame server-side encoding is required for
  interactive playback. Raw trace/evidence remains on disk/session artifacts and is never
  replaced by audio/video artifacts.

## Alternatives considered

- Ship frontend immediately in v0.7.1: rejected; backend projection/transport contract must
  stabilize first; owner explicitly moved frontend validation/release to v0.7.2.
- Server-side real-time video encoding for interactive GUI: rejected; latency/cost and
  encoding round-trip worse than direct WebGL/Canvas rendering; use WebCodecs/ffmpeg only
  for export/stream-out.
- Fabricate pipeline/routing/Transformer specifics from coarse event timestamps: rejected;
  truthfulness requires explicit emitters/importers or degraded metadata.
- Audio-only or video-only separate clocks: rejected; same-track interaction requires one
  transport and shared lane/track identity.

## Implementation status (v0.7.1 backend)

`tools/viz/viz_stream.py` implements the v0.7.1 backend contracts (`simir.transport.state/0.2`,
`simir.viz.scene/0.1`, `simir.viz.frame/0.1`, manifest and structured error) with 6 tests;
`tools/sonify --stream` provides the aligned audio feed; HCI review findings HCI-1..HCI-4/HCI-6
were fixed before release (see audit `2026-12-31-v071-av-backend-hci-review-release.md`).
Frontend HCI/rendering and real Mac/Linux verification remain v0.7.2 TOOL-07.

## Consequences

- ADR 0073/0077 contracts remain valid; ADR 0074 MCP catalog/profiles unchanged.
- TOOL-11 tracks v0.7.1 backend scope; TOOL-07 is re-targeted to v0.7.2 frontend release;
  TOOL-10 sonify remains the audio backend seed and targets v0.7.1 integration.
- No license/entitlement, core dependency-tier, event/checkpoint/profile/timing or local
  offline completeness changes.
