# 0043 — Offline O3/DSE surrogate feedback and external AI plugin boundary

Date: 2026-12-27. Status: accepted as direction and plan only (no code, no gate, no timing
row change); extends the offline calibration rules of
[ADR 0026](0026-deterministic-timing-rob-local-model-and-offline-feedback.md) without
superseding it.

## Context

- ADR 0026 fixed the timing boundary: models are deterministic analytic functions
  `(EventTrace, TimingConfig) -> TimingReport`; AI-in-loop is offline calibration only
  and admits static typed parameters plus a pinned provenance record; IREE stays a
  read-only Tier 3 reference; no runtime inference, no model file in core, no new Cargo
  dependency, no `SIMIR_*` switch.
- The decoupled queue/ROB local model (`timing/model/queue.rs`) and the env-located pinned
  GEM5 reference harness (`tools/gem5/gem5_harness.py`) now produce measured delta rows
  with provenance against a `RiscvTimingSimpleCPU` reference. They are analytic local
  rows, not out-of-order hardware claims, and GEM5 is a reference model, not a cycle
  oracle.
- The owner asked whether O3 or more complex pipelines should adopt an IREE-style
  feedback/training AI plugin to reduce O3 simulation cost, narrow the exploration space,
  and widen exploration of pipeline and microarchitecture parallelism.
- Constraints that frame the answer: hand-written GEM5 `RiscvO3CPU` runs are expensive
  relative to analytical replay; IREE HAL/Stream timestamps are coarse dispatch-level
  features, not ROB or cycle ground truth; [extension-seams.md](../dev/extension-seams.md)
  has no dynamic plugin loading and its `ffi` leaf excludes a plugin ABI, while
  [§5](../dev/extension-seams.md#5-external-dependency-tiers-and-borrowing-boundaries)
  carries the IREE Tier 3 boundary; default Python tooling is stdlib-only; two-axis
  `--accuracy`/`--speed` words describe observation floor and host speed, not
  microarchitecture (ADR 0040).

## Decision

1. **AI stays an offline design-space-exploration (DSE) feedback loop, never a runtime
   plugin.** The learned or trained component is an external offline tool that exchanges
   JSON/CLI files with the repository. It is never linked into `simir`, never loaded
   dynamically, has no plugin ABI, adds no Cargo or Python runtime dependency to the
   default gate, and never runs in the guest or timing path. Like GEM5, it is located as
   an optional toolchain path; absent tool, model, or data produces a clean SKIP and
   never blocks the default gate. Training and fitting run outside the tree.
2. **Pinned GEM5 O3 rows are measured reference rows, not an oracle.** The GEM5 harness
   gains an optional pinned `RiscvO3CPU` configuration as a separate provenance identity
   alongside the pinned `RiscvTimingSimpleCPU` one. Rows stay delta-only reference rows
   with provenance; absent GEM5 skips cleanly. IREE remains Tier 3 read-only: exported
   op-graph, dispatch, or benchmark metadata may enter the offline dataset as feature
   columns only, never linked, vendored, used as a gate, or treated as cycle truth.
3. **Four-layer offline loop.**
   - **D1 pinned dataset.** Deterministic JSONL rows keyed by workload/trace hash and
     uarch configuration hash, carrying simIR rows, GEM5 O3 reference rows, stalls,
     occupancy, cache hierarchy hash and per-level cache outcome fields (accesses, hits,
     misses, evictions, writebacks, average latency, miss rates) for both sides, and
     tool/version hashes; the existing GEM5 report and calibration feedback JSON define
     the initial row shape.
   - **D2 deterministic scorer/surrogate.** Cheap typed features (instruction mix,
     dependency distances, branch density, working-set footprint, reuse distance, stride
     and memory-level access patterns, current queue/ROB occupancy) map to predicted IPC,
     stall, and cache-miss deltas used only to rank candidates. Scoring is deterministic
     for pinned seeds, weights hash, and scorer version; replaying it yields an identical
     score. Raw weights and datasets stay in gitignored evidence or external state.
   - **D3 proposer and feedback loop.** Candidate search (grid, practical Bayesian or
     active sampling) emits static candidate config records. The surrogate pre-filters to
     a top-k or Pareto set; only those candidates spend exact deterministic simIR replay
     and GEM5 O3 reference runs. Measured rows feed back into D1 and the next proposal
     round; the archive and Pareto set remain reproducible and audit-visible.
   - **D4 verification and admission.** Surrogate predictions are never evidence rows,
     gates, or releases. Only deterministic replay and measured reference rows can
     admit a candidate, and admitted candidates enter the tree as static typed parameters
     plus pinned provenance through ADR/PERF/evidence records. A candidate that selects a
     cache/memory dimension not yet implemented by the timing model is rejected by this
     admission rule until the model dimension, its tests, and its measured rows land.
4. **Typed candidate space and timing-model profiles.** Candidate parameters are typed
   with validated ranges and cover the memory hierarchy jointly with pipeline and queue
   dimensions. **Cache dimension parity with GEM5 classical caches.** The simIR
   cache/memory candidate dimension set covers the full pinned GEM5 classic-cache
   parameter set with matching semantics and units: level topology (private/shared,
   I/D/unified, L1/L2/L3 presence), sets, ways, line bytes, hit/tag/data/response
   latencies, MSHR/miss-buffer count and memory-level parallelism, prefetching,
   replacement / allocation / writeback policy, and memory latency or organization. The
   names, level structure, and composition are designed in simIR's own IR/dialect
   vocabulary (the timing/op-graph dialect plus typed `MemoryHierarchyConfig`/level
   compositions) instead of copying GEM5 object names; each dialect dimension carries a
   pinned 1:1 mapping (name, unit, semantic) to the GEM5 parameter used in candidate
   records and reference rows. A dimension simIR cannot yet model is never silently
   approximated or dropped: extending the timing cache model (with its UTs and measured
   rows) is a prerequisite slice, and until then the D4 admission rule rejects candidates
   that set it. Existing decoupled dimensions (issue width, command/uop queue,
   reservation-station and ROB depths, per-class latency/throughput/uops) extend to
   multi-queue/multi-engine and port counts; future O3-like dimensions (rename/commit
   width, wakeup/select width, branch predictor, port topology) remain typed candidates,
   not claims. Candidate cache values pass typed validation; the timing cache stays an
   observer (functional state and TLB are untouched), and today's model limits (no
   prefetcher, MSHR, coherence, or TLB-walk cost; ISA §6) define the extension
   prerequisites rather than reference-only exemptions. Admitted candidates select a
   named timing-model profile on a third naming axis orthogonal to `--accuracy` and
   `--speed`: profile presets select `TimingConfig` parameters (pipeline, queue, and
   cache hierarchy together), remain gated by `--accuracy timing`, are rejected by
   `relaxed`/`native`, and leave default profile rows byte-identical.
5. **Cost funnel, exploration breadth, and parallel evaluation.**
   - Exact simulation cost is spent only on top-k/Pareto or most informative candidates:
     the surrogate ranks the broad space cheaply, active sampling chooses the next exact
     points, and archive feedback narrows dominated regions.
   - Search is staged to keep the exact-run budget bounded: a cache/memory sweep on
     memory-bound microbenchmarks, a pipeline/queue sweep on compute-bound guests, then
     joint refinement of the top-k; results are kept per workload class on a Pareto front.
     Current matrix rows show thin cache latitude on the four tiny guests (`working_set`
     responds to `l2-latency-16` (+1.1%) and `memory-latency-200` (+14.2%), most geometry
     rows are neutral), so the memory-system microbenchmarks from TIM-03 X2 are a
     precondition for meaningful cache exploration.
   - The candidate space explicitly includes higher-parallelism microarchitectures
     (superscalar width, multi-queue/multi-engine decoupled structures, memory-level
     parallelism), so the bounded exact-run budget explores those design points instead
     of repeating serial baselines.
   - Candidate evaluation is embarrassingly parallel: every `(trace, config)` job is
     independent and deterministic, batch scheduling is pinned, and aggregation order is
     fixed. Parallelism happens on the host side only; the model remains a pure function.
6. **Removability and evidence precedence.** Deterministic replay and the analytic models
   stand alone without the scorer, dataset, or plugin. If the plugin, model, IREE
   export, or GEM5 is missing, the affected optional tooling skips cleanly; default
   timing rows, frozen profiles, checkpoint bytes, and gates stay unchanged.

## Alternatives rejected

- **Online learned timing or a runtime inference plugin in the hot path:** breaks
  determinism and replayability, hides an untestable black box behind explainable rows,
  and conflicts with ADR 0026.
- **Dynamic plugin loading or embedding IREE/ML runtimes:** violates Tier 3 boundaries,
  the zero-dependency core, and the no-plugin-ABI extension seams.
- **Training ML pipelines inside the repository or default gate:** introduces
  unreproducible dependencies and platform surface for a ranking aid.
- **Treating surrogate scores or IREE dispatch timestamps as timing rows or cycle
  truth:** no measured evidence, and a different device model.
- **Starting with a cycle-level out-of-order model in simIR and claiming O3 accuracy:**
  unmeasured scope explosion that contradicts the local-analytic contract; reference
  rows and offline calibration come first.
- **Folding microarchitecture profiles into `--speed` or `--accuracy`:** conflates
  observation floor and host speed with uarch parameters and breaks ADR 0040 semantics.
- **Copying GEM5 classic-cache object names/hierarchy as the simIR vocabulary, or
  leaving GEM5-only cache dimensions as permanent reference-only fields:** names,
  levels, and composition belong to simIR's IR/dialect, and dimension parity is required
  for apples-to-apples calibration; reference-only exemptions hide model gaps.

## Consequences

- No code, dependency, gate, two-axis behavior, or existing timing row changes now; the
  plan is recorded here and tracked as issue rows in [ISSUES.md](../ISSUES.md) and the
  TODO execution plan.
- The offline calibration subset of TIM-04 (dataset/scoring, static provenance, op-graph
  dialect, optional offline IREE adapter) and the GEM5 harness are the prerequisite
  surfaces; acceptance of any later slice is: identical replayed calibration score,
  reproducible candidate-to-measured-row mapping, clean SKIP when optional tools/data are
  absent, byte-identical default timing rows, and no runtime inference, new dependency,
  or dynamic plugin ABI.
- Extending the timing cache dimension set to parity with GEM5 classic caches is a
  prerequisite slice: it updates the timing model, IR/dialect descriptors, ISA §6 model
  limits, unit tests, and measured rows together, and keeps default rows byte-identical.
