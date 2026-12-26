---
kind: doc
audience: user maintainer
updated: 2026-12-26
---
# Performance baseline

This is the canonical capture-schema and record location for the performance optimization
track. The measured release baseline is in [README.md](README.md) (cost KPIs in
[kpis.md](kpis.md), boot gates in [boot.md](boot.md), host profiles in [profile.md](profile.md),
and timing rows in [timing.md](timing.md)). Optimization-track captures append baseline rows
here using the schema below so every tier comparison references one identity and one workload.

## Tier contract

Tier names and contracts are defined in [README.md](README.md). The CLI values are
`default` (L1), `semantic` (L2), and `fast` (L3). Only `default` is accepted by
[CLI.md](../CLI.md) in this release.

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

## Baseline records

The table below records measured baselines and optimization-track candidates. Each row uses
the identity and metrics above and links the matching command and evidence report; historical
rows remain append-only when a re-baseline is recorded.

| Capture | Tier | Build identity | Workload | `ns_per_dispatch` | `RTF` | `MIPS` | Report |
|---|---|---|---|---|---|---|---|
| 2026-12-26 KPI spin re-capture | `default` | release profile; build/source from `simctl --version` (2026-12-26 tree); Xeon Gold 6133 2.50 GHz, 80 CPUs, Ubuntu 7.0.0-48, ~2.77 GHz, load ~0.4-0.5 | `virt` spin, 2M dispatches, two warmed reps | `602.3 / 603.2` | `6.02 / 6.03` | `1.660 / 1.658` | [kpis.md](kpis.md) |
| 2026-12-26 KPI mem_loop re-capture | `default` | same build and host as above | `virt` mem_loop, 2M dispatches, two warmed reps | `694.0 / 693.9` | `6.94` | `1.441` | [kpis.md](kpis.md) |
