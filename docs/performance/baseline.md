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
replaces the per-workload rows for the 16 default manifest workloads (ext4-rootfs and
initrd entries; opt-in `distro` excluded); the four core configs are shown in the
generated block below, and earlier leaf ablations are summarized in
[option-matrix.md](option-matrix.md).

[//]: # (perf-baseline:start)
Groups: 64, raw runs: 192, consistent: True

Purpose: same-host Linux workload baseline; compare candidate captures only on
the same host/build (wall time is not a cross-host absolute claim).

| workload | config | reps | wall mean (s) | stdev (s) | steps | traps | checksum |
|---|---|---|---|---||---:|---:|---|
| base | native+state | 3 | 31.1823 | 0.0815 | 185464406 | 98611 | - |
| base | reference+timing | 3 | 33.7350 | 0.0785 | 185464406 | 98611 | - |
| base | relaxed+state | 3 | 33.7410 | 0.1222 | 185464406 | 98611 | - |
| base | semantic+timing | 3 | 33.3107 | 0.0740 | 185464406 | 98611 | - |
| cmo | native+state | 3 | 29.4203 | 0.0838 | 175339194 | 93384 | 0x5d71c9b6cdb11f65 |
| cmo | reference+timing | 3 | 31.8057 | 0.0487 | 175339194 | 93384 | 0x5d71c9b6cdb11f65 |
| cmo | relaxed+state | 3 | 31.7937 | 0.1108 | 175339194 | 93384 | 0x5d71c9b6cdb11f65 |
| cmo | semantic+timing | 3 | 31.4393 | 0.0450 | 175339194 | 93384 | 0x5d71c9b6cdb11f65 |
| crypto | native+state | 3 | 34.1763 | 0.0376 | 212653920 | 105897 | 0x7180a0650a6d83a0 |
| crypto | reference+timing | 3 | 37.0263 | 0.1006 | 212653920 | 105897 | 0x7180a0650a6d83a0 |
| crypto | relaxed+state | 3 | 36.7560 | 0.0286 | 212653920 | 105897 | 0x7180a0650a6d83a0 |
| crypto | semantic+timing | 3 | 36.4943 | 0.1063 | 212653920 | 105897 | 0x7180a0650a6d83a0 |
| crypto-zk | native+state | 3 | 29.3483 | 0.0169 | 175514413 | 93715 | 0x23f359187d8849af |
| crypto-zk | reference+timing | 3 | 31.6593 | 0.0373 | 175514413 | 93715 | 0x23f359187d8849af |
| crypto-zk | relaxed+state | 3 | 31.6390 | 0.1065 | 175514413 | 93715 | 0x23f359187d8849af |
| crypto-zk | semantic+timing | 3 | 31.2783 | 0.0179 | 175514413 | 93715 | 0x23f359187d8849af |
| isp-conv | native+state | 3 | 34.9740 | 0.0546 | 212511858 | 106137 | 0xe57ec28a8a9c30ff |
| isp-conv | reference+timing | 3 | 37.9110 | 0.0412 | 212511858 | 106137 | 0xe57ec28a8a9c30ff |
| isp-conv | relaxed+state | 3 | 37.7923 | 0.1797 | 212511858 | 106137 | 0xe57ec28a8a9c30ff |
| isp-conv | semantic+timing | 3 | 37.4017 | 0.1172 | 212511858 | 106137 | 0xe57ec28a8a9c30ff |
| kvm-guest | native+state | 3 | 31.9957 | 0.0245 | 176068146 | 5869 | - |
| kvm-guest | reference+timing | 3 | 33.4933 | 0.0535 | 176068146 | 5869 | - |
| kvm-guest | relaxed+state | 3 | 34.3583 | 0.0755 | 176068146 | 5869 | - |
| kvm-guest | semantic+timing | 3 | 34.1560 | 0.0125 | 176068146 | 5869 | - |
| kvm-rtos | native+state | 3 | 32.3617 | 0.0119 | 178222679 | 6926 | 0x8777e048f1c53625 |
| kvm-rtos | reference+timing | 3 | 33.9347 | 0.0283 | 178222679 | 6926 | 0x8777e048f1c53625 |
| kvm-rtos | relaxed+state | 3 | 34.8010 | 0.0381 | 178222679 | 6926 | 0x8777e048f1c53625 |
| kvm-rtos | semantic+timing | 3 | 34.6240 | 0.0299 | 178222679 | 6926 | 0x8777e048f1c53625 |
| kvm-rtos-smp | native+state | 3 | 151.5303 | 0.2466 | 364785579 | 12948 | 0x8777e048f1c53625 |
| kvm-rtos-smp | reference+timing | 3 | 143.5037 | 0.4679 | 364785579 | 12948 | 0x8777e048f1c53625 |
| kvm-rtos-smp | relaxed+state | 3 | 151.9847 | 0.2783 | 364785579 | 12948 | 0x8777e048f1c53625 |
| kvm-rtos-smp | semantic+timing | 3 | 147.8073 | 0.1727 | 364785579 | 12948 | 0x8777e048f1c53625 |
| kvm-smp | native+state | 3 | 149.9173 | 0.0819 | 361478762 | 12079 | - |
| kvm-smp | reference+timing | 3 | 141.8127 | 0.6176 | 361478762 | 12079 | - |
| kvm-smp | relaxed+state | 3 | 150.3863 | 0.1189 | 361478762 | 12079 | - |
| kvm-smp | semantic+timing | 3 | 146.0567 | 0.3398 | 361478762 | 12079 | - |
| llama2-int8 | native+state | 3 | 32.1483 | 0.1047 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 |
| llama2-int8 | reference+timing | 3 | 34.8423 | 0.0664 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 |
| llama2-int8 | relaxed+state | 3 | 34.6453 | 0.0360 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 |
| llama2-int8 | semantic+timing | 3 | 34.3830 | 0.0329 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 |
| llm-ops | native+state | 3 | 36.9517 | 0.0627 | 226736326 | 109991 | 0x99553b53b99c5f1a |
| llm-ops | reference+timing | 3 | 39.7890 | 0.1726 | 226736326 | 109991 | 0x99553b53b99c5f1a |
| llm-ops | relaxed+state | 3 | 39.4893 | 0.0317 | 226736326 | 109991 | 0x99553b53b99c5f1a |
| llm-ops | semantic+timing | 3 | 39.2370 | 0.0167 | 226736326 | 109991 | 0x99553b53b99c5f1a |
| realdata | native+state | 3 | 29.3577 | 0.0974 | 175713234 | 94293 | 0x5114d974e525314d |
| realdata | reference+timing | 3 | 31.9297 | 0.0906 | 175713234 | 94293 | 0x5114d974e525314d |
| realdata | relaxed+state | 3 | 31.6603 | 0.1438 | 175713234 | 94293 | 0x5114d974e525314d |
| realdata | semantic+timing | 3 | 31.3897 | 0.0367 | 175713234 | 94293 | 0x5114d974e525314d |
| simd | native+state | 3 | 23.5760 | 0.0300 | 129978434 | 5463 | 0x58e40c46c2b1a7ad |
| simd | reference+timing | 3 | 24.5353 | 0.1625 | 129978434 | 5463 | 0x58e40c46c2b1a7ad |
| simd | relaxed+state | 3 | 25.3233 | 0.0844 | 129978434 | 5463 | 0x58e40c46c2b1a7ad |
| simd | semantic+timing | 3 | 25.1343 | 0.0514 | 129978434 | 5463 | 0x58e40c46c2b1a7ad |
| simt | native+state | 3 | 39.8423 | 0.0593 | 152425031 | 5489 | 0x8b074d42bb9d49d9 |
| simt | reference+timing | 3 | 41.0957 | 0.3181 | 152425031 | 5489 | 0x8b074d42bb9d49d9 |
| simt | relaxed+state | 3 | 41.8713 | 0.1005 | 152425031 | 5489 | 0x8b074d42bb9d49d9 |
| simt | semantic+timing | 3 | 41.5840 | 0.0702 | 152425031 | 5489 | 0x8b074d42bb9d49d9 |
| smp | native+state | 3 | 151.6460 | 0.5236 | 373035597 | 175991 | 0xefc2e98f9a8e71e9 |
| smp | reference+timing | 3 | 142.7783 | 0.3216 | 373035597 | 175991 | 0xefc2e98f9a8e71e9 |
| smp | relaxed+state | 3 | 151.8037 | 0.4187 | 373035597 | 175991 | 0xefc2e98f9a8e71e9 |
| smp | semantic+timing | 3 | 147.4990 | 0.3363 | 373035597 | 175991 | 0xefc2e98f9a8e71e9 |
| stack | native+state | 3 | 30.8567 | 0.1242 | 185279921 | 97359 | 0xf3342c6e178c02c6 |
| stack | reference+timing | 3 | 33.5737 | 0.0576 | 185279921 | 97359 | 0xf3342c6e178c02c6 |
| stack | relaxed+state | 3 | 33.3887 | 0.0753 | 185279921 | 97359 | 0xf3342c6e178c02c6 |
| stack | semantic+timing | 3 | 33.2213 | 0.0582 | 185279921 | 97359 | 0xf3342c6e178c02c6 |
[//]: # (perf-baseline:end)

## Initrd workload and option additions (host walk time)

The initrd workloads were captured with the same three configs and 3-rep protocol
(raw JSON in gitignored `evidence/log/perf/r2-baseline.json` and `r2-crypto-zk-baseline.json`);
all 36 runs were consistent and matched the frozen QEMU 11.1.3 marker/checksum oracles
(SIMT: SIMD-only oracle plus pinned golden `LINUX_SIMT_OK`).

| Workload | Board/profile | Config | Reps | Wall mean (s) | Stdev (s) | Steps | Traps | Checksum |
|---|---|---|---|---:|---:|---:|---:|---|
| simd | virt / rvv-fp | reference+timing | 3 | 87.5203 | 0.0552 | 129978434 | 5463 | 0x58e40c46c2b1a7ad |
| simd | virt / rvv-fp | semantic+timing | 3 | 81.0603 | 0.0887 | 129978434 | 5463 | 0x58e40c46c2b1a7ad |
| simd | virt / rvv-fp | relaxed+state | 3 | 82.4750 | 0.6677 | 129978434 | 5463 | 0x58e40c46c2b1a7ad |
| smp | virt / base, 2 harts | reference+timing | 3 | 232.0680 | 1.4525 | 373035597 | 175991 | 0xefc2e98f9a8e71e9 |
| smp | virt / base, 2 harts | semantic+timing | 3 | 244.9720 | 0.5892 | 373035597 | 175991 | 0xefc2e98f9a8e71e9 |
| smp | virt / base, 2 harts | relaxed+state | 3 | 249.1567 | 0.5566 | 373035597 | 175991 | 0xefc2e98f9a8e71e9 |
| simt | virt-simt-1g / rvv | reference+timing | 3 | 110.1527 | 0.4951 | 152425031 | 5489 | 0x8b074d42bb9d49d9 |
| simt | virt-simt-1g / rvv | semantic+timing | 3 | 100.8333 | 0.0418 | 152425031 | 5489 | 0x8b074d42bb9d49d9 |
| simt | virt-simt-1g / rvv | relaxed+state | 3 | 101.8547 | 0.3129 | 152425031 | 5489 | 0x8b074d42bb9d49d9 |
| crypto-zk | virt / crypto | reference+timing | 3 | 113.6307 | 0.1147 | 175514413 | 93715 | 0x23f359187d8849af |
| crypto-zk | virt / crypto | semantic+timing | 3 | 106.2313 | 0.2689 | 175514413 | 93715 | 0x23f359187d8849af |
| crypto-zk | virt / crypto | relaxed+state | 3 | 107.2617 | 0.2913 | 175514413 | 93715 | 0x23f359187d8849af |

New timing option host walk times (3 reps, 200k dispatches; 36/36 runs consistent; full
table in gitignored `evidence/log/perf/r2-option-timing.md`):

| Program | default wall (s) | hazard-store-forward | queue-mshr-1 | tlb-8x4k-walk20 |
|---|---:|---:|---:|---:|
| mem_loop | 0.4027 | 0.4091 | 0.5177 | 0.4062 |
| tlb_scan | 0.3861 | 0.3862 | 0.5276 | 0.4379 |
| working_set | 0.3116 | 0.3146 | 0.4434 | 0.3110 |

RVV vector benchmark and bare-metal fuzzy/stress option host walk times live in [vector-timing.md](vector-timing.md) and [fuzz-stress.md](fuzz-stress.md).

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
