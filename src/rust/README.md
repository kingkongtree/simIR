# src/rust — workspace (C2)

Each crate keeps its Rust sources directly under the crate directory (no nested `src/`;
`Cargo.toml` pins `[lib] path = "lib.rs"` / simctl `[[bin]] path = "main.rs"`). Modules
are grouped into layered subdirectories (for example `isa/syntax/`, `isa/metadata/`,
`hart/arch/`, `hart/execution/`, `machine/load/`, `machine/state/`, `simctl/frontend/`,
`simctl/debugger/`) and the crate root re-exports the historical public module paths,
so crate-internal layout can grow without flattening the tree or changing callers.

| Crate | Responsibility | Read |
|---|---|---|
| [isa](isa/) | typed ISA, decoder/encoder, formatter, CSR metadata, profiles | [isa-decoder](../../learn/code/isa-decoder.md) |
| [ir](ir/) | typed IR/CFG, effects, render-only text, commit/access/trap event schema | [ir-timing](../../learn/code/ir-timing.md) |
| [hart](hart/) | State, CSR rules, traps, Bus trait + memory attrs, step + execute, optional events | [hart-execution](../../learn/code/hart-execution.md) |
| [timing](timing/) | trace-driven 5-stage in-order + LRU cache model, typed config/report | [ir-timing](../../learn/code/ir-timing.md) |
| [machine](machine/) | sparse RAM, test-exit, ELF loader, run loop, observed runs | [machine-guest-tests](../../learn/code/machine-guest-tests.md) |
| [testkit](testkit/) | guest discovery/build, QEMU + simctl runners | [machine-guest-tests](../../learn/code/machine-guest-tests.md) |
| [simctl](simctl/) | typed CLI (run/timing), exit codes, diagnostics | [machine-guest-tests](../../learn/code/machine-guest-tests.md), [ir-timing](../../learn/code/ir-timing.md) |

Dependency direction: isa <- ir; isa+ir <- hart; isa+hart+ir <- machine; isa+ir <- timing;
testkit is tests-only; simctl is top. hart uses the Bus trait it defines and the pure
isa/ir event schema; machine owns platform policy; isa has no state/memory/I/O/env; timing
is a read-only observer of EventTrace and never changes functional state. C4/C5 split
fabric/machine runtime; future tracks in docs/architecture/future-tracks.md.

Scope: RV64IM + Zicsr + Zifencei, 32-bit, M-mode, sparse RAM + QEMU test-exit; C2 adds
typed IR/CFG/effects + optional typed events and a trace-driven single-issue 5-stage
in-order + LRU cache timing model with 4 timing guest microbenchmarks. No RVC/A/F/D/B,
interrupts/MMU/PMP, S/U guests, OOO/multi-issue/live timing or TLB/coherence yet
(track/ISA.md, track/PERF.md). Build/test: scripts/build.sh, scripts/test.sh,
scripts/check.sh. Learn: learn/code/.
