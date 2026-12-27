# 0044 — Cache-hierarchy dialect and pinned GEM5 classic-cache dimension mapping

Date: 2026-12-27. Status: accepted as direction and typed schema plus local-model
extensions; implements the cache-dimension parity direction of
[ADR 0043](0043-offline-o3-dse-surrogate-feedback-plugin.md) without changing default
timing rows.

## Context

ADR 0043 committed to bringing simIR's timing cache dimensions to parity with the pinned
GEM5 classic-cache parameter set (topology, geometry, latencies, MSHR/MLP, prefetching,
replacement/allocation/writeback, and memory organization) while keeping names, hierarchy,
and composition in simIR IR/dialect vocabulary with a pinned 1:1 GEM5 mapping record. The
GEM5 reference harness pins `PrivateL1PrivateL2CacheHierarchy` (32 KiB 8-way L1I/L1D with
`tag_latency=1`, `data_latency=1`, `response_latency=1`, `mshrs=16`, `tgts_per_mshr=20`,
`StridePrefetcher`, LRU replacement, 256 KiB 4-way L2 with `tag_latency=10`,
`data_latency=10`, `response_latency=1`, `mshrs=20`, `tgts_per_mshr=12`,
`clusivity=mostly_incl`, and a single-channel 64-bit DDR3-1600 memory organization).

## Decision

1. **Typed cache-hierarchy dialect.** `CacheHierarchyIr` (`timing-cache-hierarchy` 1.0,
   [cache_dialect.rs](../../src/rust/timing/schema/cache_dialect.rs)) is a separate typed
   resource schema: cache levels use simIR vocabulary (`role`: instruction/data/unified;
   `scope`: private/shared; `line_bytes`, `sets`, `ways`; `tag`/`data`/`response` latency
   split with `sequential_access`; `mshrs`/`tgts_per_mshr`; prefetcher; replacement,
   write policy, allocate/clean; memory latency/channels/bus bytes). Verification fails
   closed on envelope, duplicates, and ranges; rendering is deterministic text never
   parsed back. The default pipeline and queue rows remain byte-identical because every
   extended dimension defaults to the prior behavior.
2. **Pinned 1:1 mapping record with two statuses.** `GEM5_CLASSIC_DIMENSIONS` enumerates
   every GEM5 classic-cache dimension (`BaseCache`, `BaseTags`, `BasePrefetcher`, and the
   pinned memory organization) against the simIR name, unit, semantic, and a status:
   - **Modeled**: level topology; line/sets/ways geometry; tag/data/response latencies and
     sequential hit composition; MSHRs and `tgts_per_mshr` (0 = unlimited model default);
     prefetcher kind `none`/`next-line`/`stride`, degree/distance, page boundary,
     `on_miss`/`on_read`/`on_write`/`on_data`/`on_inst`; replacement `lru`/`fifo`;
     write-allocate, `writeback_clean`, read-only role; memory latency, channels, and bus
     bytes.
   - **Rejected at admission**: write-through policy; `mostly_excl` clusivity; random,
     tree-PLRU, and weighted-LRU replacement; other prefetcher classes and queued/virtual
     prefetch controls; `demand_mshr_reserve`, `write_buffers`, `write_allocator`,
     `compressor`, `partitioning_manager`, `move_contractions`/`replace_expansions`
     deviations, warmup/max-miss diagnostics, and custom address ranges.
   `CacheHierarchyIr::admit()` converts accepted levels to `MemoryHierarchyConfig` or
   returns a typed `AdmissionRejection` naming the dimension.
3. **Model semantics.** Hit latency is `max(tag, data)` (parallel) or `tag + data`
   (sequential); a miss adds the level's `response_latency` before the next level or
   memory. `next-line` fills `degree` consecutive lines; `stride` confirms a repeated line
   index delta and fills `degree` targets starting `distance` skipped strides ahead; both
   stop at `page_bytes`. Stores fill L1D only with write-allocate; clean evictions count
   as writebacks with `writeback_clean`. MSHR bounds serialize in-flight miss targets at
   `mshrs * tgts_per_mshr` per missed level. Memory channels and bus width scale effective
   shared memory ports in the multi-hart contention rule.
4. **Evidence and limits.** Pinned measured rows live in
   [cache-timing.md](../performance/cache-timing.md); the CLI exposes the modeled
   dimensions and prints an optional `cache-model:`/`queue-cache-model:` row only when an
   extended dimension is active. The model stays an analytic local model: no prefetch
   queue latency, no write coalescing, no compression/partitioning, no exclusive
   hierarchy, no random replacement state, and no new external Cargo dependency (only the
   in-tree dialect convention crate).

## Consequences

- Candidates for offline design-space exploration can select every modeled cache
  dimension with typed validation, and unmodeled GEM5 settings fail at admission instead
  of being silently ignored.
- GEM5 remains a reference model, not a cycle oracle; its pinned values are mapped 1:1
  but are not adopted as simIR defaults, keeping existing timing rows unchanged.
- Future work that models a rejected dimension updates the mapping record, dialect schema,
  unit tests, and performance rows together.
