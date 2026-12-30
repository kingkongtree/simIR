# Controlled option matrix (3 repetitions)

All groups were executed 3 times and averaged; deterministic counters and guest results
were verified identical across repetitions and across options that do not change guest
behavior. Raw JSON/Markdown captures and evidence logs stay under gitignored `evidence/log/perf/`.
The `boot` matrix is refreshed by [generate-baseline.sh](generate-baseline.sh), which
also updates workload coverage in [ISA.md §8](../ISA.md#8-workload-coverage-and-uncovered-items)
and [ISSUES.md](../ISSUES.md); see [README.md](README.md).

## Commands and evidence

```sh
source scripts/env.sh
python3 tools/perf/option_matrix.py run --reps 3 --jobs 30 \
  --out evidence/log/perf/option-run.json --markdown evidence/log/perf/option-run.md
python3 tools/perf/option_matrix.py timing --reps 3 --jobs 30 \
  --out evidence/log/perf/option-timing.json --markdown evidence/log/perf/option-timing.md
docs/performance/generate-baseline.sh --reps 3 --jobs 70 --full  # boot matrix + boot baselines + coverage sync
```

Consistency: `run` 168/168 runs consistent; `timing` 252/252 runs consistent (21 configs
including six queue configs); `boot` 210/210 runs consistent (`consistent=true`, zero errors
in all three capture files). Boot steps/traps/checksums/markers were identical across all 14
acceleration configs for each workload.

## Run matrix (`simir run`, 2M dispatches, 4 tiny bare-metal guests)

Wall time in seconds (mean of 3 reps):

| Program | reference+timing | semantic+timing | relaxed+state | semantic speedup | relaxed speedup |
|---|---:|---:|---:|---:|---:|
| spin | 0.935 | 0.755 | 0.750 | 1.24x | 1.25x |
| mem_loop | 1.083 | 0.783 | 0.830 | 1.38x | 1.31x |
| working_set | 0.915 | 0.723 | 0.725 | 1.27x | 1.26x |
| wfi_idle | 0.936 | 0.769 | 0.037 | 1.22x | 25.43x |

Leaf ablations vs the full row (positive = slower when the leaf is disabled):

| Program | no-ram | no-irq | no-fusion | no-direct | no-hostsimd | no-wfi | no-parallel |
|---|---:|---:|---:|---:|---:|---:|---:|
| spin | +10.9% | +13.2% | +1.0% | -11.9% | -7.9% | -5.7% | -4.0% |
| mem_loop | +22.3% | +26.1% | +13.4% | +10.3% | -0.7% | +1.5% | +6.5% |
| working_set | +16.0% | +15.2% | +4.6% | +4.9% | +5.8% | +5.0% | +5.1% |
| wfi_idle | +9.4% | +9.6% | -0.2% | -1.1% | +0.1% | +1972.0% | -7.9% |

## Timing matrix (`simir timing`, 200k dispatches)

Modeled cycles; instructions/traps stayed identical to `default` on every config:

| Config | spin cycles | mem_loop cycles | working_set cycles |
|---|---:|---:|---:|
| default | 400,130 | 300,258 | 721,972 |
| no-forwarding | 400,130 | 400,260 | 727,096 |
| branch-resolve-id | 300,131 | 250,259 | 529,148 |
| l1-latency-2 | 600,130 | 600,256 | 922,996 |
| memory-latency-200 | 400,230 | 300,458 | 824,472 |
| line-bytes-128 | 400,130 | 300,258 | 656,436 |
| l2-latency-16 | 400,138 | 300,274 | 730,172 |
| combo-no-fwd-branch-id-l1d8-l2lat16-mem200 | 300,239 | 350,477 | 642,924 |

Neutral on these guests (cycles equal to default): `l1i-8k`, `l1d-8k`, `l2-64k`,
`l2-off`, `l3-off`, `l3-latency-40`, `line-bytes-32`. `l2-latency-16` adds 8,200 cycles
(+1.1%) on `working_set`; `memory-latency-200` adds 102,500 (+14.2%) on `working_set`.
The six `queue-*` configs keep the 5-stage columns byte-identical to `default` and add the
decoupled sub-model rows below; the 60 pre-queue rows match the previous capture exactly.

The optional decoupled queue and ROB local cycle model summary is enabled on the timing
command with `--queue`; its report/config fields live in
[report.rs](../../src/rust/timing/schema/report.rs) and
[config.rs](../../src/rust/timing/schema/config.rs), with
[ISA/IR](../dev/isa-ir.md) and [data structures](../dev/data-structures.md) notes.

### Optional decoupled queue and ROB local cycle model summary (`simir timing --queue`, 200k dispatches)

Modeled queue cycles; commands/instructions stayed identical to `default` on every config:

| Config | spin | mem_loop | working_set | wfi_idle |
|---|---:|---:|---:|---:|
| queue-default | 800,127 | 550,254 | 1,502,485 | 800,127 |
| queue-rob4 | 800,127 | 550,255 | 1,502,487 | 800,127 |
| queue-rs2 | 800,127 | 550,254 | 1,502,485 | 800,127 |
| queue-issue1 | 800,127 | 550,254 | 1,502,485 | 800,127 |
| queue-no-scoreboard | 800,127 | 550,254 | 1,501,461 | 800,127 |
| queue-memory-hook-50 | 800,127 | 3,050,204 | 1,604,885 | 800,127 |

Queue-default occupancy peaks (commands for CQ/ROB, uops for UQ/RS): `spin` and
`wfi_idle` CQ 1 / UQ 1 / RS 2 / ROB 2; `mem_loop` CQ 1 / UQ 1 / RS 3 / ROB 4;
`working_set` CQ 1 / UQ 1 / RS 7 / ROB 7. `queue-rob4` caps `working_set` at RS 4 / ROB 4;
`queue-rs2` caps RS 2 and raises UQ to 5. `queue-memory-hook-50` adds 50 cycles per
memory command (`mem_loop` +2,499,950, `working_set` +102,400); `queue-no-scoreboard`
removes 1,024 scoreboard-wait cycles on `working_set`. The branch-heavy `spin`/`wfi_idle`
loops are dominated by the trace-sequential redirect rule (a taken `jal` holds fetch until
retire), so queue depth and issue width do not change their rows.

## Linux boot matrix (`simir boot`, 8 workloads, 3 reps per group)

Refreshed 2026-12-30 baselines for all 16 default manifest workloads and four core
configs (including `native+state`) are in [baseline.md](baseline.md) and
[boot-baselines.md](boot-baselines.md); the eight-workload table below is the earlier
capture.

Wall time in seconds (mean ± stdev) and speedup vs `reference+timing`:

| Workload | Steps | Traps | Checksum | reference+timing | semantic+timing | relaxed+state | sem speedup | rel speedup |
|---|---:|---:|---|---:|---:|---:|---:|---:|
| base | 185464406 | 98611 | - | 173.06 ±0.51 | 177.40 ±2.11 | 178.44 ±2.18 | 0.976x | 0.970x |
| crypto | 212653920 | 105897 | 0x7180a0650a6d83a0 | 197.69 ±0.43 | 202.16 ±4.92 | 202.35 ±1.33 | 0.978x | 0.977x |
| isp-conv | 212511858 | 106137 | 0xe57ec28a8a9c30ff | 200.25 ±0.46 | 205.41 ±4.12 | 204.28 ±0.66 | 0.975x | 0.980x |
| kvm-guest | 176068146 | 5869 | - | 192.13 ±0.80 | 193.19 ±2.79 | 192.84 ±0.93 | 0.995x | 0.996x |
| kvm-smp | 361478762 | 12079 | - | 385.49 ±2.90 | 432.31 ±0.57 | 439.22 ±1.09 | 0.892x | 0.878x |
| llama2-int8 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 | 181.17 ±0.14 | 185.99 ±4.48 | 185.80 ±1.19 | 0.974x | 0.975x |
| llm-ops | 226736326 | 109991 | 0x99553b53b99c5f1a | 214.47 ±0.33 | 217.59 ±0.67 | 219.66 ±2.17 | 0.986x | 0.976x |
| stack | 185279921 | 97359 | 0xf3342c6e178c02c6 | 173.96 ±1.80 | 176.04 ±0.33 | 177.32 ±0.77 | 0.988x | 0.981x |

Other presets (mean wall seconds):

| Workload | reference+events | reference+state | semantic+events | semantic+state |
|---|---:|---:|---:|---:|
| base | 173.32 | 173.51 | 175.96 | 176.38 |
| crypto | 197.58 | 197.72 | 202.04 | 200.32 |
| isp-conv | 200.45 | 200.22 | 204.73 | 205.15 |
| kvm-guest | 192.58 | 192.27 | 190.59 | 191.32 |
| kvm-smp | 386.17 | 386.12 | 434.22 | 433.81 |
| llama2-int8 | 181.17 | 181.17 | 185.61 | 184.21 |
| llm-ops | 213.85 | 214.91 | 218.07 | 218.39 |
| stack | 173.30 | 173.33 | 175.85 | 176.05 |

Leaf ablations vs the full row (positive = slower when disabled):

| Workload | no-ram | no-irq | no-fusion | no-direct | no-hostsimd | no-wfi | no-parallel |
|---|---:|---:|---:|---:|---:|---:|---:|
| base | +0.8% | -3.5% | -0.7% | -1.4% | -0.3% | -0.6% | -0.0% |
| crypto | +1.4% | -3.5% | -0.8% | -1.1% | -0.9% | -0.8% | -0.5% |
| isp-conv | +1.0% | -3.8% | -0.6% | -0.6% | -1.2% | -0.5% | +0.5% |
| kvm-guest | +1.3% | -3.8% | -1.2% | -1.6% | +0.3% | +0.5% | -0.1% |
| kvm-smp | -6.9% | -3.0% | +0.8% | +0.5% | +0.5% | -1.6% | +0.2% |
| llama2-int8 | +0.4% | -4.1% | -0.8% | -0.8% | -1.1% | -1.3% | -0.0% |
| llm-ops | +1.4% | -2.3% | +0.4% | +0.3% | +0.6% | -0.7% | +0.3% |
| stack | +1.4% | -3.3% | +0.5% | -0.1% | +0.7% | +0.2% | +0.6% |

## Anomalies and limits

- On the refreshed Linux workload set (base, crypto, isp-conv, kvm-guest, kvm-smp,
  llama2-int8, llm-ops, stack), `semantic+timing` and `relaxed+state` measured
  0.892–0.996x the `reference+timing` wall time (0.5–12.1% slower; `kvm-smp` dominates
  at 1.121x/1.139x). Disabling `irq-cache` is consistently 2.3–4.1% faster than the full
  semantic row and 7/8 workloads measured faster than `reference+timing` with it disabled
  (`kvm-smp` excepted). Disabling `ram-page-cache` is slower on 7/8 workloads (0.4–1.4%,
  noise otherwise). This is a measured Linux-boot result, not a claim about compute-bound
  guests (where semantic gives 1.22–1.38x).
- The refreshed baseline uses refreshed pins: rootfs repacking changed boot steps/traps for
  the earlier workloads while checksums stayed identical; [cli-config-testing.md §3](../dev/cli-config-testing.md#3-workload-gate-architecture)
  and the gate table were updated together with this capture.
- Tiny-guest ablations have 5–10% host noise; `no-direct-memory` on `spin` (-11.9%) and
  `no-hostsimd` on `spin` (-7.9%) measured faster than the full semantic row while
  deterministic steps/traps stayed identical. Treat them as neutral on scalar guests.
- `wfi-idle-fast-forward` is responsible for the 25.43x `wfi_idle` speedup; disabling it
  raises wall time by 1972%. `parallel-batch` is not used by single-machine CLI runs, so
  its ablation stays within noise on all CLI rows.
- `no-forwarding` changes cycles only when a load-use dependency exists (`mem_loop`
  +33.3%, `working_set` +0.7%, `spin` 0%); `branch-resolve-id` reduces cycles 16.7–26.7%;
  `l1-latency-2` adds 27.8–99.9% cycles; cache-capacity-only options are neutral on these
  working sets.

## Background and CPU-affinity verification


All processes correct: `True`; reps: 3; max steps: 2,000,000. Every process returned
`rc=2` (MaxSteps), `steps=2,000,000`, `traps=0` (`all_ok=True`).

| Scenario | Config | Processes | Wall mean (s) | vs single pinned |
|---|---|---:|---:|---|
| single_pinned | reference+timing | 3 | 0.8995 | 1.000x |
| parallel_4_pinned | reference+timing | 12 | 0.8906 | 0.990x |
| background_other | reference+timing | 3 | 0.8931 | 0.993x |
| background_same | reference+timing | 3 | 1.7729 | 1.971x |
| single_pinned | semantic+timing | 3 | 0.7380 | 1.000x |
| parallel_4_pinned | semantic+timing | 12 | 0.7454 | 1.010x |
| single_pinned | relaxed+state | 3 | 0.7366 | 1.000x |
| parallel_4_pinned | relaxed+state | 12 | 0.7425 | 1.008x |

Pass criteria: parallel pinned per-process wall time <= 1.5x the single pinned reference
(measured 0.990x, about 4x aggregate throughput); background load on other CPUs <= 1.2x
single (measured 0.993x); background load on the same CPU is a correctness-only stress
(1.971x with identical counters). Semantic/relaxed stay faster than reference under all
scenarios; the background/affinity scenario does not change the option ordering.
