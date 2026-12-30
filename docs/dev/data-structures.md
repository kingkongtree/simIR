# Key data structures

This page maps the types a contributor touches most often, where they are defined, who owns
them, and which invariants must hold when changing them. Signatures are summarized; the
linked source is authoritative. Interface behavior is in [interfaces.md](interfaces.md);
IR and dialect schemas are expanded in [ir-dialects.md](ir-dialects.md).

## 1. Ownership map

Source: [machine.rs](../../src/rust/machine/runtime/machine.rs),
[hart.rs](../../src/rust/hart/execution/hart.rs),
[memory.rs](../../src/rust/machine/platform/memory.rs).
```text
CLI/config (simctl) ──builds──▶ BoardSpec + Profile + image/boot assets
                                      │
                                      ▼
                         Machine / SmpMachine  (board + Memory + harts + identity)
                          │          │            │
                    Hart/State    Memory       Checkpoint
                          │          │            │
                    Instruction   Bus/Device   sections
                          │
                    ir/events ──▶ timing / trace observers
```

Ownership rules:

- `machine` owns RAM, board policy, run loops, exit mapping, and checkpoints.
- `hart` owns architectural `State` and derived TLB; it reaches memory and devices only
  through `Bus`.
- `isa` owns immutable decode/profile types; `ir` owns pure analysis and event types.
- Observers (`timing`, trace sinks, RVFI) borrow events and never mutate functional state.
- `simctl` owns presentation, CLI/config conversion, debug, and exit code mapping.

## 2. ISA and profile types

| Type | Source | Meaning and invariants |
|---|---|---|
| `RawInsn` | [isa/syntax/types.rs](../../src/rust/isa/syntax/types.rs) | Raw instruction bits and length in halfword parcels. Identity for trap `tval`, encodings, trace, and cache keys. |
| `Instruction` | [isa/syntax/types.rs](../../src/rust/isa/syntax/types.rs) | Canonical typed decoded instruction: operation, registers, validated immediates, CSR addresses. Execution and IR consume this, never mnemonic strings. |
| Typed operands and formats | [isa/syntax/fields.rs](../../src/rust/isa/syntax/fields.rs), [format.rs](../../src/rust/isa/syntax/format.rs) | Field extraction/format tables shared by decode, encode, and text rendering. Format rules keep decode and encode in lockstep. |
| `Profile` | [isa/metadata/profile.rs](../../src/rust/isa/metadata/profile.rs) | Immutable capability set built from `ExtensionSet`; answers `allows(instruction)` and carries frozen profile identity. Existing bitmasks stay append-only. |
| `Extension` / `ExtensionSet` | [isa/metadata/profile.rs](../../src/rust/isa/metadata/profile.rs) | Named extension bit and typed set used to compose profiles, checkpoints, and oracle strings. |
| CSR metadata | [isa/metadata/csr.rs](../../src/rust/isa/metadata/csr.rs) | Address, privilege, read/write rules, WARL masks, and profile gating for CSRs. |
| Decode / encode entry points | [decode.rs](../../src/rust/isa/syntax/decode.rs), [encode.rs](../../src/rust/isa/syntax/encode.rs) | Fail-closed conversion between `RawInsn` and typed `Instruction`; invalid encodings return typed errors. |
| Vector instructions | [vector/mod.rs](../../src/rust/isa/extensions/vector/mod.rs), [vector/table.rs](../../src/rust/isa/extensions/vector/table.rs), [syntax/types.rs](../../src/rust/isa/syntax/types.rs) | Typed `VectorInsn`/`VectorOp`/`VecWidth`/`VecSrc`/`MemKind` operands for Zve64x decode/encode/format and execution. |

Invariant: execution semantics exist once, on typed `Instruction`. Text rendering is a
presentation projection and is never parsed back.

## 3. Hart state and execution types

| Type / field group | Source | Meaning and invariants |
|---|---|---|
| `State` | [state.rs](../../src/rust/hart/arch/state.rs) | Architectural state: `pc`, integer/FP registers, `fcsr`, privilege, traps, CSRs, PMP, counters, reservation, AIA/hypervisor banks, vector registers/CSRs under `rvv`/`rvv-fp`, `profile`, `hartid`. |
| Vector state | [state.rs](../../src/rust/hart/arch/state.rs), [execution/vector.rs](../../src/rust/hart/execution/vector.rs), [vector_fp.rs](../../src/rust/isa/extensions/vector_fp.rs) | Present only when the profile contains Zve64x: 32 x 16 B registers plus `vl`/`vtype`/`vstart`/`vxrm`/`vxsat`; `vtype.vill` and `mstatus.VS` gate execution and checkpoint encoding. `rvv-fp` adds V FP semantics over the same state plus scalar FP registers/fcsr. |
| `State::reservation` | [state.rs](../../src/rust/hart/arch/state.rs) | LR/SC reservation tuple (virtual, physical, width, observed value); cleared by SC or any overlapping store. |
| Hypervisor/VS state | [state.rs](../../src/rust/hart/arch/state.rs) | Active S CSRs switch between HS and VS banks while `virtual_enabled`; `_hs` fields retain host values. Checkpoint codec serializes the complete architectural bank set. |
| `Hart` | [hart.rs](../../src/rust/hart/execution/hart.rs) | Owns `State`, immutable `Profile`, observation sequence, and derived cold-start `Tlb`. Exposes step, state snapshots, MMU and observation helpers. |
| `Tlb` | [tlb.rs](../../src/rust/hart/memory/tlb.rs) | Derived translation cache; never serialized; invalidated by generation, fence, or `satp` change. |
| `Pmp` | [pmp.rs](../../src/rust/hart/memory/pmp.rs) | PMP entries/addresses and matching policy. |
| Trap handling | [trap.rs](../../src/rust/hart/arch/trap.rs), [csr.rs](../../src/rust/hart/arch/csr.rs) | Typed cause/tval/epc entry and delegation; precise state updates for traps and returns. |
| `StepOutcome` | [hart.rs](../../src/rust/hart/execution/hart.rs) | `Retired` or `Trapped` result of one hart step. |
| Execution | [exec.rs](../../src/rust/hart/execution/exec.rs) | Typed instruction execution against `Bus`, returning next state or a trap. No RAM/ELF/device policy. |
| Observation hooks | [observe.rs](../../src/rust/hart/execution/observe.rs) | Optional event sink plumbing; carries typed access/commit/trap events without changing execution. |

## 4. Machine, board, memory, and fabric types

| Type | Source | Meaning and invariants |
|---|---|---|
| `BoardSpec` / board presets | [board.rs](../../src/rust/machine/platform/board.rs) | Data-driven board definition: name, hart counts, RAM region, device specs/windows, IRQ wires, console/timebase policy, default profile, optional `accel: AccelBoardSpec` and `simt: SimtBoardSpec`, DTB/UART parameters. No board addresses in hart. |
| `Machine` | [machine.rs](../../src/rust/machine/runtime/machine.rs) | One hart + `Memory` + `BoardSpec` + `Profile` + source identity + step/trap counters. Owns run loop, stop conditions, observed run, checkpoint save/load. |
| `SmpMachine` | [machine.rs](../../src/rust/machine/runtime/machine.rs) | Multi-hart machine with deterministic cooperative scheduling and shared memory/device topology. |
| Boot/runtime models | [boot.rs](../../src/rust/machine/load/boot.rs), [dtb.rs](../../src/rust/machine/load/dtb.rs) | Boot asset identity, firmware handoff layout, generated DTB parameters. |
| `Memory` | [memory.rs](../../src/rust/machine/platform/memory.rs) | RAM pages + device windows + test-exit policy + optional accelerator and SIMT slots; implements the hart `Bus` contract, pumps two-phase DMA and routes accesses fail closed. |
| `FrontendPlan` / host bindings | [host.rs](../../src/rust/machine/platform/host.rs) | Typed console/backend bindings resolved from CLI/config; no env switches in core. |
| `Device` trait | [fabric/lib.rs](../../src/rust/fabric/lib.rs) | Native or lowered device contract: window bounds, MMIO read/write, IRQ level, tick, pending effect/DMA, DMA completion. |
| `Window` | [fabric/lib.rs](../../src/rust/fabric/lib.rs) | Half-open MMIO window `[base, base + size)`. |
| `DmaRequest` | [fabric/lib.rs](../../src/rust/fabric/lib.rs) | Typed DMA request issued by a device to the bus/machine. |
| `Tcm` / `TcmOwner` / `TcmSnapshot` | [tcm.rs](../../src/rust/fabric/memory/tcm.rs) | Device-local accelerator/SIMT memory (ITCM/DTCM or shared memory) backed by sparse fabric RAM, 4-byte aligned and range-checked with explicit accelerator/DMA ownership and versioned snapshots. |
| `NpuDevice` / `CommandQueue` / `Command` | [accel/lib.rs](../../src/rust/accel/lib.rs) | Deterministic accelerator device: bounded command FIFO, dispatch/executable descriptors, timeline/fence counters, ITCM/DTCM, two-phase DMA, MMIO mailbox (including matrix registers 0x48..0x64), matrix tile execution and versioned state codec (`ACCEL_STATE_VERSION=2`). |
| `ElemType` / `TileConfig` / `Tile` | [accel/matrix.rs](../../src/rust/accel/matrix.rs) | Matrix tile reference model: INT8/BF16/FP32 element types, 1..=32 shape config, raw tile bytes, soft-float GEMM accumulate, transpose and 2D DTCM load/store streaming. |
| `SimtDevice` / `Warp` / `Kernel` / `LaneOp` | [simt/lib.rs](../../src/rust/simt/lib.rs) | Deterministic SIMT device: bounded command FIFO, timeline/fence counters, one 8-lane lockstep warp interpreter over `vec_mac`/`dot_reduce`, shared-memory TCM, two-phase DMA, MMIO mailbox and versioned state codec (`SIMT_STATE_VERSION=1`). |
| `Backend` / `VecOp` / host kernels | [hostsimd/lib.rs](../../src/rust/hostsimd/lib.rs), [hostsimd/x86.rs](../../src/rust/hostsimd/x86.rs) | L2 derived runtime-probed SSE2/AVX2 integer kernels with scalar fallback (`vec_u32` add/mul/madd, bounded `i8_row_mac`); safe API, `unsafe` confined to [x86.rs](../../src/rust/hostsimd/x86.rs); not checkpoint state. |
| `gemm_accumulate` / `transpose` / soft-float primitives | [matrix-kernel/lib.rs](../../src/rust/matrix-kernel/lib.rs), [matrix-kernel/softfloat.rs](../../src/rust/matrix-kernel/softfloat.rs) | PERF-16 host matrix kernel leaf (ADR 0067): raw row-major buffer INT8 saturating / BF16 / FP32 RNE GEMM and transpose with hostsimd INT8 fast path and byte-exact scalar fallback; shared soft-float primitives re-exported by `accel::matrix`; unsafe-free, not default runtime state. |
| `FabricError` | [fabric/lib.rs](../../src/rust/fabric/lib.rs) | Typed access/route/protocol errors; never panics on guest accesses. |
| RAM stores | [ram.rs](../../src/rust/fabric/memory/ram.rs) | Sparse/shared RAM stores and reservation/PTE watch hooks used by machine memory. |
| Routes and backends | [route.rs](../../src/rust/fabric/device/route.rs), [backend.rs](../../src/rust/fabric/device/backend.rs) | Typed backend selection and fail-closed external route decisions. |
| Native devices and registry | [devices/lib.rs](../../src/rust/devices/lib.rs), [registry.rs](../../src/rust/devices/model/registry.rs) | Compatible-string registry, native device construction, typed codec/state machines. |
| Device IR binding | [devices/model/ir.rs](../../src/rust/devices/model/ir.rs) | Connects verified `DeviceIr`/lowered devices to the device registry and native adapters. |

Invariant: a device window is data on the board. The hart sees only `Bus`; no crate below
`machine` knows a board physical address.

## 5. Checkpoint container types

| Type / constant | Source | Meaning and invariants |
|---|---|---|
| Container constants | [checkpoint.rs](../../src/rust/machine/state/checkpoint.rs) | Magic, format version, format ABI, state ABI, device ABI, section codec version, header length, section keys. Versioning is fail-closed. |
| `CheckpointInfo` | [checkpoint.rs](../../src/rust/machine/state/checkpoint.rs) | Decoded header metadata: format/ABI/profile identity, source identity, sections, totals. Returned by inspect/verify without mutation. |
| `SectionInfo` | [checkpoint.rs](../../src/rust/machine/state/checkpoint.rs) | Section key, offset, length, checksum metadata used for validation and diagnostics. |
| `CheckpointError` | [checkpoint.rs](../../src/rust/machine/state/checkpoint.rs) | Typed rejection reasons for format, identity, section, codec, or validation failures. |
| Identity | [identity.rs](../../src/rust/machine/state/identity.rs) | Artifact/boot-asset identity bound into checkpoints; validates source compatibility. |
| Device sections | [devices/model/codec.rs](../../src/rust/devices/model/codec.rs) | Versioned device state codecs; each device section names its ABI and validates before restore. Boards with an accelerator/SIMT domain append a versioned `accel` payload (v2 includes matrix tiles) and/or `simt` payload inside the devices section. |

Invariants:

- Derived state (TLB, host caches, observation counters) is excluded from checkpoints.
- Restore validates the whole container and composes the replacement machine before swapping
  live state; failure leaves the target untouched.
- Cross-profile and cross-identity restore fail closed. New fields require ABI/version
  decisions, not silent extension.

## 6. IR and event structures

| Type | Source | Meaning and invariants |
|---|---|---|
| `IrInst` | [cfg.rs](../../src/rust/ir/graph/cfg.rs) | PC + typed `Instruction` + `Effects`; instruction-level IR node, never executed. |
| `BasicBlock` / `BlockId` | [cfg.rs](../../src/rust/ir/graph/cfg.rs) | Ordered instructions and outgoing edges with typed edge kinds. |
| `Cfg` / `Edge` / `EdgeKind` | [cfg.rs](../../src/rust/ir/graph/cfg.rs) | Typed control-flow graph built by `lift`; edges distinguish fallthrough, branches, calls/returns, traps, and exits. |
| `Effects` / `Control` | [effects.rs](../../src/rust/ir/graph/effects.rs) | Summarized register reads/writes, memory/CSR effects, and control classification. |
| `RegSet` | [effects.rs](../../src/rust/ir/graph/effects.rs) | Compact bit set of architectural registers touched by an instruction. |
| `Event` | [event.rs](../../src/rust/ir/schema/event.rs) | Closed enum of typed observation events: access, commit, trap. |
| `AccessEvent` / `MemoryAttrs` | [event.rs](../../src/rust/ir/schema/event.rs) | Memory access observation: sequence, PC, address/width/value, typed attributes (cacheable, shareable, device, secure). |
| `CommitEvent` | [event.rs](../../src/rust/ir/schema/event.rs) | Retired instruction observation including typed effects, next PC, and destination data. |
| `TrapEvent` | [event.rs](../../src/rust/ir/schema/event.rs) | Trap observation including cause, `tval`, `epc`, next PC, and optional raw instruction. |
| `DomainTag` / `DomainKind` / `ExecutionDomain` | [event.rs](../../src/rust/ir/schema/event.rs) | Execution-domain identity for hart, privilege, ASID, VMID, DMA, and accelerator/SIMT domains (`DomainTag::accelerator(0)` for NPU, `DomainTag::accelerator(1)` for SIMT). |
| `EventSink` / `EventTrace` | [event.rs](../../src/rust/ir/schema/event.rs) | Optional typed observation sink and owned deterministic trace consumed by timing/trace. |
| Text render | [render.rs](../../src/rust/ir/text/render.rs) | LLVM-IR-style presentation only; never parsed back or used by execution. |

## 7. Dialect schema structures

| Type | Source | Meaning and invariants |
|---|---|---|
| `DialectId` / `Version` | [dialect/lib.rs](../../src/rust/dialect/lib.rs) | Closed dialect name and schema version; every schema carries both. |
| `Stage` | [dialect/lib.rs](../../src/rust/dialect/lib.rs) | Verification stage ordering for deterministic diagnostics. |
| `Verify` / `Render` | [dialect/lib.rs](../../src/rust/dialect/lib.rs) | Schema validation and deterministic rendering traits; rendered text is never parsed back. |
| `DeviceIr` | [device.rs](../../src/rust/platform-ir/model/device.rs) | Device dialect schema: registers, rules, ports, IRQ outputs, effects. Contains offsets and abstract ports, no physical addresses. |
| `RuleIr`, `ExprIr`, `ActionIr`, `AccessKind` | [device.rs](../../src/rust/platform-ir/model/device.rs) | Typed MMIO matching, expression evaluation, and action/effect representation verified before execution. |
| `PlatformIr` | [platform.rs](../../src/rust/platform-ir/model/platform.rs) | Platform dialect schema: nodes, windows, ports, IRQ wires, clocks, resets, bindings. Owns physical topology. |
| `DeviceTxn`, `PassthroughContract` | [txn.rs](../../src/rust/platform-ir/model/txn.rs) | Normalized device transaction records and passthrough contract with canonical fallback policy. |
| `LoweredDevice` / `LowerError` | [devir/lib.rs](../../src/rust/devir/lib.rs) | Compact numeric execution representation produced by `lower_device`; errors are typed and fail closed. |
| Co-sim model | [cosim-proto/model/mod.rs](../../src/rust/cosim-proto/model/mod.rs) | TLM/AMBA transaction dialect payloads and message envelopes with dialect identity/version checks. |
| `OpGraphIr` / `OpNode` / `OpEdge` / `FeatureColumn` | [timing/schema/opgraph.rs](../../src/rust/timing/schema/opgraph.rs) | Timing/op-graph dialect (`timing-opgraph` 1.0): op-class nodes with counts, typed dependency edges with distances, exact-integer feature columns (`count`/`cycles`/`bytes`/`ppm`); verified and deterministically rendered, never execution input. |
| `MatrixIr` / `MatrixOp` / `MatrixOpKind` / `Resource` | [matrix-ir/schema.rs](../../src/rust/matrix-ir/schema.rs), [matrix-ir/linalg.rs](../../src/rust/matrix-ir/linalg.rs) | Neutral matrix dialect (`matrix-ir` 0.1): closed load/store/mma/transpose/fence ops with static shape, dtype/acc/rounding/layout, abstract tile/acc/mem resources, shared INT8 GEMM golden ops, deterministic render, fail-closed verify, and canonical JSON Linalg-subset importer; not MLIR/MLIR-linked and not an execution VM. |
| Co-sim wire/runtime | [codec.rs](../../src/rust/cosim-proto/wire/codec.rs), [loopback.rs](../../src/rust/cosim-proto/runtime/loopback.rs) | Deterministic wire encode/decode and loopback session; host transports stay outside the schema. |

## 8. Timing, CLI, and configuration types

| Type | Source | Meaning and invariants |
|---|---|---|
| `TimingConfig` | [config.rs](../../src/rust/timing/schema/config.rs) | Validated pipeline, cache, memory-hierarchy, and optional `queue`, `hazards`, `tlb`, and `contention` parameters. Invalid configs fail closed. |
| `PipelineConfig` / `CacheConfig` / `MemoryHierarchyConfig` / `BranchResolution` | [config.rs](../../src/rust/timing/schema/config.rs) | Typed timing parameters with explicit defaults and validation rules; `CacheConfig` carries the latency split (`tag`/`data`/`response`/sequential), replacement, prefetcher (`PrefetchConfig`), write allocate/clean, MSHRs/targets, and `MemoryHierarchyConfig` carries channels/bus bytes. `CacheConfig::new` keeps symmetric tag/data latencies and zero response latency. |
| `CacheHierarchyIr` / `CacheLevelIr` / `PrefetchIr` / `MemoryIr` / `GEM5_CLASSIC_DIMENSIONS` | [cache_dialect.rs](../../src/rust/timing/schema/cache_dialect.rs) | `timing-cache-hierarchy` 1.0 dialect document, deterministic render, typed `AdmissionRejection`, and the pinned GEM5 classic-cache dimension mapping record with modeled vs rejected-at-admission status. |
| `CacheModelReport` / `ReplacementPolicy` / `PrefetchKind` | [report.rs](../../src/rust/timing/schema/report.rs), [config.rs](../../src/rust/timing/schema/config.rs) | Optional cache-model report (MSHR wait cycles, per-level prefetch fills) and the replacement/prefetcher enums; present only when an extended cache dimension is active. |
| `CandidateIr` / `CandidateError` / `profile` / `profile_candidate` | [candidate.rs](../../src/rust/timing/schema/candidate.rs) | Typed offline candidate schema admitting to `TimingConfig` with named `cache_dialect` admission errors, plus static named timing-profile presets (`default`, `prefetch-nextline`, `prefetch-stride-4`, `pinned-gem5-classic`) and their names. |
| `QueueConfig` / `OpClass` / `OpClassConfig` / `OpClassesConfig` | [config.rs](../../src/rust/timing/schema/config.rs) | Decoupled queue/ROB parameters: capacities, issue width, scoreboard toggle, memory hook, and per-class latency/throughput/uops. `None` in `TimingConfig` keeps the 5-stage report only. |
| `HazardConfig` / `TlbConfig` / `ContentionConfig` | [config.rs](../../src/rust/timing/schema/config.rs) | Optional 5-stage hazard (store-buffer entries, forwarding, memory ports), LRU TLB/page-walk, and multi-hart shared-port contention parameters. All `None` by default. |
| `TimingReport` | [report.rs](../../src/rust/timing/schema/report.rs) | Deterministic result: cycles, instructions, traps, stall counts, cache report, optional `tlb`, `contention`, and `hazards` reports, commit timeline, and optional `queue` sub-model report. |
| `StallCounts` / `CommitTiming` | [report.rs](../../src/rust/timing/schema/report.rs) | Typed stall categories and per-commit cycle/pc timing rows. |
| `HazardReport` / `TlbReport` / `ContentionReport` | [report.rs](../../src/rust/timing/schema/report.rs) | Store-buffer full/forwarded/drained and structural-hazard counts, TLB accesses/hits/misses/walks/walk cycles, and shared harts/ports/accesses/contention cycles. |
| `QueueReport` / `QueueStalls` / `QueueOccupancy` | [report.rs](../../src/rust/timing/schema/report.rs) | Decoupled sub-model result: cycles, commands, uops, traps, stall cycles, CQ/UQ/RS/ROB occupancy peaks, its own cache/tlb/contention reports, and commit cycles. |
| `PipelineModel` | [pipeline.rs](../../src/rust/timing/model/pipeline.rs) | Deterministic state machine fed by `EventTrace`; read-only with respect to guest state; attaches the queue sub-model when configured. |
| `MemorySystem` | [memory.rs](../../src/rust/timing/model/memory.rs) | Shared cache-hierarchy layer plus optional LRU TLB and multi-hart shared-port contention; pass-through with the default fields. |
| `queue::run` | [queue.rs](../../src/rust/timing/model/queue.rs) | Pure decoupled command/uop queue and ROB simulation over parsed trace steps with integer cycle arithmetic. |
| `Command` / `Config` / `GlobalArgs` | [cli.rs](../../src/rust/simctl/frontend/cli.rs) | Closed CLI command enum, validated config key/value model, and global arguments. |
| Subcommand args | [cli.rs](../../src/rust/simctl/frontend/cli.rs) | Typed `RunArgs`, `TimingArgs`, `BootArgs`, `InspectArgs`, `CkptArgs`, `DebugArgs`, backend bindings, and `PerfTier`. |
| Exit mapping | [main.rs](../../src/rust/simctl/main.rs) | Maps typed command errors and guest outcomes to stable CLI exit codes. |

## 9. Evolution checklist

When adding or changing a structure:

1. Decide whether it is architectural, derived, presentation, or planning state.
2. Add typed construction and validation. Guest-controlled malformed input fails closed.
3. Check determinism: ordering, serialization, iteration, and arithmetic must not depend on
   host clocks, randomness, or hash-map order.
4. Decide checkpoint/profile/dialect/event compatibility. Append or version explicitly;
   never change frozen identities silently.
5. Update this page plus the relevant interface or IR/dialect page when ownership, fields,
   or boundaries change.
