# ADR 0004 — C4 privilege, Sv39+Sv48, PMP and synchronous traps

**Status:** Accepted (C4 implementation, 2026-12-20; reviewed and pushed 194b1e1a)
**Supersedes:** none. Extends ADR 0003 and the frozen C4/C5 decisions recorded in the project plan.
**Superseded in part by:** [0013](0013-real-tlb-translation-cache.md) — decision 4's "no TLB"
and the `sfence.vma` ordering no-op. Everything else here (PTE format, A/D policy, PMP, trap
priority) stands; the wording below is kept as the historical C4 record.

## Context

The C4/C5 split (the project plan, 2026-12-20) set C4 = S/U, synchronous `medeleg`, Sv39+Sv48,
PMP, aq/rl and H hook types; C5 = async IRQ/timers/PLIC/ACLINT/`mideleg`, Sv57 and
boot/devices/Linux/SMP. That decision fixed the *scope*; this ADR records the implementation
contract and the QEMU-oracle behaviour observed while building the `tests/guest/priv/`
differential harness, so C4 exits are reviewable and C5-BOOT does not reopen settled choices.

Frozen oracle: `testkit::ORACLE_CPU` (H off, Sstc/Svadu/Zicbom/Zicboz/Zicntr/Zihpm/Zicbop/
Zihint*/Zawrs/Zfa/Zbc/Svvptc/Sdtrig off; A/F/D/C/Zba/Zbb/Zbs/Zicsr/Zifencei on; PMP 16 entries
/ 2-bit granularity / 54 address bits / priv v1.12). QEMU 11.1.3 is the reference.

## Decisions

1. **Privilege model is U/S/M, reset MPP=U.** `mstatus` reset is `0x0000000a00000000`
   (SXL=UXL=2, MPP=U); `misa` advertises S/U and MXL=2. `MPP` is WARL {U,S,M}; writing 2
   keeps the previous value. `SXL`/`UXL` legalize to 2 when written non-zero; `SD` is
   derived from FS (and is included in `mstatus`/`sstatus` reads). `sstatus` is the
   S-view mask (SIE/SPIE/SPP/FS/SUM/MXR/UXL/SD); `SIE`/`SIP` exist in the CSR matrix but
   read zero and ignore writes while `mideleg` is absent (C5-BOOT). `medeleg` stores the
   QEMU-observed mask `0xf4b7ff` (includes storage-only H/VS/SW-check bits; C4 can only
   generate synchronous contained causes). `mideleg` is not implemented in C4.
2. **Counters follow the frozen oracle.** `zicntr=false`: unprivileged `cycle`/`time`/
   `instret` are illegal (cause 2, tval = CSR instruction); `mcycle`/`minstret` remain;
   `mcounteren`/`scounteren` are 3-bit masks (0x7). `mcountinhibit` behaviour is
   unchanged from C3.
3. **Trap entry and return.** Synchronous traps only. Delegation applies when the trapping
   mode is U or S and `medeleg[cause]` is set; M never delegates. The target is the direct
   base of `mtvec`/`stvec` (C4 has no interrupts; the vectored mode is C5-BOOT). Trap entry
   sets `mepc`/`sepc`, `mcause`/`scause`, `mtval`/`stval`, MPP/SPP, MPIE/SPIE,
   MIE/SIE=0 and enters M/S. `ebreak` tval = pc; `ecall` is cause 8 (U) / 9 (S) / 11 (M)
   with tval 0; illegal instructions carry the raw encoding as tval. `mret` is legal only
   in M, `sret` legal in M and S (TSR blocks it in S). WFI is modeled as a NOP; legality
   matches QEMU (U illegal; S+TW illegal), but legal M/S WFI is not QEMU-diffed because
   QEMU halts the vCPU (C5-BOOT adds interrupt wakeup). `mret` clears MPRV when the target
   is not M; `sret` clears MPRV. Trap entry sets MPP to the source mode, so a handler
   entered from M with MPRV=1 runs data accesses as effective M (MPP=M); the guest harness
   still clears MPRV at handler entry as normal software does, and tests re-enable it per
   access.
4. **Translation is Sv39+Sv48, no TLB, no Sv57.** `satp` is WARL: modes 0 (Bare), 8 (Sv39),
   9 (Sv48) are accepted; mode 10 (Sv57) and reserved modes are ignored and keep the old
   value (C5-BOOT adds Sv57 and the QEMU oracle accepts 10). PPN is 44 bits, ASID 16 bits.
   M-mode data/fetch bypass translation (unless MPRV redirects data); Bare bypasses
   translation for S/U. Canonical-VA checks, reserved PTE bits 63..54, invalid PTEs,
   W-without-R leaves (R|W|X is legal; C5-BOOT erratum), non-leaf A/D/U bits and misaligned superpages raise page
   faults. Walk PTE reads are S-mode physical accesses subject to PMP; PMP/PMA failures on
   PTE reads, A/D writes or final accesses become access faults; invalid PTEs and permission
   failures become page faults. tval is the original VA. Hardware A/D updates (QEMU
   `svadu=false` and no `svade` => ADUE=1) set A on any access and D on stores, writing the
   PTE back with a PMP S-store check; a non-RAM/read-only PTE write is a page fault. Because
   there is no TLB, `sfence.vma` is a legal ordering no-op; guests that rewrite PTEs issue
   `sfence.vma` to match QEMU's cached TLB.
5. **SUM/MXR/MPRV are evaluated from effective privilege.** SUM allows S loads/stores (never
   fetch) of U pages; MXR allows loads from X pages; MPRV redirects M-mode data accesses to
   MPP's translation and PMP/SUM/MXR checks while fetch stays M-mode. QEMU 11.1.3 matches
   these rules when PTEs are rewritten with `sfence.vma`: an earlier probe without the flush
   reused stale TLB entries and misleadingly suggested a QEMU SUM/MXR divergence; the
   corrected probe and guest cases (MPRV SUM=0/1, MXR=0/1, effective-U U=0/U=1 faults, plus
   S-mode SUM/MXR) pass on both QEMU and simIR. `hart::mmu` unit tests cover the same
   corners without QEMU.
6. **PMP is enforced, not merely stored.** 16 entries, 4-byte granularity (the frozen
   profile's "2 bits"), 54-bit pmpaddr, TOR/NA4/NAPOT, first matching entry wins, partial
   overlap denies, locked rules apply to M and make cfg/addr read-only (TOR-next lock
   protects the previous address), unlocked rules are bypassed by M, S/U default-deny when
   no rule matches, and PMP applies to page-table walks and implicit PTEs/S-mode physical
   accesses. GEOMETRY and lock semantics are UTs + guest checks.
7. **aq/rl and fences.** Decode/encode preserve raw aq/rl bits; `Instruction::atomic_ordering`
   exposes them and `ir::Effects.atomic_ordering` carries them. C4 executes atomics in
   order on one hart; there is no multi-hart or memory-model claim. `fence`/`fence.i`/
   `sfence.vma` are legal in M/S, `sfence.vma` is illegal in U and under TVM; guest tests
   execute fence, fence.i, sfence.vma and aq/rl AMO and check single-hart results. Multi-hart
   ordering is C5-SMP.
8. **H hooks are types only.** `hart::hooks` defines TranslationContext/Stage, HfenceKind
   and VirtualInterruptKind; no H CSR, mode, two-stage walk or virtual interrupt is
   implemented. `mmu::translate` fails closed if a non-first-stage context is ever passed.
9. **IR/events/timing compatibility.** `Op::Sret` is a terminator with
   `Control::Return`; `Op::SfenceVma` is sequential (`Control::None`) and both are
   non-rd/non-memory. `CommitEvent.effects` carries atomic ordering; data AccessEvents carry
   the effective privilege in `domain`, the effective (virtual) address in `addr` and
   translated physical attributes in `attrs`; TrapEvents record architectural
   cause/tval/epc and target next_pc. The timing model is unchanged: C2 rows stay
   bit-identical, and C4 adds Sret/Sfence CFG/timing compatibility tests plus guest parity.
   C3/C5-BOARD guests and C2 timing rows remain green.
10. **Guest harness is part of the contract.** `tests/guest/priv/` tests are M-mode
    programs that program PMP, build identity Sv39/Sv48 maps in static BSS, install a
    full-register-save M/S trap harness and enter S/U. `priv_link.ld` page-separates R|X
    code from R|W data; `priv.h` builds 4 KiB leaves and PMP rules;
    tests arm resume labels for expected traps so the harness can restore all GPRs. An
    unarmed M-handler trap from S/U restores the S/U frame and returns to the source mode at
    the skip PC (`unarmed_skip.c`); delegated U->S traps still require an armed S resume or
    an S stack/sscratch swap and are not used in C4 tests. The harness clears MPRV at M-trap
    entry (trap entry itself sets MPP=M, so handler data accesses are effective-M), and
    tests issue `sfence.vma` after PTE rewrites to match QEMU's cached translations.

## Observed oracle quirks (documented, not silently matched)

- `misa` B-bit: QEMU reports no B bit with `zba/zbb/zbs=true`; simIR advertises B (C3
  fix; already documented in C3). Parity does not compare the B bit.
- `medeleg` storage includes H/VS/SW-check bits in QEMU (`0xf4b7ff`); C4 matches the
  storage mask but generates only C4 causes.
- QEMU accepts `satp` mode 10 (Sv57); C4 rejects it by boundary. Do not compare mode 10 in
  C4 guest parity; C5-BOOT adds Sv57 and the Linux profile asserts Sv39/48/57 availability.
- QEMU's `mret` to S/U with zero active PMP rules raises an instruction access fault at the
  mret boundary; C4 lets the subsequent S/U fetch fail PMP instead. The harness always
  programs PMP before entering S/U, so parity does not depend on this quirk.
- QEMU caches translations in a TLB; a PTE rewrite without `sfence.vma` can reuse the
  old permission. The C4 guest harness issues `sfence.vma` after PTE rewrites; the
  earlier MPRV/SUM-MXR "divergence" probe was invalid for this reason (corrected probe:
  QEMU and simIR agree; see decision 5).
- QEMU's `ebreak` tval is the pc; `sret` is legal in M; legal M/S WFI halts the QEMU vCPU
  (C4 models it as a NOP and guest-diffs only the illegal U/S+TW cases); `cycle/time/
  instret` are illegal under `zicntr=false`; `stvec`/`mtvec` reserved modes keep the old
  value. C4 matches the guest-observable rules; legal WFI wakeup is C5-BOOT.
- `misa` writes: QEMU can mutate `misa`; C4 keeps it WARL/fixed (writes ignored) and does
  not guest-diff `misa` writes. Sv39/Sv48/Sv57 availability is fixed by the frozen profile.
- PMP empty TOR: C4 treats an empty TOR range (`prev >= cur`) as no match per the spec;
  QEMU decodes `sa=ea=0` for that edge (observable only at PA 0). C4 does not use empty
  TOR ranges in guest parity.
- M-mode data accesses to ordinary misaligned addresses are allowed byte-wise; LR/SC/AMO
  alignment checks happen before translation so misaligned atomics at unmapped VAs report
  causes 4/6, not page faults (tested in `trap_matrix.c`).

## Consequences

- C4 delivers the privilege/MMU/PMP foundation with 158 Rust UTs and 28 guest binaries
  (27 pass + 1 expected negative; 10 priv guests) differentially matched against QEMU, plus the frozen
  Linux QEMU gates (unchanged, ignored/cached) and KB ingest/eval.
- C5-BOOT starts from a working S/U + Sv39/Sv48 + PMP + synchronous delegation base: it adds
  Sv57, async interrupts/timers/PLIC/ACLINT/mideleg, boot/ABI/DTB/SBI, UART/RTC, and the UP
  Linux gate. C5-SMP builds on C4 aq/rl; C5-PLATFORM/checkpoint follows.
- H-track starts after C4 and must add virtual IRQ/AIA on top of C5-BOOT IRQ abstractions.
