# 0041 — O3b two-stage TLB/permission cache: closed (rejected)

Date: 2026-12-27. Status: closed/rejected (re-evaluation of PERF-06).

## Context

PERF-06 proposed a combined VS-stage + G-stage TLB/permission cache to target 10–20%
cycles on VS-heavy workloads. Entry gates required a pinned VS-heavy gate with paired
release rows, stable O3a rows, and an L2-only explicit-opt-in design; the rejection
conditions were any permission/A-D/fault divergence, L1 cost, or checkpoint/ABI change.
ADR 0013 established that the TLB caches walk results only and never caches permission
decisions, PMP verdicts, or A/D updates.

## Decision

1. **Close PERF-06 without implementation.** The entry gates are not met: there is no
   pinned VS-heavy gate with paired rows and no measured win over the canonical walker once
   the cost of permission/A-D re-evaluation is included.
2. **Keep the ADR 0013 boundary unchanged.** The TLB keeps caching walk results only, L1
   and default paths do not change, and canonical translation remains the reference path.
3. **Reconsideration requires a new decision record.** A future proposal must first pin a
   VS-heavy gate, publish paired semantic-only rows showing a stable win, and prove no
   permission/A-D/fault or checkpoint/ABI divergence.

## Alternatives rejected

- **Cache permission verdicts in the TLB:** conflicts with ADR 0013 and the two-stage
  fence/A-D invalidation rules; correctness risk is not justified without paired rows.
- **Ship behind a new leaf without gates:** creates a second translation path and timing
  drift with no demonstrated benefit.

## Consequences

- PERF-06 is removed from the active issue register and TODO; the register records the
  closure under covered capabilities.
- Host speedup work remains in the existing two-axis leaves (ADR 0040); no O3b leaf is
  added.
