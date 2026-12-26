# 0027 — L3 fast tier: relaxed determinism contract and WFI/idle fast-forward

Date: 2026-12-26. Status: accepted and implemented as the explicit `--perf-tier fast`
opt-in. The default `default` (L1) and `semantic` (L2) tiers are unchanged; L3 is never
selected by default. No new Cargo dependency, no `unsafe`, no `SIMIR_*` runtime switch.

## Context
- L1 preserves guest architectural state, event order, timing-model observations, trace
  digests, and checkpoint identity. L2 preserves those observations and changes only host
  cost. L3 is the performance track's explicit speed-over-determinism tier.
- The profiling baseline identifies O13 D1 WFI/idle fast-forward as the L3 form:
  tight idle loops otherwise spend one full interpreter dispatch plus a platform tick per
  no-op instruction. Host multi-threading remains rejected because it breaks reproducible
  cooperative scheduling.
- The existing tier contract requires L3 to list exactly which determinism property is
  relaxed and which guest-visible invariants remain, and requires default, timing, trace
  and checkpoint APIs to reject unsupported combinations.

## Decision
1. **Tier boundary.** `--perf-tier fast` is accepted by the CLI parser and mapped to
   `machine::PerfTier::Fast`. The machine enables the L2 derived RAM page and IRQ-line
   caches plus the isolated L3 leaf
   [machine/runtime/fast.rs](../../src/rust/machine/runtime/fast.rs). The leaf is safe
   Rust and has no dependency outside `machine`.
2. **Exact relaxed determinism set (only for `fast`).**
   - Platform clock/tick sampling granularity during idle fast-forward: platform devices
     and IRQ lines advance in batches (`IDLE_TICK_CHUNK = 1024` dispatches) instead of one
     tick per skipped dispatch; timer/RTC/PLIC interrupt arrival latency is relaxed by up
     to one batch.
   - WFI/idle host scheduling cadence: a detected tight `wfi; j wfi` loop skips jump/WFI
     dispatch pairs (or full `2 * harts` rounds on `SmpMachine`) up to the caller's step
     budget, advancing the platform clock by the skipped dispatch count.
   - Timing-model observations, trace/RVFI event streams, checkpoint identity/split-resume
     claims, and debugger step observation are not made for this tier.
3. **Preserved guest-visible invariants.**
   - Executed instructions keep canonical ISA semantics: registers, memory, synchronous
     traps, privilege/CSR state, device register behaviour, and test-exit result.
   - Idle fast-forward only triggers for the recognized tight `wfi; j wfi` loop and stops
     before taking an enabled pending interrupt (`Hart::pending_interrupt_with`); the next
     normal step delivers the interrupt through the existing trap path.
   - Functional differential guests (base corpus plus SMP/profile gates) must produce the
     same exit result as QEMU and L1; non-idle workloads remain bit-identical to L1.
4. **Guardrails (negative tests).**
   - `timing` rejects `fast`; `debug gdb` rejects `fast`; `run` rejects `fast` combined
     with `--rvfi-out`, `--events-out`, or any checkpoint option; `boot` rejects `fast`
     with any checkpoint option.
   - `Machine`/`SmpMachine` checkpoint save and restore return
     `CheckpointError::Unsupported("L3 fast tier")` under `fast`; the leaf does not change
     checkpoint layout or ABI.
   - Default and semantic behavior and all existing gates remain unchanged.
5. **Evidence policy.** L3 throughput rows are pinned in `simctl/tests/perf.rs`
   (`l3_fast_tier_kpis`) and captured through the optional `fast` suite of
   `tools/perf/perf.py` for single-hart, multi-hart idle, and boot-path workloads. These
   rows report wall-time and RTF only and make no deterministic observation claim; the
   frozen default capture stays the L1/L2 drift baseline.

## Alternatives rejected
- **Host multi-threading or parallel hart execution:** breaks reproducible cooperative
  scheduling and shared-device ordering; still rejected.
- **Global tick batching for all guest code:** changes timer/sstc/interrupt-visible timing
  for active guests without an idle-loop guard; only the recognized idle loop is relaxed.
- **Making L3 the default or hiding it behind an environment switch:** violates the
  explicit opt-in and frozen-default rules.
- **Allowing timing/trace/checkpoint/debug under L3:** those surfaces claim deterministic
  observations that the relaxed tier cannot provide.

## Consequences
- `--perf-tier fast` becomes available for `run` (plain and SMP) and `boot` without
  trace/checkpoint options; `fast` remains rejected by timing, trace, checkpoint and debug
  surfaces.
- L3 adds the WFI/idle detector fields to `Hart` as derived, non-serialized state; cold
  restores reset the detector and keep checkpoint payloads unchanged.
- Pinned L3 rows and paired L1/L2 measurements are recorded in
  [docs/performance/kpis.md](../performance/kpis.md) and
  [docs/performance/baseline.md](../performance/baseline.md).
