# 0032 — L2 direct-memory bulk transfer and page-view extension

Date: 2026-12-26. Status: accepted and implemented as a PERF-03 L2 extension of ADR 0028.
No new crate, no `unsafe`, no default-path semantic change.

## Context
- ADR 0028 added `machine::DirectMemory` scalar `read_le`/`write_le` over contiguous shared
  RAM, with canonical fallback for sparse RAM, devices and invalid accesses.
- Host-side users also need bounded bulk copies (loader/host inspection/test fixtures) and
  a direct page view for allocated sparse/shared RAM pages without exposing internal store
  layout or bypassing bus checks.

## Decision
1. `DirectMemory` adds `read_bytes`/`write_bytes` and `page_slice`:
   - Under L2/L3 (`PerfTier::uses_caches()`), a bulk transfer wholly inside the contiguous
     shared-RAM backing copies one slice; out-of-range/device/sparse ranges fall back to
     canonical byte accesses so traps and side effects match the bus.
   - Direct shared writes run the same reservation invalidation, PTE-write TLB epoch hook
     and derived RAM-cache invalidation as the canonical path.
   - `page_slice(addr)` returns the direct page backing for an allocated sparse or shared
     RAM page; unallocated sparse pages return `None` and callers fall back.
2. `direct.rs` keeps shared-slice bounds checks in checked offset helpers; no raw pointer
   or cached reference escapes a call. Sparse page views are read-only slices owned by the
   caller's borrow of `Memory`.
3. Verification: `shared_direct_helpers_are_bit_exact_and_bounds_checked` covers slice
   bounds; `direct_memory_shared_adapter_is_bit_exact_and_falls_back` covers bulk transfers
   and device/error fallback across all tiers; `direct_page_slice_exposes_allocated_sparse_pages_only`
   covers sparse page presence. Optional `direct_bulk_kpis` records fallback vs slice rows.

## Alternatives rejected
- **Direct sparse-page pointers or raw mappings:** violates safe-Rust core and would need a
  new coherence/ownership contract; read-only page slices plus canonical fallback suffice.
- **Bypassing reservations/PTE hooks for bulk writes:** would change guest-visible LR/SC
  and translation-cache behavior.
- **Changing the default tier:** L1 stays canonical; L2/L3 keep the explicit tier contract.

## Consequences
- Host bulk paths get a measured shared-RAM speedup while sparse/device/error behavior
  stays canonical and bit-exact.
- Optional bulk rows are recorded in [kpis.md](../performance/kpis.md) and
  [baseline.md](../performance/baseline.md); no CLI surface changes.
