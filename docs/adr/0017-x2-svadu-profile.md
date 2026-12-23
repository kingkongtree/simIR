# 0017 — X2 oracle profile: Svadu and `menvcfg.ADUE`-gated hardware A/D updates

Date: 2026-12-23 (third concrete stage of [0014](0014-h-aia-x-t-phasing.md); pulled ahead of
AIA and H1 by an owner decision recorded below).
Status: accepted and implemented. Supersedes the ordering statement "X2 (Svadu) is after H1"
in [0014](0014-h-aia-x-t-phasing.md) (addendum appended there) and the frozen-profile A/D
note in [0004](0004-c4-privilege-mmu-pmp.md)/[0013](0013-real-tlb-translation-cache.md) for
the *new* profile only: under the frozen `rv64imafdc_zicsr_zifencei_zba_zbb_zbs` and X1
profiles nothing changes.

## Context
Svadu (`Svadu`, supervisor A/D hardware update) makes the hardware A/D update conditional on
`menvcfg.ADUE` and turns a missing A bit (or missing D on a store) into a page fault instead of
an automatic write-back. Today simIR behaves like `svadu=false` with `adue` effectively true:
leaf A/D are always set through `Bus::write_pte`, and `menvcfg` only implements `STCE` (X1).

[0014](0014-h-aia-x-t-phasing.md) originally placed X2 after H1 because the A/D write-back
argument (a PTE store must not bump the TLB epoch, ADR 0013 §3) has to be redone for hard /
extension A/D updates and for G-stage PTE pages. On 2026-12-23 the owner asked to pull X2
forward ahead of AIA/H1: the first-stage S-mode `menvcfg.ADUE` gate is independent of
`hgatp`, `HFENCE`, and two-stage translation, so implementing it now is a small vertical slice
that does not have to be redone. Only the H-specific parts stay with H1:
`henvcfg.ADUE`, two-stage A/D updates, G-stage PTE pages and their TLB invalidation.

The frozen `ORACLE_CPU`, `testkit`, `tests/guest`, `simctl/tests/linux_boot.rs` and the default
board profile must stay byte-identical (ADR 0014 §2), so X2 is another *new profile* with its
own CLI value and test files.

## Decision
1. **New profile, appended bit only.** `Extension::Svadu` = bit 14 is appended after X1's
   bits 12/13; existing profiles keep their exact `bits()` (`0x0eff` frozen, `0x3fff` X1) and
   `from_bits` now rejects bit >= 15. New constructor
   `Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu()` (bits `0x7fff`).
   CLI: `--profile c5|x1|x2` on `run`/`boot`/`debug gdb`/`timing`, default `c5`; it sets
   `board.default_profile` only, never `testkit::ORACLE_CPU`.
2. **`menvcfg.ADUE` (bit 61) is profile-gated.** `MENVCFG_ADUE = 1 << 61`; the `menvcfg` write
   mask is `0xf1 | STCE (Sstc) | ADUE (Svadu)`, i.e. `0x8000_0000_0000_00f1` under X1 and
   `0xa000_0000_0000_00f1` under X2. A reset `State` has `menvcfg = ADUE` when the profile
   contains `Svadu` and `0` otherwise (so frozen/X1 reset stays 0 and ADUE writes are ignored).
   `menvcfg` was already part of the `STATE_ABI` 2 state words, so no ABI bump: X2 checkpoints
   are `format_abi=1 state_abi=2` and the `profile` section binds c5/x1/x2 fail-closed.
3. **ADUE gates hardware A/D updates in `resolve_leaf`.** `adue = svadu ? menvcfg.ADUE : true`
   (QEMU: `adue = svadu ? menvcfg.ADUE : !svade`; simIR has no `svade`, so frozen/X1 profiles
   keep the effective `adue=true` they had before).
   - `ADUE=0` and leaf `A == 0`, or `ADUE=0` and store with `D == 0`: return
     `MmuError::PageFault` **without writing the PTE back**. Loads/fetches with `A=1` and
     stores with `A|D` proceed without touching the leaf.
   - `ADUE=1`: the existing update path sets `A` (load/fetch) or `A|D` (store) through
     `Bus::write_pte`; the watched-page epoch is not bumped, and the cached walker converges
     the cached leaf after write-back (ADR 0013 behaviour preserved).
   - The check runs before the `update_ad` / debugger read-only guard, matching QEMU where the
     ADUE check precedes `is_debug`; `debug_translate` therefore faults on `ADUE=0` with
     missing A/D and never writes A/D on a peek.
4. **DTB follows the profile.** `riscv,isa-extensions` appends `svadu` only when the board
   profile contains `Svadu`; frozen and X1 DTB bytes are unchanged.
5. **Evidence is a new guest pair plus UTs, no frozen test edits.**
   `tests/guest-x2/{x2_svadu.c,x2_checkpoint.c}` are built with the frozen march (numeric CSR
   `menvcfg = 0x30a`) and driven by `simctl/tests/x2_guest.rs` against QEMU 11.1.3 with
   `ORACLE_X2_CPU` (`ORACLE_X1_CPU` plus `svadu=true`) and `simctl run --profile x2`.
   `x2_svadu` checks `menvcfg` reset/WARL in M-mode, the S-mode ADUE=1/ADUE=0 load/store/fetch
   matrix (causes 13/15/12, tval, leaf A/D bits) and U-mode gating; `x2_checkpoint` checks the
   ADUE reset and toggling across a split/resume run (byte-identical final checkpoint, UART
   output `ABC`). Restoring an X2 checkpoint under c5 or x1 exits 2 (`cannot restore`). Rust
   UTs in `isa/metadata/profile.rs`, `hart/arch/{csr,state}.rs`, `hart/memory/mmu.rs`,
   `machine/load/boot.rs` and `simctl/frontend/cli.rs` pin the bitmask/mask/reset/translate/
   DTB/CLI rules and the frozen/X1 invariance.

## Cross-check against QEMU 11.1.3 (vendor source + runtime probe)
Source under `fvp/vendor-rem/upstream-qemu/qemu-11.1.3`:
- `target/riscv/tcg/cpu_helper.c:1125,1130` (`adue = svadu ? env->menvcfg.ADUE : !svade`),
  `:1421-1432` (missing A/D raises a page fault before any update and before `is_debug`);
  `target/riscv/tcg/csr.c` (`write_menvcfg`, `MENVCFG_ADUE` WARL, reset value in
  `target/riscv/tcg/cpu.c`: `svadu && !svade` sets ADUE at reset).
Runtime probe (`evidence/log/x2/qemu-x2-probe.log`, guest by numeric CSR):
- `svadu=true`: `reset=0x2000_0000_0000_0000`, write `~0` reads `0xa000_0000_0000_00f1`,
  write `0` reads `0`; `ADUE=1` load sets `A` (`0x40`), store sets `A|D` (`0xc0`); `ADUE=0`
  load with `A=0` faults cause `0xd` tval `0x4000_0000` with PTE untouched, store with
  `A=0` cause `0xf`, store with `A=1,D=0` cause `0xf`, load with `A=1` succeeds (no change),
  store with `A|D` succeeds, fetch with `A=0` cause `0xc` tval `0x4000_1000` (no write),
  fetch with `A=1` succeeds.
- `svadu=false`: `reset=0`, `ones=0x8000_0000_0000_00f1`, ADUE writes ignored; every case
  succeeds with A/D set, matching the frozen/X1 behaviour.

## Scope limits (stated in code and FEATURES)
- First-stage (S/U) translation only: no `henvcfg.ADUE`, no two-stage A/D or G-stage PTE
  pages (those arrive with H1 in ADR 0014).
- `svade` is not modelled (neither frozen nor new profiles set it); `Svvptc`/CMO are not
  included.
- The debugger read-only walk follows QEMU's check-before-`is_debug` order: under `ADUE=0`
  a virtual-memory peek of a page without A/D faults rather than writing the PTE.
- No `SIMIR_*` switch and no new IR event; no performance claim.

## Alternatives rejected
- **Enable Svadu in the frozen `ORACLE_CPU` and re-record gates.** Destroys the C4/C5
  evidence baseline and violates the frozen-oracle rule (ADR 0014 §2).
- **Keep X2 after H1 as originally phased.** The owner pulled it forward on 2026-12-23; the
  S-stage ADUE gate is independent of two-stage translation, and delaying it would have left
  `menvcfg.ADUE` and the A/D fault rules unexercised while H1 changes the TLB/watch logic.
- **Model `svade` too.** Not requested by any Linux/KVM consumer in scope; it would add a
  second A/D mode to the frozen-compatible path and extra gate surface.
- **Gate in the TLB hit path instead of `resolve_leaf`.** ADUE and the A/D bits are
  permission/update verdicts recomputed per translation; keeping them in `resolve_leaf` means
  hits and misses obey the same current `menvcfg` without a new TLB verdict cache.
- **Always fault under `ADUE=0`.** Contradicts the probe: A-set loads/fetches and A|D stores
  succeed without a write-back.
- **Skip the ADUE check on debugger walks.** QEMU checks before `is_debug`; skipping it would
  make `monitor`/`x` disagree with the guest's fault behaviour.

## Consequences
- `Extension::Svadu` occupies bit 14; X2 bits are `0x7fff`; ADR 0015's "bit 14 is the first
  unknown" is superseded by "bit 15 is the first unknown". Frozen `0x0eff` and X1 `0x3fff`
  are unchanged and their DTB/state/CLI behaviour is pinned by UTs.
- `STATE_ABI` stays 2; existing X1/c5 checkpoints stay valid, and X2 checkpoints fail closed
  under c5/x1 (profile section).
- H1 must add `henvcfg.ADUE` and the two-stage/G-stage A/D update and PTE-page epoch rules;
  the first-stage `resolve_leaf` ADUE gate is reused as-is.
- Evidence: `evidence/log/x2/qemu-x2-probe.log` (semantics),
  `src/rust/simctl/tests/x2_guest.rs` + `tests/guest-x2/` (QEMU `ORACLE_X2_CPU`
  differential: `x2_svadu`, `x2_checkpoint` with split/resume and fail-closed restore),
  Rust UTs above, and `scripts/check.sh` with the new counts recorded in STATUS/COVERAGE.
