# 0037 — Matrix tile accelerator domain (ACC-02)

Date: 2026-12-26. Status: accepted and implemented 2026-12-26 (ACC-02: reference pin and
contract review, pure software tile/GEMM reference model, `NpuDevice` execution/event/
checkpoint integration). Extends [ADR 0036](0036-deterministic-npu-accelerator-domain.md)
without adding a CPU hart ISA extension, a new crate, a third-party dependency, `unsafe`,
a host thread/wall-clock path or a runtime `SIMIR_*` switch. No IREE runtime/compiler,
Spike/MPACT, Coral RTL or NEMU code is vendored.

## Context
- ACC-01 established the opt-in `virt-accel` accelerator domain, command queue, mailbox,
  ITCM/DTCM ownership, two-phase DMA, shared trace events, checkpoint payload and
  `npu_mac8` golden/guest evidence.
- ACC-02 adds the optional matrix tile submodule requested by the A-track: local tile
  memory, load/store streaming, GEMM accumulate and transpose, deterministic
  INT8/BF16/FP32 reference vectors and integration with the ACC-01 scheduler/events.
- The matrix submodule remains an accelerator-domain contract only: it does not add CPU
  instructions, CSRs, profile bits, DTB nodes or board presets.

## Decision
1. **Reference pin and contract review (M1).** The upstream references are the pinned
   read-only snapshots in [cli-config-testing.md §6](../dev/cli-config-testing.md#6-pinned-upstream-assets-and-references): Coral NPU
   `google-coral/coralnpu` main `4fbfcb1f989645206d99d3b6af012f85695eeab7` (2026-12-18,
   Zvt v0.5 upgrade) and NEMU `OpenXiangShan/NEMU` main
   `cfa950f26cd85780a4ee86ecb83d70ca0d45386e` (2026-08-18). Contract review on 2026-12-26
   borrowed only the Zvt tile/type/GEMM vocabulary and bounded command-queue patterns;
   no spec text, instruction encoding, code or RTL is copied or staged. Non-goals:
   exact Zvt binary/instruction syntax, CPU ISA/CSR exposure, IREE runtime/compiler
   integration, RTL cosimulation, interrupts/MSI, IOMMU, multi-command pipelining,
   sparse/quantized/FP8 formats, tiles larger than 32x32 and host floating point.
2. **Tile/configuration/accumulator model (M1).** `accel::matrix` defines
   `ElemType::{I8, Bf16, Fp32}`, `TileConfig { elem, rows, cols }` with
   `1 <= rows, cols <= 32`, 16 tile registers (`mt0..mt15`, `MATRIX_TILES = 16`) and raw
   little-endian tile storage. Accumulation is deterministic: INT8 accumulates in `i32`
   and saturates to `i8` at output; BF16 converts exactly to FP32, accumulates in FP32
   and rounds once to BF16 (RNE) at output; FP32 accumulates in FP32 (RNE). All FP32/BF16
   arithmetic is an integer soft-float implementation (no host `f32`/`f64`), with
   canonical quiet NaN, IEEE round-to-nearest-even, subnormal handling and explicit
   overflow/underflow rules. Unconfigured tiles, wrong element types, shape mismatches,
   overlapping output tiles and out-of-range streams fail closed with stable codes 13–19.
3. **Reference operations (M2).** Pure software functions cover:
   - `Tile::load_from_bytes` / `Tile::store_to_bytes`: 2D DTCM-style streaming with
     4-byte-aligned byte stride, `stride >= row_bytes`, range checks and padding-byte
     preservation.
   - `gemm_accumulate`: `C += A * B` with optional transpose flags for A and/or B, shape
     checks and element-type checks; `A`, `B`, `C` must be distinct for output.
   - `transpose_tile`: shape-swapped transpose preserving element type.
   - `TileConfig` validation and raw element accessors.
   Golden-vector tests cover INT8 saturation, FP32/BF16 GEMM accumulate, transpose flags,
   soft-float rounding vectors and boundary shapes (`1x1`, `1x4 * 4x1`, `4x1 * 1x4`,
   non-square shapes and stride padding).
4. **Mailbox and command surface (M3).** The existing `virt-accel` 4 KiB window exposes
   additive matrix registers at `0x48..0x64`: `MATRIX_TILES` (16), `MATRIX_MAX_DIM` (32),
   `MATRIX_TILE` (selected `mt0..mt15`), `MATRIX_MTYPE` (`0=i8, 1=bf16, 2=fp32`),
   `MATRIX_ROWS`, `MATRIX_COLS`, `MATRIX_CONFIGURED` and `MATRIX_ABI_VERSION` (1).
   Writes to `MTYPE`/`ROWS`/`COLS` validate and configure the selected tile (zeroing its
   data); invalid writes fail closed with `BadAccess`. The mailbox command queue adds
   kinds `5=MatLoad`, `6=MatStore`, `7=MatMul`, `8=MatTranspose`, using the existing
   staging registers and bounded 8-entry queue; `MatLoad`/`MatStore` validate DTCM offset/
   stride/range at enqueue/execution and stream through `fabric::Tcm` with accelerator
   ownership; `MatMul`/`MatTranspose` validate configuration at execution. `ACCEL_ABI_VERSION`
   remains 1 because the additions are additive; the accelerator MMIO minimum window is
   `0x68` bytes (`virt-accel` keeps 4 KiB).
5. **Deterministic integration, events and timing vocabulary (M3).** Matrix commands run
   one per ACC-01 quantum through the same `NpuDevice::step_quantum` scheduler, with no
   new timing source. `MatLoad`/`MatStore` emit device-attributed `AccessEvent`s for
   DTCM streaming (accelerator-local sequence numbers), and every completed matrix command
   emits the existing synthetic `CommitEvent` under `DomainTag::accelerator(0)` with kind
   tags 5–8. Trace rendering keeps Hart lines unchanged and prefixes
   `domain=accel:0`; RVFI rendering and the CPU timing parser continue to ignore non-Hart
   domains, so CPU traces/timing and frozen CPU profiles are unchanged.
6. **Checkpoint state (M3).** `ACCEL_STATE_VERSION` is now 2; the versioned accelerator
   payload inside the checkpoint devices section appends selected tile, all 16 tile
   configurations and configured tile bytes after the ACC-01 state. Version 1 payloads,
   unknown tile types/shapes/flags, truncated/extra bytes and cross-board/profile restores
   fail closed without mutating the device. Container sections and `STATE_ABI = 2` are
   unchanged; boards without an accelerator remain byte-identical.
7. **Evidence and gates (M2/M3).** Evidence: `accel` unit tests for soft-float vectors,
   INT8/FP32/BF16 golden GEMM, boundary shapes, streaming padding and validation errors;
   device tests for DMA+MatLoad/MatMul/MatStore streaming, deterministic event/state
   replay, split/resume equality, MMIO configuration and fail-closed faults; machine
   integration tests assert the matrix registers are exposed through the typed
   `virt-accel` board memory surface; the ACC-01 guest/probe and all CPU tests remain
   unchanged and passing. No new guest or Tier-1 probe is required for this slice; the
   ACC-01 `SIM_ACCEL_PROBE` test still skips cleanly when absent.

## Alternatives rejected
- **Exposing matrix instructions as CPU ISA/CSR:** violates the separate-domain contract
  and would touch frozen profiles/oracles.
- **Host `f32` arithmetic for FP32/BF16:** rejected to keep cross-platform bit-exact
  determinism and the no-host-FP rule; the integer soft-float reference is small and
  directly testable.
- **New board preset `virt-accel-matrix`:** unnecessary because the matrix submodule is
  additive on `virt-accel` and ABI-compatible with ACC-01 guests/checkpoints (state
  version bump fails old payloads closed as designed).
- **Keeping `ACCEL_STATE_VERSION = 1` while changing the payload shape:** rejected;
  version 2 makes old/unknown payloads fail closed.
- **Vendoring Zvt/IREE/NEMU/Coral RTL or adding a probe binary:** outside the zero
  third-party/vendored-code boundary and not needed to evidence the software contract.

## Consequences
- ACC-02 closes with a deterministic software matrix tile model and an integrated
  `virt-accel` matrix command/register surface, events, faults and checkpoint state.
- CPU ISA, profiles, DTBs, existing boards, ACC-01 guest behavior and CPU traces remain
  unchanged; `ACCEL_STATE_VERSION` moves to 2 (v1 payloads fail closed).
- Full `RvvCoreMini` RVV execution, interrupts/MSI, IOMMU, GPU SIMT, IREE runtime/compiler
  and RTL cosim remain outside this slice.
