# ISA and extension reference

This reference defines the architectural contracts supported by simIR. It is deliberately
independent of implementation modules and test files. Implementation mapping lives in
[dev/architecture.md §12](dev/architecture.md#12-feature-map), evidence rules in
[cli-config-testing.md §7](dev/cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence),
the command surface is `simir --help`, and uncovered ISA work is in [ISSUES.md](ISSUES.md).

## 1. Architecture layers

simIR separates four layers:

- **Base ISA contract** — RV64I, Zicsr, Zifencei, and the M/S/U execution model with
  traps and delegated interrupts.
- **Standard extensions** — modular unprivileged/privileged additions; each extension
  declares prerequisites and state, CSRs, or instructions, and is not a profile.
- **Runtime profiles** — named compositions binding checkpoint and oracle behaviour.
- **Implementation** — decoder, execution, MMU, device, and tooling modules, owned per
  [dev/architecture.md §12](dev/architecture.md#12-feature-map).

The contract defines what architecture is defined; implementation defines how simIR
realises it. Changing a decoder does not redefine an extension, and adding an extension
does not change an existing profile.

## 2. Base architecture

### 2.1 Integer and instruction encoding

- **RV64I** — 64-bit base integer instructions, 32-bit words, little-endian memory.
- **Instruction alignment** — C allows 2-byte alignment and 16-bit parcels; without C,
  IALIGN is 32 bits. A 32-bit instruction crossing a 4 KiB page boundary executes when the
  second parcel is resident.
- **Misaligned data access** — ordinary loads/stores may be misaligned; AMO and LR/SC
  require natural alignment and trap otherwise.
- **FENCE and FENCE.I** — FENCE keeps typed `fm`/`pred`/`succ`; LR/SC/AMO keep `aq`/`rl`
  and render `.aq`, `.rl`, or `.aqrl`.

### 2.2 CSRs and privileged execution

- **CSR instructions** — Zicsr read/modify/write semantics with read-only and WARL masks.
- **Privilege modes** — M, S, U with synchronous/asynchronous trap delegation, `sret`,
  `mret`, `ecall`, `ebreak`, and `WFI` legality checks.
- **MMU** — Sv39/Sv48/Sv57 translation with 4 KiB/2 MiB/1 GiB leaves, A/D updates, `SUM`,
  `MXR`, `MPRV`; the translation cache is architecturally invisible and not checkpointed.
- **PMP** — 16 entries, 4-byte granularity, 54-bit addresses, TOR/NA4/NAPOT, first-match
  priority, locked M-mode restrictions.
- **Counter access** — `mcycle`/`minstret` in M-mode; S/U `cycle`/`time`/`instret` follow
  the profile's Zicntr contract.

## 3. Unprivileged extensions

### M — Integer multiply and divide

- Requires RV64I; adds `MUL*`, `DIV*`, `REM*`, and the 32-bit `*W` forms.
- Divide-by-zero and signed overflow return the architectural result values instead of
  trapping.

### A — Atomic instructions

- Requires RV64I; adds LR/SC and AMO for 32-bit and 64-bit widths, preserving `aq`/`rl`
  ordering bits in effects and formatting.
- LR reservations are per hart; stores from another hart invalidate them, and SC success
  and failure follow the reservation state.

### F and D — Floating point

- Requires RV64I for F. D requires F.
- F provides single-precision IEEE-754 operations, rounding modes, flags, NaN-boxing, and
  the FP register file. D adds double-precision operations and double-width load/store.
- Supported operations include add, subtract, multiply, divide, square root, fused
  multiply-add variants, sign injection, min/max, comparisons, classification, moves, and
  conversions.
- Guest execution requires the relevant `mstatus.FS` bits to be enabled.

### C — Compressed instructions

- Requires RV64I; expands 16-bit parcels into the same typed operations as their 32-bit
  counterparts (integer, branch, jump, stack-pointer, load/store, and FP load/store forms).

### B bit-manipulation subset

- Requires RV64I; **Zba** adds address generation (`sh1add`/`sh2add`/`sh3add` and word
  forms), **Zbb** adds basic bit manipulation, counting, min/max, sign extension, rotates,
  OR-combine, and byte reversal, and **Zbs** adds single-bit set/clear/invert/extract.
- Zbc, Zbkb, Zbkc, and Zbkx complete B 1.0.0 through the `unpriv` and `crypto` profiles.

### Scalar cryptography — Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh

- Requires RV64I; `crypto` profile only (ADR 0047). RV64 subset of Cryptography Extensions
  Volume I v1.0.1: Zbkb `pack*`/`brev8`, Zbkc `clmul`/`clmulh`, Zbkx `xperm4`/`xperm8`,
  Zknd/Zkne AES-64, Zknh SHA-2 transforms, Zksed SM4, Zksh SM3; functional semantics only.

### Zbc, Zicond, hints, Zimop, and Zacas — `unpriv` profile

- Requires RV64I (Zacas requires A); selected by `--profile unpriv` (ADR 0048).
- Zbc adds `clmul`/`clmulh` (shared with Zbkc) and `clmulr`; Zicond adds
  `czero.eqz`/`czero.nez`; Zihintpause `pause` (`fence w, 0` encoding) and Zihintntl
  `ntl.p1/pall/s1/all` (`add x0, x0, rs`) are hints; Zimop `mop.r.n`/`mop.rr.n` writes
  zero to rd; Zacas `amocas.w/d/q` preserves `aq`/`rl` (`.q` needs even register pairs).

### Zicntr — Base counters

- Requires Zicsr; defines `cycle`/`time`/`instret` and the `mcounteren`/`scounteren` gates.
- S/U readability of `cycle`/`instret` is profile policy; `time` follows the platform
  timer source.

### Zihpm — Hardware performance counters

- Requires Zicsr; defines the M-mode and S-mode HPM counter and event CSR windows.
- Counters are a storage model: they do not sample host events or increment automatically.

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

### Svpbmt, Svinval, Svade, and Svvptc — `sv` profile

- Requires S-mode and paged translation; selected by `--profile sv` (ADR 0048).
- Svpbmt adds PBMTE WARL and validates leaf PTE PBMT (non-leaf and value 3 fault; a
  two-stage VS walk also needs `henvcfg.PBMTE`); Svinval adds `sinval.vma`,
  `sfence.w.inval`, and `sfence.inval.ir` on the SFENCE.VMA legality path; Svade ties
  `menvcfg.ADUE` to zero and faults missing A/D bits; Svvptc needs no fence after an
  invalid-to-valid PTE.

### Smaia and Ssaia — Advanced Interrupt Architecture

- Requires S-mode and Zicsr.
- Adds AIA indirect CSRs, priority state, `miselect`/`mireg`, `siselect`/`sireg`, `mtopei`
  and `stopei` forms, and the platform IMSIC/APLIC interrupt path.
- `aia` and `hypervisor-aia` profiles include both extensions. The `hypervisor` profile
  alone does not.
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
- Adds vector CSRs (`vstart`, `vxsat`, `vxrm`, `vcsr`, `vl`, `vtype`, `vlenb`),
  `mstatus.VS` gating and `SD` derivation, vector instruction decode/encode/format, and
  integer arithmetic, mask, permute, reduction, fixed-point, and load/store execution.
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

A profile is a named ISA composition. It is selected by `--profile` (see `simir --help`
and [cli-config-testing.md §1](dev/cli-config-testing.md#1-frontend-and-configuration-architecture))
and is bound into checkpoint identity. Profiles are not a sequence of development phases.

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
| `crypto` | `base` + Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh | RV64 scalar cryptography (ADR 0047) |
| `unpriv` | `base` + Zbc/Zicond/Zihintpause/Zihintntl/Zimop/Zacas | Unprivileged breadth (ADR 0048) |
| `sv` | `base` + Svpbmt/Svinval/Svade/Svvptc | Supervisor system breadth (ADR 0048) |

The base composition `base` disables Zicntr, Zihpm, Sstc, Svadu, AIA, H, Zve64x, V, the
scalar cryptography set, and all other extensions not listed in the table. Profiles append
extensions to the frozen base. A profile that is not listed is not available in this release.

## 6. Not included in this release and known limitations

Uncovered specs below are tracked by issues in [ISSUES.md](ISSUES.md); inclusion in an
official catalogue creates no release claim until the contract is implemented and
evidenced.

- **CMO** — `Zicbom`/`Zicboz`/`Zicbop` are not implemented; they open on a concrete
  consumer ([ISA-01](ISSUES.md#isa-01)).
- **Security and isolation** — Smmtt, CoVE/AP-TEE, and IOMMU/IOPMP are not implemented;
  they open on a concrete scenario ([ISA-02](ISSUES.md#isa-02)).
- **Additional unprivileged breadth** — RV32/RV32E/RV64E, Q 2.2, Zfh/Zfhmin, BF16, Zfa,
  Zfinx family, Zvfh, Zc*, Zawrs, Zabha, Zalasr, Ztso, vector crypto, Zilsd/Zclsd,
  Zicfilp/Zicfiss, and remaining ratified groups are not covered
  ([ISA-06](ISSUES.md#isa-06)).
- **Additional privileged/system breadth** — Smstateen/Ssstateen, Smcsrind/Sscsrind,
  Smepmp, Smcntrpmf, Smrnmi, Smcdeleg/Ssccfg, Smdbltrp/Ssdbltrp, Smctr, Sscofpmf, pointer
  masking (Zpm), CFI privileged controls, Svnapot, and debug triggers beyond the GDB path
  are not covered ([ISA-08](ISSUES.md#isa-08)).
- **Profile additions** — RVA23.1/RVB23.1 optional extensions (Svrsw60t59b,
  Smdbltrp/Ssdbltrp, Smcdeleg/Ssccfg, Ssctr/Sscsrind, Ssqosid) and Zibi (`beqi`/`bnei`)
  are not covered ([ISA-09](ISSUES.md#isa-09)).
- **Accelerator ISA domains** — NPU `Zve/Zvt` execution is not implemented
  ([ISA-07](ISSUES.md#isa-07)). The `virt-accel`/`virt-simt` domains are separate
  deterministic contracts (ADR 0036, ADR 0037, ADR 0039); their Linux coverage is the R2
  `simd`/`simt` initrd gate (ADR 0046).
- **Platform workload targets** — AOSP Android, OpenHarmony, QNX 8, Zephyr RTOS, and
  adjacent community/vendor board and distribution directions are not part of this
  release; the exploratory ambition assessment and triggers are in
  [PLAT-03](ISSUES.md#plat-03) through [PLAT-07](ISSUES.md#plat-07) and the
  [platform workload ambition assessment](audits/2026-12-27-platform-workload-ambition-assessment.md).

### Known behavioural limitations and exclusions

- Supplementary Linux boot checks: `boot_gap_tests.py` covers SMP short boot, all release
  profiles short boot, checkpoint split/resume equivalence, and sampled dump boot with
  explicit pass criteria ([performance/boot-baselines.md](performance/boot-baselines.md#supplementary-linux-boot-gap-tests)).
- Same-host speed tracking: [docs/performance/generate-baseline.sh](performance/generate-baseline.sh)
  refreshes [performance/baseline.md](performance/baseline.md), the four boot dimensions
  in [performance/boot-baselines.md](performance/boot-baselines.md), and (mandatory on
  every perf run) workload coverage in [ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items)
  and [ISSUES.md](ISSUES.md). Controlled 3-rep option matrices are in
  [performance/option-matrix.md](performance/option-matrix.md); the workflow guide is
  [performance/README.md](performance/README.md).
- Coverage limits: RVV (`Zve64x`/`V`) Linux coverage is the R2 `simd` initrd workload;
  `simir boot` rejects timing-model options and multi-hart dumps (runtime markers only);
  remaining uncovered specs are tracked in [ISSUES.md](ISSUES.md) and [ISA.md §8](ISA.md#8-workload-coverage-and-uncovered-items).
- The workload gate is marker/checksum-level, not cycle-accurate against QEMU; timing
  model claims come from `timing`/`perf` tests.
- KVM guest coverage is a flat VS payload with an MMIO exit; no guest OS, SBI or
  interrupts inside the VS guest, and no KVM-host checkpoint.
- Accelerator/SIMT coverage is golden-model and Rust-test based (no QEMU model).
- The maintained evidence is Rust unit/integration tests plus the unified Linux workload
  gate; external guest suites, upstream riscv-tests/Spike/Sail differentials, Linux 6.x
  assets, and cross glibc/gcc toolchain paths are not part of it.
- TLB counters are covered by Rust tests; no standalone `tlb_stats` entry is maintained.
- Offline calibration ([calibration.py](../tools/calib/calibration.py),
  [opgraph.py](../tools/calib/opgraph.py)) and DSE ([dse.py](../tools/dse/dse.py)) tools
  are stdlib-only, file-based, and never linked into `simir` or run in the guest/timing
  path; they produce static-provenance ranking inputs (`runtime_inference: false`), never
  timing evidence rows, gates, or releases. Admission requires exact deterministic replay
  rows; the pinned GEM5 `RiscvO3CPU` preset has its own provenance identity, and named
  timing profiles are static presets gated by accuracy `timing` (ADR 0045).
- Timing is a read-only analytic local model: the 5-stage in-order pipeline plus the
  optional decoupled command/uop queue and ROB sub-model (`simir timing --queue`) are
  deterministic trace consumers with no hardware-accuracy or out-of-order claim
  (ADR 0001, ADR 0026). Optional extensions (posted store buffer/forwarding, shared memory
  port, fully-associative LRU TLB with fixed walk latency, analytic multi-hart contention;
  `simir timing --store-buffer/--tlb/--multihart`) and cache-dimension parity extensions
  (latency split, next-line/stride prefetch, LRU/FIFO, write-allocate/clean, MSHR bounds,
  memory channels/bus; `simir timing --l1-sequential/--l1-prefetch/--replacement/
  --no-write-allocate/--l1-mshrs/--memory-channels`) are default-off, do not model
  coherence or cycle-level SMP interleaving, and do not claim hardware accuracy. Unmodeled
  GEM5 classic-cache dimensions (write-through, exclusive clusivity, other
  replacement/prefetcher classes, write buffers/allocator, compression, partitioning,
  diagnostics, custom ranges) fail the cache-hierarchy dialect admission (ADR 0044); no
  prefetch queue latency or coalescing is modeled. GEM5 scalar, RVV vector, and bare-metal
  fuzzy/stress rows are deltas only, never a cycle oracle or guest-correctness claim
  (ADR 0046).
- JIT code generation remains out of scope (ADR 0029 / ADR 0042); no JIT test entry is
  maintained.
- Full-rootfs claims, KVM deployment claims and formal ISA proofs are not made.

## 7. ISA completeness and specification stages

Sources pinned on 2026-12-26: the [Ratified Specifications page](https://riscv.org/specifications/ratified/)
and the [Ratified ISA Specifications library](https://docs.riscv.org/reference/isa/index.html)
snapshot 20260120 (Volumes I and II); full pins in
[cli-config-testing.md §6](dev/cli-config-testing.md#6-pinned-upstream-assets-and-references).
Only official-stage Ratified specifications may enter a contract, profile bit, checkpoint
ABI, or oracle claim; stage tracking is [PROC-01](ISSUES.md#proc-01).

### 7.1 Official specification stages

| Official stage | Official meaning (condensed) | simIR contract rule |
|---|---|---|
| Draft and Development | Ideas and text remain subject to change; feedback is expected. | Monitor only; no contract, profile, or oracle claim. |
| Stable | Core structure is settled; remaining changes are limited in scope. | Monitor only; never a frozen profile dependency. |
| Frozen | Changes are unlikely and need a high threshold; follow-on extensions cover other changes. | Intake candidate after ratification only; no release claim while Frozen. |
| Ratified | No changes are allowed; modifications require a follow-on extension. | Only stage eligible for a contract, profile bit, checkpoint ABI, or oracle claim; record the exact manual/spec version. |

### 7.2 Covered and uncovered contracts

Each official specification group is either **covered** (已覆盖, implemented and evidenced
in this release) or **uncovered** (未覆盖, tracked by an issue). There are no other
states. Covered entries carry no dates or evidence here; evidence rules live in
[cli-config-testing.md §7](dev/cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence)
and coverage cells in [ISA.md §8](#8-workload-coverage-and-uncovered-items). Uncovered
entries are tracked by the named issue in [ISSUES.md](ISSUES.md).

### 7.3 Covered contracts — official manual snapshot 20260120

| Official specification group | Stage |
|---|---|
| Unprivileged: RV64I 2.1, Zicsr 2.0, Zifencei 2.0 | Ratified |
| Unprivileged: M 2.0, A 2.1, F 2.2, D 2.2, C 2.0 | Ratified |
| Unprivileged: B 1.0.0 — Zba/Zbb/Zbs; Zbc/Zbkb/Zbkc/Zbkx via `unpriv`/`crypto` | Ratified |
| Unprivileged: Zicond 1.0, Zihintpause 2.0, Zihintntl 1.0, Zimop 1.0, Zacas 1.0 (`unpriv`) | Ratified |
| Unprivileged: Zicntr/Zihpm 2.0 (`sstc` and later profiles) | Ratified |
| Unprivileged: RVWMO 2.0 — functional ordering; formal proof not claimed | Ratified |
| Unprivileged: V 1.0 — full V at VLEN=128/ELEN=64 (`rvv`, `rvv-fp`) | Ratified |
| Unprivileged: Scalar Cryptography 1.0.1 — Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh (`crypto`) | Ratified |
| Privileged: Machine-level 1.13; Supervisor-level 1.13 | Ratified |
| Privileged: Sstc 1.0; Svadu; Svpbmt/Svinval/Svade/Svvptc (`sv`) | Ratified |
| Privileged: H 1.0 | Ratified |
| Privileged: AIA Smaia/Ssaia | Ratified |
| Profile revisions: RVA23.1/RVB23.1 add no mandatory-group delta beyond RVA23 (optional additions in §7.4) | Ratified |

### 7.4 Uncovered specs — tracked by issues

| Official specification group | Issue |
|---|---|
| Unprivileged: RV32I 2.1, RV32E/RV64E 2.0, Q 2.2, Zfh/Zfhmin, BF16, Zfa, Zfinx/Zdinx/Zhinx/Zhinxmin, Zc*, Zawrs, Zabha, Zalasr, Ztso, vector crypto, Zilsd/Zclsd, CFI (`Zicfilp`/`Zicfiss`) | [ISA-06](ISSUES.md#isa-06) |
| Privileged: Smstateen/Ssstateen, Smcsrind/Sscsrind, Smepmp, Smcntrpmf, Smrnmi, Smcdeleg/Ssccfg, Smdbltrp/Ssdbltrp, Smctr, Sscofpmf, pointer masking, CFI privileged controls | [ISA-08](ISSUES.md#isa-08) |
| Separate specs: Svnapot, debug triggers | [ISA-08](ISSUES.md#isa-08) |
| Profile additions: RVA23.1/RVB23.1 optional (Svrsw60t59b, Smdbltrp/Ssdbltrp, Smcdeleg/Ssccfg, Ssctr/Sscsrind, Ssqosid), Zibi (`beqi`/`bnei`) | [ISA-09](ISSUES.md#isa-09) |
| Security/IOMMU: IOMMU, Smmtt, CoVE/AP-TEE, IOPMP | [ISA-02](ISSUES.md#isa-02) |
| Accelerator: Zve/Zvt and Coral NPU matrix/tensor | [ISA-07](ISSUES.md#isa-07) |

See [§6](#known-behavioural-limitations-and-exclusions) for the behavioural limits of the
implemented contracts.

## 8. Workload coverage and uncovered items

Coverage is a functional hard goal, tracked per item in [ISSUES.md](ISSUES.md), and
verified with performance runs. Evidence: sampled `boot --dump` (`--dump-sample 25000`,
layers `ir,dialect`, categories `decode,csr,control,memory,device,trap`), runtime
markers/counters, and static ELF disassembly (`scripts/collect-dump-evidence.sh` and
[tools/workloads/coverage.py](../tools/workloads/coverage.py)). `real` = observed in
dump/runtime; `formal` = ELF/profile only; `none` = neither; sampled absence is not
promoted to real. Regenerate this section and the [ISSUES.md](ISSUES.md) summary during
every performance run:

`coverage.py --update-isa docs/ISA.md --update-issues docs/ISSUES.md --out evidence/log/perf/coverage.json`

The generated block below replaces the former `performance/ISA.md §8` report. Gap
ranking uses score = 0.45×impact + 0.35×priority + 0.20×(6−cost). R2 closed the workload/
test gaps; remaining GAP-09..12 are out-of-release ISA breadth. Supplementary boot gap tests
(SMP, all profiles, checkpoint split/resume, dump sampling) are in
[performance/boot-baselines.md](performance/boot-baselines.md).

[//]: # (workload-coverage:start)
Status legend: `R` = real effective coverage (sampled dump execution or runtime
marker/counter evidence), `F` = formal coverage (static ELF disassembly or enabled
profile only), `-` = not covered. Sampling uses `--dump-sample` and records the
captured sequence range and decoded sample counts below.

### Evidence metadata

| Workload | Profile | Dump lines | Decoded samples | Seq range | Trap causes | Device accesses | Priv | Static insns | Runtime stop |
|---|---|---:|---:|---|---:|---:|---|---:|---|
| base | base | 22245 | 7419 | 0..185450000 | - | 2 | m,s | 3942 | Marker("SIMIR_BOOT_OK") steps=185464406 traps=98611 |
| llama2-int8 | base | 23217 | 7749 | 0..193750000 | 2,5 | 3 | m,s,u | 3942 | Marker("SIMIR_BOOT_OK") steps=193772174 traps=100026 |
| isp-conv | base | 24859 | 8494 | 0..212500000 | 2 | 1 | m,s,u | 3942 | Marker("SIMIR_BOOT_OK") steps=212511858 traps=106137 |
| crypto | base | 25410 | 8465 | 0..212650000 | 2,7 | 4 | m,s,u | 3942 | Marker("SIMIR_BOOT_OK") steps=212653920 traps=105897 |
| kvm-guest | hypervisor-aia | 20626 | 7043 | 0..176050000 | - | 2 | m,s | 468 | Marker("SIMIR_KVM_HOST_DONE") steps=176068146 traps=5869 |
| llm-ops | base | 26270 | 9069 | 0..226725000 | 5 | 5 | m,s,u | 3942 | Marker("SIMIR_BOOT_OK") steps=226736326 traps=109991 |
| stack | base | 22450 | 7411 | 0..185275000 | 7 | 1 | m,s,u | 3942 | Marker("SIMIR_BOOT_OK") steps=185279921 traps=97359 |
| kvm-smp | hypervisor-aia | 0 | 0 | - | - | 0 | - | 3942 | Marker("SIMIR_KVM_HOST_DONE") steps=361478762 traps=12079 |
| simd | rvv-fp | 15103 | 5199 | 0..129975000 | 5 | 0 | m,s,u | 396 | Marker("SIMIR_BOOT_OK") steps=129978434 traps=5463 |
| smp | base | 0 | 0 | - | - | 0 | - | 562 | Marker("SIMIR_BOOT_OK") steps=373035597 traps=175991 |
| simt | rvv | 17998 | 6098 | 0..152425000 | - | 0 | m,s,u | 618 | Marker("SIMIR_BOOT_OK") steps=152425031 traps=5489 |
| crypto-zk | crypto | 21033 | 7018 | 0..175500000 | 2 | 6 | m,s,u | 2051 | Marker("SIMIR_BOOT_OK") steps=175514413 traps=93715 |

### Coverage matrix

| Feature | base | llama2-int8 | isp-conv | crypto | kvm-guest | llm-ops | stack | kvm-smp | simd | smp | simt | crypto-zk |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| RV64I base integer (`rv64i`) | R | R | R | R | R | R | R | R | R | R | R | R |
| M multiply/divide (`m`) | R | R | R | R | R | R | R | F | R | F | R | R |
| A atomics (`a`) | R | R | R | R | R | R | R | F | R | F | R | R |
| F single FP (`f`) | F | F | F | F | F | F | F | F | R | F | F | F |
| D double FP (`d`) | F | F | F | F | F | R | F | F | R | F | F | F |
| C compressed (`c`) | R | R | R | R | R | R | R | F | R | F | R | R |
| Zba address generation (`zba`) | F | F | R | R | F | R | R | F | F | F | F | F |
| Zbb bit manipulation (`zbb`) | R | R | R | R | R | R | R | F | R | F | R | R |
| Zbs single-bit (`zbs`) | F | F | F | F | F | F | F | F | F | F | F | F |
| Zicsr CSR instructions (`zicsr`) | R | R | R | R | R | R | R | F | R | F | R | R |
| Zifencei fence.i (`zifencei`) | F | F | F | F | F | R | F | F | F | F | F | F |
| Zicntr counters (`zicntr`) | - | - | - | - | R | - | - | F | R | - | R | - |
| Zihpm HPM counters (`zihpm`) | - | - | - | - | R | - | - | F | F | - | F | - |
| Sstc supervisor timer (`sstc`) | - | - | - | - | R | - | - | F | F | - | F | - |
| Svadu hardware A/D (`svadu`) | - | - | - | - | R | - | - | F | F | - | F | - |
| Smaia/Ssaia AIA (`aia`) | - | - | - | - | R | - | - | R | - | - | - | - |
| H hypervisor (`h`) | - | - | - | - | R | - | - | R | - | - | - | - |
| Zve64x integer vector (`zve64x`) | - | - | - | - | - | - | - | - | R | - | R | - |
| V vector FP (`v`) | - | - | - | - | - | - | - | - | R | - | - | - |
| Scalar crypto (Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh) (`crypto`) | - | - | - | - | - | - | - | - | - | - | - | R |
| M/S/U privilege modes (`priv`) | R | R | R | R | R | R | R | F | R | F | R | R |
| Sv39/Sv48/Sv57 MMU (`mmu`) | R | R | R | R | R | R | R | R | R | R | R | R |
| PMP (`pmp`) | F | F | F | F | R | F | F | F | F | F | F | F |
| Platform devices (UART/CLINT/PLIC/virtio/fw_cfg) (`devices`) | R | R | R | R | R | R | R | R | R | R | R | R |
| KVM host/VS guest (`kvm`) | - | - | - | - | R | - | - | R | - | - | - | - |
| Accelerator domains (NPU/matrix/SIMT/hostsimd) (`accel`) | - | - | - | - | - | - | - | - | - | - | R | - |

### Gap priority ranking

Score = 0.45×impact + 0.35×priority + 0.20×(6−cost), each dimension 1..5.

| Rank | ID | Gap | Impact | Priority | Cost | Score | Issue |
|---:|---|---|---:|---:|---:|---:|---|
| 1 | GAP-09 | CMO extensions (Zicbom/Zicboz/Zicbop) | 3 | 2 | 4 | 2.45 | [ISA-01](ISSUES.md#isa-01) |
| 2 | GAP-10 | Remaining unprivileged extensions | 2 | 2 | 3 | 2.2 | [ISA-06](ISSUES.md#isa-06) |
| 3 | GAP-12 | Privileged/system breadth | 2 | 2 | 4 | 2.0 | [ISA-08](ISSUES.md#isa-08) |
| 4 | GAP-11 | Security/IOMMU extensions | 2 | 2 | 5 | 1.8 | [ISA-02](ISSUES.md#isa-02) |
[//]: # (workload-coverage:end)

Every uncovered workload gap is tracked by an issue; there are no free-floating TODOs.
