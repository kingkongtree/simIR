---
kind: doc
audience: user maintainer
updated: 2026-12-27
---
# Performance baseline

This is the canonical capture-schema and record location for the performance optimization
track. The measured release baseline is in [README.md](README.md) (cost KPIs in
[kpis.md](kpis.md), boot gates in [boot.md](boot.md), host profiles in [profile.md](profile.md),
and timing rows in [timing.md](timing.md)). Optimization-track captures append baseline rows
here using the schema below so every tier comparison references one identity and one workload.
The frozen machine-readable capture is [baseline-capture.json](baseline-capture.json).

## Tier contract

The two-axis accuracy × speed contract is defined in [README.md](README.md) and
[ADR 0040](../adr/0040-two-axis-accuracy-speed-acceleration-model.md). Legacy tier names
`default` (L1), `semantic` (L2), and `fast` (L3) remain CLI aliases for
`reference+timing`, `semantic+timing`, and `relaxed+state`; new captures record the
resolved `accuracy`, `speed`, and leaf set. `relaxed` speed is explicit opt-in
speed-over-determinism, rejects timing and trace surfaces, and keeps state-bound checkpoint
and debug gdb after the cadence-independence audit.

## Capture identity

| Field | Required content |
|---|---|
| Build identity | `simctl --version` profile, artifact, and source fields |
| Tier | `default`, `semantic`, or `fast` |
| Profile and board | ISA profile and board preset, including hart count |
| Workload | Guest path, Linux asset digests, or timing command with options |
| Host | CPU model, host OS, toolchain identifier, and load conditions |

## Metrics

| Metric | Definition |
|---|---|
| `steps` | Machine dispatches |
| `insts` | Retired instructions |
| `t_sim` | Guest-visible simulated time |
| `t_wall` | Host wall-clock time |
| `ns_per_dispatch` | Host nanoseconds per dispatch |
| `RTF` | `t_wall / t_sim` |
| `MIPS` | Retired million instructions per host second |
| `step_factor` | `steps / insts` |

The exact formulas and measurement conventions are defined in [kpis.md](kpis.md) and
[timing.md](timing.md). Deterministic timing rows use `TIMING_ROW`; simulator cost rows use
`PERF_ROW` and `PERF_SCALE`.

## Host-profile fields (optional; required for cycle-sampled rows)

| Field | Content |
|---|---|
| Capture method | Tool/sampler and command: release `perf` test (`--test perf`), `perf record -F 1999 -e cycles:u` (flat or LBR), or `perf stat -e cycles:u,instructions:u,branch-misses:u` |
| Area-share definition | Symbol-area mapping and inlining folds (see [profile.md](profile.md)); remaining symbols must be named or bounded |
| Host condition | CPU model/count, observed frequency, OS/kernel, perf/toolchain identifier, load average and co-running jobs |
| Slice boundary | Cold start or checkpoint path/digest plus start/end steps; checkpoint bytes and save/restore times when restored |
| Known biases | Sampling skid/attribution, restored-checkpoint SHA-256 share, cold-vs-warm state, unavailable hardware events; cross-build reuse invalid |

## Capture automation

Capture, reporting, comparison, and one-click re-baseline live in
[perf.py](../../tools/perf/perf.py) (stdlib only),
[check-perf.sh](../../scripts/check-perf.sh), and
[rebaseline-perf.sh](../../scripts/rebaseline-perf.sh). The capture command builds release
`simctl`, runs the selected suites, and records identity plus raw rows in this schema:

| Suite | Source | Rows |
|---|---|---|
| `derived` | `simctl/tests/perf.rs` derived Linux gate test | `PERF_ROW`, `PERF_SCALE` |
| `kpi` | ignored `simulator_cost_kpis` | `PERF_ROW` (two reps per invocation) |
| `scale` | ignored `smp_hart_count_scaling` | `PERF_ROW`, `PERF_SCALE` |
| `timing` | `simctl/tests/timing.rs` | `TIMING_ROW` |
| `semantic` | ignored `semantic_tier_kpis` | `PERF_ROW` with tier `semantic` |
| `fast` (optional, not in default capture) | ignored `l3_fast_tier_kpis` | `PERF_ROW`, `PERF_BOOT` with tier `fast` (throughput-only) |
| `direct` / `direct_baseline` (optional, not in default capture) | ignored `direct_memory_kpis` / `direct_memory_baseline_kpis` | `PERF_ROW` shared-RAM rows with tier `semantic` / `default` |
| host-side leaf evidence (optional, not in default capture) | ignored `semantic_fusion_kpis`, `boot_scan_gate_kpis`, `direct_bulk_kpis`, `parallel_batch_kpis`, `checkpoint_kpis` | `PERF_ROW` rows in [kpis.md](kpis.md) |

Capture runs two invocations per suite by default. Deterministic fields (`steps`, `traps`,
`insts`, `sim_ms`, `step_factor`, timing rows, scaling ratios, and any recorded markers)
must match exactly across repetitions. Host metrics are bounded per row group by the
declared noise bound (default 5 percent, matching the sub-second host variance in
[kpis.md](kpis.md)). The capture JSON records each group's minimum, maximum, median, delta,
and delta percent, and the command exits non-zero when the bound is exceeded. The legacy
Linux 6.6 phased-boot suite (`boot`/`linux_boot_phased_harts_N`) was retired in the
2026-12-26 baseline reset; Linux 7.3 boot gates remain cached external evidence in
[boot.md](boot.md).

The report command renders a Markdown summary and a JSON summary from a capture. Both carry
the build, tier, profile, board, and host identity, and the JSON summary keeps every raw
capture row so published rows are traceable to one capture. The compare command and
`scripts/check-perf.sh [candidate.json]` compare a candidate capture with the frozen
baseline. Deterministic rows and any recorded markers must match exactly. Host metrics must stay
within the declared regression threshold (default 10 percent) when the host identity
matches; a host mismatch skips the host metric gate while still checking deterministic
rows. Missing candidate or baseline files skip cleanly with exit 0.

The capture JSON top-level fields are `schema` (1), `captured_at`, `suites`, `reps`,
`build` (`version`, `profile`, `artifact`, `source`), `tier`, `profile`, `board`, `host`
(`cpu_model`, `logical_cpus`, `os`, `kernel`, `load_average`, `freq_mhz`, `toolchain`),
`thresholds` (`noise_bound_pct`, `regression_pct`), `noise` (`bound_pct`, `within_bound`,
`groups`), `rows` (each with `kind`, `suite`, `workload`, `harts`, `board`, `profile`,
`tier`, `fields`, `metrics`, `deterministic`, `host_metrics`, `raw`), `markers`, and
`skipped`.

## Frozen baseline

[baseline-capture.json](baseline-capture.json) is the frozen capture for the default suites
(`derived`, `kpi`, `scale`, `timing`, `semantic`) with two repetitions per suite. It records
the build, profile, board, tier, host, thresholds, noise bounds, and raw rows. The current
file includes both L1 `default` and L2 `semantic` rows; earlier capture rows remain in the
record table and [kpis.md](kpis.md). The optional `fast` suite is captured separately for
L3 throughput evidence (`python3 tools/perf/perf.py capture --suite fast --out ...`) and is
not part of the frozen deterministic comparison input. The Markdown baseline pages remain
the human-readable record; this file is the machine-readable comparison input.

## Drift review workflow

1. Capture the candidate: `python3 tools/perf/perf.py capture --out .stage/perf/candidate.json`.
2. Run the optional gate: `scripts/check-perf.sh .stage/perf/candidate.json`. Investigate
   any deterministic mismatch, noise breach, or host metric breach before continuing.
3. Render the report: `python3 tools/perf/perf.py report --capture .stage/perf/candidate.json
   --markdown-out .stage/perf/summary.md --json-out .stage/perf/summary.json`.
4. Append before/after rows to the table below and update the matching baseline page
   ([kpis.md](kpis.md), [boot.md](boot.md), [profile.md](profile.md), or
   [timing.md](timing.md)) in the same change. Historical rows stay append-only.
5. After accepting the change, update the frozen baseline in one step:
   - `scripts/rebaseline-perf.sh --from .stage/perf/candidate.json` adopts the accepted
     capture atomically; or
   - `scripts/rebaseline-perf.sh` recaptures the default suites on the baseline host.
   Both commands refuse a capture whose host noise exceeds the bound, leave the existing
   baseline untouched on failure, clean temporary files, and atomically replace
   [baseline-capture.json](baseline-capture.json). Rerun `scripts/check-perf.sh` and
   `scripts/check.sh` afterwards.

Every accepted optimization has before/after rows and a release-doc update in the same
change. Captures are host- and build-specific; never compare wall metrics across hosts or
builds without a paired capture. The R2 Linux workload matrix and its two-axis consistency
rows are recorded in [workloads.md](workloads.md); R3/R5 coverage is tracked in
[README.md](README.md#workload-coverage-roadmap-r2r3r5).

## Baseline records

The table below records measured baselines and optimization-track candidates. Each row uses
the identity and metrics above and links the matching command and evidence report; historical
rows remain append-only when a re-baseline is recorded.

| Capture | Tier | Build identity | Workload | `ns_per_dispatch` | `RTF` | `MIPS` | Report |
|---|---|---|---|---|---|---|---|
| 2026-12-26 KPI spin re-capture | `default` | release profile; build/source from `simctl --version` (2026-12-26 tree); Xeon Gold 6133 2.50 GHz, 80 CPUs, Ubuntu 7.0.0-48, ~2.77 GHz, load ~0.4-0.5 | `virt` spin, 2M dispatches, two warmed reps | `602.3 / 603.2` | `6.02 / 6.03` | `1.660 / 1.658` | [kpis.md](kpis.md) |
| 2026-12-26 KPI mem_loop re-capture | `default` | same build and host as above | `virt` mem_loop, 2M dispatches, two warmed reps | `694.0 / 693.9` | `6.94` | `1.441` | [kpis.md](kpis.md) |
| 2026-12-26 pre-L1 frozen baseline capture | `default` | release profile; build/source from `simctl --version`; Xeon Gold 6133 2.50 GHz, 80 CPUs, Ubuntu 26.04.1 LTS, load ~1.1 | derived, kpi, scale, timing suites, two reps each; spin and mem_loop 2M-dispatch medians | `600.5 / 694.1` | `6.005 / 6.941` | `1.665 / 1.441` | [kpis.md](kpis.md) |
| PERF-02 L1 spin before -> after | `default` | pre-L1 frozen capture -> L1 release build with `x86-64-v3` host codegen; same host | `virt` spin, 2M dispatches, paired capture, two reps | `600.5 -> 432.0` | `6.005 -> 4.320` | `1.665 -> 2.315` | [kpis.md](kpis.md) |
| PERF-02 L1 mem_loop before -> after | `default` | same | `virt` mem_loop, 2M dispatches, paired capture, two reps | `694.1 -> 506.6` | `6.941 -> 5.066` | `1.441 -> 1.974` | [kpis.md](kpis.md) |
| 2026-12-26 frozen L1 baseline capture | `default` | release profile with `x86-64-v3` host codegen; build/source from `simctl --version`; same host | derived, kpi, scale, timing suites, two reps each; spin and mem_loop 2M-dispatch medians | `432.0 / 506.6` | `4.320 / 5.066` | `2.315 / 1.974` | [kpis.md](kpis.md) |
| PERF-03 L2 semantic spin before -> after | `semantic` | L1 frozen capture -> L2 semantic leaf capture; same host | `virt` spin, 2M dispatches, paired capture, two reps | `432.0 -> 355.0` | `4.320 -> 3.550` | `2.315 -> 2.816` | [kpis.md](kpis.md) |
| PERF-03 L2 semantic mem_loop before -> after | `semantic` | same | `virt` mem_loop, 2M dispatches, paired capture, two reps | `506.6 -> 426.9` | `5.066 -> 4.269` | `1.974 -> 2.343` | [kpis.md](kpis.md) |
| 2026-12-26 frozen L2 baseline capture | `default` + `semantic` | release profile with `x86-64-v3` host codegen; build/source from `simctl --version`; same host | derived, kpi, scale, timing, semantic suites, two reps each; default and semantic spin/mem_loop medians | `437.9 / 514.2` (L1); `355.0 / 426.9` (L2) | `4.380 / 5.142` (L1); `3.550 / 4.269` (L2) | `2.284 / 1.945` (L1); `2.816 / 2.343` (L2) | [baseline-capture.json](baseline-capture.json) |
| PERF-04 L3 fast wfi_idle 1 hart | `fast` (L1/L2 paired) | release profile with `x86-64-v3` host codegen; same host; `fast` suite + `l3_idle_baseline_kpis`; throughput only | `virt` tight `wfi; j wfi`, 2M dispatches, two reps | `446.8 / 364.6 -> 0.300` | `4.468 / 3.646 -> 0.003` | `2.238 / 2.743 -> 3543` | [kpis.md](kpis.md) |
| PERF-04 L3 fast wfi_idle 4 harts | `fast` (L1/L2 paired) | same | `virt` 4-hart tight `wfi; j wfi`, 2M dispatches, two reps | `452.3 / 372.3 -> 1.400` | `4.523 / 3.723 -> 0.014` | `2.211 / 2.686 -> 706` | [kpis.md](kpis.md) |
| PERF-04 L3 fast boot_idle | `fast` (L1/L2 paired) | same | synthetic `BootMachine` firmware tight `wfi; j wfi`, 2M dispatches, two reps | `459.7 / 378.4 -> 0.300` | `4.597 / 3.784 -> 0.003` | `2.175 / 2.643 -> 3529` | [kpis.md](kpis.md) |
| PERF-04 L3 fast non-idle rows | `fast` (L2 paired) | same | `virt` spin/mem_loop 1 and 4 harts, 2M dispatches, two reps | `363.2 / 434.2` (1h); `372.3 / 443.4` (4h); L2 `361.7 / 434.3` (1h) | `3.632 / 4.342` (1h); `3.723 / 4.434` (4h) | `2.754 / 2.303` (1h); `2.686 / 2.255` (4h) | [kpis.md](kpis.md) |
| PERF-05 A1 direct-memory shared rows | `semantic` (default paired) | release profile with `x86-64-v3` host codegen; same host; `direct` + `direct_baseline` suites | `virt-full` 1 MiB shared RAM, spin/mem_loop, 2M dispatches, two reps | `894.8 / 986.4` (L1); `887.1 / 952.9` (L2 direct) | `8.948 / 9.864` (L1); `8.871 / 9.529` (L2) | `1.118 / 1.014` (L1); `1.127 / 1.049` (L2) | [kpis.md](kpis.md) |
| PERF-07 L2 IR/dialect fusion observed rows | `semantic` (default paired) | release profile; same host; `semantic_fusion_kpis`; observed sink; not frozen baseline | `virt` spin/mem_loop observed, 500k dispatches, two reps | `573.9 / 674.7` (L1); `471.7 / 567.5` (L2 fusion) | `5.739 / 6.747`; `4.717 / 5.675` | `1.742 / 1.482`; `2.120 / 1.762` | [kpis.md](kpis.md) |
| PERF-07 L1 boot scan gate | `default` | release profile; same host; `boot_scan_gate_kpis`; UART length helper fixture | idle UART length gate, 2M checks, two reps | `13.4-20.2 -> 1.8` ns/check | `—` | `—` | [kpis.md](kpis.md) |
| PERF-07 L2 direct bulk transfer | `semantic` (default paired) | release profile; same host; `direct_bulk_kpis`; 1 MiB shared RAM | 64 KiB read+write pair, 256 iterations, two reps | `15.6 ms -> 4.9 us` per pair | `—` | `—` | [kpis.md](kpis.md) |
| PERF-07 L3 parallel batch | `fast` | release profile; same host; `parallel_batch_kpis`; independent `Machine` jobs | 4 jobs x 500k dispatches, 1 vs 4 host threads, two reps | `406.5 -> 118.1` ns/dispatch | `4.065 -> 1.181` | `2.460 -> 8.470` | [kpis.md](kpis.md) |
| PERF-07 L1 checkpoint save/restore | `default` | release profile; same host; `checkpoint_kpis`; 16 MiB sparse RAM, two reps | save and restore of the same container, identical bytes | `126.3 ms -> 99.4 ms` (save); `92.7 -> 80.6 ms` (restore) | `—` | `—` | [kpis.md](kpis.md) |
| ACC-03 host-SIMD RVV SEW=32 loop | `semantic` (L1 paired) | release profile with `x86-64-v3` host codegen; same host; `host_simd_kpis`; AVX2 probe | `rvv` guest loop `vadd/vmul/vmacc` SEW=32 LMUL=1, 2M dispatches, two reps | `677.5 / 678.0 -> 583.5 / 585.0` | `6.775 / 6.780 -> 5.835 / 5.850` | `1.476 / 1.475 -> 1.714 / 1.709` | [kpis.md](kpis.md) |
| ACC-03 host-SIMD INT8 32x32 GEMM | `semantic` (L1 paired) | same host; `host_simd_kpis`; AVX2 probe | `virt-accel` 32x32 INT8 `MatMul`, 2000 commands, two reps; output checksum identical | `1194738 / 1193721 -> 63259 / 63274` ns/command | `11947 / 11937 -> 633 / 633` | `—` | [kpis.md](kpis.md) |
| ACC-03 host-SIMD 8-lane VecMac | `semantic` (L1 paired) | same host; `host_simd_kpis`; AVX2 probe | `virt-accel` 8-lane `VecMac` Mac, 500k commands, two reps; output checksum identical | `545.7 / 546.3 -> 546.9 / 547.1` | `5.457 / 5.463 -> 5.469 / 5.471` | `1.832 / 1.830 -> 1.828 / 1.828` | [kpis.md](kpis.md) |
| ACC-04 SIMT device `simt_vec_mac` | `default` (device has no tier switch) | release profile with `x86-64-v3` host codegen; same host; `simt_kpis`; golden checksum asserted | direct `SimtDevice`, 500k `Run VecMac` commands, queue-depth batches, two reps | `1449.0 / 1448.7 ms` (`2898.0 / 2897.4 ns/cmd`) | `28.98 / 28.97` | `0.3451 / 0.3451` | [kpis.md](kpis.md) |
| ACC-04 SIMT device `simt_dot_reduce` | `default` | same host; `simt_kpis`; golden checksum asserted | direct `SimtDevice`, 500k `Run DotReduce` commands, queue-depth batches, two reps | `1257.8 / 1257.7 ms` (`2515.7 / 2515.3 ns/cmd`) | `25.16 / 25.15` | `0.3975 / 0.3976` | [kpis.md](kpis.md) |
| ACC-04 real Linux SIMT/SIMD gate | `default` + `semantic` (paired counters) | release profile; same host; `linux_simt_simd.rs`; Linux 6.12 Image + OpenSBI v1.9; `virt-simt-1g` rvv profile; single cold run per tier | initramfs `/init`: RVV Zve64x `vadd.vv` + SIMT mailbox `simt_warp8` via `/dev/mem`; QEMU SIMD-only oracle; identical L1/L2 logs | `152,365,494 steps / 2,888 traps`; wall `108.3 -> 97.5 s` (`710.8 -> 639.6 ns/dispatch`) | `7.11 -> 6.40` | `1.407 -> 1.563` | [boot.md](boot.md) |
| 2026-12-27 R2 Linux workload matrix | `reference`/`semantic`/`relaxed` | release profile; clang/LLD Linux 7.3 lean Image + OpenSBI v1.9 + ext4 base rootfs; same host; 15 parallel jobs | 5 workloads (`base`, `llama2-int8`, `isp-conv`, `crypto`, `kvm-guest`) × 3 combinations; steps, traps, and checksums identical across combinations | wall `146.3-176.2 s`; speedup `0.96-1.00x` vs reference; steps/traps identical | `—` | `—` | [workloads.md](workloads.md) |
