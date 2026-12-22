# 0012 — GDB stub as a zero-dependency RSP leaf in simctl

Date: 2026-12-22. Status: accepted and implemented (Tier 1, ADR 0010).

## Context
F-GDB (GDB stub) was scheduled after checkpoint in Tier 1 and is the first debug
seam. The dialect-first template (ADR 0010) requires a deterministic codec with
fail-closed decode, a leaf/cold-bound adapter hiding host I/O, loopback tests as
self-compatibility only, one real-endpoint probe against the Tier-1 gdb client,
and no second execution path. Core crates must stay zero-dependency; no
`SIMIR_*` switches.

## Decision
1. **Wire codec** (`simctl/src/rsp.rs`, ~330 lines, zero external crates):
   `$payload#xx` framing with GDB escaping (`# $ } *` -> `}` + byte ^ 0x20)
   and checksum over the escaped wire bytes; decode enforces exact length,
   hex digits, checksum, escape validity, `MAX_PACKET = 0x1000` and RLE
   (`*<count>`, count 32..=126 excluding `#`/`$`, extra = count-29) without
   treating an escaped `}*` as RLE. Every malformed frame is a typed
   `RspError`; the server answers `-` and never mutates target state.
2. **Leaf server** (`simctl/src/gdb.rs`): `simctl debug gdb <elf>
   [--board NAME] [--harts N] [--port N]` (default port 1234, `0` = ephemeral;
   the bound address is printed to stderr). Binds 127.0.0.1, accepts one
   client, serves until `D`, `k` or EOF, over the same `Machine`/`SmpMachine`
   and `Hart::step` path as `run` (no second engine, no separate loop
   semantics). Commands:
   - `?` -> `S05`; `D` -> `OK` then stop; `k` -> no ack, stop (per RSP).
   - `g`/`G`: 33 x 64-bit LE registers (x0..x31 + pc), strict 528-hex length;
     x0 writes are ignored. `p`/`P`: register `0..=32`, others `E01`.
   - `m`/`M`: RAM only via `Memory::ram_read`/`ram_write`, length <= 1024
     bytes (else `E14`); `len == 0` reads empty; syntax errors `E01`.
   - `s [addr]`: optional pc set for the selected hart (`Hg`), then one step of that
     hart; in SMP it steps the selected hart without advancing the round-robin cursor.
     `Wxx` on guest exit else `S05`. `c [addr]`: continue; stops on guest exit `Wxx`,
     Ctrl-C `S02`, software breakpoint `T05swbreak:;`; polls the socket for `0x03`
     non-blockingly every 256 steps (no wall clock).
   - `Z0/z0`: software breakpoints of kind 2/4 are tracked by address; the stub
     never patches guest memory. Other types/kinds return the empty packet
     (unsupported); malformed requests `E01`. Declaration:
     `qSupported: PacketSize=1000;swbreak+;hwbreak-`.
   - Threads: 1-based tid maps to hartid tid-1; `H g/c`, `T<tid>` (alive -> `OK`,
     unknown -> `E01`), `qfThreadInfo` (`m1,2..N`), `qsThreadInfo` (`l`), `qC`
     (`QC1`), `qAttached` (`1`). `Hc` validates only; register/PC selection affects
     the next `s` and register ops. SMP continue keeps the deterministic round-robin
     scheduler unchanged; `c <addr>` sets the selected hart's pc and then resumes
     round-robin.
   - Unknown packets (including binary `X` writes) -> empty reply; malformed
     UTF-8/format -> `E01`; trailing `qXfer`/`v*` -> empty. No ELF/DWARF symbol
     parsing: the client supplies addresses (`set architecture riscv:rv64`,
     `target remote`, `break *addr`).
3. **Evidence:**
   - Loopback integration tests (`simctl/tests/gdb.rs`, hermetic): protocol
     matrix, bad-checksum `-` without mutation, RAM-only bound, breakpoints
     without memory change, Ctrl-C/SMP/exit/k, plus RSP codec UTs.
   - Real-client probe (auto-detected in the same test): `gdb-multiarch 17.1`
     connects, sets a breakpoint, reads `x/1xw`, single-steps (`si`) and
     detaches; when no RISC-V capable gdb exists on PATH the test prints `SKIP`
     and the evidence log records that (a no-op pass on hosts without a client).
     On this host `/usr/bin/gdb 17.1` lacks `riscv:rv64`,
     `gdb-multiarch 17.1` works; both the architecture check and the run output
     are asserted.
   - Logs live in gitignored `evidence/log/c5-platform/`.

## Alternatives
- Adopt the `gdbstub` crate: rejected — Tier 0 zero-dependency core policy and
  the dialect-first template expect our own small wire codec with fail-closed
  decode; the subset needed is small.
- Memory-patching `ebreak` breakpoints (save/restore original bytes): rejected
  — mutates guest memory, needs write-protection/ROM handling and a shadow of
  original bytes; address-tracked stops are sufficient for this leaf and keep
  memory untouched.
- Emit `qXfer:features:read:target.xml`: rejected for now — gdb-multiarch works
  with its built-in `riscv:rv64` register layout; the 33-register g packet is
  the agreed contract.
- Implement `vCont`, `Z1` hardware breakpoints, watchpoints, multi-process and
  `qXfer:memory-map`: rejected — no need yet; they return the empty packet or
  `E01` explicitly instead of silently pretending.
- Serial/pipe transport: deferred — loopback TCP is the smallest host boundary
  and matches the real-client probe; the transport is isolated in `serve`.

## Consequences
- One client at a time, loopback only; the server exits after `D`/`k`/EOF.
- No symbols or target description: clients must `set architecture riscv:rv64`
  and use raw addresses.
- Continue polling every 256 steps means Ctrl-C latency is bounded by 256
  dispatches, not wall time; long runs stay fast and deterministic.
- `Hc` does not change scheduling; SMP `qfThreadInfo` reports all harts while
  `qC` reports hart 1 (selected-thread reporting is a follow-up when needed).
- `s` in SMP steps the selected hart directly (`SmpMachine::step_hart`, cursor
  unchanged); `c` keeps round-robin. Breakpoints are address-tracked stops at the
  next dispatched pc; a client must clear a breakpoint before continuing past it
  (normal gdb `z0`/`s`/`Z0`/`c` flow).
- Loopback tests prove self-compatibility only; the real gdb-multiarch probe
  is the external evidence (recorded honestly in evidence/log).
