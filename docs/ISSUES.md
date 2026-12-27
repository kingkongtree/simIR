---
kind: note
audience: maintainer
updated: 2026-12-27
---
# Global issue tracker

This is the single, globally unique tracker for every outstanding work item in the
repository: ISA breadth, feature coverage, workload coverage, verification, tooling, and
future capabilities. Every uncovered item in release documents links to an issue here;
there are no free-floating TODOs. Issues are created, completed, split, or abolished here,
and the list always matches the current repository state.

## Status model

Only three states are tracked:

| Status | Meaning |
|---|---|
| Covered (已覆盖) | Delivered, evidenced in release documents, and removed from the issue list. The release documents are the record; nothing is re-tracked here. |
| Open (已规划) | A concrete acceptance criterion is defined and the item is in the global TODO list. |
| Deferred / Rejected (延期/拒绝) | Deliberately postponed to a named trigger, or evaluated and rejected with the decision recorded. |

## Issue index

| ID | Title | Status | Priority |
|---|---|---|---|
| [ISS-01](#iss-01) | Linux RVV workload real-execution coverage | Open | P0 |
| [ISS-02](#iss-02) | Profile matrix Linux workload coverage | Open | P1 |
| [ISS-03](#iss-03) | Kernel F/D/A/B real-execution sampling | Open | P1 |
| [ISS-04](#iss-04) | SMP Linux boot workload gate | Open | P1 |
| [ISS-05](#iss-05) | Zicntr/Zihpm workload coverage | Open | P1 |
| [ISS-06](#iss-06) | Accelerator and SIMT Linux workload coverage | Open | P2 |
| [ISS-07](#iss-07) | parallel-batch CLI/API coverage | Open | P2 |
| [ISS-08](#iss-08) | PMP/MMU negative-path coverage | Open | P2 |
| [ISS-09](#iss-09) | CMO extensions Zicbom/Zicboz/Zicbop | Deferred | P2 |
| [ISS-10](#iss-10) | Additional unprivileged ISA breadth | Open | P2 |
| [ISS-11](#iss-11) | Additional privileged and system ISA breadth | Open | P2 |
| [ISS-12](#iss-12) | Security, isolation, and IOMMU extensions | Deferred | P3 |
| [ISS-13](#iss-13) | ROB and decoupled queue local timing | Deferred | P1 |
| [ISS-14](#iss-14) | GEM5 pipeline reference harness | Deferred | P1 |
| [ISS-15](#iss-15) | Memory-system, multi-hart, and hazard timing | Deferred | P2 |
| [ISS-16](#iss-16) | Offline calibration and op-graph timing dialect | Deferred | P2 |
| [ISS-17](#iss-17) | External co-sim bridge runtime | Deferred | P2 |
| [ISS-18](#iss-18) | TLM, Fast Models, and LISA adapters | Deferred | P3 |
| [ISS-19](#iss-19) | RVFI trace and Verilator lockstep | Deferred | P2 |
| [ISS-20](#iss-20) | Compliance, random DV, and formal hooks | Deferred | P2 |
| [ISS-21](#iss-21) | KVM host completeness | Deferred | P2 |
| [ISS-22](#iss-22) | Additional platform devices and board presets | Deferred | P3 |
| [ISS-23](#iss-23) | Official list and dependency change tracking | Open | P1 |
| [ISS-24](#iss-24) | Documentation drift and developer-experience gate | Open | P2 |
| [ISS-25](#iss-25) | Hybrid knowledge-base retrieval | Deferred | P3 |
| [ISS-26](#iss-26) | KVM guest SMP and Zk crypto A/B | Open | P1 |
| [ISS-27](#iss-27) | O3b two-stage TLB/permission cache | Rejected | P3 |
| [ISS-28](#iss-28) | Native DBT and intra-machine hart threading | Deferred | P2 |

Covered capabilities (已覆盖) are closed and described by the release documents; the
largest completed groups are summarized in the [covered section](#covered-capabilities).

## Issue details

### ISS-01 — Linux RVV workload real-execution coverage
- Status: Open | Priority: P0
- Source: [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items), [docs/performance/coverage.md](performance/coverage.md)
- TODO: Gap GAP-01 — build a Linux workload that executes `Zve64x`/`V` instructions for real.
- Acceptance: the workload boots to its stop marker on the `rvv`/`rvv-fp` profiles; dump
  sampling records `Zve64x`/`V` as real coverage; steps/traps/checksum are pinned and
  entered in coverage.md.

### ISS-02 — Profile matrix Linux workload coverage
- Status: Open | Priority: P1
- Source: [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items), [docs/performance/coverage.md](performance/coverage.md)
- TODO: Gap GAP-02 — real Linux workload coverage for `sstc`/`svadu`/`aia`/`hypervisor`/`rvv`.
- Acceptance: at least one manifest workload reports real coverage for each named profile.

### ISS-03 — Kernel F/D/A/B real-execution sampling
- Status: Open | Priority: P1
- Source: [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items), [docs/performance/coverage.md](performance/coverage.md)
- TODO: Gap GAP-04 — sample kernel-path F/D/A/B instruction execution.
- Acceptance: F/D/A/B instructions appear in the sampled dump logs of at least one workload.

### ISS-04 — SMP Linux boot workload gate
- Status: Open | Priority: P1
- Source: [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items), [docs/VERIFICATION.md §5](VERIFICATION.md#5-linux-workload-gate)
- TODO: Gap GAP-03 — promote an SMP Linux boot to the workload gate.
- Acceptance: an SMP manifest workload boots with pinned steps/traps/checksum against the
  frozen QEMU oracle.

### ISS-05 — Zicntr/Zihpm workload coverage
- Status: Open | Priority: P1
- Source: [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items), [docs/performance/coverage.md](performance/coverage.md)
- TODO: Gap GAP-05 — real coverage of `Zicntr`/`Zihpm` outside the `kvm-guest` workload.
- Acceptance: counters are observed in a second workload or a dedicated gate.

### ISS-06 — Accelerator and SIMT Linux workload coverage
- Status: Open | Priority: P2
- Source: [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items), [docs/performance/coverage.md](performance/coverage.md)
- TODO: Gap GAP-07 — Linux workload coverage for the `virt-accel`/`virt-simt` domains.
- Acceptance: a manifest workload exercises accelerator/SIMT commands with real evidence.

### ISS-07 — parallel-batch CLI/API coverage
- Status: Open | Priority: P2
- Source: [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items), [docs/CLI.md §2](CLI.md#2-profiles-and-boards)
- TODO: Gap GAP-06 — cover the `parallel-batch` leaf at the CLI/API level.
- Acceptance: a hermetic test exercises `machine::run_parallel` equivalence and CLI exposure.

### ISS-08 — PMP/MMU negative-path coverage
- Status: Open | Priority: P2
- Source: [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items), [docs/VERIFICATION.md](VERIFICATION.md)
- TODO: Gap GAP-08 — negative-path tests for PMP and MMU fault classes.
- Acceptance: a directed suite covers PMP/MMU fault classes with pinned expectations.

### ISS-09 — CMO extensions Zicbom/Zicboz/Zicbop
- Status: Deferred (concrete consumer required) | Priority: P2
- Source: [docs/ISA.md §6](ISA.md#6-not-included-in-this-release), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-uncovered-specs)
- TODO: Gap GAP-09 — implement CMO after a consumer defines observable effects.
- Acceptance: ADR with profile impact and oracle; typed decode/execution and guest evidence.

### ISS-10 — Additional unprivileged ISA breadth
- Status: Open | Priority: P2
- Source: [docs/ISA.md §6](ISA.md#6-not-included-in-this-release), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-uncovered-specs)
- TODO: Gap GAP-10 — RV32/RV64E, hints, Zimop/Zicond, Zawrs/Zacas/Zabha/Zalasr, Ztso,
  Q/Zfh/BF16/Zfa, Zvfh, Zfinx family, Zc*, remaining B, scalar/vector crypto, Zilsd/Zclsd.
- Acceptance: each accepted ratified group closes its completeness-matrix row with decode
  and execution evidence and unchanged frozen profiles.

### ISS-11 — Additional privileged and system ISA breadth
- Status: Open | Priority: P2
- Source: [docs/ISA.md §6](ISA.md#6-not-included-in-this-release), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-uncovered-specs)
- TODO: Gap GAP-12 — Smstateen/Ssstateen, Smcsrind/Sscsrind, Smepmp, Smcntrpmf, Smrnmi,
  Smcdeleg, Smdbltrp/Ssdbltrp, Smctr, Sscofpmf, pointer masking, CFI controls, Svpbmt,
  Svnapot, Svinval, Svvptc, Svade, debug triggers beyond the GDB frontend.
- Acceptance: each accepted ratified group closes its matrix row with CSR legality and
  guest evidence; GDB RSP stays a debug frontend, not the Debug spec.

### ISS-12 — Security, isolation, and IOMMU extensions
- Status: Deferred (concrete scenario required) | Priority: P3
- Source: [docs/ISA.md §6](ISA.md#6-not-included-in-this-release), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-uncovered-specs)
- TODO: Gap GAP-11 — Smmtt, CoVE/AP-TEE, IOMMU/IOPMP after a threat model and first ADR.
- Acceptance: ADR selects a first implementable subset; guest/negative tests prove the
  isolation property.

### ISS-13 — ROB and decoupled queue local timing
- Status: Deferred (pre-R3 gate) | Priority: P1
- Source: [docs/architecture/timing-perf.md](architecture/timing-perf.md), [docs/adr/0026-deterministic-timing-rob-local-model-and-offline-feedback.md](adr/0026-deterministic-timing-rob-local-model-and-offline-feedback.md)
- TODO: TIM-01 — deterministic analytic ROB/queue timing model in the `timing` crate.
- Acceptance: typed config/pipeline/queue sub-models with replay determinism; existing
  timing rows unchanged under default config.

### ISS-14 — GEM5 pipeline reference harness
- Status: Deferred (pre-R3 gate) | Priority: P1
- Source: [docs/architecture/timing-perf.md](architecture/timing-perf.md)
- TODO: TIM-02 — env-located pinned GEM5 harness consuming simIR traces.
- Acceptance: reproducible reference rows with pinned provenance; absent GEM5 skips cleanly.

### ISS-15 — Memory-system, multi-hart, and hazard timing
- Status: Deferred (pre-R3 gate) | Priority: P2
- Source: [docs/architecture/timing-perf.md](architecture/timing-perf.md)
- TODO: TIM-03 — TLB-miss/page-walk, store-load forwarding, structural hazards, multi-hart
  contention as configurable timing sub-models.
- Acceptance: directed microbenchmarks with pinned deltas; default single-hart rows unchanged.

### ISS-16 — Offline calibration and op-graph timing dialect
- Status: Deferred (pre-R3 gate) | Priority: P2
- Source: [docs/adr/0026-deterministic-timing-rob-local-model-and-offline-feedback.md](adr/0026-deterministic-timing-rob-local-model-and-offline-feedback.md)
- TODO: TIM-04 — offline calibration with pinned provenance and a separate timing/op-graph
  dialect.
- Acceptance: every accepted calibration replays to the same score; no runtime inference.

### ISS-17 — External co-sim bridge runtime
- Status: Deferred (R2/R3 trace surfaces) | Priority: P2
- Source: [docs/architecture/extension-seams.md](architecture/extension-seams.md)
- TODO: COSIM-01 — real bridge forwarding selected MMIO/IRQ transactions to an external
  endpoint.
- Acceptance: loopback plus one pinned real-endpoint probe; per-device equivalence tests.

### ISS-18 — TLM, Fast Models, and LISA adapters
- Status: Deferred (licensed pinned target required) | Priority: P3
- Source: [docs/architecture/extension-seams.md](architecture/extension-seams.md)
- TODO: COSIM-02 — optional TLM/AMBA PV, Fast Models, and LISA/ADL adapters over COSIM-01.
- Acceptance: codec/projection tests and a reproducible endpoint log on the pinned target.

### ISS-19 — RVFI trace and Verilator lockstep
- Status: Deferred (pinned RTL target required) | Priority: P2
- Source: [docs/VERIFICATION.md](VERIFICATION.md), [docs/architecture/extension-seams.md](architecture/extension-seams.md)
- TODO: RTL-01 — RVFI-compatible retire trace and an env-gated Verilator lockstep harness.
- Acceptance: first-difference reporting on pinned workloads; missing toolchain skips cleanly.

### ISS-20 — Compliance, random DV, and formal hooks
- Status: Deferred (RTL-01 optional, CI assets) | Priority: P2
- Source: [docs/VERIFICATION.md](VERIFICATION.md)
- TODO: DV-01 — upstream suites, controlled random generation, and bounded formal/Sail hooks.
- Acceptance: env-gated summaries with explicit claim scope; no unqualified formal claim.

### ISS-21 — KVM host completeness
- Status: Deferred (marker-level KVM gate today) | Priority: P2
- Source: [docs/VERIFICATION.md §5](VERIFICATION.md#5-linux-workload-gate)
- TODO: HOST-01 — SBI/interrupt/guest-OS handling, checkpoint support, and multi-hart
  validation beyond the marker-level KVM gate.
- Acceptance: expanded Linux KVM host gates with checkpoint/resume equivalence.

### ISS-22 — Additional platform devices and board presets
- Status: Deferred (concrete consumer required) | Priority: P3
- Source: [docs/CLI.md §2](CLI.md#2-profiles-and-boards), [docs/architecture/board-machine.md](architecture/board-machine.md)
- TODO: PLAT-01 — demand-driven devices, services, and board presets with QEMU golden-gate
  equivalence where a model exists.
- Acceptance: board/device contract added to architecture docs; evidence row or recorded
  limitation.

### ISS-23 — Official list and dependency change tracking
- Status: Open | Priority: P1
- Source: [docs/REFERENCES.md](REFERENCES.md), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-uncovered-specs)
- TODO: PROC-01 — repeatable sync of official ISA stages and pinned dependencies.
- Acceptance: every pinned source has an official stage/version field; each delta maps to a
  no-action, matrix update, ADR proposal, or evidence update.

### ISS-24 — Documentation drift and developer-experience gate
- Status: Open | Priority: P2
- Source: [docs/dev/README.md](dev/README.md), [scripts/check-docs.sh](../scripts/check-docs.sh)
- TODO: PROC-02 — developer docs stay accurate as interfaces evolve.
- Acceptance: link/source checks and fresh-reader walkthroughs resolve end to end.

### ISS-25 — Hybrid knowledge-base retrieval
- Status: Deferred (corpus size or user need) | Priority: P3
- Source: [tools/kb/README.md](../tools/kb/README.md)
- TODO: TOOL-01 — optional semantic retrieval over the deterministic lexical KB path.
- Acceptance: hybrid mode improves declared metrics without breaking citation accuracy.

### ISS-26 — KVM guest SMP and Zk crypto A/B
- Status: Open | Priority: P1
- Source: [docs/VERIFICATION.md §5](VERIFICATION.md#5-linux-workload-gate)
- TODO: WORK-01 W3 remainder — Linux-as-KVM-guest from UP to SMP and a Zk crypto A/B on the
  shared 7.3 tree.
- Acceptance: marker/differential gates for SMP KVM guest and Zk workloads; asset pins
  recorded in REFERENCES.md.

### ISS-27 — O3b two-stage TLB/permission cache
- Status: Rejected (entry gates not met) | Priority: P3
- Source: [docs/architecture/timing-perf.md](architecture/timing-perf.md)
- TODO: PERF-06 — combined VS-stage + G-stage leaf/permission cache.
- Rejection: no VS-heavy gate, no measured win, or any permission/A-D/fault divergence
  closes the item; the canonical path is unchanged.

### ISS-28 — Native DBT and intra-machine hart threading
- Status: Deferred (spike-gated by ADR 0029) | Priority: P2
- Source: [docs/adr/0029-jit-leaf-evaluation-killed.md](adr/0029-jit-leaf-evaluation-killed.md)
- TODO: PERF-08 N3-N4 — isolated DBT and intra-machine threading leaves behind kill-or-adopt
  spikes.
- Acceptance: re-adoption ADR plus real-workload makespan and equivalence evidence; until
  then `native` remains unavailable.

## Covered capabilities

Capabilities below are covered (已覆盖): delivered, evidenced in the release documents,
and removed from tracking. This section is a summary index only.

| Capability group | Release evidence |
|---|---|
| Core ISA contracts and frozen base | [docs/ISA.md](ISA.md), [docs/VERIFICATION.md](VERIFICATION.md) |
| CPU vector integer (`rvv`) and full V FP (`rvv-fp`) | [docs/ISA.md](ISA.md), [docs/VERIFICATION.md](VERIFICATION.md) |
| NPU accelerator, matrix tile, host-SIMD, SIMT domains | [docs/FEATURES.md §9](FEATURES.md#9-accelerator-and-simt-domains--accel-simt), [docs/VERIFICATION.md](VERIFICATION.md) |
| Two-axis acceleration model and leaf tuning | [docs/CLI.md §2](CLI.md#2-profiles-and-boards),<br>[docs/adr/0040-two-axis-accuracy-speed-acceleration-model.md](adr/0040-two-axis-accuracy-speed-acceleration-model.md) |
| Unified Linux workload harness (five workloads, KVM UP) | [docs/VERIFICATION.md §5](VERIFICATION.md#5-linux-workload-gate) |
| R2 baseline, option matrix, selection guide, boot baselines, coverage evidence | [docs/performance/](performance/r2-baseline.md), [docs/performance/option-matrix.md](performance/option-matrix.md),<br>[docs/performance/selection-guide.md](performance/selection-guide.md), [docs/performance/boot-baselines.md](performance/boot-baselines.md),<br>[docs/performance/coverage.md](performance/coverage.md) |

## Maintenance rule

Each documentation update either closes and removes one or more issues, or abolishes,
splits, or adjusts existing issues so this list stays identical to the current repository
state. Release documents never carry free-floating TODO items; every uncovered statement
links to an issue above.
