# R1 timing closure record (TIM-01, TIM-02)

Date: 2026-12-27. Scope: R1 open rows TIM-01 (ROB and decoupled queue local timing) and
TIM-02 (GEM5 pipeline reference harness); TIM-03/TIM-04/TIM-05 stay Deferred on their
triggers. No functional hart, ISA, or guest-visible behavior changed.

## TIM-01 — decoupled queue and ROB local timing

- Config: `TimingConfig::queue: Option<QueueConfig>` (default `None`) with typed
  `QueueConfig { command_queue, uop_queue, reservation_stations, rob_depth, issue_width,
  scoreboard, memory_latency_hook, classes: OpClassesConfig }` and `OpClass` table
  (alu, mul_div, load, store, atomic, control, float, vector, system). `TimingConfig::validate`
  rejects zero/oversized capacities, issue width, class latency/throughput/uops, and memory
  hooks.
- Model: `timing/model/queue.rs` runs only when `queue` is set and attaches
  `TimingReport::queue: Option<QueueReport>`; the 5-stage fields are computed on the
  unchanged code path. Structures: CQ (commands), UQ (uops), RS (uops), ROB (commands,
  one in-order retirement per cycle); single-outstanding fetch with I-cache latency;
  in-order issue with per-class throughput and issue width; optional X/F scoreboard with
  youngest-writer completion; memory-latency hook on the final uop of data-access commands
  (cache hierarchy latency + hook); redirecting control commands hold fetch until retire
  plus the pipeline redirect penalty; trap steps drain the ROB, charge fetch latency, and
  hold fetch for the EX trap penalty plus that allowance. Occupancy peaks and stall
  counters are reported per model.
- CLI: `simir timing --queue` plus `--cq-depth`, `--uq-depth`, `--rs-depth`, `--rob-depth`,
  `--issue-width`, `--no-scoreboard`, `--memory-hook` (knobs require `--queue`);
  `--print-config` adds `queue` and resolved queue parameters; the report adds `queue:`,
  `queue-stalls:`, `queue-occupancy:`, `queue-cache:` lines when enabled.
- Validation: timing UTs 20 -> 32 (hand-derived two-command cycles, issue width/throughput
  bounds, scoreboard chain on/off, branch redirect penalty, trap drain, memory hook and
  device bypass, bounded-queue backpressure, determinism/reuse, classification, config
  validation); simctl CLI/print-config tests added and updated (`config_doctor`).
- Evidence rows: `tools/perf/option_matrix.py timing` now records six `queue-*` configs
  alongside the 15 existing configs. Capture 3 reps x 21 configs x 4 tiny guests = 252 runs,
  all consistent; the 60 pre-queue rows match the previous capture exactly and every queue
  config keeps the 5-stage row identical to `default`. Queue rows are pinned in
  `docs/performance/option-matrix.md` (queue cycles, occupancy peaks, hook/scoreboard
  effects; memory-hook-50 adds 50 cycles per memory command, `--no-scoreboard` removes
  1,024 wait cycles on `working_set`, `queue-rob4`/`queue-rs2` cap ROB/RS peaks).

## TIM-02 — GEM5 pipeline reference harness

- G1 adapter: `tools/gem5/trace_adapter.py` consumes `--events-out` text traces and emits a
  deterministic SE replay ELF (committed instruction bytes at trace PCs plus memory image
  from load/store values) and `trace_summary.json`; accelerator-domain lines are ignored
  and trap steps fail closed (exit 2).
- G2 pinned harness: `tools/gem5/gem5_pinned.py` (gem5 v26.0.0.0 RISC-V SE,
  `RiscvTimingSimpleCPU` 1 GHz, L1I/L1D 32 KiB 8-way, L2 256 KiB 4-way with gem5 default
  cache policies, DDR3-1600 2 GiB, `schedule_max_insts`) and
  `tools/gem5/gem5_harness.py` located by `SIM_GEM5` or PATH. Absent GEM5 prints
  `[gem5] SKIP` and exits 0; `scripts/check-gem5.sh` is the optional gate.
- G3 comparison + G4 feedback: reports record simIR timing rows, GEM5 stats rows resolved
  through pinned stat keys, per-row deltas, GEM5 stat keys, provenance (trace/replay/ELF/
  pinned-config sha256, simIR and GEM5 versions, bounds, host), and a calibration feedback
  JSON with `runtime_inference: false`.
- Real reference capture: GEM5 v26.0.0.0 was built on the same host from the v26.0.0.0
  tarball (RISC-V SE); 50,000-instruction traces of the three tiny guests replay with
  exact instruction-count match: `spin` simIR 0.4994 vs GEM5 0.9984 IPC (+99.92%),
  `mem_loop` 0.6644 vs 0.6654 (+0.15%), `working_set` 0.1838 vs 0.9077 (+393.85%). The rows
  and readings are pinned in `docs/performance/gem5-reference.md`; cache deltas reflect
  gem5's default stride prefetcher (simIR has none) and control-heavy deltas reflect the
  simIR trace-sequential redirect rule.
- Hermetic tests: `tools/gem5/test_gem5_harness.py` uses deterministic fake `simir`/`gem5`
  stubs for adapter determinism, trap/malformed rejection, clean SKIP, report deltas,
  provenance hashes, feedback, and replay determinism; registered in `scripts/check.sh`.
  Absent-GEM5 path verified directly (`scripts/check-gem5.sh` SKIP, exit 0).

## Gate and documentation

- Docs updated: `docs/dev/isa-ir.md` §7/§8/§9, `docs/dev/data-structures.md` §8,
  `docs/dev/cli-config-testing.md` §2/§7 (tests 594 -> 607), `docs/dev/architecture.md`
  §7/§12, `docs/ISA.md` §6, `docs/GLOSSARY.md`, `docs/performance/option-matrix.md`,
  `docs/performance/gem5-reference.md` (new), `docs/performance/README.md`,
  `docs/performance/selection-guide.md`, `docs/README.md`, `docs/ISSUES.md` (TIM-01/TIM-02
  moved to covered capabilities), `TODO.md` (R1 completed, R2 next), KB eval questions
  added-218/added-219.
- `scripts/check.sh` passes: fmt, clippy (warnings denied), docs gate and self-tests,
  perf/gem5 harness tests, workspace tests (607 unit + 62 integration), KB ingest/tests,
  KB eval 141/141.
- Residual: TIM-03/TIM-04/TIM-05 remain Deferred (prerequisites met, enter on selection);
  GEM5 comparison stays delta-only and is not a cycle oracle.
