# 0012 — GDB stub as a zero-dependency RSP leaf in simctl

Date: 2026-12-22 (D0 debug hardening: trap stop semantics, CSR/target.xml, virtual
memory + MMIO peeks, SMP all-stop/vCont, checkpoint round-trip).
Status: accepted and implemented (Tier 1, ADR 0010). First RSP leaf pushed in
14ccb8e4; D0 capabilities in the D0 debug-hardening change.
**Superseded in part by:** [0016](0016-gdb-elf-symbols.md) — the "no ELF/DWARF symbol
parsing" limitation below is lifted by `simctl/debugger/elfsym.rs` (`.symtab`/`.dynsym` +
minimal `.debug_line`, `--symbols`, monitor `sym|syms|break|line`, stop-reply format
unchanged); `.debug_info` variables/types/expressions remain out of scope.

## Context
F-GDB (GDB stub) was scheduled after checkpoint in Tier 1 and is the first debug
seam. The dialect-first template (ADR 0010) requires a deterministic codec with
fail-closed decode, a leaf/cold-bound adapter hiding host I/O, loopback tests as
self-compatibility only, one real-endpoint probe against the Tier-1 gdb client,
and no second execution path. Core crates must stay zero-dependency; no
`SIMIR_*` switches.

The first leaf was deliberately minimal: 33 registers, RAM-only memory, `S05`
for every single-step (traps and retired steps indistinguishable), no target
description, no virtual addresses/MMIO, `qC` fixed at hart 1 and no `vCont`.
D0 closes the P0/P1 debug gaps needed to actually debug a guest: a trap must
stop the machine with an interpretable signal/left visible CSRs, a debugger must
see the M/S CSRs by name, read kernel data through the active page table, peek
read-only device registers, stop all SMP harts and select/step a single hart,
and reuse a checkpoint to start a debug session at a known stop.

## Decision
1. **Wire codec** (`simctl/debugger/rsp.rs`, ~330 lines, zero external crates):
   `$payload#xx` framing with GDB escaping (`# $ } *` -> `}` + byte ^ 0x20)
   and checksum over the escaped wire bytes; decode enforces exact length,
   hex digits, checksum, escape validity, `MAX_PACKET = 0x1000` and RLE
   (`*<count>`, count 32..=126 excluding `#`/`$`, extra = count-29) without
   treating an escaped `}*` as RLE. Every malformed frame is a typed
   `RspError`; the server answers `-` and never mutates target state.
2. **Leaf server** (`simctl/debugger/gdb.rs`): `simctl debug gdb <elf>
   [--board NAME] [--harts N] [--port N] [--checkpoint-in F] [--checkpoint-out F]`
   (default port 1234, `0` = ephemeral; the bound address is printed to stderr).
   Binds 127.0.0.1, accepts one client, serves until `D`, `k` or EOF, over the
   same `Machine`/`SmpMachine` and `Hart::step` path as `run`/`boot` (no second
   engine, no separate loop semantics). `serve` returns the target so the CLI can
   persist `--checkpoint-out` at the last stop.
   - **Registers and target description:** 84 registers — 33 architectural
     (x0..x31, pc) plus 51 implemented CSRs from `fflags/frm/fcsr` through
     `mstatus/mtvec/mepc/mcause/mtval/mip/PMP/mcycle/minstret/mvendorid..mhartid`
     in `target.xml` (`org.gnu.gdb.riscv.cpu` + `org.gnu.gdb.riscv.csr`).
     `g`/`G` pack 84 x 64-bit LE hex (`REGISTER_HEX_LEN = 1356`). `G` is
     all-or-nothing: it validates CSR writes on a clone first, so a rejected
     write leaves the target unchanged; read-only CSR writes echo the current
     value (WARL/read-only rules preserved) instead of failing the whole packet.
     CSR access goes through the new debugger seam (`Hart::debug_csr_read`/
     `debug_csr_write` in `hart::csr`): it bypasses privilege, FP-enable and TVM
     legality (the debugger acts for the whole machine) while honoring unknown
     CSR rejection, read masks, derived SD and WARL; FP CSR writes still mark FS
     Dirty. `p`/`P` accept register numbers 0..=83, others `E01`.
     `qXfer:features:read:target.xml:off,len` serves the description in
     `MAX_PACKET`-bounded chunks with `m`/`l` prefixes and `E00` on malformed or
     out-of-range requests.
   - **Memory:** `m`/`M` length <= 1024 bytes (else `E14`). Default is virtual
     mode (`monitor virt`): the selected hart's `Hart::debug_translate` performs
     the same walk/PMP/permission checks as a guest access but never writes A/D
     bits; the range is translated in 4-byte-aligned pieces so no piece straddles
     a page boundary or a 4-byte PMP entry; reads fall back to physical RAM and inspection-safe MMIO peeks.
     `monitor phys` switches to physical addresses. Device windows use the new
     side-effect-free `Memory::debug_read` (`peek` on native ACLINT, PLIC, UART,
     Goldfish RTC); TestExit, fw_cfg, virtio-mmio, IR-lowered frontends and
     unmapped holes fail closed without mutating RAM, devices, reservations or
     interrupt lines. Writes only ever target RAM (`Memory::ram_write`
     invalidates LR/SC reservations that overlap the write).
   - **Execution and traps:** `s`/`S`, `c`/`C`, and a single-kind `vCont`
     subset (`c`/`C<sig>`/`s`/`S<sig>`, optional `:<tid>`; mixed step/continue
     lists or differing harts return the empty packet, empty action tokens are
     skipped). `vCont?` advertises
     `vCont;c;C;s;S`. `s [addr]` sets pc on the step/continue hart (`Hc`,
     falling back to `Hg`) then steps that
     hart; in SMP it uses `SmpMachine::step_hart` without advancing the
     round-robin cursor, while `c` stays round-robin. Ctrl-C (`0x03`) is polled
     non-blockingly every 256 steps; EOF stops without a reply; guest exit is
     `Wxx`.
     A retired step is `T05thread:<tid>;`; a trap (with default
     `trap_stops` on) stops the whole machine with a signal mapped from the
     active trap CSRs (`mcause`/`mtval`/`mepc`, or the S-level pair when the trap
     lives in S/U): interrupts -> `SIGINT(2)`; illegal instruction -> `SIGILL(4)`;
     ecall/breakpoint -> `SIGTRAP(5)`; page faults -> `SIGSEGV(11)`;
     misaligned/access faults -> `SIGBUS(7)`; anything else -> `SIGTRAP(5)`.
     `qThreadExtraInfo` reports `hart <id> mode=<priv> pc=0x.. <reason>` where a
     trap reason is `trap cause=0x.. epc=0x.. tval=0x.. delegated=<bool>`, so
     the stop is explainable without guessing. `monitor traps off` lets the
     guest handle traps itself; `monitor traps on` restores stopping.
     Monitor commands arrive as `qRcmd,<hex>`.
   - **SMP:** all-stop — the triggering hart keeps its own reason, every other
     hart reads `AllStop`. Every stop reply names the thread (`tid = hart + 1`),
     `qC` returns `QC<current_tid>` (selected or last triggering hart), `T<tid>`
     validates, `qfThreadInfo`/`qsThreadInfo` list all harts, `Hg` selects the
     general hart and `Hc` the step/continue hart without clearing `Hg`.
   - **Breakpoints:** `Z0/z0` of kind 2/4 are tracked by address in a set; the
     stub never patches guest memory. Other types/kinds reply the empty packet.
   - `?` returns the last stop reply; `D` -> `OK` then stop; `k` -> no ack, stop;
     `qSupported` advertises
     `PacketSize=1000;swbreak+;hwbreak-;qXfer:features:read+;vContSupported+`;
     unknown packets (including binary `X` writes) -> empty; malformed UTF-8 or
     format -> `E01`; bad frame -> `-` without mutation. No ELF/DWARF symbol
     parsing: the client supplies addresses, while `target.xml` now lets gdb
     resolve register and CSR names (`info registers`, `p $mepc`).
3. **Evidence:**
   - `simctl/debugger/gdb.rs` UTs (4): strict hex/register packing, resume-address
     parsing, trap signal mapping + `vCont` parsing, `target.xml` core/CSR
     declarations.
   - Hermetic loopback integration (`simctl/tests/gdb.rs`, 6 tests): protocol
     matrix/bad checksum/no-mutation/breakpoints/64-bit register round-trip;
     guest exit/SMP/Ctrl-C/kill; trap stop semantics (retired step `T05` vs
     illegal instruction `T04`, mtvec/mepc/mcause/mtval readable, extra info text,
     `monitor traps off` lets the guest handle and exit); Sv39 virtual-address
     reads, RAM-write invalidation, MMIO peeks without guest mutation and
     fail-closed devices; `--checkpoint-out` at a breakpoint stop and
     `--checkpoint-in` reproducing the same stop state; real client probe.
   - Real-client probe (auto-detected in the same test): `gdb-multiarch 17.1`
     connects, sets a breakpoint, reads `x/1xw`, single-steps (`si`) and
     detaches; when no RISC-V capable gdb exists on PATH the test prints `SKIP`
     and the evidence log records that. On this host `/usr/bin/gdb 17.1` lacks
     `riscv:rv64`, `gdb-multiarch 17.1` works; both the architecture check and
     the run output are asserted.
   - Logs live in gitignored `evidence/log/`.

## Alternatives
- Adopt the `gdbstub` crate: rejected — Tier 0 zero-dependency core policy and
  the dialect-first template expect our own small wire codec with fail-closed
  decode; the subset needed is small.
- Memory-patching `ebreak` breakpoints (save/restore original bytes): rejected
  — mutates guest memory, needs write-protection/ROM handling and a shadow of
  original bytes; address-tracked stops are sufficient for this leaf and keep
  memory untouched.
- Rely on gdb's built-in `riscv:rv64` without `target.xml`: rejected after the
  first leaf — CSRs were only reachable by opaque register numbers; the XML
  description is the standard way to expose names and the debugger's
  `info registers`/`p $csr` contract.
- Route CSR debug access through guest privilege checks: rejected — a debugger
  must inspect M/S state from any mode; the dedicated seam bypasses
  privilege/FP/TVM legality while keeping read-only/WARL semantics explicit.
- Translate virtual memory through the guest path with A/D write-back:
  rejected — a debugger read must not mutate guest memory or take faults that
  change state; read-only walk + explicit fail-closed devices keep peeks pure.
- Implement `Z1` hardware breakpoints, watchpoints, multi-process,
  `qXfer:memory-map`, full `vCont` action mixtures: rejected — no need yet;
  they return the empty packet or `E01` explicitly instead of silently
  pretending.
- Serial/pipe transport: deferred — loopback TCP is the smallest host boundary
  and matches the real-client probe; the transport is isolated in `serve`.

## Consequences
- One client at a time, loopback only; the server exits after `D`/`k`/EOF.
- No symbol parsing: clients still need raw addresses for code data, but
  register/CSR names and values come from `target.xml` + the debugger seam.
- Continue polling every 256 steps means Ctrl-C latency is bounded by 256
  dispatches, not wall time; long runs stay fast and deterministic.
- `Hc` only selects the step/continue hart and does not change the round-robin
  schedule; `qC` reports the selected or last stopping
  hart. `s` in SMP steps the step/continue hart directly (cursor unchanged); `c`
  keeps round-robin; breakpoints are address-tracked stops at the next
  dispatched pc and a client must clear a breakpoint before continuing past it.
- Virtual-mode reads resolve through the current privilege/satp (when paging is
  off the walk is the identity map); MMIO peeks are read-only and limited to
  devices with an inspection-safe native view; writes always target RAM.
- `debug gdb --checkpoint-in/out` composes with checkpoint format v2: a
  session can start at a saved stop and save a new checkpoint when the session
  ends (breakpoint/stop state), without changing the RSP wire behavior.
- Loopback tests prove self-compatibility only; the real gdb-multiarch probe
  is the external evidence (recorded honestly in evidence/log).
