# ADR 0077 — Trace sonification toy: diagnostic fidelity plus artistic multi-track render

- Status: accepted
- Date: 2026-12-31

## Context

simIR emits typed hierarchical, parallel, multi-lane, multi-interval evidence: function and
instruction traces, per-hart/SMT/accelerator lanes, SIMD/vector operations, traps, memory and
device accesses, and static IR/dialect lowering labels. A novelty feature asks to present
these patterns as music with MIDI, Faust and Mojo backends while balancing faithful
diagnostic properties and listenability.

## Decision

- Add a stdlib-only tooling feature `tools/sonify/sonify.py` with a deterministic score
  builder and three generated outputs:
  - MIDI SMF type 1 (`PPQN=480`, conductor track, per-lane track/channel, GM programs,
    trap percussion on channel 9, SIMD as three-note chords);
  - Faust `.dsp` MIDI-controllable synth with score metadata comments and companion MIDI;
  - Mojo `.mojo` score source with embedded note arrays.
- Two explicit modes:
  - `diagnostic`: exact event order (`time = seq`), deterministic pitch/velocity from
    typed fields, exact lane separation, full event coverage, raw `source_seq` in report.
  - `artistic`: 1/16 grid quantization, pentatonic scale mapping, SIMD chords, dynamics,
    function phrase sustains and IR/dialect lowering pad, while retaining lane separation,
    trap percussion, access devices and report provenance.
- Score/report manifest is `simir.sonify.manifest/0.1`, includes roles/counts, tracks,
  score SHA-256, mapping/fidelity table and deterministic repeatability.
- Input is canonical `simir.trace.view/0.1` JSONL from session `events.jsonl` (via
  `--session` or `--input`) plus optional static `dialect.json`; session artifacts remain
  the source of truth; sonification is derived presentation and never feeds execution or
  MCP correctness paths.
- Tool lives outside core Rust workspace and uses only Python stdlib, preserving zero
  third-party dependencies for the simulator; optional external audio toolchains
  (Faust/Mojo) are not required for generation or gates.

## Real-time GUI same-track playback addendum

`tools/sonify/sonify.py --stream` adds a `simir.sonify.stream/0.1` JSONL transport feed
(`seq/tick/ms/lane/track/channel/pitch/velocity/duration_ticks/program/role/source_seq`)
for the v0.7.1 GUI: track/channel mapping uses the same stable name-hash allocation as offline
MIDI (trap channel 9), so mute/solo/seek/selection and the timeline playhead stay locked to the
same lane. The GUI owns lookahead scheduling (WebAudio/Faust-WASM/MIDI synth), transport
clock and backpressure; overload drops are explicit score drops while raw trace evidence stays
complete. Stream mode reuses the same diagnostic/artistic mapping and dialect/function layers;
MIDI/Faust/Mojo remain the offline export path.

## Alternatives considered

- Adding audio synthesis into Rust core/daemon: rejected; novelty output, heavier deps,
  and would risk performance/observation boundaries.
- Random generative music: rejected; deterministic hash-based choices are required for
  diffable tests, playback repeatability and diagnostic provenance.
- Single artistic mode only: rejected; diagnostic mode preserves event order and exact
  evidence mapping for debugging/demos.
- Mandatory Faust/Mojo compile in gates: rejected; external toolchains are optional;
  structural tests + deterministic MIDI parsing gate the generated artifacts.

## Consequences

- Users can run `tools/sonify/sonify.py` on recorded sessions (`events.jsonl` +
  `dialect.json`) to produce MIDI/Faust/Mojo artifacts and a JSON report.
- `scripts/check-sonify.sh` and `scripts/check.sh` gate determinism, MIDI structure,
  mode differences, layers and error paths via `tools/sonify/test_sonify.py`.
- No change to event schema, checkpoint/profile/timing semantics, MCP surface, license or
  existing gates; tracked as TOOL-10 (P3 novelty, Open with implementation seed).
