# Offline DSE loop, O3 reference rows, and plugin skip

Purpose: offline design-space exploration over typed timing candidates with deterministic
surrogate ranking, parallel exact simIR replay, pinned GEM5 `RiscvO3CPU` reference rows,
admission backed by measured rows, and an env-located external plugin contract with clean
SKIP. Everything here is file/CLI tooling outside `simir`: no runtime inference, no plugin
ABI, no external Cargo/Python dependency, and surrogate predictions are never evidence,
gates, or releases (ADR 0026, ADR 0043, ADR 0045).

## Tools

| Tool | Role |
|---|---|
| [dse.py](../../tools/dse/dse.py) | `grid` typed candidates; `features` typed feature rows (+ optional op-graph); `score`/`replay` exact-rational surrogate; `search` staged grid + active neighbors + parallel exact replay archive/Pareto; `admit` measured-row admission; `plugin` env-located external proposal with clean SKIP |
| [test_dse.py](../../tools/dse/test_dse.py) | Hermetic fake-simir/fake-plugin tests for determinism, replay identity, finite grid/neighbor search, mapping, admission denial, rejected-dimension fail-closed, and plugin SKIP/failure |
| [gem5_pinned_o3.py](../../tools/gem5/gem5_pinned_o3.py) | Pinned `RiscvO3CPU` SE preset (same classic cache hierarchy/memory/instruction bound as `gem5_pinned.py`) |
| [gem5_harness.py](../../tools/gem5/gem5_harness.py) `--cpu o3` | Selects the O3 preset and records `cpu_preset` plus its own config sha256 as a separate provenance identity |
| [candidate.rs](../../src/rust/timing/schema/candidate.rs) | Typed `CandidateIr` admit/validation and static named timing profiles |

## Reproduction

```sh
source scripts/env.sh
python3 tools/calib/calibration.py build \
  --report evidence/log/gem5/spin/report.json \
  --report evidence/log/gem5/mem_loop/report.json \
  --report evidence/log/gem5/working_set/report.json \
  --out evidence/log/perf/calib/dataset.jsonl
python3 tools/perf/option_matrix.py timing --programs working_set --configs default --reps 1 \
  --raw-dir evidence/log/dse/raw --out evidence/log/dse/raw/seed.json
python3 tools/dse/dse.py grid --out evidence/log/dse/candidates.json
python3 tools/dse/dse.py features --dataset evidence/log/perf/calib/dataset.jsonl \
  --out evidence/log/dse/features.json
python3 tools/dse/dse.py search --features evidence/log/dse/features.json \
  --weights evidence/log/dse/weights.json \
  --elf evidence/log/dse/raw/programs/working_set.elf --max-steps 200000 \
  --top-k 4 --rounds 2 --jobs 8 --out evidence/log/dse/search
python3 tools/dse/dse.py plugin --features evidence/log/dse/features.json \
  --weights evidence/log/dse/weights.json --out evidence/log/dse/plugin-skip.json
python3 tools/dse/dse.py admit --candidates-file evidence/log/dse/candidates.json \
  --name prefetch-nextline --archive evidence/log/dse/search/archive.json \
  --out evidence/log/dse/admission-prefetch-nextline.json
python3 tools/gem5/gem5_harness.py --gem5 /path/to/gem5.opt --simir target/release/simir \
  --elf evidence/log/dse/raw/programs/mem_loop.elf --max-steps 2000 --cpu o3 \
  --out-dir evidence/log/gem5-o3/mem_loop --report evidence/log/gem5-o3/mem_loop/report.json
```

Raw weights (`simir-dse-weights-v1`, `scorer_version: dse-surrogate-v1`, `seed: 11`,
weights prefetch 0.5 / latency 1.0 / mshr 0.25 / queue 0.1 / hazards 0.2, sha256 prefix
b90cab3c8f6538c7) and archives stay under gitignored `evidence/log/dse/`.

## Pinned DSE search rows (200,000 dispatches, `working_set`)

| Candidate | Measured cycles | IPC | Exact replay | Pareto config cost |
|---|---:|---:|---|---:|
| default | 721,972 | 0.2770 | yes | 0 |
| prefetch-nextline | 635,956 | 0.3145 | yes | 24 |
| prefetch-nextline-deg4 | 617,404 | 0.3239 | yes | 48 |
| prefetch-nextline-deg8 | 607,164 | 0.3294 | yes | 96 |

Search ran 2 rounds (10-candidate grid, surrogate top-4 pre-filter, active degree
neighbors from the best measured nodes), evaluated 7 candidates in parallel with exact
simIR replay, and recorded deterministic candidate-hash to measured-row-id mapping
(`archive.json` sha256 prefix 140c3f321e74f7ef, features sha256 prefix
7944a7d8fab874b0, base row ddf7064ba830bc5b). `prefetch-nextline` was admitted from
measured row 7683410e7d842435 (candidate hash 8e92c1cf0fe912de); an unmeasured
candidate fails admission closed. Surrogate replay verified identical ranking and
predictions; all records carry `runtime_inference: false`.

## Pinned GEM5 O3 reference rows (2,000 dispatches)

| Guest | simIR cycles | GEM5 O3 cycles | simIR IPC | GEM5 O3 IPC | IPC delta | Trace sha256 prefix |
|---|---:|---:|---:|---:|---:|---|
| mem_loop | 3,258 | 2,150 | 0.6139 | 0.930233 | +51.5% | f24753eae608209c |
| working_set | 45,753 | 2,400 | 0.0437 | 0.833333 | +1806.9% | e487d58d010f3af4 |

Preset provenance: `cpu_preset=RiscvO3CPU`, `gem5 version 26.0.0.0`,
`gem5_pinned_config_sha256=8514daf9defb74de...`, ELF prefixes 06975f1cf0e2532d /
a1be14b45ab42df3; both rows matched instruction counts. These are delta-only reference
rows from a measured O3 model, not a cycle oracle; simIR's default 5-stage rows have no
prefetcher or O3 speculation while GEM5's classic caches keep default stride prefetching,
so large working-set gaps are expected.

## Profiles and plugin contract

Named profiles: `default` (identical to `TimingConfig::default()`), `prefetch-nextline`,
`prefetch-stride-4`, `pinned-gem5-classic`. A non-default `--timing-profile NAME` requires
accuracy `timing` (rejected under relaxed/native/state), resolves to static typed
parameters, and cannot be combined with individual timing-model flags; `--print-config`
reports the profile name. Verified rows: `prefetch-nextline` reproduces the admitted
635,956-cycle row, and `pinned-gem5-classic` maps the pinned GEM5 parameter set (L1
response 1, MSHRs 16/20, L2 4-way tag/data 10 response 1 MSHRs 20/12, stride degree 4
`on_miss=false`, `on_inst=false`).

`dse.py plugin propose` locates an executable from `--plugin` or `SIM_AI_PLUGIN`; absent
path prints `[dse] plugin SKIP` and exits 0 (verified capture:
`evidence/log/dse/plugin-skip.json` is not written). Present plugins receive a
`simir-dse-plugin-request-v1` JSON file and must write a
`simir-dse-plugin-proposal-v1` JSON file with `runtime_inference: false` and validated
candidates; malformed output or nonzero exit fails closed with exit 2. Plugin candidates
still require exact replay and admission; no plugin is ever linked or called from `simir`.
Optional op-graph features (`features --opgraph FILE`) validate the Tier 3 read-only
`timing-opgraph` document and skip cleanly when none is supplied.
