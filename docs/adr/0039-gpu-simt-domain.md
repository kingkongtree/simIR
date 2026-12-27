# 0039 — GPU SIMT domain (`virt-simt`, ACC-04)

Date: 2026-12-26. Status: accepted and implemented 2026-12-26 as a bounded P3 vertical
slice. No third-party crate, no `unsafe`, no host threads/wall clock, no runtime `SIMIR_*`
switch, no GPU driver or vendored RTL, and the frozen CPU profiles, `ORACLE_CPU`, boards,
accelerator domain and guest gates are unchanged.

## Context
- ACC-04 asks for a GPU SIMT execution domain behind the same accelerator contracts as
  ACC-01/ACC-02, with a measurable minimal workload, a warp/lane and memory model, a
  determinism rule, a deterministic reference interpreter, and integration with shared
  memory, events and checkpoints.
- The scope risk is huge; the slice is kept bounded in the same way as the ACC-01 CoreMini
  fallback: one warp of eight lockstep lanes, a fixed two-kernel set, device-local shared
  memory via `fabric::Tcm`, shared board RAM via the existing two-phase DMA, and the
  existing machine dispatch quantum.
- QEMU has no SIMT model, so the golden model, the self-checking guest and an optional
  env-located probe are the oracle.

## Decision
1. **Typed leaf crate (`simt`).** A new safe leaf crate depends only on `fabric`, `ir`
   and `isa` (`#![forbid(unsafe_code)]`) and owns:
   - `CommandQueue` (bounded depth 8) with typed `Command` variants `DmaIn`, `DmaOut`,
     `Run`, `Fence`, stable issue ids and validation before enqueue.
   - `Timeline` counters (`issued`, `completed`, `fences`); `Fence { target }` must not
     point ahead of previously issued commands.
   - `SimtDevice`: mailbox/MMIO registers, one `fabric::Tcm` shared-memory region with
     explicit `Accelerator`/`Dma` ownership, two-phase DMA, deterministic event emission
     and a versioned state payload.
2. **Warp/lane model and fixed kernel set.** One warp (`WARPS = 1`) of `WARP_LANES = 8`
   lanes, four 32-bit registers per lane (`REGISTERS = 4`), executing a bounded `LaneOp`
   instruction list in lockstep program order: `Load`, `Store`, `StoreLane0`, wrapping
   `Add`/`Mul`/`Madd`, `ShflDown` (lane `i` reads lane `i + delta`; top lanes keep their
   own value) and `Barrier` (counted in `Warp::barriers`). The fixed kernel set is:
   - `Kernel::VecMac` (tag 1, `vec_mac`): `out[i] = x[i] * y[i] + x[i]` across all lanes
     (32 output bytes).
   - `Kernel::DotReduce` (tag 2, `dot_reduce`): per-lane `x[i] * y[i]`, shuffle-down tree
     with deltas 4, 2, 1, barrier, lane 0 stores `sum(x[i] * y[i])` (4 output bytes).
   `run_warp` is the deterministic lane/warp interpreter; `run_kernel` validates aligned
   in-range windows before running.
3. **Memory model.** Device-local shared memory is a single `fabric::Tcm` region
   (`DEFAULT_SHARED_BYTES = 0x1000`, bounded by `fabric::TCM_MAX_BYTES`) and is never
   CPU-addressable. Host-visible inputs/outputs live in shared board RAM and cross through
   two-phase `Device::take_dma`/`complete_dma` requests; an empty/short/mismatched
   completion faults `DmaFault` fail closed. All shared-memory and DMA accesses are
   4-byte aligned and range checked; a single-writer ownership rule guards the shared
   region (`SharedOwnership` on misuse). Kernel offsets are validated against the shared
   region and may overlap (loads precede stores inside each kernel).
4. **Scenario and oracle (G1).** The canonical `simt_warp8` workload uses
   `x = [1..8]`, `y = [9..16]` in shared RAM: `DmaIn x -> shared[0]`, `DmaIn y ->
   shared[32]`, `Run VecMac` to shared[64], `Run DotReduce` to shared[96], `DmaOut`
   shared[64] 36 bytes, `Fence { target: 5 }`. The result is
   `[10, 22, 36, 52, 70, 90, 112, 136, 492]`; FNV-1a 64 over the little-endian 36 bytes is
   `0xf64dc49795f803a6`. The golden model is implemented independently in
   `simt::golden_workload`, the guest and the optional probe.
5. **Determinism rule.** The machine scheduler calls `SimtDevice::tick` once per machine
   dispatch (one cooperative quantum, before the hart step). A quantum advances at most
   one queued command and increments the device cycle counter; DMA requests are serviced
   by the same tick's two-phase pump. All lanes execute each instruction in lockstep in
   program order; no host thread, wall clock, randomness or host floating point is
   consulted. The same dispatch schedule produces the same event stream, state and
   checksum.
6. **MMIO surface and typed board/CLI surface.** The 4 KiB `virt-simt` window at
   `0x0010_3000` (free gap after the accelerator window) exposes 32-bit registers: `CTRL`
   (reset), `STATUS` (BUSY/DONE/ERROR with W1C DONE/ERROR and error code in bits 8..15),
   `ISSUED`/`COMPLETED`/`FENCES`/`CYCLES`, staging `Q_KIND`/`Q_ARG0..4`, `Q_DEPTH`,
   `Q_PUSH`, `ERR_CODE`, `SHARED_SIZE`, `WARPS`, `LANES`, `ABI_VERSION`, `KERNELS`.
   Command kinds are `DmaIn=1`, `DmaOut=2`, `Run=3`, `Fence=4`. Only 4-byte aligned
   32-bit accesses are accepted; other widths/offsets fail closed with `BadAccess`.
   `BoardSpec::virt_simt()` (`--board virt-simt`, config `board = virt-simt`) is the
   frozen `virt` board plus `SimtBoardSpec { base: 0x0010_3000, size: 0x1000,
   shared_bytes: 0x1000 }`; `BoardSpec::virt_simt_1g()` (`--board virt-simt-1g`) is the
   same with 1 GiB RAM for real Linux SIMT/SIMD boot gates. Board validation rejects bad
   geometry, overlap with RAM, devices or the accelerator window. Existing boards keep
   exact device lists, DTB bytes and checkpoint board-identity bytes; only boards with a
   SIMT domain append its typed geometry to the board identity.
7. **Observation and integration (G3).** SIMT events reuse the typed `ir` envelope under
   `DomainTag::accelerator(1)` (`DomainKind::Accelerator`): shared-RAM DMA `AccessEvent`s
   with RAM attributes, shared-memory kernel load/store `AccessEvent`s with device
   attributes, and one synthetic `CommitEvent` per completed command. CPU traces, RVFI
   rendering and the in-order CPU timing model skip non-Hart domains. The shared-memory
   TCM is checkpointed inside the SIMT state payload.
8. **Checkpoint state layout.** The SIMT device contributes one length-prefixed,
   versioned (`SIMT_STATE_VERSION = 1`) payload in the existing devices section when the
   board has a SIMT domain. The payload carries staging registers, latched error/done,
   cycle/event-sequence counters, timeline, queue capacity/entries and the shared-memory
   TCM snapshot with ownership; checkpoint at a non-quiescent DMA boundary fails closed.
   Restore validates version/shape/timeline/queue/shared geometry and fails closed on
   corrupt payloads, cross-board restore (`virt`, `virt-accel` <-> `virt-simt`) and
   cross-profile restore. Container section count and `STATE_ABI` stay unchanged.
9. **Evidence and optional co-sim/RTL adapter.** Evidence is: `simt` unit tests (golden
   checksum, lockstep warp interpreter, queue/fence/validation, DMA/events replay,
   split/resume, faults/reset, malformed state, optional probe); `machine/tests/simt.rs`
   (board geometry, MMIO workload, shared-trace replay and Hart-subset invariance,
   semantic-tier equivalence, checkpoint split/resume and cross-board/profile rejection);
   `tests/guest-simt/simt_warp.c` run by `simctl/tests/simt_guest.rs` on `virt-simt`
   (CLI/config) and rejected on `virt`; optional `SIM_SIMT_PROBE` probe
   (`tools/simt_probe.py`, skip when absent). The real Linux SIMT/SIMD gate
   (`simctl/tests/linux_simt_simd.rs`, `tests/linux/simt_simd_init.c`) boots OpenSBI +
   Linux 6.12 on `virt-simt-1g` with the `rvv` profile, runs RVV Zve64x `vadd.vv` in userspace
   and drives the SIMT mailbox through `/dev/mem` over pagemap-translated physical RAM;
   QEMU provides a SIMD-only oracle (no SIMT device), and simIR L1/L2 produce identical
   steps/traps and byte-identical serial logs (`LINUX_SIMD_OK 0x644b37549e19bd55`,
   `LINUX_SIMT_OK 0xf64dc49795f803a6`, `LINUX_SIMT_SIMD_OK`). Baseline perf rows
   (`simt_kpis`: `simt_vec_mac` 2898 ns/command, `simt_dot_reduce` 2516 ns/command;
   Linux gate: 152,365,494 steps / 2,888 traps, 108.3 s L1 vs 97.5 s L2 cold) are recorded
   in `docs/performance/r2-baseline.md` and `boot-baselines.md`. A co-sim/RTL adapter
   remains optional and outside this slice: the typed command/event/memory contracts are
   the seam a future lockstep adapter would consume, with no RTL vendored or claimed.

## Alternatives rejected
- **Full GPU scheduler, divergence stack, caches and multi-warp execution:** huge scope
  with no consumer in this release; the bounded warp slice evidences the contract first.
- **Host GPU/OpenCL/CUDA execution:** non-deterministic and not bit-exact; violates the
  determinism and no-host-dependency rules.
- **CPU-addressable shared-memory window:** blurs device-local vs system RAM and the
  checkpoint/ownership rules; the fabric TCM + DMA model is reused instead.
- **New CPU ISA extension or profile:** SIMT is a separate execution domain, not a hart
  ISA change; board profile, DTB and existing presets stay unchanged.
- **New checkpoint container section or ABI bump:** a versioned device payload preserves
  frozen checkpoints for boards without SIMT.
- **Vendoring an RTL/co-sim model now:** demand-gated and not needed for the reference
  interpreter, event and checkpoint evidence; the typed seam stays optional.

## Consequences
- `virt-simt` adds an opt-in deterministic SIMT vertical slice with shared memory,
  two-phase DMA, typed events, versioned checkpoint state, golden/guest/probe evidence and
  no regression to CPU or accelerator default suites.
- `virt`, `virt-accel`, all frozen profiles/oracles and existing CPU traces/checkpoints
  stay unchanged.
- Full GPU scheduling, divergence, multi-warp occupancy, caches/coherency, interrupts/MSI,
  IOMMU, timing calibration and RTL/co-sim lockstep remain outside this slice.
