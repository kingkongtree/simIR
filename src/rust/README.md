# src/rust — workspace (C1)

| Crate | Responsibility | Read |
|---|---|---|
| [isa](isa/) | typed ISA, decoder/encoder, formatter, CSR metadata, profiles | [02](../learn/code/02-isa-decoder.md) |
| [hart](hart/) | State, CSR rules, traps, Bus trait, step + execute | [03](../learn/code/03-hart-execution.md) |
| [machine](machine/) | sparse RAM, test-exit, ELF loader, run loop | [04](../learn/code/04-machine-guest-tests.md) |
| [testkit](testkit/) | guest discovery/build, QEMU + simctl runners | [04](../learn/code/04-machine-guest-tests.md) |
| [simctl](simctl/) | typed CLI, exit codes, diagnostics | [04](../learn/code/04-machine-guest-tests.md) |

Dependency direction: isa <- hart <- machine <- simctl; testkit is tests-only. hart knows only
the Bus trait; machine owns platform policy; isa has no state/memory/I/O/env. C2 adds ir and
timing (read-only observer); C4/C5 split fabric/machine runtime; future tracks in
docs/architecture/future-tracks.md.

Scope: RV64IM + Zicsr + Zifencei, 32-bit, M-mode, sparse RAM + QEMU test-exit. No RVC/A/F/D/B,
no interrupts/MMU/PMP, no S/U guests yet (track/ISA.md). Design: docs/architecture/.
Build/test: scripts/build.sh, scripts/test.sh, scripts/check.sh. Learn: learn/code/.
