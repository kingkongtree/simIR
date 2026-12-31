# simIR audio/video trace backend (`tools/viz`, v0.7.1)

Stdlib-only v0.7.1 backend for interactive audio/video trace presentation (ADR 0078 / TOOL-11).
It projects canonical `simir.trace.view/0.1` session records and optional `dialect.json` /
graph JSON into deterministic scene/frame contracts aligned with the existing
`tools/sonify --stream` audio feed through one transport clock.

## Usage

```sh
# scene + transport + frames + manifest for a recorded session
python3 tools/viz/viz_stream.py --session path/to/session --mode diagnostic --fps 30 --out out/

# include audio stream (calls tools/sonify --stream) and offline exports
python3 tools/viz/viz_stream.py --session path/to/session --with-audio \
  --export-html --export-svg --out out/
```

Outputs (`--out DIR`):
- `scene.json` — `simir.viz.scene/0.1`: rows (lanes/SIMD/memory/device/trap/function/dialect/graph),
  spans, edges, sampling/drop accounting, `limits`, `degraded`, `accessibility`, legend.
- `transport.json` — `simir.transport.state/0.2`: session/mode/tempo/fps/ppqn, playhead
  `{seq,tick,ms,frame}`, loop/speed/muted/solo/viewport and allowed `actions`.
- `frames.jsonl` — `simir.viz.frame/0.1` keyframe (frame 0) + deterministic add/remove deltas,
  bounded by `--max-frames`.
- `manifest.json` — `simir.viz.manifest/0.1` summary, scene SHA-256, sources, degraded flags.
- `audio.jsonl` with `--with-audio` — `simir.sonify.stream/0.1` aligned to same tick/ms.
- optional `viewer.html` (`--export-html`) and `timeline.svg` (`--export-svg`).
- errors are structured JSON on stderr (`simir.viz.error/0.1` with `code/message/hint`).

## Contracts and limits

- One transport: `seq -> tick` (diagnostic `tick=seq`; artistic `(seq//16)*120`),
  `tick -> ms = tick*60000/(tempo*480)`, `frame = tick*tempo*fps/(60*480)`; audio uses the same
  mapping via `tools/sonify --stream`.
- HCI actions: `play/pause/seek_seq/seek_ms/seek_frame/set_loop/clear_loop/set_speed/mute/
  unmute/set_solo/set_viewport` validated in `Transport`; frontend scheduler/lookahead and
  workspace persistence remain v0.7.2 (TOOL-07).
- LOD/backpressure: `--seq-from/--seq-to`, `--max-rows`, `--max-spans` with deterministic
  stride/truncation and explicit `sampled`/`dropped`/`stride` metadata; raw evidence remains
  complete via `source_seq` and is never replaced by scene/frame output.
- Available data: TraceRecord lanes/SIMD chords/memory/device/trap, dialect labels, static
  access-derived edges, optional graph JSON (nodes/edges). Missing per-cycle pipeline stages,
  runtime routing decisions and Transformer node mappings are marked `degraded`/`unavailable`
  in `scene.degraded` rather than fabricated.
- Offline export: HTML is a dependency-free viewer shell, SVG a deterministic timeline; codec
  export (ffmpeg/WebCodecs) and rendered browser interaction are v0.7.2 frontend scope.

## Verification

```sh
python3 tools/viz/test_viz_stream.py -v
bash scripts/check-viz.sh
```

6 tests cover scene rows/edges/determinism, explicit LOD/window/drop flags, frame keyframe/delta
reconstruction, audio/transport ms alignment, transport action validation/errors and offline
HTML/SVG export.
