# Version baselines

Baselines are recorded as commits on the single `main` branch; this repository keeps no
release tags and no separate archived branches. Each entry records the commit hash,
timestamp, scope, and lifecycle state for an iteration.

## New iteration R1 baseline

| Field | Value |
|---|---|
| Baseline | New iteration R1 — timing and pipeline simulation start state |
| Commit | `e15126e615088ccc65bc2cd8e88fc709a5928edf37e3af5e62c6b5f2614e3341` |
| Timestamp | 2026-12-27T15:48:29+08:00 |
| Scope | R0 baseline plus pre-R1 closure: refreshed eight-workload perf matrix, gate pins, and formal closure of old R1 residuals (ADR 0041/0042) |
| Lifecycle | Active baseline; TODO R1 (timing/pipeline) starts from this commit |

## R0 baseline

| Field | Value |
|---|---|
| Commit | `8954d7458c608e3f61126d82b5198536164ca6f6683c59fe844902ba753e984f` |
| Timestamp | 2026-12-27T15:08:07+08:00 |
| Scope | Unified documentation and issue register, eight Linux workloads, freshly numbered TODO with R0/R1/R2/R3 phases, GitHub Actions quality-gate workflow |
| Lifecycle | Superseded by the new iteration R1 baseline; immutable commit |

## Archived and readiness states

- **Old R1 (performance and baseline lane): archived.** Residual items are closed:
  PERF-09/PERF-10 delivered and moved to covered capabilities; PERF-06/PERF-08 formally
  closed by [ADR 0041](adr/0041-o3b-two-stage-tlb-permission-cache-closed.md) and
  [ADR 0042](adr/0042-native-dbt-and-intra-machine-threading-closed.md). There is no
  branch to archive or lock because the repository keeps only `main`; closure is recorded
  in the ADRs, the issue register, and this definition.
- **Old R2 (CPU vector, matrix, SIMD, and NPU domains): ready.** See the
  [R2 readiness verification report](audits/2026-12-27-r2-readiness.md).
- **Adjustment record:** [version adjustment confirmation report](audits/2026-12-27-version-adjustment-report.md).
- **Old R3 starting state: promoted.** Its starting state is the new iteration R1 baseline
  commit above; its work continues as TODO phase R1.
- **Old R4/R5 work:** renumbered in TODO as R3/R2 respectively; neither is active.

## Baseline synchronization checklist

| Surface | State | Check |
|---|---|---|
| Branch | `main` only (local and origin) | single-branch policy confirmed |
| Documentation | DOCS.md, README maps, baselines, audits | `scripts/check-docs.sh` OK |
| CI/CD | `.github/workflows/ci.yml` runs `scripts/check.sh` on push/PR to main | workflow syntax and gate parity checked |
| Dependencies | Cargo lockfile and pinned asset table | `scripts/check.sh` passes |
| Issue/TODO | single register plus R0/R1/R2/R3 execution plan | open-work links resolve and match |

Baseline identifiers are updated only by a new commit to this file; the recorded commit
hashes never change.
