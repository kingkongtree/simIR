# 0040 — Two-axis accuracy × speed acceleration model and leaf tuning

Date: 2026-12-27. Status: accepted and implemented as PERF-08 N1–N2. Supersedes the
single-axis tier vocabulary of ADR 0027 and the L2/L3 split in ADRs 0028/0031–0034; the
legacy `--perf-tier default|semantic|fast` names stay as aliases.

## Context
- Acceleration was exposed as one ordered axis (`default` < `semantic` < `fast`), which
  conflated two independent questions: what observation accuracy the caller needs
  (`timing`, `events`, `state`) and how much host speed may be traded for it
  (`reference`, `semantic`, `relaxed`, `native`).
- ADR 0027's relaxed tier rejected checkpoint and debugger surfaces wholesale. PERF-08
  N2 requires a cadence-independence audit so relaxed keeps checkpoint and gdb (state
  accuracy) while still rejecting timing and trace surfaces.
- Callers also need to tune individual leaves (`--accel`/`--no-accel`/`--accel-list`)
  without learning tier numbers, and a leaf whose minimum speed exceeds the chosen speed
  must raise speed (lowering accuracy when required) with a notice.

## Decision
1. **Two axes as words.** `--accuracy timing|events|state` (strongest first) and
   `--speed reference|semantic|relaxed|native` (fastest last). Accuracy floors:
   `timing` = timing model + full trace, `events` = deterministic event order + trace +
   checkpoint identity, `state` = architectural state + final output. Speed words map to
   leaf sets: `reference` none, `semantic` the five bit-exact leaves
   (`ram-page-cache`, `irq-cache`, `effects-fusion`, `direct-memory`, `hostsimd`),
   `relaxed` adds `wfi-idle-fast-forward` and `parallel-batch`. `native` is unavailable:
   `dbt` and `intra-machine-mt` remain spike-gated by ADR 0029 and fail closed.
2. **Resolution rules.** Omitted flags resolve to `reference` + `timing` (byte-identical
   L1 default). Given only accuracy, speed is the fastest preserving it (`timing`/`events`
   → `semantic`, `state` → `relaxed`); given only speed, accuracy is the strongest it
   supports (`reference`/`semantic` → `timing`, `relaxed` → `state`). Impossible pairs
   (`timing`/`events` with `relaxed` or `native`) fail with the reason. The legacy
   `--perf-tier` aliases map `default` → reference+timing, `semantic` → semantic+timing,
   `fast` → relaxed+state and cannot be mixed with the new flags.
3. **Leaves and notices.** `--accel LEAF` / `--no-accel LEAF` are repeatable;
   `--accel-list` prints the registry. A leaf whose minimum speed exceeds the current
   speed raises speed and, if necessary, lowers accuracy to the strongest supported with a
   stderr notice; the surface check then runs against the resolved accuracy. Enabled
   leaves live in `machine::AccelLeaves`; `PerfTier` remains sugar over that mask.
4. **Surface binding classes.** Each command declares its required accuracy: `timing` =
   `timing`; `run` with `--rvfi-out`/`--events-out` = `events`; `run`/`boot`/`debug gdb` =
   `state` (checkpoints and debugger stepping are state surfaces). A resolved accuracy
   below the surface fails closed with the surface name. `--print-config` reports
   `accuracy`, `speed`, `leaves` and `surfaces`.
5. **Cadence-independence audit (N2).** Relaxed cadence only batches platform ticks and
   skips tight `wfi; j wfi` pairs; checkpoint state remains sufficient for split/resume
   and cross-tier restore. `Machine`/`SmpMachine` save/restore no longer reject relaxed;
   the audit tests prove relaxed checkpoint split/resume matches uninterrupted and
   reference architectural state (registers, pc, traps), and that the debugger
   `step`/`step_hart` path never fast-forwards under relaxed. Relaxed still rejects
   `timing` and trace (`events`) surfaces. Reference and semantic contracts are byte
   unchanged (checkpoint bytes, event/trace identity).

## Alternatives rejected
- **Keeping the ordered tier as the only interface:** hides the accuracy/speed trade and
  blocks leaf-level tuning.
- **Rejecting checkpoint/debug under relaxed (ADR 0027 rule):** unnecessary once split/
  resume is proven state-identical; relaxed keeps state-bound surfaces.
- **Making native speed a selectable word:** native leaves remain spike-gated (ADR 0029);
  the word exists only to fail closed with the reason.

## Consequences
- CLI usage and `--print-config` expose the two-axis model; legacy `--perf-tier` keeps
  working as an alias.
- Relaxed checkpoint and debug gdb are accepted; `timing`/trace still require reference or
  semantic speed.
- Leaf-specific equivalence and cadence-audit tests live in
  `machine/tests/accel_leaves.rs`; the workload baseline uses the new model (WORK-01 W1–W2,
  R2).
