# 0061 — IREE-aligned XuanTie/AME matrix, fusion, and NPU co-design exploration

Date: 2026-12-30. Status: accepted as direction and planning record only (no code,
runtime behavior, `SIMIR_*` switch, Cargo dependency, profile bit, board preset, DTB
byte, workload pin, or toolchain pin changes). Builds on
[ADR 0026](0026-deterministic-timing-rob-local-model-and-offline-feedback.md) (offline
IREE feedback boundary), [ADR 0036](0036-deterministic-npu-accelerator-domain.md),
[ADR 0037](0037-matrix-tile-accelerator-domain.md),
[ADR 0038](0038-host-simd-vector-matrix-kernels.md),
[ADR 0039](0039-gpu-simt-domain.md), [ADR 0040](0040-two-axis-accuracy-speed-acceleration-model.md),
[ADR 0043](0043-offline-o3-dse-surrogate-feedback-plugin.md),
[ADR 0055](0055-accelerator-isa-domain-boundary-exclusion.md), and
[ADR 0059](0059-native-lowered-block-leaf.md).

## Context

The simulator already has RVV CPU profiles (`rvv`/`rvv-fp`), deterministic accelerator
domains (`virt-accel` ACC-01/ACC-02 matrix tiles, `virt-simt`, host SIMD ACC-03), an
offline-only IREE reference boundary (ADR 0026/0043), and a recorded exclusion for
CPU-executed matrix/tensor ISA claims until a pinned revision and oracle path exist
(ADR 0055). The new owner direction is deeper IREE/MLIR linkage with a concrete matrix
target rather than an RVV-patch extension:

- **Target matrix path is XuanTie C950 enhanced MME, looking forward to the community
  AME evolution.** XuanTie validated its proprietary matrix extension in silicon and
  launched the RISC-V **Attached Matrix Extension (AME)** task group with Qualcomm, IBM,
  VRULL, ISCAS, BOSC, and others; the AME direction uses dedicated tensor/attached-matrix
  state and matrix multiply-accumulate, element-wise, special-function, reduction, and
  load/store operations, with AMU-sharing rules (for example a busy exception) and
  capability-gated types such as FP8/Zames variants.
- **VME/Zvt and other RVV-based matrix patch directions are not considered** in this
  track. They remain outside scope; no Zvt/VME decode, profile, or workload work is
  planned here.
- **NEMU already has an AME backend** used with the `nexus-am-ame` AME test cases
  (`ame-mmacc`, FP8/Zames capability cases) on `riscv64-nemu-interpreter`; it is the
  reference functional backend for our host matrix feasibility and differential work.
- **IREE/MLIR RISC-V lowering already has data tiling, VLEN-aware tile selection,
  linalg fusion, and lowering-strategy decisions**, but AME backend support in IREE is
  not assumed: the audit must check upstream IREE/MLIR and whether any XuanTie or
  community fork/contribution exists, and decide whether a fork of IREE as a separate
  project is required.
- The execution priority is: **ISA-12 feasibility research → TOOL-04 IREE AME
  ecosystem/contract decision → ACCEL-01 accelerator/device and trace/API contract**.
  These three research-and-contract items come first and determine subsequent work
  content: trace/feedback data path/flow (TOOL-03), development/debug/demo workloads
  and targets (COV-14, PERF-16), and the detailed ADR/ISSUE tracking map.

The owner constraint for this round is planning/exploration only: map the direction into
this ADR and the issue register without implementing code or claiming ISA/workload/NPU
coverage.

## Decision

1. **Adopt a gated IREE-aligned AME/MME co-design track with explicit priority gates.**
   No frozen CPU profile, accelerator domain, board, DTB, oracle, workload pin, or
   checkpoint contract changes at this ADR. Each workstream enters implementation only
   through its named issue acceptance gate and, where applicable, a follow-up ADR.
2. **Stage 0 — research first, ISA-12 then TOOL-04.**
   - Pin the **XuanTie C950 enhanced MME** manual/instruction outline as the baseline
     candidate, and map every proposed feature to the public community AME draft
     direction so the design does not trap the simulator in a vendor-only dead end.
     Record explicit AME deltas, versioning, CSR/tensor-state/exception rules,
     AMU-sharing/busy behavior, and data-type capabilities before any profile or
     decode/execute work.
   - Pin the NEMU AME backend revision, license, supported instruction/test corpus, and
     reference behavior; use it for functional differential and test-vector seeding.
   - Audit IREE/MLIR AME support and ecosystem: upstream backends/dialects, available
     XuanTie forks or community contributions, required passes/registration points,
     and licensing. Decide upstream contribution vs a **separate-project IREE fork** vs
     a standalone exporter; the fork decision is an ADR-level output of TOOL-04 and is
     not an implicit dependency of the simIR core.
3. **Stage 1 — contract first: ACCEL-01 accelerator/device and trace/API contract.**
   Before building trace flow or workloads, define the device and interface contract:
   queue/TCM/DMA/backpressure/failure behavior, typed accelerator events, checkpoint
   identity, and a decoupled trace command/feedback adapter with explicit versioning,
   required/optional capabilities, unknown-op quarantine, deterministic digest rules,
   and backwards-compatibility policy. The contract is independent of IREE internal
   APIs and simulation internals; it fixes the interface boundaries that TOOL-03,
   COV-14, and future accelerator adapters use, with no CPU ISA claim.
4. **Stage 2 — trace/feedback data path, flow, and API decoupling (TOOL-03).** Against
   the ACCEL-01 contract and the TOOL-04 fork/upstream decision, define the neutral
   offline artifact flow: versioned lowering/fusion/routing/mapping manifest, compiled
   RISC-V/RVV/AME payload metadata, offline trace stream, and deterministic simulator
   feedback report (fusion attribution, dispatch/action cost, acceptance/rejection, AME
   backend candidates). Exporters and replay adapters stay thin, replaceable layers;
   IREE remains an offline compiler/frontend and never a vendored runtime; no online
   inference, dynamic plugin ABI, or host runtime dependency.
5. **Stage 3 — development/debug/demo workloads and targets (COV-14, PERF-16).**
   - Start with NEMU-backed AME functional cases (`nexus-am-ame`/NEMU backend vector
     seeds, including capability-gated FP8/Zames cases) and a pinned IREE-derived corpus:
     GEMM+epilogue fusion, conv layout/pack, transformer MLP/attention slice, and a tiny
     RL policy/value MLP. Each row records provenance, compile flags, lowering/fusion
     manifest, tolerance or integer-exactness policy, and an oracle path (NEMU/golden or
     QEMU where a target profile is supported).
   - Host matrix execution evaluates compiler auto-vectorization/tensorization in an
     isolated bounded crate with scalar fallback, referencing NEMU AME backend semantics
     and differential tests; no unsafe code in the core, and the leaf is opt-in and
     default off.
   - `virt-accel`/`virt-simt` (and a future opt-in board/device seam) host the
     programmable NPU/tensor-engine prototype once the Stage 1 contract and Stage 2 trace
     flow close, with deterministic queue/TCM/DMA/backpressure/checkpoint identity.
6. **Stage 4 — detailed ADR/ISSUE tracking map.** This ADR and the six Open issues in
   execution order: [ISA-12](../ISSUES.md#isa-12), [TOOL-04](../ISSUES.md#tool-04),
   [ACCEL-01](../ISSUES.md#accel-01), [TOOL-03](../ISSUES.md#tool-03),
   [COV-14](../ISSUES.md#cov-14), [PERF-16](../ISSUES.md#perf-16). Each issue carries
   its acceptance criterion and dependency order.

## Non-goals

- No VME/Zvt or other RVV-based matrix patch path in this track.
- No CPU matrix opcode, CSR, profile bit, board, DTB, checkpoint payload, or frozen
  toolchain/oracle change from this ADR.
- No vendored IREE/MLIR runtime, online host inference, dynamic plugin ABI, or
  requirement that all workloads come from IREE.
- No claim of architectural macro-op fusion, real NPU RTL, external accelerator
  performance, or vendor silicon behavior before gated evidence exists.

## Alternatives

- **Follow VME/Zvt RVV-based patches:** rejected by owner direction; dedicated
  attached-matrix/AME direction is the target and VME/Zvt stay outside this track.
- **Adopt XuanTie C950 MME as a closed vendor ISA without AME alignment:** rejected;
  feasibility must map vendor behavior to community AME direction and record deltas.
- **Fork IREE immediately:** rejected as a default; TOOL-04 must first audit upstream
  AME support and decide upstream contribution, separate-project fork, or standalone
  exporter with pinned provenance.
- **Link IREE runtime/HAL into the simulator:** rejected; violates the zero-dependency
  core and offline Tier 3 boundary (ADR 0026/0043); the decoupled trace/API boundary
  provides the useful coupling first.

## Consequences

- P1 research/contract is complete: ISA-12, TOOL-04, and ACCEL-01 close with ADR
  0062/0063/0064. Subsequent work is tracked in TOOL-03 (contract implementation),
  COV-14 (workloads), PERF-16 (NEMU-referenced host kernel), TOOL-05 (separate-project
  IREE AME fork), ISA-13 (AME pilot profile/ISA), and ACCEL-02 (device prototype).
- Existing RVV/NPU/accelerator functionality and all frozen release pins remain intact;
  work proceeds issue by issue with the acceptance criteria in the issue register.
