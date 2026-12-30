# v0.6 real model workloads: YOLOv8n and BERT on AME+RVV in real Linux (2026-12-31)

Real YOLOv8n and small BERT encoder guests execute end to end in user mode on real Linux
using the opt-in `rvv-fp-ame` profile, with GEMMs on AME FP32 16x16 tiles and elementwise
work on RVV intrinsics. Outputs match stock-IREE 3.14 host goldens within FP32 tolerance;
the same guest binaries match their own scalar host `--no-accel hostsimd` runs bit for bit
when outputs are compared as floats, and the host AVX2+FMA tile kernel is verified against
the canonical soft-float reference with value/flag parity. The design contract is
[ADR 0071](../adr/0071-v06-ame-rvv-model-workloads-and-host-fp-kernels.md).

## Pins, assets, and IREE state

- Stock IREE compiler/runner: 3.14.0rc20261115 (`iree-compile`,
  `iree-run-module`, `iree-import-onnx`) from the env-level `.stage/iree-venv`. No IREE
  source modification was needed for either ONNX graph; both host and RV64+V targets
  compile with the existing feature set and the `iree-ame` exporter checkout stays clean.
- Linux enablement is external and opt-in: `tools/workloads/ame/opensbi-ame-ms.patch`
  sets `mstatus.MS=Initial` before `mret`, and `tools/workloads/ame/linux-ame-ms.patch`
  preserves the field across `start_thread`/fork. Built assets live outside the tracked
  tree under `.stage/ame/`: `fw_dynamic-ame.bin` (sha256 cca3d85e674850c7ce98186e2985e995b797622c4022c8d8f594d4151382247d)
  and `Image-ame` (sha256 e09941c9f850e63f1327e9f936f2528bbe0dffafcb90b9b11e2876f0c5d92c86).
  Build steps are the stock OpenSBI 1.9 `PLATFORM=generic LLVM=1` firmware build
  and Linux 7.3 `ARCH=riscv LLVM=1` Image build after applying the two patches; IREE runs
  `iree-import-onnx`, `iree-compile --iree-llvmcpu-target-cpu=host` (and the RV64+V target
  compile check), and `iree-run-module --output=@...`. No tracked profile, board, DTB,
  checkpoint identity, or QEMU oracle pin changes.
- Guest assets are generated under `.stage/ame-models/` and stay gitignored:
  - YOLO: ONNX `yolov8n.onnx` from ultralytics 8.4.267 (sha256
    a5017d96d7d4420d554a6c3706d18ff201f3c16629c4ce57dff0de4ed865b1e6), fixed input
    1x3x64x64 float32, program `yolo64.prog` (sha256
    578361cae8df6a7663ba945ffe24b3f8ebbc3a11e4a394764d6d615aa0ed233a), IREE host
    golden sha256 15e96d9e768cfa4c06caa09fc3b7a29e134335e5adc4a57beb2308ed93c7bd82.
  - BERT: complete small encoder V=128, D=128, T=32, L=4, H=4, head_dim=32, FFN=256,
    deterministic seed 20261230, ONNX sha256
    6cf589aa66988bbd17b7c249c4cb9c537ed472452309c81325f4d4eba15d4683, program
    `bert.prog` sha256 e96f67ebf6328f12288b3c9cbf8103fe2ff2deb08ac3c393db84673bf679197a,
    IREE host golden sha256 e2ff406e1d7b52b334ae83aa3f3d070f3e7b34941b7cca240c5ae91eeaef855a
    (torch vs IREE golden max_abs 5.07e-7).
  - `bert.cpio` and `yolo.cpio` pack the built guest ELF plus `/data/bert.prog` or
    `/data/yolo64.prog`; programs are deterministic and reproducible from
    `tools/workloads/gen_bert128.py` and `tools/workloads/gen_yolo64.py`.
  - The opt-in runner `scripts/check-ame-models.sh` recompiles the committed guests, packs
    initrds over those programs, boots the patched assets with `--profile rvv-fp-ame`, and
    checks output tolerance plus exact AME/RVV counters; it skips cleanly when external
    assets are absent.

## Correctness and real AME/RVV execution

Both guests print program output as hex plus an FNV-1a checksum of the raw output bytes and
execution counters. The IREE golden comparison is an FP32 tolerance check (max_abs below),
not an exact hash match; the exact guest FNV is stable across scalar/host-simd runs.

| Workload | Run | Steps | Traps | AME mmulacc / RVV ops | Wall | Output FNV | max_abs vs IREE golden |
|---|---|---:|---:|---:|---:|---|---:|
| BERT128 | scalar (`--no-accel hostsimd`) | 163,027,698 | 6,533 | 4416 / 440,384 | 37.198 s | e6c27bab37397767 | 5.36e-7 |
| BERT128 | host SIMD (semantic default) | 163,027,698 | 6,533 | 4416 / 440,384 | 36.958 s | e6c27bab37397767 | 5.36e-7 |
| YOLOv8n 64 | post-AME guest, scalar | 239,899,812 | 14,588 | 16,553 / 100,288 | 70.976 s | 3605533a4f633655 | 1.43e-4 (rel 2.47e-5) |
| YOLOv8n 64 | post-AME guest, host SIMD | 239,899,812 | 14,588 | 16,553 / 100,288 | 70.660 s | 3605533a4f633655 | 1.43e-4 (rel 2.47e-5) |
| YOLOv8n 64 | pre-AME scalar guest (baseline) | 871,244,026 | 342,042 | 0 / 0 | 148.530 s | a1e69a838866cd3f | 2.29e-4 (rel 4.89e-5) |

- YOLO AME conversion removes 631,344,214 step executions (72.5% fewer, 3.63x step
  reduction) and cuts wall time 2.10x (148.53 s to 70.66 s) while keeping one real
  ONNX/IREE golden comparison. Every one of the 16,553 `mmulacc.2d` calls is an AME
  FP32 16x16 tile (weights pre-packed in the program); RVV executes 100,288 counted
  elementwise/copy/reformat operations.
- BERT executes 4,416 AME FP32 `mmulacc.2d` tiles across embeddings, four transformer
  layers (QKV/attention/out projection, FFN fc1/fc2), and the pooler, plus 440,384
  counted RVV operations across embeddings, LayerNorm, GELU epilogues, packing, softmax,
  residual adds, and copies. All 4,416 tiles are reached in the counters printed by the
  guest, and all 128 output floats match the stock-IREE golden (the first layer uses
  tanh-approximate GELU exported as primitive ONNX ops).
- Linux boot itself accounts for roughly 152M steps of each full run (~29 s on this
  host); guest inference adds ~11M steps for BERT and ~88M for YOLO after AME conversion.

## Host tensor/vector acceleration

- `hostsimd::f32_mmulacc_16x16` (AVX2+FMA 8-wide, bounded 1024-byte row-major tiles) is
  wired through `Hart::simd` into AME FP32 `mmulacc.2d`; `--speed semantic` enables the
  `hostsimd` leaf by default and `--no-accel hostsimd` forces the canonical scalar
  `isa::fp::fma_f32` loop. MXCSR exception flags map to the RISC-V module flag bits and
  are restored; non-AVX2/FMA hosts fall back to scalar. Unit tests pin host/scalar tile
  values and flags in `hostsimd` and `hart::arch::ame::fp32_mmulacc_host_simd_matches_scalar`.
- Tile microbenchmark (same host, bare `virt` guest loop of 100,000 FP32 16x16
  `mmulacc.2d`, 350k steps): scalar 25.45 s vs host AVX2+FMA 0.180 s (~141x) including
  the finite-input guard; non-finite A/B/C tiles decline to the exact scalar path. In-guest
  probes show ~298 us per scalar tile before the guard.
- Full real-Linux leaf on/off deltas are smaller because boot, page-table/Linux traps,
  and guest interpreter steps dominate: 0.24 s (0.65%) on BERT and 0.32 s (0.45%) on YOLO,
  with steps/traps/FNV unchanged. No speedup is claimed for the whole-system wall beyond
  these measured numbers.

## Perf re-baseline and RVME reference

- `scripts/rebaseline-perf.sh` was rerun over the available in-process perf suites
  (`derived,kpi,scale,semantic`, 56 rows, 2 repetitions); the first capture was rejected
  for a 5% host-noise breach and a clean workspace-0.6.0 recapture (max noise 4.93%,
  inside the 5% bound) was adopted atomically into
  `evidence/log/perf/baseline-capture.json`. The legacy
  `timing` test target is absent from this tree; `perf.py` keeps its `TIMING_ROW` parser
  and report support but default rebaseline uses the available suites explicitly here.
- RVME (`superboy999/RVME`, BSD-3-Clause, gem5, ICCD 2025; MME v0.3/main and v0.6
  branches) was reviewed as a design reference only. ADR 0071 records the mapping of its
  8x8 systolic CU, WIDEN4, 256-bit tile/acc registers, 16 tile/accumulator registers,
  4x8 banks, 64-deep XYBuffer/ZBuffer, MQ/AQ depth 64, 4 EW units, and IB depth 128 to
  simIR's 16x16 AME tile pilot (16 M registers, one Acc, typed descriptors, `mls/mss`,
  `mmulacc.2d/ew`). Queueing, multi-CU concurrency, 1 GHz matrix clock, and WIDEN4 data
  width remain out of the pilot; no RVME code was copied or vendored.

## Limitations and gate boundary

- The real-Linux AME path requires the external OpenSBI/kernel patches and `.stage/ame/`
  assets; it is opt-in and not added to the default manifest oracle gate. The stock
  OpenSBI/Linux images and existing workload pins remain the default oracle inputs.
- Model outputs are validated by FP32 tolerance against stock IREE host goldens, not by
  bitwise equality to IREE; guest determinism is checked by repeated exact FNV and
  scalar/host-simd parity.
- Host FP32 acceleration is a semantic-tier optimization leaf; canonical scalar behavior
  remains available and is the reference in tests. RVME timing/queue behavior is not
  modeled by the AME pilot.
