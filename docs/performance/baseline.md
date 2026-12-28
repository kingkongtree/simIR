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
replaces the per-workload rows for all manifest workloads (ext4-rootfs and initrd
entries); the complete 14-config matrix is the generated block below, and its curated
summary is in [option-matrix.md](option-matrix.md).

[//]: # (perf-baseline:start)
Groups: 112, raw runs: 336, consistent: True

Purpose: same-host Linux workload baseline; compare candidate captures only on
the same host/build (wall time is not a cross-host absolute claim).

| workload | config | reps | wall mean (s) | stdev (s) | steps | traps | checksum |
|---|---|---|---|---||---:|---:|---|
| base | reference+events | 3 | 173.3207 | 0.1255 | 185464406 | 98611 | - |
| base | reference+state | 3 | 173.5107 | 0.5246 | 185464406 | 98611 | - |
| base | reference+timing | 3 | 173.0573 | 0.5143 | 185464406 | 98611 | - |
| base | relaxed+state | 3 | 178.4363 | 2.1771 | 185464406 | 98611 | - |
| base | relaxed-state-no-parallel-batch | 3 | 178.4123 | 1.2660 | 185464406 | 98611 | - |
| base | relaxed-state-no-wfi-idle | 3 | 177.3893 | 1.1139 | 185464406 | 98611 | - |
| base | semantic+events | 3 | 175.9597 | 0.3781 | 185464406 | 98611 | - |
| base | semantic+state | 3 | 176.3840 | 0.8751 | 185464406 | 98611 | - |
| base | semantic+timing | 3 | 177.3983 | 2.1053 | 185464406 | 98611 | - |
| base | semantic-timing-no-direct-memory | 3 | 174.9117 | 0.4962 | 185464406 | 98611 | - |
| base | semantic-timing-no-effects-fusion | 3 | 176.2357 | 0.6146 | 185464406 | 98611 | - |
| base | semantic-timing-no-hostsimd | 3 | 176.9507 | 1.7551 | 185464406 | 98611 | - |
| base | semantic-timing-no-irq-cache | 3 | 171.1150 | 0.4063 | 185464406 | 98611 | - |
| base | semantic-timing-no-ram-page-cache | 3 | 178.9040 | 1.1628 | 185464406 | 98611 | - |
| crypto | reference+events | 3 | 197.5800 | 0.3267 | 212653920 | 105897 | 0x7180a0650a6d83a0 |
| crypto | reference+state | 3 | 197.7217 | 0.2010 | 212653920 | 105897 | 0x7180a0650a6d83a0 |
| crypto | reference+timing | 3 | 197.6910 | 0.4308 | 212653920 | 105897 | 0x7180a0650a6d83a0 |
| crypto | relaxed+state | 3 | 202.3463 | 1.3265 | 212653920 | 105897 | 0x7180a0650a6d83a0 |
| crypto | relaxed-state-no-parallel-batch | 3 | 201.3673 | 0.8531 | 212653920 | 105897 | 0x7180a0650a6d83a0 |
| crypto | relaxed-state-no-wfi-idle | 3 | 200.6713 | 0.7583 | 212653920 | 105897 | 0x7180a0650a6d83a0 |
| crypto | semantic+events | 3 | 202.0363 | 2.5232 | 212653920 | 105897 | 0x7180a0650a6d83a0 |
| crypto | semantic+state | 3 | 200.3200 | 2.0292 | 212653920 | 105897 | 0x7180a0650a6d83a0 |
| crypto | semantic+timing | 3 | 202.1630 | 4.9194 | 212653920 | 105897 | 0x7180a0650a6d83a0 |
| crypto | semantic-timing-no-direct-memory | 3 | 199.9313 | 0.6732 | 212653920 | 105897 | 0x7180a0650a6d83a0 |
| crypto | semantic-timing-no-effects-fusion | 3 | 200.6097 | 1.1168 | 212653920 | 105897 | 0x7180a0650a6d83a0 |
| crypto | semantic-timing-no-hostsimd | 3 | 200.2820 | 0.6438 | 212653920 | 105897 | 0x7180a0650a6d83a0 |
| crypto | semantic-timing-no-irq-cache | 3 | 195.0920 | 1.1090 | 212653920 | 105897 | 0x7180a0650a6d83a0 |
| crypto | semantic-timing-no-ram-page-cache | 3 | 204.9413 | 1.1118 | 212653920 | 105897 | 0x7180a0650a6d83a0 |
| isp-conv | reference+events | 3 | 200.4517 | 0.4352 | 212511858 | 106137 | 0xe57ec28a8a9c30ff |
| isp-conv | reference+state | 3 | 200.2203 | 0.3277 | 212511858 | 106137 | 0xe57ec28a8a9c30ff |
| isp-conv | reference+timing | 3 | 200.2537 | 0.4578 | 212511858 | 106137 | 0xe57ec28a8a9c30ff |
| isp-conv | relaxed+state | 3 | 204.2820 | 0.6625 | 212511858 | 106137 | 0xe57ec28a8a9c30ff |
| isp-conv | relaxed-state-no-parallel-batch | 3 | 205.3570 | 0.1412 | 212511858 | 106137 | 0xe57ec28a8a9c30ff |
| isp-conv | relaxed-state-no-wfi-idle | 3 | 203.3553 | 0.3082 | 212511858 | 106137 | 0xe57ec28a8a9c30ff |
| isp-conv | semantic+events | 3 | 204.7300 | 1.7088 | 212511858 | 106137 | 0xe57ec28a8a9c30ff |
| isp-conv | semantic+state | 3 | 205.1473 | 1.7339 | 212511858 | 106137 | 0xe57ec28a8a9c30ff |
| isp-conv | semantic+timing | 3 | 205.4080 | 4.1216 | 212511858 | 106137 | 0xe57ec28a8a9c30ff |
| isp-conv | semantic-timing-no-direct-memory | 3 | 204.1790 | 1.0478 | 212511858 | 106137 | 0xe57ec28a8a9c30ff |
| isp-conv | semantic-timing-no-effects-fusion | 3 | 204.2497 | 0.5606 | 212511858 | 106137 | 0xe57ec28a8a9c30ff |
| isp-conv | semantic-timing-no-hostsimd | 3 | 202.9617 | 0.3583 | 212511858 | 106137 | 0xe57ec28a8a9c30ff |
| isp-conv | semantic-timing-no-irq-cache | 3 | 197.5933 | 0.3856 | 212511858 | 106137 | 0xe57ec28a8a9c30ff |
| isp-conv | semantic-timing-no-ram-page-cache | 3 | 207.4813 | 2.2540 | 212511858 | 106137 | 0xe57ec28a8a9c30ff |
| kvm-guest | reference+events | 3 | 192.5810 | 1.7333 | 176068146 | 5869 | - |
| kvm-guest | reference+state | 3 | 192.2733 | 0.7414 | 176068146 | 5869 | - |
| kvm-guest | reference+timing | 3 | 192.1343 | 0.7962 | 176068146 | 5869 | - |
| kvm-guest | relaxed+state | 3 | 192.8353 | 0.9324 | 176068146 | 5869 | - |
| kvm-guest | relaxed-state-no-parallel-batch | 3 | 192.6443 | 0.9835 | 176068146 | 5869 | - |
| kvm-guest | relaxed-state-no-wfi-idle | 3 | 193.7537 | 1.2087 | 176068146 | 5869 | - |
| kvm-guest | semantic+events | 3 | 190.5897 | 0.6215 | 176068146 | 5869 | - |
| kvm-guest | semantic+state | 3 | 191.3250 | 1.2133 | 176068146 | 5869 | - |
| kvm-guest | semantic+timing | 3 | 193.1910 | 2.7866 | 176068146 | 5869 | - |
| kvm-guest | semantic-timing-no-direct-memory | 3 | 190.0277 | 0.4203 | 176068146 | 5869 | - |
| kvm-guest | semantic-timing-no-effects-fusion | 3 | 190.8823 | 1.7461 | 176068146 | 5869 | - |
| kvm-guest | semantic-timing-no-hostsimd | 3 | 193.7610 | 4.5841 | 176068146 | 5869 | - |
| kvm-guest | semantic-timing-no-irq-cache | 3 | 185.8537 | 0.3910 | 176068146 | 5869 | - |
| kvm-guest | semantic-timing-no-ram-page-cache | 3 | 195.7520 | 0.3081 | 176068146 | 5869 | - |
| kvm-smp | reference+events | 3 | 386.1697 | 3.0617 | 361478762 | 12079 | - |
| kvm-smp | reference+state | 3 | 386.1170 | 4.5782 | 361478762 | 12079 | - |
| kvm-smp | reference+timing | 3 | 385.4860 | 2.9014 | 361478762 | 12079 | - |
| kvm-smp | relaxed+state | 3 | 439.2170 | 1.0871 | 361478762 | 12079 | - |
| kvm-smp | relaxed-state-no-parallel-batch | 3 | 440.1670 | 0.8353 | 361478762 | 12079 | - |
| kvm-smp | relaxed-state-no-wfi-idle | 3 | 432.2510 | 2.3568 | 361478762 | 12079 | - |
| kvm-smp | semantic+events | 3 | 434.2177 | 1.9491 | 361478762 | 12079 | - |
| kvm-smp | semantic+state | 3 | 433.8093 | 1.4742 | 361478762 | 12079 | - |
| kvm-smp | semantic+timing | 3 | 432.3107 | 0.5685 | 361478762 | 12079 | - |
| kvm-smp | semantic-timing-no-direct-memory | 3 | 434.4643 | 1.5271 | 361478762 | 12079 | - |
| kvm-smp | semantic-timing-no-effects-fusion | 3 | 435.9227 | 4.0314 | 361478762 | 12079 | - |
| kvm-smp | semantic-timing-no-hostsimd | 3 | 434.2747 | 3.8510 | 361478762 | 12079 | - |
| kvm-smp | semantic-timing-no-irq-cache | 3 | 419.5030 | 2.0718 | 361478762 | 12079 | - |
| kvm-smp | semantic-timing-no-ram-page-cache | 3 | 402.5647 | 3.8229 | 361478762 | 12079 | - |
| llama2-int8 | reference+events | 3 | 181.1683 | 0.3821 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 |
| llama2-int8 | reference+state | 3 | 181.1687 | 0.1929 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 |
| llama2-int8 | reference+timing | 3 | 181.1743 | 0.1447 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 |
| llama2-int8 | relaxed+state | 3 | 185.8003 | 1.1940 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 |
| llama2-int8 | relaxed-state-no-parallel-batch | 3 | 185.7810 | 0.4384 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 |
| llama2-int8 | relaxed-state-no-wfi-idle | 3 | 183.4550 | 0.8156 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 |
| llama2-int8 | semantic+events | 3 | 185.6060 | 2.1346 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 |
| llama2-int8 | semantic+state | 3 | 184.2110 | 0.9480 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 |
| llama2-int8 | semantic+timing | 3 | 185.9860 | 4.4819 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 |
| llama2-int8 | semantic-timing-no-direct-memory | 3 | 184.4140 | 1.3335 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 |
| llama2-int8 | semantic-timing-no-effects-fusion | 3 | 184.5167 | 0.7325 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 |
| llama2-int8 | semantic-timing-no-hostsimd | 3 | 183.9267 | 1.0161 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 |
| llama2-int8 | semantic-timing-no-irq-cache | 3 | 178.4097 | 0.3165 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 |
| llama2-int8 | semantic-timing-no-ram-page-cache | 3 | 186.7910 | 0.2153 | 193772174 | 100026 | 0x0f05a352f0a7d9a1 |
| llm-ops | reference+events | 3 | 213.8473 | 0.4594 | 226736326 | 109991 | 0x99553b53b99c5f1a |
| llm-ops | reference+state | 3 | 214.9070 | 0.9783 | 226736326 | 109991 | 0x99553b53b99c5f1a |
| llm-ops | reference+timing | 3 | 214.4657 | 0.3338 | 226736326 | 109991 | 0x99553b53b99c5f1a |
| llm-ops | relaxed+state | 3 | 219.6583 | 2.1731 | 226736326 | 109991 | 0x99553b53b99c5f1a |
| llm-ops | relaxed-state-no-parallel-batch | 3 | 220.2407 | 1.7653 | 226736326 | 109991 | 0x99553b53b99c5f1a |
| llm-ops | relaxed-state-no-wfi-idle | 3 | 218.0993 | 0.4793 | 226736326 | 109991 | 0x99553b53b99c5f1a |
| llm-ops | semantic+events | 3 | 218.0663 | 1.9172 | 226736326 | 109991 | 0x99553b53b99c5f1a |
| llm-ops | semantic+state | 3 | 218.3890 | 1.0423 | 226736326 | 109991 | 0x99553b53b99c5f1a |
| llm-ops | semantic+timing | 3 | 217.5890 | 0.6677 | 226736326 | 109991 | 0x99553b53b99c5f1a |
| llm-ops | semantic-timing-no-direct-memory | 3 | 218.1690 | 0.2706 | 226736326 | 109991 | 0x99553b53b99c5f1a |
| llm-ops | semantic-timing-no-effects-fusion | 3 | 218.4317 | 0.5027 | 226736326 | 109991 | 0x99553b53b99c5f1a |
| llm-ops | semantic-timing-no-hostsimd | 3 | 218.8910 | 1.9092 | 226736326 | 109991 | 0x99553b53b99c5f1a |
| llm-ops | semantic-timing-no-irq-cache | 3 | 212.5493 | 1.1744 | 226736326 | 109991 | 0x99553b53b99c5f1a |
| llm-ops | semantic-timing-no-ram-page-cache | 3 | 220.6333 | 0.1717 | 226736326 | 109991 | 0x99553b53b99c5f1a |
| stack | reference+events | 3 | 173.3037 | 0.3269 | 185279921 | 97359 | 0xf3342c6e178c02c6 |
| stack | reference+state | 3 | 173.3280 | 0.1481 | 185279921 | 97359 | 0xf3342c6e178c02c6 |
| stack | reference+timing | 3 | 173.9597 | 1.8008 | 185279921 | 97359 | 0xf3342c6e178c02c6 |
| stack | relaxed+state | 3 | 177.3213 | 0.7677 | 185279921 | 97359 | 0xf3342c6e178c02c6 |
| stack | relaxed-state-no-parallel-batch | 3 | 178.4110 | 2.6780 | 185279921 | 97359 | 0xf3342c6e178c02c6 |
| stack | relaxed-state-no-wfi-idle | 3 | 177.7230 | 1.7855 | 185279921 | 97359 | 0xf3342c6e178c02c6 |
| stack | semantic+events | 3 | 175.8487 | 0.3452 | 185279921 | 97359 | 0xf3342c6e178c02c6 |
| stack | semantic+state | 3 | 176.0523 | 1.0640 | 185279921 | 97359 | 0xf3342c6e178c02c6 |
| stack | semantic+timing | 3 | 176.0403 | 0.3341 | 185279921 | 97359 | 0xf3342c6e178c02c6 |
| stack | semantic-timing-no-direct-memory | 3 | 175.8863 | 2.0863 | 185279921 | 97359 | 0xf3342c6e178c02c6 |
| stack | semantic-timing-no-effects-fusion | 3 | 176.9017 | 1.9372 | 185279921 | 97359 | 0xf3342c6e178c02c6 |
| stack | semantic-timing-no-hostsimd | 3 | 177.2797 | 1.3164 | 185279921 | 97359 | 0xf3342c6e178c02c6 |
| stack | semantic-timing-no-irq-cache | 3 | 170.2490 | 0.3416 | 185279921 | 97359 | 0xf3342c6e178c02c6 |
| stack | semantic-timing-no-ram-page-cache | 3 | 178.5903 | 0.6574 | 185279921 | 97359 | 0xf3342c6e178c02c6 |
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
