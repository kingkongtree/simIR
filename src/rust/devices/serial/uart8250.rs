// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! NS16550A-compatible UART at QEMU `virt` `0x1000_0000` (PLIC source 10).
//!
//! The oracle DTB describes `serial@10000000` (`ns16550a`, 256-byte window, no
//! `reg-shift`/`reg-io-width`, `clock-frequency` 3,686,400 Hz, `interrupts = <10>`).
//! OpenSBI drives it with its `uart8250` polling console (byte accesses, 8N1, 115200 baud);
//! Linux drives it with `8250_of` + `8250_port` (byte accesses) and its 8250 console.
//!
//! # Register map
//!
//! | Offset | Read (DLAB=0) | Write (DLAB=0) | Read (DLAB=1) | Write (DLAB=1) |
//! |---|---|---|---|---|
//! | 0 | RBR | THR | DLL | DLL |
//! | 1 | IER | IER | DLM | DLM |
//! | 2 | IIR | FCR | IIR | FCR |
//! | 3 | LCR | LCR | LCR | LCR |
//! | 4 | MCR | MCR | MCR | MCR |
//! | 5 | LSR | ignored | LSR | ignored |
//! | 6 | MSR | ignored | MSR | ignored |
//! | 7 | SCR | SCR | SCR | SCR |
//!
//! # Multi-byte access parity (I-062, QEMU 11.1.3 `serial-mm`)
//!
//! QEMU's `serial_mm_ops` accepts 1/2/4/8-byte accesses over the 8-byte register region
//! and ignores the access size: `serial_mm_read` returns the single register at the access
//! offset (zero-extended) and `serial_mm_write` stores `value & 0xff` into that register.
//! QEMU's MMIO helper splits a misaligned access into naturally aligned pieces (largest
//! power-of-two fitting both the remaining size and the current offset, capped at 8) and
//! calls the register read/write once per piece at the piece's first offset; bytes after
//! the first inside a piece read as zero and are dropped on writes. Any piece starting at
//! or past offset 8 is outside the region and faults. `read`/`peek`/`write` reproduce
//! that piece walk, including partial side effects before a later piece faults (for
//! example `sh` at offset 7 writes SCR and then faults). TX is instantaneous (LSR.THRE
//! and LSR.TEMT are always set) and bytes written to THR are appended to an in-memory
//! output buffer ([`Uart8250::output`] / [`Uart8250::take_output`]) instead of going to a
//! host terminal. RX is an optional test queue ([`Uart8250::push_rx`]); RBR pops one byte
//! and LSR.DR reflects a non-empty queue. Both buffers are bounded ([`MAX_TX_CAPTURE`],
//! [`MAX_RX_QUEUE`]): once full, further bytes are dropped while earlier bytes stay, so a
//! guest cannot grow host memory without bound.
//!
//! # Interrupts
//!
//! [`Uart8250::irq`] is the level presented to PLIC source 10 and IIR reports the highest
//! priority cause:
//! - RDA (IIR id 0x04) when IER.ERBFI is set and the RX queue is non-empty;
//! - THRI (IIR id 0x02) when IER.THRI is set (THRE is always set, so the transmit holding
//!   register is always ready);
//! - no interrupt (IIR 0x01) otherwise.
//!
//! Reading IIR does not clear THRI: the interrupt is the level `IER.THRI & LSR.THRE`, so the
//! 8250 handler disables THRI in IER when its TX buffer empties (and Linux's THRE re-assert
//! probe, which toggles IER.THRI and expects IIR to report THRI both times, passes). IER is
//! writable on its low nibble (ERBFI/THRI/RLSI/MSI); RLSI and MSI are stored but have no
//! sources in this model (no line-status errors, no modem deltas).
//!
//! # 16550A extras used by Linux probe / console
//!
//! - FCR bit 0 (FIFO enable) is stored and reflected in IIR bits 7:6 (0xC0), as a real 16550A
//!   does; FCR bit 1 (RX reset) and toggling FE clear the RX test queue. There is no FIFO
//!   depth limit or trigger-level/timeout interrupt (RX is serviced immediately on DR).
//! - MCR is stored (5 bits). Loopback (MCR bit 4) maps modem outputs to MSR exactly like a
//!   16550A (so Linux's existence loopback test passes if it runs) and loops THR bytes into
//!   the RX queue instead of the output buffer. Outside loopback, MSR reports DCD|DSR|CTS
//!   asserted with no delta bits.
//! - Reset values follow QEMU: LSR = THRE|TEMT (0x60), IIR = 0x01, IER = 0, LCR = 0,
//!   MCR = OUT2 (0x08), MSR = DCD|DSR|CTS (0xB0), SCR = 0, divider = 0x000c (DLL=0x0c,
//!   DLM=0). [`Uart8250::reset`] also clears the RX queue and captured TX output.

use fabric::{ByteBackend, BytePort, CaptureHandle, Device, FabricError, NullBackend, Window};

use crate::codec::{DeviceStateError, StateDecoder};
use crate::virt;
pub use fabric::{MAX_RX_QUEUE, MAX_TX_CAPTURE};

/// Receive Buffer Register (read, DLAB=0); offset 0.
pub const RBR: u64 = 0;
/// Transmit Holding Register (write, DLAB=0); offset 0.
pub const THR: u64 = 0;
/// Divisor Latch Low (read/write, DLAB=1); offset 0.
pub const DLL: u64 = 0;
/// Interrupt Enable Register (DLAB=0); offset 1.
pub const IER: u64 = 1;
/// Divisor Latch High (DLAB=1); offset 1.
pub const DLM: u64 = 1;
/// Interrupt Identification Register (read); offset 2.
pub const IIR: u64 = 2;
/// FIFO Control Register (write); offset 2.
pub const FCR: u64 = 2;
/// Line Control Register; offset 3.
pub const LCR: u64 = 3;
/// Modem Control Register; offset 4.
pub const MCR: u64 = 4;
/// Line Status Register (read); offset 5.
pub const LSR: u64 = 5;
/// Modem Status Register (read); offset 6.
pub const MSR: u64 = 6;
/// Scratch Register; offset 7.
pub const SCR: u64 = 7;

/// IER: enable received-data-available interrupt.
pub const IER_ERBFI: u8 = 0x01;
/// IER: enable transmitter-holding-register-empty interrupt.
pub const IER_THRI: u8 = 0x02;
/// IER: enable receiver line-status interrupt (stored; no error sources modeled).
pub const IER_RLSI: u8 = 0x04;
/// IER: enable modem-status interrupt (stored; no delta sources modeled).
pub const IER_MSI: u8 = 0x08;

/// IIR: no interrupt pending.
pub const IIR_NO_INT: u8 = 0x01;
/// IIR interrupt ID: transmitter holding register empty (THRI).
pub const IIR_THRI: u8 = 0x02;
/// IIR interrupt ID: receiver data available (RDA).
pub const IIR_RDA: u8 = 0x04;
/// IIR bits 7:6 when the FIFO is enabled (16550A identification).
pub const IIR_FIFO_ENABLED: u8 = 0xc0;

/// LSR: receiver data ready.
pub const LSR_DR: u8 = 0x01;
/// LSR: transmitter holding register empty.
pub const LSR_THRE: u8 = 0x20;
/// LSR: transmitter empty (shift register + holding register).
pub const LSR_TEMT: u8 = 0x40;

/// LCR: divisor latch access bit.
pub const LCR_DLAB: u8 = 0x80;

/// FCR: enable FIFOs.
pub const FCR_FE: u8 = 0x01;
/// FCR: clear receive FIFO (self-clearing; clears the RX queue here).
pub const FCR_RFR: u8 = 0x02;
/// FCR: clear transmit FIFO (self-clearing; TX is always empty here).
pub const FCR_XFR: u8 = 0x04;

/// MCR: loopback mode (TX loops into RX; modem outputs map into MSR).
pub const MCR_LOOP: u8 = 0x10;

/// MSR: data carrier detect.
pub const MSR_DCD: u8 = 0x80;
/// MSR: ring indicator.
pub const MSR_RI: u8 = 0x40;
/// MSR: data set ready.
pub const MSR_DSR: u8 = 0x20;
/// MSR: clear to send.
pub const MSR_CTS: u8 = 0x10;

/// FCR bits that stick (FE, DMA mode, RX trigger level); RFR/XFR self-clear.
const FCR_STICKY: u8 = 0xc9;
/// IER bits that can be stored (ERBFI/THRI/RLSI/MSI).
const IER_MASK: u8 = 0x0f;
/// Reset divider latch value (9600 baud at 1.8432 MHz, as QEMU resets it).
const RESET_DLL: u8 = 0x0c;
/// Reset MCR: OUT2 asserted (QEMU reset value).
const RESET_MCR: u8 = 0x08;

/// QEMU 11.1.3 `int_ld_mmio_beN`/`int_st_mmio_leN` piece size: the largest power of two
/// up to 8 that divides both the remaining size and the current address (`ctz(size |
/// addr | 8)`). Pieces are naturally aligned, so a piece starting below the 8-byte register
/// region always ends at or before offset 8.
fn piece_size(offset: u64, remaining: u32) -> u32 {
    let low = (offset as u32) & 0x7;
    let bits = (remaining | low | 8).trailing_zeros().min(3);
    1u32 << bits
}

/// NS16550A UART with captured TX output and a test-oriented RX queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uart8250 {
    window: Window,
    dll: u8,
    dlm: u8,
    ier: u8,
    fcr: u8,
    lcr: u8,
    mcr: u8,
    scr: u8,
    backend: BytePort,
}

impl Uart8250 {
    /// Build a UART8250 in `[base, base + size)` with QEMU reset values.
    ///
    /// The standard QEMU-virt device is `Uart8250::new(0x1000_0000, 0x100)`, or
    /// [`Uart8250::virt`].
    pub fn new(base: u64, size: u64) -> Self {
        Self::with_backend(base, size, BytePort::default())
    }

    /// Build a UART with a backend selected once during board binding.
    pub fn with_backend(base: u64, size: u64, backend: BytePort) -> Self {
        let mut uart = Self {
            window: Window::new(base, size),
            dll: 0,
            dlm: 0,
            ier: 0,
            fcr: 0,
            lcr: 0,
            mcr: 0,
            scr: 0,
            backend,
        };
        uart.reset();
        uart
    }

    /// QEMU `virt` UART8250: base `0x1000_0000`, size `0x100`, PLIC source 10.
    pub fn virt() -> Self {
        Self::new(virt::UART_BASE, virt::UART_SIZE)
    }

    /// Absolute base address of the device window.
    pub const fn base(&self) -> u64 {
        self.window.base()
    }

    /// Size in bytes of the device window.
    pub const fn size(&self) -> u64 {
        self.window.size()
    }

    /// True when `addr` lies inside the device window.
    pub fn contains(&self, addr: u64) -> bool {
        self.window.contains(addr)
    }

    /// Offset of `addr` relative to the base, if it lies inside the device window.
    pub fn offset_of(&self, addr: u64) -> Option<u64> {
        self.window.offset_of(addr)
    }

    /// Bytes written to THR since the last [`Uart8250::take_output`] (loopback TX is not
    /// captured; it is routed to RX instead). At most [`MAX_TX_CAPTURE`] bytes are kept.
    pub fn output(&self) -> &[u8] {
        self.backend.output()
    }

    /// Take the captured TX bytes, leaving the output buffer empty.
    pub fn take_output(&mut self) -> Vec<u8> {
        self.backend.take_output()
    }

    /// Queue one byte for RBR reads (test/console-input helper); dropped when the RX queue
    /// is full ([`MAX_RX_QUEUE`]). Sets LSR.DR and, when IER.ERBFI is set, raises
    /// [`Uart8250::irq`].
    pub fn push_rx(&mut self, byte: u8) {
        self.push_rx_byte(byte);
    }

    /// Queue several bytes for RBR reads (test/console-input helper); bytes past
    /// [`MAX_RX_QUEUE`] are dropped.
    pub fn push_rx_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.push_rx_byte(byte);
        }
    }

    fn push_rx_byte(&mut self, byte: u8) {
        self.backend.push_rx(byte);
    }

    fn capture_tx(&mut self, byte: u8) {
        self.backend.write_tx(byte);
    }

    /// Number of bytes waiting in the RX queue.
    pub fn rx_len(&self) -> usize {
        self.backend.rx_pending()
    }

    /// Interrupt level for PLIC source 10: THRI when IER.THRI is set and THRE is ready, or
    /// RDA when IER.ERBFI is set and RX data is available.
    pub fn irq(&self) -> bool {
        self.ier & IER_THRI != 0 || (self.ier & IER_ERBFI != 0 && self.rx_ready())
    }

    /// Restore QEMU reset state: registers, RX queue and captured TX output are cleared. The
    /// window is unchanged.
    pub fn reset(&mut self) {
        self.dll = RESET_DLL;
        self.dlm = 0;
        self.ier = 0;
        self.fcr = 0;
        self.lcr = 0;
        self.mcr = RESET_MCR;
        self.scr = 0;
        self.backend.clear();
    }

    /// Canonical checkpoint state (ADR 0011): registers plus bounded RX/TX byte snapshots.
    /// The backend kind must match the target shape on restore.
    pub fn encode_state(&self, out: &mut Vec<u8>) -> Result<(), DeviceStateError> {
        out.extend_from_slice(&[
            self.dll, self.dlm, self.ier, self.fcr, self.lcr, self.mcr, self.scr,
        ]);
        match &self.backend {
            BytePort::Null(_) => out.push(0),
            BytePort::Capture(handle) => {
                out.push(1);
                let rx = handle.rx_bytes();
                let tx = handle.tx_bytes();
                out.extend_from_slice(&(rx.len() as u32).to_le_bytes());
                out.extend_from_slice(&rx);
                out.extend_from_slice(&(tx.len() as u32).to_le_bytes());
                out.extend_from_slice(tx);
            }
        }
        Ok(())
    }

    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceStateError> {
        let mut decoder = StateDecoder::new(bytes);
        let dll = decoder.u8()?;
        let dlm = decoder.u8()?;
        let ier = decoder.u8()?;
        let fcr = decoder.u8()?;
        let lcr = decoder.u8()?;
        let mcr = decoder.u8()?;
        let scr = decoder.u8()?;
        let backend_tag = decoder.u8()?;
        let backend = match (backend_tag, &self.backend) {
            (0, BytePort::Null(_)) => BytePort::Null(NullBackend),
            (1, BytePort::Capture(_)) => {
                let rx_len = decoder.u32()? as usize;
                if rx_len > MAX_RX_QUEUE {
                    return Err(DeviceStateError::OutOfRange {
                        field: "uart.rx",
                        value: rx_len as u64,
                    });
                }
                let rx = decoder.bytes(rx_len)?;
                let tx_len = decoder.u32()? as usize;
                if tx_len > MAX_TX_CAPTURE {
                    return Err(DeviceStateError::OutOfRange {
                        field: "uart.tx",
                        value: tx_len as u64,
                    });
                }
                let tx = decoder.bytes(tx_len)?;
                let capture = CaptureHandle::from_bytes(rx, tx)
                    .map_err(|_| DeviceStateError::Invalid("uart capture"))?;
                BytePort::Capture(capture)
            }
            (0, BytePort::Capture(_)) | (1, BytePort::Null(_)) => {
                return Err(DeviceStateError::ShapeMismatch("uart backend"));
            }
            (tag, _) => {
                return Err(DeviceStateError::BadTag {
                    field: "uart.backend",
                    value: u64::from(tag),
                });
            }
        };
        decoder.finish()?;
        if ier & !IER_MASK != 0 {
            return Err(DeviceStateError::Invalid("uart ier"));
        }
        if fcr & !FCR_STICKY != 0 {
            return Err(DeviceStateError::Invalid("uart fcr"));
        }
        if mcr & !0x1f != 0 {
            return Err(DeviceStateError::Invalid("uart mcr"));
        }
        self.dll = dll;
        self.dlm = dlm;
        self.ier = ier;
        self.fcr = fcr;
        self.lcr = lcr;
        self.mcr = mcr;
        self.scr = scr;
        self.backend = backend;
        Ok(())
    }

    fn dlab(&self) -> bool {
        self.lcr & LCR_DLAB != 0
    }

    fn fifo_enabled(&self) -> bool {
        self.fcr & FCR_FE != 0
    }

    fn rx_ready(&self) -> bool {
        self.backend.rx_pending() != 0
    }

    fn lsr_value(&self) -> u8 {
        // Transmit is instantaneous: THRE and TEMT are always set. No error bits are modeled.
        let mut lsr = LSR_THRE | LSR_TEMT;
        if self.rx_ready() {
            lsr |= LSR_DR;
        }
        lsr
    }

    fn iir_value(&self) -> u8 {
        let id = if self.ier & IER_ERBFI != 0 && self.rx_ready() {
            IIR_RDA
        } else if self.ier & IER_THRI != 0 {
            IIR_THRI
        } else {
            IIR_NO_INT
        };
        let fifo = if self.fifo_enabled() {
            IIR_FIFO_ENABLED
        } else {
            0
        };
        id | fifo
    }

    fn msr_value(&self) -> u8 {
        if self.mcr & MCR_LOOP != 0 {
            // Loopback: OUT2->DCD, OUT1->RI, RTS->CTS, DTR->DSR (QEMU serial model).
            ((self.mcr & 0x0c) << 4) | ((self.mcr & 0x02) << 3) | ((self.mcr & 0x01) << 5)
        } else {
            // DCD, DSR and CTS asserted; no delta bits (0x0f).
            MSR_DCD | MSR_DSR | MSR_CTS
        }
    }

    /// Side-effect-free peek with the same register map, piece walk and errors as
    /// [`Uart8250::read`].
    ///
    /// RBR (offset 0, DLAB=0) does **not** pop the RX queue: the backend has no non-destructive
    /// head accessor and a debugger probe must not consume guest input, so this returns 0.
    /// All other registers are pure field/line reads.
    pub fn peek(&self, offset: u64, width: u32) -> Result<u64, FabricError> {
        self.window.check(offset, width)?;
        if !matches!(width, 1 | 2 | 4 | 8) {
            return Err(self.window.bad(offset, width, false));
        }
        let mut cur = offset;
        let mut remaining = width;
        let mut value = 0u64;
        while remaining > 0 {
            let Some(byte) = self.peek_register(cur) else {
                return Err(self.window.bad(offset, width, false));
            };
            value |= u64::from(byte) << (8 * (cur - offset));
            let size = piece_size(cur, remaining);
            cur += u64::from(size);
            remaining -= size;
        }
        Ok(value)
    }

    /// Read at `offset` relative to the base with QEMU `serial-mm` width/lane parity.
    ///
    /// Reading RBR (offset 0, DLAB=0) pops one RX byte or returns 0 when the queue is empty.
    /// Reading IIR (offset 2) returns the current interrupt identification with the FIFO
    /// enable bits in 7:6; it has no side effects (THRI is level-based). A wide access
    /// returns only the register byte at each split piece's first offset; out-of-range
    /// pieces fail with [`FabricError::BadAccess`] after earlier pieces took effect.
    pub fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        self.window.check(offset, width)?;
        if !matches!(width, 1 | 2 | 4 | 8) {
            return Err(self.window.bad(offset, width, false));
        }
        let mut cur = offset;
        let mut remaining = width;
        let mut value = 0u64;
        while remaining > 0 {
            let Some(byte) = self.read_register(cur) else {
                return Err(self.window.bad(offset, width, false));
            };
            value |= u64::from(byte) << (8 * (cur - offset));
            let size = piece_size(cur, remaining);
            cur += u64::from(size);
            remaining -= size;
        }
        Ok(value)
    }

    /// Write at `offset` relative to the base with QEMU `serial-mm` width/lane parity.
    ///
    /// With DLAB=0, a THR write appends the byte to [`Uart8250::output`] (or to the RX queue
    /// in loopback mode). Writes to LSR/MSR are ignored like the read-only registers they
    /// are. A wide write stores only the byte of `value` at each split piece's first offset
    /// into that register (other bytes of the piece are dropped); an out-of-range piece
    /// returns [`FabricError::BadAccess`] after earlier pieces took effect.
    pub fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        self.window.check(offset, width)?;
        if !matches!(width, 1 | 2 | 4 | 8) {
            return Err(self.window.bad(offset, width, true));
        }
        let mut cur = offset;
        let mut remaining = width;
        while remaining > 0 {
            let lane = ((value >> (8 * (cur - offset))) & 0xff) as u8;
            if !self.write_register(cur, lane) {
                return Err(self.window.bad(offset, width, true));
            }
            let size = piece_size(cur, remaining);
            cur += u64::from(size);
            remaining -= size;
        }
        Ok(())
    }

    fn peek_register(&self, offset: u64) -> Option<u8> {
        Some(match offset {
            RBR => {
                if self.dlab() {
                    self.dll
                } else {
                    0
                }
            }
            IER => {
                if self.dlab() {
                    self.dlm
                } else {
                    self.ier
                }
            }
            IIR => self.iir_value(),
            LCR => self.lcr,
            MCR => self.mcr,
            LSR => self.lsr_value(),
            MSR => self.msr_value(),
            SCR => self.scr,
            _ => return None,
        })
    }

    fn read_register(&mut self, offset: u64) -> Option<u8> {
        Some(match offset {
            RBR => {
                if self.dlab() {
                    self.dll
                } else {
                    self.backend.read_rx().unwrap_or(0)
                }
            }
            IER => {
                if self.dlab() {
                    self.dlm
                } else {
                    self.ier
                }
            }
            IIR => self.iir_value(),
            LCR => self.lcr,
            MCR => self.mcr,
            LSR => self.lsr_value(),
            MSR => self.msr_value(),
            SCR => self.scr,
            _ => return None,
        })
    }

    fn write_register(&mut self, offset: u64, value: u8) -> bool {
        match offset {
            THR => {
                if self.dlab() {
                    self.dll = value;
                } else if self.mcr & MCR_LOOP != 0 {
                    self.push_rx_byte(value);
                } else {
                    self.capture_tx(value);
                }
            }
            IER => {
                if self.dlab() {
                    self.dlm = value;
                } else {
                    self.ier = value & IER_MASK;
                }
            }
            FCR => {
                let mut fcr = value;
                // QEMU: toggling FE forces both FIFO resets; RX reset clears the RX queue.
                if (fcr ^ self.fcr) & FCR_FE != 0 {
                    fcr |= FCR_RFR | FCR_XFR;
                }
                if fcr & FCR_RFR != 0 {
                    self.backend.clear_rx();
                }
                self.fcr = fcr & FCR_STICKY;
            }
            LCR => self.lcr = value,
            MCR => self.mcr = value & 0x1f,
            // LSR and MSR are read-only; hardware ignores writes.
            LSR | MSR => {}
            SCR => self.scr = value,
            _ => return false,
        }
        true
    }
}

impl Device for Uart8250 {
    fn base(&self) -> u64 {
        self.window.base()
    }

    fn size(&self) -> u64 {
        self.window.size()
    }

    fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        Uart8250::read(self, offset, width)
    }

    fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        Uart8250::write(self, offset, width, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::virt;

    const BASE: u64 = virt::UART_BASE;

    fn dev() -> Uart8250 {
        Uart8250::virt()
    }

    fn wr(d: &mut Uart8250, offset: u64, value: u8) {
        d.write(offset, 1, u64::from(value)).unwrap();
    }

    fn rd(d: &mut Uart8250, offset: u64) -> u8 {
        d.read(offset, 1).unwrap() as u8
    }

    fn set_dlab(d: &mut Uart8250, dlab: bool) {
        let lcr = rd(d, LCR);
        wr(
            d,
            LCR,
            if dlab {
                lcr | LCR_DLAB
            } else {
                lcr & !LCR_DLAB
            },
        );
    }

    fn bad(offset: u64, width: u32, write: bool) -> FabricError {
        FabricError::BadAccess {
            addr: BASE + offset,
            width,
            write,
        }
    }

    #[test]
    fn reset_state_matches_qemu_16550a() {
        let mut d = dev();
        assert_eq!(d.base(), BASE);
        assert_eq!(d.size(), virt::UART_SIZE);
        assert_eq!(d.output(), b"");
        assert_eq!(d.rx_len(), 0);
        assert!(!d.irq());
        assert_eq!(rd(&mut d, IER), 0);
        assert_eq!(rd(&mut d, IIR), IIR_NO_INT);
        assert_eq!(rd(&mut d, LCR), 0);
        assert_eq!(rd(&mut d, MCR), RESET_MCR);
        assert_eq!(rd(&mut d, LSR), LSR_THRE | LSR_TEMT);
        assert_eq!(rd(&mut d, MSR), MSR_DCD | MSR_DSR | MSR_CTS);
        assert_eq!(rd(&mut d, SCR), 0);
        assert_eq!(rd(&mut d, RBR), 0, "empty RBR reads 0 without underflow");
        // Reset divider is 0x000c, visible only through the DLAB window.
        set_dlab(&mut d, true);
        assert_eq!(rd(&mut d, DLL), RESET_DLL);
        assert_eq!(rd(&mut d, DLM), 0);
        set_dlab(&mut d, false);
        assert!(d.contains(BASE));
        assert!(d.contains(BASE + virt::UART_SIZE - 1));
        assert!(!d.contains(BASE + virt::UART_SIZE));
        assert_eq!(d.offset_of(BASE + SCR), Some(SCR));
    }

    #[test]
    fn scratch_lcr_mcr_and_dlab_banking() {
        let mut d = dev();
        // SCR is a plain 8-bit read/write register.
        wr(&mut d, SCR, 0xa5);
        assert_eq!(rd(&mut d, SCR), 0xa5);
        wr(&mut d, SCR, 0x5a);
        assert_eq!(rd(&mut d, SCR), 0x5a);
        // LCR is fully readable; MCR keeps its low 5 bits (QEMU mask 0x1f).
        wr(&mut d, LCR, 0x03);
        assert_eq!(rd(&mut d, LCR), 0x03);
        wr(&mut d, MCR, 0xff);
        assert_eq!(rd(&mut d, MCR), 0x1f);
        wr(&mut d, MCR, 0x00);
        assert_eq!(rd(&mut d, MCR), 0);
        // DLAB=1 banks DLL/DLM onto offsets 0/1 and hides RBR/THR and IER.
        set_dlab(&mut d, true);
        wr(&mut d, DLL, 0x34);
        wr(&mut d, DLM, 0x12);
        assert_eq!(rd(&mut d, DLL), 0x34);
        assert_eq!(rd(&mut d, DLM), 0x12);
        // Writing offset 0 with DLAB=1 changes DLL, not the TX output.
        wr(&mut d, THR, 0x99);
        assert_eq!(rd(&mut d, DLL), 0x99);
        assert_eq!(d.output(), b"");
        // Writing offset 1 with DLAB=1 changes DLM, not IER.
        wr(&mut d, IER, 0xaa);
        assert_eq!(rd(&mut d, DLM), 0xaa);
        set_dlab(&mut d, false);
        assert_eq!(rd(&mut d, IER), 0);
        assert_eq!(rd(&mut d, RBR), 0);
        // DLAB off: THR writes go to the output; DLL/DLM keep their values.
        wr(&mut d, THR, b'A');
        assert_eq!(d.output(), b"A");
        set_dlab(&mut d, true);
        assert_eq!(rd(&mut d, DLL), 0x99);
        assert_eq!(rd(&mut d, DLM), 0xaa);
        // LCR accepts all bits (e.g. Linux's 0xbf config mode).
        set_dlab(&mut d, false);
        wr(&mut d, LCR, 0xbf);
        assert_eq!(rd(&mut d, LCR), 0xbf);
    }

    #[test]
    fn tx_output_appends_and_is_taken() {
        let mut d = dev();
        for byte in b"hello\n" {
            wr(&mut d, THR, *byte);
        }
        assert_eq!(d.output(), b"hello\n");
        // THRE/TEMT stay ready across writes; LSR.DR is clear without RX data.
        assert_eq!(rd(&mut d, LSR), LSR_THRE | LSR_TEMT);
        let first = d.take_output();
        assert_eq!(first, b"hello\n");
        assert_eq!(d.output(), b"");
        assert!(d.take_output().is_empty());
        wr(&mut d, THR, b'!');
        assert_eq!(d.output(), b"!");
        // Other register writes must not leak into the TX stream.
        wr(&mut d, IER, IER_THRI);
        wr(&mut d, FCR, FCR_FE);
        wr(&mut d, SCR, 0x42);
        assert_eq!(d.output(), b"!");
    }

    #[test]
    fn ier_is_nibble_masked_and_iir_reports_no_interrupt() {
        let mut d = dev();
        wr(&mut d, IER, 0xff);
        assert_eq!(rd(&mut d, IER), 0x0f);
        wr(&mut d, IER, 0x00);
        assert_eq!(rd(&mut d, IER), 0);
        // No RX data and no THRI -> no interrupt; RLSI/MSI have no sources in this model.
        for ier in [0x00, IER_RLSI, IER_MSI, IER_RLSI | IER_MSI] {
            wr(&mut d, IER, ier);
            assert_eq!(rd(&mut d, IIR), IIR_NO_INT);
            assert!(!d.irq());
        }
        wr(&mut d, IER, 0);
    }

    #[test]
    fn thri_irq_and_iir_follow_ier() {
        let mut d = dev();
        wr(&mut d, IER, IER_THRI);
        assert_eq!(rd(&mut d, IIR), IIR_THRI);
        assert!(d.irq());
        // With FIFO enabled the top bits identify a 16550A.
        wr(&mut d, FCR, FCR_FE);
        assert_eq!(rd(&mut d, IIR), IIR_FIFO_ENABLED | IIR_THRI);
        assert!(d.irq());
        wr(&mut d, IER, 0);
        assert_eq!(rd(&mut d, IIR), IIR_FIFO_ENABLED | IIR_NO_INT);
        assert!(!d.irq());
        wr(&mut d, FCR, 0);
        assert_eq!(rd(&mut d, IIR), IIR_NO_INT);
        // ERBFI alone with empty RX does not raise an interrupt.
        wr(&mut d, IER, IER_ERBFI);
        assert_eq!(rd(&mut d, IIR), IIR_NO_INT);
        assert!(!d.irq());
        wr(&mut d, IER, 0);
    }

    #[test]
    fn rda_has_priority_over_thri_and_rbr_pops_rx() {
        let mut d = dev();
        d.push_rx_bytes(b"AB");
        assert_eq!(d.rx_len(), 2);
        assert_eq!(rd(&mut d, LSR), LSR_THRE | LSR_TEMT | LSR_DR);
        // RX data alone does not interrupt unless ERBFI is enabled.
        wr(&mut d, IER, 0);
        assert_eq!(rd(&mut d, IIR), IIR_NO_INT);
        assert!(!d.irq());
        // ERBFI only -> RDA.
        wr(&mut d, IER, IER_ERBFI);
        assert_eq!(rd(&mut d, IIR), IIR_RDA);
        assert!(d.irq());
        // ERBFI|THRI -> RDA wins while RX data is present.
        wr(&mut d, IER, IER_ERBFI | IER_THRI);
        assert_eq!(rd(&mut d, IIR), IIR_RDA);
        assert!(d.irq());
        // Reading RBR pops one byte and keeps DR set until the queue empties.
        assert_eq!(rd(&mut d, RBR), b'A');
        assert_eq!(rd(&mut d, LSR), LSR_THRE | LSR_TEMT | LSR_DR);
        assert_eq!(rd(&mut d, IIR), IIR_RDA);
        assert_eq!(rd(&mut d, RBR), b'B');
        assert_eq!(d.rx_len(), 0);
        assert_eq!(rd(&mut d, LSR), LSR_THRE | LSR_TEMT);
        // With RX empty, THRI becomes the highest-priority cause.
        assert_eq!(rd(&mut d, IIR), IIR_THRI);
        assert!(d.irq());
        // RBR reads on an empty queue return 0 and keep DR clear.
        assert_eq!(rd(&mut d, RBR), 0);
        assert_eq!(rd(&mut d, RBR), 0);
        assert_eq!(rd(&mut d, LSR), LSR_THRE | LSR_TEMT);
        // Clearing THRI drops the interrupt.
        wr(&mut d, IER, 0);
        assert_eq!(rd(&mut d, IIR), IIR_NO_INT);
        assert!(!d.irq());
        // Reading RBR when DLAB=1 reads DLL instead of popping RX.
        d.push_rx(0x7e);
        set_dlab(&mut d, true);
        assert_eq!(rd(&mut d, RBR), RESET_DLL);
        assert_eq!(d.rx_len(), 1);
        set_dlab(&mut d, false);
        assert_eq!(rd(&mut d, RBR), 0x7e);
    }

    #[test]
    fn rx_fifo_clear_and_loopback_helpers() {
        let mut d = dev();
        // FCR.RFR clears the RX test queue; FCR.XFR is a no-op for the always-empty TX side.
        d.push_rx_bytes(b"xyz");
        wr(&mut d, FCR, FCR_RFR);
        assert_eq!(d.rx_len(), 0);
        assert_eq!(rd(&mut d, LSR), LSR_THRE | LSR_TEMT);
        // Toggling FCR.FE forces an RX reset (QEMU behavior).
        d.push_rx_bytes(b"abc");
        wr(&mut d, FCR, FCR_FE);
        assert_eq!(d.rx_len(), 0);
        d.push_rx_bytes(b"def");
        wr(&mut d, FCR, 0);
        assert_eq!(d.rx_len(), 0);
        // With the FIFO enabled, RX data still sets DR immediately (no trigger level modeled).
        wr(&mut d, FCR, FCR_FE | 0x80);
        d.push_rx(b'K');
        assert_eq!(rd(&mut d, LSR) & LSR_DR, LSR_DR);
        assert_eq!(rd(&mut d, IIR) & 0x0f, IIR_NO_INT);
        wr(&mut d, IER, IER_ERBFI);
        assert_eq!(rd(&mut d, IIR), IIR_FIFO_ENABLED | IIR_RDA);
        assert!(d.irq());
        assert_eq!(rd(&mut d, RBR), b'K');
        assert!(!d.irq());
        wr(&mut d, IER, 0);
        wr(&mut d, FCR, 0);
    }

    #[test]
    fn mcr_loopback_maps_msr_and_routes_tx_to_rx() {
        let mut d = dev();
        // Linux's 16550A existence test: MCR = LOOP|OUT2|RTS -> looped DCD|CTS.
        wr(&mut d, MCR, MCR_LOOP | 0x08 | 0x02);
        let status = rd(&mut d, MSR) & (MSR_DCD | MSR_DSR | MSR_CTS);
        assert_eq!(
            status,
            MSR_DCD | MSR_CTS,
            "loopback must present DCD and CTS to the probe"
        );
        // All loopback modem bits: OUT2->DCD, OUT1->RI, RTS->CTS, DTR->DSR.
        wr(&mut d, MCR, MCR_LOOP | 0x0f);
        assert_eq!(rd(&mut d, MSR), MSR_DCD | MSR_RI | MSR_DSR | MSR_CTS);
        // Leaving loopback restores the default asserted modem lines with no deltas.
        wr(&mut d, MCR, 0x00);
        assert_eq!(rd(&mut d, MSR), MSR_DCD | MSR_DSR | MSR_CTS);
        assert_eq!(rd(&mut d, MSR) & 0x0f, 0, "no delta bits");
        // Loopback TX goes to RX, not to the host output buffer.
        wr(&mut d, MCR, MCR_LOOP);
        wr(&mut d, THR, b'Z');
        assert_eq!(d.output(), b"");
        assert_eq!(d.rx_len(), 1);
        assert_eq!(rd(&mut d, LSR) & LSR_DR, LSR_DR);
        assert_eq!(rd(&mut d, RBR), b'Z');
        assert_eq!(d.rx_len(), 0);
    }

    #[test]
    fn irq_matches_iir_no_int_across_ier_and_rx_states() {
        for ier in 0u8..=0x0f {
            for rx in [false, true] {
                let mut d = dev();
                wr(&mut d, IER, ier);
                if rx {
                    d.push_rx(b'Q');
                }
                let iir = rd(&mut d, IIR);
                let expected = (ier & IER_THRI != 0) || (ier & IER_ERBFI != 0 && rx);
                assert_eq!(
                    d.irq(),
                    expected,
                    "ier={ier:#04x} rx={rx} expected irq={expected}"
                );
                assert_eq!(
                    d.irq(),
                    iir & IIR_NO_INT == 0,
                    "IIR and irq() must agree for ier={ier:#04x} rx={rx}"
                );
                let expected_id = if ier & IER_ERBFI != 0 && rx {
                    IIR_RDA
                } else if ier & IER_THRI != 0 {
                    IIR_THRI
                } else {
                    IIR_NO_INT
                };
                assert_eq!(iir, expected_id, "ier={ier:#04x} rx={rx}");
                // Draining RX leaves only the THRI condition, if enabled.
                if rx {
                    assert_eq!(rd(&mut d, RBR), b'Q');
                    assert_eq!(d.irq(), ier & IER_THRI != 0);
                }
            }
        }
    }

    #[test]
    fn open_sbi_uart8250_init_and_polling_console() {
        let mut d = dev();
        // uart8250_device_init: disable interrupts, set divisor, 8N1, FIFO on, MCR off,
        // clear any pending RX, SCR=0.
        wr(&mut d, IER, 0);
        set_dlab(&mut d, true);
        wr(&mut d, DLL, 2);
        wr(&mut d, DLM, 0);
        set_dlab(&mut d, false);
        wr(&mut d, LCR, 0x03);
        wr(&mut d, FCR, 0x01);
        wr(&mut d, MCR, 0x00);
        assert_eq!(rd(&mut d, LSR) & LSR_DR, 0);
        wr(&mut d, SCR, 0x00);

        // Console putc: poll LSR.THRE, then write THR. getc: check DR.
        let text = b"OpenSBI v1.9\n";
        for byte in text {
            assert_ne!(rd(&mut d, LSR) & LSR_THRE, 0);
            wr(&mut d, THR, *byte);
        }
        assert_eq!(d.output(), text);
        assert_eq!(rd(&mut d, LSR) & LSR_DR, 0);
        assert!(!d.irq(), "OpenSBI polling never enables IER");
        // The programmed divisor survived the console traffic.
        set_dlab(&mut d, true);
        assert_eq!(rd(&mut d, DLL), 2);
        assert_eq!(rd(&mut d, DLM), 0);
        set_dlab(&mut d, false);
    }

    #[test]
    fn linux_8250_startup_console_and_interrupt_paths() {
        let mut d = dev();
        // serial8250_clear_fifos: FE, FE|RFR|XFR, then 0.
        wr(&mut d, FCR, FCR_FE);
        wr(&mut d, FCR, FCR_FE | FCR_RFR | FCR_XFR);
        wr(&mut d, FCR, 0);
        // Clear interrupt registers; LSR safety check must not read 0xff.
        let _ = rd(&mut d, LSR);
        let _ = rd(&mut d, RBR);
        let _ = rd(&mut d, IIR);
        let _ = rd(&mut d, MSR);
        assert_ne!(rd(&mut d, LSR), 0xff);

        // THRE-bug probe: enable THRI, read IIR, disable, re-enable, read IIR again. A real
        // 16550A must report THRI both times (no NO_INT bit).
        wr(&mut d, IER, IER_THRI);
        assert_eq!(rd(&mut d, IIR) & IIR_NO_INT, 0);
        wr(&mut d, IER, 0);
        wr(&mut d, IER, IER_THRI);
        assert_eq!(rd(&mut d, IIR) & IIR_NO_INT, 0);
        wr(&mut d, IER, 0);

        // TX-enable probe: TEMT set and IIR not NO_INT while THRI is enabled.
        wr(&mut d, IER, IER_THRI);
        let lsr = rd(&mut d, LSR);
        let iir = rd(&mut d, IIR);
        wr(&mut d, IER, 0);
        assert_ne!(lsr & LSR_TEMT, 0);
        assert_eq!(iir & IIR_NO_INT, 0);

        // set_termios-ish: FIFO on (0x81), 8N1, IER = RLSI|ERBFI (lazy UART startup).
        wr(&mut d, FCR, 0x81);
        wr(&mut d, LCR, 0x03);
        wr(&mut d, IER, IER_RLSI | IER_ERBFI);
        assert!(!d.irq(), "no RX data, THRI off");
        assert_eq!(rd(&mut d, IIR) & 0x0f, IIR_NO_INT);
        assert_eq!(rd(&mut d, IIR) & IIR_FIFO_ENABLED, IIR_FIFO_ENABLED);

        // Console write: save IER, disable interrupts, emit characters, wait for both-empty,
        // restore IER. Linux's FIFO console path writes THR without polling each byte.
        let saved_ier = rd(&mut d, IER);
        wr(&mut d, IER, 0);
        for byte in b"Linux version 6.6\n" {
            wr(&mut d, THR, *byte);
        }
        assert_eq!(rd(&mut d, LSR) & (LSR_THRE | LSR_TEMT), LSR_THRE | LSR_TEMT);
        wr(&mut d, IER, saved_ier);
        assert_eq!(d.output(), b"Linux version 6.6\n");
        assert!(!d.irq(), "restored IER has RLSI|ERBFI only and RX is empty");

        // Interrupt-driven TX: serial8250_start_tx enables THRI -> level high.
        wr(&mut d, IER, IER_THRI);
        assert!(d.irq());
        assert_eq!(rd(&mut d, IIR) & 0x0f, IIR_THRI);
        // serial8250_tx_chars writes the queued bytes; __stop_tx clears THRI.
        wr(&mut d, THR, b'>');
        wr(&mut d, THR, b' ');
        wr(&mut d, IER, 0);
        assert!(!d.irq());
        assert_eq!(d.output(), b"Linux version 6.6\n> ");

        // Interrupt-driven RX: ERBFI|RLSI -> RDA, handler drains RBR, level drops.
        wr(&mut d, IER, IER_RLSI | IER_ERBFI);
        d.push_rx_bytes(b"ok");
        assert!(d.irq());
        assert_eq!(rd(&mut d, IIR), IIR_FIFO_ENABLED | IIR_RDA);
        assert_eq!(rd(&mut d, LSR) & LSR_DR, LSR_DR);
        assert_eq!(rd(&mut d, RBR), b'o');
        assert!(d.irq());
        assert_eq!(rd(&mut d, RBR), b'k');
        assert!(!d.irq(), "RX drained: RDA clears");
        assert_eq!(rd(&mut d, IIR), IIR_FIFO_ENABLED | IIR_NO_INT);
        wr(&mut d, IER, 0);
    }

    #[test]
    fn unsupported_widths_offsets_and_windows_are_rejected() {
        let mut d = dev();
        // QEMU serial-mm accepts 1/2/4/8-byte accesses only; other widths are BadAccess.
        for width in [0u32, 3, 5, 6, 7, 16] {
            assert_eq!(d.read(LSR, width), Err(bad(LSR, width, false)));
            assert_eq!(d.write(THR, width, 1), Err(bad(THR, width, true)));
        }
        // Offsets beyond the 8 registers inside the 256-byte page are unimplemented, and a
        // wide access whose piece walk reaches offset 8 faults (QEMU's 8-byte region end).
        assert_eq!(d.read(8, 1), Err(bad(8, 1, false)));
        assert_eq!(d.write(8, 1, 0), Err(bad(8, 1, true)));
        assert_eq!(d.read(0x20, 1), Err(bad(0x20, 1, false)));
        assert_eq!(d.read(0xff, 1), Err(bad(0xff, 1, false)));
        for (offset, width) in [(4u64, 8u32), (5, 4), (7, 2), (6, 4), (7, 8)] {
            assert_eq!(
                d.read(offset, width),
                Err(bad(offset, width, false)),
                "{offset}/{width}"
            );
        }
        assert_eq!(d.read(0, 8), Ok(0), "8 bytes at offset 0 fit the region");
        // Outside the window is unmapped; a range that crosses the window end is unmapped
        // even when its first byte is inside the page.
        assert_eq!(
            d.read(0x100, 1),
            Err(FabricError::Unmapped { addr: BASE + 0x100 })
        );
        assert_eq!(
            d.read(0xff, 2),
            Err(FabricError::Unmapped { addr: BASE + 0xff })
        );
        assert_eq!(
            d.read(u64::MAX, 1),
            Err(FabricError::Unmapped { addr: u64::MAX })
        );
        // Writes to read-only LSR/MSR are ignored, as on the hardware.
        let lsr = rd(&mut d, LSR);
        let msr = rd(&mut d, MSR);
        wr(&mut d, LSR, 0);
        wr(&mut d, MSR, 0);
        assert_eq!(rd(&mut d, LSR), lsr);
        assert_eq!(rd(&mut d, MSR), msr);
        // Errors carry absolute addresses, including for a custom base/window.
        let custom_base = 0x2000_0000;
        let mut custom = Uart8250::new(custom_base, 4);
        assert!(custom.read(0, 1).is_ok());
        assert_eq!(
            custom.read(LSR, 1),
            Err(FabricError::Unmapped {
                addr: custom_base + LSR
            })
        );
        assert_eq!(
            custom.read(8, 1),
            Err(FabricError::Unmapped {
                addr: custom_base + 8
            })
        );
    }

    #[test]
    fn reset_clears_registers_queues_and_output() {
        let mut d = dev();
        wr(&mut d, LCR, 0x03);
        wr(&mut d, IER, IER_THRI);
        wr(&mut d, FCR, FCR_FE);
        wr(&mut d, MCR, 0x1a);
        wr(&mut d, SCR, 0x77);
        wr(&mut d, THR, b'x');
        d.push_rx(b'y');
        set_dlab(&mut d, true);
        wr(&mut d, DLL, 0x55);
        wr(&mut d, DLM, 0x66);
        set_dlab(&mut d, false);
        assert!(d.irq());
        d.reset();
        assert_eq!(d.output(), b"");
        assert_eq!(d.rx_len(), 0);
        assert!(!d.irq());
        assert_eq!(rd(&mut d, IER), 0);
        assert_eq!(rd(&mut d, IIR), IIR_NO_INT);
        assert_eq!(rd(&mut d, LCR), 0);
        assert_eq!(rd(&mut d, MCR), RESET_MCR);
        assert_eq!(rd(&mut d, LSR), LSR_THRE | LSR_TEMT);
        assert_eq!(rd(&mut d, MSR), MSR_DCD | MSR_DSR | MSR_CTS);
        assert_eq!(rd(&mut d, SCR), 0);
        set_dlab(&mut d, true);
        assert_eq!(rd(&mut d, DLL), RESET_DLL);
        assert_eq!(rd(&mut d, DLM), 0);
        set_dlab(&mut d, false);
        // Window and behaviour after reset are intact.
        assert_eq!(d.base(), BASE);
        assert_eq!(d.size(), virt::UART_SIZE);
        wr(&mut d, THR, b'z');
        assert_eq!(d.output(), b"z");
    }

    #[test]
    fn tx_capture_and_rx_queue_are_bounded() {
        let mut d = dev();
        for i in 0..(MAX_TX_CAPTURE + 8) {
            wr(&mut d, THR, (i % 251) as u8);
        }
        assert_eq!(d.output().len(), MAX_TX_CAPTURE);
        assert_eq!(d.output()[0], 0);
        assert_eq!(
            d.output()[MAX_TX_CAPTURE - 1],
            ((MAX_TX_CAPTURE - 1) % 251) as u8
        );
        // Later bytes are dropped and the kept prefix is unchanged.
        wr(&mut d, THR, 0xff);
        assert_eq!(d.output().len(), MAX_TX_CAPTURE);
        assert_eq!(
            d.output()[MAX_TX_CAPTURE - 1],
            ((MAX_TX_CAPTURE - 1) % 251) as u8
        );

        // push_rx_bytes, push_rx and loopback TX all respect the RX bound.
        let mut rx = dev();
        let burst = vec![7u8; MAX_RX_QUEUE + 8];
        rx.push_rx_bytes(&burst);
        rx.push_rx(9);
        wr(&mut rx, MCR, MCR_LOOP);
        wr(&mut rx, THR, 11);
        assert_eq!(rx.rx_len(), MAX_RX_QUEUE);
        assert_eq!(rd(&mut rx, RBR), 7);
        assert_eq!(rd(&mut rx, RBR), 7);
    }

    #[test]
    fn device_trait_forwards_accesses() {
        let mut d = dev();
        let dev: &mut dyn Device = &mut d;
        assert_eq!(dev.base(), BASE);
        assert_eq!(dev.size(), virt::UART_SIZE);
        assert!(dev.contains(BASE + THR));
        assert_eq!(dev.offset_of(BASE + SCR), Some(SCR));
        dev.write(THR, 1, u64::from(b'Q')).unwrap();
        assert_eq!(dev.read(LSR, 1).unwrap(), u64::from(LSR_THRE | LSR_TEMT));
        assert_eq!(d.output(), b"Q");
    }

    #[test]
    fn peek_does_not_pop_the_rx_queue() {
        let mut d = dev();
        d.push_rx_bytes(b"ab");
        assert_eq!(d.peek(RBR, 1), Ok(0));
        assert_eq!(d.peek(RBR, 1), Ok(0));
        assert_eq!(rd(&mut d, RBR), b'a');
        assert_eq!(d.peek(RBR, 1), Ok(0));
        assert_eq!(rd(&mut d, RBR), b'b');
        assert_eq!(d.peek(IER, 1), Ok(0));
        assert_eq!(d.peek(SCR, 1), Ok(0));
        // Wide peeks follow the same piece walk: offset 0 returns only the RBR byte (0 in
        // peek), and the LSR byte at offset 5 is visible through a 4-byte-aligned read.
        assert_eq!(d.peek(RBR, 2), Ok(0));
        wr(&mut d, LCR, 0x03);
        wr(&mut d, SCR, 0x5a);
        wr(&mut d, MCR, 0x0b);
        assert_eq!(d.peek(4, 4), Ok(0x0b));
        assert_eq!(d.peek(1, 4), Ok(0x0b030100));
        assert_eq!(d.peek(2, 4), Ok(0x000b0001));
        assert_eq!(d.peek(7, 2), Err(bad(7, 2, false)));
    }

    /// T-UART-PARITY (I-062): QEMU 11.1.3 serial-mm multi-byte access semantics, pinned by
    /// the M-mode probe in `evidence/log/a-track/uart-probe/`.
    #[test]
    fn wide_accesses_match_qemu_serial_mm_parity() {
        let mut d = dev();
        wr(&mut d, LCR, 0x03);
        wr(&mut d, SCR, 0x5a);
        wr(&mut d, MCR, 0x0b);
        wr(&mut d, IER, 0);
        wr(&mut d, FCR, 0);

        // Aligned wide reads return only the register byte at the access offset, zero
        // extended; upper bytes are not concatenated from following registers.
        assert_eq!(d.read(4, 4), Ok(0x0b), "lwu@4 -> MCR only");
        assert_eq!(d.read(6, 2), Ok(0xb0), "lhu@6 -> MSR only");
        assert_eq!(d.read(0, 8), Ok(0), "ld@0 -> RBR only, fits 8-byte region");
        assert_eq!(d.read(8, 4), Err(bad(8, 4, false)));
        assert_eq!(d.read(0x40, 4), Err(bad(0x40, 4, false)));

        // Misaligned accesses inside the 8-byte region follow QEMU's aligned-piece split.
        assert_eq!(d.read(1, 2), Ok(0x0100), "lhu@1 pieces 1+1: IER=0, IIR=1");
        assert_eq!(
            d.read(1, 4),
            Ok(0x0b030100),
            "lwu@1 pieces 1+1+1+1: IER, IIR, LCR, MCR"
        );
        assert_eq!(
            d.read(2, 4),
            Ok(0x000b0001),
            "lwu@2 pieces 2+2: IIR byte at 2, MCR byte at 4"
        );
        assert_eq!(
            d.read(5, 4),
            Err(bad(5, 4, false)),
            "lwu@5 crosses offset 8"
        );
        assert_eq!(
            d.read(7, 2),
            Err(bad(7, 2, false)),
            "lhu@7 crosses offset 8"
        );
        assert_eq!(d.read(4, 8), Err(bad(4, 8, false)), "ld@4 crosses offset 8");

        // Wide writes store `value & 0xff` into the register at the piece start; other
        // registers and bytes of the value have no side effects.
        d.write(4, 4, 0xdead_be01).unwrap();
        assert_eq!(d.read(4, 1), Ok(0x01), "sw@4 wrote only MCR");
        assert_eq!(d.read(7, 1), Ok(0x5a), "sw@4 did not touch SCR");
        wr(&mut d, MCR, 0x0b);
        d.write(0, 2, 0x0a42).unwrap();
        assert_eq!(d.output(), b"B", "sh@0 -> THR low byte only");
        assert_eq!(d.read(1, 1), Ok(0), "sh@0 did not touch IER");
        d.write(0, 4, 0x8305_0144).unwrap();
        assert_eq!(d.output(), b"BD", "sw@0 -> THR low byte only");
        assert_eq!(d.read(1, 1), Ok(0));
        assert_eq!(d.read(3, 1), Ok(0x03));
        assert_eq!(d.read(2, 1), Ok(u64::from(IIR_NO_INT)));
        d.write(0, 8, 0x45).unwrap();
        assert_eq!(d.output(), b"BDE", "sd@0 -> THR low byte only");
        assert_eq!(d.read(1, 1), Ok(0));

        // Misaligned write: lwu@2 uses value bytes 0 and 2 at offsets 2 and 4.
        d.write(2, 4, 0x1122_3345).unwrap();
        assert_eq!(d.read(4, 1), Ok(0x02), "MCR received value byte 2 masked");
        assert_eq!(
            d.read(2, 1),
            Ok(u64::from(IIR_FIFO_ENABLED | IIR_NO_INT)),
            "FCR.FE set"
        );

        // Partial side effect before a later piece faults, matching QEMU's piece walk.
        d.write(7, 2, 0x4142).unwrap_err();
        assert_eq!(
            d.read(7, 1),
            Ok(0x42),
            "sh@7 wrote SCR before faulting at 8"
        );
        assert_eq!(d.write(0x40, 4, 0x41), Err(bad(0x40, 4, true)));

        // Loopback: a wide THR write pushes one byte to RX, and lwu@0 pops exactly one.
        wr(&mut d, FCR, 0);
        wr(&mut d, MCR, MCR_LOOP);
        d.take_output();
        d.write(0, 4, 0x1122_335a).unwrap();
        assert_eq!(d.read(0, 4), Ok(0x5a), "lwu@0 pops one RBR byte");
        assert_eq!(d.read(0, 4), Ok(0));
    }
}
