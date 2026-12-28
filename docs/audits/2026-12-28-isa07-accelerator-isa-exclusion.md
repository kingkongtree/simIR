# ISA-07 accelerator ISA boundary audit and recorded exclusion (2026-12-28)

Scope: closes `ISA-07` (accelerator ISA domains: NPU `Zve`/`Zvt` and Coral NPU
matrix/tensor) from the [decision triage](2026-12-28-decision-todo-triage.md) under
[ADR 0055](../adr/0055-accelerator-isa-domain-boundary-exclusion.md). The result is a
published boundary matrix and a recorded exclusion: **no CPU-executed NPU `Zve`/`Zvt` or
Coral NPU matrix/tensor instruction, CSR, profile bit, board, DTB, or workload is added
and no CPU ISA claim is made.** Basis: owner 2026-12-28 approval, [ADR 0025](../adr/0025-x-rvv-appended-cpu-vector-profile.md),
[ADR 0036](../adr/0036-deterministic-npu-accelerator-domain.md),
[ADR 0037](../adr/0037-matrix-tile-accelerator-domain.md),
[ADR 0039](../adr/0039-gpu-simt-domain.md), [ADR 0046](../adr/0046-r2-scope-vector-timing-exploratory-tests-and-linux-gates.md),
the staged Coral NPU checkout `google-coral/coralnpu` main commit
4fbfcb1f989645206d99d3b6af012f85695eeab7 (2026-12-18, Zvt v0.5; reference only, not
vendored), LLVM 21.1.8 (`clang-21`, `llvm-mc-21`), and QEMU 11.1.3.

## Boundary matrix

| Candidate | Scope decision | Evidence / placement |
|---|---|---|
| CPU RVV `Zve64x` | Covered as CPU profile, not ISA-07 extension | `rvv` profile (Zve64x integer, RVV 1.0 subset, VLEN=128) and `rvv-fp` (full V FP); decode/execute unit tests, Linux `simd` initrd gate, QEMU marker/checksum parity (ADR 0025, ADR 0046) |
| NPU `Zve32x` / RV32IMF_Zve32x | Excluded from CPU ISA scope; accelerator/NPU configuration | Coral NPU README lists RV32IMF_Zve32x with `Zicsr`/`Zifencei`/`Zbb`; the release CPU profile family is RV64 (`base`/`rvv`/`rvv-fp`), and no RV32 CPU profile or guest gate is pinned. LLVM 21 accepts `--target=riscv32 -march=rv32imf_zve32x_zicsr_zifencei_zbb`, but that is toolchain acceptance only, not CPU execution evidence |
| Experimental VME / `Zvt` v0.5 (`mset*`, `mtype`, tile ops) | Excluded from CPU ISA scope | Coral NPU `doc/overview.md` labels VME/Zvt as an **experimental, optional** extension (`VmeCoreMini`); Zvt tests reference a §12 internal layout (19 Zvt instructions, `msetmtype`/`msettn`/`msettm`/`msettk`/`msetmtypei`, tile load/store and vector-matrix operations). No pinned ratified/versioned manual revision; LLVM 21 rejects `-march=..._zvt` and `llvm-mc -mattr=+zvt`/`vtmmu`; QEMU 11.1.3 rejects `-cpu rv64,zvt=true` (property not found). No guest or oracle path exists |
| Coral NPU matrix/tensor operations | Kept in separate deterministic accelerator domains | `virt-accel` ACC-01 command queue/TCM/DMA plus ACC-02 matrix tile submodule (16 `mt` registers, INT8/BF16/FP32 tile operations, additive MMIO `0x48..0x64`, commands 5–8, checkpoint state) per ADR 0036/0037; `virt-simt` SIMT mailbox per ADR 0039. They are device-domain contracts, not CPU instructions/CSRs |
| CPU-executed matrix/tensor ISA (`Zvt` or vendor NPU opcodes) | No subset accepted | No ratified or pinned manual revision, no LLVM assembler support, no QEMU oracle, and no frozen profile/CSR layout; accepting one would require a new owner-approved issue/ADR and decode/execute/guest evidence |

## Toolchain and oracle evidence

- `clang-21 --target=riscv64 -march=rv64gc_zvt` fails with
  `unsupported standard user-level extension 'zvt'`.
- `echo "vtmmu v0, v1" | llvm-mc-21 -triple=riscv64 -mattr=+zvt -show-encoding` reports
  `'+zvt' is not a recognized feature` and `unrecognized instruction mnemonic`.
- `qemu-system-riscv64` (frozen 11.1.3) with `-cpu rv64,zvt=true` fails with
  `Property 'rv64-riscv-cpu.zvt' not found`.
- `clang-21` accepts `--target=riscv32 -march=rv32imf_zve32x_zicsr_zifencei_zbb` and
  `--target=riscv64 -march=rv64gc_zve64x`; these confirm standard RVV/Zve extension
  names, not a Zvt CPU contract or execution model.

## Decision and exclusions

1. **No CPU subset accepted; ISA-07 closes as a recorded exclusion.** No CPU decode,
   execute, CSR, profile bit, board, DTB, checkpoint identity, script, or workload pin is
   changed; R2's frozen assets and gate pins stay intact.
2. **CPU vector claims remain ratified RVV profiles.** `rvv`/`rvv-fp` and the Linux
   `simd` gate are the CPU vector evidence; NPU `Zve32x` and experimental `Zvt` are not
   added to `base` or any CPU profile.
3. **Matrix/tensor and SIMT claims remain accelerator domains.** `virt-accel` ACC-01/02
   (`accel::matrix`, command/TCM/DMA/MMIO/checkpoint) and `virt-simt` (ADR 0039) retain
   their golden-model/Rust-test and Linux `simt` evidence; no CPU instruction/CSR
   exposure is claimed.
4. **Future intake path.** A future CPU accelerator ISA subset needs a new issue and ADR
   with a pinned manual revision, LLVM 21 encoding support, a QEMU or documented oracle
   route, decode/execute/CSR-legality/guest evidence, and a profile/checkpoint identity
   decision.

## Validation

- ADR boundary and audit are the closure evidence; no runtime source or asset changed
  beyond documentation, so code gates and all frozen asset digests/workload pins are
  unchanged.
- `scripts/check-docs.sh` passes (58 files) with the new ADR/audit links; `scripts/check.sh`
  exits 0 with 709 unit / 72 integration / 21 ignored tests and KB eval 150/150.
