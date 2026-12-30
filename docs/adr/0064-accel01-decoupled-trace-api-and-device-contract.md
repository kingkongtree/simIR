# 0064 — Decoupled IREE trace/API and accelerator device contract (v0.1)

Date: 2026-12-30. Status: accepted as the ACCEL-01 contract closure (contract text only;
no code, CRATE dependency, wire/CLI/MMIO/ABI/checkpoint/profile change). Refined in part by
[ADR 0065](0065-trace-backend-flow-interface-consolidation.md): the digest algebra,
canonical JSON details, contract envelope/version mapping, and the v0.1 device command
list are superseded there; bundle layout, contract ids, capability rules, and boundaries
are unchanged. Implements the
contract-first stage of [ADR 0061](0061-iree-matrix-fusion-npu-codesign.md), consumes the
target pins of [ADR 0062](0062-isa12-c950-mme-ame-feasibility.md) and the fork/exporter
decision of [ADR 0063](0063-tool04-iree-ame-ecosystem-and-fork.md), and extends the
device boundaries of [ADR 0036](0036-deterministic-npu-accelerator-domain.md) and
[ADR 0037](0037-matrix-tile-accelerator-domain.md) without changing them.

## Purpose

The contract separates three concerns that otherwise couple together:

1. IREE-side producers (stock IREE exporter or the separate-project `iree-ame` fork)
   must be replaceable without simIR changes.
2. simIR trace/replay and feedback consumers must work without any IREE runtime,
   compiler, headers, or MLIR dependency.
3. Accelerator/NPU devices (`virt-accel`, a future opt-in board seam, or an external
   model) must accept command/feedback semantics through a stable device boundary so
   COV-14 can run offline trace-driven feedback optimization without binding a device
   model to an IREE revision.

All artifacts are offline files. No socket/network/FFI/dynamic plugin, wall clock,
random source, host pointer, or nondeterministic ordering crosses the contract.

## Contract set and bundle layout

Contract identifiers are independent of simIR and IREE versions:

- `simir.trace.manifest/0.1` — lowering/fusion/routing/mapping manifest.
- `simir.trace.events/0.1` — ordered typed trace event stream (`JSONL`).
- `simir.feedback/0.1` — deterministic simulator feedback report.
- `simir.device/0.1` — accelerator command/event/status/checkpoint boundary.

An offline trace bundle is a directory with:

```text
<bundle>/
  manifest.json          required, simir.trace.manifest/0.1
  trace.jsonl            required, simir.trace.events/0.1
  payloads/...           optional referenced payloads (ELF/trace blobs)
  feedback.json          optional output, simir.feedback/0.1
```

Serialization rules: UTF-8, LF line endings, JSON object keys sorted lexicographically,
arrays in explicit semantic order (dispatch id, op index, fusion group, event `seq`),
integers rendered without leading zeros/plus signs, no host timestamps or floating
formatting ambiguity. Digests are `fnv1a64:<16 lowercase hex>` over the exact canonical
bytes of the named file/record range, matching existing deterministic golden/probe
conventions; no cryptographic dependency is required.

## Manifest — `simir.trace.manifest/0.1`

Required fields:

- `contract`: `simir.trace.manifest/0.1`
- `producer`: `{name, revision, toolchain, license}` (for example stock IREE or
  `iree-ame` pin; revision is a git commit, never `"local"`).
- `capabilities`: `{required: [...], optional: [...]}` using the capability namespace
  below.
- `workload`: `{id, kind, provenance, input_digest, target_profile, payloads: [{path,
  format, bytes, digest}]}`.
- `lowerings`: ordered array of `{dispatch_id, op_set, source_dialect:"linalg", fusion:
  [{fusion_id, group, ops, inputs, outputs}], routing: [{dispatch_id, route}], mapping:
  [{dispatch_id, target, tile, vector, backend_candidate}], lowering_pipeline}`.
- `trace_digest`: digest of `trace.jsonl` bytes; `payloads` digests as above.

Constraints: `dispatch_id` and `fusion_id` are contiguous zero-based indices; every
trace dispatch/fusion event must reference an existing manifest id; candidate backends
use names such as `ame.ztt.v06`, `c950-mme.v06`, `virt-accel.matrix`, `rvv`; no field may
contain a wall-clock value, host path outside `producer`, or opaque unvalidated blob.

## Trace events — `simir.trace.events/0.1`

Each JSONL record has required fields `seq` (zero-based contiguous integer), `kind`,
`capability`, `domain`, and `attrs` (typed object). Closed v0.1 kinds:

- `dispatch.begin` / `dispatch.end` with `dispatch_id`, `op_set`, `route`, `mapping`.
- `fusion.group` with `fusion_id`, `group`, `source_ops`, `target_ops`, `decision`
  (`candidate|accepted|rejected`), `reason_codes`.
- `mma.issue` / `mma.complete` with `backend`, `dtype`, `shape{m,n,k}`, `acc_shape`,
  `rounding`, `capability_bits`, `result_digest`.
- `device.command` / `device.event` with `queue_id`, `command`, `resource_refs`,
  `status`, `result_digest`.
- `fence` / `barrier` with `target_seq`, `scope`.
- `feedback.hint` with `dispatch_id`, `candidate`, `fields` (advisory only; simIR may
  report it but must not act on it in state-accuracy replay).

Determinism rules: `seq` is contiguous and strictly ordered; commit-related events occur
in scheduler order; `result_digest` covers canonical little-endian bytes of the named
buffer result. A missing/duplicate `seq`, digest mismatch, or reference to an unknown
required dispatch/capability fails closed before mutating machine state. An event whose
capability is declared `optional` and unsupported by the consumer is skipped, counted in
the feedback report's `quarantine`, and never silently reinterpreted.

## Feedback report — `simir.feedback/0.1`

Produced by simIR offline, consumed by IREE/NPU developers:

- `contract`, `manifest_digest`, `trace_digest`, `simulator`: `{profile, speed,
  accuracy, artifact, contract_capabilities}`.
- `dispatches`: ordered `{dispatch_id, op_set, action_counts, event_digest,
  fusion_attribution[{fusion_id, group, status, simulator_ops, reason_codes}],
  backend_candidates[{name, supported, selected, rank, reason_codes}]}`.
- `capability_report`: `{accepted, skipped_optional, rejected_required,
  quarantined_records}` and a deterministic `report_digest`.
- Metric separation: state-accuracy runs may report only event counts/digests and
  explicit `unavailable` timing; any timing/cycle/latency fields exist only in a
  timing-accurate run and carry `{source:"simir-timing", model, units}`. No host clock
  enters either mode.

Fusion attribution reports what the simulator committed or rejected for a fusion group
(shape/dtype/capability/memory-conflict/backend-unsupported reasons). It is diagnostic
feedback, not an architectural macro-operation claim.

## Accelerator device contract — `simir.device/0.1`

Extends ADR 0036/0037 without changing their frozen behavior:

- **Queue model:** deterministic bounded queue (existing depth 8) with explicit slots;
  one command completes per cooperative quantum before the hart step. Command kinds v0.1:
  `dma.in`, `dma.out`, `matrix.load`, `matrix.store`, `matrix.mma`,
  `matrix.elementwise`, `matrix.reduce`, `fence`, `barrier`.
- **Resources:** typed refs to shared board RAM, `itcm`, `dtcm`, `tile_reg[0..15]`, and
  `acc_reg[0..]`; ownership alternates between `Accelerator` and `Dma` exactly as ADR
  0036; range/alignment/dtype/shape validation happens before enqueue/execution and
  fails closed with stable codes (queue full, bad access, bad dtype, shape mismatch,
  burst/range error, busy/backpressure, unsupported capability).
- **Backpressure/failure:** `BUSY`, `DONE`, `ERROR` and stable numeric `ERR_CODE`
  values remain the mailbox surface; an unsupported optional capability is rejected
  before state mutation and reported; mid-DMA checkpoint at a non-quiescent boundary
  still fails closed.
- **Events:** accelerator events reuse the typed IR envelope under
  `DomainTag::accelerator(id)` with stable command/event kind tags; trace records for
  `device.command`/`device.event` use the same kind names and deterministic
  accelerator-local sequence. CPU trace ordering and existing Hart domains remain
  unchanged.
- **Checkpoint identity:** the device payload records `contract_version`, device ABI
  version, capability set, and geometry; restore rejects contract/ABI/capability/geometry
  mismatch and cross-board restores before mutation. Existing `STATE_ABI = 2` and device
  payload versions stay unchanged until the implementation issue bumps them additively
  with fail-closed validation.
- **Backend split:** the manifest `backend_candidate` selects `virt-accel.matrix` for
  the device path; `ame.ztt.v06`/`c950-mme.v06` route to the CPU-facing ISA-13/PERF-16
  paths. Both consume the same manifest/trace/feedback contract; ACCEL-01/02 makes no
  CPU ISA claim and ISA-13 makes no device-MMIO claim.

## Capabilities, versioning, and compatibility

Capability namespace v0.1: `manifest.lowerings`, `trace.fusion`,
`trace.mma.ame.ztt.v06`, `trace.mma.c950-mme.v06`, `trace.mma.virt-accel.matrix`,
`feedback.fusion`, `feedback.backend-ranking`, `device.queue`, `device.dma`,
`device.matrix.ame-subset`, `device.checkpoint.identity`.

Rules:

- `contract` versions follow `major.minor`; same major is required at an adapter
  boundary. Minor adds optional fields/capabilities only; existing field meaning, order,
  and digest semantics never change. Removing/redefining a field or capability is a
  major change and needs a new adapter/contract version.
- Required capability unknown or unsupported → reject the bundle fail-closed with a
  stable reason code before machine mutation. Optional unknown capability → skip and
  count in `quarantine`; unknown optional fields in known objects are ignored and
  reported, never guessed.
- Producers and consumers support the current minor and the previous minor for one
  review window; contract fixtures cover valid, missing-required, unknown-optional,
  digest-mismatch, `seq`-gap, and major-mismatch cases.
- No direct IREE API/header/FlatBuffer import in simIR; no simIR crate import in IREE
  forks. Adapters are thin replaceable layers; the core IR/device code sees only the
  neutral contract and typed domain interfaces.

## Adapter boundaries and ownership

- **Producer exporter (external):** stock IREE baseline in TOOL-03; `iree-ame` fork
  in TOOL-05. It reads its own compiler IR/runtime metadata and writes a bundle; it
  never calls simIR libraries.
- **simIR consumer adapter (implementation in TOOL-03):** offline bundle reader that
  validates contract/capabilities/digests, drives trace replay/observation, maps
  `device.*` records to the device boundary, and writes `feedback.json`. It does not
  call IREE or host-infer.
- **Accelerator prototype (implementation in ACCEL-02):** implements `simir.device/0.1`
  on `virt-accel` or an opt-in board seam; exposes deterministic golden/differential,
  failure/backpressure, checkpoint identity, and measured rows. Existing boards and
  frozen pins remain unchanged until admission.

## Follow-up mapping

- `TOOL-03` implements the bundle schema, standalone stock-IREE exporter baseline,
  replay adapter, version negotiation/compatibility fixtures, and feedback report.
- `TOOL-05` implements the separate-project `iree-ame` fork and conforming exporter.
- `ISA-13` implements the AME Ztt v0.6/C950 MME pilot profile/ISA path.
- `PERF-16` implements the NEMU-referenced host x86 AME/MME kernel leaf.
- `COV-14` consumes the bundle for dev/debug/demo workloads, including NEMU AME seeds
  and IREE-derived GEMM/conv/transformer/RL cases.
- `ACCEL-02` implements the device contract prototype and trace-driven feedback loop.
- `ACCEL-01` closes as contract complete; contract edits require a new ADR or version
  bump, never a silent field change.

## Consequences

- Downstream implementation now has fixed file layout, schema names, capability/version
  rules, deterministic digest/ordering rules, fail-closed policies, and device boundary
  semantics.
- No runtime/CLI/checkpoint/profile change occurs from this contract ADR; implementation
  issues own all code, ABI bumps, fixtures, and measurement gates.
