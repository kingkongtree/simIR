# src/rust — workspace

Each crate keeps its Rust sources directly under the crate directory (no nested `src/`;
`Cargo.toml` pins `[lib] path = "lib.rs"` / simctl `[[bin]] path = "main.rs"`). Modules
are grouped into layered subdirectories (for example `isa/syntax/`, `isa/metadata/`,
`hart/arch/`, `hart/execution/`, `machine/load/`, `machine/state/`, `simctl/frontend/`,
`simctl/debugger/`) and the crate root re-exports the historical public module paths,
so crate-internal layout can grow without flattening the tree or changing callers.

| Crate | Responsibility | Read |
|---|---|---|
| [isa](isa/) | typed ISA, decoder/encoder, formatter, CSR metadata, profiles | [isa-ir](../../docs/architecture/isa-ir.md) |
| [ir](ir/) | typed IR/CFG, effects, render-only text, commit/access/trap event schema | [isa-ir](../../docs/architecture/isa-ir.md) |
| [hart](hart/) | State, CSR rules, traps, Bus trait + memory attrs, step + execute, optional events | [core-system-runtime](../../docs/architecture/core-system-runtime.md) |
| [dialect](dialect/) | shared dialect identity, verification errors, deterministic render contract | [extension-seams](../../docs/architecture/extension-seams.md) |
| [platform-ir](platform-ir/) | simulator-neutral device/platform/txn schemas | [extension-seams](../../docs/architecture/extension-seams.md) |
| [fabric](fabric/) | simulation-kernel contracts: Device trait, RAM stores, byte backends, route plans | [board-machine](../../docs/architecture/board-machine.md) |
| [devir](devir/) | construction-time lowering for the `DeviceIr` dialect | [extension-seams](../../docs/architecture/extension-seams.md) |
| [devices](devices/) | native QEMU-virt device models and the devicetree-compatible registry | [board-machine](../../docs/architecture/board-machine.md) |
| [vhost](vhost/) | self-written vhost-user master leaf for partial passthrough | [VERIFICATION](../../docs/VERIFICATION.md) |
| [cosim-proto](cosim-proto/) | simulator-neutral transaction dialect and deterministic codec | [ADR 0009](../../docs/adr/0009-c6-cosim-probe-gated.md) |
| [timing](timing/) | trace-driven 5-stage in-order + LRU cache model, typed config/report | [timing-perf](../../docs/architecture/timing-perf.md) |
| [machine](machine/) | board/platform wiring, RAM, test-exit, ELF/DTB loaders, run loop, checkpoints | [core-system-runtime](../../docs/architecture/core-system-runtime.md), [board-machine](../../docs/architecture/board-machine.md) |
| [testkit](testkit/) | guest discovery/build, QEMU + simctl runners | [cli-config-testing](../../docs/architecture/cli-config-testing.md) |
| [simctl](simctl/) | typed CLI (run/timing/boot/debug), exit codes, diagnostics | [cli-config-testing](../../docs/architecture/cli-config-testing.md) |

Dependency direction: isa <- ir; isa+ir <- hart; hart+isa+ir+fabric+devices+devir+platform-ir
+ vhost <- machine; isa+ir <- timing; dialect <- platform-ir <- fabric <- devir/devices/vhost;
cosim-proto -> dialect; testkit is tests-only; simctl is top. hart uses the Bus trait it defines and the pure
isa/ir event schema; machine owns platform policy; isa has no state/memory/I/O/env; timing
is a read-only observer of EventTrace and never changes functional state. fabric holds the
kernel contracts and machine wires devices and platform policy. Extension boundaries live
in [future-tracks](../../docs/architecture/future-tracks.md).

Scope: simIR implements RV64IMAFDC + B + Zicsr/Zifencei with S/U/H, MMU (Sv39/48/57 +
two-stage H), PMP, devices, boot/SMP, checkpoints and opt-in profiles (base/sstc/svadu/aia/hypervisor/hypervisor-aia).
OOO/multi-issue/live timing and coherence timing are out of scope for now
([ISA](../../docs/ISA.md), [PERF](../../docs/performance/r2-baseline.md)). Build/test:
scripts/build.sh, scripts/test.sh, scripts/check.sh. Read/modify guides:
[architecture](../../docs/architecture/README.md).
