# 0046 — R2 scope: vector timing reference, exploratory bare-metal stress, and real Linux SMP/SIMT/SIMD gates

Date: 2026-12-27. Status: accepted; scopes the R2 delivery lane on top of
[ADR 0026](0026-deterministic-timing-rob-local-model-and-offline-feedback.md),
[ADR 0039](0039-gpu-simt-domain.md),
[ADR 0043](0043-offline-o3-dse-surrogate-feedback-plugin.md), and
[ADR 0045](0045-admitted-timing-profiles-and-offline-dse-loop.md). No runtime inference,
new Cargo dependency, `SIMIR_*` switch, or guest-visible ISA/profile change is added.

## Context

R1 closed timing models, offline calibration, cache-dimension parity, and the offline DSE
loop while leaving TIM-05 deferred. R2 still carries the real-Linux coverage backlog and
needs stronger evidence for the timing models under stress, plus explicit Linux evidence
for SMP, SIMT, and SIMD execution. The vector timing reference, bare-metal exploratory
stress, and Linux gates share the same bare-metal ELF and pinned-asset infrastructure.

## Decision

1. **Bring TIM-05 into R2.** The GEM5 vector timing reference extension is delivered in
   R2: a deterministic RVV microbenchmark matrix (vector ALU, vector memory stream, vector
   FP), a pinned GEM5 `RiscvO3CPU` RVV preset (`vlen=128`, `elen=64`) as a separate
   provenance identity, and simIR vector queue/ROB occupancy rows paired with GEM5 vector
   instruction-queue and ROB activity stats. The timing trace parser accepts the multiple
   load/store events emitted by one vector memory instruction (scalar instructions keep
   the exact single-access rejection); absent GEM5 stays a clean skip.
2. **Exploratory bare-metal fuzzy/stress timing tests (TIM-08).** A stdlib-only generator
   emits deterministic bare-metal RV64 ELFs covering randomized ALU/MULDIV/branch/load/
   store mixes, cache-thrash streams, TLB page scans, store-buffer/forwarding traffic, and
   vector streams. The suite runs `simir timing` across the timing option space, asserts
   determinism, bounded completion, and model invariants (latency/prefetch/hazard/TLB/MSHR
   effects), and pins cycle/host-walk rows. It is a test/exploration surface, not an
   evidence claim on guest correctness.
3. **Real Linux SMP, SIMT, and SIMD gates.** Three manifest-visible Linux workloads run
   on OpenSBI v1.9 + the pinned Linux 7.3 Image, using deterministic initramfs payloads
   (no rootfs rebuild; the frozen ext4 asset stays unchanged):
   - `smp`: two-hart Linux boot running a deterministic two-thread shared-memory workload,
     with markers/checksum matched to the QEMU 11.1.3 oracle.
   - `simt`: `virt-simt-1g` Linux guest driving the SIMT mailbox through `/dev/mem` with
     pagemap-translated physical buffers, printing the golden `LINUX_SIMT_OK` checksum and
     an RVV `LINUX_SIMD_OK` line; QEMU supplies a SIMD-only oracle because it has no SIMT
     device.
   - `simd`: `rvv-fp` Linux guest executing RVV Zve64x integer and V vector FP instructions,
     scalar F/D floating-point, atomics, and bitmanip operations; its markers/checksum are
     matched to the QEMU RVV-capable oracle and its sampled dump feeds ISA §8 real coverage.
   The three workloads are pinned in the manifest, the ignored Linux gate, dump coverage,
   and host-walk baseline rows; existing eight-workload pins and the frozen rootfs/ext4
   digest stay unchanged.
4. **Baseline and docs discipline.** New options and workloads get same-host host-walk
   baseline rows before the release commit; the mandatory coverage sync regenerates ISA §8
   and the ISSUES summary. L2/pipeline models remain deterministic observations, GEM5
   remains a reference model (not a cycle oracle), and QEMU remains a marker/checksum
   oracle.

## Consequences

- TIM-05, TIM-08, and the R2 Linux gates share deterministic ELF generation and pinned
  provenance; default timing rows stay byte-identical and existing Linux workload pins
  stay frozen.
- Remaining ISA breadth (`ISA-03`/`ISA-04`/`ISA-05`) and deferred platform/runtime rows
  stay tracked with explicit triggers; R2 release evidence is recorded in the R2 closure
  audit record.
