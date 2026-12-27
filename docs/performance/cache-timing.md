# Cache-dimension timing rows

Purpose: model-derived cycles for the cache-dimension parity extensions (latency split,
prefetching, replacement, write policy, MSHRs, and memory organization) over directed
memory microbenchmarks. Rows are analytical model output, not hardware measurements, and
default rows stay byte-identical to the timing matrix in
[option-matrix.md](option-matrix.md) and the memory rows in
[memory-timing.md](memory-timing.md).

## Reproduction

```sh
source scripts/env.sh
python3 tools/perf/option_matrix.py timing \
  --programs working_set,store_load,load_stream,tlb_scan \
  --configs default,cache-prefetch-next,cache-prefetch-stride,cache-replacement-fifo,cache-no-write-allocate,cache-writeback-clean,cache-sequential,cache-response-latency,queue-mshr-1,cache-memory-channels-2 \
  --reps 3 --jobs 30 \
  --out evidence/log/perf/option-timing-cache.json \
  --markdown evidence/log/perf/option-timing-cache.md
```

Raw captures stay under gitignored `evidence/log/perf/`. The capture ran 3 repetitions x
10 configs x 4 guests (120 runs); deterministic counters were identical across
repetitions (`consistent=true`, zero errors). `load_stream` is a branch-free 32-load
stream to cold lines (several misses in flight for MSHR probing); `working_set`,
`store_load`, and `tlb_scan` are defined in
[option_matrix.py](../../tools/perf/option_matrix.py).

## Modeled cycles (200,000 dispatches)

| Config | working_set | store_load | load_stream | tlb_scan |
|---|---:|---:|---:|---:|
| default | 721,972 | 722,760 | 604,484 | 702,000 |
| cache-prefetch-next | 635,956 | 432,248 | 601,532 | 702,000 |
| cache-prefetch-stride | 648,244 | 473,760 | 602,172 | 702,000 |
| cache-replacement-fifo | 721,972 | 722,760 | 604,484 | 702,000 |
| cache-no-write-allocate | 721,972 | 1,042,560 | 604,484 | 702,000 |
| cache-writeback-clean | 721,972 | 722,760 | 604,484 | 702,000 |
| cache-sequential | 931,196 | 1,322,518 | 804,812 | 1,346,779 |
| cache-response-latency | 730,172 | 886,764 | 604,776 | 899,940 |
| cache-memory-channels-2 | 751,697 | 1,103,044 | 605,537 | 1,148,080 |

Queue sub-model (`--queue`) MSHR row:

| Config | working_set | store_load | load_stream | tlb_scan |
|---|---:|---:|---:|---:|
| default queue cycles | 1,502,485 | 922,632 | 1,400,356 | 949,092 |
| queue-mshr-1 queue cycles | 1,502,485 | 922,632 | 1,403,791 | 949,092 |
| queue-mshr-1 `mshr_wait_cycles` | 0 | 0 | 24,966 | 0 |

Config definitions: `cache-prefetch-next` enables `next-line` prefetchers with degree 2
and `--prefetch-on-miss` on L1 and L2; `cache-prefetch-stride` enables `stride` with
degree 4 and `--prefetch-on-miss`; `cache-replacement-fifo` sets `--replacement fifo`;
`cache-no-write-allocate` sets `--no-write-allocate`; `cache-writeback-clean` sets
`--writeback-clean`; `cache-sequential` sets sequential tag+data latency on L1/L2;
`cache-response-latency` adds 4-cycle miss response latency on L1/L2; `queue-mshr-1` runs
the decoupled queue with one L1 MSHR and one target (`--queue --l1-mshrs 1
--mshr-targets 1`), leaving the 5-stage cycles unchanged; `cache-memory-channels-2` runs
two shared harts (`--multihart 2`) with two memory channels.

## Readings and counters

- `next-line` prefetch fills 674 L1D lines on `working_set` (L1D misses 1,024 -> 352,
  cycles -11.9%) and 26,312 lines on `store_load` (cycles -40.2%); prefetched lines count
  only in `prefetches_*` and never in demand accesses.
- `stride` confirms the repeated 64-byte stride after three lines (L1D prefetches 577 on
  `working_set`, 22,527 on `store_load`, 0 on `tlb_scan` where each page access changes
  set without a repeated delta).
- `cache-no-write-allocate` removes L1D write allocation on store misses: `store_load`
  hits drop 39,975 -> 0, writebacks drop 39,463 -> 0, and cycles rise 44.3%.
- Sequential latency doubles the one-cycle L1 and eight-cycle L2 hit latency (and adds the
  same to misses); response latency adds 4 cycles per missed level, dominating on
  cold-line streams.
- `queue-mshr-1` bounds in-flight L1D miss targets to one: the branch-free `load_stream`
  exposes 24,966 wait cycles and +3,435 queue cycles while load/store loops resolved at
  branch boundaries never overlap misses (wait 0). Five-stage columns are identical to
  default because the in-order pipeline keeps one data miss outstanding at a time.
- `cache-memory-channels-2` halves the memory portion's contention factor relative to
  `multihart-2` in [memory-timing.md](memory-timing.md) (for `working_set`, 854,197 ->
  751,697 cycles).

`fifo` and `writeback-clean` show no cycle change on these streaming guests because each
line is touched once per rotation with dirty stores or no clean evictions; their typed
semantics are pinned by cache unit tests (FIFO eviction order, clean-eviction writeback
count). The full modeled/rejected dimension matrix, prefetch page-boundary rule, and
MSHR/write-policy limits are recorded in
[ADR 0044](../adr/0044-cache-hierarchy-dialect-and-gem5-classic-dimension-mapping.md) and
[isa-ir.md §7](../dev/isa-ir.md#7-timing-model-timing). Changing a parameter or guest
requires a new capture, never an edit of an existing row.
