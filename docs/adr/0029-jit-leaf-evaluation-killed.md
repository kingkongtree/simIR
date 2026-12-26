# 0029 — JIT leaf evaluation: killed, canonical interpreter stays sole path

Date: 2026-12-26. Status: evaluated and killed (PERF-05 A2). No JIT is wired into core,
default, or any tier; no new runtime dependency.

## Context
- The performance profile bounds a pure-execution JIT at roughly 15-18% of total wall time
  (memory/device/load remain dominant) and records O3b/O10 JIT as rejected; host SIMD/JIT
  would also require a second semantics path and a code generator outside the dependency
  tiers.
- PERF-05 A2 requires a spike or prototype outside core with a typed trace-to-native
  contract, equivalence evidence, and an explicit kill-or-adopt ADR.

## Decision
1. **Kill adoption.** The canonical interpreter remains the sole execution path; no JIT
   module, cache, or tier is added to `machine`/`hart`/`simctl`.
2. **Spike artifact outside core.** `tools/jit_spike/jit_spike.py` defines the typed
   `version = 1` trace contract (`addi`, `lw`, `sw`, `jal` subset, fail-closed validation)
   and lowers a validated trace to a generated callable. It is a standalone evaluation
   tool, never linked into the simulator.
3. **Evidence.** `tools/jit_spike/test_jit_spike.py` runs a 500-case seeded random
   differential plus pinned spin/mem_loop trace differentials and negative contract tests;
   the existing guest differential remains the all-default-guest equivalence gate because
   the canonical interpreter is unchanged. No second guest semantics exists to drift.
4. **Adoption gate if revisited.** A future JIT proposal must pass full default-guest
   differential plus random differential, preserve event/trap order and checkpoint
   compatibility, and stay behind an isolated leaf with an ADR. The current profile bound
   and contract risk do not justify that path.

## Alternatives rejected
- **Wire the spike into `--perf-tier`:** creates a second semantics path for a bounded
  ~15-18% gain; violates the default interpreter and evidence rules.
- **Add an LLVM/third-party code generator:** forbidden by the dependency-tier policy.
- **Adopt a hand-written unsafe native code emitter:** violates the safe-core boundary and
  fails the equivalence/risk bar for a P3 evaluation.

## Consequences
- PERF-05 A2 is closed as killed; future performance work stays in the tiered interpreter
  fast paths (L1/L2/L3) and direct-memory adapter.
- The spike test runs in the quality gate as an evaluation artifact only; it has no
  simulator runtime effect.
