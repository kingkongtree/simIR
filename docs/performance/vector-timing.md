# RVV vector timing reference rows

Purpose: extend the pinned GEM5 reference harness to RVV 1.0 and compare simIR vector
timing/queue-ROB rows against an open out-of-order vector reference model. These are
measured delta-only reference rows, not a cycle oracle; absent GEM5 stays a clean SKIP.
All tooling is offline stdlib Python, uses no external Cargo dependency or runtime
inference, and leaves default timing rows byte-identical.

## Tools

| Tool | Role |
|---|---|
| [vector_bench.py](../../tools/gem5/vector_bench.py) | Deterministic tiny RV64 ELFs with RVV machine words (no assembler): `vec_alu` (vadd/vmul/vmacc), `vec_mem` (vle32/vse32 stream), `vec_fp` (vfadd/vfmul/vfmacc) |
| [gem5_pinned_rvv.py](../../tools/gem5/gem5_pinned_rvv.py) | Pinned GEM5 v26.0.0.0 `RiscvO3CPU` RVV preset: RVA23S64, VLEN=128, ELEN=64, same classic caches/memory as the scalar O3 preset |
| [vector_harness.py](../../tools/gem5/vector_harness.py) | Generates the ELFs, runs simIR `timing --queue` and pinned GEM5 RVV O3, parses vector issue-queue/ROB activity and occupancy, writes report JSON/Markdown, and SKIPs cleanly without GEM5 |
| [test_gem5_harness.py](../../tools/gem5/test_gem5_harness.py) | Hermetic tests for deterministic vector ELFs, equal-length setup variants, vector provenance hash, occupancy parsing, and SKIP/failure paths |
| [pipeline.rs](../../src/rust/timing/model/pipeline.rs) | Accepts multiple load/store data events from one vector memory instruction while keeping exact single-access validation for scalar instructions |

Both the simIR and GEM5 guests run 4000 instructions. The simIR variant enables
`mstatus.VS` (and `FS` for FP) in Machine mode; the GEM5 variant replaces those setup CSR
writes with length-matched NOPs because GEM5 RISC-V SE runs the process in user mode.
The steady-state vector loops are identical, so fixed-step runs compare equal instruction
counts.

## Reproduction

```sh
source scripts/env.sh
cargo build --release -p simctl
python3 tools/gem5/vector_harness.py \
  --gem5 /path/to/gem5.opt --simir target/release/simir \
  --out-dir evidence/log/gem5-vector/out --max-steps 4000 \
  --report evidence/log/gem5-vector/report.json \
  --markdown evidence/log/gem5-vector/report.md
```

Raw capture stays under gitignored `evidence/log/gem5-vector/`. Across the three 4000-step
kernels instructions matched (`4000` each), simIR queue-model peaks were recorded
(`rob_peak` 8-10, `uq_peak` 9-16), and GEM5 vector stats were parsed from pinned stdlib
object keys (see report `gem5_stat_keys`).

## Pinned rows (4000 dispatches)

| Kernel | Profile | simIR cycles | simIR queue cycles | GEM5 cycles | simIR IPC | GEM5 IPC | IPC delta | simIR ROB peak | GEM5 numVecInsts | GEM5 vecIQ reads/writes/wakeups | simIR wall (s) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|
| vec_alu | rvv | 9158 | 23554 | 3246 | 0.4368 | 1.232286 | 182.117% | 8 | 1280 | 2602/1322/1299 | 0.0138 |
| vec_mem | rvv | 11846 | 22393 | 2478 | 0.3377 | 1.614205 | 378.0% | 10 | 2048 | 4128/2120/2053 | 0.0334 |
| vec_fp | rvv-fp | 10308 | 22399 | 2478 | 0.388 | 1.614205 | 316.032% | 10 | 2048 | 4131/2120/2054 | 0.0337 |

Provenance: `cpu_preset=RiscvO3CPU+RVV`,
`gem5_pinned_config_sha256=72dbadbd77195c82...`,
`vector_bench_sha256=f52240b96ab6f955...`, GEM5 version 26.0.0.0, host 80 logical CPUs.
The vector preset is a separate provenance identity from the scalar timing-simple and O3
presets; the config hash is computed from the pinned file and fails closed if it changes
without re-capturing rows.

## Tolerances and limits

- GEM5 RVV 1.0 O3 has deeper/out-of-order resources, no branch mispredict model for the
  trivial loop and default stride prefetch behavior; simIR's default 5-stage and queue
  models do not model RVV vector registers or chaining, so large IPC deltas are expected
  and rows are calibration deltas rather than cycle truth.
- simIR occupancy rows are queue-model peaks over a vector-only stream; GEM5 rows are
  vector issue-queue and ROB activity counters (`numVecInsts`, `vecInstQueue*`,
  `vecAluAccesses`, `rob.*`). Both row sets are recorded with their exact stat keys.
- Vector FP rows require the `rvv-fp` profile (Zve64x plus V); integer vector rows use
  `rvv` (Zve64x). Absent GEM5 or an explicit missing path prints `[gem5-vector] SKIP` and
  exits 0; malformed stats/tool errors exit nonzero.
