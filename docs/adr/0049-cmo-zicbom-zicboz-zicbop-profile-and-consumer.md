# 0049 — CMO extensions (Zicbom/Zicboz/Zicbop), explicit consumer, observable effects, and oracle

Date: 2026-12-28. Status: accepted; closes ISA-01 on top of
[ADR 0048](0048-unpriv-sv-breadth-and-u64-extension-bits.md) and
[ADR 0044](0044-cache-hierarchy-dialect-and-gem5-classic-dimension-mapping.md). No runtime
inference, new Cargo dependency, or `SIMIR_*` switch is added.

## Context

ISA-01 tracks the cache-management extensions Zicbom (cbo.clean/cbo.flush/cbo.inval),
Zicboz (cbo.zero), and Zicbop (prefetch.i/r/w). The register recorded them as a gap
(`GAP-09`) with no current consumer: simIR has no private cache hierarchy (the timing cache
dialect in ADR 0044 is an offline analysis model, not architectural state), and implementing
instructions whose effects are invisible would not be testable. The frozen `base`,
`unpriv`, `sv`, `crypto`, `rvv`, `hypervisor`, and `hypervisor-aia` profiles, their DTB
strings and checkpoint identities must stay unchanged, and the pinned LLVM 21 assembler and
QEMU 11.1.3 oracle must agree on encodings and semantics.

## Decision

1. **Appended `cmo` profile.** Append `Extension` bits 38..40 (`Zicbom`, `Zicboz`,
   `Zicbop`); `--profile cmo` selects
   `rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zicbom_zicboz_zicbop()` (bits
   `0x1c0_0000_0eff`), leaving every earlier profile bitmask, DTB byte sequence, oracle
   string, and legacy checkpoint byte-identical. `required_extension` maps the CBO typed ops
   to Zicbom/Zicboz and prefetch hints to Zicbop; only `cmo` contains those bits. Prefetch
   hints alias ORI with `rd=x0`, so `Profile::allows` keeps them legal in every profile
   (typed decoding names the hint without changing the base ORI result).
2. **Named consumer.** The consumer is the freestanding Linux 7.3 initrd workload `cmo`
   ([cmo.c](../../tests/linux/workloads/cmo.c)), a user-mode `/init` under the `cmo` profile
   that (a) clears a 64-byte cache block with `cbo.zero` from an unaligned pointer and checks
   the aligned block becomes zero while the neighbouring block is untouched, (b) publishes
   a dirty buffer with `cbo.clean`/`cbo.flush` and checks data is preserved, (c) issues
   `prefetch.i`/`prefetch.r`/`prefetch.w` hints, and (d) keeps a tight sampled loop over the
   executed CMO mnemonics. Its deterministic markers and FNV-1a checksum are pinned and
   matched by the QEMU 11.1.3 oracle. `cbo.inval` remains illegal in Linux U-mode because
   Linux sets only `senvcfg.CBCFE`/`CBZE` (CBIE stays zero); the Rust guest tests cover
   `cbo.inval` and every privilege/guest legality path.
3. **Observable effects (architectural, coherent memory).**
   - `cbo.zero` aligns `rs1` down to the 64-byte cache block (QEMU helper), requires store
     permission for the whole block through the effective translation (including PMP and
     two-stage VS translation), and performs eight 8-byte zero stores through the
     translated address. The written zeros are visible to later loads, observers, and
     checkpoints; a translation or bus fault raises the store-fault class (store page,
     store guest-page, or store access) at the aligned block address.
   - `cbo.clean`/`cbo.flush`/`cbo.inval` probe the effective translation for load-or-store
     permission on the 64-byte block (load first, then store; a failure raises the store
     fault class, matching QEMU `check_zicbom_access`) and move no data bytes in simIR's
     coherent memory model; observers see no load/store event.
   - `prefetch.i/r/w` are architectural NOPs: no translation, no data access, no trap,
     legal in every profile.
   - Legality follows QEMU `check_zicbo_envcfg`: M mode is always allowed; S mode (V=0)
     requires `menvcfg.CBCFE` for clean/flush, any nonzero `menvcfg.CBIE` field value for
     inval, and `menvcfg.CBZE` for zero (illegal instruction otherwise). U mode (V=0)
     additionally requires the same bit in `senvcfg` (illegal instruction). With
     virtualization, menvcfg is checked first (illegal), then `henvcfg` and, for VU,
     `senvcfg` raise virtual-instruction faults (cause 22). Missing faults delegate exactly
     as any other illegal/virtual instruction.
4. **Encodings and typed model.** MISC-MEM (`0x0f`) funct3=2 with `funct7=0`, `rd=0`, and
   bits 24:20 selecting 0/1/2/4 maps to `CboInval`/`CboClean`/`CboFlush`/`CboZero`; other
   selectors or nonzero rd/funct7 are reserved errors. Zicbop prefetch is ORI with `rd=x0`
   and `imm[4:0]` = 0/1/3 (`PrefetchI`/`PrefetchR`/`PrefetchW`) where
   `offset = imm & !0x1f` (multiple of 32 in [-2048, 2016]); non-hint low-5 selectors and
   the canonical `ori x0, x0, imm` hint remain ORI. Decode/encode/format round-trip and the
   LLVM-MC corpus group (`cbo.*` with `-mattr=+zicbom,+zicboz`, `prefetch.*` with
   `+zicbop`) pin the bytes. IR effects read the base register, write no rd, and mark
   `cbo.zero` as a memory write only.
5. **Block size and DT contract.** The block size is the QEMU virt/QEMU-11.1.3 default 64
   bytes. The `cmo` profile emits `zicbom`, `zicboz`, `zicbop` in
   `riscv,isa-extensions` and adds `riscv,cbom-block-size`, `riscv,cboz-block-size`,
   `riscv,cbop-block-size` `<64>` to the CPU node; frozen profiles emit none of these
   properties or strings, keeping their DTBs byte-identical. OpenSBI 1.9 then sets
   `menvcfg.CBIE/CBCFE/CBZE` and Linux 7.3 enables the workload as observed in the boot log
   and the `LINUX_CMO_OK` marker.
6. **Oracle.** QEMU 11.1.3 TCG is the semantic oracle: the `cmo` Linux initrd run uses the
   pinned rv64 oracle CPU with `zicbom=true,zicboz=true,zicbop=true` (h/sstc/svadu off),
   producing the same markers and checksum as simIR; QEMU `check_zicbo_envcfg`, aligned-down
   block handling and store fault classes define the legality/access rules; LLVM 21 defines
   CMO encodings; QEMU's `hw/riscv/fdt-common.c` block-size property names define the DT
   contract. Workload coverage adds the `cmo` feature (dump mnemonics `cbo.*`/`prefetch.*`)
   and removes `GAP-09`; ISA-01 closes with Rust guest/MMU/CSR/checkpoint evidence plus the
   QEMU-matched Linux workload.
7. **Explicit limits.** No cache hierarchy, dirty/clean tracking, or timing-cache model is
   introduced: clean/flush/inval are coherence probes with no data movement, not cache state
   transitions. Block size is fixed at 64 bytes (no per-platform size configuration or
   larger blocks). cbo zeroing is modeled as eight 8-byte stores (observer granularity is
   the existing bus store width). Zicbop defines prefetch as a hint only; no prefetch
   timing effect is modeled. RV32, PMP granular-block corner cases beyond the existing
   translation probes, and speculative effects are out of scope.

## Alternatives

- **Model a private cache hierarchy for CMO effects:** rejected; the repository has no
  architectural cache state, and ADR 0044 already keeps cache hierarchy in an offline
  timing dialect. A fake dirty-state model would create unobservable state and checkpoint
  churn without an oracle.
- **Treat clean/flush/inval as memory reads or writes:** rejected; coherent memory needs no
  data movement, and QEMU's helpers only probe permissions. Recording synthetic accesses
  would corrupt observer/trace counts.
- **Widen an existing profile with CMO bits:** rejected; frozen bitmasks, DTB bytes and
  checkpoint identity are pinned; the explicit `cmo` profile keeps the consumer opt-in.
- **Skip the Linux workload and rely on Rust tests only:** rejected for ISA-01 because the
  issue requires an ADR-defined consumer and QEMU oracle; the `cmo` initrd workload gives
  real Linux 7.3 execution evidence while Rust tests cover the legal/illegal matrix.
- **Use a block size other than 64 or derive it from the timing cache dialect:** rejected;
  QEMU 11.1.3 virt fixes 64 bytes, and the timing dialect is not architectural state.

## Consequences

- ISA-01 closes with the `cmo` profile, typed decode/encode/format/effects/execute paths,
  envcfg legality across M/S/U/HS/VS/VU, DTB block-size advertisement, CLI/config
  acceptance, LLVM-MC corpus coverage, Rust guest/MMU/CSR/checkpoint tests, and the
  QEMU-matched Linux initrd workload `cmo`.
- `cbo.zero` is the only data-moving CMO instruction; `cbo.clean`/`cbo.flush`/`cbo.inval`
  retire after translation permission probes, and prefetch hints are NOPs in base too.
- Frozen profiles, existing checkpoints, existing DTB bytes and existing workload pins stay
  unchanged; coverage adds the `cmo` feature and drops `GAP-09`, so the workload matrix
  counts increase by one workload column.
