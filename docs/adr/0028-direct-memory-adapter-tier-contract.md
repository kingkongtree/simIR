# 0028 — Direct-memory adapter behind the PERF-03 tier contract

Date: 2026-12-26. Status: accepted and implemented (PERF-05 A1). No new crate, no `unsafe`,
no default-path semantic change.

## Context
- Shared RAM already has a contiguous host-visible backing (`fabric::RamStore::Shared`),
  while sparse RAM and device windows use the canonical `Bus` path.
- PERF-03 requires optional host acceleration behind the tier contract with deterministic
  fallback. PERF-05 A1 asks for an explicit host-visible memory adapter with fallback,
  bit-exact memory behaviour, identical events/traps and measured speedup on pinned rows.

## Decision
1. `fabric::RamStore` exposes `shared_base`, `shared_slice` and `shared_slice_mut` for the
   contiguous shared backing; sparse stores return `None`.
2. `machine::DirectMemory` (`machine/platform/direct.rs`) is the host-visible adapter over
   `Memory`: `read_le`/`write_le` route through the machine bus, `base`/`shared_slice`
   expose the contiguous backing without leaking internal layout, and `is_shared` reports
   whether a direct backing exists.
3. Under the L2 `semantic` / L3 `fast` tier contract (`PerfTier::uses_caches`), in-page
   shared-RAM reads/writes take the direct slice helper; `default` keeps the canonical
   store path, and sparse RAM, device windows, cross-page/invalid accesses fall back
   deterministically to the existing page-cache/store/device paths.
4. Direct writes still go through the canonical reservation invalidation and PTE-write
   TLB epoch hooks; no raw pointer is cached and no `unsafe` is introduced.
5. Verification: direct helper unit tests cover widths, unaligned/page-crossing and bounds;
   a shared `Memory` test checks bit-exact Default/Semantic/Fast behavior and device/error
   fallback; optional `direct`/`direct_baseline` perf suites record pinned shared-RAM rows.

## Consequences
- The adapter is opt-in through the existing tier contract; default and sparse paths are
  unchanged and checkpoint/trace/timing rules stay as in ADR 0027.
- Host callers get a small explicit adapter surface instead of direct access to machine
  internals.
