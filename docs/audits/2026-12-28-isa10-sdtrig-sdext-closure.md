# ISA-10 Sdtrig/Sdext minimal debug subset closure (2026-12-28)

Scope: closes `ISA-10` from the [PLAT-02 assessment](2026-12-28-plat02-server-platform-assessment.md)
under [ADR 0052](../adr/0052-sdtrig-sdext-debug-profile.md). Result: the opt-in `debug`
profile adds the minimal Sdtrig/Sdext subset behind a Debug Module seam; GDB RSP stays a
debugger frontend and SBI DBTR firmware remains a separate prerequisite. Basis: RISC-V
Debug Specification v1.0, ratified 2025-02-21
(docs.riscv.org/reference/debug/v1.0/), Sdtrig trigger field layout from
`hwbp_registers.xml`, Sdext `dcsr`/`dpc`/`dscratch` fields from `core_registers.xml`, and
QEMU 11.1.3 `target/riscv/tcg/debug.c` as the shared-trigger oracle.

## D1 — Pinned manual and subset contract

- Manual pin: Debug Specification v1.0, ratified 2025-02-21; trigger fields verified
  against the specification register XML (Table: mcontrol6 load/store/execute/u/s/m/
  match/chain/action/size/select/hit0/hit1; icount count/pending/hit/u/s/m/action;
  itrigger/etrigger hit/u/s/m/vu/vs/nmi/action). The older 2023 commit version (version
  0 in tinfo, different 128-bit size codes) is not targeted; `tinfo.version` reads 1.
- Appended bits: 41 `Sdtrig`, 42 `Sdext`; profile `debug` = `base` + Sdtrig + Sdext
  (0x600_0000_0eff). Frozen profiles, boards, DTB bytes, checkpoints, and workload pins
  are unchanged (profile/DTB/state negative tests).
- Opt-in seam: Debug Mode is a halt state driven by `Hart::debug_halt`,
  `Hart::debug_resume`, `Hart::in_debug_mode`, and `debug_csr_read/write` while halted;
  no external Debug Module, transport, or Program Buffer is claimed.

## D2 — Trigger CSRs, match, filters, and priority

- CSRs: `tselect` (0x7a0), `tdata1/2/3` (0x7a1..0x7a3), `tinfo` (0x7a4), `mcontext`
  (0x7a8), `scontext` (0x5a8), `mscontext` (0x7aa alias); `tcontrol` (0x7a5) is absent
  and raises illegal instruction. Eight triggers exist; `tselect` ignores 8+; `tinfo` is
  0x0100_0078 (version 1, types 3/4/5/6), writes ignored. Trigger CSRs are M-mode only
  in the normal CSR path; context CSRs are M/S (U illegal); core debug CSRs are Debug
  Mode only.
- WARL/reserved encodings: writing 0 or unsupported/reserved types (1/2/7/8..14) yields
  disabled type 15; dmode, action!=0, chain, vu/vs, nmi, hit1, uncertain/uncertainen, and
  reserved bits read back 0; match legalizes to {0 equal, 1 NAPOT}, size 0..6, select 0/1;
  tdata3 textra legalizes mhselect to {0,4}, sselect to {0,1}, masks mhvalue 13 bits and
  svalue 32 bits; `tdata2` NAPOT waiver clears bit 11 when low 12 bits are all ones
  (maskmax6=12 discovery).
- mcontrol6: execute/load/store, privilege u/s/m filters, size compare, address equal
  (match=0) and NAPOT <=4 KiB (match=1), `select=1` data compare for execute/load/store,
  `hit0` bit 22. Data triggers trap before register writeback (`rd` unchanged) and store
  triggers trap before the bus write (memory unchanged).
- icount: 14-bit count, pending bit 8, hit bit 24, u/s/m filters, post-instruction/trap
  decrement, pending fires before the next enabled instruction with tval=0, and a guest
  tdata1 write suppresses that step's decrement.
- itrigger/etrigger: hit bit 58, source-mode u/s/m filters, `tdata2` cause bitmask,
  fire after the trap is entered and before the handler instruction with tval=0 and
  epc=handler entry; suppressed when the trap is handled in M-mode.
- Filters/staleness/priority: context filters via mcontext/scontext + sbytemask; native
  staleness option 1 (M-mode action=0 matches require `mstatus.MIE=1`, Debug Mode never
  matches); async interrupt -> pending icount -> execute trigger after fetch before decode
  (preempts illegal instruction) -> load/store before side effects -> post-trap
  itrigger/etrigger; multiple matches set all hit bits and take one breakpoint exception
  (cause 3), honoring `medeleg`.
- Evidence: 8 new `hart` unit tests (CSR legality/WARL, execute priority/MIE gate,
  load/store/data/size/context, NAPOT/maskmax, icount, itrigger/etrigger, Sdext step,
  checkpoint round-trip/tamper; 166 `hart` lib tests total pass).

## D3 — Step and exception execution

- Sdext CSRs: `dcsr`/`dpc`/`dscratch0/1`; `dcsr` fields debugver=4, ebreakm/s/u, step,
  prv (reserved 2 keeps old); v/mprven/stopcount/stoptime/stepie/nmip hardwired 0;
  read-only cause updated on Debug Mode entry; `dpc` aligned to IALIGN (16-bit with C).
- Entry/exit: EBREAK with the matching `dcsr.ebreakX` enters Debug Mode with cause 1,
  `dpc=pc+len`, and priority over step; `dcsr.step` resumes at `dpc`/`prv` for one
  instruction or trap and re-enters Debug Mode with cause 4, `dpc` at the next pc or trap
  handler pc, updating trap CSRs on a stepped trap; Debug Mode halts execution
  (`StepOutcome::Halted`, machine run loop stops); resume to lower privilege clears MPRV
  and v.
- Evidence: Sdext unit tests cover debug CSR legality, halt/resume, step retire/trap,
  EBREAK priority, dscratch, and Debug Mode halt; no QEMU Sdext oracle exists (recorded
  exclusion below).

## D4 — Guest, negative, QEMU 11.1.3, and dispositions

- Hermetic guest (`src/rust/simctl/tests/isa10_debug.rs`): full guest installs an M trap
  handler and runs mcontrol6 execute, mcontrol6 store with memory-unchanged check, and
  icount count=1 on `--profile debug`: `PASS`, traps=3, 256-step cap; the same ELF on
  `--profile base` traps on trigger CSRs. `--print-config` reports `profile=debug`.
- QEMU 11.1.3 marker parity: shared guest (mcontrol6 execute + store address equality,
  no simIR-only hit bits and no icount) passes on simIR with `PASS`/traps=2 and exits 0
  with FINISHER_PASS on QEMU 11.1.3 `-machine virt -cpu
  rv64,...,sdtrig=true,num-triggers=8 -bios none -kernel`. The test sits in the default
  gate and skips cleanly when `SIM_QEMU`/the staged binary is absent.
- Recorded QEMU exclusion: QEMU 11.1.3 has only types 2/6 in tinfo (0x44/version 0),
  resets tdata1 to type 2, forces match/select/hit to zero, ignores writes of 0 to tdata1,
  supports icount only with `-icount`, lacks itrigger/etrigger and `dcsr`/`dpc`/Debug
  Mode, and does not expose a `sdext` CPU property. Parity is limited to shared
  mcontrol6 address matching; icount/itrigger/etrigger, filters, step, and Sdext use Rust
  and hermetic guest evidence.
- DTB/checkpoint evidence: `machine` DTB test proves `sdtrig`/`sdext` appear only for the
  `debug` profile (frozen DTB unchanged); `hart` checkpoint test proves the debug profile
  appends 216+33 bytes (1475 total), base stays 1226 bytes, and invalid
  tselect/trigger/dcsr/tag bytes fail closed.
- Dispositions: PLAT-02 SEE_010 and SEE_020 moved to Covered (opt-in `debug` profile,
  Debug Module seam and subset caveats); FIRM_020 stays Gap with the note that the hart
  Sdtrig/Sdext subset exists but OpenSBI v1.9 has no SBI v3.0 DBTR firmware service;
  RVA_020 notes Sdtrig/Sdext now opt-in covered while Zkr/Ssccfg/Ssstrict remain gaps.
- Recorded exclusions: action!=0, dmode=1, chain, tcontrol option 2, NMI, VS/VU/H filters
  (debug profile has no H), tmexttrigger, sselect=2 ASID, legacy type 2, 128-bit/AMO
  load-side data triggers, NAPOT >4 KiB, fetch-fault precedence over execute triggers,
  external Debug Module/DTB/Program Buffer/transport, GDB RSP as Debug spec, and SBI DBTR
  firmware.

## Validation and limits

- Ran `scripts/check-docs.sh` (54 files OK), `scripts/check.sh` (fmt, clippy -D warnings,
  docs gate/self-test, Python gates, cargo tests, KB eval 150/150), and the ISA-10 tests:
  `hart` 166 lib tests pass, `machine` DTB test passes, `simctl` `isa10_debug` 2 pass.
- No default profile, frozen board, DTB byte, checkpoint identity, workload, or coverage
  row changed; only new bits 41..42, the opt-in `debug` profile, trigger/debug state,
  debug-gated DTB/checkpoint sections, and tests were added.
- This closure is a minimal subset, not a full Debug Module or Debug spec compliance
  claim; external debug, action!=0, tcontrol/chain/NMI/VS/VU filters, and SBI DBTR remain
  future issues. The pinned manual and subset rules apply to future extensions; see
  ADR 0052 for the complete exclusion list.
