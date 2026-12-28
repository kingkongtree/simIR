# 0055 — Accelerator ISA domain boundary and exclusion (Zve/Zvt, Coral NPU matrix/tensor)

Date: 2026-12-28. Status: accepted; closes ISA-07 with a recorded exclusion (no CPU
instruction, CSR, profile bit, board, DTB, or workload claim for NPU Zve/Zvt or Coral
NPU matrix/tensor). Planning record only: no runtime behavior, `SIMIR_*` switch, Cargo
dependency, profile bit, board preset, DTB byte, or workload pin changes. Builds on
[ADR 0025](0025-x-rvv-appended-cpu-vector-profile.md),
[ADR 0036](0036-deterministic-npu-accelerator-domain.md),
[ADR 0037](0037-matrix-tile-accelerator-domain.md),
[ADR 0039](0039-gpu-simt-domain.md) (SIMT domain), and
[ADR 0046](0046-r2-scope-vector-timing-exploratory-tests-and-linux-gates.md).

## Context

The owner approved starting the CPU-executed accelerator ISA scope evaluation on
2026-12-28; any accepted subset still needs a pinned manual revision. ISA-07 asks whether
NPU `Zve`/`Zvt` execution and Coral NPU matrix/tensor instructions belong in CPU ISA scope
or stay in the separate deterministic `virt-accel`/`virt-simt` domains. The release
already has:

- CPU vector profiles `rvv` (Zve64x integer, RVV 1.0 subset, VLEN=128) and `rvv-fp`
  (full V vector FP) with the Linux `simd` initrd gate (ADR 0025, ADR 0046);
- the deterministic NPU accelerator domain on `virt-accel` with a command queue,
  ITCM/DTCM, DMA, and the ACC-02 matrix-tile submodule (16 `mt` registers, INT8/BF16/FP32
  tile operations, additive MMIO registers `0x48..0x64` and commands 5–8) modeled as
  device state rather than CPU instructions/CSRs (ADR 0036, ADR 0037);
- the deterministic SIMT mailbox domain on `virt-simt` (ADR 0039).

The staged Coral NPU reference (`google-coral/coralnpu` main
`4fbfcb1f989645206d99d3b6af012f85695eeab7`, 2026-12-18, Zvt v0.5) describes itself as
RV32IMF + `Zve32x` (with `Zicsr`/`Zifencei`/`Zbb`) and an **experimental, optional**
Vector Matrix Extension (VME / Zvt) on `VmeCoreMini`; its Zvt tests reference a Zvt §12
internal layout (`mtype` CSR, `mset*` configuration instructions, tile-load/store and
vector-matrix instructions such as `vtmmu`/`vtmms`/`vtfmm`/`vtmv.v.t`).

## Decision

1. **No CPU-executed accelerator ISA subset is accepted; recorded exclusion.** This
   release adds no CPU instruction decode/execution/CSR/profile-bit/board/DTB/workload
   claim for NPU `Zve`/`Zvt` or Coral NPU matrix/tensor forms. Frozen profile masks,
   `base`/`rvv`/`rvv-fp` semantics, boards, DTB bytes, checkpoint identities, and workload
   pins stay unchanged. ISA-07 closes by boundary ADR plus the published audit, matching
   the ISA-11/PLAT-02 exclusion pattern.
2. **The boundary is mapped explicitly.** The full candidate-by-candidate matrix with
   evidence is in
   [docs/audits/2026-12-28-isa07-accelerator-isa-exclusion.md](../audits/2026-12-28-isa07-accelerator-isa-exclusion.md):
   - **CPU RVV (`Zve64x`/`V`)** is already a ratified CPU profile contract (`rvv`,
     `rvv-fp`) with decode, execution, and Linux `simd` guest evidence; it is not
     extended by this ADR.
   - **NPU `Zve32x` / RV32IMF_Zve32x** is the Coral NPU's RV32 vector configuration, not a
     CPU RV64 profile; the release keeps CPU RV64 profiles unchanged and does not publish
     a CPU RV32 profile. `Zve32x` assembly is accepted by the frozen LLVM 21 toolchain as
     a standard extension, but no CPU execution, guest gate, or profile is added.
   - **`Zvt` (VME, v0.5)** is an experimental Coral NPU-specific vector-matrix extension
     with its own `mtype`/configuration CSRs and tile instructions; no ratified/pinned
     manual revision is available in this release and frozen LLVM 21/QEMU 11.1.3 do not
     recognize it (clang rejects `-march=..._zvt`, `llvm-mc` rejects `+zvt`/`vtmmu`,
     QEMU rejects `rv64,zvt=true`). It stays outside CPU ISA scope.
   - **Coral NPU matrix/tensor operations** stay in the separate deterministic accelerator
     domains: `virt-accel` ACC-01/ACC-02 command/register/DMA flow (`accel::matrix`, MMIO
     plus TCM and checkpoint state) and `virt-simt` for SIMT; no CPU opcode or CSR path is
     introduced. Their golden-model/Rust-test evidence is golden-model and Linux-guest
     tested via the R2 `simd`/`simt` initrd gate, not a CPU ISA decode claim.
3. **No device or workload delta now.** The existing `virt-accel`/`virt-simt` boards and
   `simd`/`simt` gates remain the accelerator evidence surface. Adding a future CPU
   accelerator subset requires a new owner-approved issue and ADR with: a pinned ratified
   or versioned manual revision, LLVM 21 encoding support, a QEMU/guest-oracle path or
   recorded exclusion, decode/execute/CSR legality tests, and an explicit decision on
   checkpoint/profile identity.
4. **Toolchain/oracle limits are recorded, not hidden.** The frozen QEMU 11.1.3 oracle has
   no `zvt` CPU property and no Zvt/matrix instruction model; the staged Coral NPU source
   is a reference checkout (not vendored code/RTL), and its experimental VME status is the
   evidence basis for the exclusion.

## Alternatives

- **Add CPU `Zvt` decode/execute now:** rejected; no pinned ratified/versioned manual
  revision is fixed for this release, LLVM 21 assembler and QEMU 11.1.3 reject the
  extension, and no guest/oracle evidence exists.
- **Add a CPU RV32_Zve32x profile for Coral NPU:** rejected; the release CPU profile
  family is RV64, the Coral target is an accelerator domain (RV32IMF+Zve32x with its own
  ITCM/DTCM and command queues), and no consumer or oracle gate is pinned; adding a
  profile would change frozen profile identity without evidence.
- **Move matrix/tensor work from `virt-accel` into CPU instructions/CSRs:** rejected;
  violates ADR 0036/0037's separate deterministic-domain contract and would duplicate the
  ACC-02 golden matrix evidence.
- **Keep ISA-07 open with no boundary statement:** rejected; the assessment is complete,
  the boundary and exclusions are explicit, and any future subset has a named intake path.

## Consequences

- ISA-07 closes with a recorded exclusion; R2 has no remaining Open rows.
- No source, board, DTB, profile, checkpoint, script, or workload pin changes are made by
  this ADR; all frozen asset digests and gate pins stay as recorded.
- CPU vector claims remain the ratified `rvv`/`rvv-fp` profiles; NPU matrix/tensor claims
  remain the deterministic `virt-accel`/`virt-simt` domains and their Linux gates.
