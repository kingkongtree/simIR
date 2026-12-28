# 0058 — QEMU 11.2.0 performance gap, hot-path profile, and staged speed plan

Date: 2026-12-29. Status: accepted as assessment and direction (no simulator code change in
this ADR).

## Context

Same-host measurements on an Intel Xeon Gold 6133 host (2.5 GHz, 80 threads) compare simIR
release builds against the frozen QEMU 11.2.0 oracle on the same OpenSBI v1.9, Linux 7.3
Image, freestanding ext4 rootfs, and manifest workloads. QEMU wall time is time to the
same stop marker; simIR stops on the same marker. These are same-host advisory throughput
numbers, not a cross-host claim or a release compliance claim.

| Scenario | simIR | QEMU 11.2.0 | Gap |
|---|---:|---:|---:|
| Linux `base` workload (185,464,406 steps) | 200.82 s (semantic+timing, same session); 173.06 s in the documented reference+timing baseline ([baseline.md](../performance/baseline.md)) | 2.458 s (3-rep median to `SIMIR_BOOT_OK`) | 81.7x / 70.4x |
| Linux `kvm-smp` 2 harts (361,478,762 steps) | 385.49 s documented reference+timing baseline | 3.02 s (2-rep) | about 128x |
| Bare-metal 100,000,006-instruction `addi+bnez` loop | 47.29 s (2.11 MIPS) | 0.14 s (3-rep; about 714 MIPS) | about 338x |

Effective Linux boot throughput is about 1.07 MIPS for simIR versus about 75 MIPS for
QEMU. The current host showed about 1.5x drift against earlier single-hart cost rows
(`spin` 518 ns/step versus 321 ns/step documented), so same-session pairs are the primary
comparison.

Profile evidence:

- `perf stat` on 20M bare-metal loop steps: 26.38G cycles (1319 cycles/step), 30.13G
  instructions (1506 host instructions and 270 branches per guest instruction), 390.7M
  branch misses (19.5 per step, 7.2%), IPC 1.14.
- Full `perf record` of the Linux `base` workload: DMA polling about 27-29%, IRQ/tick
  about 17-18%, MMU/TLB/PMP/fetch/RAM about 25-29%, machine/hart step bookkeeping about
  10%, ISA decode/execute/checks about 10%, and memmove about 3.4%. The execute path and
  both decoders together are only about 5-7% of Linux boot wall time.
- Bare-metal `spin` profile: `Hart::step_inner` 17.1%, `RamStore::read_le` 8.7%,
  `devices_overlap` 7.0%, `execute` 6.6%, IRQ computation about 12%, tick/PLIC about 8%,
  decode about 6%, debug/icount triggers about 6%, MMU/TLB about 6%.

Root causes identified in code:

- [memory.rs](../../src/rust/machine/platform/memory.rs) `tick_dispatches_observed` calls
  `pump_dma()` for every step when any DMA device exists and then unconditionally sets
  `irq_changed = true`, invalidating the IRQ cache and calling `sync_plic()` every step.
  `dma_devices` contains `FwCfg` and every `VirtioMmio` slot, including empty queues; each
  step performs dynamic `take_dma()` calls for all of them.
- The `IRQ_CACHE` leaf in [accel.rs](../../src/rust/machine/platform/accel.rs) is only
  installed under semantic/relaxed speed tiers and is defeated by the unconditional
  invalidation; the default reference path recomputes IRQ lines over
  ACLINT/PLIC/APLIC/IMSIC every step.
- [hart.rs](../../src/rust/hart/execution/hart.rs) fetches a 32-bit instruction as two
  16-bit parcels with two complete MMU/TLB/PMP/bus fetches; the default `fetch_half` path
  checks `devices_overlap` before RAM, and spin-loop `devices_overlap` alone is 7% of
  cycles.
- Per-step `trigger_exec`/`trigger_pending_icount`/`trigger_icount_event`
  ([debug.rs](../../src/rust/hart/arch/debug.rs)), `Profile::allows`, and
  `State::pending_interrupt` run even when the relevant capability is inactive.
- The release build has no custom `[profile.release]` configuration. A test with fat LTO,
  `codegen-units=1`, `panic=abort`, and `target-cpu=native` built in 33.35 s, reduced the
  binary from 2.42 MiB to 1.90 MiB (-21%), and changed the 100M-loop wall time from
  47.29 s to 46.67 s (about 1.3%, noise): build flags are not the lever.
- Existing acceleration tiers do not improve real Linux workloads: documented
  `semantic+timing` and `relaxed+state` measure 0.892-0.996x of `reference+timing` on all
  eight Linux workloads ([selection-guide.md](../performance/selection-guide.md)); only the
  `wfi_idle` fast-forward delivers a large win (25x on the idle loop).

[ADR 0029](0029-jit-leaf-evaluation-killed.md) and
[ADR 0042](0042-native-dbt-and-intra-machine-threading-closed.md) bounded a pure-execution
JIT at roughly 15-18% of total wall time under the current per-step harness. The
measurement is consistent with ISA execution being only about 10% of Linux boot cycles,
but most of the remaining 90% is per-step harness/device/fetch overhead rather than
inherent memory or device cost. A JIT added to the current per-step loop would therefore
be bounded by that harness; harness reduction must precede native-code evaluation.

## Decision

1. **Record the same-host QEMU gap as advisory assessment.** The numbers above are an
   assessment input for performance work, not a release compatibility or cross-host
   performance claim. Any maintained performance document that cites them must follow the
   same-host 3-repetition protocol and keep the QEMU comparison advisory.
2. **Stage acceleration work in issue order:**
   - PERF-11 (Open): remove interpreter per-step harness overhead while preserving guest
     architectural state, event/trap order, timing observation, and checkpoint identity:
     event-driven and pending-aware DMA pumping, conditional IRQ/cache invalidation, lazy
     timer/tick advancement, single-translation 4-byte fetch with RAM-first and TLB-hit
     fast paths, and gated debug/profile checks.
   - PERF-12 (Open): make semantic acceleration leaves net-positive on Linux workloads
     (correct IRQ-cache invalidation and repair cache/effects/direct-memory costs while
     keeping reference/semantic bit-exact).
   - PERF-13 (Open): build a safe-Rust block-level interpreted execution engine
     (predecoded block cache and lowered/threaded dispatch without a second ISA semantics
     path) after PERF-11 provides clean harness measurements.
   - PERF-14 (Open): re-evaluate native DBT/JIT for QEMU-class throughput behind a
     fresh ADR with real-workload makespan and equivalence evidence; ADR 0029/0042 remain
     in force until then.
   - PERF-15 (Open): evaluate deterministic multi-hart non-cooperative parallelism for
     selected accuracy tiers behind a fresh ADR and determinism evidence.
3. **Preserve determinism and semantic equivalence as the hard gate.** Every fast path must
   keep `reference`/`semantic` guest-visible results, pinned workload steps/traps/checksums,
   random differential, Sail/Spike and RVVTS evidence, and checkpoint/event compatibility.
   Relaxed-cadence changes stay opt-in under the existing two-axis model.
4. **Do not adopt compiler-flag tuning as a performance workstream.** LTO/native/abort
   gives about 1% on the interpreter loop; binary size may be reviewed separately if
   distribution size matters.

## Alternatives rejected

- **Tune only the release profile (LTO/native/PGO).** Measured about 1% on the hot loop; it
  cannot address 1319 cycles and 1506 host instructions per guest step.
- **Bolt a JIT into the current per-step loop.** Current execution is only about 5-7% of
  Linux wall time and per-step device/IRQ/MMU harness would remain; the ADR 0029 bound
  applies.
- **Adopt relaxed determinism as the default to gain idle speed.** Only the recognized
  `wfi; j wfi` loop benefits; Linux workloads measure slower or neutral, and default
  reproducibility contracts are preserved.
- **Report the QEMU ratios as a release performance claim.** Same-host advisory data only;
  no cross-host or compliance claim follows.

## Consequences

- [ISSUES.md](../ISSUES.md) adds PERF-11 through PERF-15 with acceptance criteria and
  [TODO.md](../../TODO.md) mirrors their status and scores.
- No simulator source, CLI default, profile, checkpoint ABI, board, DTB, workload pin, or
  gate is changed by this ADR.
- Performance work moves from leaf tuning to harness hot-path reduction first; native
  DBT/JIT and deterministic multi-hart remain gated on fresh evidence and ADR approval.
