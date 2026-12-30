# 0060 — Intra-machine parallel harts rejected; cooperative SMP and idle slot skipping

Date: 2026-12-29. Status: accepted as rejection (PERF-15 closure). Keeps ADR 0042 for
`intra-machine-mt`.

## Context

PERF-15 asks for deterministic multi-hart non-cooperative parallelism with pinned
multi-hart makespan and equivalence evidence, or a fresh ADR recording rejection. The
existing design has one `Machine`/`SmpMachine` owning a single-threaded `Memory`, device
mix, interrupt lines, and cooperative round-robin scheduler; independent-machine
parallelism is already the `parallel-batch` leaf (ADR 0033).

## Evidence

Same-host pinned `smp_hart_count_scaling` KPI (release build, Xeon Gold 6133):

- `spin`: 1→2 harts wall ratio 2.027x, 2→4 1.978x, 4→8 1.986x; per-step 206.6, 209.4,
  207.1, 205.7 ns; MIPS ratio 0.987/1.011/1.007.
- `mem_loop`: 1→2 wall ratio 2.025x, 2→4 1.978x, 4→8 1.997x; per-step 270.1, 273.4,
  270.4, 270.0 ns; MIPS ratio 0.988/1.011/1.001.
- Deterministic equivalence: `dispatch_and_trap_accounting_is_exact_up_and_smp`,
  `fast_tier_smp_idle_fast_forwards_and_preserves_hart_state`,
  `smp_relaxed_checkpoint_roundtrip_and_continuation`, and
  `debugger_step_path_never_fast_forwards_under_relaxed` pass; the cooperative scheduler's
  step/tick accounting and checkpoint round-trip stay exact.

Idle leaf KPI rows (`l3_fast_tier_kpis`, 2,000,000 steps): single-hart `wfi_idle`
baseline 1.501 ms → fast 0.128 ms (about 11.7x), `boot_idle` 1.542 ms → 0.209 ms (about
7.4x), 4-hart `wfi_idle` baseline 0.018 ms → fast 0.008 ms (about 2.2x). The multi-hart
row uses the new deterministic parked-slot skip under `WFI_IDLE` when at least one peer
is not parked; a parked hart keeps the same dispatch/tick slot and skips only its
state-neutral `wfi; j` pair until a pending interrupt or deadline.

## Decision

Reject intra-machine host-thread parallel harts for PERF-15 and keep deterministic
cooperative round-robin as the only single-machine SMP engine:

1. **Do not admit `intra-machine-mt`.** It stays unavailable and fail-closed; ADR 0029/
   ADR 0042's threads rejection remains in force for that leaf.
2. **Keep the deterministic per-hart idle skip and generalized deadline jump** in the
   relaxed/native WFI leaf. It improves mixed idle+busy SMP behavior without changing
   cooperative scheduling, transactional cadence surfaces, tick cadence, checkpoint ABI,
   or interrupt ordering; single-step and debugger paths never skip (`remaining > 1`
   guard).
3. **Independent-machine parallelism stays `parallel-batch`** (ADR 0033); no cross-machine
   shared-memory semantics are implied.

## Why rejected now

- Host threads cannot share the single `Memory`/device/IRQ/time surface without either
  serializing every access (no speedup) or introducing concurrent memory semantics whose
  ordering and IRQ/device interleaving differ from cooperative round-robin and the frozen
  cadence surfaces.
- A barrier-per-step thread-per-hart prototype preserves deterministic ordering only by
  paying synchronization cost per instruction/block; a pure-ALU/branch split still needs
  memory-effect merge/conflict detection and record-replay for device/IRQ writes, with no
  pinned consumer requiring it.
- The pinned makespan rows are flat per-hart cost (linear wall growth); the deterministic
  idle slot skip already targets real SMP idle overhead without threads.

Re-evaluation trigger: a concrete deterministic multi-hart consumer with an explicit
record-replay or transactional-memory contract and pinned equivalence/makespan target.

## Consequences

- PERF-15 closes as evaluated and rejected with makespan/determinism evidence; open issue
  count drops to zero.
- Cooperative scheduling, transaction accuracy, and independent-machine `parallel-batch`
  contracts are unchanged; `--speed native` still rejects accuracy above state.
