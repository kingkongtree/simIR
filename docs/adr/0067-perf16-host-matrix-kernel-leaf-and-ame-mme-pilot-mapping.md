# 0067 — PERF-16 host matrix kernel leaf and AME/MME pilot mapping

Date: 2026-12-30. Status: accepted as the PERF-16 implementation contract. Documentation
plus a bounded leaf crate; no profile, board, DTB, checkpoint, QEMU 11.2.0 oracle, core
crate dependency, or frozen surface change. Consumes the pins of
[ADR 0062](0062-isa12-c950-mme-ame-feasibility.md), the neutral IR of
[ADR 0066](0066-neutral-matrix-ir-linalg-subset-and-backend-dialects.md), and the
host-SIMD leaf of [ADR 0038](0038-host-simd-vector-matrix-kernels.md).
Amended 2026-12-31 by [ADR 0071](0071-v06-ame-rvv-model-workloads-and-host-fp-kernels.md) for
the bounded FP32 AME tile host kernel.

## Context

PERF-16 needs a host-side scalar canonical model plus x86 kernels for the AME/C950 pilot
matrix subset, referenced against NEMU's AME backend semantics and usable as the shared
oracle for the neutral `matrix-ir` operations. Existing `accel::matrix` owns the device
NPU tile model and `hostsimd` owns the safe x86 integer kernels; duplicating the
soft-float/scalar math in a third place would create a fourth semantic reference. The
leaf must stay off the default runtime path, keep unsafe confined to `hostsimd`, and
must not claim official AME Ztt v0.6 encoding coverage before ISA-13 publishes the
delta table.

## Decision

1. **Bounded leaf crate `matrix-kernel`.** It depends only on `matrix-ir` (schema types
   `DType`, `MmaShape`) and `hostsimd` (x86 INT8 kernels); it forbids `unsafe`. It is not
   used by the default machine/CLI path and adds no profile, board, DTB, or runtime
   switch. The scalar soft-float primitives (`f32_mul`, `f32_add`,
   `f32_to_bf16_bits`, `bf16_to_f32_bits`) move here and `accel::matrix` re-exports
   them, keeping one canonical integer-only RNE implementation.
2. **Kernel surface.** Raw row-major element buffers with explicit dimensions:
   `gemm_accumulate` (`I8 -> I32` saturating to `i8` output; `Bf16`/`Fp32` with
   integer-only RNE accumulation, optional accumulate/zero-init, transpose A/B flags)
   and `transpose` (`I8`/`Bf16`/`Fp32`). Shape mismatches, zero dimensions, wrong buffer
   lengths, and unsupported types fail closed with typed errors. INT8 uses the existing
   `hostsimd::i8_row_mac` SSE2/AVX2 fast path with scalar tail/fallback; BF16/FP32 keep
   the byte-exact scalar canonical path until explicit x86 kernels are admitted, and
   report the actual backend used (`scalar` for fallback). Requested unavailable
   backends fall back deterministically to scalar; no host floating point is used.
3. **AME/MME pilot mapping.** The pilot subset follows the ADR 0062 AME-first direction:
   INT8 -> INT32 accumulation with INT8 saturating store, BF16/FP32 accumulation in
   FP32 with round-to-nearest-even, optional transpose, and static shapes in the
   `matrix-ir` 0.1 domain. Only `Exact` (INT8) and `Rne` (float) are admitted in v0.1;
   other rounding modes fail closed until the ISA-13 delta table closes them. NEMU
   `mmacc`/vectorized patterns remain the host-kernel reference for guards and scalar
   fallback; the semantic mapping is recorded as data (metadata) and never as copied
   code. NEMU is pinned at the ADR 0062 revision under Mulan PSL v2; no NEMU,
   `nexus-am-ame`, or vendor code is copied or vendored.
4. **Oracle and evidence.** The shared `matrix-ir` INT8 GEMM golden ops plus the known
   accel matrix goldens (INT8 saturation, BF16/FP32 RNE, transpose flags) are the first
   vectors; scalar vs available SSE2/AVX2 must be byte-identical across shapes and
   transpose flags, with explicit fallback tests for unavailable/oversized kernels.
   Same-host measured rows are recorded separately as evidence and are not gates.
5. **No premature ISA claim.** PERF-16 does not add a CPU profile/decoder, does not claim
   official AME v0.6 encoding equivalence, and does not replace the frozen QEMU 11.2.0
   oracle. ISA-13 owns the authoritative encoding/type delta table; QEMU-fork/NEMU
   differential closes the remaining PERF-16 acceptance rows.

## Alternatives rejected

- **Copy NEMU AME kernels or `nexus-am-ame`:** license-incompatible/undecided and creates
  a second source of truth; rejected.
- **Put host kernels in `hostsimd`:** that leaf is integer-only and dependency-free by
  contract (ADR 0038); rejected.
- **Duplicate soft-float math in a standalone crate:** creates drift against the device
  reference; rejected in favor of shared primitives re-exported by `accel::matrix`.
- **Use host floating point/FMA directly:** nondeterministic rounding across hosts and
  violates the byte-exact scalar contract; rejected.

## Follow-up mapping

- `PERF-16` owns the crate evolution, x86 FP kernels if needed, NEMU/ISA-13 differential
  vectors, and measured rows; remains open until ISA-13 delta rows close.
- `ISA-13` owns the profile/decoder/delta table.
- `ACCEL-02` owns the device lowering; `COV-14` consumes the oracle for workload checks.

## Consequences

- One reusable, unsafe-free host kernel/oracle leaf exists with fail-closed boundaries
  and shared soft-float primitives; accel behavior stays byte-identical through
  re-exported primitives.
- No frozen profile/board/DTB/oracle/ABI changes; remaining PERF-16 work is evidence and
  x86 FP optimization, not semantic unification.
