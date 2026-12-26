---
kind: doc
audience: user maintainer
updated: 2026-12-27
---
# Performance optimization baseline

This directory is the baseline home for the performance optimization track. It owns the
measured performance baseline, the acceleration-tier contracts, and the baseline-capture
schema. The CLI option surface is defined in [CLI.md §2](../CLI.md#2-profiles-and-boards).

## Measured baseline

- [kpis.md](kpis.md) — simulator cost KPIs, single-hart/SMP rows, baseline drift, and limits.
- [boot.md](boot.md) — Linux boot gates, translation-cache behaviour, AIA/hypervisor/KVM
  gates, and phased scaling.
- [profile.md](profile.md) — cycle-sampled host profile baseline and optimization decisions.
- [timing.md](timing.md) — deterministic timing model and directed experiment rows.
- [workloads.md](workloads.md) — WORK-01 unified base, workload gates, and the R2
  workload × accuracy × speed baseline matrix.

## Two-axis acceleration model

Acceleration is two independent words ([ADR 0040](../adr/0040-two-axis-accuracy-speed-acceleration-model.md)):

| Axis | Words | Contract |
|---|---|---|
| Accuracy | `timing` | Timing model, full trace, deterministic event order, checkpoint identity. |
| Accuracy | `events` | Deterministic event order, trace digests, checkpoint identity (no cycle timing claim). |
| Accuracy | `state` | Guest-visible architectural state, final output, checkpoint identity; relaxed cadence allowed. |
| Speed | `reference` | Default deterministic fast path (no optional leaves). |
| Speed | `semantic` | Bit-exact semantic-equivalent leaves: RAM page/IRQ caches, effects fusion, direct memory, host-SIMD. |
| Speed | `relaxed` | Adds WFI/idle fast-forward and independent-machine parallel batch; cadence relaxed. |
| Speed | `native` | Unavailable; `dbt` and `intra-machine-mt` stay spike-gated (ADR 0029). |

The legacy `--perf-tier default|semantic|fast` aliases map to `reference+timing`,
`semantic+timing`, and `relaxed+state`. Omitted flags resolve to `reference+timing`;
accuracy alone selects the fastest speed preserving it, speed alone the strongest accuracy
it supports, and impossible pairs fail closed. `--accel`/`--no-accel` tune leaves
individually; a leaf whose minimum speed exceeds the current speed raises speed (lowering
accuracy when required) with a notice. Each command binds a surface (`timing` = `timing`,
trace export = `events`, checkpoint/gdb = `state`); relaxed keeps checkpoint and gdb after
the cadence-independence audit and rejects timing and trace.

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

## Baseline data

The capture schema and record table are in [baseline.md](baseline.md). Capture automation,
noise bounding, report generation, one-click re-baseline, and the optional drift gate live in
[perf.py](../../tools/perf/perf.py), [check-perf.sh](../../scripts/check-perf.sh), and
[rebaseline-perf.sh](../../scripts/rebaseline-perf.sh); the frozen comparison input is
[baseline-capture.json](baseline-capture.json). Baseline captures must use the identity,
workload, and metric fields defined in [baseline.md](baseline.md) and the reproducible
commands in [kpis.md](kpis.md) and [timing.md](timing.md). `scripts/rebaseline-perf.sh`
recaptures the default suites (or adopts `--from` an accepted candidate), refuses captures
whose host noise exceeds the bound, and atomically replaces the frozen capture.

## Workload coverage roadmap (R2/R3/R5)

The frozen default capture stays on L1/L2 suites until a lane's evidence promotes a new
default. Future additions are append-only optional suites or cached external gates, not
silent changes to existing rows, profiles, or checkpoint payloads.

| Lane | Planned workload | Baseline representation | Promotion gate |
|---|---|---|---|
| R2 | RVV vector kernels (`rvv`, VEC-01/VEC-02), host-SIMD kernels (ACC-03) | Optional `rvv`/host-leaf suites with `PERF_ROW` rows and guest differential | Stays opt-in; identical guest-visible state and event order with a measured scalar win |
| R2 | NPU accelerator domain (`virt-accel`, ACC-01/ACC-02) | Optional accelerator dispatch + DMA/queue rows with golden/probe evidence | Deterministic replay and checkpoint equivalence; no core dependency or default regression |
| R3 | ROB/decoupled queues and memory/hazard timing (TIM-01/03/04) | Deterministic `TIMING_ROW` rows in the `timing` suite; no host wall-time gate | Cycle/event equivalence against the pinned reference; timing stays deterministic |
| R3 | GEM5 pipeline reference (TIM-02) | Optional external harness comparison (skips when absent) | Same trace/config schema and documented pass matrix; no vendored reference |
| R5 | New ISA profiles, boards, devices, KVM host completeness (ISA-01..04, HOST-01, PLAT-01) | Optional append-only rows for new profiles/boards; Linux 7.3 boot gates stay cached external evidence | Frozen profile bitmasks/checkpoint payloads unchanged; full differential and fail-closed cross-profile tests |

Linux 6.6 is legacy bring-up/historical evidence only and is not part of the active
performance test plan; Linux 7.3 LTS is the current Linux baseline asset.

## Evidence rules for acceleration

- Every tier keeps guest-visible architectural behaviour identical to the functional reference
  for the same ISA profile, board, and input. Any tier that changes guest-visible state is a
  defect, not an optimization.
- L1 preserves deterministic event order and timing-model observations. It is the comparison
  point for checkpoint split/resume equivalence and trace digests.
- L2 preserves deterministic observations and checkpoint/trace identity, changing only host
  cost. Its derived leaves (RAM/IRQ caches, IR/dialect fusion cache, direct-memory bulk/page
  adapter, host-SIMD integer kernels) must pass the functional differential gates in
  [VERIFICATION.md](../VERIFICATION.md) and the checkpoint and trace contracts in
  [ISA.md](../ISA.md); host-SIMD is runtime-probed with scalar fallback and excludes vector
  floating point (ADR 0038). JIT code generation was evaluated outside core and killed
  (ADR 0029); the only stable C boundary is the separate versioned embedding leaf `ffi`
  (ADR 0030), not a performance tier.
- `relaxed` speed must state which determinism property it relaxes and is never the default.
  Its results remain comparable on guest-visible output, not on cycle-for-cycle timing. It
  relaxes batched platform tick sampling, recognized tight WFI/idle-loop dispatch cadence,
  and host scheduling across independent `Machine` instances via `machine::run_parallel`
  (ADR 0027, ADR 0033, ADR 0040); single-machine SMP harts remain cooperative. It preserves
  per-machine executed-instruction ISA state, memory, synchronous traps, device registers,
  test-exit results and state-bound checkpoint/gdb surfaces; `timing` and trace surfaces
  reject it. O3b two-stage TLB/permission cache is evaluated against the gates in TODO
  PERF-06 and is not present in any leaf set.
- Optimization changes record baseline versus candidate measurements in
  [baseline.md](baseline.md) before they become CLI defaults, using the measured rows in
  this directory as the baseline.
