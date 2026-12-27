---
kind: isa
audience: user maintainer
updated: 2026-12-27
---
# ISA and extension reference

This reference defines the architectural contracts supported by simIR. It is deliberately
independent of implementation modules and test files. Implementation mapping lives in
[FEATURES.md](FEATURES.md), verification evidence in [VERIFICATION.md](VERIFICATION.md),
the runtime command line in [CLI.md](CLI.md), and the official ISA completeness matrix
with gap ownership in [§7](#7-isa-completeness-and-specification-stages). Future ISA work
is tracked only in [TODO.md](../TODO.md).
## 1. Architecture layers

simIR separates four layers that are often conflated in a feature list.
- **Base ISA contract** — RV64I instruction execution, Zicsr, Zifencei, and the M/S/U
  privileged execution model with traps and delegated interrupts.
- **Standard extensions** — modular unprivileged and privileged additions. Each extension
  declares its prerequisites and what state, CSRs, or instructions it adds. An extension is
  not a profile.
- **Runtime profiles** — named compositions of the base ISA and extensions. A profile is a
  compatibility and validation identity. It selects which extensions a build exposes, and
  it binds checkpoint and oracle behaviour.
- **Implementation** — concrete decoder, execution, MMU, device, and tooling modules that
  implement these contracts. Code ownership is listed in [FEATURES.md](FEATURES.md).

The contract layer answers "what architecture is defined". The implementation layer answers
"where and how simIR realises it". Changing a decoder module does not redefine an extension,
and adding an extension does not change an existing profile.
## 2. Base architecture

### 2.1 Integer and instruction encoding
- **RV64I** — 64-bit base integer instructions with 32-bit instruction words and
  little-endian memory.
- **Instruction alignment** — with the C extension, instruction addresses are 2-byte
  aligned and 16-bit parcels are supported. Without C, IALIGN is 32 bits. A 32-bit
  instruction crossing a 4 KiB page boundary executes normally when the second parcel is
  resident.
- **Misaligned data access** — ordinary integer loads and stores may be misaligned, as
  defined by the model's memory contract. AMO and LR/SC accesses require natural alignment
  and trap otherwise.
- **FENCE and FENCE.I** — FENCE carries typed `fm`, `pred`, and `succ` fields. The fields
  are preserved through decode, encode, and formatting. LR, SC, and AMO instructions preserve
  their `aq` and `rl` ordering bits and render the corresponding `.aq`, `.rl`, or `.aqrl`
  suffix.

### 2.2 CSRs and privileged execution
- **CSR instructions** — Zicsr read/modify/write semantics with architectural read-only and
  WARL masks.
- **Privilege modes** — Machine (M), Supervisor (S), and User (U). The implementation
  provides synchronous trap delegation, asynchronous interrupt delegation, `sret`, `mret`,
  `ecall`, `ebreak`, and `WFI` legality checks.
- **MMU** — Sv39, Sv48, and Sv57 page-table translation with 4 KiB, 2 MiB, and 1 GiB
  leaves, A/D updates, `SUM`, `MXR`, and `MPRV`. The translation cache is architecturally
  invisible and is not checkpointed.
- **PMP** — 16 PMP entries with 4-byte granularity, 54-bit physical addresses, TOR, NA4,
  and NAPOT matching, first-match priority, and locked M-mode restrictions.
- **Counter access** — `mcycle` and `minstret` are available in M-mode. Read access to
  `cycle`, `time`, and `instret` for S/U modes follows the selected profile's Zicntr
  contract.
## 3. Unprivileged extensions

### M — Integer multiply and divide
- Requires RV64I.
- Adds `MUL`, `MULH`, `MULHSU`, `MULHU`, `DIV`, `DIVU`, `REM`, `REMU`, and the 32-bit
  `*W` forms.
- Divide-by-zero and signed overflow return the architectural result values instead of
  trapping.

### A — Atomic instructions
- Requires RV64I.
- Adds LR/SC and AMO instructions for 32-bit and 64-bit widths.
- Preserves `aq`/`rl` ordering bits and reports atomic ordering in effects and formatting.
- LR reservations are per hart. Stores from another hart invalidate reservations. SC
  success and failure follow the reservation state.

### F and D — Floating point
- Requires RV64I for F. D requires F.
- F provides single-precision IEEE-754 operations, rounding modes, flags, NaN-boxing, and
  the FP register file. D adds double-precision operations and double-width load/store.
- Supported operations include add, subtract, multiply, divide, square root, fused
  multiply-add variants, sign injection, min/max, comparisons, classification, moves, and
  conversions.
- Guest execution requires the relevant `mstatus.FS` bits to be enabled.

### C — Compressed instructions
- Requires RV64I.
- Expands 16-bit parcels into the same typed operations as their 32-bit counterparts.
- Supports the compressed integer, branch, jump, stack-pointer, load/store, and
  floating-point load/store forms used by the implementation.

### B bit-manipulation subset
- Requires RV64I.
- Implemented subextensions:
  - **Zba** — address-generation operations such as `sh1add`, `sh2add`, `sh3add`, and
    word-width variants.
  - **Zbb** — basic bit manipulation, counting, min/max, sign extension, rotates, OR-combine,
    and byte-reversal operations.
  - **Zbs** — single-bit set, clear, invert, and extract operations.
- Other B subextensions are not part of this contract.

### Zicntr — Base counters
- Requires Zicsr.
- Defines the architectural `cycle`, `time`, and `instret` counters and the S/U access
  gates through `mcounteren` and `scounteren`.
- Whether `cycle` and `instret` are readable from S/U modes is policy-selected by the
  active profile. `time` is tied to the platform timer source.

### Zihpm — Hardware performance counters
- Requires Zicsr.
- Defines the M-mode and S-mode HPM counter and event CSR windows.
- In this implementation the counters are a storage model. They do not sample host events
  or increment automatically.
## 4. Privileged extensions

### Sstc — Supervisor timer compare
- Requires S-mode and Zicsr.
- Adds `stimecmp`, the `menvcfg.STCE` enable, and derived `mip.STIP` from the platform time
  source.
- S-mode use requires `mcounteren.TM` and `menvcfg.STCE`. U-mode access traps.
- Profiles: `sstc`, `svadu`, `aia`, `hypervisor`, `hypervisor-aia`, `rvv`, `rvv-fp`.

### Svadu — Hardware A/D updates
- Requires S-mode and a paged MMU mode (Sv39, Sv48, or Sv57).
- Adds `menvcfg.ADUE` and controls whether leaf A/D bits are updated in hardware.
- When `ADUE` is clear, missing A/D bits fault without write-back. H-stage two-stage
  translation has independent `henvcfg.ADUE` and `menvcfg.ADUE` gating.
- Profiles: `svadu`, `aia`, `hypervisor`, `hypervisor-aia`, `rvv`, `rvv-fp`.

### Smaia and Ssaia — Advanced Interrupt Architecture
- Requires S-mode and Zicsr.
- Adds AIA indirect CSRs, priority state, `miselect`/`mireg`, `siselect`/`sireg`, `mtopei`
  and `stopei` forms, and the platform IMSIC/APLIC interrupt path.
- `aia` and `hypervisor-aia` profiles include both extensions. The `hypervisor` profile alone does not.
- The platform contract models the QEMU `virt` M/S MSI topology and IMSIC guest interrupt
  files.

### H — Hypervisor extension
- Requires S-mode, Zicsr, and paged address translation.
- Adds HS and VS privilege modes, `hgatp`, `vsatp`, two-stage translation, HFENCE.VVMA
  and HFENCE.GVMA, virtual-instruction traps, and the H/VS CSR bank.
- Includes the S-mode `senvcfg` CSR used by HS/VS guests.
- Profiles: `hypervisor`, `hypervisor-aia`. `hypervisor` alone does not include AIA.

### H with AIA virtual interrupts
- Requires H and Smaia/Ssaia.
- Adds virtual interrupt state (`hvien`, `hvictl`, `hviprio1/2`), VS interrupt registers,
  VGEIN mapping, guest interrupt files, and `hgeip`/`SGEIP`/`VSEIP` views.
- Profile: `hypervisor-aia`.

### Zve64x — Integer vector subset
- Fixed VLEN=128, ELEN=64, LMUL 1/8..8, SEW 8/16/32/64; synchronous precise execution.
- Adds vector CSRs (`vstart`, `vxsat`, `vxrm`, `vcsr`, `vl`, `vtype`, `vlenb`), `mstatus.VS`
  gating and `SD` derivation, vector instruction decode/encode/format, and integer
  arithmetic, mask, permute, reduction, fixed-point, and load/store execution.
- Vector state is checkpointed only for this profile; all earlier profiles keep their
  frozen bitmasks and payload lengths.
- Profiles: `rvv`. Vector FP and full V are provided by the separate `rvv-fp` profile.

### V — Full vector floating point
- Requires Zve64x and adds full V vector floating point at fixed VLEN=128, ELEN=64 for
  SEW=32/64: single-width f32/f64 arithmetic, FMA, min/max, sign injection, sqrt, rec7,
  rsqrt7, class, compares, merge/move/slide/scalar moves, reductions, widening f32->f64
  ops/FMA/reductions/conversions, and integer<->FP conversions including SEW16.
- SEW16 floating-point operations are illegal (no `Zvfh`). Vector FP requires `mstatus.FS`
  and `mstatus.VS` enabled; every vector FP instruction validates dynamic `frm < 5`.
- Semantics follow the deterministic integer-only softfloat contract in
  [ADR 0035](adr/0035-vector-fp-full-v-softfloat-determinism.md).
- Profiles: `rvv-fp`.
## 5. Runtime profiles

A profile is a named ISA composition. It is selected at the command line (see
[CLI.md](CLI.md)) and is bound into checkpoint identity. Profiles are not a sequence of
development phases.

| Profile | Composition beyond the frozen base | Primary use |
|---|---|---|
| `base` | Base only: RV64I, M, A, F, D, C, Zba/Zbb/Zbs, Zicsr, Zifencei, M/S/U, Sv39/Sv48/Sv57, PMP | Frozen baseline and default oracle |
| `sstc` | `base` + Sstc + Zicntr + Zihpm | Supervisor timer and counter profile |
| `svadu` | `sstc` + Svadu | Hardware A/D profile |
| `aia` | `svadu` + Smaia + Ssaia | Supervisor AIA profile |
| `hypervisor` | `svadu` + H | Hypervisor profile without AIA |
| `hypervisor-aia` | `hypervisor` + Smaia + Ssaia | Hypervisor with AIA virtual interrupts |
| `rvv` | `svadu` + Zve64x | RVV 1.0 integer vector subset (VLEN=128) |
| `rvv-fp` | `rvv` + V | Full V vector floating point (VLEN=128, ELEN=64) |

The base composition `base` disables Zicntr, Zihpm, Sstc, Svadu, AIA, H, Zve64x, V, and all
other extensions not listed in the table. Profiles append extensions to the frozen base. A
profile that is not listed is not available in this release.
## 6. Not included in this release

Out-of-release specs below have gap ownership in [§7](#7-isa-completeness-and-specification-stages)
and [TODO.md](../TODO.md). Inclusion in an official catalogue creates no release claim until
the contract is implemented and evidenced.
- **CMO** — `Zicbom`/`Zicboz`/`Zicbop` (Ratified, manual Chapter 20) are not implemented;
  TODO `ISA-01` gates on a concrete consumer (ADR 0018).
- **Security and isolation** — Smmtt, CoVE/AP-TEE, and IOMMU/IOPMP are not implemented;
  `PROC-01` records each official stage and only Ratified candidates enter contract
  scope; TODO `ISA-02`/`ISA-04`.
- **Additional unprivileged breadth** — RV32/RV32E/RV64E, Zvfh/FP16, CFI, hints
  (Zihintntl/Zihintpause), Zimop/Zicond, Zawrs/Zacas/Zabha/Zalasr, Ztso, Q/Zfh/BF16/Zfa,
  Zfinx family, Zc*, B subextensions beyond Zba/Zbb/Zbs, scalar/vector crypto, and
  Zilsd/Zclsd are outside this release; TODO `ISA-03` (CMO: `ISA-01`).
- **Additional privileged/system breadth** — Smstateen/Ssstateen, Smcsrind/Sscsrind,
  Smepmp, Smcntrpmf, Smrnmi, Smcdeleg, Smdbltrp/Ssdbltrp, Smctr, Sscofpmf, pointer
  masking (Zpm), CFI privileged controls, Svpbmt/Svnapot/Svinval/Svvptc/Svade, and debug
  triggers beyond the GDB path are outside this release; TODO `ISA-04`.
- **Accelerator ISA domains** — NPU `Zve/Zvt` execution is not implemented; boundaries live
  in TODO `ACC-01`/`ACC-02` and [a-coral-spike.md](notes/a-coral-spike.md) (ADR 0018).
## 7. ISA completeness and specification stages

Sources pinned on 2026-12-26: the official [Ratified Specifications page](https://riscv.org/specifications/ratified/)
for stage definitions, and the [Ratified ISA Specifications library](https://docs.riscv.org/reference/isa/index.html)
snapshot 20260120 (Volumes I and II). Full pins live in [REFERENCES.md](REFERENCES.md).
Separate ratified extension specs are linked from that official catalogue and recorded in
REFERENCES; `PROC-01` reconciles entries outside the two manual volumes.

### 7.1 Official specification stages

| Official stage | Official meaning (condensed) | simIR contract rule |
|---|---|---|
| Draft and Development | Ideas and text remain subject to change; feedback is expected. | Monitor only in `PROC-01`; no contract, profile, or oracle claim. |
| Stable | Core structure is settled; remaining changes are limited in scope. | Monitor only; never a frozen profile dependency. |
| Frozen | Changes are unlikely and need a high threshold; follow-on extensions cover other changes. | Intake candidate after ratification only; no release claim while Frozen. |
| Ratified | No changes are allowed; modifications require a follow-on extension. | Only stage eligible for an ISA contract, profile bit, checkpoint ABI, or differential oracle claim; record the exact manual/spec version. |

### 7.2 Release contract status and adoption gates

Release contract status uses four values: `Base`, `Profile-gated`, `Partial`, `Excluded`.
Adoption follows five gates, each independently reviewable: (1) sync official stage and
version in REFERENCES and map the gap in TODO through `PROC-01`; (2) scope an ADR with
prerequisites, profile impact, non-goals, and evidence bar; (3) add typed decode/CSR
support with negative and profile-gating tests; (4) implement execution/state and
differential evidence in VERIFICATION; (5) update this matrix and release docs, then close
the TODO entry. Existing profiles remain append-only.

### 7.3 Completeness matrix — official manual snapshot 20260120

Rows group contiguous manual chapters with the same release contract and gap owner; an
entry not named here stays `Excluded` until `PROC-01` maps it to a TODO item.

| Official specification group | Stage | Release contract | Gap owner |
|---|---|---|---|
| Unprivileged: RV64I 2.1, Zicsr 2.0, Zifencei 2.0 | Ratified | Base | — |
| Unprivileged: M 2.0, A 2.1, F 2.2, D 2.2, C 2.0 | Ratified | Base | — |
| Unprivileged: B 1.0.0 | Ratified | Partial: Zba/Zbb/Zbs only | ISA-03 for remaining B subextensions |
| Unprivileged: Zicntr/Zihpm 2.0 | Ratified | Profile-gated (`sstc` and later profiles) | — |
| Unprivileged: RVWMO 2.0 | Ratified | Base functional ordering; formal model proof not claimed | DV-01 formal hook |
| Unprivileged: RV32I 2.1, RV32E/RV64E 2.0, Zihintntl 1.0, Zihintpause 2.0, Zimop 1.0, Zicond 1.0.0, Zawrs 1.01, Zacas 1.0.0, Zabha 1.0, Zalasr 1.0, Ztso 1.0 | Ratified | Excluded | ISA-03 |
| Unprivileged: CMO 1.0.0 (`Zicbom`, `Zicboz`, `Zicbop`) | Ratified | Excluded | ISA-01 |
| Unprivileged: Q 2.2, Zfh/Zfhmin 1.0, BF16 1.0, Zfa 1.0, Zfinx/Zdinx/Zhinx/Zhinxmin 1.0, Zc* 1.0.0, scalar crypto 1.0.1, vector crypto 1.0, Zilsd/Zclsd 1.0 | Ratified | Excluded | ISA-03 |
| Unprivileged: V 1.0 | Ratified | Complete for RV64 full V at VLEN=128/ELEN=64 (`rvv`, `rvv-fp`) | — |
| Unprivileged: CFI (`Zicfilp`/`Zicfiss`) | Ratified | Excluded | ISA-04 |
| Privileged: Machine-level 1.13; Supervisor-level 1.13 | Ratified | Base | — |
| Privileged: Sstc 1.0; Svadu (separate spec) | Ratified | Profile-gated (`sstc` onward; `svadu` onward) | — |
| Privileged: H 1.0 | Ratified | Profile-gated (`hypervisor`, `hypervisor-aia`) | — |
| Privileged: AIA Smaia/Ssaia (separate spec) | Ratified | Profile-gated (`aia`, `hypervisor-aia`) | — |
| Privileged: Smstateen/Ssstateen 1.0, Smcsrind/Sscsrind 1.0, Smepmp 1.0, Smcntrpmf 1.0, Smrnmi 1.0, Smcdeleg 1.0, Smdbltrp 1.0, Smctr 1.0, Sscofpmf 1.0, Ssdbltrp 1.0, Pointer Masking 1.0.0, CFI privileged controls | Ratified | Excluded | ISA-04 |
| Separate specs: Svpbmt, Svnapot, Svinval, Svvptc, Svade, debug triggers | Official catalogue entries; pin version at intake | Excluded (GDB RSP stub is a debug frontend, not the Debug spec) | ISA-04 |
| Security/IOMMU: IOMMU, Smmtt, CoVE/AP-TEE, IOPMP | Mixed official stages; verify per spec | Excluded | ISA-02 |
| Accelerator: Zve/Zvt and Coral NPU matrix/tensor | Not a ratified RISC-V ISA contract (`Zvt` is experimental) | Excluded | ACC-01, ACC-02 |

Specs whose official stage is not Ratified stay monitoring-only until `PROC-01` records a
change; §6 and TODO retain them under the same gap owners without creating a release claim.
See [VERIFICATION.md §7](VERIFICATION.md#7-known-limitations-and-exclusions) for behavioural limits of the implemented contracts.
## 8. Workload coverage and completion priority

Evidence: sampled `boot --dump` (`--dump-sample 25000`, layers `ir,dialect`, categories
`decode,csr,control,memory,device,trap`; 7,422–8,492 decoded samples/workload, logs in
`evidence/log/perf/dump/`), runtime markers/counters, and static ELF disassembly
(`collect-dump-evidence.sh`, `coverage.py`). `real` = observed in dump/runtime; `formal` =
ELF/profile only; `none` = neither; sampled absence is not promoted to real. Full matrix:
[performance/coverage.md](performance/coverage.md). Current cells: 52 real / 30 formal /
43 none. Real: RV64I, M, A, C, Zbb, Zicsr, M/S/U, MMU, devices on all; Zba on
`isp-conv`/`crypto`; Zicntr/Sstc/AIA/H/KVM on `kvm-guest`. Formal only: F, D, Zbs,
Zifencei, PMP (all); Zba on base/llama2/kvm; Zihpm/Svadu on `kvm-guest`. None: Zve64x/V
and accelerator domains everywhere; extended profiles on base-profile workloads. Gap
tests: [performance/boot-gap-tests.md](performance/boot-gap-tests.md).
Score = `0.45×impact + 0.35×priority + 0.20×(6−cost)`, each 1..5.

| Rank | ID | Gap | Impact | Priority | Cost | Score | Owner |
|---:|---|---|---:|---:|---:|---:|---|
| 1 | GAP-01 | Linux RVV workload (`Zve64x`/`V` real execution) | 5 | 5 | 3 | 4.60 | ISA-03 / R2 vector lane |
| 2 | GAP-02 | Profile matrix coverage (`sstc`/`svadu`/`aia`/`hypervisor`/`rvv`) | 4 | 5 | 2 | 4.35 | WORK-01 / ISA-04 |
| 3 | GAP-04 | Kernel F/D/A/B real-execution sampling | 4 | 4 | 2 | 4.00 | WORK-01 |
| 4 | GAP-03 | SMP Linux boot workload gate | 4 | 4 | 3 | 3.80 | WORK-01 / PLAT-01 |
| 5 | GAP-05 | Zicntr/Zihpm workload coverage | 3 | 4 | 2 | 3.55 | ISA-03 / ISA-04 |
| 6 | GAP-07 | Accelerator/SIMT Linux workload coverage | 4 | 3 | 4 | 3.25 | ACC-01..04 |
| 7 | GAP-06 | `parallel-batch` CLI/API coverage | 3 | 3 | 2 | 3.20 | PERF-08 |
| 8 | GAP-08 | PMP/MMU negative-path coverage | 3 | 3 | 2 | 3.20 | ISA-04 / DV-01 |
| 9 | GAP-09 | CMO extensions (`Zicbom`/`Zicboz`/`Zicbop`) | 3 | 2 | 4 | 2.45 | ISA-01 |
| 10 | GAP-10 | Remaining B subextensions | 2 | 2 | 3 | 2.20 | ISA-03 |
| 11 | GAP-12 | Privileged/system breadth | 2 | 2 | 4 | 2.00 | ISA-04 |
| 12 | GAP-11 | Security/IOMMU extensions | 2 | 2 | 5 | 1.80 | ISA-02 |

Same ranking in [TODO.md](../TODO.md#r2-workload-coverage-priority-ranking-2026-12-27). GAP-01..08 are workload/test gaps; GAP-09..12 are out-of-release ISA breadth owned by ISA-01..04.
