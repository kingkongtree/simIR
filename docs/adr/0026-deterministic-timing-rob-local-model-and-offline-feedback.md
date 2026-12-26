# 0026 — Deterministic timing/ROB local model and offline-only runtime feedback

Date: 2026-12-26. Status: accepted 2026-12-26 as direction and plan only (no code yet;
staged plan in [docs/notes/timing-rob-plan.md](../notes/timing-rob-plan.md)).
Decision-only like ADR 0018/0025: frozen profiles, oracles, gates, checkpoint payloads
and existing timing rows are untouched; no new Cargo dependency, no `SIMIR_*` switch,
no runtime ML inference.

## Context
- `timing` is a read-only analytical consumer of typed `EventTrace`: 5-stage in-order
  pipeline + LRU cache (`timing/model/pipeline.rs`, `cache.rs`); no ROB, no decoupled
  vector/matrix queueing, no OoO claims (I-034 open). Timing is deterministic by
  construction today.
- Owner asked whether IREE runtime feedback can be used and whether "AI in loop" can
  drive timing/ROB/perf local models; also confirmed profiling of decode/execution/
  memory/vector hotspots is ongoing (input to HOST-ACCEL gate 1).
- ADR 0010/0018 make IREE a Tier 3 read-only reference: never linked or vendored, never
  an oracle/gate; core stays zero-crate and `#![forbid(unsafe_code)]`. IREE HAL/Stream
  observations (profile sinks, `RETAIN_*_METADATA`, dispatch timestamps) are coarse
  dispatch-level data from another device model, not cycle/ROB ground truth.
- `ir::schema::event` already carries typed `CommitEvent` (full `Instruction` +
  `Effects`) and `DomainTag`/`DomainKind::Accelerator` for future accel/op-graph events.

## Decision
1. **Timing extensions are deterministic analytic local models.** A model is a pure
   function `(EventTrace, typed TimingConfig) -> TimingReport`: no host clock, no
   threads, no randomness, no host-float accumulation in model math (integer/exact
   cycle arithmetic where it matters). Same trace + same config produces a bit-identical
   report; determinism is pinned by UTs.
2. **First extension: decoupled vector/matrix/ROB queueing vocabulary in `timing` only.**
   Model shape inspired by Coral NPU structures (command queue -> uop queue ->
   reservation stations -> ROB occupancy, issue/retire latencies, memory-latency
   hooks), parameterized by typed `TimingConfig` fields with validated defaults.
   Functional hart stays synchronous/precise; the in-order 5-stage model and existing
   rows E1..E7 remain valid (a new row/guest needs new evidence, never silent drift).
3. **Measured evidence is primary.** Model parameters come from in-tree microbenchmarks
   and timing guests + PERF rows; the ongoing decode/execution/memory/vector profiling
   is an input, not blocked on this ADR. No performance claim without a measured
   profile record.
4. **IREE runtime feedback is an offline Tier 3 reference dataset only.** It may be
   read as exported text/JSON/traces kept in gitignored `.stage/` or `evidence/log/`
   (provenance + version pinned in the calibration record); never linked/embedded,
   never a gate or oracle; absent data SKIPs without blocking default gates.
5. **"AI in loop" is offline-only calibration.** Candidate parameter search / fitting
   runs outside the repo; candidates are scored by deterministic replay and
   microbenchmarks; only static typed parameters plus a pinned provenance record
   (dataset, seed, weights/model version, evaluation command) enter the tree via
   ADR/PERF/evidence. No runtime inference, no model file in core, no new dependency;
   the analytic model must stand alone without the AI step.
6. **Host-SIMD/decoupled fast paths stay behind HOST-ACCEL gates.** A timing model
   never justifies a functional fast path; profiling (ongoing) is gate 1.

## Alternatives rejected
- **Online AI/learned black-box timing in the hot path:** nondeterministic,
  unreproducible, extra dependency and licensing surface; replaces an explainable
  model with an untestable one; violates "no performance claim without measured
  evidence".
- **Embed IREE runtime or import its C/C++ HAL/MLIR:** violates ADR 0010 Tier 3 and
  the zero-crate core; IREE is not an NPU cycle model.
- **Treat dispatch-level runtime timestamps as ROB/cycle ground truth:** overfit to a
  different device model; only coarse external calibration reference.
- **Unmeasured parameter guessing or silent E-row drift:** every parameter/row needs a
  command/evidence record.

## Consequences
- Plan in [docs/notes/timing-rob-plan.md](../notes/timing-rob-plan.md); open issue row
  in `docs/track/ISSUES.md`; no code/gate/tracker-row change to existing timing rows.
- IREE stays Tier 3 reference (as in `docs/REFERENCES.md`); AI stays an offline
  experiment tool, never a runtime dependency.
