# fabric — deterministic QEMU `virt` devices for C5-BOOT

`fabric` is a std-only crate (no dependencies, no `unsafe`, no environment/files/host clock)
with the memory-mapped devices required to boot real OpenSBI v1.9 + Linux 6.6 on a single-hart
QEMU `virt` board. It models device state and register semantics only; the machine crate owns
address routing, bus/BusError mapping, clock stepping and combining IRQ lines with `mip`.
Addresses, sizes, timebase and IRQ numbers match the frozen oracle DTB
(`evidence/log/c5-boot/qemu-virt.dts`).

| Device | Base | Size | IRQ outputs |
|---|---|---|---|
| `Aclint` (MSWI + MTIMER) | `0x0200_0000` | `0x1_0000` | `msip()`, `mtip()` (mip.MSIP/MTIP) |
| `Plic` | `0x0c00_0000` | `0x60_0000` | `meip()`, `seip()` (contexts 0/1) |
| `Uart8250` | `0x1000_0000` | `0x100` | `irq()` → PLIC source 10 |
| `GoldfishRtc` | `0x0010_1000` | `0x1000` | `irq()` → PLIC source 11 |

`fabric::qemu_virt` exposes the constants (`ACLINT_BASE/SIZE`, `TIMEBASE_HZ = 10 MHz`,
`NS_PER_TICK = 100`, `PLIC_BASE/SIZE/NDEV = 95`, `UART_BASE/SIZE/IRQ = 10`,
`RTC_BASE/SIZE/IRQ = 11`). Every device also has a `qemu_virt()` constructor.

## API

```rust
pub enum FabricError {
    Unmapped { addr: u64 },                         // access range outside the device window
    BadAccess { addr: u64, width: u32, write: bool }, // unsupported width/register inside the window
}

pub trait Device {
    fn base(&self) -> u64;
    fn size(&self) -> u64;
    fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError>;
    fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError>;
    fn contains(&self, addr: u64) -> bool;        // provided
    fn offset_of(&self, addr: u64) -> Option<u64>; // provided
}
```

`addr` in `FabricError` is the absolute physical address (`base + offset`), so it maps
one-to-one to `hart::BusError`: `Unmapped { addr } → BusError::Unmapped(addr)` and
`BadAccess { addr, width, write } → BusError::BadAccess { addr, width, write }`.

**Reads take `&mut self`** because reads have architectural side effects: PLIC claim, UART RBR
pop, and the RTC TIME_LOW high-word latch. `read`/`write` are also inherent methods on each
device, so importing the trait is optional. Each device also has `base()`, `size()`,
`contains(addr)`, `offset_of(addr)`, `reset()`, and QEMU-virt factory `qemu_virt()`.

| Type | Additional methods |
|---|---|
| `Aclint` | `new(base, size, timebase_hz)`, `tick(ticks)`, `msip()`, `mtip()`, `mtime()`, `mtimecmp()`, `set_mtime(u64)`, `set_mtimecmp(u64)` |
| `Plic` | `new(base, size)` (fixed 95 sources 1..=95, 2 contexts), `set_level(source, bool)`, `claim(ctx) -> u32`, `complete(ctx, source)`, `meip()`, `seip()` |
| `Uart8250` | `new(base, size)`, `output() -> &[u8]`, `take_output() -> Vec<u8>`, `push_rx(u8)`, `push_rx_bytes(&[u8])`, `rx_len()`, `irq()` |
| `GoldfishRtc` | `new(base, size)`, `tick(ns)`, `tick_ticks(ticks)`, `time_ns()`, `alarm_ns()`, `irq()` |

Register offsets and bit names used by the models are public constants in each module
(`aclint::MTIME_OFFSET`, `plic::CLAIM_OFFSET`, `uart8250::IER_THRI`, `goldfish_rtc::ALARM_LOW`, …).

## Device semantics (QEMU oracle parity)

### ACLINT — MSWI + MTIMER
- MSWI at `+0x0000`: 32-bit hart 0 `msip`; only bit 0 matters (set/clear).
- MTIMER at `+0x4000`: 64-bit `mtimecmp` at `+0x4000`, 64-bit `mtime` at `+0xbff8`
  (`MTIMER + 0x7ff8`, matching QEMU `0x0200_bff8` and the CLINT layout used by OpenSBI
  `aclint-mtimer` and by Linux `timer-clint`).
- Accepts 4-byte accesses (MSWI; MTIMER low/high halves) and 8-byte aligned MTIMER accesses,
  like QEMU. `mtime` advances only via `tick(ticks)` (64-bit wrapping); no host clock.
- Reset: `mtime = 0`, `mtimecmp = 0`, `msip = false`, so `mtip()` is **true** at reset
  (QEMU's `mip.MTIP` at reset is set); OpenSBI clears it by writing `-1` to `mtimecmp`.
  `mtip()` is combinational `mtime >= mtimecmp`; a compare at/below `mtime` asserts it
  immediately. Only hart 0 exists; MSWI `+0x4` is unimplemented.

### PLIC — 95 sources, 1 hart, 2 contexts
- Context 0 = hart 0 M-mode (`meip`), context 1 = hart 0 S-mode (`seip`), matching
  `interrupts-extended = <&cpu0 11 &cpu0 9>`. OpenSBI configures both; Linux skips the
  M-mode context and handles S-mode (hwirq 9).
- Standard SiFive/QEMU register map: priority `0x0` (32-bit/source, source 0 reserved),
  pending `0x1000` (3 read-only words; writes ignored), enable `0x2000 + ctx*0x80`
  (3 words/context), threshold `0x200000 + ctx*0x1000`, claim/complete `0x200004 + ctx*0x1000`
  (read claims, write completes). Only 4-byte accesses are accepted.
- **Priority max choice:** priorities and thresholds are full unsigned 32-bit
  (`0..=0xffff_ffff`), compared as `priority > threshold`. QEMU's `virt` PLIC programs 3
  priority bits (0..=7); OpenSBI writes 0 and Linux writes 1 (thresholds 7 then 0), so full
  32-bit values are a superset that behaves identically on the boot path and avoids WARL
  masking.
- **Level gateway:** `pending = level & !claimed`; `claim(ctx)` returns the highest-priority
  pending+enabled source with priority > threshold (lowest source ID wins ties), marks it
  claimed, and drops the lines. `complete(ctx, source)` clears the claim; if the level is
  still high the source re-pends (stronger than QEMU's edge-set pending, and the reason a
  device that has not deasserted its line is never stuck). Claim state is global across
  contexts. `set_level` ignores source 0 and IDs > 95. `meip()`/`seip()` are cached and
  refreshed on every gateway/config change, so sampling them per step is O(1).

### UART8250 — NS16550A
- 8-bit registers 0..=7 only (RBR/THR/DLL, IER/DLM, IIR/FCR, LCR, MCR, LSR, MSR, SCR), with
  DLAB banking and `reg-shift = 0`; 256-byte window. Offsets 8.. are BadAccess.
- TX is instantaneous: LSR.THRE and LSR.TEMT are always set; THR writes append to the
  captured output (`output()`/`take_output()`) instead of a host terminal. Reset:
  LSR=0x60, IIR=0x01, IER=0, LCR=0, MCR=0x08, MSR=0xB0, SCR=0, divider=0x000c (QEMU values).
- IER stores ERBFI/THRI/RLSI/MSI (low nibble); RLSI/MSI have no sources in this model.
  `irq()` is the level for PLIC source 10: RDA when ERBFI and RX data, THRI when THRI
  (THRE always set). IIR reports RDA (0x04) over THRI (0x02) over NO_INT (0x01), with FIFO
  bits 0xC0 when FCR.FE is set. Reading IIR does not clear THRI; Linux's 8250 handler disables
  THRI in IER when its TX buffer empties, and the THRE re-assert probe (IIR must report THRI
  both times) passes.
- RX is a test queue (`push_rx`); RBR pops one byte, LSR.DR reflects a non-empty queue, and
  reading an empty RBR returns 0. No FIFO depth/trigger-level/timeout or line-error model.
- 16550A extras: FCR.FE is reflected in IIR[7:6]; FCR.RFR and FE toggles clear the RX queue.
  MCR loopback maps modem outputs into MSR (Linux's loopback existence test passes if run)
  and routes THR bytes into RX instead of the output buffer. This covers OpenSBI's polling
  console and Linux `8250_of`/`8250_port` probe, console and interrupt-driven TX/RX paths.
  Note: `8250_of` marks the DT device `UPF_FIXED_TYPE` (type = `PORT_16550A`), so Linux
  skips the full autoconfig; the model still passes that sequence if exercised.

### Goldfish RTC
- 32-bit registers: TIME_LOW 0x00, TIME_HIGH 0x04, ALARM_LOW 0x08, ALARM_HIGH 0x0c,
  IRQ_ENABLED 0x10, CLEAR_ALARM 0x14, ALARM_STATUS 0x18, CLEAR_INTERRUPT 0x1c.
- Counter is nanoseconds, starts at 0 (deterministic; unlike QEMU's host wall clock), and
  advances only through `tick(ns)` or `tick_ticks(ticks)` (10 MHz ticks = 100 ns each).
- TIME_LOW read latches the current high word for TIME_HIGH (torn-read guard);
  TIME_LOW/TIME_HIGH writes adjust the counter.
- Alarm follows QEMU: ALARM_LOW write programs and arms the alarm (fires immediately if
  `alarm <= now`); ALARM_HIGH only updates the high word and does not arm; firing clears
  ALARM_STATUS and sets a sticky pending bit; `irq() = pending && IRQ_ENABLED`;
  CLEAR_ALARM disarms without clearing pending; CLEAR_INTERRUPT clears pending. A tick, or
  setting the counter past an armed alarm, fires it when `time >= alarm`.

## Wiring contract for the machine

- Route `[base, base+size)` to each device and map `FabricError` to the hart bus error (the
  absolute `addr` is already included).
- `Aclint::msip()` → `mip.MSIP`; `Aclint::mtip()` → `mip.MTIP`;
  `Plic::meip()` → `mip.MEIP`; `Plic::seip()` → `mip.SEIP` (through `hart::IrqLines` in the
  current integration).
- **PLIC gateway inputs are push-based:** after every UART/RTC access (reads included — an RBR
  pop changes the level) and after every clock tick, call
  `plic.set_level(UART_IRQ, uart.irq())` and `plic.set_level(RTC_IRQ, rtc.irq())`, *before*
  any PLIC claim read. Sampling IRQ lines per step is fine because `meip`/`seip` are cached.
  With push updates, claim → handler clears the UART/RTC level → complete never re-pends; when
  the level is still high at completion (e.g. the 8250 TX buffer is not empty), the source
  re-pends and Linux's claim loop services the next batch, so no source gets stuck.
- Clock policy: advance ACLINT by `ticks` and RTC by `ticks * 100 ns` (or call `tick_ticks`)
  once per step attempt; `clock_ticks = 0` freezes both.
- `reset()` on each device restores its QEMU reset values (and clears UART/RTC buffers);
  `Memory::new` starts from reset and syncs PLIC levels.

## Verification

```bash
cd src/rust && source ../../scripts/env.sh
cargo test -p fabric --release          # 64 unit tests (reset, widths, registers, IRQ, boot sequences)
cargo clippy -p fabric --all-targets -- -D warnings
cargo fmt -p fabric -- --check
```

Tests cover reset values, register banking/widths/errors, ACLINT MSIP/timer compare and
OpenSBI-style stop/arm, PLIC priority/enable/threshold/claim/complete/re-pend and the
OpenSBI→Linux configuration sequence, UART TX/RX/IIR/IER/FCR/loopback and OpenSBI/Linux
console + interrupt paths, RTC time latching/alarm/IRQ, cross-device PLIC gateway wiring,
and trait-object routing.

References used while matching the oracle: `evidence/log/c5-boot/qemu-virt.dts`,
OpenSBI v1.9 `lib/utils/{timer,ipi,serial,irqchip}`, Linux 6.6 `8250_port.c`/`8250_of.c`,
`irq-sifive-plic.c`, `rtc-goldfish.c`, `timer-clint.c`, and QEMU 11.1.3
`hw/intc/sifive_plic.c`, `hw/intc/riscv_aclint.c`, `hw/char/serial.c`,
`hw/rtc/goldfish_rtc.c`.
