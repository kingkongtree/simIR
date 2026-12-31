# simIR trace sonification (`tools/sonify`)

Deterministic, stdlib-only trace-to-music toy: render canonical `TraceRecord` JSONL
(function/instruction trace, per-hart/SMT lanes, SIMD/vector chords, memory/device
accesses, traps, and IR/dialect lowering labels) as music with diagnostic fidelity and
artistic voicing.

## Usage

```sh
python3 tools/sonify/sonify.py --session path/to/session --mode diagnostic --backend midi --out diag.mid
python3 tools/sonify/sonify.py --input events.jsonl --dialect dialect.json \
  --mode artistic --backend all --out score --report report.json
```

- `--session DIR` reads `events.jsonl` (canonical `simir.trace.view/0.1` records) and optional `dialect.json`.
- `--input FILE` / `--dialect FILE` allow direct file input.
- `--mode diagnostic|artistic` (default `artistic`).
- `--backend midi|faust|mojo|all`. `all` writes `<out>.mid`, `<out>.dsp`, `<out>.mojo` plus report.
- `--report` defaults to `<out>.report.json`; contains schema `simir.sonify.manifest/0.1`, roles/counts, tracks, score SHA-256, mapping table, raw-evidence note.

## Mapping and fidelity

| Trace feature | Diagnostic mode | Artistic mode |
|---|---|---|
| timing | time = exact `seq` (1 tick/event order) | 1/16 grid (`seq // 16 * 120` at PPQN 480) |
| lanes/SMT | one MIDI track per hart/accelerator lane | same track separation, melodic channels |
| instruction | deterministic pitch from `pc xor insn`, privilege dynamics, exact order | major-pentatonic scale, hash-based dynamics |
| SIMD/vector | 3-note chord per vector instruction | 3-note pentatonic chord on SIMD lane |
| traps | GM channel 9 percussion, cause→pitch, accent velocity | same percussion semantics |
| accesses | memory lane per hart; addr/width→pitch/velocity; device accent | same semantics, quantized |
| function phrases | sustained interval per PC-block/lane | sustained quantized phrase |
| IR/dialect lowering | sustained pad note per dialect label | same pad, musical scale |
| raw evidence | per-note `source_seq` retained in report; full score JSON | same; quantization documented in report |

MIDI output is SMF type 1 (`PPQN=480`) with conductor track (tempo/time-sig/text),
per-track names/programs and note on/off events. Faust output is a MIDI-controllable
polyphonic synth DSP with score metadata comments plus the companion MIDI score. Mojo
output is a score script with embedded note arrays and helper functions. Faust/Mojo
toolchains are not required for generation or tests; no third-party Python packages are
used.

## Real-time same-track GUI playback

`--stream` turns sonification into a JSONL live transport feed for the v0.7.1 GUI:

```sh
python3 tools/sonify/sonify.py --stream --mode diagnostic --session path/to/session
cat live-events.jsonl | python3 tools/sonify/sonify.py --stream --mode artistic --tempo 120
```

Each output line is a `simir.sonify.stream/0.1` event with `seq/tick/ms/lane/track/channel/
pitch/velocity/duration_ticks/program/role/source_seq`. Track and channel allocation uses the
same stable `track_channel(name, role)` hash as offline MIDI (`trap-perc` fixed at channel 9), so
a GUI timeline track can be muted/soloed/seeked in exact lockstep with its audio lane. The GUI
transport owns the shared playhead (`tick/ms`), lookahead scheduling (WebAudio or Faust-WASM/MIDI
synth), backpressure/decimation on overload, while canonical trace evidence stays unchanged.
`--stream` reads stdin or `--input/--session`, emits dialect padding events at tick 0 when
`--dialect`/session `dialect.json` is available, and emits per-lane function phrase notes on PC
block boundaries. Malformed JSONL lines/records and invalid `seq`/`kind` are skipped and counted
explicitly (`skipped_lines` in offline reports, `skipped=` on stream stderr); malformed
numeric/domain fields default safely instead of crashing. Real-time diagnostic mode still
preserves lane/channel mapping and SIMD/trap semantics; if live event rate exceeds audio
scheduling capacity, the GUI must report dropped score notes explicitly (raw evidence remains
complete).

## Verification

```sh
python3 tools/sonify/test_sonify.py -v
bash scripts/check-sonify.sh
```

Tests cover diagnostic multi-lane MIDI (hart/SMT, SIMD chords, trap channel 9, function
and dialect layers), artistic grid/scale quantization, deterministic byte-identical
repeat, Faust/Mojo/all outputs, session-directory input and error paths, malformed
offline/stream input recovery with explicit skip counts, and the `--stream` JSONL transport
(determinism, tick/ms sync, chord/lane/trap/channel mapping).

## Limits

- Sonification is a lossy/derived presentation; canonical JSONL and session artifacts stay
  the source of truth and raw `source_seq` references are retained in the report.
- Vector detection uses `insn_text` prefixes / RISC-V vector opcodes (`0x57` or vector
  load/store with vector text); complex AME/SIMT encodings may need explicit annotations.
- Function phrases group `pc >> 8` blocks unless richer symbols are supplied later; dialect
  labels are extracted from static `dialect.json` names/stages.
- Mid-track collisions on the same channel/pitch are normalized deterministically for MIDI
  note-off safety; diagnostic order remains deterministic.
