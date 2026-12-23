# 0016 — GDB ELF symbols: zero-dependency `.symtab` + minimal `.debug_line`

Date: 2026-12-23 (second stage of [0014](0014-h-aia-x-t-phasing.md), pulled ahead of AIA).
Status: accepted and implemented in `simctl/debugger/elfsym.rs` + the monitor surface in
`gdb.rs`; extends [0012](0012-gdb-rsp-leaf.md) without changing the RSP stop-reply format.

## Context
The GDB RSP leaf ([0012](0012-gdb-rsp-leaf.md)) gives registers, CSRs, virtual/physical
memory, breakpoints by address, trap stops and multi-hart all-stop. What it cannot do is name
anything: `monitor traps`, stop reasons and `qThreadExtraInfo` describe PC and `mcause` but
never the function, and `monitor break <address>` requires the user to know a hex address.
Bare-metal guests and the upcoming H gates are debugged with `gdb-multiarch` attached to a
running target; without server-side symbols the client has to be given the same ELF separately
and `monitor` remains blind.

The core crates are zero-dependency and `#![forbid(unsafe_code)]`, so `gimli`/`object` cannot
be used. What is actually needed at a stop is small: "which symbol contains this PC and at
what offset", "break at symbol name", and "which source line is this PC on".

## Decision
1. **A pure-byte ELF64 LE reader, fail-closed.** `elfsym::SymbolTable::parse(&[u8])`
   validates magic/class/endianness, reads the section header table and `.shstrtab`, then
   `.symtab` (falling back to `.dynsym` when `.symtab` is absent) with its linked string
   table. Only `STT_NOTYPE`/`STT_OBJECT`/`STT_FUNC` with a non-empty name and non-zero
   `st_value` are retained, sorted by address plus a name index. Every offset/length is
   bounds-checked against the input; hostile inputs (`SHN_XINDEX`, truncated tables, bad
   string offsets, oversized counts/names) return `SymError` instead of panicking. Hard caps:
   4096 sections, 500 000 symbols, 4096-byte names, 2 000 000 line rows, 4 000 000 line ops.
2. **Address/name resolution semantics.** `lookup_addr(addr)` prefers the symbol containing
   the address (`st_value <= addr < st_value + st_size`) and otherwise the nearest preceding
   symbol within a 1 MiB window (`offset = addr - sym.addr`), so code without sizes still
   annotates; beyond the window it returns `None` (`no symbol`). `lookup_name(name)` is exact
   and also accepts `name+0xN`. `format_addr` prints `0x<hex>`.
3. **Minimal `.debug_line` for addr -> file:line.** DWARF 4 and 5 unit headers, directory and
   file tables (`DW_FORM_string`, `line_strp`, `strp`, `data1/2/4/8`, `udata`, line-form
   pairs), and the line-number program (`DW_LNS_*`, `DW_LNE_*`, special opcodes) produce a
   sorted row table; `line_for(addr)` returns `(file, line)`. Malformed programs fail closed.
   **Out of scope:** `.debug_info` (types, variables, expressions), inline/macro trees,
   stack unwinding, `.dwarf` dynamic loading. The target is assembly/C guests, not a C
   expression debugger.
4. **Layering and CLI.** `debug gdb <elf>` loads symbols from the target ELF automatically
   (silently skipped if it has no symbol table); `--symbols <FILE>` is repeatable (e.g. a
   `vmlinux` for boot-loaded runs) and layers later-wins. An explicit `--symbols` file that
   fails to parse is a CLI error (exit 2); a missing symbol table in the target ELF is not.
   The parsed `Symbols` is passed to `gdb::serve(target, port, symbols)`; the target ELF's
   bytes and all non-symbol behaviour are unchanged.
5. **Monitor surface (RSP `qRcmd`, hex-encoded console replies).**
   - `monitor sym <addr>` -> `sym: <name>+0x<off> (0x<addr>)` or `no symbol`.
   - `monitor syms [filter]` -> substring/prefix filtered listing in address order
     (`name +0xaddr size`), capped at 64 rows with a note when truncated.
   - `monitor break <name>` -> resolves the name and arms a Z0 breakpoint; unknown name
     returns an error text (`no symbol: <name>`).
   - `monitor line <addr>` -> `<file>:<line>` or `no line`.
6. **Stop annotations instead of wire changes.** `qThreadExtraInfo` keeps its existing reason
   and `TrapInfo` text and *appends* ` sym=<name>+0x<off>` when a symbol matches and
   ` loc=<file>:<line>` when a line matches. Stop replies are byte-identical to
   [0012](0012-gdb-rsp-leaf.md) (`T<sig><regs>`), so any GDB client that works today keeps
   working; clients that read thread extra info see the annotation. `monitor break <name>`
   breakpoints still report plain `SIGTRAP` with no software-breakpoint kind, because the
   breakpoint is tracked by address and memory is never patched.

## Evidence
- Unit tests in `simctl/debugger/elfsym.rs` build ELF64 images in memory (section headers,
  `.symtab`/`.strtab`/`.shstrtab`, a fixed `.debug_line` program) and cover exact/contained/
  nearest-preceding/duplicate names, bad magic, truncation and empty tables.
- `simctl/tests/gdb.rs`: `symbol_elf` builds a guest ELF with symbols and a line table; a
  loopback session asserts `monitor sym/syms/break/line` text and the `qThreadExtraInfo`
  annotation, plus the CLI exit-2 behaviour for an unreadable `--symbols` file.
- Real `gdb-multiarch` 17.1 probe (`evidence/log/gdb-symbol/gdb-multiarch-probe.log`): the
  client attaches, `monitor sym` resolves, a breakpoint set through `monitor break <name>` is
  hit (`Program received signal SIGTRAP`), and `detach` works. The probe prints `??` for the
  frame name because the client has no local ELF for this synthetic image; server-side
  annotations are asserted by the loopback test instead.

## Alternatives rejected
- **Vendor `gimli`/`object`.** Violates the zero-dependency, `#![forbid(unsafe_code)]` core
  constraints (and pulls a large transitive tree for two small parsers).
- **Implement RSP `qSymbol` so the client supplies names.** More protocol surface, depends on
  the client actually answering, and still leaves `monitor sym/line/break` needing server-side
  tables; does not help the common bare-metal case where the user only starts `gdb`.
- **Only rely on GDB loading the ELF locally.** Gives client-side `info symbol`, but
  `monitor` output, stop annotations and thread extra info are produced server-side; without
  server symbols they stay address-only.
- **Patch memory for breakpoints to get `swbreak`.** The existing leaf deliberately tracks
  breakpoints by address without touching guest memory (checkpoint/TLB/hash invariants);
  annotations plus SIGTRAP are enough and keep the target read-only.
- **Full `.debug_info` expression evaluation.** A project of its own with no consumer in
  scope; the five monitor commands cover the workflow that motivated the feature.

## Consequences
- `simctl debug gdb` is usable with symbol names and source lines without extra client setup;
  the feature is opt-in only through the existing `debug gdb` path (`run`/`boot`/`timing` do
  not parse ELF symbols).
- A malformed ELF passed explicitly via `--symbols` fails closed with exit 2; a target ELF
  with no symbol table still debugs by address, exactly as before.
- `track/FEATURES.md` F-GDB drops the "no ELF/DWARF symbols" limitation and lists what remains
  absent: no variables/types/expressions, no `.debug_info`, no Z1 watchpoints, no memory map.
