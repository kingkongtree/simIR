// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Memory/bus boundary for a hart.
//!
//! The hart only sees fetch/read/write; implementation lives in machine (RAM, MMIO and
//! devices). Errors map to instruction/load/store access faults.

use std::fmt;

use ir::event::MemoryAttrs;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusError {
    Unmapped(u64),
    BadAccess { addr: u64, width: u32, write: bool },
}

impl fmt::Display for BusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BusError::Unmapped(a) => write!(f, "unmapped physical address 0x{a:x}"),
            BusError::BadAccess { addr, width, write } => {
                write!(f, "bad access addr=0x{addr:x} width={width} write={write}")
            }
        }
    }
}

impl std::error::Error for BusError {}

/// Platform interrupt lines sampled by the hart at each step boundary. Timer/IPI/external
/// lines come from ACLINT and PLIC in machine/fabric per hart: the three machine-level
/// lines (MSIP/MTIP/MEIP) plus the S-mode external line (SEIP, PLIC context
/// `2*hart + 1`, or the S-level IMSIC host page). `hgeip` is the S-level IMSIC guest
/// external-interrupt pending mask (`hgeip`, bit `g` = guest file `g`, bit 0 always 0).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IrqLines {
    pub msip: bool,
    pub mtip: bool,
    pub meip: bool,
    pub seip: bool,
    pub hgeip: u64,
}

impl IrqLines {
    /// Machine mip hardware bits: MSIP (3), MTIP (7), SEIP (9), MEIP (11).
    pub const fn mip_bits(self) -> u64 {
        (self.msip as u64) << 3
            | (self.mtip as u64) << 7
            | (self.seip as u64) << 9
            | (self.meip as u64) << 11
    }
}

/// Fetch/read/write interface used by a hart.
///
/// Instruction fetch is expressed in 16-bit parcels so RVC (IALIGN=16) and page-straddling
/// 32-bit instructions can be fetched without changing the data read/write API. The hart
/// checks `pc & 1` (or `pc & 3` when C is disabled) before fetching; the bus rejects a
/// misaligned parcel as BadAccess as a defensive check.
pub trait Bus {
    /// Fetch one 16-bit instruction parcel; must reject device fetches and misalignment policy.
    fn fetch_half(&mut self, pc: u64) -> Result<u16, BusError>;
    /// Read 1/2/4/8 bytes little-endian; unaligned ordinary accesses are byte-wise.
    /// Mutable because device reads can have side effects (PLIC claim, UART RBR pop,
    /// RTC latch); RAM-only buses simply ignore the mutability.
    fn read(&mut self, addr: u64, width: u32) -> Result<u64, BusError>;
    /// Write 1/2/4/8 bytes little-endian.
    fn write(&mut self, addr: u64, width: u32, value: u64) -> Result<(), BusError>;
    /// Memory attributes for an address; used by typed access events (cache/device/etc.).
    fn memory_attrs(&self, addr: u64) -> MemoryAttrs;
    /// Platform time source for the `time` CSR (ACLINT mtime). Default: 0.
    fn time(&self) -> u64 {
        0
    }
    /// Interrupt lines for `hart` (MSIP/MTIP/MEIP/SEIP); sampled before fetch each step.
    /// Default: none.
    fn irq_lines(&self, hart: u32) -> IrqLines {
        let _ = hart;
        IrqLines::default()
    }
    /// Record `hart`'s LR reservation on physical `[pa, pa + width)`.
    ///
    /// The machine keeps one reservation per hart so a store from any hart to an overlapping
    /// range can invalidate it. Buses without a coherence model may leave the default no-op.
    fn set_reservation(&mut self, hart: u32, pa: u64, width: u32) {
        let _ = (hart, pa, width);
    }
    /// Clear `hart`'s LR reservation (SC always ends the reservation).
    fn clear_reservation(&mut self, hart: u32) {
        let _ = hart;
    }
    /// True while `hart`'s last LR reservation has not been invalidated by a write to an
    /// overlapping range. Default: true (no coherence model).
    fn reservation_valid(&self, hart: u32) -> bool {
        let _ = hart;
        true
    }
    /// Register `page` (= a PTE address >> 12) as holding page-table entries a hart's
    /// translation cache depends on. A bus that tracks the set bumps [`Bus::tlb_epoch`] when
    /// any of those pages is written, which is what keeps the cache architecturally invisible
    /// even if software rewrites a page table without executing a fence.
    ///
    /// Default: ignore (buses without the hook report a constant epoch, so entries stay valid
    /// until a fence or a satp change).
    fn watch_pte_page(&mut self, page: u64) {
        let _ = page;
    }
    /// Generation counter bumped by a write to a watched page-table page. A cached
    /// translation is reused only while this is unchanged. Default: constant 0.
    fn tlb_epoch(&self) -> u64 {
        0
    }
    /// Advance the deterministic platform by one step attempt inside a block loop.
    /// Implementations mirror the machine's per-step tick; default no-op for bare buses.
    #[inline]
    fn tick_step(&mut self) {}
    /// Monotonic generation bumped whenever sampled interrupt lines may have changed.
    /// `None` means the bus does not track it (always resample).
    #[inline]
    fn irq_generation(&self) -> Option<u64> {
        None
    }
    /// True when the block loop must yield after the current step (a recognizable guest
    /// exit request or new console output the outer loop may need to scan), so the outer
    /// loop observes the event at the same step the canonical per-step loop would.
    #[inline]
    fn block_stop_pending(&self) -> bool {
        false
    }
    /// Clear one-shot block stop conditions (console output flag) after the outer loop
    /// observed them; exit state stays guest-visible.
    #[inline]
    fn clear_block_stop(&mut self) {}
    /// Register `page` (physical page number) as holding code that a hart's instruction
    /// cache depends on. A bus that tracks the set bumps [`Bus::code_epoch`] when any of
    /// those pages is written, keeping cached blocks self-modifying-code exact.
    fn watch_code_page(&mut self, page: u64) {
        let _ = page;
    }
    /// Generation counter bumped by a store to a watched code page. Default: constant 0.
    fn code_epoch(&self) -> u64 {
        0
    }
    /// Whether this bus implements the write-tracking hooks required to reuse a cached
    /// decoded instruction without re-fetching it. Default: false (canonical fetch only).
    fn caches_instructions(&self) -> bool {
        false
    }
    /// Page-table store performed by the translator itself (the hardware A/D write-back).
    /// Must not bump [`Bus::tlb_epoch`]: the value is derived from the cached PTE and only
    /// sets A/D, which no cached translation fact depends on. Default: a plain write.
    fn write_pte(&mut self, addr: u64, width: u32, value: u64) -> Result<(), BusError> {
        self.write(addr, width, value)
    }
    /// AIA IMSIC indirect register read-modify-write (`mireg`/`sireg`/`vsireg` in the
    /// IMSIC file range and `mtopei`/`stopei`/`vstopei`) for `hart` at privilege
    /// `privilege`. While `virt` is set, an S-level IMSIC serves guest interrupt file
    /// `vgein` (1..=guests) instead of the host page. Returns the previous value or `Err`
    /// when the IMSIC rejects the access (illegal instruction).
    #[allow(clippy::too_many_arguments)] // QEMU raw RMW interface: identity + `(new_val, wr_mask)`
    fn imsic_rmw(
        &mut self,
        hart: u32,
        privilege: isa::Privilege,
        virt: bool,
        vgein: u32,
        isel: u16,
        new_val: u64,
        wr_mask: u64,
    ) -> Result<u64, BusError> {
        let _ = (hart, privilege, virt, vgein, isel, new_val, wr_mask);
        Err(BusError::Unmapped(0))
    }
}
