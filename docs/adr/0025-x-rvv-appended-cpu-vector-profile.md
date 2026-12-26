# 0025 — X-RVV: appended CPU vector profile (`rvv`, Zve64x integer-first, VLEN=128)

Date: 2026-12-26. Status: accepted and implemented 2026-12-26 (VEC-01: profile, CLI,
checkpoint section, ISA decode/encode/format + MC corpus, hart execution, guests and
differential gate; staged plan in [docs/notes/x-rvv-profile-plan.md](../notes/x-rvv-profile-plan.md)).
Follows the append-only profile pattern of ADR 0014/0017/0019/0020/0021; amends the
`docs/PLAN.md` standing scope line that kept CPU `V` out of scope (NPU `Zve/Zvt` stays
Coral-NPU-only, A-track). Frozen profiles, `testkit::ORACLE_CPU`, guest harnesses,
checkpoint payloads and existing gate files are untouched; no new Cargo dependency, no
`unsafe`, no `SIMIR_*` runtime switch.

## Context
- Owner chose a **new appended CPU profile** for vector (not mutating `c5`, not NPU-only).
- Standing scope excluded CPU `V` and `docs/track/ISA.md` marked RVV/Zve/Zvt out of scope.
- Full `V` first is a large ISA + softfloat surface: vector FP adds NaN/rounding/FMA
  determinism questions, and a decoupled/OoO functional engine would break the
  one-step-precise checkpoint/GDB/trace contract. Host SIMD (NEMU-style intrinsics) is
  host acceleration, gated on measured profiling (ongoing) in
  [docs/track/HOST-ACCEL.md](../track/HOST-ACCEL.md).
- The extension bit space is append-only: 18 bits exist (I..H, bit 17 is H); earlier
  profile bitmasks (c5 0x0eff, x1 0x3fff, x2 0x7fff, aia 0x1ffff, h 0x27fff, h-virt
  0x3ffff) must not change.

## Decision
1. **New appended profile `rvv`** (`--profile rvv`): base `x2` (bits 0..14 = 0x7fff) plus
   a new appended `Extension::Zve64x` at bit 18 (0x40000), profile bits `0x47fff`.
   No H/AIA in the first profile; later combinations (e.g. `rvv` + AIA/H) only by a new
   ADR. `profile` binding and fail-closed cross-profile restore follow existing rules.
2. **First-profile scope: RVV 1.0 integer vector subset `Zve64x`** at fixed VLEN=128,
   ELEN=64, LMUL 1/8..8, SEW 8/16/32/64: `vsetvli`/`vsetivli`/`vsetvl`, vector CSRs
   (`vstart` 0x008, `vxsat` 0x009, `vxrm` 0x00a, `vcsr` 0x00f, `vl` 0xc20, `vtype` 0xc21,
   `vlenb` 0xc22), `mstatus.VS` gating, integer arithmetic/mask/permutation/reduction
   ops with pinned order, and unit/strided/indexed/fault-only-first vector memory ops
   with precise `vstart` traps. Tail-agnostic/mask-agnostic policy is pinned to the
   probed QEMU 11.1.3 behavior at slice S0 (never guessed).
3. **Non-goals in the first profile:** vector FP (`Zve64f`/`Zve64d`/full `V`) — separate
   ADR with a softfloat determinism contract; Zvt/matrix in the CPU hart (NPU/A-track
   only); RV32; host-SIMD fast path (HOST-ACCEL gates, profiling ongoing);
   functional decoupling or OoO retire (timing-only vocabulary); GDB vector-register
   support (optional later follow-up). Functional execution stays synchronous and
   precise: one architectural vector instruction commits per step, same as scalar.
4. **New oracle and gates:** `ORACLE_RVV_CPU` derived from frozen `ORACLE_CPU` and
   defined in a new test file (like `ORACLE_H_VIRT_CPU` in `h_virt_guest.rs`), probed
   against frozen QEMU 11.1.3 at S0; new `tests/guest-rvv/` differential suite
   (`simctl/tests/rvv_guest.rs`), checkpoint split/resume gate, MC cross-check corpus
   extension (`mc_xcheck.rs`, optional but expected for new encodings).
5. **State/checkpoint:** append a profile-bound `rvv` section (32 x VLEN = 512 B vector
   register file + vector CSR words + `mstatus.VS`-related bits) with fail-closed
   profile binding; frozen payload lengths (c5/x1/x2 1226 B, aia 1358 B, h 1451 B,
   h-virt 1689 B) unchanged; `STATE_ABI` stays 2 unless implementation proves a bump is
   required (then a new ADR).
6. **Staged delivery (each slice lands with its tests/docs):** S0 oracle/probe
   (`vlen=128`, vector flags, agnostic policy, `mstatus.VS` behavior); S1 extension bit,
   profile const, CLI `--profile rvv`, checkpoint section binding; S2 decode/encode/
   format + `vset*`/CSR legality (MC corpus); S3 integer vector execution + precise
   traps/memory ordering; S4 trace/timing event integration; S5 guests + checkpoint
   gate + docs/trackers.

## Alternatives rejected
- **Mutate `c5` or add V bits into existing profiles:** breaks frozen bitmasks,
   DTB/gate digests and checkpoint identity (fail-closed restore).
- **Full `V` including vector FP first:** large surface; softfloat vector semantics and
   determinism need their own ADR; integer-first gives an early, bit-exact gate.
- **NPU-only `Zve/Zvt` and no CPU profile:** owner chose a new CPU profile; NPU
   `Zve/Zvt` remains A-track/Coral-NPU-only and is unaffected.
- **Decoupled/OoO functional vector engine:** breaks one-step-precise trace/GDB/
   checkpoint contract; decoupling belongs in the timing model (ADR 0026).
- **AVX2/SSE host backend up front (NEMU-style):** host acceleration needs the four
   HOST-ACCEL gates; profiling (decode/exec/memory/vector hotspots) is ongoing and
   must land first; `unsafe` intrinsics only in an isolated leaf with scalar fallback.

## Consequences
- `docs/PLAN.md` scope line updated; `X-RVV` row added as `open`; `docs/track/ISA.md`
   vector row updated; open issue row added in `docs/track/ISSUES.md`; detailed plan in
   [docs/notes/x-rvv-profile-plan.md](../notes/x-rvv-profile-plan.md).
- No code, no profile bit set, no oracle string, no gate or asset change yet; existing
   gates and caches stay valid.
