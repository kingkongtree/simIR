# 0033 — L3 host multi-threading leaf: independent-machine batch execution

Date: 2026-12-26. Status: accepted and implemented as an explicit L3 `fast` leaf. No new
crate, no `unsafe`, no change to single-machine `Machine`/`SmpMachine` execution.

## Context
- The profile notes host multi-threading as a deferred L3 candidate; single-machine SMP
  harts share one `Memory` and device set, so parallel hart stepping would require a new
  coherence/device serialization model and would change guest-visible interleavings.
- Independent `Machine` instances own separate boards, RAM and devices; they can run on
  host threads in safe Rust while preserving each machine's guest-visible result.

## Decision
1. `machine::run_parallel` (`machine/runtime/parallel.rs`) runs a batch of independent
   `ParallelJob { board, elf, max_steps }` values and returns `Vec<RunResult>` in input
   order, with typed `ParallelError` carrying the failing input index.
2. The leaf is L3-only: only `PerfTier::Fast` spawns host threads (`std::thread::scope`);
   `default`/`semantic` run the same jobs sequentially in the caller thread. `threads = 0`
   uses host available parallelism, capped to the job count. Each spawned machine receives
   the caller's `fast` tier and the existing L3 relaxed tick/idle contract per machine.
3. Relaxed property: host scheduling across independent machines is not deterministic.
   Preserved: each machine's own guest-visible execution semantics, exit/steps/traps,
   result ordering and errors. Single-machine SMP remains cooperative; this leaf is not an
   intra-machine SMP speedup and makes no such claim.
4. Guardrails: checkpoint save/restore, timing, trace and debug surfaces still reject the
   fast tier per ADR 0027; the batch API does not expose those surfaces. No `SIMIR_*`
   switch or CLI flag is added.
5. Verification: `parallel_batch_matches_sequential_order_and_results` compares parallel
   and sequential batches across spin/WFI workloads and checks default fallback;
   `invalid_job_reports_its_input_index` checks error ordering in parallel and sequential
   modes; optional `parallel_batch_kpis` records 1-thread vs 4-thread rows.

## Alternatives rejected
- **Parallel `SmpMachine` harts over shared memory:** unsafe or serialized by a global lock;
  a lock-per-access design would change device/IRQ ordering and likely lose speed, and a
  shared-memory redesign is out of scope for this leaf.
- **Using host threads for the default tier:** violates deterministic L1/L2 contracts and
  the explicit L3 opt-in rule.
- **Exposing a new CLI switch:** no runtime environment/CLI toggle is added; callers use
  the typed API and tier.

## Consequences
- Batch host workloads get parallel throughput (measured 4-job speedup in
  [r2-baseline.md](../performance/r2-baseline.md)); single-machine SMP scaling remains linear in harts
  with the cooperative scheduler.
- The L3 contract is extended only for independent-machine batch scheduling; per-machine
  results stay comparable on guest-visible output.
