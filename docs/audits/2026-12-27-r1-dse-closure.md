# R1 re-plan closure record (TIM-03, TIM-04, TIM-06, TIM-07)

Date: 2026-12-27. Scope: the four R1 rows opened by the ADR 0043 re-plan — TIM-03
(memory-system/multi-hart/hazard timing), TIM-04 (offline calibration and op-graph
dialect), TIM-06 (cache-dimension parity and typed cache-hierarchy dialect), and TIM-07
(offline DSE surrogate feedback and external AI plugin). TIM-05 stays Deferred on its
vector microbenchmark trigger. No functional hart, ISA, or guest-visible behavior changed;
default timing rows stayed byte-identical throughout.

## TIM-03 — memory-system, multi-hart, and hazard timing

- `timing/model/memory.rs` wraps the cache hierarchy with optional `HazardConfig`
  (`store_buffer_entries` 0..=64, `store_forwarding`, `memory_ports` 0..=8),
  `TlbConfig` (LRU entries 1..=1024, power-of-two page bytes 4096..=2^30, walk latency
  1..=100000), and `ContentionConfig` (harts 1..=8, shared ports 1..=16) with typed
  validation; all default to `None`.
- Pipeline hazards: posted cacheable plain stores leave MEM in one cycle into a FIFO
  buffer whose head drains its cache access in the background; forwarding serves a plain
  load from the youngest buffered store covering its address; `memory_ports = 1` blocks a
  new fetch start when MEM holds a data-access lookup; `HazardReport` counts full slots,
  forwards, drained stores, and structural blocks. TLB walks add `walk_latency_cycles` to
  cacheable non-device accesses (`TlbReport`), and multi-hart contention charges
  `ceil(harts / shared_ports) - 1` on L1 misses (`ContentionReport`).
- CLI: `--store-buffer`, `--store-forwarding`, `--memory-ports`, `--tlb`,
  `--tlb-entries`, `--tlb-page-bytes`, `--tlb-walk-latency`, `--multihart`,
  `--shared-ports`; default `--print-config` unchanged; optional `tlb:`, `contention:`,
  `hazards:` report lines (and `queue-tlb:`/`queue-contention:` for the queue model).
- Microbenchmarks and rows: `store_load` (repeated store-then-load over 1024 lines) and
  `tlb_scan` (cyclic 64-page loads) added to `tools/perf/option_matrix.py`; capture
  90/90 runs consistent, pinned in `docs/performance/memory-timing.md` (`store_load`
  -30.6% with an 8-entry store buffer, -33.2% with forwarding, +5.5% single port, +1.7%
  TLB; `tlb_scan` +138.6% TLB and +64.5% two-hart contention). Default 252-run capture
  diffed 0 against the pre-TIM-03 rows.

## TIM-04 — offline calibration and op-graph timing dialect

- `tools/calib/calibration.py` (stdlib only): `build` writes canonical JSONL rows
  (`simir-calibration-row-v1`) keyed by `trace_sha256:config_hash[:16]` with simIR/GEM5
  rows, explicit-null cache outcome fields, deltas, tool hashes, and
  `runtime_inference: false`, plus a static provenance record (`dataset_sha256`, sorted
  inputs, row ids). `score` uses exact rational arithmetic and a weights hash; `replay`
  fails closed unless the recomputed score document is canonical-JSON identical.
- Pinned accepted capture from the three TIM-02 reports: 3 rows, dataset sha256
  `bf17a3a4...`, weights sha256 `7417d68e...`, overall score 0.643216, replay identical
  (`docs/performance/offline-calibration.md`).
- `timing/schema/opgraph.rs` (`timing-opgraph` 1.0 via the existing dialect convention
  crate): typed op-class nodes with counts, typed dependency edges with positive
  distances, exact-integer feature columns (`count`/`cycles`/`bytes`/`ppm`); fails closed
  on envelope, duplicate/dangling/self/zero-distance, and ppm range errors; deterministic
  render. `tools/calib/opgraph.py` projects an optional Tier 3 IREE export
  (`iree-dispatch-export-v1`) into `simir-timing-opgraph-export-v1` with source sha256 and
  `runtime_inference: false`; absent export prints `[opgraph] SKIP` exit 0; malformed
  export fails closed. Hermetic tests: `tools/calib/test_calibration.py` (7 tests).

## TIM-06 — cache-dimension parity and typed cache-hierarchy dialect

- `timing/schema/cache_dialect.rs`: `timing-cache-hierarchy` 1.0 with `CacheLevelIr`
  (role/scope, geometry, tag/data/response latency split, sequential access, MSHRs/targets,
  prefetcher kind/degree/distance/page/on_* gates, replacement, write policy/allocate/clean,
  clusivity, read-only, and explicitly rejected GEM5 dimensions), `CacheHierarchyIr`
  verify/render and typed `admit()` into `MemoryHierarchyConfig` or an
  `AdmissionRejection` naming the dimension. `GEM5_CLASSIC_DIMENSIONS` records the pinned
  1:1 mapping with modeled vs rejected-at-admission status for every GEM5 classic-cache
  dimension (ADR 0044).
- Model extensions in `cache.rs`/`memory.rs`/`config.rs`: sequential/response latencies,
  LRU/FIFO replacement, next-line/stride prefetch with page stop and notification gates,
  write-no-allocate, writeback-clean, MSHR target serialization (`mshrs * tgts_per_mshr`
  per missed level, queue-visible on branch-free streams), memory channels/bus scaling in
  contention, and per-level CLI flags (`--l*-tag-latency`, `--l*-data-latency`,
  `--l*-response-latency`, `--l*-ways`, `--l*-sequential`, `--l*-prefetch`,
  `--prefetch-degree/--prefetch-distance/--prefetch-page-bytes/--prefetch-on-miss/
  --no-prefetch-on-inst`, `--replacement`, `--no-write-allocate`, `--writeback-clean`,
  `--l*-mshrs`, `--l*-mshr-targets`, `--mshr-targets`, `--memory-channels`,
  `--memory-bus-bytes`). Optional `cache-model:`/`queue-cache-model:` report lines appear
  only when an extended dimension is active.
- Evidence rows in `docs/performance/cache-timing.md`: new `load_stream` guest; capture
  120/120 runs consistent on `working_set`, `store_load`, `load_stream`, `tlb_scan` with 10
  configs (next-line -11.9%/-40.2%, stride, no-write-allocate +44.3%, sequential/response
  latency, `queue-mshr-1` 24,966 wait cycles on `load_stream` with identical 5-stage
  columns, two memory channels reducing multi-hart contention). Default 252-run capture
  diffed 0 again.

## TIM-07 — offline DSE surrogate feedback and external AI plugin

- `timing/schema/candidate.rs`: typed `CandidateIr` validating pipeline/queue/cache
  dialect/hazards/TLB/contention and admitting to `TimingConfig` with typed dimension
  errors for unmodeled cache values; named static profiles `default`, `prefetch-nextline`,
  `prefetch-stride-4`, `pinned-gem5-classic`. CLI `--timing-profile` applies a non-default
  preset only at accuracy `timing`, rejects relaxed/native/state, and fails closed when
  combined with individual timing options; `default` rows remain byte-identical.
- D1: `tools/gem5/gem5_pinned_o3.py` (pinned `RiscvO3CPU` SE preset) and harness
  `--cpu o3` as a separate provenance identity (`cpu_preset`, config sha256
  `8514daf9defb74de...`); real 2,000-instruction captures `mem_loop` (simIR 3,258 vs GEM5
  O3 2,150 cycles, IPC +51.5%) and `working_set` (45,753 vs 2,400, +1806.9%) pinned in
  `docs/performance/dse-loop.md`; absent GEM5 still SKIPs.
- D2/D3/D4: `tools/dse/dse.py` (stdlib only) `grid`, `features` (dataset rows + optional
  op-graph validation/skip), exact-rational `score`/`replay` (scorer version
  `dse-surrogate-v1`, weights sha256 prefix b90cab3c8f6538c7, seed 11), staged `search`
  (10-candidate grid, surrogate top-4 pre-filter, active degree-neighbor feedback, 2 rounds,
  parallel exact simIR replay, repeat determinism check, reproducible archive sha256 prefix
  140c3f321e74f7ef, candidate-hash→row-id mapping, Pareto set), measured-row-only `admit`,
  and `plugin` (env/file contract, `[dse] plugin SKIP` when absent, malformed output exit
  2). Search evaluated 7 candidates on `working_set`; admitted `prefetch-nextline` row
  7683410e7d842435 (635,956 cycles); all records `runtime_inference: false`. Hermetic
  tests: `tools/dse/test_dse.py` (3 tests) and O3 harness test in
  `tools/gem5/test_gem5_harness.py` (5 tests).

## Gate and documentation

- Docs: `ADR 0044`, `ADR 0045`, `docs/performance/{memory-timing,offline-calibration,
  cache-timing,dse-loop}.md`, `docs/dev/ir-dialects.md` (dialects
  `timing-opgraph`/`timing-cache-hierarchy` catalog), `docs/dev/isa-ir.md` §7/§8,
  `docs/dev/data-structures.md` §8, `docs/dev/architecture.md` §12,
  `docs/dev/cli-config-testing.md` (§2/§7 counts: timing UTs 32→56, simctl UTs 56→59,
  total unit 634 / integration 62), `docs/ISA.md` §6, performance/README + docs/README,
  `docs/ISSUES.md` (TIM-03/04/06/07 moved to covered capabilities), `TODO.md` (R1
  completed with TIM-05 deferred; R2 next), KB eval questions added-220..222 (eval
  145/145).
- `scripts/check.sh`: passes fully — fmt, clippy workspace all-targets `-D warnings`, docs
  gate OK (36 files) + self-tests, performance/GEM5/calibration/DSE tool tests, workspace
  cargo tests 697 passed, KB ingest/tests, KB eval 145/145.
- Residual: TIM-05 remains Deferred on the vector microbenchmark trigger; unmodeled GEM5
  cache dimensions stay rejected at admission; GEM5 (timing-simple and O3) remains a
  reference model, not a cycle oracle; surrogate predictions never admit candidates.
