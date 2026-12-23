# 0015 — X1 oracle profile: Sstc + Zicntr + Zihpm on a new profile

Date: 2026-12-23 (first stage of [0014](0014-h-aia-x-t-phasing.md)).
Status: accepted and implemented. Supersedes the frozen-profile statements "Zicntr is a
partial M-mode slice" (C1/C3 profile notes) and "STATE_ABI remains 1" in
[0011](0011-checkpoint-container.md)/[0013](0013-real-tlb-translation-cache.md) for the *new*
profile only: under the frozen `rv64imafdc_zicsr_zifencei_zba_zbb_zbs` profile nothing changes.

## Context
Under the frozen profile `rdtime`/`rdcycle`/`rdinstret` behave like the C1 slice: only M-mode
has `cycle`/`time`/`instret` (`0xc00..0xc02`), and S/U reads trap. Linux/OpenSBI therefore
emulate `time` for S-mode (I-051), which makes every S/U timer path an M-mode trap and makes
honest S-mode Linux timing impossible. Adding Sstc (`stimecmp`, `menvcfg.STCE`, delegated
STIP) and Zicntr/Zihpm (`mcounteren`/`scounteren` gating, `mhpmcounter3..18` /
`mhpmevent3..31`) also changes `State`, the checkpoint payload and the DTB.

The frozen `ORACLE_CPU`, `testkit`, `tests/guest`, `simctl/tests/linux_boot.rs` and the
default board profile must stay byte-identical: they are the C4/C5 evidence baseline. So X1
is a *new profile*, a new CLI selection and a new set of test files.

## Decision
1. **New profile, appended bits only.** `Extension::Sstc` = bit 12 and `Extension::Zihpm` =
   bit 13 are appended after the existing 12 bits; `Zicntr` reuses reserved bit 8. Existing
   profiles keep their exact `bits()` (`0x0eff` for C3/C5); `from_bits` rejects bit >= 14.
   New constructor
   `Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm()` (bits `0x3fff`).
   CLI: typed `--profile c5|x1` on `run`/`boot`/`debug gdb`/`timing`, default `c5`; it sets
   `board.default_profile` only, never `testkit::ORACLE_CPU`.
2. **CSR existence is profile dependent; the frozen view is unchanged.** `isa::csr::lookup`
   stays the frozen table (the "zicntr off means unprivileged counters absent" unit test
   still holds). New `lookup_profile(addr, profile)` consults the frozen table first and then,
   gated on the profile, adds: `cycle`/`time`/`instret` (`0xc00..0xc02`, Zicntr),
   `hpmcounter3..18` (`0xc03..0xc12`, RO from User) and `mhpmcounter3..18` (`0xb03..0xb12`,
   M) and `mhpmevent3..31` (`0x323..0x33f`, M) (Zihpm), and `stimecmp` (`0x14d`, S, Sstc).
   A CSR that is not returned = illegal instruction (`CsrError::Illegal`), matching QEMU's
   per-CSR `predicate`. All `Hart` CSR paths (`csr_read/csr_write/debug_csr_read/
   debug_csr_write`) resolve through `lookup_profile`.
3. **`State` carries the profile and two new time words.** `profile: Profile` is injected at
   construction/decode and is **not** serialized (derived, like `misa`/`epc_mask`); the
   checkpoint `profile` section and `board.default_profile` must agree with it, otherwise
   restore fails closed. New serialized values: `stimecmp`, `time`, plus the Zihpm storage
   arrays `mhpmcounter[16]` (3..18) and `mhpmevent[29]` (3..31).
4. **`STATE_ABI` 1 -> 2.** The state payload is now 25 architectural u64 words (ABI 1's 23
   plus `stimecmp`/`time`), then the 16 + 29 PMU storage words. Existing ABI-1 checkpoints are
   rejected fail-closed by the version check. `encode_board` already carried the board
   profile, so no container layout change beyond the ABI bump.
5. **Time is sampled from the bus, not modelled in the CSR.** `Bus::time()` gains a default
   `0`; `machine::Memory` returns the ACLINT `mtime()`. `Hart::step_inner` samples
   `self.state.time = bus.time()` at the step boundary *before* `sync_irq_lines`, so
   `sstc` compare and STIP derivation see the same time a guest read would; `Machine`/
   `SmpMachine` already `tick()` the memory before each step, so debugger `time` reads see
   the last sampled value. The authoritative clock remains ACLINT `mtime`; a checkpoint
   restores `time` and `stimecmp` together, and the next step re-samples.
6. **Counter and PMU semantics.**
   - Zicntr: `cycle`/`instret` are RO views of `self.cycle`/`self.instret`; `time` is a RO
     view of `self.time`. `mcounteren`/`scounteren` write masks become `0x7ffff` (bits 0..18)
     under X1 and stay `0x7` frozen; `mcountinhibit` write mask becomes `0x7fffd` under X1
     and stays `0b101` frozen; `tick()` still only gates `cycle`/`instret` by bit 0/2.
   - Counter access predicate (QEMU `ctr`): M always allowed; `priv < M` needs the matching
     `mcounteren` bit; `priv == U` additionally needs the matching `scounteren` bit; failure
     is `CsrError::Illegal`. Debugger reads/writes bypass the counter predicate but keep
     RO/WARL.
   - Zihpm: `mhpmevent3..31` are 64-bit storage with a WARL mask; `mhpmcounter3..18` are
     storage (writable, read back via the RO `hpmcounter3..18` views); `19..31` do not exist
     (illegal), matching the probe. **No host event sampling is modelled**: counters do not
     increment in `tick()`; they hold whatever software wrote (see "Scope limits").
   - Sstc: `menvcfg` write mask is `0xf1 | (1 << 63)` under X1 (`STCE` at bit 63), `0xf1`
     frozen. `stimecmp` is 64-bit storage, reset 0. Access (QEMU `sstc`): M direct; S needs
     `mcounteren.TM` (bit 1) **and** `menvcfg.STCE`; U/less is illegal; debugger allowed.
7. **STIP is derived, never stored.** `mip_value()` ORs bit 5 (STIP) when
   `profile.contains(Sstc) && menvcfg.STCE && time >= stimecmp`. `write_mip()` masks out
   bit 5 when `sstc && mode == M && STCE == 1` (QEMU `write_mip`). A STCE transition
   0->1 or 1->0 clears any stale software STIP in `mip_sw` (QEMU's `stce_changed` re-program
   behaviour). `pending_interrupt` priority, delegation (`mideleg` bit 5) and the S-timer
   exception path in `enter_interrupt` are unchanged.
8. **DTB follows the profile.** `machine::load::dtb` appends `sstc`, `zicntr`, `zihpm` to
   `riscv,isa-extensions` when the board profile contains them; the frozen DTB output is
   byte-identical (unit tests plus the Linux gate digests guard this).
9. **`mhpmevent3..31` vs `mhpmcounter3..18` asymmetry is deliberate.** It was read off the
   probe: QEMU registers all 29 `mhpmevent` CSRs and writable `mhpmcounter`s only for the 16
   implemented PMU counters (`pmu_mask = MAKE_64BIT_MASK(3, 16)`).

## Cross-check against QEMU 11.1.3 (vendor source + runtime probe)
Source under `fvp/vendor-rem/upstream-qemu/qemu-11.1.3`:
- `ctr` predicate `target/riscv/tcg/csr.c:112-163`; `mctr` `:226-245`; `sstc` `:586-645`;
  `read/write_stimecmp` `:1745-1802`; `write_menvcfg` `:3267-3307` (`MENVCFG_STCE = 1<<63`,
  `cpu_bits.h:868`); `write_mcounteren` `:3174`; `write_scounteren` `:4285`;
  `write_mcountinhibit` `:3080-3120`; `write_mip` `:3830-3870` (STCE=1 makes STIP
  unwritable); `cpu.c:1445` `pmu_mask = MAKE_64BIT_MASK(3, 16)`; `tcg-cpu.c:774-777` zeroes
  the mask when `!ext_zihpm`; `pmu.c:490` `pmu_avail_ctrs = pmu_mask`; timer semantics in
  `time_helper.c` (`timecmp <= time` raises STIP immediately, `stce_changed` re-evaluates).
Runtime probe (`evidence/log/x1/qemu-x1-probe.log`, `qemu-x1-probe2.log`, guest accesses by
numeric CSR because the frozen toolchain march has no X1 extension names):
- `mcounteren.ones = 0x7ffff`, `scounteren.ones = 0x7ffff`, `mcountinhibit.ones = 0x7fffd`,
  `menvcfg.ones = 0x8000_0000_0000_00f1`.
- `mhpmevent3.ones = mhpmevent18.ones = mhpmevent19.ones = mhpmevent31.ones =
  0xf3ff_ffff_ffff_ffff` (so all 29 exist and share the WARL mask); `mhpmevent31.write =
  0x1234` accepted; `mhpmevent19` raised 0 traps.
- `mhpmcounter3` write/read round-trips, `mhpmcounter19`/`hpmcounter19` trap illegal
  (`cause = 2`, `tval` = the faulting CSR instruction) — hence the 16-counter storage.
- `mip` under `STCE=1` reflects `time >= stimecmp` (`mip.stce.small = 0x20`) and ignores
  software writes of STIP; with `STCE=0` software STIP is writable, and enabling `STCE`
  clears the stale software STIP (`mip.stce_enable_clears_stale`).
- `cycle`/`instret` writes trap illegal; `cycle`/`instret` freeze with `mcountinhibit` and
  resume on release; `time` advances monotonically with ACLINT `mtime`.

## Scope limits (stated in code and FEATURES)
- PMU events are **storage only**: no host clock/event sampling, counters never increment on
  their own. `mhpmevent` is kept as the WARL-masked value software wrote. Differential
  guests use unmapped event indices so QEMU also returns stored values.
- `time` is the ACLINT 10 MHz `mtime` sampled once per step; a guest spinning on `time` sees
  step-granular changes, identical on both engines only for the gate instruction mixes.
- No new interrupt or CSRs beyond X1 (no AIA, no H, no Svadu/CMO).

## Alternatives rejected
- **Edit the frozen `ORACLE_CPU` profile and re-record every gate.** Destroys the C4/C5
  evidence baseline; `linux_boot.rs` and `testkit/lib.rs` would change.
- **Add the new CSRs unconditionally to `isa::csr::CSRS`.** Would make the frozen profile
  advertise Sstc/Zihpm CSRs and change the frozen legality tests.
- **`HashMap` / event-queue modelling for PMU counters.** Non-deterministic or event-order
  coupled; no guest in scope needs sampled events.
- **Give `State::csr_read` a bus parameter** to read `mtime` directly. Would touch every call
  site and make debugger reads non-deterministic; sampling at the step boundary is simpler and
  is what the checkpoint serialises anyway.
- **Variable-length checkpoint tail instead of bumping `STATE_ABI`.** Implicit versioning by
  length fails silently on truncation; an explicit ABI 2 makes old/new checkpoints fail closed
  in both directions.
- **A separate `time` CSR store that ticks on reads.** Diverges from ACLINT `mtime`; the ACLINT
  timer is the single source of truth on the board.

## Consequences
- `STATE_ABI = 2`; ABI-1 checkpoints no longer restore (documented; they are gitignored
  evidence, not assets). Checkpoint tests and fixtures were updated; `ckpt read` prints
  `state_abi=2`.
- Frozen-profile behaviour is unchanged: all new branches are gated on
  `profile.contains(Sstc|Zicntr|Zihpm)`; X1 unit tests assert the frozen masks, absence of
  the new CSRs and the byte-identical frozen DTB.
- Evidence: `evidence/log/x1/qemu-x1-probe{,2}.log` (masks/semantics),
  `src/rust/simctl/tests/x1_guest.rs` + `tests/guest-x1/` (QEMU `ORACLE_X1_CPU` differential,
  including checkpoint split/resume with the x1 profile and fail-closed restore under c5),
  `src/rust/simctl/tests/x1_linux_boot.rs` (ignored QEMU+simIR minimal-init gate with the
  X1 DTB; logs in `evidence/log/x1/`).
- The frozen `rdtime` trapping behaviour, and I-051's workaround text, apply to the frozen
  profile only; X1 closes I-051 for the X1 profile.
