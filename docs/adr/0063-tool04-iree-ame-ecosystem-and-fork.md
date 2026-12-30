# 0063 — IREE AME ecosystem audit and separate-project fork decision

Date: 2026-12-30. Status: accepted as the TOOL-04 research/decision closure. No simIR
dependency, Cargo dependency, vendored IREE/MLIR code, runtime link, build change, or
profile/workload pin change. Implements the IREE-side direction and feasibility stage of
[ADR 0061](0061-iree-matrix-fusion-npu-codesign.md); consumes the target pins from
[ADR 0062](0062-isa12-c950-mme-ame-feasibility.md) and the trace/API contract from
[ADR 0064](0064-accel01-decoupled-trace-api-and-device-contract.md).

## Audit findings

### Upstream IREE

- Audited pinned revision `iree-org/iree` main
  `ff95df24ef86dc2c656da62a85ed2ec26400e33d` (2026-12-29), full tree of 7688 blobs plus
  issue search.
- The RISC-V/RVV compiler surface is present and active: `materialize_encoding_riscv`
  tests, `pipeline_riscv_aggressive_distribution_tests`,
  `select_riscv_(v_)lowering_strategy` tests, `roundeven_native_riscv64`,
  `ukernel_inlining_riscv64`. This is RVV/data-tiling/lowering-strategy support.
- No AME, MME, Ztt, attached-matrix, or XuanTie backend/dialect/target was found in the
  upstream tree; repository issue search found no AME work item (the only "attached
  matrix" hit is an unrelated SPIR-V cooperative-matrix PR #5607). Upstream IREE cannot
  lower AME v0.6 or emit AME fusion/routing/mapping metadata today.

### Community/neighbouring ecosystem

- LLVM: `ruyisdk/llvm-project` fork branches `AME` (`29fefa0f...`) and `ame0p6`
  (`6de2070f...`); no upstream LLVM AME acceptance is assumed.
- Emulator: `ruyisdk/qemu` fork branch `ame-0.6` (`6412f1f1...`) and NEMU upstream
  `812c04b8...` AME backend (semantics/host-vectorization reference, not Ztt v0.6
  encoding oracle; see ADR 0062).
- Operators and ML stacks: `ruyisdk/AME-operator` (MIT), RuyiAI PyTorch/TileLang/Triton
  and LLVM IME/AME branches, XuanTie SHL/csi-nn2 demos. This is a real AME software
  ecosystem, but it has no IREE integration.
- IREE-side precedents: `google-coral/coralnpu-compiler` is an IREE compiler plugin for
  Coral NPU (a plugin/target precedent, not an AME backend); no AME IREE fork or
  community contribution was found in the IREE org, RuyiSDK org, or RuyiAI-Stack org
  (search returned no IREE repositories there).

## Decision

1. **Use stock upstream IREE first for the neutral exporter baseline.** TOOL-03 starts
   with pinned upstream IREE `ff95df24...` RVV/data-tiling/linalg-fusion compilation and
   an offline exporter that emits the ADR 0064 bundle. This unblocks trace/feedback
   schema and stock-IREE fusion/routing/mapping evidence without waiting for AME backend
   work.
2. **AME-specific IREE work requires a separate-project fork.** Upstream IREE lacks AME
   lowering/fusion/routing support and no maintained fork exists, so TOOL-05 creates an
   independent **`iree-ame` fork project** (separate repository/ownership/CI, not a simIR
   submodule and not vendored into simIR):
   - base: IREE `ff95df24...`, Apache-2.0 with LLVM exceptions; no simIR source imported;
   - target: AME Ztt v0.6 per ADR 0062, adding the AME target/dialect registration,
     ame-aware linalg contraction/element-wise lowering, fusion/routing/mapping metadata,
     and a trace-bundle exporter conforming to ADR 0064;
   - toolchain: pin a RuyiSDK LLVM `AME`/`ame0p6` branch only after its revision is
     recorded in upstream-sync; prove or patch the minimum AME MC/LLVM backend surface;
   - upstream posture: keep changes plugin/pass-shaped where possible, publish patches
     against upstream IREE, and define a rebase/sync cadence; an upstream contribution is
     tracked but is not a prerequisite for simulation experiments;
   - interface ownership: the fork may emit the neutral ADR 0064 bundle but must not
     import simIR crates, implement simIR device semantics, or require simIR changes;
   - fallback: if the fork is rejected in review, TOOL-03/COV-14 keep stock-IREE RVV
     rows and a non-IREE AME workload path; AME-specific IREE lowering claims are then
     dropped rather than faked.
3. **No IREE runtime or online link, with or without a fork.** The fork/exporters remain
   offline producers of manifests/traces and offline consumers of feedback reports.
   simIR keeps zero IREE/MLIR dependencies; no HAL runtime, dynamic plugin ABI, network
   service, host inference, or online loop is introduced.
4. **License and governance gate.** IREE/LLVM are Apache-2.0 with LLVM exceptions;
   QEMU is GPL-2.0 external tooling; AME-operator is MIT; NEMU is Mulan PSL v2; AME spec
   is CC-BY-4.0; XuanTie spec is Apache-2.0; `nexus-am-ame` has no declared license.
   TOOL-05 records the fork/repo identity, pinned revisions, license notices, CI, and
   sync policy before any code lands.

## Follow-up issue and dependencies

- **TOOL-05** (Open) owns the separate-project `iree-ame` fork bootstrap, the stock-IREE
  exporter hand-off, ADR 0064 bundle conformance, and upstream/rebase policy. It has no
  dependency on simIR internals and runs parallel with TOOL-03 after this decision.
- **TOOL-03** (Open) implements the neutral trace/API schema, standalone stock-IREE
  exporter baseline, replay adapter, capability negotiation, and deterministic feedback
  report against ADR 0064.
- **COV-14** (Open) uses stock-IREE rows immediately and AME-specific lowering rows only
  after TOOL-05 produces conforming bundles; no workload pin changes in this ADR.

## Alternatives rejected

- **Wait for upstream IREE AME support:** no active patch/issue exists; blocks AME
  lowering/fusion validation indefinitely.
- **Fork inside the simIR repository or add IREE as a submodule:** violates the
  zero-dependency core and review/ownership boundaries; rejected.
- **Bridge IREE runtime/HAL online into simIR:** violates ADR 0026/0043 offline Tier 3
  boundary and deterministic replay.
- **Treat RVV lowering traces as AME lowering evidence:** stock IREE RISC-V traces
  validate the schema/workload pipeline, not AME instruction selection or fusion.

## Consequences

- TOOL-04 closes with a pinned upstream audit, an explicit "missing AME support" finding,
  a stock-exporter baseline, and an approved separate-project fork path through TOOL-05.
- simIR remains independent of IREE and AME compiler code; later review can reject the
  fork route without invalidating the trace/API contract or stock-IREE baseline.
