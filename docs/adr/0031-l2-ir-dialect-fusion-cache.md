# 0031 — L2 IR/dialect fusion cache for observed commits

Date: 2026-12-26. Status: accepted and implemented as an L2 `semantic` leaf. No new crate,
no `unsafe`, no event-schema or checkpoint change; L1 `default` leaves the cache disabled.

## Context
- The observation path builds a typed `CommitEvent` for every retired instruction; the
  canonical event schema carries `ir::effects(instruction)` (register/CSR/memory/control
  effects).
- The profile option O9 (IR/dialect fusion) targets repeated host-side classification in
  the observation/timing/dialect path. The canonical interpreter stays the semantic
  reference and events must remain bit-identical to L1.

## Decision
1. `ir::fusion::EffectsFusionCache` is a derived, direct-mapped cache (256 slots) keyed by
   the raw instruction encoding (`RawInsn { bits, len }`). A hit returns the exact cached
   `Effects`; a miss calls the canonical `ir::effects` lift and stores the result.
2. `Hart` owns an optional cache enabled only when `PerfTier::uses_caches()` is true
   (`semantic`/`fast`). `Observation::commit` takes the already-fused `Effects` instead of
   recomputing it. L1 keeps the canonical path and `None`.
3. The cache is derived host state: it is never serialized, never enters architectural
   state, and does not alter event order, `DomainTag`, dialect rendering, trace digests,
   timing observations, or checkpoint bytes. `set_perf_tier` clears/enables it.
4. Verification: `fused_effects_match_the_canonical_lift` compares cached and canonical
   effects over random decoded instructions; the existing
   `semantic_tier_matches_default_observations_and_checkpoint` test pins identical traces,
   registers and checkpoint bytes; optional `semantic_fusion_kpis` rows measure the
   observed path.

## Alternatives rejected
- **Changing the event schema or rendering to carry a fused dialect record:** would break
  trace/event identity and timing consumers.
- **Making fusion the default L1 path:** L1 must stay the deterministic comparison point
  and preserve its existing hot-path shape; L2 is the explicit opt-in leaf.
- **Executing from fused IR:** would create a second semantics path (rejected under the
  canonical-interpreter and JIT-kill decisions).

## Consequences
- L2 observed execution saves the repeated IR effects lift on hot instruction encodings;
  L1 and all non-observed execution are unchanged.
- Optional observed rows are recorded in [kpis.md](../performance/kpis.md) and
  [baseline.md](../performance/baseline.md); this leaf makes no claim for unobserved runs.
