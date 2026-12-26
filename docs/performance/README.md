---
kind: doc
audience: user maintainer
updated: 2026-12-26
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

## Acceleration tiers

| Tier | CLI value | Contract |
|---|---|---|
| L1 | `default` | Default deterministic fast path. Preserves guest architectural state, event order, timing observations, and checkpoint identity. |
| L2 | `semantic` | Optional semantic-equivalent acceleration. Preserves guest architectural state, deterministic event order, timing-model observations, trace digests, and checkpoint identity/compatibility with L1. Its tradeoff is host-side cost, memory/build-size or maintainability, not determinism. |
| L3 | `fast` | Speed-over-determinism. Explicit opt-in that relaxes deterministic timing while preserving guest-visible execution semantics under the evidence rules recorded by the optimization track. |

`default` (L1) is the default when `--perf-tier` is omitted and includes deterministic host
fast paths: the BootMachine UART length growth gate and single-allocation checkpoint
serialization with unrolled SHA-256 compression ([ADR 0034](../adr/0034-l1-console-scan-and-checkpoint-fast-paths.md)).
`semantic` (L2) is accepted because verified semantic-equivalent leaves exist in
[machine/platform/accel.rs](../../src/rust/machine/platform/accel.rs),
[ir/fusion.rs](../../src/rust/ir/fusion.rs),
[machine/platform/direct.rs](../../src/rust/machine/platform/direct.rs) and the isolated
[hostsimd](../../src/rust/hostsimd/lib.rs) integer-kernel leaf: RAM page/IRQ caches, the
derived IR/dialect effects fusion cache for observed commits (ADR 0031), direct shared-RAM
scalar/bulk access plus read-only page views (ADR 0028, ADR 0032), and runtime-probed
bit-exact integer vector/matrix kernels for accel and unmasked SEW=32 RVV ops with scalar
fallback (ADR 0038). `fast` (L3) is an explicit opt-in through the isolated WFI/idle fast-forward leaf
in [machine/runtime/fast.rs](../../src/rust/machine/runtime/fast.rs) and the independent-
machine batch leaf in [machine/runtime/parallel.rs](../../src/rust/machine/runtime/parallel.rs)
(ADR 0033): it relaxes platform tick sampling cadence, tight `wfi; j wfi` idle-loop dispatch
cadence, and host scheduling across independent machines; single-machine SMP stays
cooperative. It stops before enabled interrupts and rejects `timing`, trace (`--rvfi-out`,
`--events-out`), checkpoint options and `debug gdb` (ADR 0027). The option applies to `run`,
`timing`, `boot`, and `debug gdb`; it has no configuration-file key.

## Baseline data

The capture schema and record table are in [baseline.md](baseline.md). Capture automation,
noise bounding, report generation, and the optional drift gate live in
[perf.py](../../tools/perf/perf.py) and [check-perf.sh](../../scripts/check-perf.sh); the
frozen comparison input is [baseline-capture.json](baseline-capture.json). Baseline captures
must use the identity, workload, and metric fields defined in [baseline.md](baseline.md) and
the reproducible commands in [kpis.md](kpis.md) and [timing.md](timing.md).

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
- L3 must state which determinism property it relaxes and is never the default. Its results
  remain comparable on guest-visible output, not on cycle-for-cycle timing. L3 relaxes
  batched platform tick sampling, recognized tight WFI/idle-loop dispatch cadence, and host
  scheduling across independent `Machine` instances via `machine::run_parallel` (ADR 0027,
  ADR 0033); single-machine SMP harts remain cooperative. It preserves per-machine
  executed-instruction ISA state, memory, synchronous traps, device registers and test-exit
  results, and timing/trace/checkpoint/debug surfaces reject it. O3b two-stage TLB/permission
  cache is evaluated against the gates in TODO PERF-06 and is not present in any tier.
- Optimization changes record baseline versus candidate measurements in
  [baseline.md](baseline.md) before they become CLI defaults, using the measured rows in
  this directory as the baseline.
