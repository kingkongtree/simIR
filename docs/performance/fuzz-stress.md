# Bare-metal fuzzy/stress timing tests

Purpose: explore the local timing option space with deterministic bare-metal RV64 ELFs
that stress pipeline, queue/ROB, memory latency, store-buffer/forwarding, TLB walks, cache
prefetch/sequential behavior, and multi-hart contention. This is an exploration and test
surface for timing models, not a guest-correctness or hardware-cycle claim; it is offline
stdlib Python with no runtime inference and leaves default timing rows byte-identical.

## Generator and suite

[tools/perf/fuzz_stress.py](../../tools/perf/fuzz_stress.py) emits tiny ELFs directly (no
external assembler) using a fixed xorshift64* PRNG and safe instruction encoders:

| Kind | Program shape |
|---|---|
| `fuzz_mix` | Seeded ALU/MULDIV/load-store/forward-branch mix with cacheable data accesses |
| `stress_cache` | 64 KiB (1024 x 64 B) pointer-increment scan exceeding L1, fitting L2 |
| `stress_tlb` | 8 x 4 KiB pages per body cycling across pages to force TLB walks |
| `stress_store` | Store/load pairs and store bursts across 4 KiB to exercise posting/forwarding |
| `stress_branch` | Dense taken/not-taken forward branch pairs with memory traffic |

Configs cover `default`, `mem-latency-200`, `queue`, `hazards-store-buffer`,
`hazards-forwarding`, `tlb-8x4k`, `cache-prefetch-nextline`, `cache-sequential`, and
`contention-2harts`. The suite runs every seed/config twice and checks: byte-identical
stdout/stderr determinism; bounded MaxSteps stop with `traps=0` and
`instructions=max_steps`; typed report-line presence for every enabled option; raising
memory latency never reduces cycles; TLB stress records `walks > 0`. Any mismatch fails
closed.

Reproduction:

```sh
source scripts/env.sh
cargo build --release -p simctl
python3 tools/perf/fuzz_stress.py run --simir target/release/simir \
  --out-dir evidence/log/perf/fuzz-stress --seeds 0,1,2 --max-steps 4000 \
  --markdown evidence/log/perf/fuzz-stress.md
python3 tools/perf/test_fuzz_stress.py
```

The pinned capture ran 3 seeds x 5 kinds x 9 configs = 135 rows, all passing, with raw
JSON under gitignored `evidence/log/perf/fuzz-stress/`. Hermetic tests in
[test_fuzz_stress.py](../../tools/perf/test_fuzz_stress.py) cover deterministic ELF
generation, CLI generation, fake-simir pass, nondeterminism rejection, and missing-field
rejection; the suite is registered in [scripts/check.sh](../../scripts/check.sh).

## Pinned host walk and option-space rows (seed 0, 4000 dispatches)

| Kind | Config | Cycles | IPC | Queue cycles | TLB walks | Store forwarded | Host wall (s) |
|---|---|---:|---:|---:|---:|---:|---:|
| fuzz_mix | default | 8289 | 0.4826 | - | - | - | 0.022 |
| fuzz_mix | mem-latency-200 | 10889 | 0.3673 | - | - | - | 0.021 |
| fuzz_mix | queue | 8289 | 0.4826 | 9435 | - | - | 0.015 |
| fuzz_mix | hazards-forwarding | 7287 | 0.5489 | - | - | 0 | 0.022 |
| fuzz_mix | tlb-8x4k | 8329 | 0.4802 | - | 2 | - | 0.021 |
| fuzz_mix | cache-prefetch-nextline | 6881 | 0.5813 | - | - | - | 0.020 |
| fuzz_mix | contention-2harts | 11643 | 0.3436 | - | - | - | 0.021 |
| stress_cache | default | 91242 | 0.0438 | - | - | - | 0.026 |
| stress_cache | mem-latency-200 | 157842 | 0.0253 | - | - | - | 0.027 |
| stress_cache | queue | 91242 | 0.0438 | 94559 | - | - | 0.044 |
| stress_cache | tlb-8x4k | 91482 | 0.0437 | - | 12 | - | 0.025 |
| stress_cache | cache-prefetch-nextline | 35306 | 0.1133 | - | - | - | 0.023 |
| stress_cache | contention-2harts | 177156 | 0.0226 | - | - | - | 0.028 |
| stress_tlb | default | 10054 | 0.3979 | - | - | - | 0.018 |
| stress_tlb | tlb-8x4k | 20314 | 0.1969 | - | 513 | - | 0.021 |
| stress_store | default | 13917 | 0.2874 | - | - | - | 0.023 |
| stress_store | mem-latency-200 | 20517 | 0.1950 | - | - | - | 0.021 |
| stress_store | hazards-forwarding | 13377 | 0.2990 | - | - | 133 | 0.021 |
| stress_branch | default | 7193 | 0.5561 | - | - | - | 0.019 |
| stress_branch | cache-prefetch-nextline | 6937 | 0.5766 | - | - | - | 0.020 |

The full 135-row summary (all seeds and configs) stays in the gitignored capture. Stressing
the option space shows the expected directions: higher memory latency raises cycles;
next-line prefetch lowers cache-scan cycles; TLB walks add cycles on page-striding
streams; store forwarding reduces `stress_store` cycles; two-hart contention with one
shared port raises cycles. Rows are deterministic and same-host wall times are small
(15-44 ms per bounded timing run).

## Limits

- ELFs intentionally loop forever and are bounded by `--max-steps`, so rows measure a
  bounded timing window; they are not program-termination workloads.
- Generated programs contain no traps and only base RV64IMAFDC instructions; vector
  stress and GEM5 RVV reference rows live in [vector-timing.md](vector-timing.md).
- Model invariants are directional sanity checks; they do not replace per-model unit
  tests or calibration reference rows.
