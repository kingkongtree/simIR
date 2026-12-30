# IR design and dialect definitions

simIR has two distinct typed layers that are often called "IR": the functional
instruction-level analysis IR and the closed dialect schemas used for platform, device, and
co-simulation data. Neither is an execution VM or an optimizer pass pipeline. This page
defines both, their contracts, and the checklist for adding a dialect.

## 1. Layer map

| Layer | Crate / entry | Shape | Used for | Never used for |
|---|---|---|---|---|
| ISA typed model | [isa/lib.rs](../../src/rust/isa/lib.rs), [decode.rs](../../src/rust/isa/syntax/decode.rs) | `RawInsn` ↔ typed `Instruction` | Decode, execute, encode, profile checks | State, memory, host I/O |
| Instruction-level analysis IR | [ir/lib.rs](../../src/rust/ir/lib.rs) | `IrInst`, `BasicBlock`, `Cfg`, `Effects`, `Control` | Instruction/CFG inspection, effects, tests, analysis | Execution, SSA optimization, runtime mutation |
| Observation event schema | [ir/schema/event.rs](../../src/rust/ir/schema/event.rs) | `AccessEvent`, `CommitEvent`, `TrapEvent`, `EventTrace` | Trace, timing, RVFI, tests | Function semantics, mutable state |
| Dialect spine | [dialect/lib.rs](../../src/rust/dialect/lib.rs) | `DialectId`, `Version`, `Verify`, `Render` | Closed typed schema envelopes | Pass manager, code generation |
| Platform/device dialects | [platform-ir/lib.rs](../../src/rust/platform-ir/lib.rs) | `DeviceIr`, `PlatformIr`, `DeviceTxn`, `PassthroughContract` | Board/device description, verification, transactions | Physical addresses inside `DeviceIr` |
| Co-sim dialect | [cosim-proto/lib.rs](../../src/rust/cosim-proto/lib.rs) | the message model, AMBA/TLM payloads, wire codec/stream | External transaction messaging and probes | Host I/O or SDK handles in schema |
| Timing/op-graph dialect | [timing/schema/opgraph.rs](../../src/rust/timing/schema/opgraph.rs) | `OpGraphIr`: op-class nodes, typed dependency edges, exact-integer feature columns | Offline calibration features, DSE inputs, external export projection | Functional instruction execution, runtime inference, cycle truth |
| Cache-hierarchy dialect | [timing/schema/cache_dialect.rs](../../src/rust/timing/schema/cache_dialect.rs) | `CacheHierarchyIr`: level role/scope, geometry, latency split, MSHRs, prefetcher, replacement/write policy, memory organization | Candidate cache profiles, GEM5 classic-cache dimension parity and admission | Functional instruction IR, runtime inference, hardware claims |

Source: crate module roots linked in the table above.
```mermaid
flowchart LR
    RAW[RawInsn] --> DEC[isa decode]
    DEC --> INS[Instruction]
    INS --> EXEC[hart execute]
    INS --> LIFT[ir lift]
    LIFT --> CFG[Cfg + Effects]
    EXEC --> EV[EventTrace]
    EV --> TIM[timing model]
    EV --> TRACE[RVFI / trace export]
    SCHEMA[DeviceIr / PlatformIr / CoSim] --> VER[dialect verify + render]
    DI[DeviceIr] --> LOWER[devir lower_device]
    LOWER --> DEV[devices / fabric Device]
    CFG --> AN[analysis and tests]
```

## 2. Instruction-level IR

### 2.1 Design contract

Source: [ir/lib.rs](../../src/rust/ir/lib.rs), [cfg.rs](../../src/rust/ir/graph/cfg.rs),
[effects.rs](../../src/rust/ir/graph/effects.rs).

- The IR is typed at the instruction level. It stores `RawInsn`/`Instruction` semantics
  rather than a second hand-written opcode table.
- `lift` builds basic blocks from a decoded code region. Block boundaries follow typed
  control effects; edges distinguish fallthrough, branches, calls, returns, traps, and
  exits without inventing unverified targets.
- `effects(&Instruction)` returns a typed summary: register reads/writes (`RegSet`), memory
  and CSR classification, and `Control`. This is reused by analysis and tests.
- The crate is types and pure analysis. It never executes guest code, allocates architectural
  state, reads host time, or feeds rendered text back into execution.
- Text rendering in [ir/text/render.rs](../../src/rust/ir/text/render.rs) is an
  LLVM-IR-style presentation projection for documentation, debugging, and diff review. It is
  not a parser input and not a serialization contract.

### 2.2 Data model essentials

| Type | Fields / meaning | Invariant |
|---|---|---|
| `RawInsn` | Raw bits + length in parcels | Encoding truth for traps, identity, and checkpoints |
| `Instruction` | Typed op + operands/CSR address | Canonical semantic input to execution and effects |
| `IrInst` | `pc`, `Instruction`, `Effects` | One instruction-level IR node |
| `BasicBlock` / `BlockId` | Stable IDs, start PC, instructions, outgoing edges | Ordered instructions; edges name typed kinds |
| `Edge` / `EdgeKind` | Control edge and optional target | Unresolved targets stay explicit `Option`; do not guess |
| `Cfg` / `CfgError` | Blocks + typed construction errors | Construction fails with typed diagnostics, never panics |
| `RegSet` | Compact touched-register bit set | Tracks architectural GPR/FP/vector register accesses |
| `Effects` / `Control` | Reads/writes/memory/CSR/control summary | Derived from typed instruction semantics; single source |
| `Event` | Closed enum of typed observation events | Serialized order is deterministic |

### 2.3 Observation event schema

Source: [event.rs](../../src/rust/ir/schema/event.rs),
[observe.rs](../../src/rust/hart/execution/observe.rs).

- Every event carries a deterministic `seq`, `pc` where applicable, and a `DomainTag`
  (`DomainKind`, optional privilege/ASID/VMID/DMA id). `ExecutionDomain` provides the
  domain identity for future accelerator/DMA emitters.
- `AccessEvent` records typed access kind, address/width/value, `MemoryAttrs`, and domain.
- `CommitEvent` records typed instruction, `next_pc`, `Effects`, destination writes, and
  domain.
- `TrapEvent` records cause, `tval`, `epc`, `next_pc`, optional raw instruction, and domain.
- `EventSink` is a read-only observer boundary. `EventTrace` is the owned deterministic
  sequence consumed by timing and trace export. Removing an observer never changes guest
  behavior or checkpoint state.

## 3. Dialect framework

### 3.1 Envelope and verification contract

Source: [dialect/lib.rs](../../src/rust/dialect/lib.rs).

A dialect is a closed, typed schema with an explicit identity and version, plus
deterministic verification and rendering. It is not an MLIR execution dialect and has no
pass manager.

| Concept | Contract |
|---|---|
| `DialectId` | Closed name string such as `device`, `platform`, `passthrough`, or `cosim-proto`. Every schema stores it. |
| `Version` | Schema version checked explicitly; unknown versions fail closed. |
| `Stage` | Deterministic ordering for verification diagnostics and pipeline phases. |
| `Verify` | Returns typed `VerifyError` with stage/path/field context. No panics on malformed input. |
| `Render` | Deterministic human-readable text only. Rendered output is never parsed back. |
| `verify_envelope` | Checks the expected dialect id and version before schema-specific checks. |

Rules for all dialect schemas:

1. Schemas are declarative data. Execution, host I/O, and simulator SDK types stay outside
   the schema types.
2. Verification runs before any lowering, routing, or execution decision.
3. Rendering is deterministic for identical input and stable enough for review diffs, but
   not a round-trip serialization format.
4. Unknown fields, versions, ports, or operations fail closed with a typed error.
5. Adding a dialect requires tests for envelope rejection, schema validation, and render
   determinism; adding lowering requires equivalence tests against the native path.

### 3.2 Dialect catalog

Source: [platform-ir/lib.rs](../../src/rust/platform-ir/lib.rs),
[devir/lib.rs](../../src/rust/devir/lib.rs),
[cosim-proto/lib.rs](../../src/rust/cosim-proto/lib.rs).

| Dialect | In-repo source | Purpose and contract | Lowering / execution |
|---|---|---|---|
| `device` | [platform-ir/model/device.rs](../../src/rust/platform-ir/model/device.rs) | `DeviceIr`: registers, rules, expressions, actions/effects, abstract ports and IRQ outputs. No physical addresses or SDK types. | Verified then lowered by `devir::lower_device` into compact numeric tables used by native/fabric devices. |
| `platform` | [platform-ir/model/platform.rs](../../src/rust/platform-ir/model/platform.rs) | `PlatformIr`: physical topology nodes, windows, ports, IRQ wires, clocks, resets, bindings. Owns physical addresses and topology. | Verified into board/runtime wiring and topology data; no instruction execution semantics. |
| `passthrough` | [platform-ir/model/txn.rs](../../src/rust/platform-ir/model/txn.rs) | `PassthroughContract`: normalized device transaction and canonical fallback policy. | Used with backend/route decisions and transaction evidence; unclaimed routes fail closed. |
| `cosim-proto` | [cosim-proto/model/msg.rs](../../src/rust/cosim-proto/model/msg.rs), [model/amba.rs](../../src/rust/cosim-proto/model/amba.rs), [model/tlm.rs](../../src/rust/cosim-proto/model/tlm.rs) | Typed transaction/message dialect with envelope identity/version, TLM/AMBA payloads, deterministic codec and stream framing. | Loopback runtime and env-gated probes; external host adapters remain outside the schema. |
| `timing-opgraph` | [timing/schema/opgraph.rs](../../src/rust/timing/schema/opgraph.rs) | `OpGraphIr` 1.0: named op-class nodes with counts, typed dependency edges (`data`/`control`/`resource`) with positive distances, and exact-integer feature columns (`count`/`cycles`/`bytes`/`ppm`); fails closed on envelope, duplicate/dangling/self/zero-distance, and ppm range errors; deterministic text rendering is never parsed back. | Offline calibration feature input and external IREE export projection ([offline-calibration.md](../performance/offline-calibration.md)); never execution semantics, runtime inference, or a cycle oracle. |
| `timing-cache-hierarchy` | [timing/schema/cache_dialect.rs](../../src/rust/timing/schema/cache_dialect.rs) | `CacheHierarchyIr` 1.0: cache levels in simIR vocabulary (role, scope, geometry, tag/data/response latency split, sequential access, MSHRs/targets, prefetcher, replacement/write policy, allocate/clean, read-only) plus memory latency/channels/bus bytes; fails closed on envelope, duplicate names, and ranges; `admit()` converts to the timing model or returns a typed `AdmissionRejection` per unmodeled dimension. | Cache-dimension parity with the pinned GEM5 classic-cache mapping record (`GEM5_CLASSIC_DIMENSIONS`, [ADR 0044](../adr/0044-cache-hierarchy-dialect-and-gem5-classic-dimension-mapping.md)); candidate cache profiles ([cache-timing.md](../performance/cache-timing.md)); never execution semantics, runtime inference, or a cycle oracle. |
| `matrix-ir` | [matrix-ir/schema.rs](../../src/rust/matrix-ir/schema.rs), [matrix-ir/linalg.rs](../../src/rust/matrix-ir/linalg.rs) | `MatrixIr` 0.1: closed neutral matrix ops (`load`/`store`/`mma`/`transpose`/`fence`) with static shapes, dtype/accumulator/rounding/layout, abstract tile/accumulator/memory resources, shared golden sequence, and deterministic render; fails closed on envelope, ids/shapes/bounds/arithmetic pairing/fence targets; offline Linalg-subset canonical JSON importer without MLIR/LLVM. | Semantic middle for the `ame-ztt-v06`, `c950-mme-v06`, and `virt-accel-matrix` backend lowerings ([ADR 0066](../adr/0066-neutral-matrix-ir-linalg-subset-and-backend-dialects.md)); never MLIR/MLIR runtime input, execution VM, or pass pipeline. |

### 3.3 `DeviceIr` definition checklist

`DeviceIr` is the reference example for a new schema. A valid device dialect document
contains:

| Field group | Meaning | Verification rule |
|---|---|---|
| Envelope | `dialect`, `version`, `name` | Correct `device` dialect id and supported version; non-empty stable name |
| Window | `window_size` | Non-zero; binding window size must match lowering |
| `Registers` | `RegIr` offset, width, reset, named typed fields | Unique offsets/lengths; legal widths; reset fits width |
| `Rules` | `RuleIr`: access kind, offset match, width, ordered `ActionIr` | No overlapping ambiguous rules; expressions/actions reference known registers/ports |
| `Ports` | `PortIr` name/kind/payload | Unique names; supported port kinds only; no physical addressing |
| `IrqOut` | `IrqOutIr` name + port | References a valid port; lowering rejects unsupported IRQ outputs explicitly |
| `Effects` | `DeviceEffect`, `ActionIr`, `ExprIr`, `UnaryOp`, `BinaryOp` | Typed evaluation with defined width/overflow behavior; no host callbacks |

Lowering rules in [devir/lib.rs](../../src/rust/devir/lib.rs):

- `lower_device(ir, base, size)` verifies the schema, checks window binding, rejects
  unsupported ports/IRQ outputs, and produces a `LoweredDevice` with numeric indices,
  sorted rules, and compact actions.
- Execution performs no string lookup, schema traversal, or allocation on an MMIO access.
- A schema change that affects lowering or runtime behavior requires new equivalence tests
  and a version decision.

### 3.4 Co-simulation dialect boundary

Source: [cosim-proto/lib.rs](../../src/rust/cosim-proto/lib.rs),
[codec.rs](../../src/rust/cosim-proto/wire/codec.rs),
[loopback.rs](../../src/rust/cosim-proto/runtime/loopback.rs).

- Schema modules are host-neutral. They contain typed messages, TLM/AMBA payloads, and
  deterministic encoding/decoding.
- Wire transport and host probes live in dedicated modules/tests and stay out of core
  crates. Loopback and stream probes validate framing; they are not evidence for full
  transaction forwarding.
- An external adapter must name its claimed scope (stream-only or transaction forwarding),
  pin the endpoint/tool version, and fail closed on unknown or unclaimed routes.

## 4. Future IR boundaries

Planning for these boundaries is tracked only in [TODO.md](../../TODO.md):

- Accelerator domains reuse typed events and fabric contracts, not CPU instruction
  semantics; their dialect identity and verification rules are defined before execution code.
- External compiler ecosystems such as IREE/MLIR are offline reference or export adapters,
  never the core execution IR or a required core dependency. The offline export projection
  is [opgraph.py](../../tools/calib/opgraph.py); it never links or vendors the external
  runtime.

## 5. Adding or changing a dialect

1. Define the closed schema and its `DialectId`/`Version`. Decide what is architectural
   data versus presentation or host policy.
2. Implement typed `Verify` with deterministic stage ordering and fail-closed errors.
3. Implement deterministic `Render`; document that it is not parsed back.
4. Add rejection tests for wrong dialect id, wrong version, malformed fields, and
   unsupported variants.
5. If the dialect feeds execution or board wiring, implement lowering or routing behind a
   typed boundary and add equivalence/golden tests.
6. Update [data-structures.md](data-structures.md), this page, and the KB evaluation
   questions when the schema surface changes. Record any released future capability in
   release docs and clear its [TODO.md](../../TODO.md) entry.
