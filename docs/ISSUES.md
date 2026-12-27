# Global issue register

This register owns every outstanding work item in the repository across all technical
directions: ISA/coverage (`COV-`, `ISA-`), timing (`TIM-`), co-simulation and RTL
(`COSIM-`, `RTL-`), DV (`DV-`), virtualization runtime (`HOST-`), platform (`PLAT-`),
process and tooling (`PROC-`, `TOOL-`), and performance (`PERF-`). Identifiers encode
their domain, are globally unique, are never reused, and retired numbers stay vacant.
One register plus [TODO.md](../TODO.md) is the only work-tracking surface.

## Status model

| Status | Meaning |
|---|---|
| Covered (已覆盖) | Delivered, evidenced in release documents, and removed from the issue list. The release documents are the record; nothing is re-tracked here. |
| Open (已规划) | A concrete acceptance criterion is defined and the item is in the global TODO list. |
| Deferred / Rejected (延期/拒绝) | Deliberately postponed to a named trigger, or evaluated and rejected with the decision recorded. |

Phase tags: `R1` performance/baseline, `R2` CPU vector/matrix/SIMD/NPU domains (complete),
`R3` timing/pipeline, `R5` ISA/profile/runtime/platform expansion, `R4` co-simulation/RTL/DV,
`Continuous` process/tooling. Score = `0.45 × P + 0.30 × (6 − R) + 0.25 × (6 − E)`;
`P` priority 1..5 (P0=5, P1=4, P2=3, P3=2), `R` risk 1..5, `E` effort 1..5.

## Coverage summary

[//]: # (coverage-summary:start)
Latest workload coverage: `52` real / `81` formal / `67` none cells.
Full per-feature matrix, evidence metadata, and gap ranking live in
[ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items). Coverage gaps are tracked
by [COV-01](#cov-01) through [COV-08](#cov-08) and [ISA-01](#isa-01) through [ISA-04](#isa-04).

| Workload | Profile | Real cells | Formal cells | None cells |
|---|---|---:|---:|---:|
| base | base | 9 | 6 | 10 |
| llama2-int8 | base | 9 | 6 | 10 |
| isp-conv | base | 10 | 5 | 10 |
| crypto | base | 10 | 5 | 10 |
| kvm-guest | hypervisor-aia | 14 | 8 | 3 |
| llm-ops | base | 0 | 15 | 10 |
| stack | base | 0 | 15 | 10 |
| kvm-smp | hypervisor-aia | 0 | 21 | 4 |
[//]: # (coverage-summary:end)

## Issue index

| ID | Title | Stage | Category | Status | Priority | P | R | E | Score |
|---|---|---|---|---|---|---:|---:|---:|---:|
| [COV-01](#cov-01) | Linux RVV workload real-execution coverage | R5 | COVERAGE | Open | P0 | 5 | 3 | 3 | 3.90 |
| [COV-02](#cov-02) | Profile matrix Linux workload coverage | R5 | COVERAGE | Open | P1 | 4 | 2 | 2 | 4.00 |
| [COV-03](#cov-03) | Kernel F/D/A/B real-execution sampling | R5 | COVERAGE | Open | P1 | 4 | 2 | 2 | 4.00 |
| [COV-04](#cov-04) | SMP Linux boot workload gate | R5 | COVERAGE | Open | P1 | 4 | 3 | 3 | 3.45 |
| [COV-05](#cov-05) | Zicntr/Zihpm workload coverage | R5 | COVERAGE | Open | P1 | 4 | 2 | 2 | 4.00 |
| [COV-06](#cov-06) | Accelerator and SIMT Linux workload coverage | R5 | COVERAGE | Open | P2 | 3 | 3 | 4 | 2.75 |
| [COV-07](#cov-07) | parallel-batch CLI/API coverage | R5 | COVERAGE | Open | P2 | 3 | 2 | 2 | 3.55 |
| [COV-08](#cov-08) | PMP/MMU negative-path coverage | R5 | COVERAGE | Open | P2 | 3 | 2 | 2 | 3.55 |
| [COV-09](#cov-09) | KVM guest SMP and Zk crypto A/B | R5 | COVERAGE | Open | P1 | 4 | 3 | 3 | 3.45 |
| [COV-10](#cov-10) | LLM core-operator workload gate (`llm-ops`) | R5 | COVERAGE | Open | P1 | 4 | 3 | 3 | 3.45 |
| [COV-11](#cov-11) | Full-tech-stack workload gate (`stack`) | R5 | COVERAGE | Open | P1 | 4 | 3 | 3 | 3.45 |
| [COV-12](#cov-12) | Full-kernel, driver, and distro-rootfs coverage | R5 | COVERAGE | Deferred | P2 | 3 | 4 | 5 | 2.20 |
| [COV-13](#cov-13) | Real-data workload realism (synthetic-input boundary) | R5 | COVERAGE | Deferred | P2 | 3 | 3 | 4 | 2.75 |
| [ISA-01](#isa-01) | CMO extensions Zicbom/Zicboz/Zicbop | R5 | ISA | Deferred | P2 | 2 | 3 | 4 | 2.30 |
| [ISA-02](#isa-02) | Security, isolation, and IOMMU extensions | R5 | ISA | Deferred | P3 | 2 | 5 | 5 | 1.45 |
| [ISA-03](#isa-03) | Additional unprivileged ISA breadth | R5 | ISA | Open | P2 | 3 | 3 | 4 | 2.75 |
| [ISA-04](#isa-04) | Additional privileged and system ISA breadth | R5 | ISA | Open | P2 | 3 | 3 | 4 | 2.75 |
| [ISA-05](#isa-05) | RVA23.1/RVB23.1 profile refresh and Zibi intake | R5 | ISA | Open | P2 | 3 | 3 | 3 | 3.00 |
| [TIM-03](#tim-03) | Memory-system, multi-hart, and hazard timing | R3 | TIMING | Open | P2 | 3 | 4 | 4 | 2.45 |
| [TIM-04](#tim-04) | Offline calibration and op-graph timing dialect | R3 | TIMING | Open | P2 | 3 | 4 | 4 | 2.45 |
| [TIM-05](#tim-05) | GEM5 RVV vector timing reference extension | R3 | TIMING | Deferred | P2 | 3 | 4 | 4 | 2.45 |
| [TIM-06](#tim-06) | Cache-dimension parity and typed cache-hierarchy dialect | R3 | TIMING | Open | P1 | 4 | 3 | 4 | 3.20 |
| [TIM-07](#tim-07) | Offline O3/DSE surrogate feedback and external AI plugin | R3 | TIMING | Open | P2 | 3 | 4 | 4 | 2.45 |
| [COSIM-01](#cosim-01) | External co-sim bridge runtime | R4 | COSIM | Deferred | P2 | 3 | 4 | 4 | 2.45 |
| [COSIM-02](#cosim-02) | TLM, Fast Models, and LISA adapters | R4 | COSIM | Deferred | P3 | 2 | 4 | 4 | 2.00 |
| [RTL-01](#rtl-01) | RVFI trace and Verilator lockstep | R4 | COSIM | Deferred | P2 | 3 | 4 | 4 | 2.45 |
| [DV-01](#dv-01) | Compliance, random DV, and formal hooks | R4 | DV | Open | P2 | 3 | 3 | 4 | 2.75 |
| [DV-02](#dv-02) | Sail/Spike differential and RVVTS vector compliance | R4 | DV | Deferred | P2 | 3 | 3 | 4 | 2.75 |
| [DV-03](#dv-03) | E-Trace 2.0 trace output conformance | R4 | DV | Deferred | P3 | 2 | 3 | 4 | 2.30 |
| [DV-04](#dv-04) | Frozen QEMU oracle delta probe and re-pin decision | R4 | DV | Deferred | P2 | 3 | 3 | 3 | 3.00 |
| [DV-05](#dv-05) | `kvm-smp` QEMU oracle SMP flag parity | R4 | DV | Deferred | P3 | 2 | 2 | 2 | 3.10 |
| [HOST-01](#host-01) | KVM host completeness | R5 | RUNTIME | Deferred | P2 | 3 | 3 | 4 | 2.75 |
| [HOST-02](#host-02) | Linux 7.5 KVM RISC-V host delta adoption | R5 | RUNTIME | Deferred | P2 | 3 | 3 | 3 | 3.00 |
| [HOST-03](#host-03) | KVM guest second-vCPU preemption gap | R5 | RUNTIME | Deferred | P2 | 3 | 4 | 4 | 2.45 |
| [PLAT-01](#plat-01) | Additional platform devices and board presets | R5 | PLATFORM | Deferred | P3 | 2 | 3 | 3 | 2.55 |
| [PLAT-02](#plat-02) | RISC-V Server Platform v1.0 baseline profile | R5 | PLATFORM | Deferred | P3 | 2 | 3 | 4 | 2.30 |
| [PLAT-03](#plat-03) | Zephyr RTOS boot and SMP workload gate | R5 | PLATFORM | Deferred | P2 | 3 | 2 | 2 | 3.55 |
| [PLAT-04](#plat-04) | OpenHarmony RISC-V platform entry | R5 | PLATFORM | Deferred | P2 | 3 | 4 | 4 | 2.45 |
| [PLAT-05](#plat-05) | AOSP Android RVA23 target study | R5 | PLATFORM | Deferred | P2 | 3 | 5 | 5 | 1.90 |
| [PLAT-06](#plat-06) | QNX 8 RISC-V evaluation watch | R5 | PLATFORM | Deferred | P3 | 2 | 5 | 4 | 1.70 |
| [PLAT-07](#plat-07) | Community and vendor platform direction watchlist | R5 | PLATFORM | Deferred | P3 | 2 | 3 | 2 | 2.80 |
| [PROC-01](#proc-01) | Official list and dependency change tracking | Continuous | TOOLING | Open | P1 | 4 | 2 | 3 | 3.75 |
| [PROC-02](#proc-02) | Documentation drift and developer-experience gate | Continuous | TOOLING | Open | P2 | 3 | 2 | 3 | 3.30 |
| [TOOL-01](#tool-01) | Hybrid knowledge-base retrieval | Continuous | TOOLING | Deferred | P3 | 2 | 3 | 3 | 2.55 |
| [TOOL-02](#tool-02) | Renderer-safe Markdown maintenance | Continuous | TOOLING | Open | P2 | 3 | 2 | 2 | 3.55 |

Covered capabilities (已覆盖) are closed and described by the release documents; the
largest completed groups are summarized in the [covered section](#covered-capabilities).

## Issue details

### COV-01

**Linux RVV workload real-execution coverage**

- Stage/Category: R5 / COVERAGE | Status: Open | Priority: P0
- Source: [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items)
- TODO: Gap GAP-01 — build a Linux workload that executes `Zve64x`/`V` instructions for real.
- Acceptance: the workload boots to its stop marker on the `rvv`/`rvv-fp` profiles; dump
  sampling records `Zve64x`/`V` as real coverage; steps/traps/checksum are pinned and
  entered in [ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items).

### COV-02

**Profile matrix Linux workload coverage**

- Stage/Category: R5 / COVERAGE | Status: Open | Priority: P1
- Source: [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items)
- TODO: Gap GAP-02 — real Linux workload coverage for `sstc`/`svadu`/`aia`/`hypervisor`/`rvv`.
- Acceptance: at least one manifest workload reports real coverage for each named profile.

### COV-03

**Kernel F/D/A/B real-execution sampling**

- Stage/Category: R5 / COVERAGE | Status: Open | Priority: P1
- Source: [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items)
- TODO: Gap GAP-04 — sample kernel-path F/D/A/B instruction execution.
- Acceptance: F/D/A/B instructions appear in the sampled dump logs of at least one workload.

### COV-04

**SMP Linux boot workload gate**

- Stage/Category: R5 / COVERAGE | Status: Open | Priority: P1
- Source: [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items), [dev/cli-config-testing.md §3](dev/cli-config-testing.md#3-workload-gate-architecture)
- TODO: Gap GAP-03 — promote an SMP Linux boot to the workload gate.
- Acceptance: an SMP manifest workload boots with pinned steps/traps/checksum against the
  frozen QEMU oracle.

### COV-05

**Zicntr/Zihpm workload coverage**

- Stage/Category: R5 / COVERAGE | Status: Open | Priority: P1
- Source: [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items)
- TODO: Gap GAP-05 — real coverage of `Zicntr`/`Zihpm` outside the `kvm-guest` workload.
- Acceptance: counters are observed in a second workload or a dedicated gate.

### COV-06

**Accelerator and SIMT Linux workload coverage**

- Stage/Category: R5 / COVERAGE | Status: Open | Priority: P2
- Source: [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items)
- TODO: Gap GAP-07 — Linux workload coverage for the `virt-accel`/`virt-simt` domains.
- Acceptance: a manifest workload exercises accelerator/SIMT commands with real evidence.

### COV-07

**parallel-batch CLI/API coverage**

- Stage/Category: R5 / COVERAGE | Status: Open | Priority: P2
- Source: [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items), [dev/cli-config-testing.md §1](dev/cli-config-testing.md#two-axis-acceleration)
- TODO: Gap GAP-06 — cover the `parallel-batch` leaf at the CLI/API level.
- Acceptance: a hermetic test exercises `machine::run_parallel` equivalence and CLI exposure.

### COV-08

**PMP/MMU negative-path coverage**

- Stage/Category: R5 / COVERAGE | Status: Open | Priority: P2
- Source: [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items), [dev/cli-config-testing.md §7](dev/cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence)
- TODO: Gap GAP-08 — negative-path tests for PMP and MMU fault classes.
- Acceptance: a directed suite covers PMP/MMU fault classes with pinned expectations.

### COV-09

**KVM guest SMP and Zk crypto A/B**

- Stage/Category: R5 / COVERAGE | Status: Open | Priority: P1
- Source: [dev/cli-config-testing.md §3](dev/cli-config-testing.md#3-workload-gate-architecture)
- TODO: WORK-01 W3 remainder — Linux-as-KVM-host SMP environment (`kvm-smp`: 2-hart SMP
  host + single-vCPU KVM guest) and a Zk crypto A/B on the shared 7.3 tree. A second
  guest vCPU (`KVM_CREATE_VCPU` id 1) is investigated but blocked on Linux kvm-riscv
  preemption under simIR's H extension; re-evaluate with Linux 7.5 (see HOST-02).
- Acceptance: marker/differential gates for the SMP KVM host workload and Zk workloads;
  asset pins recorded in
  [cli-config-testing.md §6](dev/cli-config-testing.md#6-pinned-upstream-assets-and-references).

### COV-10

**LLM core-operator workload gate (`llm-ops`)**

- Stage/Category: R5 / COVERAGE | Status: Open | Priority: P1
- Source: [dev/cli-config-testing.md §3](dev/cli-config-testing.md#3-workload-gate-architecture),
  [tests/linux/workloads/llm_ops.c](../tests/linux/workloads/llm_ops.c)
- TODO: run and pin the mandatory LLM operator classes on real Linux: int8 GEMM,
  multi-channel 3x3 convolution, and a transformer block core (RMSNorm, RoPE, fixed-point
  attention, SwiGLU MLP, residuals) — all freestanding and deterministic.
- Acceptance: `llm-ops` boots to `SIMIR_WORKLOAD_DONE llm-ops` with pinned
  steps/traps/checksum, matches the QEMU oracle, and its dump sampling feeds
  [ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items).

### COV-11

**Full-tech-stack workload gate (`stack`)**

- Stage/Category: R5 / COVERAGE | Status: Open | Priority: P1
- Source: [dev/cli-config-testing.md §3](dev/cli-config-testing.md#3-workload-gate-architecture),
  [tests/linux/workloads/stack.c](../tests/linux/workloads/stack.c)
- TODO: pin the end-to-end tech stack workload on real Linux: kernel features
  (fork/pipe/wait4, file ops, procfs, pid identity), device drivers exercised through
  ext4/virtio-blk and UART, and freestanding middleware (JSON round-trip, KV store, ring
  buffer, RLE codec).
- Acceptance: `stack` boots to `SIMIR_WORKLOAD_DONE stack` with pinned
  steps/traps/checksum, matches the QEMU oracle, and its dump sampling feeds
  [ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items).

### COV-12

**Full-kernel, driver, and distro-rootfs coverage**

- Stage/Category: R5 / COVERAGE | Status: Deferred (consumer required) | Priority: P2
- Source: [ISA.md §6](ISA.md#6-not-included-in-this-release-and-known-limitations),
  [workload analysis audit](audits/2026-12-27-workload-verification-analysis.md)
- TODO: extend beyond the lean kernel + freestanding rootfs with an opt-in
  full-config kernel/distro-rootfs scenario (NET/PCI/virtio-net/virtio-fs, glibc/gcc
  toolchain path, mainstream middleware stack) while keeping the lean gate frozen.
- Acceptance: an opt-in manifest workload boots a full-config kernel + distro rootfs
  with markers/checksum matched to the frozen QEMU oracle, or a recorded exclusion with
  evidence; default lean gate unchanged.

### COV-13

**Real-data workload realism (synthetic-input boundary)**

- Stage/Category: R5 / COVERAGE | Status: Deferred (dataset required) | Priority: P2
- Source: [workload analysis audit](audits/2026-12-27-workload-verification-analysis.md)
- TODO: add at least one real-data workload (pinned dataset or deterministic
  file-backed input) on top of the LCG/fixed-point workloads; keep synthetic pins frozen.
- Acceptance: a manifest workload consumes pinned real input with markers/checksum
  matched to the frozen QEMU oracle; asset digest recorded in
  [cli-config-testing.md §6](dev/cli-config-testing.md#6-pinned-upstream-assets-and-references).

### ISA-01

**CMO extensions Zicbom/Zicboz/Zicbop**

- Stage/Category: R5 / ISA | Status: Deferred (concrete consumer required) | Priority: P2
- Source: [docs/ISA.md §6](ISA.md#6-not-included-in-this-release-and-known-limitations), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages)
- TODO: Gap GAP-09 — implement CMO after a consumer defines observable effects.
- Acceptance: ADR with profile impact and oracle; typed decode/execution and guest evidence.

### ISA-02

**Security, isolation, and IOMMU extensions**

- Stage/Category: R5 / ISA | Status: Deferred (concrete scenario required) | Priority: P3
- Source: [docs/ISA.md §6](ISA.md#6-not-included-in-this-release-and-known-limitations), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages)
- TODO: Gap GAP-11 — Smmtt, CoVE/AP-TEE, IOMMU/IOPMP after a threat model and first ADR.
- Acceptance: ADR selects a first implementable subset; guest/negative tests prove the
  isolation property.

### ISA-03

**Additional unprivileged ISA breadth**

- Stage/Category: R5 / ISA | Status: Open | Priority: P2
- Source: [docs/ISA.md §6](ISA.md#6-not-included-in-this-release-and-known-limitations), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages)
- TODO: Gap GAP-10 — RV32/RV64E, hints, Zimop/Zicond, Zawrs/Zacas/Zabha/Zalasr, Ztso,
  Q/Zfh/BF16/Zfa, Zvfh, Zfinx family, Zc*, remaining B, scalar/vector crypto, Zilsd/Zclsd.
- Acceptance: each accepted ratified group closes its completeness-matrix row with decode
  and execution evidence and unchanged frozen profiles.

### ISA-04

**Additional privileged and system ISA breadth**

- Stage/Category: R5 / ISA | Status: Open | Priority: P2
- Source: [docs/ISA.md §6](ISA.md#6-not-included-in-this-release-and-known-limitations), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages)
- TODO: Gap GAP-12 — Smstateen/Ssstateen, Smcsrind/Sscsrind, Smepmp, Smcntrpmf, Smrnmi,
  Smcdeleg, Smdbltrp/Ssdbltrp, Smctr, Sscofpmf, pointer masking, CFI controls, Svpbmt,
  Svnapot, Svinval, Svvptc, Svade, debug triggers beyond the GDB frontend.
- Acceptance: each accepted ratified group closes its matrix row with CSR legality and
  guest evidence; GDB RSP stays a debug frontend, not the Debug spec.

### ISA-05

**RVA23.1/RVB23.1 profile refresh and Zibi intake**

- Stage/Category: R5 / ISA | Status: Open | Priority: P2
- Source: [docs/ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages)
- TODO: intake the RVA23.1/RVB23.1 ratified profile revisions and the newly ratified
  Zibi (branch-with-immediate) unprivileged extension; record any mandatory-group delta
  against the current RVA23U64 target.
- Dependency: PROC-01 (PROC-01 intake) before profile delta; overlaps ISA-03.
- Acceptance: each delta is dispositioned as matrix update, ADR proposal, or documented
  no-action; frozen profiles and oracle strings unchanged; evidence row updated.

### TIM-03

**Memory-system, multi-hart, and hazard timing**

- Stage/Category: R3 / TIMING | Status: Open | Priority: P2 | Risk: 4 | Effort: 4
- Goal: TLB-miss/page-walk, store-load forwarding, structural hazards, multi-hart contention.
- Dependency: TIM-01, TIM-02 (sequential); X2/X3 require TIM-02 comparison rows; X2 memory
  microbenchmarks feed TIM-06/TIM-07 cache sweeps.
- Phases: X1 single-hart hazards → X2 translation/memory system → X3 multi-hart timing.
- Acceptance: directed microbenchmarks with pinned deltas; default single-hart rows unchanged.

### TIM-04

**Offline calibration and op-graph timing dialect**

- Stage/Category: R3 / TIMING | Status: Open | Priority: P2 | Risk: 4 | Effort: 4
- Goal: offline scoring with pinned provenance plus a separate timing/op-graph dialect.
- Dependency: TIM-01, TIM-02 (sequential); T4-1/T4-2 dataset and provenance plus T4-3
  dialect are prerequisite surfaces for TIM-07.
- Phases: T4-1 dataset/scoring → T4-2 static provenance → T4-3 dialect → T4-4 optional IREE adapter.
- Acceptance: accepted calibration replays to the same score; no runtime inference.

### TIM-05

**GEM5 RVV vector timing reference extension**

- Stage/Category: R3 / TIMING | Status: Deferred | Priority: P2 | Risk: 4 | Effort: 4
- Trigger: TIM-02 harness accepted; a vector microbenchmark matrix is defined.
- Goal: extend the reference harness with GEM5 RVV 1.0 support and vector issue-queue/ROB
  occupancy measurements so vector commands are calibrated against an open reference model.
- Dependency: TIM-02 (sequential); can run in parallel with TIM-03/TIM-04 after TIM-02.
- Phases: vector benchmark definition → GEM5 RVV model pin → occupancy comparison rows.
- Acceptance: pinned RVV benchmark rows with documented GEM5 configuration and tolerances;
  absent GEM5 stays a clean skip.

### TIM-06

**Cache-dimension parity and typed cache-hierarchy dialect**

- Stage/Category: R3 / TIMING | Status: Open | Priority: P1 | Risk: 3 | Effort: 4
- Goal: bring the simIR timing cache dimension set to parity with the pinned GEM5
  classic-cache parameter set (level topology, sets/ways/line bytes, hit/tag/data/response
  latencies, MSHR/miss-buffer count and memory-level parallelism, prefetching,
  replacement/allocation/writeback policy, memory latency or organization) with names,
  hierarchy, and composition designed in simIR IR/dialect vocabulary and a pinned 1:1
  GEM5 mapping ([ADR 0043](adr/0043-offline-o3-dse-surrogate-feedback-plugin.md)).
- Dependency: TIM-02 (reference rows); TIM-03 X2 (memory microbenchmarks) and TIM-04 T4-3
  (dialect) before evidence; parallel with TIM-04 elsewhere.
- Phases: K1 dimension matrix and dialect schema → K2 timing cache model extension →
  K3 measured rows, unit tests, and ISA §6 limit update.
- Acceptance: every GEM5 classic-cache dimension is modeled with typed validation and
  unit tests or rejected at candidate admission; pinned 1:1 mapping record; measured rows
  on memory microbenchmarks; default timing rows byte-identical; no new Cargo dependency.

### TIM-07

**Offline O3/DSE surrogate feedback and external AI plugin**

- Stage/Category: R3 / TIMING | Status: Open | Priority: P2 | Risk: 4 | Effort: 4
- Goal: offline design-space-exploration feedback loop over pipeline, queue, and cache
  hierarchy candidates with a deterministic scorer, pinned GEM5 `RiscvO3CPU` reference
  rows, parallel candidate evaluation, and an env-located external AI plugin contract
  ([ADR 0043](adr/0043-offline-o3-dse-surrogate-feedback-plugin.md)).
- Dependency: TIM-02 (harness), TIM-04 (dataset/scoring, static provenance, op-graph
  dialect, IREE adapter), TIM-06 (cache dimensions); TIM-05 parallel after TIM-02.
- Phases: D1 pinned O3 preset, dataset schema and provenance → D2 deterministic scorer and
  typed candidate/profile schema → D3 staged search, active feedback, and parallel batch
  evaluation → D4 admission evidence and optional external plugin/IREE feature adapter
  with clean SKIP.
- Acceptance: replayed calibration yields the same score; candidate-to-measured-row
  mapping reproducible; absent plugin/GEM5 skips cleanly; default timing rows
  byte-identical; no runtime inference, new Cargo dependency, or dynamic plugin ABI.

### COSIM-01

**External co-sim bridge runtime**

- Stage/Category: R4 / COSIM | Status: Deferred | Priority: P2 | Risk: 4 | Effort: 4
- Trigger: TIM-01 trace schema available and a real endpoint is selectable.
- Goal: real bridge forwarding selected MMIO/IRQ transactions with native path as default.
- Dependency: TIM-01; B1/B2 may run in parallel with TIM-02 after TIM-01.
- Phases: B1 adapter boundary → B2 MMIO/IRQ forwarding → B3 real-endpoint probe → B4 evidence.
- Acceptance: loopback plus one pinned real-endpoint probe; per-device equivalence tests.

### COSIM-02

**TLM, Fast Models, and LISA adapters**

- Stage/Category: R4 / COSIM | Status: Deferred | Priority: P3 | Risk: 4 | Effort: 4
- Trigger: COSIM-01 accepted and a licensed pinned target is available.
- Goal: optional TLM/AMBA PV, Fast Models, and LISA/ADL adapters over COSIM-01.
- Dependency: COSIM-01 (sequential).
- Phases: T1 TLM/AMBA mapping → T2 Fast Models endpoint → T3 LISA/ADL metadata export.
- Acceptance: codec/projection tests and reproducible endpoint log on the pinned target.

### RTL-01

**RVFI trace and Verilator lockstep**

- Stage/Category: R4 / COSIM | Status: Deferred | Priority: P2 | Risk: 4 | Effort: 4
- Trigger: TIM-01 trace export and a pinned RTL target (Rocket/CVA6/BOOM/Coral NPU candidate).
- Goal: RVFI-compatible retire trace and env-gated Verilator lockstep with first-difference.
- Dependency: TIM-01; R1 schema can run in parallel with TIM-02.
- Phases: R1 RVFI schema/export → R2 target pin/harness → R3 lockstep evidence.
- Acceptance: first-difference reporting on pinned workloads; missing toolchain skips cleanly.

### DV-01

**Compliance, random DV, and formal hooks**

- Stage/Category: R4 / DV | Status: Open | Priority: P2 | Risk: 3 | Effort: 4
- Goal: upstream suite adapters, controlled random differential growth, bounded formal/Sail hooks.
- Dependency: CI assets; can run in parallel with TIM-01 and RTL-01.
- Phases: D1 upstream suite adapter → D2 random differential growth → D3 formal/Sail hooks → D4 coverage integration.
- Acceptance: env-gated summaries with explicit claim scope; no unqualified formal claim.

### DV-02

**Sail/Spike differential and RVVTS vector compliance**

- Stage/Category: R4 / DV | Status: Deferred | Priority: P2 | Risk: 3 | Effort: 4
- Trigger: DV-01 D1 adapter accepted; upstream Sail reference model pinned.
- Goal: add Sail-RISC-V reference comparison (default for ACT4, Spike fallback) and RVVTS
  vector compliance coverage, targeting the reported RVV negative-test deviations.
- Dependency: DV-01 (sequential); can run in parallel with RTL-01.
- Phases: Sail reference pin → RVVTS adapter → deviation triage with Spike fallback.
- Acceptance: pinned pass/fail summary with every deviation classified and attributed.

### DV-03

**E-Trace 2.0 trace output conformance**

- Stage/Category: R4 / DV | Status: Deferred | Priority: P3 | Risk: 3 | Effort: 4
- Trigger: RTL-01 RVFI trace accepted; a trace-consumer benchmark exists.
- Goal: evaluate and, if accepted, emit E-Trace 2.0 encoded retire trace for external decoders.
- Dependency: RTL-01 (sequential).
- Phases: scope decision → encoder → decoder round-trip evidence.
- Acceptance: round-trip against a pinned decoder; no default dependency.

### DV-04

**Frozen QEMU oracle delta probe and re-pin decision**

- Stage/Category: R4 / DV | Status: Deferred | Priority: P2 | Risk: 3 | Effort: 3
- Trigger: a milestone needs a behaviour fixed after 11.1.3 (IMSIC stride, G-stage A/D
  write permission, Svnapot PTE check, virtual-instruction on svinval, LCOFI), or an
  oracle-release ADR is opened.
- Goal: probe QEMU 11.2.0/master deltas against the frozen 11.1.3 oracle and record the
  decision (keep 11.1.3, re-pin, or add a reference-only fork) without silent drift.
- Dependency: none active; can run alongside R3 once triggered.
- Phases: delta inventory → behavioural probes → ADR decision.
- Acceptance: each delta has a probe and a row in
  [cli-config-testing.md §6](dev/cli-config-testing.md#6-pinned-upstream-assets-and-references);
  the frozen oracle stays unchanged unless an ADR supersedes it.

### DV-05

**`kvm-smp` QEMU oracle SMP flag parity**

- Stage/Category: R4 / DV | Status: Deferred | Priority: P3 | Risk: 2 | Effort: 2
- Trigger: oracle timeout budget is raised or the QEMU boot window can be shortened.
- Goal: run the `kvm-smp` QEMU oracle with `-smp 2` so it matches simIR's 2-hart host
  instead of `-smp 1`.
- Dependency: none active; parallel with DV-04.
- Phases: timeout/boot-window measurement → `-smp 2` oracle run → pin update if matched.
- Acceptance: oracle with `-smp 2` runs within budget and markers/checksum match simIR;
  otherwise the documented `-smp 1` parity note stays in `workloads_linux.rs`.

### HOST-01

**KVM host completeness**

- Stage/Category: R5 / RUNTIME | Status: Deferred | Priority: P2 | Risk: 3 | Effort: 4
- Trigger: hypervisor-aia gates (covered) and a concrete guest-OS scenario.
- Goal: move beyond marker-level KVM gate to SBI/interrupts, guest OS, checkpoint, SMP.
- Dependency: hypervisor-aia gates; can run in parallel with TIM-01.
- Phases: K1 gate gap matrix → K2 interrupts/guest OS → K3 checkpoint/SMP → K4 evidence.
- Acceptance: expanded Linux KVM host gates with checkpoint/resume equivalence.

### HOST-02

**Linux 7.5 KVM RISC-V host delta adoption**

- Stage/Category: R5 / RUNTIME | Status: Deferred | Priority: P2 | Risk: 3 | Effort: 3
- Trigger: HOST-01 K1 gap matrix accepted; Linux 7.5 KVM RISC-V change set pinned.
- Goal: cover Linux 7.5 KVM RISC-V deltas: G-stage PTE age, XArray hart-vCPU MSI
  injection, misaligned MMIO fault redirect, dirty-log and G-stage TLB flush/yield
  callbacks, IMSIC `vsfile_lock`, and PREEMPT_RT fixes.
- Dependency: HOST-01 (sequential).
- Phases: delta inventory → trap/injection parity tests → Linux 7.5 gate refresh.
- Acceptance: each delta mapped to a test or an explicit limitation; existing 7.3 gates unchanged.

### HOST-03

**KVM guest second-vCPU preemption gap**

- Stage/Category: R5 / RUNTIME | Status: Deferred | Priority: P2 | Risk: 4 | Effort: 4
- Trigger: Linux 7.5 KVM delta adoption or a kvm-riscv guest preemption fix is pinned.
- Goal: root-cause the observed `KVM_CREATE_VCPU` id 1 `KVM_RUN` non-return in the
  `kvm-smp` experiment (missing guest preemption/interrupt path in Linux kvm-riscv on
  simIR H/AIA) and close it or record the limitation with a pinned trace.
- Dependency: HOST-02 (sequential); related single-vCPU gate in COV-09.
- Phases: root-cause trace → minimal H/AIA fix or recorded limitation → 2-vCPU guest gate.
- Acceptance: either a 2-vCPU guest marker gate pinned, or a recorded limitation with
  pinned failing trace and follow-up ADR; the single-vCPU `kvm-smp` gate stays unchanged.

### PLAT-01

**Additional platform devices and board presets**

- Stage/Category: R5 / PLATFORM | Status: Deferred | Priority: P3 | Risk: 3 | Effort: 3
- Trigger: concrete consumer or board requirement.
- Goal: demand-driven devices, services, and board presets with QEMU golden-gate equivalence.
- Dependency: external consumer; can run in parallel with all tracks.
- Phases: P1 board/device contract → P2 native device/registry → P3 machine/CLI → P4 oracle evidence.
- Acceptance: board/device contract in architecture docs; evidence row or recorded limitation.

### PLAT-02

**RISC-V Server Platform v1.0 baseline profile**

- Stage/Category: R5 / PLATFORM | Status: Deferred | Priority: P3 | Risk: 3 | Effort: 4
- Trigger: a server-class board consumer exists and PLAT-01 P1 contract is accepted.
- Goal: assess RISC-V Server Platform v1.0 required devices, firmware, and interrupt model
  against the current virt board and record the gap set or an exclusion.
- Dependency: PLAT-01 (sequential).
- Phases: gap analysis → selected deltas → board profile evidence or recorded exclusion.
- Acceptance: published gap matrix; no board preset without golden evidence.

### PLAT-03

**Zephyr RTOS boot and SMP workload gate**

- Stage/Category: R5 / PLATFORM | Status: Deferred | Priority: P2 | Risk: 2 | Effort: 2
- Trigger: an RTOS or embedded consumer, or R2 workload headroom.
- Goal: boot an upstream Zephyr RISC-V image on the `virt` board to a shell or sample marker
  and cover deterministic SMP plus one driver path.
- Dependency: PLAT-01 (device presets); can run in parallel with the Linux workload rows.
- Phases: P1 env-located asset pin and build note → P2 marker gate → P3 SMP and
  shell/sample gate → P4 evidence row or recorded limitation.
- Acceptance: pinned image digest; marker/console gate passes; evidence row or recorded
  limitation.
- Assessment: [platform workload ambition assessment](audits/2026-12-27-platform-workload-ambition-assessment.md).

### PLAT-04

**OpenHarmony RISC-V platform entry**

- Stage/Category: R5 / PLATFORM | Status: Deferred | Priority: P2 | Risk: 4 | Effort: 4
- Trigger: a concrete device or consumer target with a pinned image or build recipe.
- Goal: assess the lightweight MCU-class entry separately from the Linux-based standard
  system and publish the device and rootfs gap set.
- Dependency: PLAT-01 → PLAT-04; standard system also depends on COV-12 rootfs evidence.
- Phases: P1 asset and build assessment → P2 lightweight marker gate or recorded exclusion
  → P3 standard-system boot gate → P4 evidence and limitations.
- Acceptance: gap matrix published; a gate or recorded exclusion; no bundled image.
- Assessment: [platform workload ambition assessment](audits/2026-12-27-platform-workload-ambition-assessment.md).

### PLAT-05

**AOSP Android RVA23 target study**

- Stage/Category: R5 / PLATFORM | Status: Deferred | Priority: P2 | Risk: 5 | Effort: 5
- Trigger: an RVA23 profile and device route, an A3 rich-OS gate, and a concrete consumer
  with an env-located AOSP image.
- Goal: headless marker-class RVA23 AOSP boot study; framework, graphics, and conformance
  workloads stay outside this release.
- Dependency: ISA-01, ISA-05 → PLAT-05; PLAT-01, COV-12.
- Phases: P1 profile/device gap matrix → P2 boot-chain inventory → P3 marker or shell gate
  or recorded exclusion.
- Acceptance: gap matrix published; no display, graphics, or conformance claim without
  evidence; images stay env-located and unbundled.
- Assessment: [platform workload ambition assessment](audits/2026-12-27-platform-workload-ambition-assessment.md).

### PLAT-06

**QNX 8 RISC-V evaluation watch**

- Stage/Category: R5 / PLATFORM | Status: Deferred | Priority: P3 | Risk: 5 | Effort: 4
- Trigger: an official QNX SDP RISC-V BSP plus a properly licensed evaluation image
  supplied by the owner.
- Goal: evaluate feasibility and licensing boundaries only; no download, bundling, or CI
  fetch of proprietary images.
- Dependency: none internal; waits on the vendor BSP.
- Phases: P1 vendor BSP and license check → P2 licensed evaluation scope → P3 marker gate
  or recorded exclusion.
- Acceptance: recorded exclusion (SDP 8.0.x targets x86_64 and AArch64 only) or a licensed
  marker gate with an owner-provided image.
- Assessment: [platform workload ambition assessment](audits/2026-12-27-platform-workload-ambition-assessment.md).

### PLAT-07

**Community and vendor platform direction watchlist**

- Stage/Category: R5 / PLATFORM | Status: Deferred | Priority: P3 | Risk: 3 | Effort: 2
- Trigger: a concrete consumer, a legal asset path, and a golden or recorded-limitation
  evidence route.
- Goal: maintain one watchlist for RVA23 distribution targets, Server Platform and
  UEFI/ACPI, FreeBSD/Xen/OP-TEE, the RTOS family, and vendor boards and verticals; spin off
  a dedicated issue only on trigger.
- Dependency: PLAT-02 (Server Platform), ISA-05 (profile refresh), PROC-01 (scan).
- Phases: W1 watchlist entries and signals → W2 trigger review per direction → W3 spin-off
  issue or recorded exclusion.
- Acceptance: watchlist rows in the assessment stay current at each R2 review; every
  trigger decision is recorded.
- Assessment: [platform workload ambition assessment](audits/2026-12-27-platform-workload-ambition-assessment.md).

### PROC-01

**Official list and dependency change tracking**

- Stage/Category: Continuous / TOOLING | Status: Open | Priority: P1 | Risk: 2 | Effort: 3
- Goal: repeatable sync of official ISA stages, non-ISA lists, and pinned dependencies.
- Dependency: none; can run in parallel with every track.
- Phases: P1 source register → P2 sync checklist → P3 disposition loop.
- Acceptance: every pinned source has an official stage/version; each delta maps to
  no-action, matrix update, ADR proposal, or evidence update.

### PROC-02

**Documentation drift and developer-experience gate**

- Stage/Category: Continuous / TOOLING | Status: Open | Priority: P2 | Risk: 2 | Effort: 3
- Goal: developer docs stay accurate as interfaces evolve.
- Dependency: none; can run in parallel with every track.
- Phases: D1 docs gate alignment → D2 interface drift checklist → D3 onboarding walkthrough.
- Acceptance: link/source checks and fresh-reader walkthroughs resolve end to end.

### TOOL-01

**Hybrid knowledge-base retrieval**

- Stage/Category: Continuous / TOOLING | Status: Deferred | Priority: P3 | Risk: 3 | Effort: 3
- Trigger: KB corpus size or user need justifies semantic retrieval.
- Goal: optional semantic retrieval over the deterministic lexical KB path.
- Dependency: none internal; can run in parallel when triggered.
- Phases: K1 evaluation extension → K2 optional index backend → K3 retrieval quality gate.
- Acceptance: hybrid mode improves declared metrics without breaking citation accuracy.

### TOOL-02

**Renderer-safe Markdown maintenance**

- Stage/Category: Continuous / TOOLING | Status: Open | Priority: P2 | Risk: 2 | Effort: 2
- Goal: keep docs renderer-safe (no raw HTML `<br>`/`<a id>`/HTML-comment markers;
  pure-Markdown separators and `[//]: # (...)` markers) and guard it in the docs gate.
- Dependency: none; runs across all phases.
- Phases: gate rule for raw HTML in docs → anchor/marker regression checks → KB updates.
- Acceptance: `scripts/check-docs.sh` rejects raw HTML-only constructs in docs; all
  links/anchors and marker updates pass; no renderer-specific syntax remains.

## Covered capabilities

Capabilities below are covered (已覆盖): delivered, evidenced in the release documents,
and removed from tracking. This section is a summary index only.

| Capability group | Release evidence |
|---|---|
| Core ISA contracts and frozen base | [docs/ISA.md](ISA.md), [docs/dev/cli-config-testing.md](dev/cli-config-testing.md#3-workload-gate-architecture) |
| CPU vector integer (`rvv`) and full V FP (`rvv-fp`) | [docs/ISA.md](ISA.md), [docs/dev/architecture.md](dev/architecture.md) |
| NPU accelerator, matrix tile, host-SIMD, SIMT domains | [docs/dev/architecture.md](dev/architecture.md), [docs/ISA.md](ISA.md) |
| Two-axis acceleration model and leaf tuning | [docs/adr/0040-two-axis-accuracy-speed-acceleration-model.md](adr/0040-two-axis-accuracy-speed-acceleration-model.md), [docs/dev/cli-config-testing.md](dev/cli-config-testing.md#1-frontend-and-configuration-architecture) |
| Unified Linux workload harness (eight workloads, KVM UP/SMP host) | [docs/dev/cli-config-testing.md](dev/cli-config-testing.md#3-workload-gate-architecture) |
| Linux workload baseline, option matrix, selection guide, boot baselines, coverage evidence | [docs/performance/README.md](performance/README.md), [docs/performance/baseline.md](performance/baseline.md), [docs/performance/option-matrix.md](performance/option-matrix.md), [docs/performance/selection-guide.md](performance/selection-guide.md), [docs/performance/boot-baselines.md](performance/boot-baselines.md), [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items) |
| Refreshed eight-workload Linux perf matrix and semantic boot-cost analysis (R0 closure of PERF-09/PERF-10) | [docs/performance/baseline.md](performance/baseline.md), [docs/performance/option-matrix.md](performance/option-matrix.md), [docs/performance/selection-guide.md](performance/selection-guide.md), [docs/dev/cli-config-testing.md §3](dev/cli-config-testing.md#3-workload-gate-architecture) |
| Decoupled queue/ROB local timing model (R1 closure of TIM-01) | [docs/dev/isa-ir.md §7](dev/isa-ir.md#7-timing-model-timing), [docs/performance/option-matrix.md](performance/option-matrix.md), [ADR 0026](adr/0026-deterministic-timing-rob-local-model-and-offline-feedback.md) |
| Pinned GEM5 pipeline reference harness (R1 closure of TIM-02) | [docs/performance/gem5-reference.md](performance/gem5-reference.md), [docs/performance/README.md](performance/README.md), [docs/dev/cli-config-testing.md §2](dev/cli-config-testing.md#2-scripts-and-quality-gates) |
| Closed without adoption: O3b TLB/permission cache and native DBT/intra-machine threading leaves | [ADR 0041](adr/0041-o3b-two-stage-tlb-permission-cache-closed.md), [ADR 0042](adr/0042-native-dbt-and-intra-machine-threading-closed.md) |

## Maintenance rule

Each documentation update either closes and removes one or more issues, or abolishes,
splits, or adjusts existing issues so this list stays identical to the current repository
state. Release documents never carry free-floating TODO items; every uncovered statement
links to an issue above. Open work is mirrored in [TODO.md](../TODO.md).
