# Latest Linux workload baseline and cost profile

Purpose: a same-host Linux workload baseline for tracking wall-time and consistency.
Compare candidate captures only on the same host/build. Wall time is not a cross-host
absolute claim. One command captures the baseline, reruns workload coverage, and rewrites
this page and [boot-baselines.md](boot-baselines.md):

```sh
scripts/setup-toolchain.sh
docs/performance/generate-baseline.sh --reps 3 --jobs 8
```

`generate-baseline.sh` discovers tools through `scripts/env.sh` (`SIM_*` overrides or
PATH, no host-specific paths), loads `.stage/workload-env.sh` when present, requires
`SIM_LINUX_FW`, `SIM_LINUX_KERNEL`, and `SIM_WORKLOAD_ROOTFS`, and writes raw captures only
under gitignored `evidence/log/perf/` (`baseline.json`, `baseline.md`, `coverage.json`,
`option-baselines.json`). Every performance run also refreshes the coverage report in
[ISA.md §8](../ISA.md#8-workload-coverage-and-uncovered-items) and the summary in
[ISSUES.md](../ISSUES.md), so coverage stays traceable to the same capture.

## Current Linux workload baseline

The generated block below is replaced by `docs/performance/generate-baseline.sh`. It
summarizes the worst-case (reference+timing), semantic, and relaxed acceleration rows per
workload; the full 14-config matrix and ablations are in
[option-matrix.md](option-matrix.md).

[//]: # (perf-baseline:start)
All runs were consistent: steps/traps/checksums/markers identical across configs and
repetitions.

| Workload | reference+timing | semantic+timing | relaxed+state | semantic / reference | relaxed / reference |
|---|---:|---:|---:|---:|---:|
| base | 173.89 ±0.11 s | 181.79 ±0.62 s | 182.21 ±1.19 s | 0.956x | 0.954x |
| llama2-int8 | 181.80 ±0.96 s | 188.02 ±3.09 s | 191.23 ±0.23 s | 0.967x | 0.951x |
| isp-conv | 201.00 ±1.82 s | 208.88 ±0.20 s | 207.01 ±2.78 s | 0.962x | 0.971x |
| crypto | 198.21 ±0.26 s | 203.74 ±2.76 s | 207.74 ±0.34 s | 0.973x | 0.954x |
| kvm-guest | 192.38 ±1.33 s | 195.43 ±4.05 s | 195.64 ±3.68 s | 0.984x | 0.983x |

On this Linux baseline `reference+timing` is fastest; the 14-config full matrix in
[option-matrix.md](option-matrix.md) shows `semantic+timing`/`relaxed+state` at
0.969–0.996x with `no-irq-cache` 2.3–3.5% faster than the full semantic row. Use
[selection-guide.md](selection-guide.md) for scenario recommendations.
[//]: # (perf-baseline:end)

## Simulator cost profile

Host wall time against guest-visible simulated time; no comparison with hardware or QEMU
cycles. Reproduce with the ignored test:

```sh
cd src/rust && source ../../scripts/env.sh
cargo test -p simctl --test perf --release -- --ignored --nocapture
```

Definitions (per run; `steps` = machine dispatches, one hart step each):

- `insts = steps - traps` — retired instructions, exact (a hart step either retires one
  instruction or traps).
- `t_sim = steps × clock_ticks × 100 ns` — guest-visible simulated time on the 10 MHz
  ACLINT/RTC timebase (default 1 tick per dispatch).
- `RTF = t_wall / t_sim` — Real Time Factor; equals `ns_per_dispatch / 100 ns` at the
  default tick rate.
- `MIPS = insts / t_wall / 1e6` — retired million instructions per host second; `MIPS /
  harts` is the per-hart rate.
- `Step factor = steps / insts` — dispatches per retired instruction; the excess is traps.

### Single-hart cost profile (virt, 2 000 000 dispatches, two reps)

| workload | insts | traps | ns/dispatch | RTF | MIPS | step factor |
|---|---:|---:|---:|---:|---:|---:|
| spin (addi+jal, 2-inst loop) | 2,000,000 | 0 | 321.4 / 322.4 | 3.21 / 3.22 | 3.112 / 3.102 | 1.000000 |
| mem_loop (addi+sw+lw+jal) | 2,000,000 | 0 | 378.2 / 379.7 | 3.78 / 3.80 | 2.644 / 2.634 | 1.000000 |

The 321 / 378 ns per dispatch is dominated by per-dispatch harness work (fetch/decode/
execute plus platform, PMP and TLB checks), not the 2-instruction guest.

### SMP scaling vs hart count (fixed 500 000 dispatches per hart)

| workload | harts | steps | insts | wall ms | ns/dispatch | RTF | MIPS | MIPS/hart |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| spin | 1 | 500,000 | 500,000 | 169.2 | 338.3 | 3.38 | 2.956 | 2.956 |
| spin | 2 | 1,000,000 | 1,000,000 | 334.3 | 334.3 | 3.34 | 2.991 | 1.496 |
| spin | 4 | 2,000,000 | 2,000,000 | 666.4 | 333.2 | 3.33 | 3.001 | 0.750 |
| spin | 8 | 4,000,000 | 4,000,000 | 1345.4 | 336.4 | 3.36 | 2.973 | 0.372 |
| mem_loop | 1 | 500,000 | 500,000 | 197.1 | 394.2 | 3.94 | 2.537 | 2.537 |
| mem_loop | 2 | 1,000,000 | 1,000,000 | 393.7 | 393.7 | 3.94 | 2.540 | 1.270 |
| mem_loop | 4 | 2,000,000 | 2,000,000 | 789.7 | 394.8 | 3.95 | 2.533 | 0.633 |
| mem_loop | 8 | 4,000,000 | 4,000,000 | 1579.5 | 394.9 | 3.95 | 2.532 | 0.317 |

`SmpMachine` is cooperative: one guest-visible hart step costs N dispatches (`steps = N ×
T`); host wall time scales linearly, aggregate MIPS/RTF are flat in N, and per-hart MIPS
falls as 1/N. No coherence or contention is modeled.

### Limits

- Host wall time is machine/load-dependent; absolute rows are not comparable across
  machines, hosts, builds, or CPU states.
- Single-machine execution is single-host-thread by design; the batch leaf is not an
  intra-machine SMP speedup.
- `t_sim` assumes 1 tick per dispatch; `Memory::set_clock_ticks` scales RTF proportionally.
