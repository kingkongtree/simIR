# 0035 — Full V vector floating point: appended `rvv-fp` profile and determinism contract

Date: 2026-12-26. Status: accepted and implemented 2026-12-26 (VEC-02: determinism
contract, decode/reference model with edge vectors, appended profile, checkpoint binding,
guests and QEMU differential). Follows ADR 0025 and the append-only profile pattern of
ADR 0014/0017/0019/0020/0021; supersedes the ADR 0025 non-goal that deferred vector FP.
Frozen profiles, `testkit::ORACLE_CPU`, guest harnesses, checkpoint payloads and existing
gate files are untouched; no new Cargo dependency, no `unsafe`, no `SIMIR_*` runtime
switch.

## Context
- ADR 0025 froze `rvv` as Zve64x integer-only at VLEN=128, ELEN=64 and left vector FP
  (`Zve64f`/`Zve64d`) and full V for a separate ADR with a softfloat contract.
- Vector FP adds determinism hazards absent from integer vector code: NaN payload and
  signaling propagation, dynamic rounding mode and accrued exception flags, fused FMA
  rounding, round-to-odd narrowing, reciprocal/square-root estimates, and host floating
  point differing across targets and compilers.
- Enlarging `rvv` would change its bitmask, DTB, checkpoint identity and frozen oracle
  behavior; vector FP needs its own appended profile and evidence.

## Decision
1. **Appended `Extension::V` at bit 19** and a new profile `rvv-fp`:
   `--profile rvv-fp` = `rvv` bits (`0x47fff`: base + Svadu + Zve64x) + V (`0x80000`) =
   `0xc7fff`. VLEN=128, ELEN=64. `misa` advertises V (bit 21). DTB advertises `v` after
   `c` plus `zve32f`, `zve32x`, `zve64f`, `zve64d`, `zve64x`. Frozen profile bitmasks
   (`base` through `rvv`) and `ORACLE_CPU`/`ORACLE_RVV_CPU` strings stay unchanged.
2. **Scope:** full V floating-point instructions at SEW=32/64:
   - single-width f32/f64 arithmetic (`vfadd`, `vfsub`, `vfrsub`, `vfmul`, `vfdiv`,
     `vfrdiv`, `vfmin`, `vfmax`, `vfsgnj{,n,x}`), FMA family, `vfsqrt`, `vfrec7`,
     `vfrsqrt7`, `vfclass`, FP compares, `vfmerge`, `vfmv.v.f`, `vfslide1up/down`,
     `vfmv.f.s`, `vfmv.s.f`, and FP reductions;
   - widening f32->f64 binary/FMA/reductions and widening/narrowing conversions,
     including SEW16 integer<->f32 and SEW32 integer<->f64;
   - SEW16 floating-point single-width, widening FP-to-FP and narrowing FP-to-FP are
     illegal (no `Zvfh`).
   Vector FP instructions require `Extension::V`, `mstatus.FS != Off` and
   `mstatus.VS != Off`; integer vector instructions still require `Extension::Zve64x`.
   A malformed FP encoding, reserved selector, reserved dynamic `frm >= 5` (checked on
   every vector FP instruction, including fixed-rounding, compare, move and merge forms),
   or illegal SEW/LMUL/register alignment traps with cause 2.
3. **Determinism contract (F1):**
   - **Reference model:** all vector FP element semantics live in the pure scalar
     `isa::extensions::vector_fp` reference using only integer arithmetic from
     `isa::extensions::fp`; core `hart` loops these helpers over active lanes in
     ascending index order. No host floating point is used in core semantics.
   - **Format and NaN:** IEEE 754 binary32/binary64; canonical quiet NaN is `0x7fc00000`
     / `0x7ff8000000000000`. A signaling NaN input raises `NV` and produces the canonical
     quiet NaN; quiet NaN propagation produces the canonical quiet NaN. `vfmin`/`vfmax`
     return the non-NaN operand when one operand is NaN and canonical quiet NaN when both
     are NaN (sNaN raises `NV`); signed-zero ordering matches RISC-V. Sign-injection
     operations copy bits without raising flags.
   - **Rounding and flags:** dynamic `frm` 0..4 selects RNE/RTZ/RDN/RUP/RMM; fixed
     rounding instructions use their specified mode. FMA is single-rounding. `NV`, `DZ`,
     `OF`, `UF`, `NX` accrue into `fcsr.fflags`; flags from masked-off lanes are not
     raised. `mstatus.FS` becomes dirty only when a new flag bit is raised; `vfmv.f.s`
     writes a NaN-boxed f32 destination register and marks FS dirty. Every vector FP
     instruction marks `mstatus.VS` dirty. Scalar FP sources are unboxed (non-NaN-boxed
     f32 reads as canonical quiet NaN).
   - **Round-to-odd:** `vfncvt.rod.f.f.w` uses an internal ROD mode (not an architectural
     `frm` value) that forces the truncated significand LSB to one on inexact results and
     saturates overflow to the largest finite value with `OF|NX`.
   - **Estimates:** `vfrec7`/`vfrsqrt7` use the RVV 1.0 7-bit lookup tables and special
     cases (`±0` -> `±inf` with `DZ`, `±inf` -> `±0`, NaN canonicalization, negative
     `vrsqrt7` -> canonical qNaN with `NV`), pinned to the QEMU 11.1.3 oracle.
   - **Execution order and masking:** lanes execute in ascending order; reductions start
     from `vs1[0]` and accumulate only active masked lanes sequentially with `vstart`
     required to be 0; `vfmerge` writes all body lanes (mask selects scalar vs `vs2`),
     tail undisturbed; `vfmv.f.s` ignores `vl`/`vstart`; `vfmv.s.f` writes lane 0 when
     `vstart < vl`; memory operations follow the existing vector precise-`vstart` rules.
   - **Reference vectors (also pinned in unit tests):** `1.0f32 + 2^-24` gives
     `0x3f800000` with `NX` under RNE/RTZ/RDN, `0x3f800001` with `NX` under RUP/RMM;
     `qNaN + 1.0` gives `0x7fc00000` with no flags, `sNaN + 1.0` gives `0x7fc00000` with
     `NV`; `(1+2^-23)*(1-2^-24) - 1` fused gives `0x337ffffe` with no flags while
     non-fused gives zero; `f64` `1+2^-24` narrows to `0x3f800000` (RNE) and
     `0x3f800001` (RUP or ROD), overflow under ROD gives `0x7f7fffff` with `OF|NX`;
     `frec7(min_subnormal)` overflows to infinity (RNE) or max finite (RTZ) with `OF|NX`.
4. **Softfloat boundary:** core execution may call only integer-based `isa::fp` and
   `isa::vector_fp` helpers. Host floating point is allowed only outside architectural
   semantics (for example guest expected-value derivation or external oracle tooling).
   Any future host-SIMD acceleration remains behind the HOST-ACCEL gates and must match
   this bit-exact contract; no host SIMD is used here.
5. **State and checkpoint:** the existing `rvv` checkpoint section already carries the 32
   vector registers, vector CSRs and `mstatus.VS`; scalar `f[32]`, `fcsr`, `frm` and
   `fflags` are already in the base hart state. No new section, payload-size change or
   `STATE_ABI` bump is needed. Profile binding fails closed: an `rvv-fp` checkpoint
   restores only under `rvv-fp`; `rvv` and earlier checkpoints are rejected under
   `rvv-fp`, and `rvv-fp` checkpoints are rejected under earlier profiles.
6. **Oracle and gates (F3):** local `ORACLE_RVV_FP_CPU` in
   `simctl/tests/rvv_fp_guest.rs` is the frozen `ORACLE_RVV_CPU` with `zve64x=true`
   replaced by `v=true`. New `tests/guest-rvv-fp/` guests cover the full op digest
   (`rvv_fp`), illegal-instruction matrix (`illegal`), `rvv`-profile gating (`gate`, run
   against `ORACLE_RVV_CPU`), and FP/vector checkpoint split/resume (`checkpoint`);
   `rvv_fp_guest.rs` requires QEMU 11.1.3 and simIR agreement, profile gating, byte-identical
   checkpoint bytes and cross-profile rejection. `isa::vector_fp` unit tests pin the edge
   vectors above. Full `scripts/check.sh` remains the gate.

## Alternatives rejected
- **Add vector FP to `rvv`:** changes its bitmask, DTB, oracle behavior and checkpoint
  identity, weakening the frozen integer-first contract.
- **Use host f32/f64 arithmetic in hart execution:** host rounding, NaN payloads, FMA
  contraction and exception behavior differ across platforms and violate determinism.
- **Hard-code IEEE semantics without the QEMU oracle:** `vfrec7`/`vfrsqrt7`, ROD overflow
  and NaN canonicalization are architecture-pinned details that require differential
  evidence.
- **Include `Zvfh`/FP16 or a `Zve64f`-only profile:** enlarges the surface without a
  separate requirement; SEW16 FP remains illegal under full V.
- **Add a new checkpoint section or ABI bump:** unnecessary because existing vector and
  scalar FP state already cover the architectural state.

## Consequences
- `rvv` stays integer-only; `rvv-fp` is an independently evidenced full-V profile with a
  deterministic integer-only softfloat contract, QEMU 11.1.3 differential, checkpoint
  split/resume and edge-vector unit tests.
- VEC-02 closes; vector FP and full V are no longer listed as release exclusions, while
  `Zvfh`/FP16, `Zve64f`-only profiles, RV32 and host SIMD remain outside this release.
- Documentation updates in `docs/ISA.md`, `docs/CLI.md`, `docs/FEATURES.md`,
  `docs/VERIFICATION.md`, architecture/developer docs, TODO and KB follow in the same
  change.
