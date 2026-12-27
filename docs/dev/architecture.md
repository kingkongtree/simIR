---
kind: architecture
audience: contributor maintainer
updated: 2026-12-26
---
# Code organization, control flow, and data flow

This guide is the fast mental model for third-party contributors. It shows where each
responsibility lives, how a command reaches the hart, and how data moves between layers.
Implementation details and invariants live in [docs/architecture/README.md](../architecture/README.md),
[core-system-runtime.md](../architecture/core-system-runtime.md), and
[board-machine.md](../architecture/board-machine.md).

## 1. Workspace layers

Every crate has one architectural responsibility. Dependencies point downward only; cycles
and back-edges are defects. Crate roots are linked from the table.

| Layer | Crate | Owns | Must not own |
|---|---|---|---|
| ISA contract | [isa](../../src/rust/isa/lib.rs) | Typed instruction model, decode/encode/format, profile bits, CSR metadata, Zve64x vector types | State, memory, files, environment |
| Instruction IR | [ir](../../src/rust/ir/lib.rs) | Typed instruction-level graph/CFG, effect summaries, observation events | Execution, host time, random state |
| Dialect spine | [dialect](../../src/rust/dialect/lib.rs) | Dialect identity, schema version, verification errors, deterministic rendering | Concrete schemas, execution |
| Platform/device schemas | [platform-ir](../../src/rust/platform-ir/lib.rs) | `device`, `platform`, `passthrough` dialect models and verification | Physical addresses in `DeviceIr`, execution, SDK handles |
| Schema lowering | [devir](../../src/rust/devir/lib.rs) | Construction-time lowering of `DeviceIr` to compact executable device data | Runtime schema traversal, topology |
| Device/memory contracts | [fabric](../../src/rust/fabric/lib.rs) | `Device` contract, windows, DMA request, memory stores, typed backend routes | Concrete device behavior, ISA semantics |
| Native devices | [devices](../../src/rust/devices/lib.rs) | ACLINT, PLIC, IMSIC/APLIC, UART8250, RTC, virtio, test-exit, registry | Board topology, ELF, CLI, host transports |
| Hart execution | [hart](../../src/rust/hart/lib.rs) | Architectural `State`, CSR/trap/privilege/MMU/PMP logic, vector execution, one step, `Bus` contract | RAM allocation, ELF, files, timing, test-exit policy |
| Machine runtime | [machine](../../src/rust/machine/lib.rs) | `BoardSpec`, loaders, memory wiring, boot, SMP scheduler, checkpoints, identity | Instruction decoding, device register semantics, CLI parsing |
| Timing model | [timing](../../src/rust/timing/lib.rs) | Typed timing config/report and deterministic trace-driven pipeline/cache simulation | Mutating functional state, reading host clocks in model math |
| Co-sim protocol | [cosim-proto](../../src/rust/cosim-proto/lib.rs) | TLM/AMBA message dialect, wire codec/stream, loopback and env-gated probe | Host I/O in schema, simulator SDK types |
| vhost leaf | [vhost](../../src/rust/vhost/lib.rs) | vhost-user-blk master subset with isolated Linux host I/O | Unsafe outside its host leaf, canonical semantics |
| Host SIMD leaf | [hostsimd](../../src/rust/hostsimd/lib.rs) | Runtime-probed SSE2/AVX2 integer vector/matrix kernels with scalar fallback | Core dependency, FP kernels, unprobed dispatch |
| Accelerator/SIMT leaves | [accel](../../src/rust/accel/lib.rs), [simt](../../src/rust/simt/lib.rs) | Deterministic NPU mailbox/TCM/matrix and GPU warp/shared-memory device models with typed state codecs | Core dependency, CPU ISA extension, host threads |
| Test harness | [testkit](../../src/rust/simctl/tests/workloads_linux.rs) | Guest discovery/build, QEMU/simir runners, frozen oracle strings | Production runtime hooks |
| CLI frontend | [simctl](../../src/rust/simctl/main.rs) | Typed CLI/config, command dispatch, traces, GDB stub, exit codes | ISA/device implementation details |

Source: workspace manifests in [src/rust/Cargo.toml](../../src/rust/Cargo.toml) and crate
roots listed above.
```mermaid
flowchart TD
    simctl[simctl] --> machine[machine]
    simctl --> hart[hart]
    simctl --> timing[timing]
    simctl --> testkit[testkit]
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
    testkit --> isa
```

The diagram is intentionally acyclic. If a change needs a new back-edge, move the contract
to the lower layer or add a typed adapter leaf. The dependency-tier policy for optional
seams is in [extension-seams.md](../architecture/extension-seams.md) and
[future-tracks.md §9](../architecture/future-tracks.md#9-dependency-tiers-and-dialect-first-extension-policy).

## 2. Command control flow

`simctl` parses one typed command and global/config options, then dispatches to a command
handler. Handlers build a `Machine` (or inspect a DTB/checkpoint) and map typed errors to
stable exit codes. The CLI never decodes instructions or implements device behavior.

Source: [cli.rs](../../src/rust/simctl/frontend/cli.rs),
[main.rs](../../src/rust/simctl/main.rs),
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
  budget, or typed error. Errors map to the exit-code table in [CLI.md](../CLI.md).
- Guest faults are traps handled by the hart; they are not host panics or CLI errors.

## 3. Data flow through the system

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

### 3.1 Run and inspect flows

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

### 3.2 Device and platform flow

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

### 3.3 Observation and data-flow boundaries

| Producer | Canonical data | Consumer | Boundary rule |
|---|---|---|---|
| `isa` | Typed `Instruction`, decoded operands, `RawInsn` | `hart`, `ir` | No state or environment in `isa` |
| `hart` | Architectural `State`, traps, `StepOutcome` | `machine` | Only `Bus` crosses to memory/devices |
| `ir` | `Effects`, `Cfg`, `AccessEvent` / `CommitEvent` / `TrapEvent` | trace, timing, tests | Pure observation, never mutates execution |
| `fabric` | `Device` / window / DMA / route contracts | `devices`, `machine` | No concrete device semantics in fabric |
| `devir` | `LoweredDevice` compact tables | `devices`/`machine` | No schema traversal or string lookup on MMIO |
| `machine` | `Machine`, `SmpMachine`, checkpoints, identity | `simctl`, `testkit` | Board and host policy stay above hart |
| `cosim-proto` | Typed dialect messages, codec/stream | adapter leaf, tests | No SDK types in schema, no host I/O in model |
| `timing` | `TimingReport` over `EventTrace` | `simir timing`, docs | Read-only, deterministic, integer model math |

## 4. Boot, SMP, checkpoint, and debug control flow

- **Boot:** loaders validate asset identities and build the board DTB; the machine creates
  harts and memory; firmware performs the `fw_dynamic` handoff; the same hart step runs the
  kernel. Boot policy is in [boot.rs](../../src/rust/machine/load/boot.rs) and
  [dtb.rs](../../src/rust/machine/load/dtb.rs).
- **SMP:** `SmpMachine` schedules harts cooperatively on one deterministic tick order. Guest
  harts are real hart states; SMT is a future timing concern, never extra guest harts.
- **Checkpoints:** a versioned container records identity, profile, state sections, and
  device sections. Derived state is excluded. Restore is transactional: validation completes
  before live machine state is replaced. See [checkpoint.rs](../../src/rust/machine/state/checkpoint.rs).
- **Debug:** the GDB RSP stub is a leaf frontend over machine snapshots, memory reads, and
  breakpoint polling. It does not add a second execution path. See
  [gdb.rs](../../src/rust/simctl/debugger/gdb.rs).

## 5. Where to change what

| Change type | First file or boundary | Required companion updates |
|---|---|---|
| ISA extension or profile bit | [isa/metadata/profile.rs](../../src/rust/isa/metadata/profile.rs), decode/execute tables | [ISA.md](../ISA.md), [FEATURES.md](../FEATURES.md), [VERIFICATION.md](../VERIFICATION.md) |
| Device behavior or board preset | [fabric/lib.rs](../../src/rust/fabric/lib.rs), [devices](../../src/rust/devices/lib.rs), [board.rs](../../src/rust/machine/platform/board.rs) | [board-machine.md](../architecture/board-machine.md), developer docs |
| IR effect, CFG, or event schema | [ir/lib.rs](../../src/rust/ir/lib.rs), [effects.rs](../../src/rust/ir/graph/effects.rs), [event.rs](../../src/rust/ir/schema/event.rs) | [ir-dialects.md](ir-dialects.md), consumer tests |
| Dialect schema or lowering | [dialect/lib.rs](../../src/rust/dialect/lib.rs), [platform-ir](../../src/rust/platform-ir/lib.rs), [devir](../../src/rust/devir/lib.rs) | [ir-dialects.md](ir-dialects.md), verify/render tests |
| Timing model parameter or report row | [timing/schema/config.rs](../../src/rust/timing/schema/config.rs), [pipeline.rs](../../src/rust/timing/model/pipeline.rs) | [option-matrix.md](../performance/option-matrix.md), [r2-baseline.md](../performance/r2-baseline.md) |
| CLI command, option, or exit mapping | [cli.rs](../../src/rust/simctl/frontend/cli.rs), [main.rs](../../src/rust/simctl/main.rs) | [CLI.md](../CLI.md), [cli-config-testing.md](../architecture/cli-config-testing.md) |
| Checkpoint format or identity | [checkpoint.rs](../../src/rust/machine/state/checkpoint.rs), [identity.rs](../../src/rust/machine/state/identity.rs) | [core-system-runtime.md](../architecture/core-system-runtime.md), compatibility tests |
| Future capability boundary | Capability entry in [TODO.md](../../TODO.md) | Only after delivery: release docs and developer docs |

## 6. Failure boundaries and determinism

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
