# Version baselines
Baselines are recorded as commits on the single `main` branch; release tags (`vX.Y.Z`) mark
the published release commits and the GitHub release workflow packages each tag. No
separate archived branches are kept. Each entry records the commit reference, timestamp,
scope, and lifecycle state for an iteration.
## Release v0.7.1 — audio/video trace backend, transport and HCI review closure
| Field | Value |
|---|---|
| Baseline | Release v0.7.1 — v0.7.1 backend-only audio/video trace presentation: unified transport clock, `simir.viz.scene/frame` projection, `simir.sonify.stream` alignment, explicit LOD/drop/degraded metadata and structured errors |
| Release | tag `v0.7.1`, workspace version `0.7.1`; GitHub release attaches the musl binary, source archive, CycloneDX SBOM, and `SHA256SUMS` |
| Scope | ADR 0077/0078, TOOL-10/TOOL-11 closure; `tools/viz` 6 tests + `tools/sonify` 5 tests; HCI expert review HCI-1..4/6 fixed; frontend layout/rendering/real Mac-Linux verification remains v0.7.2 (TOOL-07) |
| Lifecycle | Released tag baseline; the tagged commit is immutable |
## Release v0.7.0 — MCP-first UI backend, knowledge and GUI interaction controller
| Field | Value |
|---|---|
| Baseline | Release v0.7.0 — local stdio MCP server (offline artifacts and single-hart ELF live control), bounded knowledge/recipe/external layers, maintainer internal profile, gateway policy, and tested direct-manipulation GUI interaction backend |
| Release | tag `v0.7.0`, workspace version `0.7.0`; GitHub release attaches the musl binary, source archive, CycloneDX SBOM, and `SHA256SUMS` |
| Scope | ADR 0073–0076; 32-capability catalog (user/developer/maintainer), prompts, view resources for all 9 ViewKind values, WorkbenchController bounds/invariants, strict-citation four-category KB eval, observer-off/dump equivalence; v0.7.1 tracks GUI frontend layout/design and real Mac/Linux verification (TOOL-07 remains open) |
| Lifecycle | Released tag baseline; the tagged commit is immutable |
## Release v0.6.0 — real AME+RVV model workloads and host FP32 acceleration

| Field | Value |
|---|---|
| Baseline | Release v0.6.0 — real-Linux YOLOv8n and BERT encoder guests on AME FP32 tiles plus RVV, opt-in `rvv-fp-ame` profile, and host AVX2+FMA tile kernels |
| Release | tag `v0.6.0`, workspace version `0.6.0`; GitHub release attaches the musl binary, source archive, CycloneDX SBOM, and `SHA256SUMS` |
| Timestamp | 2026-12-31T02:00+08:00 |
| Scope | `rvv-fp-ame` combined profile with frozen existing bitmasks; documented external OpenSBI/Linux `mstatus.MS` enablement patches; real YOLOv8n 64×64 and 4-layer BERT128 guests using AME FP32 `mmulacc` + RVV intrinsics with stock IREE 3.14 host goldens (YOLOv8n steps 871M → 240M, 148.53 s → 70.66 s; BERT 163.0M steps, 36.96 s); bounded AVX2+FMA `hostsimd::f32_mmulacc_16x16` with scalar value/flag parity; 56-row perf rebaseline within 5% host noise; RVME design-reference mapping (ADR 0071); Open issues 0, Deferred issues 14 |
| Lifecycle | Released tag baseline; the tagged commit is immutable |
## Release v0.5.1 — performance closure patch release

| Field | Value |
|---|---|
| Baseline | Release v0.5.1 — PERF-14/15 closure, native lowered-block leaf, idle/deadline fast-forward, refreshed Linux baseline and checkpoint evidence |
| Release | tag `v0.5.1`, workspace version `0.5.1`; GitHub release attaches the musl binary, source archive, CycloneDX SBOM, and `SHA256SUMS` |
| Timestamp | 2026-12-30T08:10+08:00 |
| Scope | PERF-14 gated safe-Rust `dbt` leaf under `--speed native` (ADR 0059), generalized WFI/ACLINT/RTC/Sstc idle-deadline fast-forward and parked SMP slot skip, PERF-15 intra-machine thread rejection with pinned makespan/equivalence evidence (ADR 0060); refreshed 3-rep 16-workload × 4-config baseline (native fastest on 13 non-SMP rows at 1.031–1.088x; `kvm-guest` 31.996 s), frozen perf capture baseline, and Linux `base` checkpoint evidence (150M save 0.636 s, 7.28 s resume including final save); tooling native config/initrd alias/early-CSR rc fixes; Open issues 0, Deferred issues 14 |
| Lifecycle | Released tag baseline; the tagged commit is immutable |
## Release v0.5.0 — final main-development release

| Field | Value |
|---|---|
| Baseline | Release v0.5.0 — final main-development release with issue-driven tracking |
| Release | tag `v0.5.0`, workspace version `0.5.0`; GitHub release attaches the musl binary, source archive, CycloneDX SBOM, and `SHA256SUMS` |
| Timestamp | 2026-12-29T07:15+08:00 |
| Scope | Issue-driven tracking transition and phase-label removal, DV-06 QEMU 11.2.0 oracle re-pin and parity re-baseline (ADR 0057 supersedes ADR 0056), DV-02 Sail/Spike differential and RVVTS vector subset closure (Sail 2026-12-28-63268e3, Spike 1.1.1-dev, RVVTS f76bff12; 150-test differential 149 match plus 1 classified deviation; 10-test RVVTS subset 10/10 match), and the v0.4.1 tooling patch; Open issues 0, Deferred issues 14 with named triggers |
| Lifecycle | Final main-development release; the tagged commit is immutable. After v0.5 there is no release-wide tracking; remaining work proceeds only as individual issues |

## Patch release (v0.4.1)

| Field | Value |
|---|---|
| Baseline | Patch release — DV oracles, KB hybrid benchmark, and repeatable MSRV gate |
| Release | tag `v0.4.1`, workspace version `0.4.1`; GitHub release attaches the musl binary, source archive, CycloneDX SBOM, and `SHA256SUMS` |
| Timestamp | 2026-12-29T01:50+08:00 |
| Scope | DV closures (`DV-05` kvm-smp `-smp 2` oracle parity, `DV-04` QEMU 11.2.0 delta probe keeping frozen 11.1.3, `DV-01` riscv-tests adapter, random differential, bounded formal/Sail hooks, `slli.uw` decode fix), tooling closures (`TOOL-02` renderer-safe gate, `PROC-02` register-drift gate and walkthrough, `PROC-01` upstream source register, `TOOL-01` hybrid KB retrieval), declared MSRV 1.88 with the optional repeatable `check-msrv.sh` gate, and the expanded 19-question hybrid paraphrase benchmark |
| Lifecycle | Released tag baseline; the tagged commit is immutable |
## Release v0.4.0

| Field | Value |
|---|---|
| Baseline | Release v0.4.0 — platform, coverage, and ISA expansion closures |
| Release | tag `v0.4.0`, workspace version `0.4.0`; GitHub release attaches the musl binary, source archive, CycloneDX SBOM, and `SHA256SUMS` |
| Timestamp | 2026-12-28T23:59+08:00 |
| Scope | Platform presets and devices (`PLAT-01` `virt-256m`, `PLAT-03` Zephyr RTOS gate, `PLAT-08` AIA GEILEN>=5 boards, `PLAT-09` PCIe minimal subsystem, `PLAT-10` RISC-V IOMMU subset), Linux workload coverage (`COV-09` scalar crypto Zk, `COV-12` full-kernel/distro rootfs, `COV-13` real-data), ISA breadth and profiles (`ISA-01` CMO, `ISA-03`/`ISA-04`/`ISA-05` unprivileged and supervisor breadth, `ISA-10` Sdtrig/Sdext debug profile), and `HOST-01` KVM host completeness; `ISA-07`, `ISA-11`, and `PLAT-02` closed by recorded exclusions; the ADR 0046 lane (TIM-05 vector timing, TIM-08 fuzzy/stress timing, real Linux SMP/SIMT/SIMD gates) delivered |
| Lifecycle | Released tag baseline; the tagged commit is immutable |
## Release v0.3.0

| Field | Value |
|---|---|
| Baseline | Release v0.3.0 — timing/pipeline closures plus release hardening |
| Release | tag `v0.3.0`, workspace version `0.3.0`; GitHub release attaches the musl binary, source archive, CycloneDX SBOM, and `SHA256SUMS` |
| Timestamp | 2026-12-27T23:36+08:00 |
| Scope | TIM-01..TIM-07 closures, RVV vector timing reference (TIM-05), bare-metal fuzzy/stress timing (TIM-08), real Linux `simd`/`smp`/`simt` initrd gates and coverage closure (`COV-01`..`COV-08`, `COV-10`, `COV-11`), and release review fixes (zero-ways rejection, L1D-only write-no-allocate admission, fail-closed dump evidence, resolved named-profile `--print-config`, tag/version guard) |
| Lifecycle | Released tag baseline; the tagged commit is immutable |

## Timing and pipeline baseline

| Field | Value |
|---|---|
| Baseline | Timing and pipeline simulation start state |
| Commit | `e15126e615088ccc65bc2cd8e88fc709a5928edf37e3af5e62c6b5f2614e3341` |
| Timestamp | 2026-12-27T15:48:29+08:00 |
| Scope | Initial baseline plus pre-opening closure: refreshed eight-workload perf matrix, gate pins, and formal closure of earlier residuals (ADR 0041/0042) |
| Lifecycle | Superseded by release v0.3.0; immutable commit |

## Initial baseline

| Field | Value |
|---|---|
| Commit | `8954d7458c608e3f61126d82b5198536164ca6f6683c59fe844902ba753e984f` |
| Timestamp | 2026-12-27T15:08:07+08:00 |
| Scope | Unified documentation and issue register, eight Linux workloads, initial issue-level TODO, GitHub Actions quality-gate workflow |
| Lifecycle | Superseded by the timing and pipeline baseline; immutable commit |

## Archived and readiness states

- **Performance and baseline lane: archived.** Residual items are closed:
  PERF-09/PERF-10 delivered and moved to covered capabilities; PERF-06/PERF-08 formally
  closed by [ADR 0041](adr/0041-o3b-two-stage-tlb-permission-cache-closed.md) and
  [ADR 0042](adr/0042-native-dbt-and-intra-machine-threading-closed.md). There is no
  branch to archive or lock because the repository keeps only `main`; closure is recorded
  in the ADRs, the issue register, and this definition.
- **CPU vector, matrix, SIMD, and NPU domains: delivered.** See the
  [release readiness verification report](audits/2026-12-27-r2-readiness.md).
- **Adjustment record:** [version adjustment confirmation report](audits/2026-12-27-version-adjustment-report.md);
  earlier lane reconciliation is in the [reconciliation record](audits/2026-12-27-r3-r5-reconciliation.md).

## Baseline synchronization checklist

| Surface | State | Check |
|---|---|---|
| Branch | `main` only (local and origin) | single-branch policy confirmed |
| Documentation | DOCS.md, README maps, baselines, audits | `scripts/check-docs.sh` OK |
| CI/CD | no automatic CI workflow; local `scripts/check.sh` is the gate | workflow absent |
| Dependencies | Cargo lockfile and pinned asset table | `scripts/check.sh` passes |
| Oracle | frozen QEMU 11.2.0 ([ADR 0057](adr/0057-qemu-11-2-oracle-re-pin-and-parity-rebaseline.md)) | oracle probes and parity gates pass |
| Issue/TODO | single register plus issue-level execution plan | open-work links resolve and match |

Baseline identifiers are updated only by a new commit to this file; the recorded commit
hashes never change.
