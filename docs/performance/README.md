# Performance verification guide

Performance in simIR is a code-quality and user-experience verification gate. It records
same-host Linux workload wall time, deterministic guest counters, boot dimensions, and
simulator cost; it never makes cross-host, hardware, or compliance claims. Functional
coverage is a separate hard goal recorded in [ISA.md §8](../ISA.md#8-workload-coverage-and-uncovered-items)
and tracked by issues in [ISSUES.md](../ISSUES.md).

## Directory contents

| File | Role |
|---|---|
| [README.md](README.md) | This usage guide and the mandatory workflow |
| [baseline.md](baseline.md) | Latest Linux workload baseline, simulator cost profile, SMP scaling, limits |
| [boot-baselines.md](boot-baselines.md) | Latest four standardized boot dimensions and supplementary boot gap tests |
| [option-matrix.md](option-matrix.md) | Controlled 3-repetition option/ablation matrix and anomalies |
| [selection-guide.md](selection-guide.md) | Scenario-based accuracy/speed option recommendations |
| [gem5-reference.md](gem5-reference.md) | Pinned GEM5 SE reference rows, deltas, provenance, and skip rule |
| [memory-timing.md](memory-timing.md) | Optional hazard, TLB/page-walk, and multi-hart contention timing rows |
| [cache-timing.md](cache-timing.md) | Cache-dimension parity rows: prefetch, replacement, write policy, latencies, MSHR, memory organization |
| [offline-calibration.md](offline-calibration.md) | Offline calibration dataset/scorer/provenance schemas, pinned score rows, and op-graph/IREE adapter |
| [dse-loop.md](dse-loop.md) | Offline DSE search/surrogate/admission rows, pinned GEM5 O3 reference rows, timing profiles, and plugin SKIP |
| [vector-timing.md](vector-timing.md) | RVV vector timing reference harness, pinned GEM5 RVV O3 rows, occupancy vectors, and host walk times |
| [fuzz-stress.md](fuzz-stress.md) | Deterministic bare-metal fuzzy/stress timing tests, option-space invariants, and host walk rows |
| [generate-baseline.sh](generate-baseline.sh) | Baseline generation script: capture, coverage sync, doc refresh |

Raw JSON captures are not tracked in this directory; they stay under gitignored
`evidence/log/perf/` (`baseline.json`, `baseline.md`, `coverage.json`,
`option-baselines.json`, `boot-gap-tests.json`).

## Mandatory perf workflow

Every performance run must also run coverage statistics and update the coverage records.
A perf capture without the coverage refresh is incomplete and cannot be cited as
evidence. Run the single entry point:

```sh
scripts/setup-toolchain.sh
docs/performance/generate-baseline.sh --reps 3 --jobs 8
```

`generate-baseline.sh`:

1. discovers tools/assets through `scripts/env.sh` (`SIM_*` overrides or PATH, no host
   paths) and requires `SIM_LINUX_FW`, `SIM_LINUX_KERNEL`, `SIM_WORKLOAD_ROOTFS`;
2. builds `target/release/simir` unless `--no-build` is passed;
3. runs the Linux boot option matrix (3 configs; `--full` for all 14 acceleration
   configs) into `evidence/log/perf/baseline.{json,md}`; initrd manifest entries are built
   deterministically by [initrd.py](../../tools/workloads/initrd.py) and booted with
   `--initrd`;
4. writes the latest table into the marker block in [baseline.md](baseline.md);
5. derives the four boot dimensions and appends them to [boot-baselines.md](boot-baselines.md);
6. runs the supplementary boot gap tests and appends them to [boot-baselines.md](boot-baselines.md);
7. collects sampled dump evidence (`scripts/collect-dump-evidence.sh`; multi-hart
   workloads contribute runtime markers only, and `kvm-guest` appends a 2M-step early CSR
   range dump for svadu/AIA/H/Zicntr/Zihpm evidence) and runs
   `tools/workloads/coverage.py --update-isa docs/ISA.md --update-issues docs/ISSUES.md
   --out evidence/log/perf/coverage.json`, refreshing the coverage matrix and summary.

Options: `--reps N`, `--jobs N`, `--full`, `--no-build`, `--no-setup`, `--out-dir DIR`,
`--raw-dir DIR` (`--out-dir` defaults to `evidence/log/perf`).

## Individual tools

All tools are stdlib Python and run from the repository root with `scripts/env.sh` sourced.

| Tool | Purpose |
|---|---|
| `tools/perf/perf.py capture` / `report` / `compare` / `rebaseline` | In-process `PERF_ROW`/`PERF_SCALE`/`TIMING_ROW`/`PERF_BOOT` baseline capture, Markdown/JSON report, drift comparison with noise bound, atomic baseline replacement |
| `scripts/rebaseline-perf.sh` | Wrapper around `perf.py rebaseline`; replaces `evidence/log/perf/baseline-capture.json` |
| `scripts/check-perf.sh` | Optional drift gate; compares a candidate capture with the frozen baseline; SKIPs cleanly when either is absent |
| `tools/perf/option_matrix.py` (`run`/`timing`/`boot`) | Controlled option/ablation matrix across repetitions |
| `tools/perf/boot_baselines.py` | Standardized sweet-spot/accuracy/speed boot dimensions from a boot matrix |
| `tools/perf/boot_gap_tests.py` | Supplementary SMP/profile/checkpoint/dump boot tests |
| `tools/perf/affinity_probe.py` | Background and CPU-affinity verification |
| `tools/workloads/coverage.py` | Sampled workload ISA/feature coverage and gap ranking; updates ISA/ISSUES marker blocks |
| `scripts/collect-dump-evidence.sh` | Collects `boot --dump` evidence per manifest workload |
| `tools/gem5/trace_adapter.py` | simIR event trace -> deterministic GEM5 SE replay ELF and summary; rejects trap steps |
| `tools/gem5/gem5_pinned.py` | Pinned GEM5 v26.0.0.0 RISC-V SE configuration (RiscvTimingSimpleCPU, classic L1/L2, 2 GiB) |
| `tools/gem5/gem5_harness.py` | Env-located (`SIM_GEM5`/PATH) GEM5 reference harness: IPC/stall/cache deltas, provenance and calibration feedback; clean SKIP without GEM5 |
| `scripts/check-gem5.sh` | Optional GEM5 reference gate on the tiny spin guest; SKIPs without a GEM5 binary |
| `tools/gem5/test_gem5_harness.py` | Hermetic fake-GEM5/fake-simir tests for adapter, harness, provenance, and SKIP path |
| `tools/calib/calibration.py` | Offline calibration dataset builder, exact-rational scorer, and replay identity check; static provenance records |
| `tools/calib/opgraph.py` | Optional offline IREE export adapter into the `timing-opgraph` dialect; clean SKIP when data is absent |
| `tools/calib/test_calibration.py` | Hermetic tests for dataset/scorer/replay/provenance schemas, op-graph projection, and SKIP behavior |
| `tools/dse/dse.py` | Offline DSE features, deterministic surrogate score/replay, staged parallel search archive, measured-row admission, and external plugin contract |
| `tools/dse/test_dse.py` | Hermetic fake-simir/fake-plugin DSE tests (determinism, replay, search mapping, admission denial, rejected dimensions, SKIP) |
| `tools/gem5/gem5_pinned_o3.py` | Pinned GEM5 `RiscvO3CPU` SE reference preset (separate provenance identity) |
| `tools/gem5/gem5_pinned_rvv.py` | Pinned GEM5 `RiscvO3CPU` RVV 1.0 preset (VLEN=128, separate provenance identity) |
| `tools/gem5/vector_bench.py` / `vector_harness.py` | Deterministic RVV benchmark ELFs and pinned GEM5 RVV vector timing/occupancy harness |
| `tools/perf/fuzz_stress.py` / `test_fuzz_stress.py` | Deterministic bare-metal fuzzy/stress timing suite and hermetic tests |

## Reading and updating baselines

- Compare candidate captures only on the same host/build; the default same-host wall-time
  regression budget is 10% (`--regression-pct` in `perf.py compare`).
- Guest counters (`steps`, `traps`, `instructions`, `checksum`, stop markers) must match
  exactly across configs and repetitions that do not change guest behavior.
- A changed workload, rootfs, kernel, or firmware invalidates the baseline; re-run
  `generate-baseline.sh` and refresh the pinned workload rows in
  [dev/cli-config-testing.md §3](../dev/cli-config-testing.md#3-workload-gate-architecture) and
  coverage evidence in [ISA.md §8](../ISA.md#8-workload-coverage-and-uncovered-items) in the same change.
- Coverage gaps from the same run are tracked in [ISSUES.md](../ISSUES.md); the coverage
  record is refreshed by the same script, never separately.
