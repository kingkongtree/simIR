# 0034 — L1 console-scan gate and checkpoint serialization fast paths

Date: 2026-12-26. Status: accepted and implemented as L1 `default` deterministic host fast
paths. No format, ABI, event, timing or checkpoint-identity change.

## Context
- `BootMachine::run` calls the console-marker scan every dispatch; even when no UART bytes
  arrived it borrowed the output slice and checked the cursor. The profile lists
  scan-on-console-growth as a minor Boot win.
- Checkpoint save built a temporary payload `Vec` and copied it into the final container;
  restore SHA-256 verification showed up in restored-slice profiles (2.1-4.0%). Both are
  host-cost only and must preserve checkpoint bytes and fail-closed behavior exactly.

## Decision
1. `Memory::uart_output_len` (and device-level length accessors) expose the captured UART
   length without materializing the slice. `BootMachine::run` snapshots the length before
   and after each step and calls `scan_new_output` only when the length changed or the
   scan cursor was reset by an external drain; the final scan and marker/forbidden
   tie-break rules are unchanged.
2. `checkpoint::build_checkpoint` validates frame lengths first, allocates the final
   container once, writes section frames directly, computes SHA-256 over the payload slice
   and fills the canonical header in place. `sha256::compress` unrolls the 64 rounds with
   the same schedule and constants. Output bytes, header fields, digest and error mapping
   are unchanged; no format/ABI bump.
3. Verification: existing boot marker/cursor/checkpoint restore tests pin behavior;
   SHA-256 known/streaming vectors and checkpoint tamper/roundtrip tests pin digest and
   container identity; optional `boot_scan_gate_kpis` and `checkpoint_kpis` rows record
   the host cost.

## Alternatives rejected
- **Skipping the final scan or changing marker overlap/tie-break:** would alter boot stop
  semantics; the growth gate keeps the same scan call set and final pass.
- **Caching or omitting checkpoint SHA-256:** would weaken fail-closed corruption checks and
  change the contract; only the serializer allocation and hash implementation are optimized.
- **Compression/chunking or a new checkpoint format:** explicitly out of scope.

## Consequences
- Boot idle steps avoid a per-step output-slice borrow; checkpoint save/restore keep
  byte-identical containers with lower host cost.
- Optional rows are recorded in [kpis.md](../performance/kpis.md) and
  [baseline.md](../performance/baseline.md); no CLI or configuration change.
