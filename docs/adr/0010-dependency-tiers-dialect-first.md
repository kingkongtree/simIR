# 0010 — External dependency tiers and dialect-first extension policy

Date: 2026-12-22. Status: accepted (deferred-plan re-evaluation under the owner's three
constraints: limited/isolated external dependencies, dialect/layered abstraction, borrow
community experience + teaching/exploration).

## Context
The deferred plan (C5-PLATFORM checkpoint, GDB stub, V-track, H, A-track, co-sim C2, other
host fast paths, FFI) had accumulated ad-hoc deferral reasons across cycles and was being
re-litigated milestone by milestone. C6 delivered working precedents (dialect/platform-ir/
devir, vhost leaf, cosim-proto + QEMU chardev probe) whose dependency handling and evidence
bar were not written down as a general rule.

## Decision
1. **External dependency tiers** (derived from the precedents):
   - **Tier 0** — core crates depend on zero third-party crates: std only, plus audited
     `libc` FFI confined to one leaf module (e.g. `vhost::linux`); everything else is a
     typed error (`UnsupportedHost`).
   - **Tier 1** — external binaries are located by env (`scripts/env.sh`) and a missing tool
     skips its gate, never fails the default check: pinned QEMU 11.1.3 oracle, clang/llvm-mc,
     qemu-storage-daemon, gdb client, riscv-tests source package, Spike/Sail, Verilator.
   - **Tier 2** — an optional leaf adapter crate may be adopted only after a probe + ADR
     (candidate A/B evaluation as in ADR 0008/0009); never linked into the canonical core,
     never required by default tests.
   - **Tier 3** — never vendored or linked: Fast Models, LISA, LLVM/MLIR C++ libraries,
     LLVM ORC, SystemC, IREE runtime. Reachable only through wire/socket co-sim adapters or
     text/IR export.
2. **Dialect-first extension template** — every new seam (device model, IR frontend, host
   backend, co-sim adapter, debug stub) is: typed schema + `Verify`/`Render` (text is
   render-only) -> deterministic codec/framing -> fail-closed decode (bounds before
   allocation, trailing bytes refused) -> leaf/cold-bound adapter hiding host I/O -> loopback
   self-compatibility (never capability evidence) -> one real-endpoint probe (env-gated) ->
   per-adapter equivalence gate against the canonical path. No second semantics path; the
   canonical interpreter/native device stays default; no `SIMIR_*` switches; evidence logs
   stay in gitignored `evidence/log/`.
3. **Community references are borrowed as patterns, not code** (GDB RSP, riscv-tests/ACT4/
   RISCOF, RISCV-DV, Spike/Sail, RVFI, Verilator, riscv-formal, QEMU savevm/migration + TCG,
   riscv-opcodes/LLVM MC/MLIR dialect idea, TLM-2.0/AMBA PV/QEMU remote-port/Renode, 16550
   datasheet, IREE HAL/Coral NPU/EQueue).

## Deferred re-ranking
Recorded in `docs/architecture/future-tracks.md` §9.4; trackers carry Tier labels. Tier 1
(now): checkpoint (F-CKPT, incl. the two-sided LR/SC seam I-061), GDB RSP leaf (F-GDB),
V-lite (I-008/F-VERIFY), UART multi-byte parity (I-062). Tier 2: RVFI trace render/compare,
timing/event text dialect export, LLVM MC/riscv-opcodes external cross-check. Tier 3 (one
main line at a time): H track (independent H oracle profile ADR first), A-track
design/reading spike, Verilator/formal. Tier 4 (demand-gated): C2 cosim bridge/adapters,
further devices (I-064/I-057), FFI, further host backends. Tier 5 (explicitly not doing):
linking LLVM ORC/MLIR/SystemC, vendoring Fast Models/LISA, unprofiled DMI/JIT, OOO/live
timing promises, KB embeddings, full-rootfs simIR Linux gate, release/beta packaging.

## Alternatives
- Dependency-first plan (link MLIR/SystemC/LLVM ORC directly): rejected — dual semantics,
  build weight and C++ coupling contradict the zero-dependency core and the teaching goal.
- Ad-hoc per-cycle deferral: rejected — produces repeated stale statuses and scope
  ambiguity; the tier policy makes re-ranking a docs change, not a scope promise.

## Consequences
- Tier 3 items are explicitly closed rather than "deferred" (LISA only with a licensed
  target); Tier 4 items require a concrete scenario ADR before code; Tier 1 items are the
  next doable milestones.
- Every Tier 1/2 milestone ships its own evidence log and updates this ADR's referenced
  trackers; no milestone inherits a capability or performance claim from this policy.
