# PERF-16 closure: host matrix kernel leaf, AME/MME delta mapping, and measured rows (2026-12-30)

PERF-16 is closed. The bounded, `#![forbid(unsafe_code)]` `matrix-kernel` leaf implements
the scalar canonical model and x86 INT8 host-SIMD fast path with byte-exact scalar
fallback over `matrix_ir::{DType, MmaShape}`, shared integer-only binary32/BF16 soft-float
primitives, and fail-closed shape/buffer checks. The AME-pilot workload now runs through
scalar, SSE2, and AVX2 paths with identical pre-epilogue bytes and the shared
bias/ReLU/truncate epilogue produces the IREE/NEMU golden digest
`sha256:6eda6f6a51348a2268a6f9baa1bc68082f2a116878dc2353a3c222d08897e511`.
No frozen profile, board, DTB, ABI, checkpoint, oracle, or asset pin changes.

## Pins and mapping record

- NEMU revision/license: executed functional reference
  cfa950f26cd85780a4ee86ecb83d70ca0d45386e (gitee mirror, 2026-08-18, Mulan PSL v2) and
  GitHub research pin 812c04b88ee5aaaac6bc97e9b86c188bc8b2bd8a (ADR 0062); no code copied
  or vendored. AME Ztt v0.6 and XuanTie V0.6.0 pins and the formal instruction delta
  table are recorded in the
  [ISA-13 closure](2026-12-30-isa13-ame-ztt-pilot-closure.md) and
  [ADR 0069](../adr/0069-isa13-ame-ztt-pilot-profile.md).
- Machine-readable mapping record: [ame-delta.json](../../tools/trace/workloads/ame-delta.json)
  (schema, pin versions, delta aspects, and host-kernel delta rows) is checked by
  [test_ame_delta.py](../../tools/trace/test_ame_delta.py), which verifies the pins,
  the 19 pilot mnemonics, the eight delta aspects, all five workloads targeting
  `ame.ztt.v06`, both mapping candidates in the stock export fixture, and the presence of
  the kernel/guest evidence files.

| Host kernel surface | AME (Ztt) v0.6 | XuanTie V0.6.0 baseline | NEMU executed reference | Classified delta / validation |
|---|---|---|---|---|
| `gemm_accumulate(I8, ...)` | `mmulacc.2d` accumulates INT8 sources into INT32 with optional saturation | `mfmacc`/`mmacc` element-wise and 2-D forms | `mmacc` INT8->INT32 with vectorized host kernel | Host leaf accumulates i32 then saturates to i8; AME keeps INT32 and sets `amexsat` only on descriptor saturation. Pilot workload values are 75..121, fitting both; shared bias/ReLU/truncate epilogue gives the exact golden across scalar/SSE2/AVX2 |
| `gemm_accumulate(Bf16, ...)` | BF16 sources with FP32 accumulator, RNE soft-float | BF16 vendor form | BF16/FP32 reference paths | Host leaf returns BF16-rounded elements; all-ones 16x16x16 gives 16.0 (`0x4180`) matching ISA-13 FP32-accumulator expectation; general BF16 rounding stage is a recorded host-leaf delta |
| `gemm_accumulate(Fp32, ...)` | FP32 sources/accumulator, RNE soft-float | FP32 vendor form | FP32 reference path | Host FP32 RNE GEMM matches ISA-13 FP32 FMA semantics on shared vectors; all-ones 16x16x16 gives 16.0 (`0x41800000`) |
| `transpose` and layout flags | `mls.rm`/`mls.cm`/`mss.rm`/`mss.cm` row/column memory order | tile load/store layout | row-major host buffers | Neutral IR transpose flags cover the same layout algebra over raw buffers; `mls.rm`/`mss.rm` correspond to un-transposed row-major buffers |
| Sticky flags | `amefflags`/`amexsat` sticky context bits | vendor `mfflags`-style state | `mfflags` sticky flags | Host leaf is a pure function with no CSR/flag state; flags stay in the ISA/guest path; recorded delta |
| Backend selection | AME instruction execution in the opt-in `ame` profile | vendor CPU execution | NEMU backend | Host functions are not a wire backend or default runtime path; only INT8 uses hostsimd, all other dtypes/requests deterministically fall back to scalar |

## Same-host measured rows

Command: `cargo run -p matrix-kernel --release --example bench` on the reference host
(Linux x86_64 ubuntu 7.0.0-48-generic, rustc 1.100.1 (20ddd0171 2026-11-25)), one run,
16x16x16 shape, all-ones or fixed INT8 patterns; timings are wall-time per operation and
are load-dependent (not cross-host comparable).

| DType | Requested | Used | Iterations | ns/op |
|---|---|---|---:|---:|
| i8 | scalar | scalar | 200000 | 9716 |
| i8 | sse2 | sse2 | 200000 | 3044 |
| i8 | avx2 | avx2 | 200000 | 2743 |
| fp32 | scalar | scalar | 20000 | 227466 |
| fp32 | sse2 | scalar | 20000 | 228098 |
| fp32 | avx2 | scalar | 20000 | 228121 |
| bf16 | scalar | scalar | 20000 | 216345 |
| bf16 | sse2 | scalar | 20000 | 216069 |
| bf16 | avx2 | scalar | 20000 | 216327 |

The INT8 AVX2/SSE2 rows show the host-SIMD fast path over scalar; FP32/BF16 rows confirm
deterministic scalar fallback for requested x86 backends. The benchmark prints JSON rows
with `schema=simir.perf16-bench/0.1` and asserts the all-ones FP32/BF16 results.

## Tests and gates

- [matrix-kernel/lib.rs](../../src/rust/matrix-kernel/lib.rs): 7 unit tests, including the
  new `ame_pilot_golden_matches_scalar_and_hostsimd_paths` (shared golden across
  scalar/available x86 backends, raw range 75..121, INT8 saturation boundary in the
  existing shared-golden test, BF16/FP32 all-ones ISA-13 vectors), plus the existing
  scalar-vs-hostsimd shape/transpose/accumulate equivalence matrix, fallback bounds,
  fail-closed shape/buffer errors, soft-float known vectors, and BF16/FP32 goldens.
- [test_ame_delta.py](../../tools/trace/test_ame_delta.py): 5 hermetic tests covering the
  delta record, pins, mnemonics/aspects, workload/export candidates, and evidence files;
  wired into [check.sh](../../scripts/check.sh) next to the COV-14 trace tests.
- Opt-in/default off and memory bounds: the crate depends only on `matrix-ir` and
  `hostsimd`, forbids unsafe code, is not wired into the default machine/CLI runtime path,
  and `accel::matrix` re-exports only the shared soft-float primitives; no primitive or
  ffically frozen profile/board/DTB/oracle pin changed.
