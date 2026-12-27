---
kind: architecture
audience: contributor maintainer
updated: 2026-12-26
---
# Developer guide

This directory is the third-party developer entry point for simIR. Release references in
[docs/README.md](../README.md) define the user-facing contract. Architecture notes in
[docs/architecture/](../architecture/README.md) explain design boundaries and evidence
policy. Future capability planning and tracking live only in [TODO.md](../../TODO.md).

## Reading paths

| Goal | Read in order |
|---|---|
| First contribution | [architecture.md](architecture.md) → [interfaces.md](interfaces.md) → [docs/architecture/extension-seams.md](../architecture/extension-seams.md) → run the gate |
| ISA or profile work | [ISA.md](../ISA.md) → [data-structures.md](data-structures.md) → [interfaces.md](interfaces.md) → [cli-config-testing.md](../architecture/cli-config-testing.md) |
| Device, board, or platform work | [board-machine.md](../architecture/board-machine.md) → [ir-dialects.md](ir-dialects.md) → [interfaces.md](interfaces.md) |
| Timing or performance work | [performance/r2-baseline.md](../performance/r2-baseline.md) → [timing-perf.md](../architecture/timing-perf.md) → [interfaces.md](interfaces.md) |
| Co-simulation or adapter work | [extension-seams.md](../architecture/extension-seams.md) → [ir-dialects.md](ir-dialects.md) → [TODO.md](../../TODO.md) |

## Repository map

| Path | Responsibility |
|---|---|
| [src/rust/](../../src/rust/Cargo.toml) | Rust workspace, one crate per architectural layer |
| [isa](../../src/rust/isa/lib.rs) | Typed ISA model, decode/encode/format, profiles, CSR metadata |
| [ir](../../src/rust/ir/lib.rs) | Instruction-level IR/CFG, effects, typed observation events |
| [dialect](../../src/rust/dialect/lib.rs) | Dialect envelope, version, verification, rendering traits |
| [platform-ir](../../src/rust/platform-ir/lib.rs) | `device`, `platform`, and `passthrough` dialect schemas |
| [devir](../../src/rust/devir/lib.rs) | Construction-time lowering from `DeviceIr` to executable device internals |
| [fabric](../../src/rust/fabric/lib.rs) | Device contract, DMA request, memory windows, RAM stores |
| [devices](../../src/rust/devices/lib.rs) | Native device models, board device sets, device registry |
| [hart](../../src/rust/hart/lib.rs) | Step execution, state, traps, CSRs, MMU/TLB, PMP, bus interface |
| [timing](../../src/rust/timing/lib.rs) | Typed timing config/report and deterministic pipeline/cache model |
| [machine](../../src/rust/machine/lib.rs) | Board model, loaders, memory, boot, runtime, checkpoints |
| [cosim-proto](../../src/rust/cosim-proto/lib.rs) | Co-simulation message dialect, codec, stream, loopback probe |
| [testkit](../../src/rust/simctl/tests/workloads_linux.rs) | Shared guest discovery, build, and test harness helpers |
| [simctl](../../src/rust/simctl/main.rs) | CLI parsing, command dispatch, observability, trace, GDB stub |
| [tests/](../../tests/linux/workloads) | Guest fixtures, Linux gates, and external co-sim probes |
| [scripts/](../../scripts/check.sh) | Env resolution, docs/KB/perf gates, full verification entry |
| [tools/](../../tools/kb/README.md) | Knowledge base, performance baseline tooling, and evidence helpers |
| [perf.py](../../tools/perf/perf.py) | Performance capture, noise bounding, reports, and drift comparison |

## Build and verify

Source: [scripts/check.sh](../../scripts/check.sh).
```text
source scripts/env.sh
bash scripts/check.sh
```

the standard gate runs formatting, clippy with warnings denied, the docs gate and self-tests,
workspace tests, KB ingest/tests, and KB evaluation at 100 percent. On x86-64 Linux,
[src/rust/.cargo/config.toml](../../src/rust/.cargo/config.toml) selects `x86-64-v3` host
codegen (no PGO/BOLT); other targets keep defaults. Targeted commands and
environment variables are listed in [CLI.md §5](../CLI.md#5-scripts). The documentation rules for release, architecture, developer, and planning docs keep the
release references current; uncovered work is tracked in [ISSUES.md](../../docs/ISSUES.md).

## Diagrams and documentation conventions

Fenced diagrams and code blocks in this directory name the source they were read from on the
line above the fence. Architecture and flow diagrams use Mermaid where it reduces ambiguity;
the surrounding prose defines every term and links the implementation. When a public type,
workspace boundary, or execution flow changes, update the matching developer document and
its diagram in the same change, then update [ISSUES.md](../../docs/ISSUES.md) only if the
issue tracking state changes.

Source: Workspace manifests in [Cargo.toml](../../src/rust/Cargo.toml) and the module roots
listed in the repository map above.
```mermaid
flowchart LR
    CLI[simctl CLI] --> Machine[machine runtime]
    Machine --> Hart[hart execution]
    Hart --> Bus[Bus]
    Machine --> Memory[machine memory]
    Machine --> Fabric[fabric + devices]
    Bus --> Memory
    Bus --> Fabric
    Hart --> IR[ir events + effects]
    IR --> Timing[timing model]
    IR --> Trace[RVFI / event trace]
    Machine --> Checkpoint[checkpoint codec]
    Machine --> Dialect[dialect + platform-ir + devir]
```
