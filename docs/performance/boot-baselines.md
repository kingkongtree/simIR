# Standardized Linux boot baselines

Four standardized boot dimensions derived from the latest same-host Linux workload
capture: `most_accurate` (`reference+timing`), `sweet_spot` (`semantic+timing`),
`most_aggressive` (`native+state`), and `most_complex` (`kvm-guest`, standardized on
`reference+timing`; the fastest `kvm-guest` row in the refreshed capture is
`native+state` at 31.996 s, 1.047x faster than reference). Refreshed by
[docs/performance/generate-baseline.sh](generate-baseline.sh).

[//]: # (boot-baselines:start)
Source: `/home/kkt/apps/ai/vibecoding/simIR/projects/simir/evidence/log/perf/baseline.json`; build `simir 0.5.0 profile=rv64imafdc_zicsr_zifencei_zba_zbb_zbs artifact=542688c860318d9ad5555537d898cd247e88275489ab56fc03e1b744d3027234 source=85d46e8d52cd2abe44b78fbd6854c9158289b3665717c47e2c1831ad30ed6f7d`;
host `ubuntu`; reps >= 3.

| Dimension | Workload | Config | Reps | Wall mean (s) | Stdev (s) | Steps | Traps | Checksum |
|---|---|---|---:|---:|---:|---:|---:|---|
| most_accurate | base | reference+timing | 3 | 33.735 | 0.079 | 185464406 | 98611 | - |
| sweet_spot | base | semantic+timing | 3 | 33.311 | 0.074 | 185464406 | 98611 | - |
| most_aggressive | base | native+state | 3 | 31.182 | 0.082 | 185464406 | 98611 | - |
| most_complex | kvm-guest | reference+timing | 3 | 33.493 | 0.053 | 176068146 | 5869 | - |

Pass criteria per dimension: stop marker and all workload markers present;
steps/traps/checksum exactly equal to the recorded values; at least 3 reps;
same-host regression budget <= 1.10x the recorded wall mean.
[//]: # (boot-baselines:end)

## Supplementary Linux boot gap tests

[//]: # (boot-gap-tests:start)
All pass: `True`; rows: 11.

| Test | Pass | Criteria | rc | steps | traps | pc | wall (s) |
|---|---|---|---:|---:|---:|---|---:|
| smp_short_boot | True | rc=2, stop=MaxSteps, steps=2000000, no panic | 2 | 2000000 | 41 | 8001b1d6 | 0.707 |
| profile_short_boot:base | True | rc=2, stop=MaxSteps, steps=1000000, no panic | 2 | 1000000 | 41 | 8001b14a | 0.32 |
| profile_short_boot:sstc | True | rc=2, stop=MaxSteps, steps=1000000, no panic | 2 | 1000000 | 20 | 8001b14e | 0.316 |
| profile_short_boot:svadu | True | rc=2, stop=MaxSteps, steps=1000000, no panic | 2 | 1000000 | 20 | 8001b7b0 | 0.318 |
| profile_short_boot:aia | True | rc=2, stop=MaxSteps, steps=1000000, no panic | 2 | 1000000 | 0 | 8001b0d2 | 0.316 |
| profile_short_boot:hypervisor | True | rc=2, stop=MaxSteps, steps=1000000, no panic | 2 | 1000000 | 20 | 8001b0ea | 0.342 |
| profile_short_boot:hypervisor-aia | True | rc=2, stop=MaxSteps, steps=1000000, no panic | 2 | 1000000 | 0 | 8001b1f6 | 0.343 |
| profile_short_boot:rvv | True | rc=2, stop=MaxSteps, steps=1000000, no panic | 2 | 1000000 | 20 | 8001b7de | 0.302 |
| profile_short_boot:rvv-fp | True | rc=2, stop=MaxSteps, steps=1000000, no panic | 2 | 1000000 | 20 | 8001b350 | 0.315 |
| checkpoint_split_resume | True | split rc=0; resumed steps/traps/pc equal uninterrupted 2M-step run | 2 | 2000000 | 41 | 8001b18a | 0.679 |
| dump_sampling | True | rc=2, steps=2000000, dump decode lines > 0 | 2 | 2000000 | 41 | 8001b18a | 1.19 |
[//]: # (boot-gap-tests:end)

Timing options on `boot` are not supported; the timing ELF matrix covers them in
[option-matrix.md](option-matrix.md). Initrd boot additions (`simd` rvv-fp Linux
workload, `smp` 2-hart Linux workload, `simt` virt-simt-1g Linux SIMT workload,
`crypto-zk` crypto Linux scalar-crypto workload) match their gates and host-walk
baselines; see [baseline.md](baseline.md#r2-workload-and-option-additions-host-walk-time).
