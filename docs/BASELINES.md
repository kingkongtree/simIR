# Version baselines

Baselines are recorded as commits on the single `main` branch; release tags (`vX.Y.Z`) mark
the published release commits and the GitHub release workflow packages each tag. No
separate archived branches are kept. Each entry records the commit reference, timestamp,
scope, and lifecycle state for an iteration.

## Patch release (v0.4.1)

| Field | Value |
|---|---|
| Baseline | Patch release — DV oracles, KB hybrid benchmark, and repeatable MSRV gate |
| Release | tag `v0.4.1`, workspace version `0.4.1`; GitHub release attaches the musl binary, source archive, CycloneDX SBOM, and `SHA256SUMS` |
| Timestamp | 2026-12-29T01:50+08:00 |
| Scope | DV closures (`DV-05` kvm-smp `-smp 2` oracle parity, `DV-04` QEMU 11.2.0 delta probe keeping frozen 11.1.3, `DV-01` riscv-tests adapter, random differential, bounded formal/Sail hooks, `slli.uw` decode fix), tooling closures (`TOOL-02` renderer-safe gate, `PROC-02` register-drift gate and walkthrough, `PROC-01` upstream source register, `TOOL-01` hybrid KB retrieval), declared MSRV 1.88 with the optional repeatable `check-msrv.sh` gate, and the expanded 19-question hybrid paraphrase benchmark |
| Lifecycle | Released tag baseline; the tagged commit is immutable |

## Final R2 release (v0.4.0)

| Field | Value |
|---|---|
| Baseline | Final R2 release — platform, coverage, and ISA expansion closures |
| Release | tag `v0.4.0`, workspace version `0.4.0`; GitHub release attaches the musl binary, source archive, CycloneDX SBOM, and `SHA256SUMS` |
| Timestamp | 2026-12-28T23:59+08:00 |
| Scope | Platform presets and devices (`PLAT-01` `virt-256m`, `PLAT-03` Zephyr RTOS gate, `PLAT-08` AIA GEILEN>=5 boards, `PLAT-09` PCIe minimal subsystem, `PLAT-10` RISC-V IOMMU subset), Linux workload coverage (`COV-09` scalar crypto Zk, `COV-12` full-kernel/distro rootfs, `COV-13` real-data), ISA breadth and profiles (`ISA-01` CMO, `ISA-03`/`ISA-04`/`ISA-05` unprivileged and supervisor breadth, `ISA-10` Sdtrig/Sdext debug profile), and `HOST-01` KVM host completeness; `ISA-07`, `ISA-11`, and `PLAT-02` closed by recorded exclusions; the ADR 0046 lane (TIM-05 vector timing, TIM-08 fuzzy/stress timing, real Linux SMP/SIMT/SIMD gates) delivered |
| Lifecycle | Released tag baseline; the tagged commit is immutable |

## Final R1 release (v0.3.0)

| Field | Value |
|---|---|
| Baseline | Final R1 release — timing/pipeline closures plus the R2 lane and release hardening |
| Release | tag `v0.3.0`, workspace version `0.3.0`; GitHub release attaches the musl binary, source archive, CycloneDX SBOM, and `SHA256SUMS` |
| Timestamp | 2026-12-27T23:36+08:00 |
| Scope | TIM-01..TIM-07 closures, RVV vector timing reference (TIM-05), bare-metal fuzzy/stress timing (TIM-08), real Linux `simd`/`smp`/`simt` initrd gates and coverage closure (`COV-01`..`COV-08`, `COV-10`, `COV-11`), and release review fixes (zero-ways rejection, L1D-only write-no-allocate admission, fail-closed dump evidence, resolved named-profile `--print-config`, tag/version guard) |
| Lifecycle | Released tag baseline; the tagged commit is immutable |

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
| CI/CD | no automatic CI workflow; local `scripts/check.sh` is the gate | workflow absent |
| Dependencies | Cargo lockfile and pinned asset table | `scripts/check.sh` passes |
| Issue/TODO | single register plus R0/R1/R2/R3 execution plan | open-work links resolve and match |

Baseline identifiers are updated only by a new commit to this file; the recorded commit
hashes never change.
