# Offline calibration dataset, scorer, and op-graph adapter

Purpose: deterministic offline calibration over pinned GEM5 reference reports and a
separate timing/op-graph dialect for workload features. The tooling exchanges JSON files
with the repository, is stdlib-only, never links into `simir`, and never runs in the guest
or timing path (ADR 0026, ADR 0043). It produces ranking inputs only: scores are never
timing evidence rows, gates, or releases, and every record carries
`runtime_inference: false`.

## Tools

| Tool | Role |
|---|---|
| [calibration.py](../../tools/calib/calibration.py) | `build` deterministic JSONL dataset from pinned GEM5 harness reports plus static provenance; `score` exact-rational scoring; `replay` identity check |
| [opgraph.py](../../tools/calib/opgraph.py) | Optional offline IREE export (`iree-dispatch-export-v1`) projection into a `timing-opgraph` graph document; clean SKIP when no export data is present |
| [test_calibration.py](../../tools/calib/test_calibration.py) | Hermetic tests for dataset determinism, provenance, scoring/replay identity, fail-closed schemas, export projection, and SKIP behavior |
| `timing/schema/opgraph.rs` | Typed `OpGraphIr` dialect schema (`timing-opgraph` 1.0) with verification and deterministic rendering (`cargo test -p timing`) |

## Dataset row and provenance schemas

`calibration.py build --report R ...` writes one canonical sorted-key JSON object per line
with schema `simir-calibration-row-v1`:

| Field group | Contents |
|---|---|
| Keys | `row_id` = `trace_sha256:config_hash[:16]`; `workload_key` = `trace_sha256`; `config_hash` = sha256 of the pinned config/tool/bound record |
| `traces` | `elf_sha256`, `trace_sha256`, `replay_sha256` |
| `tools` | `simir_version`, `gem5_version`, `gem5_pinned_config_sha256`, source `report_sha256` |
| `simir` | cycles, instructions, traps, ipc, cpi, stall counters, per-level cache outcomes (`accesses`, `hits`, `misses`, `evictions`, `writebacks`, `hit_rate`, `miss_rate`) and totals (`accesses`, `latency_cycles`, `average_latency`) |
| `gem5` | cycles, instructions, ipc, ticks, per-level accesses/misses with derived hits and rates; fields the reference report does not carry stay explicit `null` |
| `deltas` | cycle/instruction/ipc deltas and percentages, per-level miss-count deltas |
| `capture` | step/instruction bounds and host identity |
| Flags | `runtime_inference: false` |

The provenance record (`simir-calibration-provenance-v1`) stores the dataset sha256, row
count, sorted row ids, and sorted `{role, sha256}` input hashes (no paths, no host clock).
Duplicate row ids fail closed.

## Scorer and replay

Weights are an external JSON document (`simir-calibration-weights-v1`) carrying
`scorer_version: calib-scorer-v1`, a non-negative integer `seed`, and a
`weights` map over the supported terms `cycles`, `ipc`, `miss_l1i`, `miss_l1d`, and
`miss_l2` (at least one positive). Scores use exact rational arithmetic: each row term is a
normalized absolute relative difference, the row score is the weighted mean over available
terms, and the overall score is the equal-weight row mean. The score record
(`simir-calibration-score-v1`) carries `score` (6-decimal float), `score_exact` (rational),
per-row exact terms, `seed`, `dataset_sha256`, `weights_sha256`, and
`runtime_inference: false`.

`calibration.py replay --dataset D --weights W --score S` recomputes the score record and
fails closed (exit 2) unless the canonical JSON documents are identical; an identical
replay prints `[calib] replay OK identical score=...`. Raw datasets, weights, and score
captures stay under gitignored `evidence/log/perf/calib/`.

## Accepted calibration rows

Reproduce with three pinned 50,000-instruction GEM5 reports (spin, mem_loop, working_set)
and an external weights file (`cycles` 1.0, `ipc` 1.0, `miss_l1i`/`miss_l1d`/`miss_l2` 0.5,
`seed` 7):

```sh
source scripts/env.sh
python3 tools/calib/calibration.py build \
  --report evidence/log/gem5/spin/report.json \
  --report evidence/log/gem5/mem_loop/report.json \
  --report evidence/log/gem5/working_set/report.json \
  --out evidence/log/perf/calib/dataset.jsonl \
  --provenance evidence/log/perf/calib/provenance.json
python3 tools/calib/calibration.py score \
  --dataset evidence/log/perf/calib/dataset.jsonl \
  --weights evidence/log/perf/calib/weights.json \
  --out evidence/log/perf/calib/score.json
python3 tools/calib/calibration.py replay \
  --dataset evidence/log/perf/calib/dataset.jsonl \
  --weights evidence/log/perf/calib/weights.json \
  --score evidence/log/perf/calib/score.json
```

Pinned capture:

| Row (trace sha256 prefix) | Guest | simIR / GEM5 cycles | IPC delta | Row score |
|---|---|---:|---:|---:|
| ca7cdb49298aca6a | spin | 100,130 / 50,081 | +99.92% | 0.499668 |
| 28cae22ff4424c80 | mem_loop | 75,258 / 75,142 | +0.15% | 0.000873 |
| 1776ba8ceafd08ec | working_set | 271,972 / 55,085 | +393.85% | 1.429106 |

Dataset sha256 `bf17a3a4eba41c89f4be1377e1bdf09a33b40c6daeaca93f9fef705ef84c3f53`,
weights sha256 `7417d68e481ae66ad7fb32cc5fb5603540f3829c0897e5c737866daf6a0118b2`,
overall score `0.643216`; replay verified identical. Changing a report, weight, or scorer
version requires a new capture; existing rows are never edited.

## Op-graph dialect and IREE adapter

`OpGraphIr` ([opgraph.rs](../../src/rust/timing/schema/opgraph.rs)) is a separate typed
schedule/resource schema with dialect `timing-opgraph` version `1.0`: named op nodes over
the timing operation classes with occurrence counts, typed dependency edges
(`data`/`control`/`resource`) with positive distances, and exact-integer feature columns
(`count`, `cycles`, `bytes`, `ppm`). Verification fails closed on wrong dialect/version,
duplicate ids/edges/feature names, dangling endpoints, self edges, zero distances, and
out-of-range ppm values; rendering is deterministic text that is never parsed back.

`opgraph.py export` reads a Tier 3 read-only IREE export file (`--iree-json` or
`SIM_IREE_EXPORT`) and writes a `simir-timing-opgraph-export-v1` document with the same
typed fields, the source sha256, and `runtime_inference: false`. IREE stays unlinked and
unvendored, its dispatch metadata enters only as feature columns, and its timestamps are
never treated as cycle truth. Absent export path or file prints `[opgraph] SKIP` and exits
0; malformed existing exports fail closed with exit 2.

`opgraph.py from-bundle --bundle DIR` validates the offline trace bundle (manifest/trace
digests, canonical bytes, contiguous `seq`, capability rules via
[bundle.py](../../tools/trace/bundle.py)) and projects `manifest.lowerings` into the same
`timing-opgraph` document: one `vector` node per fusion group with count equal to source
op count (or one node per dispatch without fusion), `data` edges for group output/input
name links at distance 1, count features (`dispatch_count`, `fusion_count`,
`fusion_op_count`, `routing_count`, `mapping_count`), source kind `trace-bundle-manifest`
carrying the manifest sha256, and `runtime_inference: false`. The legacy
`iree-dispatch-export-v1` path above is unchanged; invalid or missing bundles fail closed
with exit 2. Hermetic projection tests live in
[test_calibration.py](../../tools/calib/test_calibration.py).


`iree_baseline.py export --iree-json FILE --out DIR` is the optional stock-IREE
baseline producer pinned by ADR 0063: it reads an `iree-lowering-export-v1` snapshot and
writes canonical `manifest.json`/`trace.jsonl` (fusion decisions plus
`mma.issue`/`mma.complete` events) for the validator/replay adapter above. Stdlib only
and env-gated like the adapter below (`--iree-json` or `SIM_IREE_EXPORT`); absent
argument, missing file prints `[trace] export SKIP` and exits 0, malformed existing
exports fail closed with exit 2 and write nothing. The pinned baseline snapshot lives in
[stock-iree-export.json](../../tools/trace/fixtures/stock-iree-export.json) with
hermetic tests in [test_iree_baseline.py](../../tools/trace/test_iree_baseline.py);
repeated runs yield byte-identical manifest/trace digests and `feedback.json`.

## COV-14 stock-IREE workload pipeline

`cov14.py run --out DIR` is the optional real-tool pipeline runner for the pinned
[workloads.json](../../tools/trace/workloads/workloads.json) AI/NN/RL set (dev/debug/demo
tiers): host compile and `iree-run-module` golden capture, RISC-V RVV compile with
executable dumps, export derivation, ADR 0064 bundle build/replay, and deterministic
`suite.json`/`record.json`/`feedback.json` emission. It is env-gated
(`SIM_IREE_COMPILE`/`SIM_IREE_RUN_MODULE` or PATH), SKIPs cleanly when absent, and fails
closed before writing on any compile/run/validation error.

`ame_reference.py --out DIR` re-runs the `ame_gemm_epilogue_pilot` GEMM/epilogue through a
recreated hand-encoded AME seed on an external NEMU AME checkout (`SIM_NEMU_BIN`,
`SIM_RISCV_CC`, `SIM_RISCV_LD`, `SIM_RISCV_OBJCOPY`, `SIM_COV14_GOLDEN`) and records the
byte-exact golden match. Hermetic tests live in
[test_cov14.py](../../tools/trace/test_cov14.py) and
[test_ame_reference.py](../../tools/trace/test_ame_reference.py); pins, digests, and the
repeated-run evidence are in the
[COV-14 closure record](../audits/2026-12-30-cov14-stock-iree-workload-pipeline.md).
