# 0038 — Host-SIMD integer vector and matrix kernels (ACC-03)

Date: 2026-12-26. Status: accepted and implemented 2026-12-26 as an L2 `semantic` host
acceleration leaf. No third-party crate; `unsafe` is confined to
[`hostsimd/x86.rs`](../../src/rust/hostsimd/x86.rs); the canonical scalar paths in `accel`
and `hart` remain the reference and are used by L1 and on hosts without SIMD.

Amended 2026-12-31 by [ADR 0071](0071-v06-ame-rvv-model-workloads-and-host-fp-kernels.md): the
host-SIMD leaf also hosts a bounded AVX2+FMA FP32 16x16 AME tile kernel with MXCSR flag
mapping and scalar fallback; all other kernels stay wrapping-integer and host-float-free.

## Context
- ACC-03 asks for optional bit-exact integer kernels for selected RVV/matrix operations
  with runtime feature dispatch and scalar fallback, selected through the PERF-03 tier
  contract and a runtime capability check.
- The profile baseline shows matrix INT8 GEMM and full-width SEW=32 RVV arithmetic as
  host hotspots while the accelerator and RVV functional models are already bit-exact
  integer contracts; no host floating point is involved.
- `unsafe` intrinsics must not spread into core crates, and missing host features must
  fall back cleanly without changing guest, event, trace or checkpoint results.

## Decision
1. **Isolated leaf crate `hostsimd`.** Zero project dependencies and `#![deny(unsafe_code)]`;
   only `x86.rs` carries `#[allow(unsafe_code)]` for SSE2/AVX2 intrinsics. Public API is
   safe Rust: `Backend::{Scalar,Sse2,Avx2}` with `detect()` runtime probe
   (`is_x86_feature_detected!`), `select(avx2, sse2)` deterministic fallback, and
   `is_available()`. Non-x86 hosts and missing features select `Scalar`.
2. **Bounded bit-exact op list.**
   - `vec_u32`: wrapping 32-bit lane `Add`, `Mul`, `Madd` over little-endian lane bytes
     (any multiple of 4 bytes; 32-byte AVX2 chunks, 16-byte SSE2 chunks, scalar tail).
   - `i8_row_mac`: `acc[j] += sum_k a[k] * b[k][j]` for `k, cols <= 32` (AVX2 16-column
     and SSE2 8-column chunks, scalar tail); bounded accumulation is bit-exact with the
     scalar saturating `i32` step.
   - Every kernel validates shapes and availability and returns `false` instead of
     running an unsupported path; callers then execute their existing scalar code.
3. **Tier selection and canonical fallback.** L2 `semantic` (and the L2 caches enabled by
   L3) enables the detected backend; L1 `default` leaves `Backend::Scalar`. The selection
   is derived state: `NpuDevice` stores its backend outside checkpoint state and
   `Memory::set_perf_tier`/restore reapply it; `Hart::set_simd_kernels` stores it outside
   architectural state. `NpuDevice::set_simd_enabled(false)` and
   `Hart::set_simd_kernels(false)` restore the scalar path.
4. **Integration boundaries.**
   - `accel`: `VecMac` `Add/Mul/Mac` maps to `vec_u32` (`Mac` = `Madd(a,b,a)`); INT8
     `gemm_accumulate_with_backend` accelerates row-major accumulation after logical
     transpose copies; BF16/FP32 soft-float, transpose, streaming and all other commands
     keep the scalar model. `gemm_accumulate` remains the scalar reference.
   - `hart`: only unmasked `vadd.vv`, `vmul.vv`, `vmacc.vv` at `vstart=0`, SEW=32,
     LMUL=1, `vl=4` use `vec_u32` on the 16-byte register group; every other shape,
     mask, `vstart` or op keeps the existing scalar loop.
5. **Evidence rules (PERF-03).**
   - Differential: `hostsimd` generators compare every available backend against scalar
     for `vec_u32` and `i8_row_mac`; `accel/matrix.rs` compares INT8 GEMM over boundary and
     32x32 shapes and both transpose flags; `accel` device tests compare events, state and
     output bytes for `VecMac` and matrix workloads; `hart` tests compare scalar vs SIMD
     register state for add/mul/macc and masked/partial shapes; `machine/tests/accel.rs`
     compares Default vs Semantic events and checkpoint bytes; `simctl/tests/rvv_guest.rs`
     runs both RVV guests under `--perf-tier semantic` against QEMU and L1.
   - Performance: ignored `host_simd_kpis` in `simctl/tests/perf.rs` prints paired
     `PERF_ROW` rows with deterministic fields equal and accel output checksums asserted
     equal. Recorded rows and host identity are in
     [docs/performance/baseline.md](../performance/baseline.md).

## Alternatives rejected
- **Intrinsics directly in `accel`/`hart`:** spreads `unsafe` into contract crates and
  makes hosts without SIMD carry the same code; the leaf keeps the fallback explicit.
- **Vector floating-point or BF16/FP32 host SIMD:** non-bit-exact or needs a soft-float
  vector contract; only integer kernels are included.
- **Making SIMD the default or adding a runtime env switch:** violates the tier contract
  and deterministic default; L1 remains scalar and selection is tier-driven only.
- **Accelerating arbitrary RVV shapes/masks:** masked-off lanes and tail policy are
  easy to diverge; the fast path is restricted to full unmasked SEW=32 LMUL=1 groups.

## Consequences
- L2 gains measured speedups on the pinned INT8 32x32 GEMM and RVV SEW=32 arithmetic
  workloads with identical outputs, events and checkpoints; the small 8-lane `VecMac`
  command row is neutral because device queue/event cost dominates.
- Core crates stay safe Rust (`hart` and `accel` keep `#![forbid(unsafe_code)]`); only
  `hostsimd/x86.rs` contains intrinsics. No new external dependency, profile, board,
  checkpoint section or ABI change.
