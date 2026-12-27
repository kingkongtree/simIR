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

Consistency: `run` 168/168 runs consistent; `timing` 180/180 runs consistent; `boot`
210/210 runs consistent (`consistent=true`, zero errors in all three capture files). Boot
steps/traps/checksums/markers were identical across all 14 acceleration configs for each
workload.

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

## Linux boot matrix (`simir boot`, 3 reps per group)

Wall time in seconds (mean ± stdev) and speedup vs `reference+timing`:

| Workload | Steps | Traps | Checksum | reference+timing | semantic+timing | relaxed+state | sem speedup | rel speedup |
|---|---:|---:|---|---:|---:|---:|---:|---:|
| base | 185529942 | 98687 | - | 173.80 ±0.21 | 176.80 ±0.68 | 178.00 ±1.60 | 0.983x | 0.976x |
| llama2-int8 | 193771428 | 100022 | 0x0f05a352f0a7d9a1 | 181.72 ±0.56 | 186.57 ±3.65 | 187.19 ±0.84 | 0.974x | 0.971x |
| isp-conv | 212457841 | 106108 | 0xe57ec28a8a9c30ff | 200.24 ±0.78 | 203.81 ±0.58 | 206.67 ±1.91 | 0.982x | 0.969x |
| crypto | 212600372 | 105885 | 0x7180a0650a6d83a0 | 198.21 ±0.40 | 202.36 ±3.83 | 201.68 ±0.68 | 0.979x | 0.983x |
| kvm-guest | 176043788 | 5865 | - | 192.35 ±0.35 | 193.19 ±2.39 | 193.34 ±1.09 | 0.996x | 0.995x |

Other presets (mean wall seconds):

| Workload | reference+events | reference+state | semantic+events | semantic+state |
|---|---:|---:|---:|---:|
| base | 173.29 | 173.56 | 177.76 | 177.31 |
| llama2-int8 | 181.62 | 181.71 | 185.39 | 185.67 |
| isp-conv | 200.79 | 201.30 | 203.57 | 203.91 |
| crypto | 198.05 | 198.06 | 201.22 | 201.08 |
| kvm-guest | 191.98 | 191.50 | 191.66 | 192.15 |

Leaf ablations vs the full row (positive = slower when disabled):

| Workload | no-ram | no-irq | no-fusion | no-direct | no-hostsimd | no-wfi | no-parallel |
|---|---:|---:|---:|---:|---:|---:|---:|
| base | +1.6% | -2.9% | -0.0% | +0.7% | +0.3% | -0.3% | +0.5% |
| llama2-int8 | +0.5% | -3.5% | +0.0% | +0.9% | -1.0% | +1.1% | -0.0% |
| isp-conv | +1.9% | -2.4% | +0.9% | +0.9% | +0.2% | -0.6% | -0.4% |
| crypto | +0.9% | -2.9% | +0.7% | -1.3% | -0.7% | -0.3% | +0.5% |
| kvm-guest | +1.4% | -2.3% | -0.7% | -0.5% | -0.4% | -0.5% | +0.4% |

## Anomalies and limits

- On all five Linux workloads (base, llama2-int8, isp-conv, crypto, kvm-guest),
  `semantic+timing` and `relaxed+state` measured 0.969–0.996x
  the `reference+timing` wall time (1.7–3.1% slower on four workloads; kvm-guest within
  noise). Disabling `irq-cache` is consistently 2.3–3.5% faster than the full semantic
  row, and 0.4–1.2% faster than `reference+timing` on base/llama2/isp/crypto; disabling
  `ram-page-cache` is consistently 0.5–1.9% slower. This is a measured Linux-boot result,
  not a claim about compute-bound guests (where semantic gives 1.22–1.38x).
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
