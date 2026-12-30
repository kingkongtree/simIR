# Acceleration option selection guide

This guide is derived from the 3-repetition controlled matrices in
[option-matrix.md](option-matrix.md): tiny bare-metal compute/idle guests (`run` and
`timing`) and the real Linux workload set (`boot`). Use the scenario class first, then the
per-workload notes. All options are CLI-only and resolve through `--accuracy` and `--speed`
([dev/cli-config-testing.md §1](../dev/cli-config-testing.md#two-axis-acceleration)); `--accel LEAF` / `--no-accel LEAF` tune
individual leaves.

## Scenario 1 — Real Linux boot and workload runs

Observed on all 16 default Linux manifest workloads in the refreshed 2026-12-30
3-repetition baseline (`baseline.md`; opt-in `distro` excluded). On `base` (185,464,406
steps, 98,611 traps, same marker), `reference+timing` dropped from the 173.06 s documented
baseline to 33.735 s, `semantic+timing` measured 33.311 s, and gated `native+state`
measured 31.182 s (1.082x faster than reference, 1.068x faster than semantic). Across
the 13 non-SMP rows `native+state` was fastest at 1.031–1.088x reference; the most complex
`kvm-guest` row was 31.996 s native versus 33.493 s reference (1.047x). The three SMP rows
(`smp`, `kvm-smp`, `kvm-rtos-smp`) keep reference fastest: the cooperative SMP path stays
canonical and native measures 0.942–0.947x of reference. Steps/traps/checksums matched
where present. Earlier eight-workload leaf ablations predate the harness refresh;
`irq-cache` now caches stable pending selection, `ram-page-cache` is a lazy-derived line
cache, and `direct-memory` is gated to shared-RAM boards.
Choose by accuracy need:

| Need | Recommended flags | Why / pitfall |
|---|---|---|
| Bit-exact timing, trace, or dump evidence; default real-Linux boot | `--accuracy timing --speed reference` | Fastest or tied Linux boot row and full timing model; `--dump` requires events accuracy (or higher) and single-hart boot. |
| Deterministic event order / checkpoint identity | `--accuracy events --speed semantic` | Semantic leaves are bit-exact and preserve event order; refreshed `base` measured 1.011x faster than reference, while the earlier eight-workload matrix showed 0.5–12.1% slower; measure before switching on other workloads. `--dump`/`--events-out` need events. |
| Fastest state-only batch/checkpoint runs | `--accuracy state --speed native` | Relaxed/native reject timing/trace/dump; `native+state` measured 31.182 s on Linux `base` (1.082x reference) in the refreshed baseline; avoid it on SMP rows where reference is 1.056–1.062x faster. |
| Most complex KVM/hypervisor-aia boot | `--accuracy state --speed native` for fastest; `reference+timing` for the standardized timing baseline | `kvm-guest` uses `hypervisor-aia`; refreshed `kvm-guest` was 31.996 s native versus 33.493 s reference (1.047x), with identical steps/traps/pc. |

Pitfalls: `--accuracy timing`/`events` with `--speed relaxed`/`native` fails closed;
`native` is available as a gated state-only lowered-block leaf (ADR 0059), while
`intra-machine-mt` remains unavailable (ADR 0060); `--dump` is single-hart only; relaxed
cadence can change step counts on WFI-idle loops, so compare guest
checksums/markers, not steps, when relaxed is used on an idle workload; do not assume
semantic leaves speed up Linux boot—measure on the same host and workload first; the
2026-12-30 refreshed capture covers all 16 default manifest workloads and four configs,
while SMP rows favor reference; WFI idle/deadline fast-forward clamps to ACLINT/RTC/Sstc
deadlines and skips parked cooperative SMP slots, improving idle rows (`wfi_idle` 2M steps
1.501 ms to 0.128 ms; 4-hart 0.018 ms to 0.008 ms).

## Scenario 2 — Compute-bound bare-metal / unit workloads

From the 3-rep `run` matrix (2M dispatches, 4 tiny guests; see
[option-matrix.md](option-matrix.md)):

- **Default deterministic work**: `--accuracy timing --speed reference`.
- **Bit-exact speedup for ALU/load-store loops**: `--accuracy timing --speed semantic`
  gave 1.24x on `spin`, 1.38x on `mem_loop`, 1.27x on `working_set`, and 1.22x on
  `wfi_idle` versus `reference+timing` (mean wall time).
- **Speed-over-determinism batch**: `--accuracy state --speed relaxed` adds WFI/idle
  fast-forward: `wfi_idle` drops from 0.936 s to 0.037 s (about 25x); non-idle guests gain
  only the semantic leaves (about 1.25–1.31x).
- **Leaf guidance**: `ram-page-cache` and `irq-cache` account for most of the semantic
  gain on these tiny guests (removing either raises wall time by ~9–26% depending on the
  guest); `effects-fusion` shows a clear gain on `mem_loop` (~13%) and `working_set` (~5%);
  `direct-memory` and `hostsimd` are neutral/noisy on scalar tiny guests and should be
  judged on their target domains (bulk shared-RAM transfers, RVV/accel kernels).
- **Anomaly note**: ablation rows on sub-second tiny guests have 5–10% host noise; a few
  ablations (`no-direct-memory` on `spin`, `no-hostsimd` on `spin`/`mem_loop`) measured
  faster than the full semantic row. Treat those as neutral rather than a speedup claim;
  the deterministic counters and guest results were identical on every row.

## Scenario 3 — Timing-model exploration

The `timing` matrix (`--max-steps 200000`, 3 reps) shows the timing options that change
cycles while keeping instructions/traps identical:

- `--branch-resolve id` reduces cycles on the branch-heavy `spin` loop by 25.0%
  (400,130 -> 300,131 cycles), on `mem_loop` by 16.7% (300,258 -> 250,259), and on
  `working_set` by 26.7% (721,972 -> 529,148).
- `--no-forwarding` penalizes load-use `mem_loop` by 33% (300,258 -> 400,260 cycles);
  `spin` is unchanged because it has no load-use dependency.
- `--l1-latency 2` doubles cycles on `spin`/`mem_loop`/`wfi_idle` (400,130 -> 600,130;
  300,258 -> 600,256) and raises `working_set` from 721,972 to 922,996.
- `--memory-latency 200` raises `working_set` cycles from 721,972 to 824,472 (+14%);
  `--l2-latency 16` adds ~8k cycles on `working_set`; `--line-bytes 128` lowers
  `working_set` cycles from 721,972 to 656,436 (-9%).
- Cache size/line options that do not change the working set reuse pattern
  (`l1i-8k`, `l1d-8k`, `l2-64k`, `line-bytes 32`) are neutral on these guests; choose
  them only for capacity/line-size experiments with a matching working set.
- Wall time of the timing command tracks host cost, not modeled cycles; use the printed
  `cycles/ipc/cpi` and stall counters for timing conclusions.
- `--queue` adds the decoupled queue/ROB sub-model rows (`queue:`, `queue-stalls:`,
  `queue-occupancy:`, `queue-cache:`) without changing the 5-stage lines. Use
  `--memory-hook 50` to see memory-command sensitivity, `--no-scoreboard` to isolate
  register-dependency waits (`working_set` 1,502,485 -> 1,501,461 cycles), and
  `--rob-depth`/`--rs-depth` to bound occupancy peaks; the model issues in order and
  retires one command per cycle, so branch-heavy loops stay redirect-bound.

## Scenario 4 — Debugging, evidence, and checkpoints

- Use `--dump FILE --dump-layer ir,dialect --dump-category decode,csr,memory,device,trap
  --dump-sample N` with `--accuracy events --speed reference` for sampled evidence on
  `run`, `timing`, or single-hart `boot`; keep the run log beside the dump log. Disabled
  runs keep the plain fast path.
- Checkpoint/resume and GDB require state accuracy (`--accuracy state`); relaxed is
  accepted after the cadence-independence audit but rejects timing/trace/dump.
- Refreshed Linux `base` checkpoint evidence (native+state, 2026-12-30): cold full boot
  31.10 s; 150M-step checkpoint saves 83,553,603 bytes in 0.631 s; resume restores
  83,553,603 bytes in 0.527 s and reaches `SIMIR_BOOT_OK` in 7.28 s including a final
  84,852,083-byte save, with steps/traps/pc identical to uninterrupted cold boot
  (`evidence/log/d0-linux-ckpt/run.log`).
- `parallel-batch` is only used by the independent-machine API (`machine::run_parallel`),
  not by single-machine CLI commands; do not expect a CLI speedup from enabling it.
- For regression tracking, compare same-host baseline captures from
  [baseline.md](baseline.md) and the four standardized boot dimensions in
  [boot-baselines.md](boot-baselines.md); the 10% same-host wall budget is the
  default pass threshold. Every perf run also refreshes workload coverage in
  [ISA.md §8](../ISA.md#8-workload-coverage-and-uncovered-items) and
  [ISSUES.md](../ISSUES.md); see [README.md](README.md).
