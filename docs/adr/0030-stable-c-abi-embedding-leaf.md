# 0030 — Stable C ABI embedding leaf (version 1 proposal)

Date: 2026-12-26. Status: accepted and implemented as an isolated leaf (PERF-05 A3). No
third-party crate; unsafe is confined to the leaf's `abi` module.

## Context
- External callers need a small versioned embedding surface for machine and checkpoint
  operations without exposing Rust layouts, allocators, or internal `machine` types.
- The workspace keeps core crates `#![forbid(unsafe_code)]`; any C ABI must be a separate
  leaf behind an explicit ADR and must fail closed on null/invalid inputs.

## Decision
1. **Leaf crate `ffi`** (`src/rust/ffi`) depends only on `machine`; `#![deny(unsafe_code)]`
   with `#[allow(unsafe_code)]` only on `abi.rs`. `crate-type = ["rlib", "staticlib"]`.
2. **Opaque handles and fixed ABI types** in `include/simir_ffi.h`:
   - `simir_abi_version() -> uint32_t` (currently `1`).
   - `simir_machine_new(board_name, board_name_len, elf, elf_len, harts, out)` with board
     presets `virt`, `virt-1g`, `virt-full`; fail-closed board/load/null errors.
   - `simir_machine_free(machine)` (null-safe).
   - `simir_machine_run(machine, max_steps, out_result)` with `SimirRunResult { exit_code,
     steps, traps }` (`exit_code = -1` means no test-exit).
   - `simir_machine_checkpoint_save(machine, buffer, capacity, out_len)` (size probe
     returns `SIMIR_ERR_BUFFER` plus required length) and
     `simir_machine_checkpoint_restore(machine, data, len)`.
   No internal layout crosses the boundary; callers never see `Machine`, `BoardSpec`,
   checkpoint sections, or Rust collections.
3. **Panic and input containment:** every pointer entry point validates null/lengths,
   catches panics with `catch_unwind`, maps errors to stable negative status codes, and
   documents its `# Safety` contract. L3 fast-tier checkpoint rejection propagates as
   `SIMIR_ERR_CHECKPOINT`.
4. **Conformance evidence:** `src/rust/ffi/tests/abi.rs` covers version, machine creation,
   run result, checkpoint size/save/restore, corrupted checkpoint rejection and null/invalid
   inputs; `src/rust/ffi/tests/fixture.c` is an external C caller compiled against the
   header and linked to the staticlib by `scripts/check-ffi.sh` (skips when clang is absent).

## Alternatives rejected
- **Expose Rust structs or `#[repr(C)]` views of machine internals:** freezes internal
  layouts and breaks the safe-core boundary.
- **C ABI in `machine` or `simctl` directly:** spreads `unsafe` across core crates and
  couples CLI evolution to the embedding surface.
- **Dynamic plugin loading:** out of scope; compile-time linkage only.

## Consequences
- External embedders get a small versioned surface; version 1 is additive only.
- The leaf adds one workspace crate and an optional C fixture check; core crates remain
  safe Rust and the default interpreter is unchanged.
