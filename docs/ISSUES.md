# Global issue register

This register owns every outstanding work item in the repository across all technical
directions: ISA/coverage (`COV-`, `ISA-`), timing (`TIM-`), co-simulation and RTL
(`COSIM-`, `RTL-`), DV (`DV-`), virtualization runtime (`HOST-`), platform (`PLAT-`),
accelerator and heterogeneous execution (`ACCEL-`), process and tooling (`PROC-`,
`TOOL-`), and performance (`PERF-`). Identifiers encode
their domain, are globally unique, are never reused, and retired numbers stay vacant.
One register plus [TODO.md](../TODO.md) is the only work-tracking surface. Tracking is
issue-driven only: every work item is an individual issue with no phase lanes. The v0.5
release closes main development; after it, remaining work proceeds issue by issue.

## Status model

| Status | Meaning |
|---|---|
| Covered | Delivered, evidenced in release documents, and removed from the issue list. The release documents are the record; nothing is re-tracked here. |
| Open | A concrete acceptance criterion is defined and the item is in the global TODO list. |
| Deferred / Rejected | Deliberately postponed to a named trigger, or evaluated and rejected with the decision recorded. |

Tracking is issue-driven only; there are no phase lanes or phase labels. Score =
`0.45 × P + 0.30 × (6 − R) + 0.25 × (6 − E)`; `P` priority 1..5 (P0=5, P1=4, P2=3, P3=2),
`R` risk 1..5, `E` effort 1..5.

## Coverage summary

[//]: # (coverage-summary:start)
Latest workload coverage: `141` real / `154` formal / `164` none cells.
Full per-feature matrix, evidence metadata, and gap ranking live in
[ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items). Linux workload coverage
gaps are closed; remaining uncovered ISA breadth is tracked by [ISA-02](#isa-02),
[ISA-06](#isa-06), [ISA-08](#isa-08), and [ISA-09](#isa-09).

| Workload | Profile | Real cells | Formal cells | None cells |
|---|---|---:|---:|---:|
| base | base | 9 | 6 | 12 |
| llama2-int8 | base | 9 | 6 | 12 |
| isp-conv | base | 10 | 5 | 12 |
| crypto | base | 10 | 5 | 12 |
| kvm-guest | hypervisor-aia | 17 | 5 | 5 |
| llm-ops | base | 12 | 3 | 12 |
| stack | base | 10 | 5 | 12 |
| kvm-smp | hypervisor-aia | 6 | 16 | 5 |
| simd | rvv-fp | 14 | 7 | 6 |
| smp | base | 3 | 12 | 12 |
| simt | rvv | 12 | 9 | 6 |
| crypto-zk | crypto | 10 | 6 | 11 |
| cmo | cmo | 10 | 6 | 11 |
| realdata | base | 9 | 6 | 12 |
| kvm-rtos | hypervisor-aia | 0 | 21 | 6 |
| kvm-rtos-smp | hypervisor-aia | 0 | 21 | 6 |
| distro | base | 0 | 15 | 12 |
[//]: # (coverage-summary:end)

## Issue index

| ID | Title | Category | Status | Priority | P | R | E | Score |
|---|---|---|---|---:|---:|---:|---:|---:|
| [COV-15](#cov-15) | Qwen/DeepSeek MCU-style tiny-model and compiler/feedback infrastructure | COVERAGE | Open | P2 | 3 | 4 | 4 | 2.45 |
| [ISA-02](#isa-02) | Security and isolation extensions (Smmtt/CoVE/AP-TEE/IOPMP) | ISA | Open | P3 | 2 | 5 | 5 | 1.45 |
| [ISA-06](#isa-06) | Remaining unprivileged ISA breadth | ISA | Open | P2 | 3 | 3 | 4 | 2.75 |
| [ISA-08](#isa-08) | Remaining privileged and system ISA breadth | ISA | Open | P2 | 3 | 3 | 4 | 2.75 |
| [ISA-09](#isa-09) | RVA23.1/RVB23.1 optional extensions and Zibi follow-up | ISA | Open | P2 | 3 | 3 | 3 | 3.00 |
| [COSIM-01](#cosim-01) | External co-sim bridge runtime | COSIM | Deferred | P2 | 3 | 4 | 4 | 2.45 |
| [COSIM-02](#cosim-02) | TLM, Fast Models, and LISA adapters | COSIM | Deferred | P3 | 2 | 4 | 4 | 2.00 |
| [RTL-01](#rtl-01) | RVFI trace and Verilator lockstep | COSIM | Deferred | P2 | 3 | 4 | 4 | 2.45 |
| [DV-03](#dv-03) | E-Trace 2.0 trace output conformance | DV | Deferred | P3 | 2 | 3 | 4 | 2.30 |
| [HOST-02](#host-02) | Linux 7.5 KVM RISC-V host delta adoption | RUNTIME | Open | P2 | 3 | 3 | 3 | 3.00 |
| [HOST-03](#host-03) | KVM guest second-vCPU preemption gap | RUNTIME | Open | P2 | 3 | 4 | 4 | 2.45 |
| [PLAT-04](#plat-04) | OpenHarmony RISC-V platform entry | PLATFORM | Open | P2 | 3 | 4 | 4 | 2.45 |
| [PLAT-05](#plat-05) | AOSP Android RVA23 target study | PLATFORM | Deferred | P2 | 3 | 5 | 5 | 1.90 |
| [PLAT-06](#plat-06) | QNX 8 RISC-V evaluation watch | PLATFORM | Deferred | P3 | 2 | 5 | 4 | 1.70 |
| [PLAT-07](#plat-07) | Community and vendor platform direction watchlist | PLATFORM | Deferred | P3 | 2 | 3 | 2 | 2.80 |
| [TOOL-07](#tool-07) | Agent/MCP workbench and direct-manipulation trace/dialect GUI | TOOLING | Open | P2 | 3 | 4 | 4 | 2.45 |

Covered capabilities are closed and described by the release documents; the
largest completed groups are summarized in the [covered section](#covered-capabilities).

## Issue details

### COV-15

**Qwen/DeepSeek MCU-style tiny-model and compiler/feedback infrastructure**

- Category: COVERAGE | Status: Open | Priority: P2 | Risk: 4 | Effort: 4
- Source: [ADR 0072](adr/0072-qwen-deepseek-mcu-model-workloads-and-compiler-feedback-deferral.md), [ADR 0062](adr/0062-isa12-c950-mme-ame-feasibility.md), [ADR 0063](adr/0063-tool04-iree-ame-ecosystem-and-fork.md), [ADR 0071](adr/0071-v06-ame-rvv-model-workloads-and-host-fp-kernels.md)
- Reference: [SpacemiT AI stack reference signals](audits/2026-12-31-spacemit-ai-stack-reference-signals.md) (prior art only; trigger and acceptance unchanged).
- Trigger: reopened by owner decision 2026-12-31; accepts a self-trained or distilled Qwen/DeepSeek-style MCU-scale tiny model with complete tokenizer and complete weights plus llama2.c-like weights and complete inference/infrastructure assets. Official large Qwen/DeepSeek weights, AME compiler/simulator ecosystem maturity, and full Qwen4 simulation remain deferred triggers.
- TODO: Deliver a complete MCU-scale Qwen/DeepSeek-style tiny model with complete tokenizer/config/weights and SHA-deterministic generated assets, plus a llama2.c-style reference weight/tokenizer path; INT8/FP32 tile packing and loader; compiler/IR lowering and `simir.feedback/0.1` tuning loop; bare-metal MCU guest with AME INT8/FP32 + RVV + hostsimd and AME INT8 host AVX2 kernel; IREE/PyTorch golden; counters, full generation, and checkpoint split/resume for hour-scale simulation.
- Acceptance: complete tokenizer and complete weight assets produce deterministic end-to-end MCU-scale generation matching pinned golden within tolerance, with AME/RVV counters and checkpointed long run, without frozen profile/oracle/license violations; no full Qwen4 or C950 binary-parity claim.

### ISA-02

**Security and isolation extensions (Smmtt, CoVE/AP-TEE, IOPMP)**

- Category: ISA | Status: Open | Priority: P3
- Source: [docs/ISA.md §6](ISA.md#6-not-included-in-this-release-and-known-limitations), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages)
- Trigger: a concrete threat model and first ADR selecting an implementable subset.
- TODO: Gap GAP-11 — Smmtt, CoVE/AP-TEE, and IOPMP after a threat model and first ADR;
  the RISC-V IOMMU subset is covered by [ADR 0054](adr/0054-riscv-iommu-minimal-host-bridge-subset.md) (PLAT-10 covered).
- Acceptance: ADR selects a first implementable subset; guest/negative tests prove the
  isolation property.

### ISA-06

**Remaining unprivileged ISA breadth**

- Category: ISA | Status: Open | Priority: P2
- Source: [docs/ISA.md §6](ISA.md#6-not-included-in-this-release-and-known-limitations), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages), [ADR 0048](adr/0048-unpriv-sv-breadth-and-u64-extension-bits.md)
- Reference: [SpacemiT AI stack reference signals](audits/2026-12-31-spacemit-ai-stack-reference-signals.md) (candidate Zfh/Zvfh consumer signal only; no trigger, profile, or acceptance change).
- Trigger: a concrete RV64 guest or workload needs a remaining ratified unprivileged group;
  RV32I/RV32E/RV64E also require an architecture-width ADR before intake.
- TODO: Gap GAP-10 — RV32I/RV32E/RV64E, Q 2.2, Zfh/Zfhmin, BF16, Zfa, Zfinx family,
  Zvfh/Zvfhmin, Zvbb, Zcmop/Zc*, Zawrs, Zabha, Zalasr, Ztso, vector crypto, Zilsd/Zclsd,
  Zicfilp/Zicfiss.
- Acceptance: each accepted ratified group closes its completeness-matrix row with decode
  and execution evidence and unchanged frozen profiles.

### ISA-08

**Remaining privileged and system ISA breadth**

- Category: ISA | Status: Open | Priority: P2
- Source: [docs/ISA.md §6](ISA.md#6-not-included-in-this-release-and-known-limitations), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages), [ADR 0048](adr/0048-unpriv-sv-breadth-and-u64-extension-bits.md)
- Trigger: a concrete guest, OS, or threat model needs a remaining ratified privileged group.
- TODO: Gap GAP-12 — Smstateen/Ssstateen, Smcsrind/Sscsrind, Smepmp, Smcntrpmf, Smrnmi,
  Smcdeleg/Ssccfg, Smdbltrp/Ssdbltrp, Smctr, Sscofpmf, Zihpm event sampling/overflow, Zpm
  pointer masking, CFI privileged controls, Svnapot, Zkr, Ssstrict, and Zama16b; the
  Sdtrig/Sdext subset is covered by the opt-in `debug` profile (ADR 0052).
- Acceptance: each accepted ratified group closes its matrix row with CSR legality and
  guest evidence; GDB RSP stays a debug frontend, not the Debug spec.

### ISA-09

**RVA23.1/RVB23.1 optional extensions and Zibi follow-up**

- Category: ISA | Status: Open | Priority: P2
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

- Category: COSIM | Status: Deferred | Priority: P2 | Risk: 4 | Effort: 4
- Trigger: a real external endpoint is selectable or pinned (QEMU chardev, SystemC/TLM
  model, or third-party bridge); the TIM-01 trace schema is available.
- Goal: real bridge forwarding selected MMIO/IRQ transactions with native path as default.
- Dependency: TIM-01 (covered); B1/B2 can proceed once triggered, B3 needs the endpoint.
- Steps: B1 adapter boundary → B2 MMIO/IRQ forwarding → B3 real-endpoint probe → B4 evidence.
- Acceptance: loopback plus one pinned real-endpoint probe; per-device equivalence tests.

### COSIM-02

**TLM, Fast Models, and LISA adapters**

- Category: COSIM | Status: Deferred | Priority: P3 | Risk: 4 | Effort: 4
- Trigger: COSIM-01 accepted and a licensed pinned target is available.
- Goal: optional TLM/AMBA PV, Fast Models, and LISA/ADL adapters over COSIM-01.
- Dependency: COSIM-01 (sequential).
- Steps: T1 TLM/AMBA mapping → T2 Fast Models endpoint → T3 LISA/ADL metadata export.
- Acceptance: codec/projection tests and reproducible endpoint log on the pinned target.

### RTL-01

**RVFI trace and Verilator lockstep**

- Category: COSIM | Status: Deferred | Priority: P2 | Risk: 4 | Effort: 4
- Trigger: a pinned RTL target and toolchain (Rocket/CVA6/BOOM/Coral NPU); RVFI-style
  retire export already exists via `--rvfi-out` and `tooling.trace`.
- Goal: RVFI-compatible retire trace and env-gated Verilator lockstep with first-difference.
- Dependency: TIM-01 (covered).
- Steps: RVFI schema/export (available) → target pin/harness → lockstep evidence.
- Acceptance: first-difference reporting on pinned workloads; missing toolchain skips cleanly.

### DV-03

**E-Trace 2.0 trace output conformance**

- Category: DV | Status: Deferred | Priority: P3 | Risk: 3 | Effort: 4
- Trigger: RTL-01 RVFI trace accepted; a trace-consumer benchmark exists.
- Goal: evaluate and, if accepted, emit E-Trace 2.0 encoded retire trace for external decoders.
- Dependency: RTL-01 (sequential).
- Steps: scope decision → encoder → decoder round-trip evidence.
- Acceptance: round-trip against a pinned decoder; no default dependency.

### HOST-02

**Linux 7.5 KVM RISC-V host delta adoption**

- Category: RUNTIME | Status: Open | Priority: P2 | Risk: 3 | Effort: 3
- Trigger: the Linux 7.5 KVM RISC-V change set pinned (current mainline is Linux 7.3 LTS;
  `HOST-01` is covered; 7.4 tarball staged).
- Goal: cover Linux 7.5 KVM RISC-V deltas: G-stage PTE age, XArray hart-vCPU MSI
  injection, misaligned MMIO fault redirect, dirty-log and G-stage TLB flush/yield
  callbacks, IMSIC `vsfile_lock`, and PREEMPT_RT fixes.
- Dependency: HOST-01 (sequential).
- Steps: delta inventory → trap/injection parity tests → Linux 7.5 gate refresh.
- Acceptance: each delta mapped to a test or an explicit limitation; existing 7.3 gates unchanged.

### HOST-03

**KVM guest second-vCPU preemption gap**

- Category: RUNTIME | Status: Open | Priority: P2 | Risk: 4 | Effort: 4
- Trigger: Linux 7.5 KVM delta adoption or a kvm-riscv guest preemption fix is pinned.
- Goal: root-cause the observed `KVM_CREATE_VCPU` id 1 `KVM_RUN` non-return in the
  `kvm-smp` experiment (missing guest preemption/interrupt path in Linux kvm-riscv on
  simIR H/AIA) and close it or record the limitation with a pinned trace.
- Dependency: HOST-02 (sequential); related single-vCPU gate in COV-09.
- Steps: root-cause trace → minimal H/AIA fix or recorded limitation → 2-vCPU guest gate.
- Acceptance: either a 2-vCPU guest marker gate pinned, or a recorded limitation with
  pinned failing trace and follow-up ADR; the single-vCPU `kvm-smp` gate stays unchanged.

### PLAT-04

**OpenHarmony RISC-V platform entry**

- Category: PLATFORM | Status: Open | Priority: P2 | Risk: 4 | Effort: 4
- Trigger: a concrete device or consumer target with a pinned image or build recipe.
- Goal: assess the lightweight MCU-class entry separately from the Linux-based standard
  system and publish the device and rootfs gap set.
- Dependency: PLAT-01 board contract (covered) → PLAT-04; standard system also depends
  on COV-12 rootfs evidence (covered).
- Steps: P1 asset and build assessment → P2 lightweight marker gate or recorded exclusion
  → P3 standard-system boot gate → P4 evidence and limitations.
- Acceptance: gap matrix published; a gate or recorded exclusion; no bundled image.
- Assessment: [platform workload ambition assessment](audits/2026-12-27-platform-workload-ambition-assessment.md).
- Reference: [SpacemiT AI stack reference signals](audits/2026-12-31-spacemit-ai-stack-reference-signals.md) (P1 gap-matrix signal: OHOS support-status discrepancy and userspace stack-depth constraint; no trigger or gate change).

### PLAT-05

**AOSP Android RVA23 target study**

- Category: PLATFORM | Status: Deferred | Priority: P2 | Risk: 5 | Effort: 5
- Trigger: RVA23 profile gap closure (ISA-01 covered/ISA-06/ISA-08), a device route, an A3 rich-OS
  gate, and a concrete consumer with an env-located AOSP image.
- Goal: headless marker-class RVA23 AOSP boot study; framework, graphics, and conformance
  workloads stay outside this release.
- Dependency: ISA-01 (covered), ISA-06, ISA-08, ISA-09 → PLAT-05; PLAT-01 board contract (covered),
  COV-12 (covered).
- Steps: P1 profile/device gap matrix → P2 boot-chain inventory → P3 marker or shell gate
  or recorded exclusion.
- Acceptance: gap matrix published; no display, graphics, or conformance claim without
  evidence; images stay env-located and unbundled.
- Assessment: [platform workload ambition assessment](audits/2026-12-27-platform-workload-ambition-assessment.md).

### PLAT-06

**QNX 8 RISC-V evaluation watch**

- Category: PLATFORM | Status: Deferred | Priority: P3 | Risk: 5 | Effort: 4
- Trigger: an official QNX SDP RISC-V BSP plus a properly licensed evaluation image
  supplied by the owner. Owner decision 2026-12-28: not started; remains trigger-gated
  until a licensed BSP/image is supplied.
- Goal: evaluate feasibility and licensing boundaries only; no download, bundling, or CI
  fetch of proprietary images.
- Dependency: none internal; waits on the vendor BSP.
- Steps: P1 vendor BSP and license check → P2 licensed evaluation scope → P3 marker gate
  or recorded exclusion.
- Acceptance: recorded exclusion (SDP 8.0.x targets x86_64 and AArch64 only) or a licensed
  marker gate with an owner-provided image.
- Assessment: [platform workload ambition assessment](audits/2026-12-27-platform-workload-ambition-assessment.md).

### PLAT-07

**Community and vendor platform direction watchlist**

- Category: PLATFORM | Status: Deferred | Priority: P3 | Risk: 3 | Effort: 2
- Trigger: a concrete consumer, a legal asset path, and a golden or recorded-limitation
  evidence route.
- Goal: maintain one watchlist for RVA23 distribution targets, Server Platform and
  UEFI/ACPI, FreeBSD/Xen/OP-TEE, the RTOS family, and vendor boards and verticals; spin off
  a dedicated issue only on trigger.
- Dependency: PLAT-02 (assessed), ISA-09 (profile refresh follow-up), PROC-01 (covered; upstream source register).
- Review: watchlist rows re-checked on 2026-12-28; profile-delta mapping moved from ISA-05
  to ISA-09, the RTOS row now maps to the covered Zephyr gate (PLAT-03 closed), and no new
  direction met its spin-off trigger; details in the
  [deferred re-evaluation](audits/2026-12-28-issue-replan.md) and
  [post-Zephyr re-evaluation](audits/2026-12-28-r2-trigger-recheck.md).
- Steps: W1 watchlist entries and signals → W2 trigger review per direction → W3 spin-off
  issue or recorded exclusion.
- Acceptance: watchlist rows in the assessment stay current at each phase review; every
  trigger decision is recorded.
- Assessment: [platform workload ambition assessment](audits/2026-12-27-platform-workload-ambition-assessment.md).
- Reference: [SpacemiT AI stack reference signals](audits/2026-12-31-spacemit-ai-stack-reference-signals.md) (vendor AI-stack watch signal only; no spin-off trigger).


### TOOL-07

**Agent/MCP workbench and direct-manipulation trace/dialect GUI**

- Category: TOOLING | Status: Open | Priority: P2 | Risk: 4 | Effort: 4
- Source: [ADR 0073](adr/0073-agent-mcp-workbench-and-direct-manipulation-gui-boundary.md)
- Contract: [ADR 0074](adr/0074-mcp-interface-contract.md)
- Trigger: owner direction 2026-12-31: agent+MCP as the primary user surface with a direct-manipulation GUI for long timelines, deep stacks, thread/task lanes, wait/causal chains, state transitions, and large relationship graphs.
- Goal: deliver the shared typed trace-view/selection/view/action/evidence/capability contract, a constrained headless/MCP backend with user/developer profiles, and a direct-manipulation GUI workbench that keeps raw evidence visible and local interaction low-latency.
- Release target: v0.7.2 frontend verification/release (ADR 0078); v0.7.0 backend contracts/controller and v0.7.1 backend projections/transport (TOOL-11) are prerequisites.
- Dependency: none internal; PROC-01 (covered) keeps source pins; dependency-tier rules in ADR 0010 apply to any non-core package.
- Steps: S0 contract seed and CLI dump render reuse → S1 headless/MCP queries with budgets, pagination, and read-only status/evidence page → S2 live control and structured session log with observer-off equivalence gates → S3 direct-manipulation GUI (timeline, selection, breakpoint drag, spatial bookmarks, lanes, raw inspector) → S4 deep views (stacks, thread/task lanes, waits/causals, state transitions, large graphs, rollups/correlation).
- Acceptance: shared contract and MCP render/query/budget rules keep user capabilities a strict subset of developer capabilities; GUI supports long-timeline drag/box selection, breakpoint dragging, persistent bookmarks/workspace restore, lane pinning, raw-evidence drilldown from every summary, and causal/state/graph views; observation-off fast path, guest results, exit codes, and checkpoints are unchanged; all new public interfaces stay zero-dependency in core and documented.
- Seed: [trace-view](../src/rust/trace-view/lib.rs) owns shared filter masks, deterministic render helpers, and typed trace/selection/view/action/evidence/capability JSON contracts; [dump.rs](../src/rust/simctl/dump.rs) and [trace.rs](../src/rust/simctl/trace.rs) consume the shared leaf while `--dump` output stays byte-compatible.
- v0.7.0 backend seed: [workbench.rs](../src/rust/trace-view/workbench.rs) implements tested `WorkbenchController` interaction logic (viewport/selection/pins/bookmarks/optimistic breakpoints/restore invariants, 5 tests); view resources cover all 9 ViewKind values; live MCP session control/dump/log and observer equivalence are covered by [mcp_live.rs](../src/rust/simctl/tests/mcp_live.rs). Frontend layout/design/renderer, audio/video interactive HCI, and real Mac/Linux verification are the v0.7.2 scope tracked here (ADR 0078); the v0.7.1 backend-only release is TOOL-11.



## Covered capabilities

Capabilities below are covered: delivered, evidenced in the release documents,
and removed from tracking. This section is a summary index only.

| Capability group | Release evidence |
|---|---|
| Core ISA contracts and frozen base | [docs/ISA.md](ISA.md), [docs/dev/cli-config-testing.md](dev/cli-config-testing.md#3-workload-gate-architecture) |
| CPU vector integer (`rvv`) and full V FP (`rvv-fp`) | [docs/ISA.md](ISA.md), [docs/dev/architecture.md](dev/architecture.md) |
| NPU accelerator, matrix tile, host-SIMD, SIMT domains | [docs/dev/architecture.md](dev/architecture.md), [docs/ISA.md](ISA.md) |
| Two-axis acceleration model and leaf tuning | [docs/adr/0040-two-axis-accuracy-speed-acceleration-model.md](adr/0040-two-axis-accuracy-speed-acceleration-model.md), [docs/dev/cli-config-testing.md](dev/cli-config-testing.md#1-frontend-and-configuration-architecture) |
| Unified Linux workload harness (eight ext4 workloads plus initrd `simd`/`smp`/`simt`/`crypto-zk`/`cmo` and COV-13 `realdata`, KVM UP/SMP host) | [docs/dev/cli-config-testing.md](dev/cli-config-testing.md#3-workload-gate-architecture), [docs/audits/2026-12-27-r2-closure.md](audits/2026-12-27-r2-closure.md) |
| Scalar crypto Zk A/B (COV-09 closure): Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh, `crypto` profile, `crypto-zk` Linux initrd gate | [ADR 0047](adr/0047-scalar-crypto-zk-profile-and-workload.md), [docs/audits/2026-12-28-cov09-scalar-crypto-closure.md](audits/2026-12-28-cov09-scalar-crypto-closure.md), [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items) |
| CMO profile and workload (ISA-01 closure): Zicbom/Zicboz/Zicbop bits 38..40 (`cmo` profile), typed `cbo.*`/`prefetch.*` decode/encode/execute, envcfg legality across M/S/U/HS/VS/VU, aligned 64-byte `cbo.zero` effects, DT block-size advertisement, LLVM-MC corpus, Rust guest evidence, and QEMU-matched Linux `cmo` initrd gate | [ADR 0049](adr/0049-cmo-zicbom-zicboz-zicbop-profile-and-consumer.md), [docs/audits/2026-12-28-isa01-cmo-closure.md](audits/2026-12-28-isa01-cmo-closure.md), [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items) |
| Zephyr RTOS gate (PLAT-03 closure): upstream v4.4.3 hello marker, shell/driver prompt, 2-core SMP Pi with pinned steps/traps; `run --stop-marker`; PLIC in-aperture unimplemented-register QEMU parity | [docs/audits/2026-12-28-plat03-zephyr-gate.md](audits/2026-12-28-plat03-zephyr-gate.md), [docs/dev/cli-config-testing.md §3](dev/cli-config-testing.md#3-workload-gate-architecture), [docs/dev/board-machine.md](dev/board-machine.md) |
| Platform preset closure (PLAT-01): `virt-256m` 256 MiB `virt` preset with identical device map/DTB/profile, used by the Zephyr gate against QEMU `-m 256` | [docs/audits/2026-12-28-plat01-virt-256m.md](audits/2026-12-28-plat01-virt-256m.md), [docs/dev/board-machine.md](dev/board-machine.md), [docs/dev/cli-config-testing.md §1](dev/cli-config-testing.md#1-frontend-and-configuration-architecture) |
| Real-data workload (COV-13 closure): pinned Project Gutenberg #11 text consumed by the `realdata` initrd manifest workload with QEMU oracle marker/checksum match; frozen synthetic pins unchanged | [docs/audits/2026-12-28-cov13-realdata-closure.md](audits/2026-12-28-cov13-realdata-closure.md), [docs/dev/cli-config-testing.md §3](dev/cli-config-testing.md#3-workload-gate-architecture), [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items) |
| Full-kernel and distro-rootfs coverage (COV-12 closure): opt-in `distro` manifest workload boots the full-config Linux 7.3 Image and pinned Debian trixie riscv64 rootfs (glibc 2.41, libgcc_s, base-files, dash, busybox-static, zlib/zstd/lzma, dynamically linked probe) on `virt-full` with pinned steps/traps/checksum and QEMU 11.1.3 marker/checksum parity; frozen base kernel/rootfs and default gate pins unchanged; virtio-net/virtio-fs/PCI device models, full distro userland/init, module tree, and gcc cross toolchain recorded exclusions | [docs/audits/2026-12-28-cov12-distro-rootfs-closure.md](audits/2026-12-28-cov12-distro-rootfs-closure.md), [docs/dev/cli-config-testing.md §3](dev/cli-config-testing.md#3-workload-gate-architecture) |
| Accelerator ISA domain boundary (ISA-07 closure): candidate boundary audit and recorded exclusion for CPU-executed NPU `Zve`/`Zvt` and Coral NPU matrix/tensor; CPU vector claims remain ratified `rvv`/`rvv-fp`, matrix/SIMT remain deterministic `virt-accel`/`virt-simt` domains; experimental Zvt rejected by LLVM 21/QEMU 11.1.3 and no pinned manual revision; no CPU instruction/CSR/profile/board/DTB/workload change | [ADR 0055](adr/0055-accelerator-isa-domain-boundary-exclusion.md), [docs/audits/2026-12-28-isa07-accelerator-isa-exclusion.md](audits/2026-12-28-isa07-accelerator-isa-exclusion.md), [docs/ISA.md §6](ISA.md#6-not-included-in-this-release-and-known-limitations) |
| RISC-V Server Platform v1.0 assessment (PLAT-02 closure): published rule-by-rule gap matrix (RVA/SEE/HSOC/HPER/FIRM/SEC + Server SoC CTI/IIC/IOM/PCIe/RAS/QOS/MNG/SPM) and recorded exclusion — no server board preset/profile/DTB/workload without golden evidence; oracle-backed server-gap follow-ups are PLAT-09 and PLAT-10 (both covered below) | [ADR 0050](adr/0050-server-platform-v1-assessment-and-exclusion.md), [docs/audits/2026-12-28-plat02-server-platform-assessment.md](audits/2026-12-28-plat02-server-platform-assessment.md), [docs/dev/board-machine.md](dev/board-machine.md) |
| RISC-V IOMMU minimal host-bridge subset (PLAT-10 closure): opt-in `virt-aia-pcie-iommu` board with platform `riscv,iommu` at `0x0301_0000`/`0x1000` (APLIC_S sources 36..=39, S IMSIC `msi-parent`, PCIe `iommu-map`) and `iommu-testdev`-compatible `00:02.0` DMA endpoint; version 1.0 untagged Sv39 subset with base 32-byte DC, OFF/BARE/1LVL/2LVL/3LVL DDTP, CQ/FQ/PQ control, IPSR/ICVEC wired pulses, TR debug, QEMU-compatible command/fault encodings, board-identity tag 4 and fail-closed state; shared QEMU 11.1.3 `iommu-sys=on`/`iommu-testdev` guest parity, simIR-only CAP/exclusion guest, and checkpoint resume; PASID/PDT/SVA, ATS/PRI, MSI remapping/MRIF, HPM, G-stage, NAPOT/PBMT/hardware A/D, Sv48/Sv57, MSI notification, and Linux driver integration remain excluded; PLAT-02 IOM_010–320 updated to Partial | [ADR 0054](adr/0054-riscv-iommu-minimal-host-bridge-subset.md), [docs/audits/2026-12-28-plat10-riscv-iommu.md](audits/2026-12-28-plat10-riscv-iommu.md), [docs/dev/board-machine.md](dev/board-machine.md) |
| PCIe minimal subsystem (PLAT-09 closure): opt-in `virt-aia-pcie`/`-1g` AIA boards with QEMU GPEX ECAM/MMIO32/MMIO64/PIO windows, root bridge `00:00.0` and pci-testdev-compatible endpoint `00:01.0` with MSI/MSI-X capabilities, DTB `/soc/pci@` node + discovery round-trip, fail-closed checkpoint tag/state, QEMU 11.1.3 shared enumeration/BAR/PIO guest parity, simIR MSI/MSI-X guest, and Linux initrd gate markers with pinned steps 175563884/traps 5707/pc `0xffffffff805d37fa`; ACS/AER/ATS/IOMMU remain excluded | [ADR 0053](adr/0053-pcie-minimal-subsystem.md), [docs/audits/2026-12-28-plat09-pcie-subsystem.md](audits/2026-12-28-plat09-pcie-subsystem.md), [docs/dev/board-machine.md](dev/board-machine.md) |
| RVA23S64 composition audit and exclusion (ISA-11 closure): published rule-by-rule matrix for RVA23S64 v1.0 mandatory/optional rules with LLVM 21.1.8 and QEMU 11.1.3 support probes; no RVA23S64 profile alias/preset claimed, mandatory gaps routed to ISA-06/ISA-08/ISA-10 and optional groups routed to ISA-06/ISA-08/ISA-09, timing/PMA properties recorded as excluded | [ADR 0051](adr/0051-rva23s64-composition-audit-and-exclusion.md), [docs/audits/2026-12-28-isa11-rva23s64-composition-audit.md](audits/2026-12-28-isa11-rva23s64-composition-audit.md), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages) |
| Sdtrig/Sdext minimal debug subset (ISA-10 closure): opt-in `debug` profile (appended bits 41..42), 8 triggers with mcontrol6/icount/itrigger/etrigger, privilege+context filters, action=0 breakpoint exceptions, `dcsr`/`dpc`/`dscratch` with `dcsr.step` single-step behind a Debug Module seam, Debug Spec v1.0 (2025-02-21) pin, QEMU 11.1.3 shared mcontrol6 marker parity; GDB RSP frontend and SBI DBTR firmware remain separate | [ADR 0052](adr/0052-sdtrig-sdext-debug-profile.md), [docs/audits/2026-12-28-isa10-sdtrig-sdext-closure.md](audits/2026-12-28-isa10-sdtrig-sdext-closure.md), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages) |
| AIA GEILEN>=5 board variant (PLAT-08 closure): opt-in `virt-hypervisor-aia-geilen7`/`-1g` boards (GEILEN=7, `riscv,guest-index-bits = 3`, seven S guest interrupt files per hart, S window `harts * 0x8000`) with QEMU `aia-guests=7` marker parity on the `kvm-guest` Linux gate; frozen `virt-hypervisor-aia*` GEILEN=1 boards unchanged and PLAT-02 IIC_040 updated | [docs/audits/2026-12-28-plat08-geilen7-board.md](audits/2026-12-28-plat08-geilen7-board.md), [docs/dev/board-machine.md](dev/board-machine.md), [docs/dev/cli-config-testing.md §1](dev/cli-config-testing.md#1-frontend-and-configuration-architecture) |
| KVM host completeness (HOST-01 closure): Linux 7.3 `CONFIG_KVM=y` initrd gates `kvm-rtos`/`kvm-rtos-smp` with a VS guest OS runtime (SBI BASE/TIME/IPI/RFENCE, Sstc VS timer and SBI IPI software interrupts, MMIO console forwarding), QEMU 11.1.3 marker/checksum match, and mid-runtime checkpoint/resume equivalence | [docs/audits/2026-12-28-host01-kvm-completeness.md](audits/2026-12-28-host01-kvm-completeness.md), [docs/dev/cli-config-testing.md §3](dev/cli-config-testing.md#3-workload-gate-architecture), [docs/dev/board-machine.md](dev/board-machine.md) |
| Unprivileged breadth (`unpriv`: Zbc/Zicond/Zihintpause/Zihintntl/Zimop/Zacas), supervisor breadth (`sv`: Svpbmt/Svinval/Svade/Svvptc), and RVA23.1/RVB23.1 + Zibi intake (ISA-03/ISA-04/ISA-05 closure) | [ADR 0048](adr/0048-unpriv-sv-breadth-and-u64-extension-bits.md), [docs/audits/2026-12-28-isa03-04-05-closure.md](audits/2026-12-28-isa03-04-05-closure.md), [docs/ISA.md](ISA.md) |
| Real Linux initrd gates and Linux workload coverage closure (COV-01/COV-02/COV-03/COV-04/COV-06/COV-10/COV-11) | [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items), [docs/dev/cli-config-testing.md §3](dev/cli-config-testing.md#3-workload-gate-architecture), [docs/audits/2026-12-27-r2-closure.md](audits/2026-12-27-r2-closure.md) |
| Dedicated Zicntr/Zihpm counter gate and parallel-batch CLI gate (COV-05/COV-07), PMP/MMU negative-path suites (COV-08) | [docs/audits/2026-12-27-r2-closure.md](audits/2026-12-27-r2-closure.md), [docs/dev/cli-config-testing.md §7](dev/cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence) |
| Pinned GEM5 RVV vector timing reference and vector trace acceptance (closure of TIM-05) | [docs/performance/vector-timing.md](performance/vector-timing.md), [ADR 0046](adr/0046-r2-scope-vector-timing-exploratory-tests-and-linux-gates.md), [docs/audits/2026-12-27-r2-closure.md](audits/2026-12-27-r2-closure.md) |
| Bare-metal fuzzy/stress timing suite and option-space invariants (closure of TIM-08) | [docs/performance/fuzz-stress.md](performance/fuzz-stress.md), [ADR 0046](adr/0046-r2-scope-vector-timing-exploratory-tests-and-linux-gates.md), [docs/audits/2026-12-27-r2-closure.md](audits/2026-12-27-r2-closure.md) |
| Linux workload baseline, option matrix, selection guide, boot baselines, coverage evidence | [docs/performance/README.md](performance/README.md), [docs/performance/baseline.md](performance/baseline.md), [docs/performance/option-matrix.md](performance/option-matrix.md), [docs/performance/selection-guide.md](performance/selection-guide.md), [docs/performance/boot-baselines.md](performance/boot-baselines.md), [docs/ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items) |
| Refreshed eight-workload Linux perf matrix and semantic boot-cost analysis (closure of PERF-09/PERF-10) | [docs/performance/baseline.md](performance/baseline.md), [docs/performance/option-matrix.md](performance/option-matrix.md), [docs/performance/selection-guide.md](performance/selection-guide.md), [docs/dev/cli-config-testing.md §3](dev/cli-config-testing.md#3-workload-gate-architecture) |
| Interpreter harness removal, semantic leaf effectiveness, and safe-Rust block engine (closure of PERF-11/PERF-12/PERF-13): event-driven DMA, always-on IRQ cache with generation invalidation, lazy ACLINT/RTC deadline ticks, single-translation parcel fetch/RAM-first/PMP-page shortcut, O(1) sparse RAM pages, RTC/IMSIC/UART IRQ fixes, leaf gating, and an 8192-entry predecoded canonical-instruction block loop with SMC/TLB/code epochs; bare loop 7.23x over the prior session and 3.68x over PERF-11-only; Linux `base` 4.53x over the documented baseline and 2.09x over PERF-11-only with semantic+timing 1.1% faster than reference and identical steps/traps/pc; Batch 2 profile evidence recorded | [docs/audits/2026-12-29-perf11-13-closure.md](audits/2026-12-29-perf11-13-closure.md), [docs/performance/selection-guide.md](performance/selection-guide.md) |
| Native lowered-block leaf, idle/deadline jump, and intra-machine parallel-hart rejection (closure of PERF-14/PERF-15): gated safe-Rust `dbt` leaf under `--speed native` with lazy lowered integer/branch/load-store execution, 65536-entry predecoded block cache, 8-entry fetch-page cache, 512-slot validated data-page cache, fetch-hook idle detection, ACLINT/RTC/Sstc deadline-clamped single/SMP fast-forward, deterministic parked-slot skip, and parked-slot debugger guard; bare loop 1.24x and refreshed Linux `base` 31.182 s vs 33.735 s reference (1.082x) with identical pinned steps/traps/pc; `kvm-guest` 31.996 s vs 33.493 s reference (1.047x); WFI idle 2M steps 1.501 ms to 0.128 ms, 4-hart 0.018 ms to 0.008 ms; ADR 0060 rejects intra-machine threads with pinned multi-hart makespan and deterministic equivalence evidence | [ADR 0059](adr/0059-native-lowered-block-leaf.md), [ADR 0060](adr/0060-parallel-hart-intramachine-rejection.md), [selection guide](performance/selection-guide.md) |
| Decoupled queue/ROB local timing model (closure of TIM-01) | [docs/dev/isa-ir.md §7](dev/isa-ir.md#7-timing-model-timing), [docs/performance/option-matrix.md](performance/option-matrix.md), [ADR 0026](adr/0026-deterministic-timing-rob-local-model-and-offline-feedback.md) |
| Pinned GEM5 pipeline reference harness (closure of TIM-02) | [docs/performance/gem5-reference.md](performance/gem5-reference.md), [docs/performance/README.md](performance/README.md), [docs/dev/cli-config-testing.md §2](dev/cli-config-testing.md#2-scripts-and-quality-gates) |
| Memory-system hazards, TLB/page-walk, and multi-hart contention timing (closure of TIM-03) | [docs/performance/memory-timing.md](performance/memory-timing.md), [docs/dev/isa-ir.md §7](dev/isa-ir.md#7-timing-model-timing), [docs/audits/2026-12-27-r1-dse-closure.md](audits/2026-12-27-r1-dse-closure.md) |
| Offline calibration dataset/scorer/provenance and timing op-graph dialect (closure of TIM-04) | [docs/performance/offline-calibration.md](performance/offline-calibration.md), [docs/dev/ir-dialects.md](dev/ir-dialects.md), [docs/adr/0043](adr/0043-offline-o3-dse-surrogate-feedback-plugin.md), [docs/audits/2026-12-27-r1-dse-closure.md](audits/2026-12-27-r1-dse-closure.md) |
| Cache-dimension parity and typed cache-hierarchy dialect (closure of TIM-06) | [docs/performance/cache-timing.md](performance/cache-timing.md), [ADR 0044](adr/0044-cache-hierarchy-dialect-and-gem5-classic-dimension-mapping.md), [docs/dev/ir-dialects.md](dev/ir-dialects.md), [docs/audits/2026-12-27-r1-dse-closure.md](audits/2026-12-27-r1-dse-closure.md) |
| Offline DSE loop, admitted timing profiles, pinned O3 reference, and plugin contract (closure of TIM-07) | [docs/performance/dse-loop.md](performance/dse-loop.md), [ADR 0045](adr/0045-admitted-timing-profiles-and-offline-dse-loop.md), [docs/audits/2026-12-27-r1-dse-closure.md](audits/2026-12-27-r1-dse-closure.md) |
| Closed without adoption: O3b TLB/permission cache and native DBT/intra-machine threading leaves | [ADR 0041](adr/0041-o3b-two-stage-tlb-permission-cache-closed.md), [ADR 0042](adr/0042-native-dbt-and-intra-machine-threading-closed.md) |
| Renderer-safe Markdown gate (TOOL-02 closure): `scripts/check-docs.sh` R11 rejects raw HTML constructs (`<br>`, `<a id>`, HTML comments, block/media/text tags) outside code fences and inline code, and requires balanced `[//]: # (...:start)` / `:end` marker pairs in maintained documents; `docs/DOCS.md` writing rule 6 and the format-gate list document the rule; self-test R11 covers br/anchor/comment/code exemption/marker balance; KB eval question `q-docs-renderer-safe` covers the rule | [docs/DOCS.md](DOCS.md), [scripts/check-docs.sh](../scripts/check-docs.sh), [scripts/test-check-docs.sh](../scripts/test-check-docs.sh), [closure record](audits/2026-12-29-continuous-tooling-closures.md) |
| Documentation drift gate and developer walkthrough (PROC-02 closure): `scripts/check-docs.sh` R12 keeps TODO issue tables, ISSUES index rows, statuses, detail sections, and required TODO columns in sync; `docs/dev/README.md` gains the interface change checklist and fresh-reader walkthrough; KB eval adds register and audit-record questions (`RECT-07`/`RECT-08` closed) | [docs/DOCS.md](DOCS.md), [docs/dev/README.md](dev/README.md), [scripts/check-docs.sh](../scripts/check-docs.sh), [closure record](audits/2026-12-29-continuous-tooling-closures.md), [tools/kb/eval/questions.json](../tools/kb/eval/questions.json) |
| Upstream source register and sync loop (PROC-01 closure): `docs/dev/upstream-sync.md` registers every pinned specification, platform list, tool, asset, and dataset with official stage or version, pin or snapshot, and sync trigger, plus the sync checklist and no-action/matrix/ADR/evidence disposition loop; `scripts/check-docs.sh` R13 validates the register table; `ISA.md §7`, `cli-config-testing.md §6`, `GLOSSARY.md`, and `dev/README.md` link the register | [docs/dev/upstream-sync.md](dev/upstream-sync.md), [docs/ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages), [docs/dev/cli-config-testing.md §6](dev/cli-config-testing.md#6-pinned-upstream-assets-and-references), [scripts/check-docs.sh](../scripts/check-docs.sh), [closure record](audits/2026-12-29-continuous-tooling-closures.md) |
| kvm-smp QEMU oracle SMP flag parity (DV-05 closure): the unified workload gate runs the kvm-smp oracle with `-smp 2` to match the manifest 2-hart SMP host; frozen QEMU 11.1.3 markers match within the 25 s budget and the full ignored workload gate reports kvm-smp `qemu=match` | [workloads_linux.rs](../src/rust/simctl/tests/workloads_linux.rs), [cli-config-testing.md §3](dev/cli-config-testing.md#3-workload-gate-architecture), [closure record](audits/2026-12-29-r3-dv-and-kb-closures.md) |
| QEMU 11.2.0 oracle delta probe and keep 11.1.3 (DV-04 closure): five delta rows (IMSIC stride, G-stage A/D write permission, Svnapot/PBMT PTE checks, svinval virtual-instruction, LCOFI) probed by source comparison plus QEMU 11.1.3 DTB layout probes; disposition keeps the frozen 11.1.3 oracle with a reference-only 11.2.0 tree | [ADR 0056](adr/0056-qemu-11-2-oracle-delta-probe-and-keep-11-1-3.md), [qemu_delta_probe.py](../tools/dv/qemu_delta_probe.py), [cli-config-testing.md §6](dev/cli-config-testing.md#6-pinned-upstream-assets-and-references), [closure record](audits/2026-12-29-r3-dv-and-kb-closures.md) |
| Upstream compliance suites, random differential, and bounded formal/Sail hooks (DV-01 closure): env-gated riscv-tests adapter (150/150 with patched pass/fail writer), seeded random differential vs QEMU 11.1.3 (16/16 byte-exact), bounded exhaustive grid hook (1668 cases) plus Sail hook; fixed the `slli.uw` 6-bit shamt decode exposed by rv64uzba/slli_uw with decode/exec regression tests | [upstream_suite.py](../tools/dv/upstream_suite.py), [random_diff.py](../tools/dv/random_diff.py), [formal_hooks.py](../tools/dv/formal_hooks.py), [decode.rs](../src/rust/isa/syntax/decode.rs), [cli-config-testing.md §7](dev/cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence), [closure record](audits/2026-12-29-r3-dv-and-kb-closures.md) |
| Sail/Spike differential and RVVTS vector compliance (DV-02 closure): Sail release 2026-12-28-63268e3 pinned via SIM_SAIL_BIN, Spike 1.1.1-dev fallback pinned, riscv-tests differential 150 tests (149 match, 1 classified sail_vs_spike deviation rv64ui/ma_data), RVVTS pinned f76bff121dce91b6b23e1d37be77a5e44af914c3 with stage2 subset generated at VLEN=128 machine mode: 10/10 match across simIR (--profile rvv), Sail (vlen_exp=7) and Spike, all deviations classified | [closure record](audits/2026-12-29-dv02-sail-spike-rvvts-closure.md), [progress record](audits/2026-12-29-dv02-sail-spike-differential-progress.md), [sail_spike_diff.py](../tools/dv/sail_spike_diff.py), [rvvts_suite.py](../tools/dv/rvvts_suite.py) |
| QEMU 11.2.0 oracle re-pin and parity re-baseline (DV-06 closure): frozen QEMU 11.2.0 built from the pinned source tarball and installed at the env-level oracle path, oracle fallback paths/toolchain checks/docs updated, delta source probes (IMSIC stride refactor, unchanged G-stage A/D, Svnapot/PBMT, svinval, LCOFI) and IMSIC DTB probes (`aia-guests=1`/`7`) pass, undocumented behavior deltas none, ADR 0057 supersedes ADR 0056 | [ADR 0057](adr/0057-qemu-11-2-oracle-re-pin-and-parity-rebaseline.md), [closure record](audits/2026-12-29-dv06-qemu-11-2-0-oracle-rebaseline.md), [upstream-sync.md](dev/upstream-sync.md) |
| Hybrid knowledge-base retrieval (TOOL-01 closure): optional `--hybrid` mode fuses lexical BM25 with plural-stem/synonym-expanded query lists by reciprocal rank (1.0/0.70) with identical citations; eval `--queries`/`--hybrid` reports accuracy and MRR; paraphrase benchmark hybrid 100%/0.252 vs lexical 14%/0.029, main corpus 100% both modes, zero invalid citations; K1-K3 gate in check.sh | [tools/kb/README.md](../tools/kb/README.md), [hybrid_questions.json](../tools/kb/eval/hybrid_questions.json), [check-kb-hybrid.sh](../scripts/check-kb-hybrid.sh), [cli-config-testing.md §4](dev/cli-config-testing.md#4-knowledge-base-architecture), [closure record](audits/2026-12-29-r3-dv-and-kb-closures.md) |

| RISC-V AME/C950 MME feasibility (ISA-12 closure): pinned AME (Ztt) v0.6 revision (CC-BY-4.0, 138 encodings, draft), XuanTie proposal V0.6.0 (Apache-2.0), NEMU AME backend revision (Mulan PSL v2), RuyiSDK LLVM `AME`/`ame0p6` and QEMU `ame-0.6` forks, license boundaries, AME-first pilot with C950 MME delta obligation; exact pins in ADR 0062; no VME/Zvt and no frozen profile/decoder/CSR/oracle change | [ADR 0062](adr/0062-isa12-c950-mme-ame-feasibility.md), [docs/adr/README.md](adr/README.md) |
| IREE AME ecosystem audit and separate-project fork decision (TOOL-04 closure): pinned upstream IREE revision in ADR 0063 has RVV data-tiling/lowering tests but no AME/MME/Ztt backend and no maintained AME fork; stock-IREE exporter baseline retained, AME-specific work routed to separate-project `iree-ame` fork via TOOL-05 with license/upstream/rebase policy; no runtime link or core dependency | [ADR 0063](adr/0063-tool04-iree-ame-ecosystem-and-fork.md) |
| Decoupled IREE trace/API and accelerator device contract (ACCEL-01 closure): offline `simir.trace.manifest/0.1`, `simir.trace.events/0.1`, `simir.feedback/0.1`, `simir.device/0.1`, canonical bytes/digest rules, capability/versioning/fail-closed/quarantine rules, backend routing (`ame.ztt.v06`/`c950-mme.v06` vs `virt-accel.matrix`), queue/DMA/event/status/checkpoint identity; contract only, no ABI/code/profile change; digest/command/envelope details refined by ADR 0065 | [ADR 0064](adr/0064-accel01-decoupled-trace-api-and-device-contract.md) |
| Trace/feedback backend, flow, interface consolidation (ADR 0065 refinement): backend candidates/capabilities keep AME draft and fork churn in manifest data; file-only producer→bundle→offline replay→feedback flow with additive legacy opgraph projection; SHA-256 artifact vs FNV-1a-64 buffer digest algebra; canonical compact JSON; v0.1 device command mapping to existing ACCEL ABI v1 tags; closed `ir` event enum and ABIs held; stdlib offline tooling, no new crate/dependency/unsafe/pin change | [ADR 0065](adr/0065-trace-backend-flow-interface-consolidation.md) |
| Neutral matrix IR dialect, Linalg-subset offline importer, and shared golden sequence (TOOL-06 closure): `matrix-ir` 0.1 leaf schema with closed load/store/mma/transpose/fence ops, static shapes, dtype/accumulator/rounding/layout pairing, abstract tile/accumulator/memory resources, deterministic render, fail-closed verification, and shared INT8 GEMM golden ops; zero-dependency Rust canonical JSON Linalg-subset importer rejects generic/dynamic/unknown/raw-MLIR inputs without MLIR/LLVM/IREE linkage; 11 unit tests | [matrix-ir/lib.rs](../src/rust/matrix-ir/lib.rs), [matrix-ir/schema.rs](../src/rust/matrix-ir/schema.rs), [matrix-ir/linalg.rs](../src/rust/matrix-ir/linalg.rs), [ADR 0066](adr/0066-neutral-matrix-ir-linalg-subset-and-backend-dialects.md), [ir-dialects.md](dev/ir-dialects.md) |
| Offline trace bundle contract, stock-IREE baseline exporter, replay/feedback adapter (TOOL-03 closure): stdlib-only `tools/trace` validator with canonical JSON, SHA-256 artifact and FNV-1a-64 buffer digest algebra, six fail-closed contract cases, env-gated stock-IREE baseline exporter emitting manifest/trace bundles, deterministic replay/feedback with fusion attribution and capability quarantine, v0.1 device command map, and additive opgraph `from-bundle` projection keeping `iree-dispatch-export-v1` green; repeated-run digests byte-identical, no IREE runtime/dependency/pin change | [tools/trace/bundle.py](../tools/trace/bundle.py), [tools/trace/iree_baseline.py](../tools/trace/iree_baseline.py), [tools/trace/test_bundle.py](../tools/trace/test_bundle.py), [tools/trace/test_iree_baseline.py](../tools/trace/test_iree_baseline.py), [ADR 0064](adr/0064-accel01-decoupled-trace-api-and-device-contract.md), [ADR 0065](adr/0065-trace-backend-flow-interface-consolidation.md), [offline-calibration.md](performance/offline-calibration.md) |
| Stock-IREE AI/NN/RL workload pipeline and AME reference backend (COV-14 closure): five pinned stock-IREE workloads across dev/debug/demo tiers (GEMM/epilogue, conv layout/pack, transformer MLP/attention slice, RL policy/value MLP, AME-pilot GEMM/epilogue) compile on host and RISC-V RVV, capture host golden digests, derive `iree-lowering-export-v1` snapshots from real executable dumps, emit deterministic ADR 0064 bundles/feedback, and the pilot matches a recreated hand-encoded NEMU AME seed byte-for-byte with repeated-run digests identical; hermetic tests cover clean SKIP, fail-closed paths, encodings, and fake-shim determinism; no runtime/dependency or frozen pin change | [cov14.py](../tools/trace/cov14.py), [ame_reference.py](../tools/trace/ame_reference.py), [test_cov14.py](../tools/trace/test_cov14.py), [test_ame_reference.py](../tools/trace/test_ame_reference.py), [workloads.json](../tools/trace/workloads/workloads.json), [closure record](audits/2026-12-30-cov14-stock-iree-workload-pipeline.md), [ADR 0062](adr/0062-isa12-c950-mme-ame-feasibility.md), [ADR 0064](adr/0064-accel01-decoupled-trace-api-and-device-contract.md), [offline-calibration.md](performance/offline-calibration.md) |
| AME (Ztt) v0.6 opt-in pilot profile, AME CSRs/ownership/MS, typed integer+FP tensor/accumulator state and checkpoint (ISA-13 closure): `ame` profile appends `Extension::Ame` bit 43 without changing frozen profiles, boards, DTBs, oracle or asset pins; 19 pilot instructions (type config/getters, zero/moves, integer+FP `mmulacc.2d`/`mmulacc.ew`, row/column/1r load-store, acquire/release) match pinned AME v0.6, LLVM `ame0p6` TableGen and QEMU `ame-0.6` decode/CSR/MS definitions; integer GEMM guest matches IREE/NEMU golden and checkpoint split/resume; delta table classifies XuanTie/NEMU deviations; VME/Zvt and unsupported types excluded | [ADR 0069](adr/0069-isa13-ame-ztt-pilot-profile.md), [closure record](audits/2026-12-30-isa13-ame-ztt-pilot-closure.md), [AME state/semantics](../src/rust/hart/arch/ame.rs), [AME execution](../src/rust/hart/execution/ame.rs), [pilot guest test](../src/rust/machine/tests/ame_pilot.rs), [profile](../src/rust/isa/metadata/profile.rs), [ISA.md](ISA.md#5-runtime-profiles) |
| Host x86/auto-vectorized AME/MME matrix kernel leaf (PERF-16 closure): unsafe-free `matrix-kernel` scalar canonical model + INT8 SSE2/AVX2 fast path with byte-exact scalar fallback, shared integer-only RNE soft-float BF16/FP32 primitives, fail-closed shape/buffer checks; AME-pilot shared golden across scalar/x86 paths equals the IREE/NEMU digest after shared bias/ReLU/truncate epilogue; BF16/FP32 all-ones match ISA-13 vectors; machine-readable AME/Ztt/XuanTie/NEMU delta record plus tests; same-host measured rows; NEMU pin/license recorded, no code copied; opt-in/default off, no frozen profile/board/DTB/oracle change | [ADR 0067](adr/0067-perf16-host-matrix-kernel-leaf-and-ame-mme-pilot-mapping.md), [closure record](audits/2026-12-30-perf16-host-matrix-kernel-and-measured-rows.md), [matrix-kernel/lib.rs](../src/rust/matrix-kernel/lib.rs), [bench.rs](../src/rust/matrix-kernel/examples/bench.rs), [ame-delta.json](../tools/trace/workloads/ame-delta.json), [test_ame_delta.py](../tools/trace/test_ame_delta.py), [ISA-13 closure](audits/2026-12-30-isa13-ame-ztt-pilot-closure.md) |
| Trace-driven programmable NPU/tensor device engine prototype and feedback (ACCEL-02 closure): `simir.device-engine/0.1` protocol consumes ADR 0064 bundles/`simir.device-plan/0.1` without IREE runtime, maps all eight ACCEL ABI v1 commands to a bounded deterministic device model (16×16 INT8 tiles, INT32 accs, 8-lane vec.mac, 4096-byte memories, 8-entry queue), executes the COV-14 pilot device workload to the IREE/NEMU golden marker and a deterministic state/feedback report, passes checkpoint split/resume byte identity, and fails closed on backpressure/command/event/digest/operand/queue-full errors and contract/ABI/state/capability/geometry/bundle/corruption checkpoint mismatches; same-host measured rows recorded; no frozen profile/board/DTB/ABI/checkpoint/oracle change | [ADR 0068](adr/0068-accel02-device-plan-adapter-and-v02-boundary.md), [ADR 0070](adr/0070-accel02-trace-driven-device-engine-protocol.md), [closure record](audits/2026-12-30-accel02-device-engine-closure.md), [device_engine.py](../tools/trace/device_engine.py), [fixture](../tools/trace/fixtures/accel02-device/manifest.json), [workload](../tools/trace/workloads/accel02-device.json), [test_device_engine.py](../tools/trace/test_device_engine.py) |
| Separate-project `iree-ame` bootstrap, AME Ztt v0.6 metadata and ADR 0064 bundle exporter (TOOL-05 closure): sibling git project outside simIR core with own pins, Apache-2.0 LICENSE/NOTICE, CI workflow, quarterly sync/rebase policy, upstream probe and recorded review-rejection fallback; stdlib exporter emits deterministic canonical `simir.trace.manifest/0.1` bundles for the COV-14 `ame_gemm_epilogue_pilot` workload with AME Ztt v0.6 fusion/routing/mapping metadata and pinned golden payload, validated by TOOL-03 `bundle.py verify`, `feedback` (selects `ame.ztt.v06`), and `device-plan`; no vendoring/submodule/runtime/crate dependency in simIR core; env-gated smoke test SKIPs without sibling checkout | [ADR 0063](adr/0063-tool04-iree-ame-ecosystem-and-fork.md), [ADR 0064](adr/0064-accel01-decoupled-trace-api-and-device-contract.md), [closure record](audits/2026-12-30-tool05-iree-ame-fork-exporter-closure.md), [test_iree_ame_bundle.py](../tools/trace/test_iree_ame_bundle.py) |
| MCP-first UI/interaction, knowledge/recipe surface, and commercial boundary (TOOL-08 closure): local stdio MCP server (offline artifacts + single-hart ELF live control, prompts, view resources), knowledge/recipe/external layers with strict-citation four-category eval, workspace/live equivalence gate, client `WorkbenchState`/view resources, and gateway privacy/entitlement/audit policy with no local licensing check | [audit](audits/2026-12-31-ui-mcp-release-readiness.md), [ADR 0075](adr/0075-mcp-first-ui-interaction-and-knowledge-surface.md), [interfaces §4.7](dev/interfaces.md#47-mcp-first-interaction-and-knowledge-surface), [knowledge-view](../src/rust/knowledge-view/lib.rs) |
| Maintainer internal MCP profile (TOOL-09 closure): open-source `developer` superset (32 capabilities vs 25/23) with 7 repo-confined read-only design/lowering/comment/test/oracle tools; explicit profile/action gates, path-escape rejection, bounded evidence and oracle pin/license metadata | [audit](audits/2026-12-31-ui-mcp-release-readiness.md), [ADR 0076](adr/0076-maintainer-profile-and-license-boundary.md), [interfaces §4.6](dev/interfaces.md#46-mcp-client-boundary), [mcp/internals.rs](../src/rust/simctl/mcp/internals.rs) |
| Trace sonification toy (TOOL-10 closure, v0.7.1 backend): stdlib-only deterministic diagnostic/artistic audio backend (`simir.sonify.stream/0.1`, MIDI SMF type 1, Faust DSP, Mojo source, report/raw `source_seq`), stable track/channel mapping shared with viz, 5-test gate | [audit](audits/2026-12-31-v071-av-backend-hci-review-release.md), [ADR 0077](adr/0077-trace-sonification-toy.md), [tools/sonify](../tools/sonify/README.md) |
| v0.7.1 audio/video trace backend (TOOL-11 closure): unified transport clock (`simir.transport.state/0.2`), `simir.viz.scene/0.1` + `simir.viz.frame/0.1` keyframe/delta projection, `sonify.stream` audio alignment, validated HCI actions, LOD/window/drop accounting, structured error contract, degraded metadata for unavailable pipeline/routing/Transformer sources, deterministic HTML/SVG exports, 6-test gate | [audit](audits/2026-12-31-v071-av-backend-hci-review-release.md), [ADR 0078](adr/0078-hci-av-trace-backend-v071-frontend-v072.md), [interfaces §4.8](dev/interfaces.md#48-v071-audiovideo-backend-contract), [tools/viz](../tools/viz/README.md) |

## Maintenance rule

Each documentation update either closes and removes one or more issues, or abolishes,
splits, or adjusts existing issues so this list stays identical to the current repository
state. Release documents never carry free-floating TODO items; every uncovered statement
links to an issue above. Open work is mirrored in [TODO.md](../TODO.md).

