# 0066 — Neutral matrix IR, Linalg-subset input, and backend dialects

Date: 2026-12-30. Status: accepted as the neutral matrix IR / lowering contract.
Documentation only: no code, dependency, Cargo crate, ABI, profile, pin, gate, or frozen
surface change. Extends the trace/feedback track of [ADR 0061](0061-iree-matrix-fusion-npu-codesign.md),
[ADR 0064](0064-accel01-decoupled-trace-api-and-device-contract.md), and
[ADR 0065](0065-trace-backend-flow-interface-consolidation.md); consumes the target and
fork pins of [ADR 0062](0062-isa12-c950-mme-ame-feasibility.md) and
[ADR 0063](0063-tool04-iree-ame-ecosystem-and-fork.md); keeps the dependency tiers of
[ADR 0010](0010-dependency-tiers-dialect-first.md) and the offline boundary of
ADR 0026/0043.

## Context

The three planned backends do not share an execution mechanism:

- `ame.ztt.v06` is a CPU ISA path (typed Ztt v0.6 instructions executed by a hart, with
  CPU traps, precise exceptions, and CPU checkpoint state).
- `c950-mme.v06` is a CPU ISA delta path over the same AME core (C950 MME encodings and
  constraints, again executed by a hart).
- `virt-accel.matrix` is a device path (`accel` command queue/mailbox, TCM/DMA
  ownership, matrix tile registers, device checkpoint payload).

Without a shared semantic layer each backend would duplicate matrix work descriptions
and tests, and compiler output would couple directly to three encodings. At the same
time, Linalg/MLIR is an external compiler ecosystem at Tier 3: upstream IREE has
RVV/data-tiling/linalg-fusion lowering but no AME backend, and simIR cannot link or
vendor MLIR/LLVM without breaking the zero-dependency core, deterministic fail-closed
schemas, and package tiers.

The decision is therefore: a small simIR-owned neutral matrix IR supplies the stable
semantic middle; each backend owns a dialect/lowering to its native contract; Linalg is
accepted as the formal semantic reference and as an offline input **subset**, not as a
linkable IR dependency or raw-MLIR parser.

## Decision — neutral matrix IR

**One closed typed semantic schema** is owned by simIR and lives in a dedicated bounded
leaf schema (working module name `matrix-ir`) that follows the `dialect` envelope/verify
conventions and depends only on `dialect`, never on `isa`, `accel`, `machine`, `ir`
event types, or external MLIR/IREE code. It is design data, not a pass manager or an
execution VM.

v0.1 vocabulary (bounded and small):

- Operations: `matrix.load`, `matrix.store`, `matrix.mma`, `matrix.transpose`, `fence`.
  `vec.mac`, `elementwise`, and `reduce` remain capability-gated optional extensions, not
  claimed v0.1 backend commands (consistent with ADR 0065).
- Per-op attributes: static `shape{m,n,k}`, `dtype`, optional `acc_dtype`,
  `rounding`, `accumulate`, layout/transpose flags, loop/iteration order where needed,
  and abstract resource references (`tile_reg[i]`, `acc_reg[i]`, `mem(space)`).
- Stable `op_id` per op for lowering, trace events, and feedback attribution.
- No SSA values, blocks, regions, control flow, dynamic shapes, host pointers, host
  clock, floating-point host math, or backend encodings/MMIO addresses in the schema.
- Verification fails closed on unknown dialect/version, missing/duplicate ids, unknown
  op/kind, shape/dtype/rounding/layout mismatch, unsupported capability, and unknown
  resource kinds; deterministic rendering is presentation-only and never parsed back.

**Linalg relationship:** the schema borrows Linalg's structured-op model (named
structured ops, static iteration domain and shape equations, layout/indexing-map style
descriptors, semantic separation from storage) but does not reuse MLIR types,
opaque regions, dynamic shapes, or dialect registration. v0.1 keeps explicit shape and
layout/transpose descriptors; optional closed indexing maps may be added only by a
minor extension when concatenation/convolution/attention cases need them and after ISA-13
and ACCEL-02 validate the mapping.

## Decision — Linalg acceptance boundary

Linalg is accepted as the formal semantic reference and as an **offline input subset**:

| Accepted v0.1 input subset | Required handling |
|---|---|
| `linalg.matmul`, `linalg.transpose` | Map to neutral `matrix.mma` / `matrix.transpose` with checked shapes/dtypes/layout |
| `linalg.generic` with a closed payload set (elementwise/relu/reduce classes) | Map only declared capability classes; reject unknown payload ops |
| Static tensor shapes, explicit dtype, explicit indexing map/layout | Verifier checks rank/extent equations before lowering |
| Tensor/buffer operands | Normalized at the import boundary to explicit `matrix.load`/`matrix.store` and abstract `mem(space)`/tile resources |
| Tracing metadata (op/dispatch/fusion ids) | Preserved as neutral ids where available; never as MLIR pointers/versions |

Excluded from the accepted subset and failed closed: dynamic shapes, control flow,
arbitrary nested regions/payload logic, unlisted Linalg ops, unlisted dtypes/roundings,
SSA graphs, and MLIR textual syntax. Bufferization is not delegated into backends; the
importer boundary makes movement explicit.

**Input transport:** external pinned tooling (stock IREE baseline or the separate
`iree-ame` fork, optionally a pinned `mlir-opt`/`iree-opt` conversion step) emits a
canonical JSON Linalg-subset export; simIR's offline importer reads only that closed
subset. simIR does not parse raw `.mlir` files, does not link MLIR/LLVM, and does not
require the external converter for build, tests, or gates (missing converter/export is a
clean SKIP). Any external converter used must have its revision recorded in the
upstream-sync register when it becomes part of a reproducible evidence run.

Trace bundle compatibility is unchanged: `source_dialect: "linalg"` remains producer
metadata; bundle schemas/manifest v0.1 fields and event kinds are not changed. If a
later need arises to reference neutral op ids from a bundle, it is an additive minor
optional field, never an encoding/MLIR leak.

## Decision — backend dialects and lowerings

Each backend owns a compile-time dialect/lowering (plain typed Rust functions/modules,
no dynamic plugin, registry, or trait-object dispatch) from neutral ops to its native
contract:

| Backend dialect | Native target | Preserved differences |
|---|---|---|
| `ame-ztt-v06` | typed AME ISA instructions executed by hart | Ztt v0.6 fields/encodings, illegal-instruction/trap behavior, precise exceptions, CPU checkpoint; profile-gated |
| `c950-mme-v06` | shared AME lowering core plus C950 MME delta table, executed by hart | MME-specific encodings/constraints only; no duplicated neutral semantics |
| `virt-accel-matrix` | existing `accel::Command` queue/TCM/DMA/tile registers | asynchronous queue, backpressure, DMA ownership, device checkpoint identity; no CPU ISA claim and no CPU traps |

Rules:

- Lowering is capability- and constraint-checked before any state mutation; unsupported
  shape/dtype/rounding/layout/capability fails closed with stable reason codes that can
  be reported through trace `feedback.json`.
- The two CPU dialects share the AME semantic core and differ only in their delta
  lowering/profile; they must not fork neutral op meaning.
- `virt-accel-matrix` lowering targets the existing ACCEL ABI v1 command vocabulary
  (ADR 0065) and does not change `ACCEL_ABI_VERSION`, `ACCEL_STATE_VERSION`, matrix ABI,
  or checkpoint state in the neutral-IR work; any device identity/checkpoint addition is
  owned additively by ACCEL-02 with fail-closed restore.
- **PERF-16 is not a fourth wire dialect.** Its host scalar canonical model and x86
  kernel leaf implement the neutral op subset (byte-exact scalar/x86 equivalence) and
  serve as the shared semantic oracle for CPU lowering differential tests and workload
  golden outputs; it adds no manifest backend and no toolchain dependency.
- Observation stays on existing events: CPU trace uses existing typed hart commits/traps;
  accelerator trace uses `DomainTag::accelerator(id)` and the existing encoding; the
  `ir::event::Event` closed enum is not extended. Neutral `op_id`/dispatch/fusion ids
  may appear in offline trace/feedback metadata only.

## Decision — testability and evidence

- One shared semantic golden vector set (small integer matmul/transpose/load/store with
  explicit dtype/rounding/layout and boundary shapes) is defined once and run through
  the neutral verifier, the CPU lowering plus ISA execution/PERF-16 oracle, and the
  device lowering/golden/checkpoint split. Backend-specific vectors are differential
  additions, not duplicated copies of the shared suite.
- `PERF-16` scalar/x86 paths must be byte-identical on the shared subset and vectors;
  CPU AME/C950 lowerings must match the same semantic digests; device matrix commands
  must match golden markers/digests and deterministic repeated-run/checkpoint behavior.
- Linalg-subset import fixtures are small canonical JSON files; external converter/IREE
  runs remain optional env-gated evidence with clean SKIP and unchanged frozen pins.
- Any new schema follows the dialect checklist (identity/version, `Verify`, render-only
  output, rejection tests for wrong dialect/version/malformed/unsupported fields) with
  no new release tracking surface and no duplicated documentation page per backend.

## Alternatives rejected

- **Link/embed MLIR/Linalg or parse raw `.mlir` in simIR:** violates dependency tiers
  and zero-dependency core, adds large unreproducible build surface, and mixes MLIR
  version churn into stable trace/checkpoint contracts.
- **Use Linalg directly as the runtime/execution IR:** CPU traps/checkpoint and device
  queue/DMA semantics do not fit a single execution engine; core crates stay typed and
  closed.
- **Reuse `timing-opgraph` or `ir::event::Event` as the neutral matrix IR:** they are
  offline feature and observation schemas; overloading them creates historical debt and
  breaks existing consumers.
- **Three independent matrix IRs:** duplicates semantics/tests and prevents shared
  feedback attribution and cross-backend golden validation.
- **Make PERF-16 a wire backend:** it is a host implementation/oracle of the shared
  subset, not a trace producer or device/ISA target.

## Follow-up mapping

- `ISA-13`: AME Ztt v0.6 / C950 MME pilot profile, ISA decode/execute, and AME core +
  delta lowering constraints.
- `PERF-16`: host scalar/x86 kernel leaf and shared semantic oracle for the neutral
  subset.
- `ACCEL-02`: `virt-accel-matrix` lowering to the existing device contract and additive
  device identity/checkpoint work if required.
- `TOOL-03` / `TOOL-05`: Linalg-subset offline export/import boundary, trace bundle
  compatibility, and stock-IREE/`iree-ame` producer alignment.
- `COV-14`: shared golden workloads and trace-driven feedback comparisons.
- Neutral schema/importer implementation is a prerequisite slice split from the owning
  follow-up issue when implementation starts; it adds no new release-wide tracker.

## Consequences

- A single small semantic middle layer is now fixed: closed neutral ops/resources, a
  bounded Linalg-subset acceptance boundary, per-backend dialect/lowering ownership, and
  one shared golden-test strategy.
- Existing ABIs, checkpoints, event enum, profile/board/DTB pins, dependency tiers, and
  trace bundle contract remain unchanged; no new runtime dependency, crate, or gate is
  introduced by this ADR.
- Community AME draft churn and C950 deltas stay inside their lowerings; Linalg/MLIR
  evolution stays outside the simIR core behind the offline subset boundary.
