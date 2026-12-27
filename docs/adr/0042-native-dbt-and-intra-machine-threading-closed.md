# 0042 — Native DBT and intra-machine hart threading: closed without adoption

Date: 2026-12-27. Status: closed (re-evaluation of PERF-08 residual N3–N4).

## Context

ADR 0029 evaluated and killed a JIT/DBT path: pure-execution codegen is bounded at roughly
15–18% of wall time, creates a second guest-semantics path, and would require an unsafe
code generator outside the dependency tiers. ADR 0040 kept the two-axis model and left
`dbt` and `intra-machine-mt` as unavailable native leaves behind the ADR 0029 spike gate.
No re-adoption ADR or real-workload makespan/equivalence evidence exists.

## Decision

1. **Close the PERF-08 residual without adoption.** The two-axis accuracy × speed model
   (N1–N2) is complete; the spike-gated native leaves (`dbt`, `intra-machine-mt`) stay
   unavailable and fail closed with the ADR 0029 reason.
2. **No second semantics path and no host thread inside one machine.** Single-machine SMP
   remains cooperative and deterministic; independent-machine parallelism remains the
   `parallel-batch` leaf (ADR 0033).
3. **Re-adoption requires a fresh ADR and evidence.** A future native proposal must pass
   full default-guest differential plus random differential, preserve event/trap order and
   checkpoint compatibility, and show real-workload makespan and equivalence gains.

## Alternatives rejected

- **Implement native DBT/intra-machine threading now:** no spike-gate pass, no makespan
  evidence, and direct conflict with determinism and the safe-core boundary.
- **Relax native leaf availability without evidence:** turns an opt-in spike gate into a
  supported capability claim.

## Consequences

- PERF-08 residual is removed from the active issue register and TODO; the register
  records the closure under covered capabilities.
- `--speed native` remains unavailable; existing leaves and checkpoint/event contracts
  are unchanged.
