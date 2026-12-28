# 0052 — Sdtrig/Sdext minimal debug subset and opt-in `debug` profile

Date: 2026-12-28. Status: accepted; closes ISA-10. Runtime record: appends two extension
bits (41 Sdtrig, 42 Sdext), one opt-in profile (`debug`), trigger/debug state, DTB
advertisement only for the new profile, and a profile-gated checkpoint section. Every
frozen profile bitmask, board/DTB identity, checkpoint byte range, and workload pin stays
unchanged. Builds on [ADR 0048](0048-unpriv-sv-breadth-and-u64-extension-bits.md),
[ADR 0050](0050-server-platform-v1-assessment-and-exclusion.md), and
[ADR 0051](0051-rva23s64-composition-audit-and-exclusion.md).

## Context

[PLAT-02](0050-server-platform-v1-assessment-and-exclusion.md) left SEE_010 (architectural
`dcsr.step` single-step), SEE_020 (at least four instruction plus four load/store triggers,
icount/interrupt/exception triggers, filters), and FIRM_020 (SBI v3.0 DBTR) as gaps.
ISA-10 was registered to pin the Debug specification manual revision and add a minimal
Sdtrig/Sdext subset behind an opt-in contract, keeping GDB RSP a debugger frontend and SBI
DBTR firmware a separate prerequisite.

The pinned specification is the RISC-V Debug Specification v1.0, ratified 2025-02-21
(docs.riscv.org/reference/debug/v1.0/), with the Sdtrig trigger register field layout
from `hwbp_registers.xml` and the Sdext `dcsr`/`dpc`/`dscratch0-1` fields from
`core_registers.xml`. QEMU 11.1.3 `target/riscv/tcg/debug.c` is the trigger oracle for
the shared mcontrol6 address-match subset.

## Decision

1. **Appended extensions and opt-in profile.** Bit 41 `Sdtrig` and bit 42 `Sdext` are
   appended to `Extension`; `--profile debug` composes `base` + Sdtrig + Sdext (bits
   0x600_0000_0eff). Frozen profiles keep their exact bitmasks, DTBs, checkpoints, and
   pins. The `debug` DTB advertises `sdtrig` and `sdext`; the frozen `virt` DTB does not.
2. **Sdtrig trigger module.** Eight triggers, each supporting mcontrol6 (type 6), icount
   (3), itrigger (4), and etrigger (5) through WARL `tdata1` (`tselect` 0..7 with
   out-of-range writes ignored; `tdata1/2/3`; `tinfo` read-only value 0x0100_0078 = version
   1 + type bits 3..6; writes to `tinfo` have no effect). Unsupported or zero types,
   and reserved fields legalize through WARL: dmode=0, action=0 (breakpoint exception
   only), chain=0, vu/vs=0, nmi=0, hit1/uncertain=0, match in {0 equal, 1 NAPOT},
   size 0..6, select address/data. Writing 0 disables a trigger with type 15.
   NAPOT supports ranges up to 4 KiB (`maskmax6=12`); writing all-ones low 12 bits to
   `tdata2` clears bit 11 so debuggers can discover maskmax6=12. mcontrol6 implements
   load/store/execute, privilege filters (u/s/m), `select=1` data compare, size compare,
   and `hit0` bit 22; icount implements 14-bit count, pending bit 8, hit bit 24, and
   write suppression; itrigger/etrigger implement hit bit 58 and the `tdata2` cause
   bitmask.
3. **Filters and staleness.** Context CSRs `mcontext` (0x7a8, 13 bits), `scontext` (0x5a8,
   32 bits), and `mscontext` (0x7aa alias) plus textra64 in `tdata3` implement
   `mhselect=4` (mhvalue vs mcontext), `sselect=1` (svalue vs scontext with 4-bit
   sbytemask), and legalize other selections to 0. Native-trigger reentrancy uses Debug
   Spec 5.1.4 option 1: action=0 triggers do not match or fire in M-mode while
   `mstatus.MIE=0`, and etrigger/itrigger do not fire for traps handled in M-mode.
   Triggers never fire in Debug Mode. `tcontrol` (mte/mpte option 2), NMI, and VS/VU
   filters are not implemented.
4. **Action and priority.** Only action=0 is supported: matching raises a breakpoint
   exception (cause 3) subject to normal `medeleg` delegation. Ordering: asynchronous
   interrupt, then pending icount before fetch, execute mcontrol6 after fetch parcels and
   before decode (so it precedes illegal instruction), load/store mcontrol6 before memory
   side effects (load data triggers after the bus read and before `rd` writeback), and
   etrigger/itrigger after a trap is entered and before the handler instruction. Multiple
   matching triggers set every hit bit and take one breakpoint exception. `mtval` is pc
   for execute, the access VA for load/store, and 0 for icount/itrigger/etrigger; `mepc`
   follows the Debug Spec table (matched pc/handler entry as applicable).
5. **Sdext debug-mode seam.** `dcsr` (0x7b0), `dpc` (0x7b1), and `dscratch0/1` (0x7b2/3)
   exist only with Sdext. `dcsr.debugver=4`, `ebreakm/s/u`, `step`, and `prv` are
   implemented; reserved prv=2 keeps the old legal value; all other fields are hardwired
   0. Core debug CSRs are accessible only in Debug Mode (normal M-mode CSR access raises
   an illegal instruction); the external Debug Module seam uses `Hart::debug_halt`,
   `Hart::debug_resume`, `Hart::in_debug_mode`, and `debug_csr_read/write` while halted.
   Debug Mode is a halt state (`StepOutcome::Halted`; the machine run loop stops). EBREAK
   with the matching `dcsr.ebreakX` enters Debug Mode with cause 1 and `dpc=pc+len`
   (priority over step). `dcsr.step` resumes at `dpc`/`prv` for one instruction or trap,
   then re-enters Debug Mode with cause 4 and `dpc` at the next pc or trap handler pc;
   trap CSRs update on the stepped trap. Debug Spec 1.0 removed DRET, and no Program
   Buffer, abstract commands, Debug Module, or external debug transport is implemented.
   GDB RSP remains a frontend; SBI DBTR firmware remains FIRM_020.
6. **Checkpointing and evidence.** With Sdtrig the checkpoint appends tselect, mcontext,
   scontext, and 8 x 3 trigger words (216 bytes); with Sdext it appends a debug_mode byte
   and dcsr/dpc/dscratch0/1 (33 bytes); the `debug` checkpoint is 1475 bytes and fails
   closed on invalid tselect/mcontext/scontext/trigger/dcsr/dpc/tag values. Unit tests
   cover CSR legality/WARL, match/filter/priority, icount, itrigger/etrigger, step,
   EBREAK priority, and checkpoint tamper; the hermetic guest covers execute/store/icount
   (`PASS`, traps=3) and base-profile rejection; the shared QEMU 11.1.3 guest covers
   mcontrol6 execute+store address matching (simIR PASS traps=2, QEMU exit 0).
7. **Recorded exclusions and oracle differences.** Excluded: action!=0, dmode=1 triggers,
   chain, tcontrol option 2, NMI, VS/VU and H filters (no H in `debug`), tmexttrigger,
   sselect=2 ASID, legacy mcontrol type 2, 128-bit/AMO load-side data triggers, NAPOT above
   4 KiB, fetch-fault precedence over execute triggers, full Debug Module/Program
   Buffer/transport, and SBI DBTR firmware. QEMU 11.1.3 advertises only types 2/6 (tinfo
   0x44, version 0), resets tdata1 to type 2, forces match/select/hit to zero, supports
   icount only with `-icount`, lacks itrigger/etrigger, and has no dcsr/dpc/Debug Mode;
   its `-cpu rv64,sdtrig=true,num-triggers=8` is used only for the shared mcontrol6
   execute/store address-match marker check. All other Sdtrig/Sdext rules are covered by
   Rust unit and hermetic guest evidence and recorded as QEMU oracle exclusions.

## Alternatives

- **Reuse the GDB RSP path as architectural debug:** rejected; GDB RSP is a host debugger
  frontend, while Sdext requires architectural `dcsr`/`dpc` and Debug Mode state.
- **Implement a full Debug Module/DTM/Program Buffer:** rejected for this slice; the issue
  asks for a minimal Sdtrig/Sdext subset behind an opt-in contract, and SBI DBTR firmware
  is a separate prerequisite.
- **Extend `base` or add the bits to an existing profile:** rejected; frozen profiles,
  DTB bytes, checkpoint identity, and workload pins stay unchanged, and triggers must be
  opt-in.
- **Wait for full QEMU parity before accepting icount/itrigger/etrigger/Sdext:** rejected;
  QEMU 11.1.3 does not implement those pieces, so the closure records the oracle
  exclusion while keeping the shared mcontrol6 marker parity.

## Consequences

- `debug` is an explicit opt-in profile with Sdtrig/Sdext; no default profile or frozen
  board changes. Users select `--profile debug`; GDB RSP and SBI DBTR remain separate.
- `docs/ISA.md` §4/§5/§7.3/§7.4, `docs/ISSUES.md`, `TODO.md`, `docs/dev/board-machine.md`,
  `docs/dev/cli-config-testing.md`, and the PLAT-02 assessment (SEE_010, SEE_020,
  FIRM_020, RVA_020) record the subset, the pinned manual revision, and the dispositions.
- Future work that needs Debug Mode entry from hardware triggers (action=1), chain,
  tcontrol, VS/VU/NMI filters, an external Debug Module, or SBI DBTR opens a new issue and
  ADR on top of the `debug` profile rather than changing frozen contracts.
