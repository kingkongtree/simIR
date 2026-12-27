# Core interface specifications

This page defines the contracts between workspace crates and extension seams. It is the
reference for adding an ISA feature, device, board binding, observer, timing consumer, or
adapter without breaking dependency direction or determinism. Data layouts are in
[data-structures.md](data-structures.md); IR and dialect internals are in
[ir-dialects.md](ir-dialects.md).

## 1. Interface rules

1. **Typed at the boundary.** Every crate boundary exchanges typed structs, enums, traits,
   or references. Strings, files, and environment lookups stay at `simctl`, loaders, or
   host adapter leaves.
2. **Fail closed.** Invalid input, unsupported version, unknown dialect, unmapped access, or
   unavailable optional tool returns a typed error; it never silently falls back to a
   different semantic path.
3. **Observation is read-only.** Observers receive typed events or snapshots; they cannot
   mutate hart, machine, device, or checkpoint state.
4. **One execution path.** Features extend `Hart::step` through typed `Instruction` and the
   `Bus` contract. No parallel shortcut engine bypasses traps, profile gating, or checkpoint
   state.
5. **Deterministic and host-neutral by default.** Contract crates have no wall clock,
   randomness, thread scheduling, or OS handles. Optional host leaves are isolated and
   explicitly selected.
6. **No unsafe in contract crates.** `unsafe` is confined to a host leaf with documented
   invariants and tests.

## 2. Crate dependency contracts

Source: [Cargo.toml](../../src/rust/Cargo.toml) and crate entry points in
[architecture.md §2](architecture.md#2-workspace-layers).

| Producer | Contract exposed | Allowed consumers | Forbidden knowledge |
|---|---|---|---|
| `isa` | Typed `Instruction`, `RawInsn`, `Profile`, CSR metadata, decode/encode APIs | `ir`, `hart`, `timing`, `simctl`, `testkit` | Hart state, memory, files, environment |
| `ir` | `IrInst`, `Cfg`, `Effects`, typed `Event`, `EventSink`, `EventTrace` | `hart`, `timing`, `simctl`, `machine` | Execution, host time, mutable state |
| `dialect` | `DialectId`, `Version`, `Stage`, `Verify`, `Render`, envelope checks | `platform-ir`, `cosim-proto`, adapters | Concrete schema definitions |
| `platform-ir` | Verified `DeviceIr`, `PlatformIr`, `DeviceTxn`, `PassthroughContract` | `devir`, `devices`, `machine`, adapters | Physical addresses in `DeviceIr`, execution |
| `fabric` | `Device`, `Window`, `DmaRequest`, `FabricError`, `RamStore`, route contracts | `devices`, `devir`, `machine`, `vhost` | ISA semantics, ELF, CLI, host I/O |
| `hart` | `Hart`, `State`, `Bus` trait, trap/MMU/PMP behavior, step API | `machine`, `simctl` tests | Files, board addresses, test-exit policy, timing |
| `machine` | `BoardSpec`, `Machine`, `SmpMachine`, loaders, boot, checkpoint | `simctl`, tests | ISA decode rules, device register implementation, CLI parsing |
| `timing` | `TimingConfig`, `simulate`/model entry, `TimingReport` | `simctl`, tests | Mutating execution, host clock in math |
| `testkit` | Guest discovery/build/run helpers, frozen oracle strings | Tests only | Production runtime hooks |
| `simctl` | Typed CLI/config, dispatch, exit codes, trace/debug frontend | Users | Simulator or device internals |

## 3. Core traits and call contracts

### 3.1 Hart `Bus` contract

Source: [bus.rs](../../src/rust/hart/memory/bus.rs).

The hart sees memory and devices only through `Bus`:

| Method | Contract |
|---|---|
| `fetch_half(pc)` | Fetch one 16-bit instruction parcel. Reject device fetches and misaligned parcels with typed `BusError`. Takes `&mut self` so the L2 semantic tier can use its derived page cache; `default` keeps the scalar path. |
| `read/write(addr, width, value)` | Little-endian 1/2/4/8-byte access. Unaligned ordinary accesses are byte-wise. Reads may have device side effects. |
| `memory_attrs(addr)` | Typed memory attributes for event classification (cacheable, shareable, device, secure). |
| `time()` | Platform time source for the `time` CSR; default zero. |
| `irq_lines(hart)` | Current interrupt lines sampled at the step boundary; default none. |
| Reservation hooks | `set_reservation`, `clear_reservation`, `reservation_valid` maintain LR/SC state across harts. |
| TLB hooks | `watch_pte_page`, `tlb_epoch`, `write_pte` keep derived translation caches architecturally invisible. |
| AIA hook | `imsic_rmw` implements indirect IMSIC register read-modify-write for host and guest files. |

### 3.2 `fabric::Device` contract

Source: [fabric/lib.rs](../../src/rust/fabric/lib.rs).

| Method group | Contract |
|---|---|
| Window | `base`, `size`, `contains`, `offset_of` describe one half-open MMIO window. |
| MMIO | `read(offset, width)` and `write(offset, width, value)` return typed `FabricError` on bad width/offset. |
| Interrupt | `irq_level()` exposes level output; `set_input_level(source, level)` accepts wired inputs and returns whether the level changed. |
| Time and effects | `tick(ticks)` advances device time; `take_effect()` drains typed effects for observation/side effects. |
| DMA | `take_dma()` returns a typed `DmaRequest`; `complete_dma(request, data)` completes it or rejects a mismatched request. |

A device never calls machine internals directly. All effects, interrupts, and DMA requests
flow through typed return values or queues owned by the machine.

### 3.3 Observation contract

Source: [event.rs](../../src/rust/ir/schema/event.rs),
[observe.rs](../../src/rust/hart/execution/observe.rs).

- `ExecutionDomain` identifies the observing hart/privilege/ASID/VMID/DMA domain.
- `AccessEvent`, `CommitEvent`, and `TrapEvent` carry deterministic sequence numbers and
  typed fields; `DomainTag` separates CPU, hypervisor, DMA, accelerator (`accelerator(0)`)
  and SIMT (`accelerator(1)`) domains.
- `EventSink` accepts events without changing execution. `EventTrace` is the owned sequence
  consumed by `timing`, RVFI export, and trace tests.
- A sink implementation may drop diagnostics, but it cannot reject or alter a retired
  instruction or trap.

### 3.4 Checkpoint contract

Source: [checkpoint.rs](../../src/rust/machine/state/checkpoint.rs),
[checkpoint CLI tests](../../src/rust/simctl/tests/checkpoint_cli.rs).

| Operation | Contract |
|---|---|
| Inspect / verify | Validate container magic, ABIs, header length, sections, checksums, identity, and profile compatibility without mutating a machine. |
| Save | Serialize only architectural/deterministic state into versioned sections for state, devices, and identity. Derived state is excluded. |
| Restore | Validate the full container and compose a replacement machine; commit only after every section validates. |
| Incompatibility | Unknown version, dialect/device ABI mismatch, wrong source identity, or wrong profile returns typed failure and leaves live state untouched. |

### 3.5 Dialect `Verify` / `Render` contract

Source: [dialect/lib.rs](../../src/rust/dialect/lib.rs).

- Each schema exposes immutable fields plus `Verify` returning typed `VerifyError` with a
  deterministic stage ordering.
- `verify_envelope` rejects a wrong `DialectId` or unsupported `Version` before schema
  checks. Diagnostics name the stage, path, and offending field.
- `Render` is a deterministic, human-readable projection. Rendering is never parsed back
  into execution or verification input.

### 3.6 Timing interface

Source: [timing/lib.rs](../../src/rust/timing/lib.rs),
[config.rs](../../src/rust/timing/schema/config.rs),
[report.rs](../../src/rust/timing/schema/report.rs).

`timing::simulate` consumes a validated `TimingConfig` and an `EventTrace` and returns a
`TimingReport`. It is a pure function over trace/config data. Configuration validation is
explicit and errors are typed. Acceleration is selected with `--accuracy
timing|events|state` and `--speed reference|semantic|relaxed|native` (plus
`--accel`/`--no-accel` leaf controls); there are no legacy tier aliases and unavailable
pairs fail closed in the CLI parser.

### 3.7 CLI and config contract

Source: [cli.rs](../../src/rust/simctl/frontend/cli.rs), [main.rs](../../src/rust/simctl/main.rs).

- Commands are a closed enum: `run`, `timing`, `boot`, `inspect`, `ckpt`, `debug gdb`,
  `doctor`, version/help. Unknown options and conflicts fail with usage exit code 2.
- Configuration keys are typed and validated per command; CLI options override config
  values. `--print-config` prints the resolved configuration. `perf_tier` is CLI-only in
  this release.
- Library layers return typed errors; `main` maps command errors, guest failures, and
  usage errors to the exit codes printed by `simir --help` and documented in
  [cli-config-testing.md §1](cli-config-testing.md#1-frontend-and-configuration-architecture).

## 4. Key interaction sequences

### 4.1 MMIO and DMA path

Source: [memory.rs](../../src/rust/machine/platform/memory.rs),
[route.rs](../../src/rust/fabric/device/route.rs),
[bus.rs](../../src/rust/hart/memory/bus.rs).
```mermaid
sequenceDiagram
    participant H as Hart exec
    participant B as Machine Memory Bus
    participant D as fabric Device
    participant M as Machine effect loop
    H->>B: write(addr, width, value)
    B->>B: classify RAM / device window / external route
    B->>D: write(offset, width, value)
    D-->>B: Ok or FabricError
    D-->>M: take_effect() / irq_level() / take_dma()
    M->>B: execute typed effect / DMA transfer
    B-->>H: completion or typed trap
```

### 4.2 Checkpoint split and restore

Source: [checkpoint.rs](../../src/rust/machine/state/checkpoint.rs),
[machine.rs](../../src/rust/machine/runtime/machine.rs).
```mermaid
sequenceDiagram
    participant CLI as simctl ckpt/run
    participant M as Machine
    participant C as Checkpoint codec
    CLI->>M: save(path)
    M->>C: encode header + identity + state/device sections
    C-->>CLI: bytes written (derived TLB excluded)
    CLI->>C: verify(path)
    C-->>CLI: CheckpointInfo or typed error
    CLI->>M: restore(path)
    M->>C: decode + validate all sections
    C-->>M: validated replacement state
    M->>M: swap state only after full validation
```

### 4.3 Timing observation path

Source: [event.rs](../../src/rust/ir/schema/event.rs),
[pipeline.rs](../../src/rust/timing/model/pipeline.rs),
[report.rs](../../src/rust/timing/schema/report.rs).
```mermaid
sequenceDiagram
    participant M as Machine observed run
    participant H as Hart
    participant S as EventSink
    participant T as EventTrace
    participant P as timing model
    participant R as TimingReport
    M->>H: step
    H-->>S: Access/Commit/Trap events
    S->>T: append typed event
    M-->>T: deterministic event sequence
    T->>P: simulate(TimingConfig, trace)
    P->>R: typed report
```

### 4.4 Device IR lower and verify path

Source: [platform-ir/lib.rs](../../src/rust/platform-ir/lib.rs),
[devir/lib.rs](../../src/rust/devir/lib.rs),
[devices/model/ir.rs](../../src/rust/devices/model/ir.rs).
```mermaid
sequenceDiagram
    participant Test as schema source / test
    participant PI as platform-ir DeviceIr
    participant DV as dialect Verify
    participant DL as devir lower_device
    participant DEV as devices registry / Device
    Test->>PI: construct DeviceIr
    PI->>DV: verify_envelope + schema verify
    DV-->>PI: Ok or VerifyError
    PI->>DL: lower_device(ir, base, size)
    DL-->>DEV: LoweredDevice with numeric indices and sorted rules
    DEV->>DEV: MMIO read/write through fabric Device
```

### 4.5 External adapter boundary

Source: [extension-seams.md](extension-seams.md),
[cosim-proto/lib.rs](../../src/rust/cosim-proto/lib.rs),
[route.rs](../../src/rust/fabric/device/route.rs).

An external endpoint is reached only after a typed route decision names a backend. The
schema/codec remains host-neutral. Unknown or unclaimed windows fail closed in the default
native build. Adapter probes are env-gated, pinned, and never become default dependencies;
claims must match the probe scope (stream-only versus transaction forwarding).

## 5. Extension recipes

| Extension | Required touch points | Evidence gate |
|---|---|---|
| New ISA instruction or profile addition | Typed operation in [isa/syntax](../../src/rust/isa/syntax/mod.rs), profile bit in [profile.rs](../../src/rust/isa/metadata/profile.rs), execution in [exec.rs](../../src/rust/hart/execution/exec.rs), event fields if observable | Unit encoding/negative tests, guest differential, profile matrix, release docs |
| New device | `Device` implementation in [devices](../../src/rust/devices/lib.rs), optional `DeviceIr` schema, registry entry, board `DeviceSpec`, IRQ wiring | Device unit/edge tests, board integration, golden comparison or documented limitation |
| New board | `BoardSpec` preset in [board.rs](../../src/rust/machine/platform/board.rs), DTB/window/device data, default profile | CLI tests, DTB/FDT validation, boot/guest smoke, golden map where available |
| New observer or trace field | Typed event in [event.rs](../../src/rust/ir/schema/event.rs), emitter in [observe.rs](../../src/rust/hart/execution/observe.rs), sink consumer | Event golden tests, trace digest equality, observer read-only tests |
| New dialect or schema | `DialectId`/`Version`, model module with `Verify`/`Render`, codec if needed, optional lowering | Envelope/rejection tests, deterministic render tests, lowering equivalence |
| New timing parameter or report row | Schema in [timing/schema/config.rs](../../src/rust/timing/schema/config.rs), model in [pipeline.rs](../../src/rust/timing/model/pipeline.rs), report in [report.rs](../../src/rust/timing/schema/report.rs) | Determinism tests, config validation, baseline rows in docs/performance |
| New CLI command or option | Parser and typed args in [cli.rs](../../src/rust/simctl/frontend/cli.rs), dispatch in [main.rs](../../src/rust/simctl/main.rs) | CLI unit tests, docs update, exit-code tests |
| New co-sim adapter | Host-neutral schema/codec in [cosim-proto](../../src/rust/cosim-proto/lib.rs), host adapter leaf, typed route | Loopback tests, pinned endpoint probe or clean skip, evidence scope recorded |

## 6. Compatibility rules

- Frozen ISA profiles, oracle strings, checkpoint ABIs, local evidence, and CLI option
  meanings do not change silently. New capabilities append profiles or versions and add
  their own gates.
- Public workspace trait changes require updating [data-structures.md](data-structures.md),
  this page, the matching architecture doc, and KB evaluation questions in the same change.
- Optional acceleration or external tools remain outside the default build and test path;
  missing tools fail closed for explicit requests or skip cleanly for optional probes.
- Planning for new capabilities happens only in [TODO.md](../../TODO.md); released contracts
  are recorded in release docs and rationale in ADRs.
