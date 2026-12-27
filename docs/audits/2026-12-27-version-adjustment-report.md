# Version baseline adjustment confirmation report (2026-12-27)

## Version states and baseline positions

| Version / phase | State | Baseline commit | Timestamp |
|---|---|---|---|
| R0 baseline | Superseded baseline, immutable | 8954d7458c608e3f61126d82b5198536164ca6f6683c59fe844902ba753e984f | 2026-12-27 15:08:07 +0800 |
| New iteration R1 baseline | Active baseline (timing and pipeline start state) | e15126e615088ccc65bc2cd8e88fc709a5928edf37e3af5e62c6b5f2614e3341 | 2026-12-27 15:48:29 +0800 |
| Old R1 (performance and baseline lane) | Closed and archived by record | closure commits above | 2026-12-27 |
| Old R2 (CPU vector, matrix, SIMD, NPU domains) | Ready for release | baselines referenced in [BASELINES.md](../BASELINES.md) | 2026-12-27 |
| Old R3 starting state | Promoted to new iteration R1 baseline | e15126e615088ccc65bc2cd8e88fc709a5928edf37e3af5e62c6b5f2614e3341 | 2026-12-27 15:48:29 +0800 |

Exact baseline definitions and synchronization checklist: [docs/BASELINES.md](../BASELINES.md).
No release tags were created; the repository keeps a single local/remote branch `main`.

## TODO and issue handling

- Old R1 residuals resolved: PERF-09 and PERF-10 delivered and moved to covered
  capabilities; PERF-06 and PERF-08 formally closed by ADR 0041 and ADR 0042.
- R0 pre-R1 closure has no open rows; TODO phases are now R0 (completed), R1 (active),
  R2 and R3 (planned/backlog), plus Continuous.
- Active work starts at R1: TIM-01 → TIM-02 serial; TIM-03/04/05 are trigger-gated.
- All open issues remain in the single register [docs/ISSUES.md](../ISSUES.md), and every
  TODO row links to its issue detail.

## Associated system synchronization

| System | Update status | Verification |
|---|---|---|
| Branch / remote | `main` only; local and origin synchronized after this adjustment | push verified |
| Technical docs | DOCS map, README maps, BASELINES, R2 readiness report, perf docs refreshed | `scripts/check-docs.sh` OK (29 files), link scan 71 files bad=0 |
| CI/CD | `.github/workflows/ci.yml` runs `scripts/check.sh` on push/PR to `main` | workflow present and aligned with quality gate |
| Dependencies | Cargo lockfile and pinned asset table unchanged by the adjustment | `scripts/check.sh` passes |
| Issue/TODO consistency | single register and R0/R1/R2/R3 execution plan cross-checked | every TODO ID resolves to an issue anchor |

## Process document index

- [docs/BASELINES.md](../BASELINES.md) — baseline commits, lifecycle, sync checklist.
- [docs/audits/2026-12-27-r2-readiness.md](2026-12-27-r2-readiness.md) — R2 readiness report.
- [docs/adr/0041-o3b-two-stage-tlb-permission-cache-closed.md](../adr/0041-o3b-two-stage-tlb-permission-cache-closed.md) — PERF-06 closure.
- [docs/adr/0042-native-dbt-and-intra-machine-threading-closed.md](../adr/0042-native-dbt-and-intra-machine-threading-closed.md) — PERF-08 closure.
- [TODO.md](../../TODO.md) — R0/R1/R2/R3 execution plan.
- [docs/ISSUES.md](../ISSUES.md) — single issue register and covered capabilities.
- [docs/DOCS.md](../DOCS.md) — documentation standards and map.
- [docs/README.md](../README.md) and [README.md](../../README.md) — document indexes.
- [docs/performance/baseline.md](../performance/baseline.md) — refreshed eight-workload baseline.

Cross-validation meeting: not required by current project policy; automated gates above
served as the verification evidence.
