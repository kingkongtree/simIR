# Architecture: layers, control flow, data flow, and invariants

This guide is the fast mental model for third-party developers. It shows where each
responsibility lives, how a command reaches the hart, how data moves between layers, and
which invariants hold across the code. Release contracts live in [docs/ISA.md](../ISA.md),
the implementation feature map in §12 below, evidence rules in
[cli-config-testing.md §7](cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence),
measured data in [performance/](../performance/README.md), and decisions in
[docs/adr/](../adr/README.md).

## 1. Goals and constraints

- **Correct before fast before featureful.** Architectural behaviour, traps, and checkpoint
  state are exact before performance; timing is a separate, honest model.
- **Typed, explicit, testable.** Instructions, operands, CSRs, traps, config, transactions,
  and errors are types; strings are presentation only.
- **One execution core.** Bare, Linux, SMP, GDB, and checkpoints drive the same Hart step.
- **Guest binaries first.** ISA/feature correctness is proven by guests on simIR plus an
  independent oracle (QEMU); Rust UTs guard modules and algorithms.
- **Observable, not entangled.** Trace, timing, IR, and GDB observe typed events and never
  change semantics. Timing is optional.
- **No magic.** No hardcoded PC ranges or host paths in algorithms; no runtime environment
  switches or test hooks in core/platform; env bootstraps tools only; config is typed.
- **Bytes plus text.** Raw instruction bytes and compact typed binary are internal;
  human-readable LLVM-IR-style text is render/export only, never parsed back. LLVM/MLIR are
  tooling/export components, not the CPU execution IR.

## 2. Workspace layers

Every crate has one architectural responsibility. Dependencies point downward only; cycles
and back-edges are defects. Crate roots are linked from the table.

| Layer | Crate | Owns | Must not own |
|---|---|---|---|
| ISA contract | [isa](../../src/rust/isa/lib.rs) | Typed instruction model, decode/encode/format, u64 profile bits, CSR metadata, Zve64x vector types | State, memory, files, environment |
| Instruction IR | [ir](../../src/rust/ir/lib.rs) | Typed instruction-level graph/CFG, effect summaries, observation events | Execution, host time, random state |
| Trace presentation contract | [trace-view](../../src/rust/trace-view/lib.rs) | Shared trace filter masks, deterministic field render helpers, typed trace/selection/view/action/evidence/capability projections and canonical JSON | Execution, host I/O, observer mutation, parsing rendered text |
| Knowledge MCP contract | [knowledge-view](../../src/rust/knowledge-view/lib.rs) | Typed audience/scope/citation/recipe contracts and canonical JSON for knowledge and recipe MCP tools | Execution, host I/O, retrieval index storage, model inference |
| Dialect spine | [dialect](../../src/rust/dialect/lib.rs) | Dialect identity, schema version, verification errors, deterministic rendering | Concrete schemas, execution |
| Neutral matrix dialect | [matrix-ir](../../src/rust/matrix-ir/lib.rs) | Closed `matrix-ir` 0.1 semantic ops/resources, verification/render, Linalg-subset offline importer, shared golden ops | MLIR/LLVM dependency, raw MLIR parsing, backend encodings, execution |
| Platform/device schemas | [platform-ir](../../src/rust/platform-ir/lib.rs) | `device`, `platform`, `passthrough` dialect models and verification | Physical addresses in `DeviceIr`, execution, SDK handles |
| Schema lowering | [devir](../../src/rust/devir/lib.rs) | Construction-time lowering of `DeviceIr` to compact executable device data | Runtime schema traversal, topology |
| Device/memory contracts | [fabric](../../src/rust/fabric/lib.rs) | `Device` contract, windows, DMA request, memory stores, typed backend routes | Concrete device behavior, ISA semantics |
| Native devices | [devices](../../src/rust/devices/lib.rs) | ACLINT, PLIC, IMSIC/APLIC, UART8250, RTC, virtio, test-exit, registry | Board topology, ELF, CLI, host transports |
| Hart execution | [hart](../../src/rust/hart/lib.rs) | Architectural `State`, CSR/trap/privilege/MMU/PMP logic, vector execution, one step, `Bus` contract | RAM allocation, ELF, files, timing, test-exit policy |
| Machine runtime | [machine](../../src/rust/machine/lib.rs) | `BoardSpec`, loaders, memory wiring, boot, SMP scheduler, checkpoints, identity, fast-path leaves | Instruction decoding, device register semantics, CLI parsing |
| Timing model | [timing](../../src/rust/timing/lib.rs) | Typed timing config/report and deterministic trace-driven pipeline/cache simulation | Mutating functional state, reading host clocks in model math |
| Co-sim protocol | [cosim-proto](../../src/rust/cosim-proto/lib.rs) | TLM/AMBA message dialect, wire codec/stream, loopback and env-gated probe | Host I/O in schema, simulator SDK types |
| vhost leaf | [vhost](../../src/rust/vhost/lib.rs) | vhost-user-blk master subset with isolated Linux host I/O | Unsafe outside its host leaf, canonical semantics |
| Host SIMD leaf | [hostsimd](../../src/rust/hostsimd/lib.rs) | Runtime-probed SSE2/AVX2 integer vector/matrix kernels with scalar fallback | Core dependency, FP kernels, unprobed dispatch |
| Host matrix kernel leaf | [matrix-kernel](../../src/rust/matrix-kernel/lib.rs) | PERF-16 scalar canonical model and x86 INT8 host matrix kernels over raw element buffers, shared integer-only FP32/BF16 soft-float primitives, fail-closed shape/buffer checks | Default runtime path, unsafe, device model, CPU ISA encoding |
| Accelerator/SIMT leaves | [accel](../../src/rust/accel/lib.rs), [simt](../../src/rust/simt/lib.rs) | Deterministic NPU mailbox/TCM/matrix and GPU warp/shared-memory device models with typed state codecs | Core dependency, CPU ISA extension, host threads |
| FFI leaf | [ffi](../../src/rust/ffi/lib.rs) | Versioned stable C ABI over opaque machine/checkpoint handles; unsafe confined to [abi.rs](../../src/rust/ffi/abi.rs) | Internal layouts, required by core, semantics changes |
| Test harness | [simctl tests](../../src/rust/simctl/tests/workloads_linux.rs) | Guest discovery/build, QEMU/simir runners, frozen oracle strings | Production runtime hooks |
| CLI frontend | [simctl](../../src/rust/simctl/lib.rs) | Library facade (`app::run_args`, dump/trace/debugger/frontend modules), typed CLI/config, command dispatch, traces, GDB stub, exit codes | ISA/device implementation details |

Dependency direction (acyclic): `isa` ← `ir`; `isa` + `ir` ← `hart`; `dialect` ← `platform-ir` ←
`fabric` ← `devices`/`devir`; `matrix-ir` → `dialect`; `matrix-kernel` →
`matrix-ir`/`hostsimd`; `accel` → `matrix-kernel`; `cosim-proto` → `dialect`;
`isa` + `hart` + `ir` + `fabric` +
`devices` + `devir` + `platform-ir` + `vhost` + `accel` + `simt` ← `machine`; `machine` ←
`ffi`; `isa` + `ir` ← `timing`; `isa` + `ir` ← `trace-view`; `trace-view` ← `knowledge-view`;
`trace-view` ← `simctl`; `simt` → `fabric`/`ir`/`isa`; `vhost` → `fabric`; `simctl` is top. Hart never reads a file or knows `0x100000`; that belongs to machine.

Source: workspace manifests in [src/rust/Cargo.toml](../../src/rust/Cargo.toml) and crate
roots listed above.
```mermaid
flowchart TD
    simctl --> trace_view[trace-view]
    knowledge_view[knowledge-view] --> trace_view
    simctl[simctl] --> machine[machine]
    simctl --> hart[hart]
    simctl --> timing[timing]
    simctl --> fabric[fabric]
    machine --> hart
    machine --> fabric
    machine --> devices[devices]
    machine --> devir[devir]
    machine --> vhost[vhost]
    machine --> accel[accel]
    machine --> simt[simt]
    accel --> hostsimd[hostsimd]
    simt --> fabric
    simt --> ir
    simt --> isa
    hart --> hostsimd
    hart --> ir[ir]
    hart --> isa[isa]
    ir --> isa
    trace_view --> ir
    trace_view --> isa
    timing --> ir
    timing --> isa
    devices --> fabric
    devices --> platform_ir[platform-ir]
    devir --> fabric
    devir --> platform_ir
    platform_ir --> dialect[dialect]
    fabric --> platform_ir
    cosim[cosim-proto] --> dialect
    vhost --> fabric
    ffi[ffi] --> machine
```

The diagram is intentionally acyclic. If a change needs a new back-edge, move the contract
to the lower layer or add a typed adapter leaf. The dependency-tier policy for optional
seams is in [extension-seams.md §5](extension-seams.md#5-external-dependency-tiers-and-borrowing-boundaries).

## 3. Command control flow

`simctl` parses one typed command and global/config options, then dispatches to a command
handler. Handlers build a `Machine` (or inspect a DTB/checkpoint) and map typed errors to
stable exit codes. The CLI never decodes instructions or implements device behavior.

Source: [cli.rs](../../src/rust/simctl/frontend/cli.rs),
[main.rs](../../src/rust/simctl/app.rs),
[machine.rs](../../src/rust/machine/runtime/machine.rs).
```mermaid
sequenceDiagram
    participant U as User
    participant CLI as simctl frontend
    participant M as Machine runtime
    participant H as Hart step
    participant B as Bus
    participant F as Fabric devices
    participant O as Observer
    U->>CLI: simir run guest.elf --profile ... --board ...
    CLI->>CLI: parse globals + config + typed RunArgs
    CLI->>M: load ELF / BoardSpec / profile
    M->>M: validate image, RAM, board, build identity
    loop until exit, stop marker, or max_steps
        M->>H: step()
        H->>B: fetch parcels / read / write
        B->>M: RAM window or device dispatch
        B->>F: MMIO / DMA / interrupt sampling
        H-->>O: optional typed Access/Commit/Trap events
        M->>M: check test-exit / stop condition
    end
    M-->>CLI: exit status + counters + optional trace
    CLI-->>U: stable exit code + output
```

Key control-flow guarantees:

- Bare `run`, Linux `boot`, SMP, GDB, checkpoint restore, and `timing` all drive the same
  `Hart::step` path. There is no alternate execution engine.
- Observation is optional and read-only. Removing an observer cannot change guest state,
  checkpoints, timing inputs, or exit codes.
- Runtime shutdown is explicit: guest test-exit, configured stop marker, instruction
  budget, or typed error. Errors map to the exit codes printed by `simir --help` and
  documented in [cli-config-testing.md §1](cli-config-testing.md#1-frontend-and-configuration-architecture).
- Guest faults are traps handled by the hart; they are not host panics or CLI errors.

### 3.1 End-to-end instruction path

Source: [`Machine::step`](../../src/rust/machine/runtime/machine.rs),
[`Hart::step`](../../src/rust/hart/execution/hart.rs),
[`Profile::allows`](../../src/rust/isa/metadata/profile.rs),
[`Exec`](../../src/rust/hart/execution/exec.rs),
[`State::enter_trap`](../../src/rust/hart/arch/csr.rs).
```text
simir run guest.elf
  machine::elf  -> Image { entry, PT_LOAD } loaded into sparse Memory (BSS zero-fill)
  Machine { hart, memory, steps, traps } -> run(max_steps) -> Machine::step -> Hart::step
  Hart::step:
    fetch parcels via Bus        -- 16-bit parcels; 32-bit at pc%4==2 may straddle pages
    decode (32-bit or RVC expand)-- DecodeError -> trap 2, tval = raw encoding
    profile.allows(ins)?         -- false -> trap 2 (A/F/D/C/B/H gating)
    execute(ins, pc, bus)        -- typed ops; load/store via Bus; CSR rules
      Exec::Next -> state.pc = next; tick(retired); Retired
      Exec::Trap -> enter_trap(cause, tval, epc); tick(false); Trapped
  Machine checks Memory::test_exit() -> exit code (0 pass, 1 fail) -> simir exit code
```

`simir timing <elf>` runs the same Machine with an EventTrace observer and feeds the trace
to `timing::simulate` (read-only; guest results byte-identical). `simir boot` layers the
OpenSBI/Linux boot path (fw_dynamic + generated DTB) on the same step. The hart never sees
RAM, ELF, or test-exit; the machine never decodes instructions.

Three representations of an instruction, always:

1. **Raw bytes** (`RawInsn { bits, len }`) — encoding truth and identity: illegal-instruction
   tval, RVC page-straddle, mepc mask, checkpoint/cache keys.
2. **Typed `Instruction`** — canonical internal form: op, registers, validated immediates,
   CSR address; no mnemonic strings, no operand re-parsing.
3. **Rendered text** — presentation for debug/docs/visualisation, never parsed back.

State ownership: `State` (pc/x/f/mode/CSR bank/reservation) is mutated only by hart code;
`Memory` owns pages, device windows, and test-exit and implements `Bus`; `Machine` owns
wiring, run loops, exit mapping, and optional observed runs (`run_observed`); `Profile` is
an immutable capability set checked per instruction.

## 4. Data flow through the system

Data moves through three canonical stages: input assets become machine state, machine state
changes through typed instructions and transactions, and typed events feed observers.

Source: [elf.rs](../../src/rust/machine/load/elf.rs),
[boot.rs](../../src/rust/machine/load/boot.rs),
[exec.rs](../../src/rust/hart/execution/exec.rs),
[event.rs](../../src/rust/ir/schema/event.rs),
[pipeline.rs](../../src/rust/timing/model/pipeline.rs).
```mermaid
flowchart LR
    ELF[ELF / Linux assets] --> Loaders[machine loaders]
    DTB[BoardSpec / DTB] --> Machine[machine]
    Loaders --> Image[Image / Memory / Boot layout]
    Image --> Machine
    Machine --> Hart[hart State + TLB]
    Hart --> Insn[isa typed Instruction]
    Insn --> Exec[exec]
    Exec --> Bus[Bus reads/writes/fetch]
    Bus --> Memory[RAM / MMIO / external route]
    Memory --> Devices[fabric devices + DMA]
    Exec --> Events[typed Access / Commit / Trap events]
    Events --> Trace[EventTrace / RVFI / timing]
    Machine --> Checkpoint[checkpoint sections]
    Trace --> Timing[timing reports and profiles]
```

### 4.1 Run and inspect flows

1. `simir inspect <dtb>` parses a flattened device tree into a typed board/platform view
   and prints it. It does not start a hart. See [cli.rs](../../src/rust/simctl/frontend/cli.rs)
   and [fdt.rs](../../src/rust/machine/load/fdt.rs).
2. `simir run <elf>` loads PT_LOAD segments into machine memory at `BoardSpec` addresses,
   creates one hart, and steps until test-exit, stop marker, budget, or error.
3. `simir timing <elf>` runs the same machine while collecting typed events, then feeds the
   trace to the read-only timing model.
4. `simir boot linux` loads firmware/kernel/initrd/DTB, constructs the handoff state on the
   same machine runtime, and runs the kernel boot path.
5. `simctl ckpt inspect|verify|restore` validates the checkpoint container and restores
   architectural state transactionally; derived state such as TLB starts cold.

### 4.2 Device and platform flow

Source: [device.rs](../../src/rust/platform-ir/model/device.rs),
[platform.rs](../../src/rust/platform-ir/model/platform.rs),
[virt.rs](../../src/rust/devices/board/virt.rs),
[route.rs](../../src/rust/fabric/device/route.rs).

1. Board presets in [board.rs](../../src/rust/machine/platform/board.rs) declare RAM
   windows, `DeviceSpec` entries, IRQ wires, console/timebase policy, and profile defaults.
2. `device` dialect schemas describe abstract registers, rules, ports, and effects without
   physical addresses. `platform` dialect binds device nodes to windows, clocks, resets, and
   IRQ wires.
3. Verification runs before execution. `devir::lower_device` converts a verified device
   schema into compact numeric indices and pre-sorted rules used on the MMIO hot path.
4. Every device implements the `fabric::Device` contract. `machine::Memory` routes accesses
   first to RAM, then to board device windows, then to the external route policy, which fails
   closed unless a backend explicitly claims the window.

### 4.3 Observation and data-flow boundaries

| Producer | Canonical data | Consumer | Boundary rule |
|---|---|---|---|
| `isa` | Typed `Instruction`, decoded operands, `RawInsn` | `hart`, `ir` | No state or environment in `isa` |
| `hart` | Architectural `State`, traps, `StepOutcome` | `machine` | Only `Bus` crosses to memory/devices |
| `ir` | `Effects`, `Cfg`, `AccessEvent` / `CommitEvent` / `TrapEvent` | trace, timing, tests | Pure observation, never mutates execution |
| `fabric` | `Device` / window / DMA / route contracts | `devices`, `machine` | No concrete device semantics in fabric |
| `devir` | `LoweredDevice` compact tables | `devices`/`machine` | No schema traversal or string lookup on MMIO |
| `machine` | `Machine`, `SmpMachine`, checkpoints, identity | `simctl`, tests | Board and host policy stay above hart |
| `cosim-proto` | Typed dialect messages, codec/stream | adapter leaf, tests | No SDK types in schema, no host I/O in model |
| `timing` | `TimingReport` over `EventTrace` | `simir timing`, docs | Read-only, deterministic, integer model math |

## 5. Boot, SMP, checkpoint, and debug control flow

- **Boot:** loaders validate asset identities and build the board DTB; the machine creates
  harts and memory; firmware performs the `fw_dynamic` handoff; the same hart step runs the
  kernel. Boot policy is in [boot.rs](../../src/rust/machine/load/boot.rs) and
  [dtb.rs](../../src/rust/machine/load/dtb.rs).
- **SMP:** `SmpMachine` schedules harts cooperatively on one deterministic tick order. Guest
  harts are real hart states; SMT is a timing concern only, never extra guest harts.
- **Checkpoints:** a versioned container records identity, profile, state sections, and
  device sections. Derived state is excluded. Restore is transactional: validation completes
  before live machine state is replaced. See [checkpoint.rs](../../src/rust/machine/state/checkpoint.rs).
- **Debug:** the GDB RSP stub is a leaf frontend over machine snapshots, memory reads, and
  breakpoint polling. It does not add a second execution path. See
  [gdb.rs](../../src/rust/simctl/debugger/gdb.rs).

## 6. Invariants

- x0 always reads 0; no destination write on a trapping instruction (load/store/CSR checks).
- Illegal encoding/profile/CSR → trap cause 2 with tval = raw bits; access/misalign traps
  per the trap matrix ([core-system-runtime.md §3](core-system-runtime.md)); precise trap order.
- Board: outside-RAM fetch/data accesses trap; TestExit is an MMIO device; unallocated
  in-RAM reads are zero (QEMU parity); entry/PT_LOAD outside RAM rejected at load.
- Trap entry/delegation/return updates mstatus/priv per spec
  ([core-system-runtime.md §1, §3](core-system-runtime.md)); `mstatus.FS=0` makes FP
  illegal; FP writes set FS Dirty.
- Observation is optional and read-only: plain step/run and observed runs leave identical
  state; removing timing cannot change guest results, checkpoints, or test outputs.
- Checkpoints fail closed: versioning, artifact/boot-asset identity, derived state excluded,
  transactional restore (a failed restore leaves the machine untouched).
- No wall clock, randomness, env reads, or host paths in isa/ir/hart/timing/machine;
  deterministic results and deterministic timing for a fixed trace/config.
- Test-exit is platform policy: hart never inspects it; QEMU and simIR share one encoding.

## 7. Standing decisions

- **D1** Own typed decoder is the execution path; LLVM MC is a build/test cross-check.
- **D2** Typed instruction-level IR/CFG, not LLVM IR/MLIR/SSA; one semantics source.
- **D3** One Hart step; scheduler in machine runtime. Guest SMP = multiple harts plus a
  deterministic cooperative scheduler; SMT is timing-only, not guest harts.
- **D4** Timing is separate and read-only. Decoupled vector/ROB local timing model direction
  is recorded in ADR 0026 (timing-only, deterministic).
- **D5** Typed config; env tool bootstrap only; internal binary IR; text render only.
- **D6** Rust UTs = module/ISA/feature guards; unified Linux workload gate = real-Linux
  evidence; code docs plus KB.
- **D7** Board map is data: BoardSpec injected into machine; no magic PC windows or board
  addresses in hart/memory/exit (ADR 0003).
- **D8** Fail-closed serialization/versioning; artifact identity from source/build (ADR 0011).
- **D9** Crate names are domain nouns (isa, ir, hart, fabric, machine, timing, accel, hostsimd,
  cosim, simctl, ffi), no uniform sim prefix.
- **D10** Hart knows only Bus; machine owns board RAM/ELF/devices/run loop; the workload gate
  is tests-only; QEMU-virt is a preset, not a hardcoded layout.
- **D11** B/PMP in scope; functional hart has no OOO; decoupled vector/ROB local model is
  timing-only (ADR 0026).
- **D12** ARMv9/CCA/TEE/coherence are references; RISC-V-native H/AIA/PMP/IOPMP/CMO/Smmtt/
  CoVE/IOMMU; pre-embedded domain/ASID/VMID/DMA/mem-attr interfaces; no security claims.
- **D13** Fast Models/AMBA PV/TLM/LISA through cosim adapters; LISA is ADL, never core IR.
- **D14** All fast paths (direct-memory adapter behind tiers, host-SIMD integer kernels,
  fast fetch/memory/IO) are host acceleration
  ([cli-config-testing.md §7](cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence))
  and stay off until profiled, approved, and equivalent; JIT is evaluated and killed
  (ADR 0029); interpreter canonical.
- **D15** Timing-purpose IR/dialect stays separate from functional IR; byte-identical
  functional results with/without timing; optional MLIR/EQueue export.
- **D16** External dependency tiers and the dialect-first template apply to every new seam
  (ADR 0010; [extension-seams.md](extension-seams.md)).

## 8. Cross-cutting standards

- Errors: typed enums per crate; no anyhow in libraries; CLI maps to stable exit codes;
  guest faults are Traps; no panics on guest input.
- Unsafe: forbidden in isa/hart/fabric/ir/timing; FFI isolated in a leaf with invariants/tests.
- Determinism: no wall-clock/random/hash-order/thread-scheduling/locale in functional results.
- Observability: typed events, optional sinks; no prints in libraries; CLI owns output.
- Performance: secondary; measure against [performance/](../performance/README.md); no in-core
  fast paths.
- Docs/comments: contracts plus why; ISA notes cite spec sections; no delivery history,
  cycle codenames, or commit hashes in code comments. Writing rules live in
  [docs/DOCS.md](../DOCS.md).

## 9. Where to change what

| Change type | First file or boundary | Required companion updates |
|---|---|---|
| ISA extension or profile bit | [isa/metadata/profile.rs](../../src/rust/isa/metadata/profile.rs), decode/execute tables | [ISA.md](../ISA.md), feature map §12 |
| Device behavior or board preset | [fabric/lib.rs](../../src/rust/fabric/lib.rs), [devices](../../src/rust/devices/lib.rs), [board.rs](../../src/rust/machine/platform/board.rs) | [board-machine.md](board-machine.md), developer docs |
| IR effect, CFG, or event schema | [ir/lib.rs](../../src/rust/ir/lib.rs), [effects.rs](../../src/rust/ir/graph/effects.rs), [event.rs](../../src/rust/ir/schema/event.rs) | [ir-dialects.md](ir-dialects.md), consumer tests |
| Dialect schema or lowering | [dialect/lib.rs](../../src/rust/dialect/lib.rs), [platform-ir](../../src/rust/platform-ir/lib.rs), [devir](../../src/rust/devir/lib.rs) | [ir-dialects.md](ir-dialects.md), verify/render tests |
| Timing model parameter or report row | [timing/schema/config.rs](../../src/rust/timing/schema/config.rs), [pipeline.rs](../../src/rust/timing/model/pipeline.rs) | [isa-ir.md §7](isa-ir.md), [option-matrix.md](../performance/option-matrix.md), [baseline.md](../performance/baseline.md) |
| CLI command, option, or exit mapping | [cli.rs](../../src/rust/simctl/frontend/cli.rs), [main.rs](../../src/rust/simctl/app.rs) | `simir --help`, [cli-config-testing.md §1](cli-config-testing.md#1-frontend-and-configuration-architecture) |
| Checkpoint format or identity | [checkpoint.rs](../../src/rust/machine/state/checkpoint.rs), [identity.rs](../../src/rust/machine/state/identity.rs) | [core-system-runtime.md](core-system-runtime.md), compatibility tests |
| Uncovered capability or follow-up | Issue entry in [docs/ISSUES.md](../ISSUES.md) | After delivery: release docs and developer docs |

## 10. Failure boundaries and determinism

- Typed errors stay typed until the CLI boundary; libraries never panic on guest input.
- Guest faults become architectural traps, preserving precise state and the raw instruction
  encoding when required.
- Serialization and schema parsing fail closed: unknown versions, wrong dialect identity,
  missing sections, or mismatched identities reject before mutating state.
- Determinism is a cross-layer invariant: no wall clock, host randomness, locale, hash-map
  iteration order, or thread scheduling in functional results. Timing uses only typed trace
  data and configuration.
- `unsafe` is forbidden in contract crates (`isa`, `ir`, `hart`, `fabric`, `dialect`,
  `platform-ir`, `timing`); host-only code such as the vhost Linux leaf and
  [hostsimd/x86.rs](../../src/rust/hostsimd/x86.rs) keeps it behind a narrow module with
  explicit invariants.

## 11. Verification entry points

- [scripts/check.sh](../../scripts/check.sh) runs formatting, clippy with warnings denied,
  the docs gate and self-tests, performance tool tests, workspace tests, KB ingest/tests,
  and KB evaluation at 100 percent.
- Asked-for targeted commands, scripts, and environment variables are listed in
  [cli-config-testing.md §2](cli-config-testing.md#2-scripts-and-quality-gates). Evidence
  rules, the test inventory, and pinned workload rows live in
  [cli-config-testing.md §7](cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence);
  coverage and gap ranking live in [ISA.md §8](../ISA.md#8-workload-coverage-and-uncovered-items);
  measured data lives in [docs/performance/](../performance/README.md) and decisions in
  [docs/adr/](../adr/README.md).
- Writing and doc-gate rules live in [docs/DOCS.md](../DOCS.md).

## 12. Feature map

Implementation feature hierarchy and code homes. IDs follow `domain.feature` and
`domain.feature.subfeature`; design rationale and walkthroughs live in the dev documents,
contracts in [ISA.md](../ISA.md), and decisions in [adr/](../adr/README.md). Behavioral
limits and exclusions live in [ISA.md §6](../ISA.md#6-not-included-in-this-release-and-known-limitations).

### 1. ISA model — `isa`
- **`isa.syntax`** — typed instruction and operand model with decode, encode, and formatting. — code: [types.rs](../../src/rust/isa/syntax/types.rs), [fields.rs](../../src/rust/isa/syntax/fields.rs), [decode.rs](../../src/rust/isa/syntax/decode.rs), [encode.rs](../../src/rust/isa/syntax/encode.rs), [format.rs](../../src/rust/isa/syntax/format.rs). contracts: [ISA.md §2](../ISA.md#2-base-architecture), extensions in [ISA.md §3](../ISA.md#3-unprivileged-extensions) and [ISA.md §4](../ISA.md#4-privileged-extensions). architecture: [isa-ir.md](isa-ir.md).
- **`isa.rvc`** — 16-bit compressed decode and expansion into typed operations. — code: [rvc.rs](../../src/rust/isa/extensions/rvc.rs). contracts: [ISA.md §3 C](../ISA.md#c--compressed-instructions).
- **`isa.fp`** — floating-point instruction metadata and rounding-class decoding. — code: [fp.rs](../../src/rust/isa/extensions/fp.rs). contracts: [ISA.md §3 F and D](../ISA.md#f-and-d--floating-point).
- **`isa.vector`** — Zve64x integer and full V vector FP decode/encode/format, vector CSRs, and the pure scalar vector FP reference model. — code: [vector/mod.rs](../../src/rust/isa/extensions/vector/mod.rs), [vector/table.rs](../../src/rust/isa/extensions/vector/table.rs), [vector/format.rs](../../src/rust/isa/extensions/vector/format.rs), [vector_fp.rs](../../src/rust/isa/extensions/vector_fp.rs), [decode.rs](../../src/rust/isa/syntax/decode.rs), [encode.rs](../../src/rust/isa/syntax/encode.rs), [csr.rs](../../src/rust/isa/metadata/csr.rs). contracts: [ISA.md §3 Zve64x](../ISA.md#zve64x--integer-vector-subset), [ISA.md §3 V](../ISA.md#v--full-vector-floating-point), [ISA.md §5](../ISA.md#5-runtime-profiles); [ADR 0035](../adr/0035-vector-fp-full-v-softfloat-determinism.md).
- **`isa.csr`** — CSR address registry, names, and architectural metadata. — code: [csr.rs](../../src/rust/isa/metadata/csr.rs). contracts: [ISA.md §2.2](../ISA.md#22-csrs-and-privileged-execution).
- **`isa.profiles`** — extension bitmask, named profile composition, and profile queries. — code: [profile.rs](../../src/rust/isa/metadata/profile.rs). contracts: [ISA.md §5](../ISA.md#5-runtime-profiles) and [cli-config-testing.md §1](cli-config-testing.md#1-frontend-and-configuration-architecture).
- **`isa.crypto` / `execution.crypto`** — RV64 scalar cryptography (Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh) decode/encode/format, `crypto` profile, and hart execution leaf (AES-64 rounds/key schedule, SHA-2/SM3/SM4 transforms, bit-manip forms). — code: [crypto.rs](../../src/rust/hart/execution/crypto.rs), [profile.rs](../../src/rust/isa/metadata/profile.rs), [decode.rs](../../src/rust/isa/syntax/decode.rs), [encode.rs](../../src/rust/isa/syntax/encode.rs), [format.rs](../../src/rust/isa/syntax/format.rs). contracts: [ISA.md §3](../ISA.md#3-unprivileged-extensions), [ISA.md §5](../ISA.md#5-runtime-profiles); [ADR 0047](../adr/0047-scalar-crypto-zk-profile-and-workload.md).
- **`isa.unpriv` / `isa.sv`** — Zbc/Zicond/Zihintpause/Zihintntl/Zimop/Zacas and Svpbmt/Svinval/Svade/Svvptc decode/encode/format, `unpriv`/`sv` profiles, and u64 extension bits. — code: [profile.rs](../../src/rust/isa/metadata/profile.rs), [decode.rs](../../src/rust/isa/syntax/decode.rs), [encode.rs](../../src/rust/isa/syntax/encode.rs), [format.rs](../../src/rust/isa/syntax/format.rs). contracts: [ISA.md §3](../ISA.md#3-unprivileged-extensions), [ISA.md §4](../ISA.md#4-privileged-extensions), [ISA.md §5](../ISA.md#5-runtime-profiles); [ADR 0048](../adr/0048-unpriv-sv-breadth-and-u64-extension-bits.md).

### 2. Execution core — `execution`
- **`execution.hart`** — reset, fetch/execute loop, privilege transitions, interrupt entry, and retirement observation. — code: [hart.rs](../../src/rust/hart/execution/hart.rs), [exec.rs](../../src/rust/hart/execution/exec.rs), [observe.rs](../../src/rust/hart/execution/observe.rs), [trap.rs](../../src/rust/hart/arch/trap.rs). contracts: [ISA.md §2.2](../ISA.md#22-csrs-and-privileged-execution). architecture: [core-system-runtime.md](core-system-runtime.md).
  - `execution.hart.traps` — synchronous traps, delegation, `mret`/`sret`, `WFI` legality.
  - `execution.hart.interrupts` — pending interrupt selection, priority, vectored entry, per-hart IPIs and timers.
  - `execution.hart.observe` — optional read-only commit/trap observation.
- **`execution.csr`** — architectural CSR state, WARL masks, HS/VS bank swaps, FP status, and profile-gated CSR views (including `menvcfg`/`henvcfg` PBMTE and Svade ADUE). — code: [csr.rs](../../src/rust/hart/arch/csr.rs), [state.rs](../../src/rust/hart/arch/state.rs). contracts: [ISA.md §2.2](../ISA.md#22-csrs-and-privileged-execution) and extension CSR sections in [ISA.md §4](../ISA.md#4-privileged-extensions).
- **`execution.unpriv`** — Zbc/Zicond/hints/Zimop/Zacas execution: `clmulr`, zero-compare, pause/NTL, MOP.R/RR, and `amocas.w/d/q` atomics. — code: [exec.rs](../../src/rust/hart/execution/exec.rs), [effects.rs](../../src/rust/ir/graph/effects.rs), [profile.rs](../../src/rust/isa/metadata/profile.rs). contracts: [ISA.md §3](../ISA.md#3-unprivileged-extensions), [ISA.md §5](../ISA.md#5-runtime-profiles); [ADR 0048](../adr/0048-unpriv-sv-breadth-and-u64-extension-bits.md).
- **`isa.cmo` / `execution.cmo`** — Zicbom/Zicboz/Zicbop (`cbo.clean`/`cbo.flush`/`cbo.inval`/`cbo.zero`, `prefetch.i/r/w` hints) `cmo` profile, typed decode/encode/format/effects, envcfg legality across M/S/U/HS/VS/VU, and aligned 64-byte `cbo.zero` execution. — code: [profile.rs](../../src/rust/isa/metadata/profile.rs), [decode.rs](../../src/rust/isa/syntax/decode.rs), [encode.rs](../../src/rust/isa/syntax/encode.rs), [format.rs](../../src/rust/isa/syntax/format.rs), [exec.rs](../../src/rust/hart/execution/exec.rs), [effects.rs](../../src/rust/ir/graph/effects.rs). contracts: [ISA.md §3](../ISA.md#3-unprivileged-extensions), [ISA.md §5](../ISA.md#5-runtime-profiles); [ADR 0049](../adr/0049-cmo-zicbom-zicboz-zicbop-profile-and-consumer.md).
- **`execution.vector`** — Zve64x integer and full V vector FP state/execution, memory ops, FP flags/rounding, and precise traps under `mstatus.VS`/`mstatus.FS` gating. — code: [execution/vector.rs](../../src/rust/hart/execution/vector.rs), [execution/vector/vector_fp.rs](../../src/rust/hart/execution/vector/vector_fp.rs), [arch/state.rs](../../src/rust/hart/arch/state.rs), [arch/csr.rs](../../src/rust/hart/arch/csr.rs). contracts: [ISA.md §3 Zve64x](../ISA.md#zve64x--integer-vector-subset), [ISA.md §3 V](../ISA.md#v--full-vector-floating-point), [ISA.md §5](../ISA.md#5-runtime-profiles); [ADR 0025](../adr/0025-x-rvv-appended-cpu-vector-profile.md), [ADR 0035](../adr/0035-vector-fp-full-v-softfloat-determinism.md).
- **`execution.mmu`** — page-based address translation and protection. — code: [mmu.rs](../../src/rust/hart/memory/mmu.rs), [tlb.rs](../../src/rust/hart/memory/tlb.rs), [pmp.rs](../../src/rust/hart/memory/pmp.rs), [bus.rs](../../src/rust/hart/memory/bus.rs). contracts: [ISA.md §2.2](../ISA.md#22-csrs-and-privileged-execution), [ISA.md §4 Svadu](../ISA.md#svadu--hardware-ad-updates), [ISA.md §4 sv](../ISA.md#svpbmt-svinval-svade-and-svvptc--sv-profile).
  - `execution.mmu.modes` — Sv39, Sv48, Sv57 walks, A/D updates, `SUM`, `MXR`, `MPRV`, and Svadu gating.
  - `execution.mmu.sv` — Svpbmt PBMTE/leaf PBMT validation, Svade/Svvptc A/D rules, Svinval fences, and two-stage PBMTE gating (ADR 0048).
  - `execution.mmu.tlb` — per-hart tagged translation cache and invalidation.
  - `execution.mmu.pmp` — PMP matching and permission enforcement.
  - `execution.mmu.bus` — hart memory bus, atomic access checks, and device-window access.
- **`execution.extensions`** — extension hook interface between hart execution and optional accelerator/device domains. — code: [hooks.rs](../../src/rust/hart/ext/hooks.rs), [mod.rs](../../src/rust/hart/ext/mod.rs). architecture: [extension-seams.md](extension-seams.md).

### 3. Hypervisor — `hypervisor`
- **`hypervisor.h`** — HS/VS privilege, H CSR bank, `hgatp`/`vsatp`, HFENCE, virtual instruction traps, and `senvcfg`. — code: [csr.rs](../../src/rust/hart/arch/csr.rs), [state.rs](../../src/rust/hart/arch/state.rs), [hart.rs](../../src/rust/hart/execution/hart.rs). contracts: [ISA.md §4 H](../ISA.md#h--hypervisor-extension).
- **`hypervisor.two-stage`** — VS-stage and G-stage address translation, G-stage A/D, stage/VMID/space-tagged TLB entries, and HFENCE invalidation. — code: [mmu.rs](../../src/rust/hart/memory/mmu.rs), [tlb.rs](../../src/rust/hart/memory/tlb.rs). contracts: [ISA.md §4 H](../ISA.md#h--hypervisor-extension) and [ISA.md §4 Svadu](../ISA.md#svadu--hardware-ad-updates).
- **`hypervisor.aia-virtual`** — virtual interrupt injection, VGEIN, guest interrupt files, and H+AIA CSR views. — code: [csr.rs](../../src/rust/hart/arch/csr.rs), [imsic.rs](../../src/rust/devices/interrupt/imsic.rs). contracts: [ISA.md §4 H with AIA](../ISA.md#h-with-aia-virtual-interrupts). verification: [cli-config-testing.md §7](cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence).

### 4. Platform and devices — `platform`
- **`platform.fabric`** — address routing, RAM/sparse/shared backings, device backends, and reservation bookkeeping. — code: [fabric/memory/mod.rs](../../src/rust/fabric/memory/mod.rs), [fabric/memory/ram.rs](../../src/rust/fabric/memory/ram.rs), [fabric/memory/tcm.rs](../../src/rust/fabric/memory/tcm.rs), [fabric/device/mod.rs](../../src/rust/fabric/device/mod.rs), [fabric/device/route.rs](../../src/rust/fabric/device/route.rs), [fabric/device/backend.rs](../../src/rust/fabric/device/backend.rs). architecture: [core-system-runtime.md](core-system-runtime.md).
- **`platform.board`** — typed BoardSpecs, QEMU-virt address maps, DTB inputs, and board validation. — code: [devices/board/virt.rs](../../src/rust/devices/board/virt.rs), [machine/platform/board.rs](../../src/rust/machine/platform/board.rs). architecture: [board-machine.md](board-machine.md).
- **`platform.machine`** — machine construction, image loading, boot handoff, runtime scheduler, platform memory map, and host plan injection. — code: [build.rs](../../src/rust/machine/build.rs), [load/boot.rs](../../src/rust/machine/load/boot.rs), [load/elf.rs](../../src/rust/machine/load/elf.rs), [load/dtb.rs](../../src/rust/machine/load/dtb.rs), [load/fdt.rs](../../src/rust/machine/load/fdt.rs), [platform/memory.rs](../../src/rust/machine/platform/memory.rs), [platform/host.rs](../../src/rust/machine/platform/host.rs), [runtime/machine.rs](../../src/rust/machine/runtime/machine.rs), [runtime/exit.rs](../../src/rust/machine/runtime/exit.rs). architecture: [board-machine.md](board-machine.md), [core-system-runtime.md](core-system-runtime.md).
  - `platform.machine.boot` — ELF, FDT/DTB, boot payload loading, and startup handoff.
  - `platform.machine.runtime` — per-hart runtime loop, cooperative SMP scheduler, trap exit handling.
  - `platform.machine.host-plan` — typed host-device injection without changing canonical semantics.
  - `platform.machine.accelerator` — deterministic NPU device quantum, MMIO window, two-phase DMA pump, event drain and checkpoint hook on `virt-accel`.
- **`platform.interrupts`** — ACLINT MSWI/MTIMER and PLIC controllers. — code: [aclint.rs](../../src/rust/devices/interrupt/aclint.rs), [plic.rs](../../src/rust/devices/interrupt/plic.rs). architecture: [board-machine.md](board-machine.md).
- **`platform.aia`** — IMSIC and APLIC devices for the S-mode AIA profile. — code: [imsic.rs](../../src/rust/devices/interrupt/imsic.rs), [aplic.rs](../../src/rust/devices/interrupt/aplic.rs). contracts: [ISA.md §4 Smaia/Ssaia](../ISA.md#smaia-and-ssaia--advanced-interrupt-architecture).
- **`platform.serial`** — UART8250 with QEMU `serial-mm` multi-byte and lane access parity. — code: [uart8250.rs](../../src/rust/devices/serial/uart8250.rs). verification: [cli-config-testing.md §7](cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence).
- **`platform.timer`** — Goldfish RTC device. — code: [goldfish_rtc.rs](../../src/rust/devices/timer/goldfish_rtc.rs).
- **`platform.storage`** — virtio-mmio v2 transport and virtio-blk device with canonical and shared-memory backends. — code: [virtio_mmio.rs](../../src/rust/devices/storage/virtio_mmio.rs), [virtio_blk.rs](../../src/rust/devices/storage/virtio_blk.rs).
- **`platform.boot`** — fw_cfg boot device and Linux workload manifest (`boot --workload NAME [--manifest FILE] [--rootfs FILE]`, flat INI sections, CLI overrides). — code: [fw_cfg.rs](../../src/rust/devices/boot/fw_cfg.rs), [workloads.rs](../../src/rust/simctl/frontend/workloads.rs), [workloads.manifest](../../tests/linux/workloads.manifest), [build-base-kernel.sh](../../scripts/build-base-kernel.sh), [build-workload-rootfs.sh](../../scripts/build-workload-rootfs.sh), [build-distro-kernel.sh](../../scripts/build-distro-kernel.sh), [build-distro-rootfs.sh](../../scripts/build-distro-rootfs.sh), [setup-toolchain.sh](../../scripts/setup-toolchain.sh), [workload_matrix.py](../../tools/workloads/workload_matrix.py). [tests/linux/workloads/](../../tests/linux/workloads/). reference: [cli-config-testing.md §7](cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence).
- **`platform.direct-memory`** — explicit host-visible direct-memory adapter over contiguous shared RAM, enabled only behind the L2/L3 tier contract with canonical fallback for sparse RAM, device windows, invalid accesses and the default tier. — code: [direct.rs](../../src/rust/machine/platform/direct.rs), [memory.rs](../../src/rust/machine/platform/memory.rs), [ram.rs](../../src/rust/fabric/memory/ram.rs). decision: [ADR 0028](../adr/0028-direct-memory-adapter-tier-contract.md).
- **`platform.device-models`** — native device registry, typed device IR, platform IR, and construction-time lowering. — code: [devices/model/mod.rs](../../src/rust/devices/model/mod.rs), [devices/model/ir.rs](../../src/rust/devices/model/ir.rs), [devices/model/native.rs](../../src/rust/devices/model/native.rs), [devices/model/registry.rs](../../src/rust/devices/model/registry.rs), [devices/model/codec.rs](../../src/rust/devices/model/codec.rs), [platform-ir/model/platform.rs](../../src/rust/platform-ir/model/platform.rs), [platform-ir/model/device.rs](../../src/rust/platform-ir/model/device.rs), [platform-ir/model/txn.rs](../../src/rust/platform-ir/model/txn.rs), [devir/lib.rs](../../src/rust/devir/lib.rs), [dialect/lib.rs](../../src/rust/dialect/lib.rs). architecture: [extension-seams.md](extension-seams.md).

### 5. IR and observation — `ir`
- **`ir.events`** — typed commit, trap, interrupt, and device event schema, including the `DomainTag::accelerator` domain identity reused by DMA/commit events. — code: [event.rs](../../src/rust/ir/schema/event.rs), [timing/model/pipeline.rs](../../src/rust/timing/model/pipeline.rs), [simctl/trace.rs](../../src/rust/simctl/trace.rs). architecture: [isa-ir.md](isa-ir.md).
- **`ir.effects`** — control-flow graph, instruction effects, and memory-read/write effects. — code: [cfg.rs](../../src/rust/ir/graph/cfg.rs), [effects.rs](../../src/rust/ir/graph/effects.rs).
- **`ir.render`** — deterministic text rendering for events and traces. — code: [render.rs](../../src/rust/ir/text/render.rs).
- **`ir.trace-view`** — shared trace presentation contract leaf: dump filter masks/range/sampling, deterministic event-field render helpers reused by CLI dump and trace export, typed trace-record/selection/view/action/evidence/capability projections with canonical JSON, a read-only `RecordSink` adapter over the existing `ir::event::Event` stream, bounded page/cursor plus stable error-code/hint contracts for MCP responses, and the closed capability/action catalog with profile/action gates for MCP-first tools. — code: [trace-view/lib.rs](../../src/rust/trace-view/lib.rs), [filter.rs](../../src/rust/trace-view/filter.rs), [render.rs](../../src/rust/trace-view/render.rs), [schema.rs](../../src/rust/trace-view/schema.rs). reference: [ADR 0073](../adr/0073-agent-mcp-workbench-and-direct-manipulation-gui-boundary.md).
- **`knowledge.contract`** — typed knowledge audience/scope/citation/recipe MCP contracts with canonical JSON and shared page/error envelope; retrieval stays in [tools/kb](../../tools/kb/README.md) and never in core. — code: [knowledge-view/lib.rs](../../src/rust/knowledge-view/lib.rs). reference: [ADR 0075](../adr/0075-mcp-first-ui-interaction-and-knowledge-surface.md).
- **`tooling.mcp`** — offline stdio MCP server with profile-filtered capability catalog, bounded session/log/artifact/event/render/knowledge tools, typed error hints, revision-bound cursors, resources, and golden contract tests; live control returns unavailable. — code: [mcp.rs](../../src/rust/simctl/mcp.rs), [json.rs](../../src/rust/simctl/json.rs), [tools.rs](../../src/rust/simctl/mcp/tools.rs), [knowledge.rs](../../src/rust/simctl/mcp/knowledge.rs). reference: [ADR 0074](../adr/0074-mcp-interface-contract.md), [interfaces §4.6](interfaces.md#46-mcp-client-boundary).
- **`tooling.sonify`** — deterministic novelty trace-to-music score generator (diagnostic fidelity + artistic voicing) with MIDI SMF type 1, Faust DSP, Mojo source and JSON report. — code: [tools/sonify/sonify.py](../../tools/sonify/sonify.py). reference: [ADR 0077](../adr/0077-trace-sonification-toy.md).
- **`gui.workbench-controller`** — pure validated direct-manipulation interaction state machine (viewport, drag/box/filter selection, pins, bookmarks, optimistic breakpoints, workspace restore; raw evidence mandatory) with tests. — code: [workbench.rs](../../src/rust/trace-view/workbench.rs). reference: [interfaces §4.7](interfaces.md#47-mcp-first-interaction-and-knowledge-surface).
- **`tooling.av-transport`** — v0.7.1 audio/video trace backend (TOOL-11/ADR 0078): [tools/viz/viz_stream.py](../../tools/viz/viz_stream.py) scene/frame/transport projection and [tools/sonify/sonify.py](../../tools/sonify/sonify.py) stream alignment (unified clock, provenance/LOD/drop/degraded metadata, offline exports, HCI action validation); browser HCI/rendering is v0.7.2 TOOL-07. — reference: [ADR 0078](../adr/0078-hci-av-trace-backend-v071-frontend-v072.md).
- **`ir.dump`** — optional streaming IR/dialect/event dump log (`--dump FILE` on `run`, `timing`, and single-hart `boot`), filterable by layer (`ir`/`dialect`/`event`), category (`decode`/`effects`/`memory`/`csr`/`control`/`device`/`trap`/`commit`), inclusive step `seq` range (`--dump-from`/`--dump-to`), and stride sampling (`--dump-sample N`). The sink is attached only when requested, so disabled runs keep the plain fast path. — code: [dump.rs](../../src/rust/simctl/dump.rs), [cli.rs](../../src/rust/simctl/frontend/cli.rs), [main.rs](../../src/rust/simctl/app.rs), [trace_golden.rs](../../src/rust/simctl/tests/trace_golden.rs). reference: [cli-config-testing.md §1](cli-config-testing.md#1-frontend-and-configuration-architecture).

### 6. Timing model — `timing`
- **`timing.pipeline`** — deterministic five-stage in-order pipeline: forwarding, load-use hazards (including AMO old-value producers), branch resolution, and redirects. — code: [pipeline.rs](../../src/rust/timing/model/pipeline.rs). architecture: [isa-ir.md](isa-ir.md).
- **`timing.cache`** — L1I, L1D, L2, and L3 timing caches with configurable latency and line size. — code: [cache.rs](../../src/rust/timing/model/cache.rs). architecture: [isa-ir.md](isa-ir.md).
- **`timing.cache-dialect`** — typed `timing-cache-hierarchy` 1.0 resource schema with `admit()` into the timing cache model, typed rejection of unmodeled GEM5 classic-cache dimension values, deterministic render, and the pinned 1:1 `GEM5_CLASSIC_DIMENSIONS` mapping record (topology, geometry, latency split, MSHRs, prefetcher, replacement/write policy, read-only, memory latency/channels/bus); model extensions for those dimensions (`--l1-sequential`, `--l*-response-latency`, `--l*-prefetch`, `--prefetch-degree/--prefetch-distance`, `--replacement`, `--no-write-allocate`, `--writeback-clean`, `--l*-mshrs/--mshr-targets`, `--memory-channels/--memory-bus-bytes`) leave default rows byte-identical. — code: [cache.rs](../../src/rust/timing/model/cache.rs), [cache_dialect.rs](../../src/rust/timing/schema/cache_dialect.rs), [config.rs](../../src/rust/timing/schema/config.rs), [memory.rs](../../src/rust/timing/model/memory.rs). architecture: [isa-ir.md](isa-ir.md), [ADR 0044](../adr/0044-cache-hierarchy-dialect-and-gem5-classic-dimension-mapping.md), [performance/cache-timing.md](../performance/cache-timing.md).
- **`timing.dse-loop`** — offline DSE and admission layer: typed `CandidateIr` plus static named timing-profile presets (`--timing-profile`, accuracy-timing gated, default rows byte-identical), the DSE tool features/surrogate/search/admit/plugin with exact-rational replay identity, staged grid+active neighbors, parallel exact simIR replay archive/Pareto/mapping, measured-row-only admission, and env-located plugin clean SKIP, plus the pinned GEM5 `RiscvO3CPU` reference preset (`--cpu o3`) as a separate provenance identity. — code: [dse.py](../../tools/dse/dse.py), [candidate.rs](../../src/rust/timing/schema/candidate.rs), [gem5_harness.py](../../tools/gem5/gem5_harness.py), [gem5_pinned_o3.py](../../tools/gem5/gem5_pinned_o3.py). reference: [performance/dse-loop.md](../performance/dse-loop.md), [ADR 0045](../adr/0045-admitted-timing-profiles-and-offline-dse-loop.md).
- **`timing.vector-reference`** — RVV vector timing reference and exploratory stress layer: multi-access vector memory trace acceptance, deterministic RVV benchmark ELFs, pinned GEM5 `RiscvO3CPU` RVV 1.0 preset (VLEN=128, separate provenance), vector issue-queue/ROB occupancy comparison, GEM5-absent clean SKIP, and deterministic bare-metal fuzzy/stress timing suite with option-space invariants and pinned host-walk rows. — code: [vector_bench.py](../../tools/gem5/vector_bench.py), [vector_harness.py](../../tools/gem5/vector_harness.py), [gem5_pinned_rvv.py](../../tools/gem5/gem5_pinned_rvv.py), [fuzz_stress.py](../../tools/perf/fuzz_stress.py), [pipeline.rs](../../src/rust/timing/model/pipeline.rs). reference: [performance/vector-timing.md](../performance/vector-timing.md), [performance/fuzz-stress.md](../performance/fuzz-stress.md), [ADR 0046](../adr/0046-r2-scope-vector-timing-exploratory-tests-and-linux-gates.md).
- **`coverage.r2-linux-gates`** — initramfs-based real Linux gates (frozen rootfs untouched): `simd` (RVV Zve64x+V, scalar F/D, atomics, bitmanip), `smp` (2-hart shared-memory workload), `simt` (`virt-simt-1g` mailbox via `/dev/mem` with pagemap physical buffers and QEMU SIMD-only oracle), `crypto-zk` (`crypto` profile all 27 scalar-crypto instructions, QEMU 11.1.3 zk oracle), and `realdata` (pinned public-domain Project Gutenberg #11 text packed into the initramfs as `/data/corpus.txt`, QEMU 11.1.3 marker/checksum oracle); deterministic cpio builder, dump-coverage support, and pinned manifest rows. — code: [initrd.py](../../tools/workloads/initrd.py), [workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs), [simd.c](../../tests/linux/workloads/simd.c), [smp.c](../../tests/linux/workloads/smp.c), [simt.c](../../tests/linux/workloads/simt.c), [crypto-zk.c](../../tests/linux/workloads/crypto-zk.c), [realdata.c](../../tests/linux/workloads/realdata.c), [coverage.py](../../tools/workloads/coverage.py). reference: [cli-config-testing.md §3](cli-config-testing.md#3-workload-gate-architecture), [ADR 0046](../adr/0046-r2-scope-vector-timing-exploratory-tests-and-linux-gates.md), [ADR 0047](../adr/0047-scalar-crypto-zk-profile-and-workload.md).
- **`timing.memory-system`** — optional store-buffer/forwarding and single memory-port hazard model, fully-associative LRU TLB/page-walk cost, and analytic multi-hart shared-port contention over the shared memory layer (`simir timing --store-buffer/--store-forwarding/--memory-ports/--tlb/--multihart`); default fields stay `None` and leave existing rows byte-identical. — code: [memory.rs](../../src/rust/timing/model/memory.rs), [pipeline.rs](../../src/rust/timing/model/pipeline.rs), [config.rs](../../src/rust/timing/schema/config.rs), [report.rs](../../src/rust/timing/schema/report.rs). architecture: [isa-ir.md](isa-ir.md), [performance/memory-timing.md](../performance/memory-timing.md).
- **`timing.config-report`** — typed TimingConfig, TimingReport, and stable report rows. — code: [config.rs](../../src/rust/timing/schema/config.rs), [report.rs](../../src/rust/timing/schema/report.rs), [timing/lib.rs](../../src/rust/timing/lib.rs). measured data: [performance/baseline.md](../performance/baseline.md).
- **`timing.offline-calibration`** — offline-only calibration chain: the calibration tool builds deterministic JSONL rows keyed by trace/config hashes from pinned GEM5 reports, scores them with exact rational arithmetic and static provenance, and enforces replay identity; the op-graph tool projects optional Tier 3 IREE exports into the `timing-opgraph` dialect with clean SKIP; no runtime inference, linking, or default-gate dependency. — code: [calibration.py](../../tools/calib/calibration.py), [opgraph.py](../../tools/calib/opgraph.py), [opgraph.rs](../../src/rust/timing/schema/opgraph.rs). reference: [performance/offline-calibration.md](../performance/offline-calibration.md), [ADR 0043](../adr/0043-offline-o3-dse-surrogate-feedback-plugin.md).
- **`timing.queue-rob`** — optional decoupled command/uop queue and ROB local model (`simir timing --queue`, ADR 0026): bounded CQ/UQ/RS/ROB structures, in-order issue with per-class latency/throughput/uop expansion, optional X/F scoreboard, memory-latency hook, occupancy peaks and stall counters; attaches as `TimingReport::queue` without changing the 5-stage rows. — code: [queue.rs](../../src/rust/timing/model/queue.rs), [config.rs](../../src/rust/timing/schema/config.rs), [report.rs](../../src/rust/timing/schema/report.rs). architecture: [isa-ir.md](isa-ir.md).
- **`timing.performance-tiers`** — two-axis accuracy (`timing`/`events`/`state`) × speed (`reference`/`semantic`/`relaxed`; `native` unavailable) model with `--accuracy`, `--speed`, `--accel LEAF`, `--no-accel LEAF`, and `--accel-list` (long options only; ADR 0040). Each command binds a surface (timing, trace export/dump `events`, checkpoint/gdb `state`); impossible pairs fail closed and a leaf that raises speed lowers accuracy with a notice. `reference` keeps baked-in deterministic hot paths (PMP predecode, platform/IRQ/clock de-scan, TLB/memory fast paths, `x86-64-v3` codegen, BootMachine UART length scan gate, single-allocation checkpoint serialization with unrolled SHA-256; ADR 0034). `semantic` enables verified leaves: RAM page cache, IRQ cache, IR/dialect effects fusion (ADR 0031), direct shared-RAM scalar/bulk access plus read-only page views (ADR 0028, ADR 0032), and runtime-probed host-SIMD integer kernels (ADR 0038). `relaxed` adds WFI/idle fast-forward and independent-machine host batch (`machine::run_parallel`, ADR 0033), keeps single-SMP cooperative, rejects timing/trace surfaces, and keeps state-bound checkpoint and debug gdb after the cadence-independence audit (ADR 0027, ADR 0040). The registry holds nine leaves. — code: [cli.rs](../../src/rust/simctl/frontend/cli.rs), [main.rs](../../src/rust/simctl/app.rs), [pmp.rs](../../src/rust/hart/memory/pmp.rs), [memory.rs](../../src/rust/machine/platform/memory.rs), [accel.rs](../../src/rust/machine/platform/accel.rs), [direct.rs](../../src/rust/machine/platform/direct.rs), [fusion.rs](../../src/rust/ir/fusion.rs), [fast.rs](../../src/rust/machine/runtime/fast.rs), [parallel.rs](../../src/rust/machine/runtime/parallel.rs), [tlb.rs](../../src/rust/hart/memory/tlb.rs), [config.toml](../../src/rust/.cargo/config.toml). reference: [cli-config-testing.md §1](cli-config-testing.md#1-frontend-and-configuration-architecture), [ADR 0040](../adr/0040-two-axis-accuracy-speed-acceleration-model.md), [performance/option-matrix.md](../performance/option-matrix.md), [performance/baseline.md](../performance/baseline.md).

### 7. Tooling — `tooling`
- **`tooling.cli`** — typed command parser, exit codes, global flags, dispatch, and library facade (`simctl::app::run_args`) over a thin binary entrypoint. — code: [lib.rs](../../src/rust/simctl/lib.rs), [app.rs](../../src/rust/simctl/app.rs), [main.rs](../../src/rust/simctl/app.rs), [cli.rs](../../src/rust/simctl/frontend/cli.rs). reference: [cli-config-testing.md §1](cli-config-testing.md#1-frontend-and-configuration-architecture). Architecture: [cli-config-testing.md](cli-config-testing.md).
- **`tooling.config-doctor`** — flat `key=value` config, resolution precedence, and `doctor`. — code: [cli.rs](../../src/rust/simctl/frontend/cli.rs), [config_doctor.rs](../../src/rust/simctl/tests/config_doctor.rs). reference: [cli-config-testing.md §1](cli-config-testing.md#1-frontend-and-configuration-architecture).
- **`tooling.trace`** — RVFI-style retire trace, readable event export, digest, and first-difference comparison. — code: [trace.rs](../../src/rust/simctl/trace.rs), [trace_golden.rs](../../src/rust/simctl/tests/trace_golden.rs). reference: [cli-config-testing.md §1](cli-config-testing.md#1-frontend-and-configuration-architecture).
- **`tooling.checkpoint`** — versioned checkpoint container, identity binding, split/resume CLI, and tamper checks; the `rvv` and `rvv-fp` profiles append their vector section (`1786` B state). — code: [checkpoint.rs](../../src/rust/machine/state/checkpoint.rs), [identity.rs](../../src/rust/machine/state/identity.rs), [checkpoint_cli.rs](../../src/rust/simctl/tests/checkpoint_cli.rs). reference: [cli-config-testing.md §1](cli-config-testing.md#1-frontend-and-configuration-architecture) and [core-system-runtime.md](core-system-runtime.md).
- **`tooling.gdb`** — GDB RSP server, packet codec, ELF symbol loader, and target description. — code: [gdb.rs](../../src/rust/simctl/debugger/gdb.rs), [rsp.rs](../../src/rust/simctl/debugger/rsp.rs), [elfsym.rs](../../src/rust/simctl/debugger/elfsym.rs). architecture: [core-system-runtime.md](core-system-runtime.md).
- **`tooling.workload-gate`** — unified Linux workload gate: freestanding static workloads, manifest-driven boot, pinned steps/traps/checksums, and frozen QEMU 11.1.3 marker comparison. One-click same-host toolchain/asset setup, sampled dump evidence collection and coverage analysis are wired by the scripts below. — code: [workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs), [cov12_distro_linux.rs](../../src/rust/simctl/tests/cov12_distro_linux.rs), [workloads.manifest](../../tests/linux/workloads.manifest), [setup-toolchain.sh](../../scripts/setup-toolchain.sh), [build-workload-rootfs.sh](../../scripts/build-workload-rootfs.sh), [build-distro-kernel.sh](../../scripts/build-distro-kernel.sh), [build-distro-rootfs.sh](../../scripts/build-distro-rootfs.sh), [fetch-distro-rootfs.sh](../../scripts/fetch-distro-rootfs.sh), [distro_probe.c](../../tests/linux/workloads/distro_probe.c), [collect-dump-evidence.sh](../../scripts/collect-dump-evidence.sh), [coverage.py](../../tools/workloads/coverage.py). evidence: [cli-config-testing.md §7](cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence), [ISA.md §8](../ISA.md#8-workload-coverage-and-uncovered-items).
- **`tooling.kb`** — source and document index, query, and evaluation gate. — code: [kb.py](../../tools/kb/kb.py), [scripts/kb.sh](../../scripts/kb.sh). architecture: [cli-config-testing.md](cli-config-testing.md).
- **`tooling.perf-baseline`** — performance capture, host-noise bounding, report generation, one-click re-baseline, drift gate, Linux workload baseline/option-matrix/gap tools, and mandatory per-run coverage sync. — code: [perf.py](../../tools/perf/perf.py), [check-perf.sh](../../scripts/check-perf.sh), [rebaseline-perf.sh](../../scripts/rebaseline-perf.sh), [test_perf.py](../../tools/perf/test_perf.py), [generate-baseline.sh](../../docs/performance/generate-baseline.sh), [option_matrix.py](../../tools/perf/option_matrix.py), [boot_baselines.py](../../tools/perf/boot_baselines.py), [boot_gap_tests.py](../../tools/perf/boot_gap_tests.py), [affinity_probe.py](../../tools/perf/affinity_probe.py). reference: [performance/README.md](../performance/README.md), [performance/baseline.md](../performance/baseline.md), [performance/option-matrix.md](../performance/option-matrix.md), [performance/boot-baselines.md](../performance/boot-baselines.md), [performance/selection-guide.md](../performance/selection-guide.md).
- **`tooling.gem5-harness`** — env-located pinned GEM5 reference harness (ADR 0026): event-trace -> SE replay ELF adapter, pinned gem5 v26.0.0.0 configuration (`RiscvTimingSimpleCPU`, classic caches), IPC/stall/cache delta report with provenance and offline calibration feedback, hermetic fake-GEM5 tests, and a clean SKIP when no GEM5 binary is available. — code: [trace_adapter.py](../../tools/gem5/trace_adapter.py), [gem5_pinned.py](../../tools/gem5/gem5_pinned.py), [gem5_harness.py](../../tools/gem5/gem5_harness.py), [test_gem5_harness.py](../../tools/gem5/test_gem5_harness.py), [check-gem5.sh](../../scripts/check-gem5.sh), [env.sh](../../scripts/env.sh). reference: [performance/README.md](../performance/README.md).
- **`tooling.ffi-abi`** — versioned C embedding surface over opaque machine/checkpoint handles with panic/null containment, C header, conformance tests and an external caller fixture. — code: [ffi/lib.rs](../../src/rust/ffi/lib.rs), [ffi/abi.rs](../../src/rust/ffi/abi.rs), [simir_ffi.h](../../src/rust/ffi/include/simir_ffi.h), [fixture.c](../../src/rust/ffi/tests/fixture.c), [check-ffi.sh](../../scripts/check-ffi.sh). decision: [ADR 0030](../adr/0030-stable-c-abi-embedding-leaf.md).

### 8. Extension seams — `extensions`
- **`extensions.cosim`** — cosim-proto wire codec, TLM/AMBA projection models, runtime loopback session, and QEMU chardev probe. — code: [cosim-proto/lib.rs](../../src/rust/cosim-proto/lib.rs), [model/tlm.rs](../../src/rust/cosim-proto/model/tlm.rs), [model/amba.rs](../../src/rust/cosim-proto/model/amba.rs), [wire/codec.rs](../../src/rust/cosim-proto/wire/codec.rs), [runtime/loopback.rs](../../src/rust/cosim-proto/runtime/loopback.rs). architecture: [extension-seams.md](extension-seams.md).
- **`extensions.host-accelerator`** — vhost-user-blk mechanism leaf with shared-memory backing and typed host plan injection. — code: [vhost/lib.rs](../../src/rust/vhost/lib.rs), [vhost/host/master.rs](../../src/rust/vhost/host/master.rs), [vhost/wire/proto.rs](../../src/rust/vhost/wire/proto.rs), [machine/platform/host.rs](../../src/rust/machine/platform/host.rs). architecture: [extension-seams.md](extension-seams.md).
- **`extensions.jit-spike`** — evaluated outside core with a typed trace-to-native contract and random/pinned differential; adoption killed, canonical interpreter remains sole execution path. Decision: [ADR 0029](../adr/0029-jit-leaf-evaluation-killed.md).

### 9. Accelerator and SIMT domains — `accel`, `simt`
- **`accel.contract`** — typed command queue, dispatch/executable descriptor, timeline and fence counters, TCM/DMA ownership rules, 8-lane integer ALU, and the deterministic `npu_mac8` workload/golden checksum. — code: [accel/lib.rs](../../src/rust/accel/lib.rs). decision: [ADR 0036](../adr/0036-deterministic-npu-accelerator-domain.md).
- **`accel.device`** — `NpuDevice` mailbox/MMIO registers, ITCM/DTCM, two-phase DMA, versioned state codec, deterministic events and fail-closed fault/reset rules. — code: [accel/lib.rs](../../src/rust/accel/lib.rs), [machine/platform/memory.rs](../../src/rust/machine/platform/memory.rs), [machine/runtime/machine.rs](../../src/rust/machine/runtime/machine.rs), [machine/state/checkpoint.rs](../../src/rust/machine/state/checkpoint.rs). board/cli: `BoardSpec::virt_accel()`, `--board virt-accel`, config `board = virt-accel`.
- **`accel.matrix`** — additive matrix tile submodule (ACC-02): 16 `mt` tile registers, `ElemType::{I8,Bf16,Fp32}` up to 32x32, integer soft-float RNE GEMM accumulate/transpose, 2D DTCM streaming, matrix registers `0x48..0x64` and command kinds 5–8, device-attributed TCM events and `ACCEL_STATE_VERSION=2` checkpoint payload. — code: [accel/matrix.rs](../../src/rust/accel/matrix.rs), [accel/lib.rs](../../src/rust/accel/lib.rs), [machine/tests/accel.rs](../../src/rust/machine/tests/accel.rs). decision: [ADR 0037](../adr/0037-matrix-tile-accelerator-domain.md).
- **`accel.hostsimd`** — ACC-03 L2 host-SIMD integer leaf: runtime SSE2/AVX2 probe with scalar fallback; bit-exact `vec_u32` add/mul/madd and INT8 GEMM kernels used by accel `VecMac`/INT8 `MatMul` and unmasked SEW=32 LMUL=1 RVV `vadd/vmul/vmacc`. — code: [hostsimd/lib.rs](../../src/rust/hostsimd/lib.rs), [hostsimd/x86.rs](../../src/rust/hostsimd/x86.rs), [accel/matrix.rs](../../src/rust/accel/matrix.rs), [hart/execution/vector.rs](../../src/rust/hart/execution/vector.rs). decision: [ADR 0038](../adr/0038-host-simd-vector-matrix-kernels.md).
- **`accel.golden`** — golden-model and Rust test evidence for the mailbox workload, shared-trace replay, checkpoint split/resume and cross-board/profile rejection. — code: [accel/lib.rs](../../src/rust/accel/lib.rs), [machine/tests/accel.rs](../../src/rust/machine/tests/accel.rs). verification: [cli-config-testing.md §7](cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence).
- **`simt.contract`** — deterministic GPU SIMT vertical slice (ACC-04): one 8-lane lockstep warp interpreter over a bounded lane op set and fixed `vec_mac`/`dot_reduce` kernels, bounded mailbox queue/timeline/fence, device-local `fabric::Tcm` with explicit DMA ownership, two-phase DMA over shared board RAM, and `simt_warp8` golden checksum. — code: [simt/lib.rs](../../src/rust/simt/lib.rs), [machine/platform/memory.rs](../../src/rust/machine/platform/memory.rs), [machine/state/checkpoint.rs](../../src/rust/machine/state/checkpoint.rs). board/cli: `BoardSpec::virt_simt()`, `--board virt-simt`, config `board = virt-simt`. decision: [ADR 0039](../adr/0039-gpu-simt-domain.md).
- **`simt.device`** — `SimtDevice` mailbox/MMIO registers, shared-memory TCM, two-phase DMA, `SIMT_STATE_VERSION=1` versioned state codec, `DomainTag::accelerator(1)` events and fail-closed fault/reset rules. — code: [simt/lib.rs](../../src/rust/simt/lib.rs), [machine/platform/memory.rs](../../src/rust/machine/platform/memory.rs), [machine/tests/simt.rs](../../src/rust/machine/tests/simt.rs).
- **`simt.golden`** — golden-model and Rust test evidence for the SIMT mailbox workload, shared-trace replay, checkpoint split/resume and cross-board/profile rejection. — code: [simt/lib.rs](../../src/rust/simt/lib.rs), [machine/tests/simt.rs](../../src/rust/machine/tests/simt.rs). verification: [cli-config-testing.md §7](cli-config-testing.md#7-evidence-rules-test-inventory-and-coverage-evidence).
- **`simt.perf`** — direct-device baseline rows (`simt_kpis`: `simt_vec_mac`, `simt_dot_reduce`) with golden checksums; rows are recorded in [performance/baseline.md](../performance/baseline.md).

### 10. Workload ISA/feature coverage — `coverage`
- **`coverage.workload-evidence`** — sampled `boot --dump` evidence logs for the manifest Linux workloads plus static ELF disassembly; coverage is real (sampled execution or runtime marker/counter) versus formal (ELF/profile only). — tools: [collect-dump-evidence.sh](../../scripts/collect-dump-evidence.sh), [coverage.py](../../tools/workloads/coverage.py), [dump.rs](../../src/rust/simctl/dump.rs). report: [ISA.md §8](../ISA.md#8-workload-coverage-and-uncovered-items). current result: 131 real, 91 formal, 116 none over 13 workloads × 26 features; real covers RV64I/M/A/C/Zbb/Zicsr, Zba, M/S/U, MMU, devices, KVM/H/AIA/Zicntr/Sstc, F/D on `simd`/`llm-ops`, `Zve64x`/`V` on `simd`/`simt`, crypto on `crypto-zk`, real-data on `realdata`, and accelerator/SIMT on `simt`; Zbs/Zifencei/PMP stay formal only. Uncovered ISA breadth: [ISA.md §8](../ISA.md#8-workload-coverage-and-uncovered-items) and [ISSUES.md](../ISSUES.md).
- **`coverage.gap-tests`** — supplementary boot gap tests (SMP/profile/checkpoint/dump); tool [boot_gap_tests.py](../../tools/perf/boot_gap_tests.py); results in [performance/boot-baselines.md](../performance/boot-baselines.md#supplementary-linux-boot-gap-tests).
