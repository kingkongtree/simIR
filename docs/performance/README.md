---
kind: doc
audience: user maintainer
updated: 2026-12-27
---
# Performance optimization baseline

This directory is the baseline home for the performance optimization track. It owns the
current R2 baseline data, the acceleration-tier contracts, the option-selection guide, the
workload coverage evidence, and the baseline-capture schema. The CLI option surface is
defined in [CLI.md §2](../CLI.md#2-profiles-and-boards).

## Current measured baseline

- [r2-baseline.md](r2-baseline.md) and [r2-baseline.json](r2-baseline.json) — latest
  3-repetition R2 Linux workload baseline for tracking R3 speed impact on the same host.
- [boot-baselines.md](boot-baselines.md) and [boot-baselines.json](boot-baselines.json) —
  four standardized real-Linux boot dimensions (most accurate, sweet spot, most
  aggressive, most complex) with explicit pass criteria.
- [option-matrix.md](option-matrix.md) — 3-repetition controlled acceleration and timing
  option matrices with quantitative deltas and anomaly notes.
- [selection-guide.md](selection-guide.md) — scenario-based acceleration option selection
  guide and pitfalls.
- [coverage.md](coverage.md) — workload ISA/feature coverage report (real vs formal
  evidence) and weighted gap ranking; summary in
  [ISA.md §8](../ISA.md#8-workload-coverage-and-completion-priority).
- [boot-gap-tests.md](boot-gap-tests.md) — supplementary Linux boot gap tests and
  quantifiable pass criteria.
- [affinity.md](affinity.md) — background + CPU-affinity supplementary verification.
- [cleanup.md](cleanup.md) — performance directory cleanup and structure verification.
- [workloads.md](workloads.md) — WORK-01 unified base, workload gates, and the R2
  workload × accuracy × speed baseline.
- [kpis.md](kpis.md) — simulator cost KPIs, single-hart/SMP rows, baseline drift, limits.
- [boot.md](boot.md) — Linux 7.3 boot baseline and gate summary.
- [profile.md](profile.md) — cycle-sampled host profile baseline and optimization
  decisions.
- [timing.md](timing.md) — deterministic timing model and directed experiment rows.
- [baseline.md](baseline.md) — capture schema and current frozen baseline records.

## Two-axis acceleration model

Acceleration is two independent words
([ADR 0040](../adr/0040-two-axis-accuracy-speed-acceleration-model.md)):

| Axis | Words | Contract |
|---|---|---|
| Accuracy | `timing` | Timing model, full trace, deterministic event order, checkpoint identity. |
| Accuracy | `events` | Deterministic event order, trace digests, checkpoint identity (no cycle timing claim). |
| Accuracy | `state` | Guest-visible architectural state, final output, checkpoint identity; relaxed cadence allowed. |
| Speed | `reference` | Default deterministic fast path (no optional leaves). |
| Speed | `semantic` | Bit-exact semantic-equivalent leaves: RAM page/IRQ caches, effects fusion, direct memory, host-SIMD. |
| Speed | `relaxed` | Adds WFI/idle fast-forward and independent-machine parallel batch; cadence relaxed. |
| Speed | `native` | Unavailable; `dbt` and `intra-machine-mt` stay spike-gated (ADR 0029). |

Omitted flags resolve to `reference+timing`; accuracy alone selects the fastest speed
preserving it, speed alone the strongest accuracy it supports, and impossible pairs fail
closed. There are no legacy aliases. `--accel`/`--no-accel` tune leaves individually; a
leaf whose minimum speed exceeds the current speed raises speed (lowering accuracy when
required) with a notice. Each command binds a surface (`timing` = `timing`, trace
export/dump = `events`, checkpoint/gdb = `state`); relaxed keeps checkpoint and gdb after
the cadence-independence audit and rejects timing and trace/dump.

`reference` includes the deterministic host fast paths: the BootMachine UART length growth
gate and single-allocation checkpoint serialization with unrolled SHA-256 compression
([ADR 0034](../adr/0034-l1-console-scan-and-checkpoint-fast-paths.md)). `semantic` enables
verified leaves in [machine/platform/accel.rs](../../src/rust/machine/platform/accel.rs),
[ir/fusion.rs](../../src/rust/ir/fusion.rs),
[machine/platform/direct.rs](../../src/rust/machine/platform/direct.rs) and the isolated
[hostsimd](../../src/rust/hostsimd/lib.rs) integer-kernel leaf (ADR 0028, ADR 0031, ADR 0032,
ADR 0038). `relaxed` uses the WFI/idle fast-forward leaf in
[machine/runtime/fast.rs](../../src/rust/machine/runtime/fast.rs) and the batch leaf in
[machine/runtime/parallel.rs](../../src/rust/machine/runtime/parallel.rs) (ADR 0033); it
relaxes platform tick sampling cadence and tight `wfi; j wfi` dispatch cadence while keeping
single-machine SMP cooperative. The options apply to `run`, `timing`, `boot`, and
`debug gdb`; they have no configuration-file keys.

## R2 baseline positioning and one-click capture

The local R2 baseline is a **same-host regression reference for R3 speed tracking**: it
records wall time, deterministic steps/traps/checksums, host identity, build identity, and
asset digests so an R3 candidate can be compared on the same host. It is not a cross-host
absolute performance claim. Capture it with one generalized command:

```sh
scripts/setup-toolchain.sh
scripts/r2-baseline.sh --reps 3 --jobs 8
# combined acceleration + coverage flow:
scripts/r2-baseline.sh --reps 3 --jobs 8 --full --with-coverage
```

`scripts/r2-baseline.sh` discovers tools through `scripts/env.sh` (`SIM_*` overrides or
PATH, no host-specific paths), loads `.stage/workload-env.sh` when present, requires
`SIM_LINUX_FW`, `SIM_LINUX_KERNEL`, and `SIM_WORKLOAD_ROOTFS`, and writes
[r2-baseline.json](r2-baseline.json) + [r2-baseline.md](r2-baseline.md). Optional coverage
runs write `coverage.json` + `coverage.md` in the same directory. External dependency
versions and install notes are in [REFERENCES.md](../REFERENCES.md) and
[setup-toolchain.sh](../../scripts/setup-toolchain.sh); no environment-specific hardcoded
path is required.

## Baseline capture schema

The capture schema and current frozen baseline records are in
[baseline.md](baseline.md). Capture automation, noise bounding, report generation,
one-click re-baseline, and the optional drift gate live in
[perf.py](../../tools/perf/perf.py), [check-perf.sh](../../scripts/check-perf.sh), and
[rebaseline-perf.sh](../../scripts/rebaseline-perf.sh); the frozen comparison input is
[baseline-capture.json](baseline-capture.json). Controlled option matrices live in
[option_matrix.py](../../tools/perf/option_matrix.py), boot baselines in
[boot_baselines.py](../../tools/perf/boot_baselines.py), gap tests in
[boot_gap_tests.py](../../tools/perf/boot_gap_tests.py), and affinity probes in
[affinity_probe.py](../../tools/perf/affinity_probe.py).

## Coverage gaps and evidence rules

- Coverage evidence is sampled execution dump + runtime/static evidence; `real` means
  observed in the captured window or runtime markers/counters, `formal` means only in the
  ELF/profile. Current gaps and the weighted priority list are in
  [coverage.md](coverage.md), [ISA.md §8](../ISA.md#8-workload-coverage-and-completion-priority),
  and [TODO.md](../../TODO.md#r2-workload-coverage-priority-ranking-2026-12-27).
- Every tier keeps guest-visible architectural behaviour identical to the functional
  reference for the same ISA profile, board, and input. Any tier that changes guest-visible
  state is a defect, not an optimization.
- `reference`/`timing` preserves deterministic event order and timing-model observations;
  `semantic` preserves deterministic observations and checkpoint/trace identity, changing
  only host cost; `relaxed` speed states which determinism property it relaxes and is never
  the default.
- Optimization changes record baseline versus candidate measurements in
  [baseline.md](baseline.md) before they become CLI defaults, using the measured rows in
  this directory as the baseline.
- Raw evidence logs live under gitignored `evidence/log/`; the tracked summary files in
  this directory are the current release records. Superseded captures are removed during
  the performance directory cleanup recorded in [cleanup.md](cleanup.md).
