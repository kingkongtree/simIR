# 0062 — XuanTie C950 enhanced MME and AME v0.6 feasibility decision

Date: 2026-12-30. Status: accepted as the ISA-12 research/feasibility closure. No CPU
profile bit, decoder, CSR, board, DTB, checkpoint layout, frozen oracle, or toolchain pin
changes. Implements the direction in
[ADR 0061](0061-iree-matrix-fusion-npu-codesign.md); supersedes only the matrix-target
part of the ADR 0055 exclusion as an opt-in research candidate (VME/Zvt RVV patches stay
out of scope).

## Research pins

All revisions below are research pins for the feasibility gate, not frozen product
pins. License and provenance are recorded so no third-party code or spec text is vendored
without a later admission decision.

- **Community AME target:** `riscv/riscv-attached-matrix-extension` release `v0.6`
  ("AME (Ztt) v0.6"), commit
  `8d27acdcee7a189aad4e2907412e0c40a9d4b9e2` (2026-08-16), license CC-BY-4.0. The
  generated encoding table lists 138 instructions (1 fixed, 4 R1, 38 R2, 95 R3; zero
  exact decode duplicates and zero partial overlaps), using opcode `0x2b`, `funct3=0`,
  matrix/source registers `ms`, destination registers `md`, accumulator registers `acc`,
  scalar operands `.x`, element-width forms `.ew`, and 2-D multiply forms `.2d`. The v0.6
  release notes relax AME memory alignment, follow RVWMO, and simplify the memory and
  matrix-multiply instruction sets. This is still a draft community proposal, not a
  ratified extension.
- **XuanTie C950/MME baseline:** `XUANTIE-RV/riscv-matrix-extension-spec` commit
  `56d280aaa3641e4b935564f48942467018e498af` (master, last push 2026-04-01), license
  Apache-2.0; `README.md` and `spec/header.adoc` identify "RISC-V Matrix Extension
  Specification Proposal V0.6.0" (revdate 12/2024, development-state preview). It
  separates source tile registers from accumulation registers, allows
  `msettilem/k/n` row/column shapes, adds element-wise instructions for operator fusion,
  and includes `mfmacc`/`mmacc`, load/store `mla..mlct`/`msa..msct`, `mpack`,
  `mrelease`, `mslide`, `mzero`, plus ResNet50/GEMM demos. The repository does not
  publish a separately versioned "C950 enhanced MME" binary encoding addendum; exact
  C950 enhancement deltas must be obtained or explicitly bounded to the public V0.6.0
  baseline before any vendor-parity claim.
- **Functional backend reference:** `OpenXiangShan/NEMU` master commit
  `812c04b88ee5aaaac6bc97e9b86c188bc8b2bd8a` (2026-12-30), license Mulan PSL v2.
  `configs/fragments/ext/ame-matrix.config` sets `CONFIG_RV_AME=y`; implemented groups
  include `minit`, `msettile{m,k,n,i}`, `msetcfg`/`mgetcfg`, `msyncreset`,
  `mrelease`, `macquire`, `mfence`, `mla..mlct`/`msa..msct` and scaled variants,
  `mmacc`, `mzero`; types cover INT4/UINT4/INT8/UINT8/INT32/FP16/BF16/FP32/TF32/
  FP8E4M3/FP8E5M2 plus scaled MX/NVFP4 metadata; FP operations use explicit rounding
  modes and sticky `mfflags`; `CONFIG_AME_MMACC_VECTORIZE` provides `restrict`/GCC
  ivdep/`__builtin_fmaf` auto-vectorized INT8 and FP matrix kernels with finite/overflow
  guards and scalar/softfloat fallback. NEMU mnemonic/API names differ from official
  AME Ztt v0.6 (for example `mmacc` versus `mmulacc.2d`/`mmulacc.ew`/`mmove*`), so NEMU
  is a semantics and host-vectorization reference, not by itself an AME Ztt v0.6
  encoding oracle.
- **Toolchain/emulator feasibility:** `ruyisdk/llvm-project` has fork branches `AME`
  (`29fefa0fe603e052c5f3456f208a484e7ad39076`, 2026-08-20) and `ame0p6`
  (`6de2070f17efcd683d041aa883c7cb1228d44821`); `ruyisdk/qemu` has fork branch
  `ame-0.6` (`6412f1f1cac57f99460cdf689c52c16c62825e0e`); `ruyisdk/AME-operator` (MIT)
  was active 2026-12-02. These are fork branches, not upstream LLVM/QEMU: the frozen
  QEMU 11.2.0 oracle has no AME. `OurCompArchGroup/nexus-am-ame` (commit
  `3a229298683c40244ff076b65523517a8fad9c16`) hosts NEMU/XSAI test cases including
  `ame-mmacc` and capability-gated FP8 cases, but exposes no declared license in its
  repository metadata; its sources must not be copied without a license resolution.
- **Auxiliary references:** XuanTie spec README names QEMU `x-matrix=on` flags and the
  GEM5-RVME simulator; no frozen simIR oracle uses them.

## Decision

1. **Feasibility verdict: proceed with a gated AME-first pilot, with C950 MME as the
   vendor baseline map.** The canonical normative direction for new work is official
   AME Ztt v0.6 (`8d27acd`), while XuanTie's V0.6.0 proposal and NEMU's backend define
   the baseline instruction semantics, data types, configuration/CSR shape, rounding, and
   fusion vocabulary to check first. No full 138-instruction adoption and no C950-only
   encoding profile is admitted here.
2. **No binary-compatibility assumption across the three references.** A formal
   instruction/encoding/type/capability delta table must be produced and checked against
   the pinned LLVM `AME`/`ame0p6` branch, QEMU `ame-0.6` branch, and NEMU backend before
   decode/encode work. Differences in mnemonic names, opcode selectors, alignment
   rules, RVWMO effects, AMU busy/sharing exceptions, rounding/flag behavior, and
   scaled-type capability bits are first-class gate items, not assumed equal.
3. **AME-first profile and type subset proposal for the pilot.** Start with the official
   AME v0.6 field-based forms needed by IREE matrix/fusion workloads:
   configuration/type (`msettyp`/`mgettyp`, tile/acc state), register move and load/store
   (including packed/square/strided variants once decode is pinned), integer
   `mmulacc.2d`/element-wise INT8→INT32, and FP16/BF16/FP32 accumulation-compatible forms
   where the delta table closes. Capability-gated FP8/TF32 and vendor-only C950
   extensions stay later capabilities. The pilot is an opt-in research profile only; all
   frozen RVA23/RVV profiles and the QEMU 11.2.0 oracle remain unchanged.
4. **Two execution paths remain distinct.** ISA-13 implements the CPU-facing AME pilot
   (decode/execute/CSR/tensor+accumulator state/checkpoint legality). PERF-16 implements
   the host x86 auto-vectorized/tensorized kernel leaf referencing NEMU's AME backend
   patterns (finite/overflow guards, FMA rounding modes, scalar fallback, differential
   vectors) and the AME subset above. ACCEL-01/ACCEL-02 stay separate accelerator-domain
   work and make no CPU ISA claim.
5. **License and evidence boundaries.** AME spec text is CC-BY-4.0, XuanTie spec is
   Apache-2.0, NEMU is Mulan PSL v2, AME-operator is MIT; `nexus-am-ame` has no declared
   license and cannot be copied. The pilot must recreate independent tests from the
   pinned specs and approved references, not vendor NEMU/QEMU/XuanTie code. Upstream-sync
   registration is required at implementation admission, not in this research ADR.

## Admission gates and follow-up work

- `ISA-13` (Open) owns the pilot: pinned LLVM/QEMU/NEMU toolchain purpose probes,
  encoding/type delta table, opt-in profile/CSR/decode/execute, checkpoint identity and
  split/resume, golden/QEMU-fork/NEMU differential, fail-closed negative cases, and the
  C950 enhancement boundary. No frozen profile/board/DTB/oracle pin moves.
- `PERF-16` (Open) consumes the same delta table and NEMU backend as the host kernel
  reference; its acceptance now explicitly requires NEMU-vector parity and byte-exact
  scalar fallback before any x86 speedup claim.
- `COV-14` tests the instruction set through AME-operator/NEMU-style seeds and
  IREE-derived workloads only after `ISA-13` publishes the opt-in pilot profile or a
  trace-driven backend contract route.
- `ISA-12` closes as research complete; no ISA decoder/profile claim is made until
  `ISA-13` meets its gates.

## Alternatives rejected

- **Adopt VME/Zvt or other RVV-based matrix patches:** outside the owner direction and
  this track.
- **Treat NEMU `mmacc` as official AME Ztt v0.6 oracle:** mnemonic/encoding deltas exist;
  differential requires an explicit translation table and a second oracle.
- **Use QEMU/LLVM fork branches as frozen oracle:** they are research branches; QEMU is
  GPL-2.0 external tooling and neither is the frozen QEMU 11.2.0 oracle.
- **Claim the unpublished "C950 enhanced MME" addendum equals public V0.6.0:** the
  public repo does not provide that addendum; keep exact C950 enhancement claims bounded.

## Consequences

- ISA-12 research closes with pinned references, a normative AME-first direction, a
  documented vendor/backend delta obligation, and explicit license constraints.
- Subsequent implementation is split into ISA-13 (pilot profile/ISA), PERF-16 (host
  kernels), and COV-14 (workloads); no runtime, profile, or dependency change occurs from
  this ADR.
