# Standardized Linux boot baselines

Four standardized boot dimensions derived from the latest same-host Linux workload
capture: `most_accurate` (`reference+timing`), `sweet_spot` (`semantic+timing`),
`most_aggressive` (`relaxed+state`), and `most_complex` (`kvm-guest`). Refreshed by
[docs/performance/generate-baseline.sh](generate-baseline.sh).

[//]: # (boot-baselines:start)
Source: `evidence/log/perf/baseline.json`; build `simir`; host `localhost`; reps >= 3.

| Dimension | Workload | Config | Reps | Wall mean (s) | Stdev (s) | Steps | Traps | Checksum |
|---|---|---|---:|---:|---:|---:|---:|---|
| most_accurate | base | reference+timing | 3 | 173.803 | 0.214 | 185529942 | 98687 | - |
| sweet_spot | base | semantic+timing | 3 | 176.796 | 0.677 | 185529942 | 98687 | - |
| most_aggressive | base | relaxed+state | 3 | 177.998 | 1.603 | 185529942 | 98687 | - |
| most_complex | kvm-guest | reference+timing | 3 | 192.351 | 0.354 | 176043788 | 5865 | - |

Pass criteria per dimension: stop marker and all workload markers present;
steps/traps/checksum exactly equal to the recorded values; at least 3 reps;
same-host regression budget <= 1.10x the recorded wall mean.
[//]: # (boot-baselines:end)

## Supplementary Linux boot gap tests

[//]: # (boot-gap-tests:start)
All pass: `True`; rows: 11. Run with `python3 tools/perf/boot_gap_tests.py`; pass criteria
per test: `rc=2` (MaxSteps), pinned steps, no panic, and for checkpoint the resumed run
equals an uninterrupted run.

| Test | Pass | rc / steps / traps | Wall (s) |
|---|---|---|---|
| smp_short_boot (`--harts 2`, 2M steps) | True | 2 / 2000000 / 41 | 1.804 |
| profile_short_boot:base (1M steps) | True | 2 / 1000000 / 41 | 0.988 |
| profile_short_boot:sstc | True | 2 / 1000000 / 20 | 1.002 |
| profile_short_boot:svadu | True | 2 / 1000000 / 20 | 0.987 |
| profile_short_boot:aia | True | 2 / 1000000 / 0 | 1.123 |
| profile_short_boot:hypervisor | True | 2 / 1000000 / 20 | 0.975 |
| profile_short_boot:hypervisor-aia | True | 2 / 1000000 / 0 | 1.150 |
| profile_short_boot:rvv | True | 2 / 1000000 / 20 | 0.987 |
| profile_short_boot:rvv-fp | True | 2 / 1000000 / 20 | 0.986 |
| checkpoint_split_resume (1M steps) | True | split rc=0; resumed equal | 1.358 |
| dump_sampling (2M steps, `--dump-sample 10000`) | True | 2 / 2000000 / 41 | 2.111 |
[//]: # (boot-gap-tests:end)

Timing options on `boot` are not supported; the timing ELF matrix covers them in
[option-matrix.md](option-matrix.md). The RVV Linux workload gap stays open and is
tracked as [COV-01](../ISSUES.md#cov-01).
