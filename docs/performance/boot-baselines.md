# Standardized Linux boot baselines

Four standardized boot dimensions derived from the latest same-host Linux workload
capture: `most_accurate` (`reference+timing`), `sweet_spot` (`semantic+timing`),
`most_aggressive` (`relaxed+state`), and `most_complex` (`kvm-guest`). Refreshed by
[docs/performance/generate-baseline.sh](generate-baseline.sh).

[//]: # (boot-baselines:start)
Source: `/home/kkt/apps/ai/vibecoding/simIR/projects/simir/evidence/log/perf/baseline.json`; build `simir 0.2.0 profile=rv64imafdc_zicsr_zifencei_zba_zbb_zbs artifact=7b0a74e26a7f2c1c3a23ba52c0dabeb5649cb967da75f400465adf901bf67816 source=ce0e96c97de5eb3840c7fc99d92a31055ca6dadb7ce1baebde311b4069f2142e`;
host `ubuntu`; reps >= 3.

| Dimension | Workload | Config | Reps | Wall mean (s) | Stdev (s) | Steps | Traps | Checksum |
|---|---|---|---:|---:|---:|---:|---:|---|
| most_accurate | base | reference+timing | 3 | 173.057 | 0.514 | 185464406 | 98611 | - |
| sweet_spot | base | semantic+timing | 3 | 177.398 | 2.105 | 185464406 | 98611 | - |
| most_aggressive | base | relaxed+state | 3 | 178.436 | 2.177 | 185464406 | 98611 | - |
| most_complex | kvm-guest | reference+timing | 3 | 192.134 | 0.796 | 176068146 | 5869 | - |

Pass criteria per dimension: stop marker and all workload markers present;
steps/traps/checksum exactly equal to the recorded values; at least 3 reps;
same-host regression budget <= 1.10x the recorded wall mean.
[//]: # (boot-baselines:end)

## Supplementary Linux boot gap tests

[//]: # (boot-gap-tests:start)
All pass: `True`; rows: 11.

| Test | Pass | Criteria | rc | steps | traps | pc | wall (s) |
|---|---|---|---:|---:|---:|---|---:|
| smp_short_boot | True | rc=2, stop=MaxSteps, steps=2000000, no panic | 2 | 2000000 | 41 | 8001b1d6 | 1.805 |
| profile_short_boot:base | True | rc=2, stop=MaxSteps, steps=1000000, no panic | 2 | 1000000 | 41 | 8001b14a | 1.011 |
| profile_short_boot:sstc | True | rc=2, stop=MaxSteps, steps=1000000, no panic | 2 | 1000000 | 20 | 8001b14e | 0.995 |
| profile_short_boot:svadu | True | rc=2, stop=MaxSteps, steps=1000000, no panic | 2 | 1000000 | 20 | 8001b7b0 | 1.014 |
| profile_short_boot:aia | True | rc=2, stop=MaxSteps, steps=1000000, no panic | 2 | 1000000 | 0 | 8001b0d2 | 1.165 |
| profile_short_boot:hypervisor | True | rc=2, stop=MaxSteps, steps=1000000, no panic | 2 | 1000000 | 20 | 8001b0ea | 1.019 |
| profile_short_boot:hypervisor-aia | True | rc=2, stop=MaxSteps, steps=1000000, no panic | 2 | 1000000 | 0 | 8001b1f6 | 1.174 |
| profile_short_boot:rvv | True | rc=2, stop=MaxSteps, steps=1000000, no panic | 2 | 1000000 | 20 | 8001b7de | 1.008 |
| profile_short_boot:rvv-fp | True | rc=2, stop=MaxSteps, steps=1000000, no panic | 2 | 1000000 | 20 | 8001b350 | 1.013 |
| checkpoint_split_resume | True | split rc=0; resumed steps/traps/pc equal uninterrupted 2M-step run | 2 | 2000000 | 41 | 8001b18a | 1.393 |
| dump_sampling | True | rc=2, steps=2000000, dump decode lines > 0 | 2 | 2000000 | 41 | 8001b18a | 2.163 |
[//]: # (boot-gap-tests:end)

Timing options on `boot` are not supported; the timing ELF matrix covers them in
[option-matrix.md](option-matrix.md). R2 initrd boot additions (`simd` rvv-fp Linux
workload, `smp` 2-hart Linux workload, `simt` virt-simt-1g Linux SIMT workload,
`crypto-zk` crypto Linux scalar-crypto workload) match their gates and host-walk
baselines; see [baseline.md](baseline.md#r2-workload-and-option-additions-host-walk-time).
