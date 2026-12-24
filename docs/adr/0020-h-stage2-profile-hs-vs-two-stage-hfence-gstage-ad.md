# 0020 — H-STAGE2: `h` profile, HS/VS privilege and traps, two-stage translation, HFENCE and G-stage A/D

Date: 2026-12-24 (H-track stage of [0014](0014-h-aia-x-t-phasing.md), re-phased by
[0018](0018-community-follow-strategy-and-rephasing.md); Iteration 2 front half + Iteration 3
back half delivered together in one change).
Status: accepted and implemented in the working tree on top of `e2967e94` (working tree also
carries X-AIA ADR 0019 + T-UART-PARITY; this ADR covers the H-STAGE2 additions only).
Frozen `c5`/`x1`/`x2`/`aia` profile bitmasks, `testkit::ORACLE_CPU`, `testkit/lib.rs`,
`tests/guest`, `simctl/tests/linux_boot.rs`, default `qemu-virt` board/DTB bytes and all
existing gate semantics stay untouched.

## Context
The frozen C4/C5 oracle has `h=false`, so every H capability needs its own profile, oracle
string and test files (the same rule as X1/X2/X-AIA). H-STAGE2 is the first vertical H
stage: a hypervisor can run a guest VM with two-stage translation while QEMU 11.1.3
arbitrates the architecture. H-VIRT-IRQ (VGEIN, guest interrupt files, AIA×H) and
H-KVM-BOOT (Linux 7.3 LTS `CONFIG_KVM=y` host) build on this core; X-AIA already delivered
the IMSIC/APLIC devices they will reuse.

The QEMU 11.1.3 `virt` board with `rv64,h=true` and the frozen off/on extension lists
(`sstc/svadu/zicntr/zihpm` on, CMO/Zfa/Zbc/Svvptc/Sdtrig/Zihint* off, A/F/D/C/Zba/Zbb/Zbs/
Zicsr/Zifencei on, `smaia/ssaia` off) is a clean non-AIA H oracle. Probes recorded in
gitignored `evidence/log/h-probe/` (`probe-h.log`, `probe-h-delta.log`, `boot-haia.log`,
`boot-hfull.log`) pin the CPU string, the `h` ISA string/DTB behaviour and the MIDELEG/
MEDELEG reset values; the AIA+H combination is deliberately left for a later profile
(`h-virt`).

## Decision
1. **New cumulative profile `h`.** `Extension::H` is appended as bit 17 after AIA's bits
   15/16; earlier bitmasks (`c5` 0x0eff, `x1` 0x3fff, `x2` 0x7fff, `aia` 0x1ffff) are
   unchanged and `from_bits` rejects bit >= 18. New profile
   `Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_h()` (bits
   `0x27fff`, x2 plus H, **not** Smaia/Ssaia). CLI `--profile c5|x1|x2|aia|h` on
   `run`/`boot`/`debug gdb`/`timing`, default `c5`; `--profile h` keeps the non-AIA
   `qemu-virt` board (PLIC, no IMSIC/APLIC) unless `--board` is given. DTB generation
   appends `h` to the extension list and `rv64imafdch_...` to the ISA string only for H
   profiles (`svadu` stays immediately before `h`); frozen/X1/X2/AIA DTBs stay
   byte-identical. The oracle string lives in the new test file
   `src/rust/simctl/tests/h_guest.rs` (`ORACLE_H_CPU`, never in `testkit/lib.rs`).
2. **H/VS CSRs and privilege/trap model.** `isa::metadata::csr` registers 26 H/VS CSRs
   only for H profiles (`vsstatus/vsie/vstvec/vsscratch/vsepc/vscause/vstval/vsip/
   vstimecmp/vsatp`, `hstatus/hedeleg/hideleg/hie/htimedelta/hcounteren/hgeie/henvcfg/
   htval/hip/hvip/htinst/hgatp/hgeip` read-only, `mtval2/mtinst`; `vstimecmp` only when
   Sstc is also present). `hart/arch/csr.rs` implements QEMU's check order: profile lookup
   -> read-only -> H predicates (TVM for `satp`/`hgatp`, VTVM for `vsatp`/`satp` under
   V=1, `hstatus.VTW`/`VTSR`, Sstc predicates for `stimecmp`/`vstimecmp` using
   `mcounteren.TM`/`menvcfg.STCE` and `hcounteren.TM`/`henvcfg.STCE`, counter predicates
   with `mcounteren`/`hcounteren`/`scounteren`) -> effective privilege (`S` with `V=0`
   is HS, effective machine privilege 2) and `csr_priv = (addr >> 8) & 3`; a write/read
   below the required virtualized privilege becomes `CsrError::VirtualInstruction`
   instead of `Illegal` (exec maps it to trap cause 22 with the raw instruction in tval).
   WARL/reset rules mirror QEMU 11.1.3: `misa.H=1`, `mideleg` reset/orphan bits `0x1444`,
   `hstatus` reads force VSXL=2 and clear VSBE/HUKTE/HUPMM, `henvcfg` connects PBMTE/STCE/
   ADUE/DTE from `menvcfg`, `hcounteren` mask `0x7ffff`, `hgeie`/`hgeip` are zero
   (GEILEN=0), `htinst` writes are ignored, `satp`/`vsatp`/`hgatp` accept only Bare/
   Sv39/Sv48/Sv57 modes (8/9/10; else keep the old value), `hgatp` layout is mode 63:60,
   VMID 57:44, PPN 43:0, `vsstatus` resets to `MSTATUS_RESET`, and `menvcfg`/`henvcfg`
   writes re-legalize the connected bits. Interrupt-delegation CSRs (`mideleg`, `hideleg`,
   `mie`, `mip`, `hvip`, `hip`, `hie`, `vsie`, `vsip`, `sie`, `sip`) use QEMU's raw
   `(new_val, wr_mask)` read-modify-write contract (`HartState::h_raw_op` dispatched from
   `exec.rs`) so `csrrs`/`csrrc` aliases, VS-bit shifting and forced `0x1444` behave like
   QEMU; Sstc `STIP` and `VSTIP` are derived from `time`/`stimecmp`/`vstimecmp` (with
   `htimedelta`) rather than stored, and a VSTIP-only write is skipped while the virtual
   timer line is asserted.
3. **Trap entry/return, bank swap and reporting.** `State` keeps the H bank (`mstatus_hs`,
   `stvec_hs`, `sscratch_hs`, `sepc_hs`, `scause_hs`, `stval_hs`, `satp_hs`) alongside the
   active HS/VS bank (`*status`, `stvec`, `sscratch`, `sepc`, `scause`, `stval`, `satp`)
   and a `virtual_enabled` (V) latch. `swap_hypervisor_regs` swaps the S-mode register
   views (MXR/SUM/SPP/SPIE/SIE/UXL/FS in the status word) and the six S CSRs when entering
   or leaving V=1, matching QEMU's `swap_hypervisor_regs`; the `*_hs` copies always hold the
   HS values. `h_enter_trap` implements the full delegation chain: a cause delegated by
   `hedeleg`/`hideleg` while V=1 traps into VS (stays V=1, writes `vs*` CSRs and `stvec`,
   no swap, `hstatus.SPV/SPVP` untouched, `htval=0` and `hstatus.GVA=0` for the local
   view; async VS causes 2/6/10 are renumbered to 1/5/9 on delivery); an undelegated V=1
   trap swaps to HS, sets `hstatus.SPV=1`, `SPVP=prev==S`, `GVA=write_gva`, copies
   `guest_phys_fault_addr` into `htval`, clears `V`, and writes HS `scause/stval/sepc/
   htinst` and vector; an M-target trap swaps first, sets `MPV`, `GVA` (when a guest
   physical fault address is present), `mtval2`/`mtinst`, and leaves HS side registers
   holding the HS values. `htinst`/`mtinst` follow QEMU's `riscv_transformed_insn`: loads/stores
   are transformed into their 32-bit form with the offset field placed in rs1 (16-bit
   origin bit cleared), fetches yield 0, and an indirect G-stage failure reports
   `htinst=0x3000` (store +0x20) with `htval` = the VS PTE GPA (>>2) instead of the direct
   `htval=(im_addr|offset)>>2`. Trap entry clears the transient latches
   (`two_stage_lookup`, `two_stage_indirect_lookup`, `guest_phys_fault_addr`, `bins`) while
   `guest_phys_fault_addr` is also cleared at each `tlb_fill`-equivalent translation start,
   matching the QEMU distinction. `mret` and `sret` implement the H legality matrix
   (TSR/VTSR, TVM/VTVM, WFI TW/VTW, SRET/MPRV/MPV/V=1 VTSR) and restore the virtualized
   target (`SPV`+swap on `sret` from HS, `MPV`+swap on `mret`, `V=1` stays VS).
4. **Two-stage translation (HV MMU).** `hart/memory/mmu.rs` gains a `TranslationStage`/
   `TranslationContext::two_stage` path: a VS-stage walk (Sv39/Sv48/Sv57, root `vsatp`
   or active `satp` while V=1, all PTE PPNs interpreted as GPAs) feeds a G-stage walk
   (Sv39x4/Sv48x4/Sv57x4 with 11-bit root indices and 41/50/59-bit non-negative GPAs,
   root `hgatp`, PTE PPNs as HPAs). G-stage walks as U-mode with SUM clear (leaf requires
   U=1), MXR comes from the HS `mstatus` (or host `mstatus` in background two-stage),
   VS-stage S access to U leaves obeys SUM/MXR, and every VS-stage PTE read and A/D
   write-back is itself G-stage translated; a G-stage failure on a VS PTE access is an
   indirect guest-page fault against that PTE's GPA. Both stages perform Svadu hardware
   A/D updates: VS-stage updates require `menvcfg.ADUE` (and `henvcfg.ADUE` when V=1;
   background MPRV+MPV uses `menvcfg` only), G-stage updates require `menvcfg.ADUE` only.
   With ADUE=0 a missing A (or D on a store) faults without write-back (same rule as
   X-SVADU, including the debug read-only walk); a VS A/D write-back is a guest-physical
   store that also needs a G-stage store-capable leaf. `MmuFault` carries the detailed
   kind (Page/GuestPage/Access), two-stage/indirect flags and guest-physical fault
   address so `hart.rs` maps direct VS faults to 12/13/15, indirect/direct G faults to
   20/21/23 (instruction/load/store guest-page fault), and PMP/PMA denials to 1/5/7.
   Privilege for the final physical access is the original effective privilege (MPRV/MPV
   aware); page-table walks are S-mode physical accesses and G-stage/both-stage PTE
   write-backs are PMP-checked S stores. Background `MSTATUS_MPRV` with `MPV=1` and V=0
   uses `vsatp` + `hgatp` (MPP selects S/U) and is covered by the golden/cached tests.
5. **Stage-tagged TLB and HFENCE.** `hart/memory/tlb.rs` extends entries with
   `TlbStage { Host, Guest, GStage }`, the full space tag (`satp`/`vsatp` for first-stage
   entries, `hgatp` for G-stage entries), ASID and VMID, plus the bus translation epoch.
   Normalization keeps old Host entries equivalent (`asid` from `satp`, VMID 0) and
   derives Guest VMID from the current `hgatp` and GStage VMID from the tagged `hgatp`;
   a change of any tag or the full space value simply never hits. `sfence_vma` with V=1
   targets VS-stage entries of the current VMID (without V it stays Host-only);
   `HFENCE.VVMA` drops VS-stage entries of the current VMID scoped by rs1 GVA and rs2
   ASID; `HFENCE.GVMA` drops G-stage entries scoped by rs1 GPA (`rs1<<2`) and rs2 VMID
   (x0 = all), never crossing regimes. The existing watch/epoch rule (ADR 0013) still
   holds: every page-table page used by a cached leaf is watched at its host physical
   address at insert time, a guest-visible store that hits a watched page bumps the epoch,
   and a translator-internal A/D write-back goes through `Bus::write_pte` which does not
   bump the epoch (the cached leaf is updated in place via `update_pte`, and a later
   permission re-check uses the updated PTE). G-stage and VS-stage A/D write-backs
   therefore keep both cached stages usable; a guest store to either a VS or G PTE page
   bumps the epoch and forces a fresh walk (no G-stage PTE epoch exception needed beyond
   the existing watch set). TLB contents remain derived and are never serialized.
6. **State/checkpoint.** `HartState` already reserved the H fields; the checkpoint payload
   appends an H section only when the profile contains H: the V byte plus 27 u64 words
   (`mstatus_hs`/`stvec_hs`/`sscratch_hs`/`sepc_hs`/`scause_hs`/`stval_hs`/`satp_hs`,
   `vsstatus`/`vstvec`/`vsscratch`/`vsepc`/`vscause`/`vstval`/`vsatp`, `hstatus`/`hedeleg`/
   `hideleg`/`htimedelta`/`hcounteren`/`henvcfg`/`hgatp`/`hgeie`/`htval`/`htinst`/
   `vstimecmp`/`mtval2`/`mtinst`) = 217 bytes, so an H payload is **1443 bytes** while
   c5/x1/x2 stay 1226 and AIA stays 1358. Decode validates reserved `satp`/`vsatp`/`hgatp`
   modes and trailing bytes fail closed; `STATE_ABI` stays 2 and profile binding rejects
   restoring an H checkpoint under c5/x1/x2/aia (exit 2, `cannot restore`). Transients
   and the TLB are never serialized; resume rebuilds all translations from state (covered
   by the two-stage checkpoint split/resume test).
7. **Tests and evidence (no frozen edits).**
   - New harness `tests/guest-h/{h.h,h_harness.S,h_link.ld}` (self-contained M->HS boot,
   PMP allow-all, `medeleg=0xf4b7ff`, HS/VS trap handlers and `h_enter_vs`/`h_enter_vu`
   context switching; H/VS CSRs by number, frozen toolchain march plus `_h` for HFENCE).
   - Four self-checking guests driven by `simctl/tests/h_guest.rs` against QEMU 11.1.3
   `ORACLE_H_CPU` (`rv64,h=true,sstc=true,svadu=true,...`) and `simctl run --profile h`:
   `h_priv` (HS-visible H CSR WARL/reset values, VS CSRs from HS, M-CSR traps with raw
   insn in tval, HS traps/returns, HS/VS bank swap, VS/VU legality matrix, `VTVM`/`VTW`/
   `VTSR`, ecall causes 10/8/9, `hedeleg`, CSR privilege/counter/Sstc predicates),
   `h_walk` (Sv39x4+Sv39 main/alias mapping, `henvcfg.ADUE` VS-stage gating + both-stage
   A/D write-back, VS 2 MiB superpage, VS Sv48/Sv57 and G Sv48x4/Sv57x4 roots, G 1 GiB
   leaf, the full direct/indirect fault matrix with exact cause/tval/htval/htinst/GVA,
   VU windows), `h_hfence` (VS-stage rewrites with all four `HFENCE.VVMA` operand forms,
   G-stage rewrites with all four `HFENCE.GVMA` forms, VS self-modification +
   `SFENCE.VMA`, ASID re-tagging), `h_checkpoint` (M->HS->VS two-stage world with UART
   mapped through both stages, prints `A`->`B`->`C` across the VM/HS boundary).
   `h_guest_binaries_match_qemu` requires identical exit status and stdout (`ABC` for the
   checkpoint guest) on both engines; `h_checkpoint_split_run_matches_full_run` pauses at
   step 14500 between `A` and `B` with the two-stage world live, verifies `format_abi=1
   state_abi=2`, resumes and requires stdout `ABC`, a byte-identical final checkpoint,
   and fail-closed exit 2 restore under `qemu-virt`/c5, x1, x2 and `qemu-virt-aia`/aia.
   - Rust UTs: `isa/metadata/{profile,csr}.rs` (H profile/bits/from_bits boundary, H CSR
   lookup closed for frozen/X2/AIA), `hart/arch/{csr,state}.rs` (CSR privilege/VI
   predicates and WARL masks, raw RMW interrupt CSRs, bank swap/htval/htinst/mtval2/mtinst
   traps, VS-delegated exceptions, pending/VS interrupt delivery, WFI/SRET/SFENCE/HFENCE
   legality and TLB scope, H checkpoint section fail-closed), `hart/memory/tlb.rs` (stage/
   VMID/space isolation, VVMA/GVMA scopes, cross-regime non-interference),
   `hart/memory/mmu.rs` (two-stage golden mapping/offsets/permissions, fault classes and
   indirect guest physical address, VS A/D write-back requiring G-stage store, ADUE and
   background-privilege rules, debug read-only + cache invalidation, Sv39x4 widened root/
   VS superpage, randomized uncached-vs-cached two-stage differential with fences and
   epoch drops), `machine/load/boot.rs` (DTB `h` only for H) and
   `simctl/frontend/cli.rs` (`--profile h` selection/board/help). `simctl/tests/h_guest.rs`
   adds 2 integration tests; the frozen `testkit`, `tests/guest`, `linux_boot.rs` and
   `ORACLE_CPU` are not touched.
   - Evidence (gitignored): QEMU H probes and Linux-QEMU behaviour in
   `evidence/log/h-probe/`; guest build/run logs under `.stage/guesth/`; final
   `scripts/check.sh` log under `evidence/log/h-stage2/`.
   - Cross-check against QEMU 11.1.3 source: `target/riscv/tcg/csr.c` (H CSR check,
   predicates, `rmw_*64`, `write_hstatus/henvcfg/menvcfg`, `legalize_xatp`),
   `target/riscv/cpu_helper.c` (`tlb_fill`/`get_physical_address` two-stage/indirect/
   `guest_phys_fault_addr`/`adue`, `do_interrupt` bank swap and htval/htinst),
   `target/riscv/op_helper.c` (`swap_hypervisor_regs`, `sret`/`mret`, WFI/HFENCE legality),
   `target/riscv/insn_trans/trans_rvh.c.inc` (HFENCE decoding and flush), matching the
   probe records in `evidence/log/h-probe/`.
8. **Out of scope / honest limits.** This stage delivers no VGEIN, no guest interrupt
   files, no `hvien`/`hgeie`/`hgeip` non-zero behaviour, no AIA+H profile (`h-virt` is
   the H-VIRT-IRQ profile), no Linux/H-mode boot gate (QEMU H-boot probes exist only as
   reference; the Linux 7.3 LTS H/KVM gate belongs to H-KVM-BOOT), no Svvptc/Svnapot/CMO
   and no `svade`. `vstimecmp`/`htimedelta` storage, Sstc predicates and VSTIP derivation
   exist, but the virtual-timer interrupt-file/VGEIN integration is H-VIRT-IRQ. No
   performance claim.

## Alternatives rejected
- **Reuse the frozen `ORACLE_CPU` with H turned on.** Destroys the frozen C4/C5 oracle
  and gate baseline (ADR 0014 §2); a new profile/AC constant/test file keeps every old
  digest intact.
- **Put AIA and H into one profile now.** QEMU 11.1.3's AIA×H oracle is thin (the H-VIRT-IRQ
  stage needs probes and 11.2.0 reference fixes) and mixing device/IRQ work with the
  two-stage core would make failures expensive to localize; a non-AIA `h` profile is the
  oracle QEMU directly supports.
- **Single-stage TLB entries keyed only by `satp`.** Would alias VS-stage and HS-stage
  entries and different VMIDs; stage/space/ASID/VMID tags plus HFENCE scopes are required
  for correct invalidation.
- **Bump the TLB epoch on translator A/D write-backs.** Would throw away the leaf just
  installed and contradict ADR 0013/0017's rule that A/D write-back converges in place;
  guest-visible PTE writes still bump through the watch set.
- **Report all two-stage failures as ordinary page faults.** QEMU distinguishes direct VS
  faults (12/13/15), guest-page faults (20/21/23) and indirect failures (`htinst=0x3000`,
  `htval`=PTE GPA); the guest matrix checks exact cause/htval/htinst/GVA.

## Consequences
- `Extension` bit 17 is taken (`h` = `0x27fff`); bit 18 is the first unknown. Frozen
  c5/x1/x2/aia bitmasks, DTBs, checkpoints and CLI behaviour are unchanged.
- `hart/arch/csr.rs`, `hart/memory/{mmu,tlb,bus}.rs`, `hart/execution/{exec,hart}.rs`,
  `hart/arch/{state,trap}.rs`, `isa/metadata/{csr,profile}.rs`, `isa/syntax/*`,
  `machine/load/{boot,dtb,fdt}.rs`, `machine/state/checkpoint.rs` and
  `simctl/frontend/cli.rs` gain H paths; all are profile-gated so non-H behavior/digests
  stay identical.
- New `tests/guest-h/`+`simctl/tests/h_guest.rs` differential and H Rust UTs; no new
  Cargo dependency, no `unsafe`, no `SIMIR_*` switch.
- Next H stage is **H-VIRT-IRQ** (`VGEIN`, VS-timer/guest interrupt files, AIA×H
  `h-virt`), then **H-KVM-BOOT**; **X-CMO** stays conditional.
