# 0009 — C6-COSIM: probe-gated cosim-proto dialect and the QEMU chardev adapter probe

Status: implemented (C6-COSIM probe phase, 2026-12-22; ADR 0007 governs the layer rules,
the probe gating policy governs it). Positioning: **schema + self-compatibility + one
real-adapter probe, not a bridge capability claim** — there is still no concrete user
demand for hybrid cosim, so nothing beyond the probe footprint is pre-built.

## Context

The design defines a three-part cosim track: C1 `cosim-proto` (simulator-neutral typed
transactions projected from TLM-2.0 generic payload + AMBA subsets), C2 `cosim` bridge
runtime (transport/session/three sync strategies), C3 thin per-simulator adapters. The
independent review (P0, review) downgraded C6-COSIM to probe mode: loopback only proves
self-compatibility and is not capability evidence; deliver C1 + loopback + **one real
adapter probe** (QEMU socket/chardev or Renode); if the probe fails, cosim leaves C6 with
only an ADR. The C2 full bridge and the three sync strategies are implemented only after
the probe succeeds, as a follow-up milestone — not pre-built for a demand that does not
exist yet.

Host facts pinned for the probe choice: the frozen oracle is QEMU 11.1.3
(`fvp/vendor-rem/upstream-qemu/.../qemu-system-riscv64`, the same binary as every guest
differential); Renode is not installed and has no vendored asset. QEMU's Xilinx
remote-port transaction protocol (libsystemctlm-soc) is not available on riscv `virt`
machines, so a real MMIO-transaction endpoint cannot be probed with the pinned oracle;
the plan explicitly allows the chardev/socket route.

## Decision

- **C1 only in C6:** new `cosim-proto` leaf crate, `#![forbid(unsafe_code)]`, zero external
  crates, sole dependency `dialect` (shared schema conventions). Typed schemas: TLM-2.0
  generic-payload subset (`MmRequest`/`MmResponse` with command/address/data_length/
  byte-enables/AxPROT/correlation id and the standard TLM response statuses, no bursts),
  AMBA APB4 + AXI4-Lite projections (fixed 32-bit, 4-byte aligned, PSLVERR/SLVERR ↔
  `GenericError`), AXI-Stream portal beats (TID/TDATA/TKEEP/TLAST, null beats refused),
  IRQ assert/deassert, clock/reset, sync messages (barrier/quantum/time-sync/delta — the
  C1 schema for the future C2 strategies), capability declarations with fail-closed
  negotiation (feature intersection, min payload bound, sorted non-overlapping windows).
  Deterministic LE binary codec + u32 length framing + read-only render; decode is
  fail-closed (truncated/unknown tag/oversized/schema violation are typed errors, never
  panics). No simulator SDK types, no private transaction protocol.
- **Loopback = self-compatibility only:** an in-process `LoopbackSlave` (one declared RAM
  window, byte-enabled MMIO, portal sink, IRQ/clock/reset/barrier recording) plus a
  default integration session where every hop goes through the framed codec. Docs and
  tests state explicitly that this is NOT external-cosim capability evidence.
- **One real adapter probe: QEMU socket chardev** (Renode rejected: absent). The ignored
  test `cosim-proto/tests/qemu_chardev_probe.rs` spawns the pinned QEMU 11.1.3 oracle with
  the guest UART on `-chardev socket,...,server=on,wait=on -serial chardev:...`; a thin
  adapter (test-local host I/O, safe std `UnixStream`) exchanges a real bidirectional
  payload with a probe guest (`tests/cosim/uart_stream.c`, deliberately outside the
  auto-discovered `tests/guest` differential) and projects both directions through the
  AXI-Stream beat split/join + framed codec. Tool/toolchain missing → skip, not fail.
- **Probe scope is honest:** it proves a live QEMU endpoint speaks the adapter's stream
  transport losslessly (byte stream ↔ typed beats). It does NOT prove MMIO/IRQ transaction
  forwarding to an external simulator — a chardev is a byte stream, and riscv virt has no
  remote-port. That evidence belongs to a later adapter milestone (e.g. an ARM Xilinx
  machine + remote-port, or Renode once a real user asks for it).
- **C2 stays deferred:** probe success unlocks the C2 bridge (transport/session/sync
  strategies, address/DMA/IRQ forwarding) as the next cosim milestone, gated on concrete
  demand plus per-adapter equivalence evidence. No `cosim` runtime crate, no machine/
  fabric/simctl wiring, no CLI surface in C6; `External` routes remain fail-closed
  (`UnsupportedRoute`) exactly as DEVICE-CORE pinned them.

## Alternatives considered

- **Renode probe:** rejected for C6 — not installed, no vendored asset, and adding a whole
  simulator runtime for a probe contradicts the dependency policy; revisit when a user
  scenario names Renode.
- **QEMU remote-port (libsystemctlm-soc) transaction probe:** the strongest real MMIO
  evidence, but the protocol is only wired on Xilinx ARM machines, not the pinned riscv
  virt oracle; switching the oracle machine for a probe would fork the frozen C4/C5
  evidence base. Deferred to a dedicated adapter milestone.
- **Full C2 bridge + three sync strategies now:** rejected in review — pre-building the
  three-layer architecture for a demand with no user evidence; loopback would masquerade
  as capability proof.
- **Private transaction protocol / simulator SDK dependency:** forbidden by the design rules;
  the dialect only projects upstream TLM-2.0/AMBA concepts.

## Consequences

`cosim-proto` is a pure L4 dialect leaf (depends on `dialect` only); core/isa/machine/
fabric/devices/simctl are untouched, default boards/guests/DTB/Linux behaviour unchanged,
and the 37-guest differential never discovers the probe guest. The probe adds one ignored
test (skipped without the toolchain) and one default integration test. Evidence lives in
gitignored `evidence/log/c6-cosim/`; none of it is a release or performance gate. If a
future real-adapter probe fails, the failure clause applies to that adapter milestone;
the C1 dialect remains useful as the typed contract regardless.

## Implementation outcome (2026-12-22)

- Delivered as decided: `cosim-proto` (tlm/amba/msg/codec/stream/loopback modules, 13 UTs),
  `tests/loopback_session.rs` (default integration, framed-codec hops), probe guest
  `tests/cosim/uart_stream.c` and the ignored `qemu_chardev_probe.rs`.
- **Probe PASSED on the first run** against the pinned oracle: QEMU emulator version
  11.1.3; guest→host 64 bytes (16-byte marker `SIMIR-COSIM-v1\r\n` + 48 ramp bytes)
  projected onto 8 portal beats and reassembled losslessly; host→guest 16 reply bytes
  through the same projection, guest CHECKed every byte, streamed `DONE` and exited via
  the sifive_test finisher (QEMU exit 0). Evidence:
  `evidence/log/c6-cosim/qemu-chardev-probe.log` (gitignored).
- No wire-format surprise unlike HOSTACCEL's GET_CONFIG echo rule: the chardev probe is a
  raw byte stream and the framing/projection is entirely ours, so the scripted codec UTs
  and the real exchange agree by construction. The honest limit (stream transport only,
  no MMIO/IRQ forwarding evidence) is recorded above and in docs/FEATURES.md.