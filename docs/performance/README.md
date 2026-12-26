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

`default` (L1) is the default when `--perf-tier` is omitted. The parser reserves the `semantic`
and `fast` values and fails closed in this release because only L1 is available. The option
applies to `run`, `timing`, `boot`, and `debug gdb`. It has no configuration-file key.

## Baseline data

The capture schema and record table are in [baseline.md](baseline.md). Baseline captures
must use the identity, workload, and metric fields defined there and the reproducible
commands in [kpis.md](kpis.md) and [timing.md](timing.md).

## Evidence rules for acceleration

- Every tier keeps guest-visible architectural behaviour identical to the functional reference
  for the same ISA profile, board, and input. Any tier that changes guest-visible state is a
  defect, not an optimization.
- L1 preserves deterministic event order and timing-model observations. It is the comparison
  point for checkpoint split/resume equivalence and trace digests.
- L2 preserves deterministic observations and checkpoint/trace identity, changing only host
  cost. It must pass the functional differential gates in [VERIFICATION.md](../VERIFICATION.md)
  and the checkpoint and trace contracts in [ISA.md](../ISA.md).
- L3 must state which determinism property it relaxes and is never the default. Its results
  remain comparable on guest-visible output, not on cycle-for-cycle timing.
- Optimization changes record baseline versus candidate measurements in
  [baseline.md](baseline.md) before they become CLI defaults, using the measured rows in
  this directory as the baseline.
