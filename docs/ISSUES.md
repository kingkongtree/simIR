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
Latest workload coverage: `122` real / `85` formal / `105` none cells.
Full per-feature matrix, evidence metadata, and gap ranking live in
[ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items). R2 closed the Linux workload
coverage gaps; remaining uncovered ISA breadth is tracked by [ISA-01](#isa-01),
[ISA-02](#isa-02), [ISA-06](#isa-06), [ISA-08](#isa-08), and [ISA-09](#isa-09).

| Workload | Profile | Real cells | Formal cells | None cells |
|---|---|---:|---:|---:|
| base | base | 9 | 6 | 11 |
| llama2-int8 | base | 9 | 6 | 11 |
| isp-conv | base | 10 | 5 | 11 |
| crypto | base | 10 | 5 | 11 |
| kvm-guest | hypervisor-aia | 17 | 5 | 4 |
| llm-ops | base | 12 | 3 | 11 |
| stack | base | 10 | 5 | 11 |
| kvm-smp | hypervisor-aia | 6 | 16 | 4 |
| simd | rvv-fp | 14 | 7 | 5 |
| smp | base | 3 | 12 | 11 |
| simt | rvv | 12 | 9 | 5 |
| crypto-zk | crypto | 10 | 6 | 10 |
[//]: # (coverage-summary:end)

## Issue index

| ID | Title | Stage | Category | Status | Priority | P | R | E | Score |
|---|---|---|---|---|---|---:|---:|---:|---:|
| [COV-12](#cov-12) | Full-kernel, driver, and distro-rootfs coverage | R5 | COVERAGE | Deferred | P2 | 3 | 4 | 5 | 2.20 |
| [COV-13](#cov-13) | Real-data workload realism (synthetic-input boundary) | R5 | COVERAGE | Deferred | P2 | 3 | 3 | 3 | 3.00 |
| [ISA-01](#isa-01) | CMO extensions Zicbom/Zicboz/Zicbop | R5 | ISA | Deferred | P2 | 3 | 3 | 4 | 2.75 |
| [ISA-02](#isa-02) | Security, isolation, and IOMMU extensions | R5 | ISA | Deferred | P3 | 2 | 5 | 5 | 1.45 |
| [ISA-06](#isa-06) | Remaining unprivileged ISA breadth | R5 | ISA | Deferred | P2 | 3 | 3 | 4 | 2.75 |
| [ISA-07](#isa-07) | Accelerator ISA domains (Zve/Zvt, NPU matrix/tensor) | R5 | ISA | Deferred | P3 | 2 | 4 | 4 | 2.00 |
| [ISA-08](#isa-08) | Remaining privileged and system ISA breadth | R5 | ISA | Deferred | P2 | 3 | 3 | 4 | 2.75 |
| [ISA-09](#isa-09) | RVA23.1/RVB23.1 optional extensions and Zibi follow-up | R5 | ISA | Deferred | P2 | 3 | 3 | 3 | 3.00 |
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
| [PLAT-03](#plat-03) | Zephyr RTOS boot and SMP workload gate | R5 | PLATFORM | Open | P2 | 3 | 2 | 2 | 3.55 |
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

### COV-12

**Full-kernel, driver, and distro-rootfs coverage**

- Stage/Category: R5 / COVERAGE | Status: Deferred (consumer required) | Priority: P2
- Source: [ISA.md §6](ISA.md#6-not-included-in-this-release-and-known-limitations),
  [workload analysis audit](audits/2026-12-27-workload-verification-analysis.md)
- Trigger: a concrete consumer supplies a pinned full-config kernel + distro-rootfs image
  or build recipe; the frozen lean gate stays unchanged.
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
- Trigger: a pinned real-data dataset (or deterministic file-backed input) with a recorded
  digest; existing initrd workload wiring and frozen lean pins stay unchanged.
- TODO: add at least one real-data workload (pinned dataset or deterministic
  file-backed input) on top of the LCG/fixed-point workloads; keep synthetic pins frozen.
- Acceptance: a manifest workload consumes pinned real input with markers/checksum
  matched to the frozen QEMU oracle; asset digest recorded in
  [cli-config-testing.md §6](dev/cli-config-testing.md#6-pinned-upstream-assets-and-references).

### ISA-01

**CMO extensions Zicbom/Zicboz/Zicbop**

- Stage/Category: R5 / ISA | Status: Deferred (concrete consumer required) | Priority: P2
- Source: [docs/ISA.md §6](ISA.md#6-not-included-in-this-release-and-known-limitations), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages)
- Trigger: a concrete consumer needs CMO instructions (for example the RVA23 platform
  route or a kernel/OS using Zicbom/Zicboz/Zicbop).
- TODO: Gap GAP-09 — implement CMO after a consumer defines observable effects.
- Acceptance: ADR with profile impact and oracle; typed decode/execution and guest evidence.

### ISA-02

**Security, isolation, and IOMMU extensions**

- Stage/Category: R5 / ISA | Status: Deferred (concrete scenario required) | Priority: P3
- Source: [docs/ISA.md §6](ISA.md#6-not-included-in-this-release-and-known-limitations), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages)
- Trigger: a concrete threat model and first ADR selecting an implementable subset.
- TODO: Gap GAP-11 — Smmtt, CoVE/AP-TEE, IOMMU/IOPMP after a threat model and first ADR.
- Acceptance: ADR selects a first implementable subset; guest/negative tests prove the
  isolation property.

### ISA-06

**Remaining unprivileged ISA breadth**

- Stage/Category: R5 / ISA | Status: Deferred (concrete consumer required) | Priority: P2
- Source: [docs/ISA.md §6](ISA.md#6-not-included-in-this-release-and-known-limitations), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages), [ADR 0048](adr/0048-unpriv-sv-breadth-and-u64-extension-bits.md)
- Trigger: a concrete RV64 guest or workload needs a remaining ratified unprivileged group;
  RV32I/RV32E/RV64E also require an architecture-width ADR before intake.
- TODO: Gap GAP-10 — RV32I/RV32E/RV64E, Q 2.2, Zfh/Zfhmin, BF16, Zfa, Zfinx family,
  Zvfh, Zc*, Zawrs, Zabha, Zalasr, Ztso, vector crypto, Zilsd/Zclsd, Zicfilp/Zicfiss.
- Acceptance: each accepted ratified group closes its completeness-matrix row with decode
  and execution evidence and unchanged frozen profiles.

### ISA-07

**Accelerator ISA domains (Zve/Zvt and Coral NPU matrix/tensor)**

- Stage/Category: R5 / ISA | Status: Deferred (accelerator consumer required) | Priority: P3
- Source: [docs/ISA.md §6](ISA.md#6-not-included-in-this-release-and-known-limitations), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages)
- Trigger: a CPU-executed Zve/Zvt or Coral NPU ISA contract with a pinned manual revision.
- TODO: evaluate NPU Zve/Zvt execution and Coral NPU matrix/tensor instructions against
  the separate deterministic `virt-accel`/`virt-simt` domains (ADR 0036/0037/0039).
- Acceptance: ADR states the boundary; any accepted subset closes its matrix row with
  decode, execution, and guest evidence.

### ISA-08

**Remaining privileged and system ISA breadth**

- Stage/Category: R5 / ISA | Status: Deferred (concrete consumer required) | Priority: P2
- Source: [docs/ISA.md §6](ISA.md#6-not-included-in-this-release-and-known-limitations), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages), [ADR 0048](adr/0048-unpriv-sv-breadth-and-u64-extension-bits.md)
- Trigger: a concrete guest, OS, or threat model needs a remaining ratified privileged group.
- TODO: Gap GAP-12 — Smstateen/Ssstateen, Smcsrind/Sscsrind, Smepmp, Smcntrpmf, Smrnmi,
  Smcdeleg/Ssccfg, Smdbltrp/Ssdbltrp, Smctr, Sscofpmf, Zpm pointer masking, CFI privileged
  controls, Svnapot, debug triggers beyond the GDB frontend.
- Acceptance: each accepted ratified group closes its matrix row with CSR legality and
  guest evidence; GDB RSP stays a debug frontend, not the Debug spec.

### ISA-09

**RVA23.1/RVB23.1 optional extensions and Zibi follow-up**

- Stage/Category: R5 / ISA | Status: Deferred (toolchain and oracle required) | Priority: P2
- Source: [docs/ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages), [ADR 0048](adr/0048-unpriv-sv-breadth-and-u64-extension-bits.md)
- Trigger: a consumer needs an RVA23.1/RVB23.1 optional extension or Zibi, and the pinned
  LLVM MC/QEMU oracle accepts its encodings (LLVM 21 and the staged QEMU 11.2.0 reference
  checked 2026-12-28 do not accept Zibi).
- TODO: Svrsw60t59b, Smdbltrp/Ssdbltrp, Smcdeleg/Ssccfg, Ssctr/Sscsrind, Ssqosid, and Zibi
  (`beqi`/`bnei`); add assembler and oracle support and disposition each delta.
- Acceptance: each accepted delta gets an ADR/profile update with decode and execution
  evidence; frozen profiles and oracle strings stay unchanged.

### COSIM-01

**External co-sim bridge runtime**

- Stage/Category: R4 / COSIM | Status: Deferred | Priority: P2 | Risk: 4 | Effort: 4
- Trigger: a real external endpoint is selectable or pinned (QEMU chardev, SystemC/TLM
  model, or third-party bridge); the TIM-01 trace schema is available.
- Goal: real bridge forwarding selected MMIO/IRQ transactions with native path as default.
- Dependency: TIM-01 (covered); B1/B2 can proceed once triggered, B3 needs the endpoint.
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
- Trigger: a pinned RTL target and toolchain (Rocket/CVA6/BOOM/Coral NPU); RVFI-style
  retire export already exists via `--rvfi-out` and `tooling.trace`.
- Goal: RVFI-compatible retire trace and env-gated Verilator lockstep with first-difference.
- Dependency: TIM-01 (covered).
- Phases: R1 RVFI schema/export (available) → R2 target pin/harness → R3 lockstep evidence.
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
  write permission, Svnapot/PBMT PTE check, virtual-instruction on svinval, LCOFI), or an
  oracle-release ADR is opened. The staged QEMU 11.2.0 tarball is reference only; a
  2026-12-28 source check against 11.1.3 found no required delta yet.
- Goal: probe QEMU 11.2.0/master deltas (IMSIC stride, G-stage A/D write permission,
  Svnapot/PBMT PTE checks, virtual-instruction on svinval, LCOFI) against the frozen
  11.1.3 oracle and record the decision (keep 11.1.3, re-pin, or add a reference-only
  fork) without silent drift.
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
- Trigger: a concrete guest-OS or KVM runtime scenario needs SBI/interrupts, guest
  checkpointing, or SMP beyond the flat VS payload (hypervisor-aia gates are covered).
- Goal: move beyond marker-level KVM gate to SBI/interrupts, guest OS, checkpoint, SMP.
- Dependency: hypervisor-aia gates; can run in parallel with TIM-01.
- Phases: K1 gate gap matrix → K2 interrupts/guest OS → K3 checkpoint/SMP → K4 evidence.
- Acceptance: expanded Linux KVM host gates with checkpoint/resume equivalence.

### HOST-02

**Linux 7.5 KVM RISC-V host delta adoption**

- Stage/Category: R5 / RUNTIME | Status: Deferred | Priority: P2 | Risk: 3 | Effort: 3
- Trigger: HOST-01 K1 gap matrix accepted and the Linux 7.5 KVM RISC-V change set pinned
  (current mainline is Linux 7.3 LTS; 7.4 tarball staged).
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
- Trigger: a concrete consumer or board requirement (for example a PLAT-02 Server
  Platform or PLAT-05 device gap list).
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

- Stage/Category: R5 / PLATFORM | Status: Open | Priority: P2 | Risk: 2 | Effort: 2
- Trigger (met): R2 workload headroom is available after the ADR 0046/0047/0048 closures;
  P1 still needs an env-located Zephyr image or build recipe.
- Goal: boot an upstream Zephyr RISC-V image on the `virt` board to a shell or sample marker
  and cover deterministic SMP plus one driver path.
- Dependency: none (the `virt` board already provides ACLINT/PLIC/UART/AIA; optional
  PLAT-01 presets are not required for the baseline gate); parallel with other rows.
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
- Trigger: RVA23 profile gap closure (ISA-01/ISA-06/ISA-08), a device route, an A3 rich-OS
  gate, and a concrete consumer with an env-located AOSP image.
- Goal: headless marker-class RVA23 AOSP boot study; framework, graphics, and conformance
  workloads stay outside this release.
- Dependency: ISA-01, ISA-06, ISA-08, ISA-09 → PLAT-05; PLAT-01, COV-12.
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
- Dependency: PLAT-02 (Server Platform), ISA-09 (profile refresh follow-up), PROC-01 (scan).
- Review: watchlist rows re-checked on 2026-12-28; profile-delta mapping moved from ISA-05
  to ISA-09 and the RTOS row points at PLAT-03; details in
  [deferred re-evaluation](audits/2026-12-28-issue-replan.md).
- Phases: W1 watchlist entries and signals → W2 trigger review per direction → W3 spin-off
  issue or recorded exclusion.
- Acceptance: watchlist rows in the assessment stay current at each phase review; every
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
- Trigger: lexical KB eval falls below 100% or a documented query class fails lexical
  retrieval (150/150 at the 2026-12-28 re-evaluation).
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
| Unified Linux workload harness (eight ext4 workloads plus R2 initrd `simd`/`smp`/`simt`/`crypto-zk`, KVM UP/SMP host) | [docs/dev/cli-config-testing.md](dev/cli-config-testing.md#3-workload-gate-architecture), [docs/audits/2026-12-27-r2-closure.md](audits/2026-12-27-r2-closure.md) |
| Scalar crypto Zk A/B (COV-09 closure): Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh, `crypto` profile, `crypto-zk` Linux initrd gate | [ADR 0047](adr/0047-scalar-crypto-zk-profile-and-workload.md), [docs/audits/2026-12-28-cov09-scalar-crypto-closure.md](audits/2026-12-28-cov09-scalar-crypto-closure.md), [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items) |
| Unprivileged breadth (`unpriv`: Zbc/Zicond/Zihintpause/Zihintntl/Zimop/Zacas), supervisor breadth (`sv`: Svpbmt/Svinval/Svade/Svvptc), and RVA23.1/RVB23.1 + Zibi intake (ISA-03/ISA-04/ISA-05 closure) | [ADR 0048](adr/0048-unpriv-sv-breadth-and-u64-extension-bits.md), [docs/audits/2026-12-28-isa03-04-05-closure.md](audits/2026-12-28-isa03-04-05-closure.md), [docs/ISA.md](ISA.md) |
| R2 real Linux initrd gates and Linux workload coverage closure (COV-01/COV-02/COV-03/COV-04/COV-06/COV-10/COV-11) | [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items), [docs/dev/cli-config-testing.md §3](dev/cli-config-testing.md#3-workload-gate-architecture), [docs/audits/2026-12-27-r2-closure.md](audits/2026-12-27-r2-closure.md) |
| Dedicated Zicntr/Zihpm counter gate and parallel-batch CLI gate (COV-05/COV-07), PMP/MMU negative-path suites (COV-08) | [docs/audits/2026-12-27-r2-closure.md](audits/2026-12-27-r2-closure.md), [docs/dev/cli-config-testing.md §7](dev/cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence) |
| Pinned GEM5 RVV vector timing reference and vector trace acceptance (R2 closure of TIM-05) | [docs/performance/vector-timing.md](performance/vector-timing.md), [ADR 0046](adr/0046-r2-scope-vector-timing-exploratory-tests-and-linux-gates.md), [docs/audits/2026-12-27-r2-closure.md](audits/2026-12-27-r2-closure.md) |
| Bare-metal fuzzy/stress timing suite and option-space invariants (R2 closure of TIM-08) | [docs/performance/fuzz-stress.md](performance/fuzz-stress.md), [ADR 0046](adr/0046-r2-scope-vector-timing-exploratory-tests-and-linux-gates.md), [docs/audits/2026-12-27-r2-closure.md](audits/2026-12-27-r2-closure.md) |
| Linux workload baseline, option matrix, selection guide, boot baselines, coverage evidence | [docs/performance/README.md](performance/README.md), [docs/performance/baseline.md](performance/baseline.md), [docs/performance/option-matrix.md](performance/option-matrix.md), [docs/performance/selection-guide.md](performance/selection-guide.md), [docs/performance/boot-baselines.md](performance/boot-baselines.md), [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items) |
| Refreshed eight-workload Linux perf matrix and semantic boot-cost analysis (R0 closure of PERF-09/PERF-10) | [docs/performance/baseline.md](performance/baseline.md), [docs/performance/option-matrix.md](performance/option-matrix.md), [docs/performance/selection-guide.md](performance/selection-guide.md), [docs/dev/cli-config-testing.md §3](dev/cli-config-testing.md#3-workload-gate-architecture) |
| Decoupled queue/ROB local timing model (R1 closure of TIM-01) | [docs/dev/isa-ir.md §7](dev/isa-ir.md#7-timing-model-timing), [docs/performance/option-matrix.md](performance/option-matrix.md), [ADR 0026](adr/0026-deterministic-timing-rob-local-model-and-offline-feedback.md) |
| Pinned GEM5 pipeline reference harness (R1 closure of TIM-02) | [docs/performance/gem5-reference.md](performance/gem5-reference.md), [docs/performance/README.md](performance/README.md), [docs/dev/cli-config-testing.md §2](dev/cli-config-testing.md#2-scripts-and-quality-gates) |
| Memory-system hazards, TLB/page-walk, and multi-hart contention timing (R1 closure of TIM-03) | [docs/performance/memory-timing.md](performance/memory-timing.md), [docs/dev/isa-ir.md §7](dev/isa-ir.md#7-timing-model-timing), [docs/audits/2026-12-27-r1-dse-closure.md](audits/2026-12-27-r1-dse-closure.md) |
| Offline calibration dataset/scorer/provenance and timing op-graph dialect (R1 closure of TIM-04) | [docs/performance/offline-calibration.md](performance/offline-calibration.md), [docs/dev/ir-dialects.md](dev/ir-dialects.md), [docs/adr/0043](adr/0043-offline-o3-dse-surrogate-feedback-plugin.md), [docs/audits/2026-12-27-r1-dse-closure.md](audits/2026-12-27-r1-dse-closure.md) |
| Cache-dimension parity and typed cache-hierarchy dialect (R1 closure of TIM-06) | [docs/performance/cache-timing.md](performance/cache-timing.md), [ADR 0044](adr/0044-cache-hierarchy-dialect-and-gem5-classic-dimension-mapping.md), [docs/dev/ir-dialects.md](dev/ir-dialects.md), [docs/audits/2026-12-27-r1-dse-closure.md](audits/2026-12-27-r1-dse-closure.md) |
| Offline DSE loop, admitted timing profiles, pinned O3 reference, and plugin contract (R1 closure of TIM-07) | [docs/performance/dse-loop.md](performance/dse-loop.md), [ADR 0045](adr/0045-admitted-timing-profiles-and-offline-dse-loop.md), [docs/audits/2026-12-27-r1-dse-closure.md](audits/2026-12-27-r1-dse-closure.md) |
| Closed without adoption: O3b TLB/permission cache and native DBT/intra-machine threading leaves | [ADR 0041](adr/0041-o3b-two-stage-tlb-permission-cache-closed.md), [ADR 0042](adr/0042-native-dbt-and-intra-machine-threading-closed.md) |

## Maintenance rule

Each documentation update either closes and removes one or more issues, or abolishes,
splits, or adjusts existing issues so this list stays identical to the current repository
state. Release documents never carry free-floating TODO items; every uncovered statement
links to an issue above. Open work is mirrored in [TODO.md](../TODO.md).
