//! RISC-V IMSIC (Incoming Message Signaled Interrupt Controller) at QEMU `virt` AIA
//! addresses, one 4 KiB MMIO page per hart per privilege level (M at `0x2400_0000`, S at
//! `0x2800_0000`), 256 interrupt identities (`num-ids = 0xff`).
//!
//! Semantics follow QEMU `hw/intc/riscv_imsic.c` (AIA profile, no virtualization):
//!
//! * CSRs (`mireg`/`sireg` via the indirect `*iselect` file, and `mtopei`/`stopei`) are
//!   served by [`Imsic::rmw`], which implements the AIA read-modify-write contract exactly:
//!   the returned value is the pre-write view, and only bits set in `wr_mask` change.
//! * MMIO reads always return zero. An aligned 4-byte write to page `p` offset 0 delivers
//!   MSI identity `value` (1..=255) as pending to page `p`.
//! * `eidelivery` (bit 0), `eithreshold` (11 bits, QEMU `IMSIC_TOPEI_IID_MASK`),
//!   `eip0..63`/`eie0..63` (64-bit lanes at
//!   even `iselect` offsets for RV64; bit 0 of word 0 is read-only zero) and `topei`
//!   (highest-priority enabled+pending identity, lowest identity wins) match the reference.
//! * The external interrupt line of page `p` is high while `eidelivery` is enabled and
//!   `topei` is nonzero. M-level IMSIC drives `meip`, S-level IMSIC drives `seip`.
//!
//! # State
//!
//! Product state is `eidelivery[pages]`, `eithreshold[pages]` and `eistate[pages][1..num_irqs]`.
//! Slot 0 of each page holds the derived `ENPEND` line cache in QEMU and is never serialized;
//! restore recomputes every line (and the cache) from the decoded registers.

use fabric::{Device, FabricError, MAX_HARTS, Window};

use crate::codec::{DeviceStateError, StateDecoder, put_bool, put_u8, put_u32};
use crate::qemu_virt;

/// MMIO page size per hart (`IMSIC_HART_SIZE(0)` with no supervisor guests).
pub const MMIO_PAGE_SIZE: u64 = qemu_virt::IMSIC_HART_SIZE;
/// Default `riscv,num-ids` advertised by QEMU `virt`.
pub const DEFAULT_NUM_IDS: u32 = qemu_virt::IMSIC_NUM_IDS;
/// Minimum legal `num-ids` (low 7 bits all ones, at least 127).
pub const MIN_NUM_IDS: u32 = 0x7f;
/// Maximum legal `num-ids` (QEMU asserts `num_ids <= IMSIC_TOPEI_IID_MASK`).
pub const MAX_NUM_IDS: u32 = 0x7ff;
/// Maximum number of interrupt identities (`num_irqs = num_ids + 1`).
pub const MAX_NUM_IRQS: usize = MAX_NUM_IDS as usize + 1;

/// `iselect` value of `eidelivery`.
pub const ISELECT_EIDELIVERY: u16 = 0x70;
/// `iselect` value of `eithreshold`.
pub const ISELECT_EITHRESHOLD: u16 = 0x72;
/// `iselect` value of the `topei` indirect register (`mtopei`/`stopei`).
pub const ISELECT_TOPEI: u16 = 0x200;
/// First `eip` indirect selector (64-bit lanes; RV64 uses even offsets).
pub const ISELECT_EIP0: u16 = 0x80;
/// Last `eip` indirect selector.
pub const ISELECT_EIP63: u16 = 0xbf;
/// First `eie` indirect selector.
pub const ISELECT_EIE0: u16 = 0xc0;
/// Last `eie` indirect selector.
pub const ISELECT_EIE63: u16 = 0xff;

/// Privilege bits accepted by [`Imsic::rmw`] (same encoding as `isa::Privilege::bits`).
pub const PRIV_S: u8 = 1;
/// Machine privilege bits.
pub const PRIV_M: u8 = 3;

const EISTATE_PENDING: u8 = 1 << 0;
const EISTATE_ENABLED: u8 = 1 << 1;
const EISTATE_ENPEND: u8 = EISTATE_PENDING | EISTATE_ENABLED;
const EIDELIVERY_MASK: u64 = 0x1;
const EITHRESHOLD_MASK: u64 = 0x7ff;
const TOPEI_IID_SHIFT: u32 = 16;

/// Multi-hart IMSIC with one 4 KiB page per hart, 256 identities per page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imsic {
    window: Window,
    harts: usize,
    num_irqs: usize,
    mmode: bool,
    eidelivery: Vec<u32>,
    eithreshold: Vec<u32>,
    eistate: Vec<u8>,
    line: Vec<bool>,
}

impl Imsic {
    /// Build a one-hart IMSIC with default geometry (`num-ids = 0xff`).
    pub fn new(base: u64, size: u64, mmode: bool) -> Self {
        Self::with_geometry(base, size, 1, DEFAULT_NUM_IDS, mmode)
    }

    /// Build an IMSIC with the geometry advertised by its devicetree node.
    ///
    /// `size` must be `harts * 0x1000`; QEMU requires `num-ids` in `0x7f..=0x7ff` with the
    /// low seven bits set (`(num_ids & 0x7f) == 0x7f`), so `num_irqs = num_ids + 1` is a
    /// multiple of 64.
    pub fn with_geometry(base: u64, size: u64, harts: usize, num_ids: u32, mmode: bool) -> Self {
        assert!(
            (1..=MAX_HARTS).contains(&harts),
            "IMSIC harts must be 1..=MAX_HARTS"
        );
        assert_eq!(
            size,
            harts as u64 * MMIO_PAGE_SIZE,
            "IMSIC window must cover one 4 KiB page per hart"
        );
        assert!(
            (MIN_NUM_IDS..=MAX_NUM_IDS).contains(&num_ids)
                && (num_ids & MIN_NUM_IDS) == MIN_NUM_IDS,
            "invalid IMSIC num-ids"
        );
        let num_irqs = num_ids as usize + 1;
        Self {
            window: Window::new(base, size),
            harts,
            num_irqs,
            mmode,
            eidelivery: vec![0; harts],
            eithreshold: vec![0; harts],
            eistate: vec![0; harts * num_irqs],
            line: vec![false; harts],
        }
    }

    /// Absolute base address of the device window.
    pub const fn base(&self) -> u64 {
        self.window.base()
    }

    /// Size in bytes of the device window (`harts * 0x1000`).
    pub const fn size(&self) -> u64 {
        self.window.size()
    }

    /// Number of harts (pages) covered by this controller.
    pub const fn harts(&self) -> usize {
        self.harts
    }

    /// Advertised `riscv,num-ids`.
    pub const fn num_ids(&self) -> u32 {
        self.num_irqs as u32 - 1
    }

    /// Number of interrupt identities (`num_ids + 1`).
    pub const fn num_irqs(&self) -> usize {
        self.num_irqs
    }

    /// True for an M-level IMSIC (`meip`), false for an S-level IMSIC (`seip`).
    pub const fn mmode(&self) -> bool {
        self.mmode
    }

    /// Current external interrupt line of `hart`, false for out-of-range harts.
    pub fn line(&self, hart: usize) -> bool {
        self.line.get(hart).copied().unwrap_or(false)
    }

    /// Reset: clear `eidelivery`/`eithreshold` and every `ENABLED` bit, lower all lines
    /// (pending bits survive reset, matching QEMU `riscv_imsic_reset_enter`).
    pub fn reset(&mut self) {
        self.eidelivery.fill(0);
        self.eithreshold.fill(0);
        for state in &mut self.eistate {
            *state &= !EISTATE_ENABLED;
        }
        // Slot 0 is the reserved EI 0 / derived ENPEND cache; never keep stale cache bits.
        for page in 0..self.harts {
            self.eistate[page * self.num_irqs] = 0;
        }
        self.line.fill(false);
    }

    fn bad(&self, offset: u64, width: u32, write: bool) -> FabricError {
        FabricError::BadAccess {
            addr: self.window.base().saturating_add(offset),
            width,
            write,
        }
    }

    fn topei(&self, page: usize) -> u32 {
        let base = page * self.num_irqs;
        let threshold = self.eithreshold[page];
        let max_irq = if threshold != 0 && threshold as usize <= self.num_irqs {
            threshold as usize
        } else {
            self.num_irqs
        };
        for i in 1..max_irq {
            if self.eistate[base + i] & EISTATE_ENPEND == EISTATE_ENPEND {
                return ((i as u32) << TOPEI_IID_SHIFT) | i as u32;
            }
        }
        0
    }

    /// QEMU `riscv_imsic_update`: lower the line first, then re-evaluate `topei`.
    fn update(&mut self, page: usize) {
        let base = page * self.num_irqs;
        let old = self.eistate[base];
        self.eistate[base] = old & !EISTATE_ENPEND;
        if old != 0 {
            self.line[page] = false;
        }
        if self.eidelivery[page] != 0 && self.topei(page) != 0 {
            self.line[page] = true;
            self.eistate[base] |= EISTATE_ENPEND;
        }
    }

    fn eidelivery_rmw(&mut self, page: usize, new_val: u64, wr_mask: u64) -> u64 {
        let old = self.eidelivery[page];
        let mask = (wr_mask & EIDELIVERY_MASK) as u32;
        self.eidelivery[page] = (old & !mask) | ((new_val as u32) & mask);
        self.update(page);
        u64::from(old)
    }

    fn eithreshold_rmw(&mut self, page: usize, new_val: u64, wr_mask: u64) -> u64 {
        let old = self.eithreshold[page];
        let mask = (wr_mask & EITHRESHOLD_MASK) as u32;
        self.eithreshold[page] = (old & !mask) | ((new_val as u32) & mask);
        self.update(page);
        u64::from(old)
    }

    fn topei_rmw(&mut self, page: usize, wr_mask: u64) -> u64 {
        let old = self.topei(page);
        if old != 0 && wr_mask != 0 {
            let iid = old >> TOPEI_IID_SHIFT;
            if iid != 0 {
                let index = page * self.num_irqs + iid as usize;
                self.eistate[index] &= !EISTATE_PENDING;
            }
        }
        self.update(page);
        u64::from(old)
    }

    /// RV64 `eipN`/`eieN` lane at `num` (the raw `iselect` offset from EIP0/EIE0).
    fn eix_rmw(
        &mut self,
        page: usize,
        num: u16,
        pend: bool,
        new_val: u64,
        wr_mask: u64,
    ) -> Result<u64, FabricError> {
        let xlen = 64u32;
        let mut n = u32::from(num);
        // RV64 requires the selector to address a 64-bit lane: odd byte offsets are invalid.
        if n & 1 != 0 {
            return Err(FabricError::BadAccess {
                addr: self.window.base(),
                width: 8,
                write: wr_mask != 0,
            });
        }
        n >>= 1;
        if n >= self.num_irqs as u32 / xlen {
            return Err(FabricError::BadAccess {
                addr: self.window.base(),
                width: 8,
                write: wr_mask != 0,
            });
        }
        let base = page * self.num_irqs + (n * xlen) as usize;
        let state = if pend {
            EISTATE_PENDING
        } else {
            EISTATE_ENABLED
        };
        let mut old = 0u64;
        for i in 0..xlen {
            // Bit 0 of eip0 and eie0 are read-only zero (EI 0 is reserved).
            if n == 0 && i == 0 {
                continue;
            }
            let mask = 1u64 << i;
            let prev = self.eistate[base + i as usize];
            if wr_mask & mask != 0 {
                if new_val & mask != 0 {
                    self.eistate[base + i as usize] |= state;
                } else {
                    self.eistate[base + i as usize] &= !state;
                }
            }
            if prev & state != 0 {
                old |= mask;
            }
        }
        self.update(page);
        Ok(old)
    }

    /// QEMU `riscv_imsic_rmw`: indirect register read-modify-write for one hart.
    ///
    /// `priv_bits` is the architectural privilege bits (`PRIV_M = 3`, `PRIV_S = 1`). An
    /// M-level IMSIC accepts only M-mode accesses; an S-level IMSIC accepts only S-mode.
    /// Returns the pre-write register value or an error (illegal instruction in the hart).
    pub fn rmw(
        &mut self,
        hart: usize,
        priv_bits: u8,
        isel: u16,
        new_val: u64,
        wr_mask: u64,
    ) -> Result<u64, FabricError> {
        if hart >= self.harts {
            return Err(FabricError::BadAccess {
                addr: self.window.base(),
                width: 8,
                write: wr_mask != 0,
            });
        }
        let allowed = if self.mmode { PRIV_M } else { PRIV_S };
        if priv_bits != allowed {
            return Err(FabricError::BadAccess {
                addr: self
                    .window
                    .base()
                    .saturating_add(hart as u64 * MMIO_PAGE_SIZE),
                width: 8,
                write: wr_mask != 0,
            });
        }
        let page = hart;
        match isel {
            ISELECT_EIDELIVERY => Ok(self.eidelivery_rmw(page, new_val, wr_mask)),
            ISELECT_EITHRESHOLD => Ok(self.eithreshold_rmw(page, new_val, wr_mask)),
            ISELECT_TOPEI => Ok(self.topei_rmw(page, wr_mask)),
            ISELECT_EIP0..=ISELECT_EIP63 => {
                self.eix_rmw(page, isel - ISELECT_EIP0, true, new_val, wr_mask)
            }
            ISELECT_EIE0..=ISELECT_EIE63 => {
                self.eix_rmw(page, isel - ISELECT_EIE0, false, new_val, wr_mask)
            }
            _ => Err(FabricError::BadAccess {
                addr: self.window.base(),
                width: 8,
                write: wr_mask != 0,
            }),
        }
    }

    /// Deliver a 4-byte little-endian MSI write (APLIC `msi-send` target) at `offset`.
    ///
    /// Mirrors QEMU `riscv_imsic_write`: only the little-endian word at page offset 0 can
    /// raise a pending bit, and the identity must be nonzero and below `num_irqs`.
    pub fn msi_write(&mut self, offset: u64, value: u32) -> bool {
        if offset >= self.window.size() || offset & 0x3 != 0 {
            return false;
        }
        let page = (offset >> 12) as usize;
        if page >= self.harts || offset & (MMIO_PAGE_SIZE - 1) != 0 {
            return false;
        }
        if value == 0 || value as usize >= self.num_irqs {
            return false;
        }
        self.eistate[page * self.num_irqs + value as usize] |= EISTATE_PENDING;
        self.update(page);
        true
    }

    /// Side-effect-free peek: the MMIO window reads as zero; width/alignment checks match
    /// [`Imsic::read`].
    pub fn peek(&self, offset: u64, width: u32) -> Result<u64, FabricError> {
        self.window.check(offset, width)?;
        if width != 4 || !offset.is_multiple_of(4) {
            return Err(self.bad(offset, width, false));
        }
        Ok(0)
    }

    /// Read a 4-byte MMIO register (always zero).
    pub fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        self.window.check(offset, width)?;
        if width != 4 || !offset.is_multiple_of(4) {
            return Err(self.bad(offset, width, false));
        }
        Ok(0)
    }

    /// Write a 4-byte MMIO register. Only an aligned write to page offset 0 injects a
    /// pending identity; all other writes are accepted and ignored, as in QEMU.
    pub fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        self.window.check(offset, width)?;
        if width != 4 || !offset.is_multiple_of(4) {
            return Err(self.bad(offset, width, true));
        }
        let _ = self.msi_write(offset, value as u32);
        Ok(())
    }

    /// Canonical product state: geometry shape, `eidelivery`, `eithreshold` and
    /// `eistate[page][1..num_irqs]`. Derived line/ENPEND cache is excluded.
    pub fn encode_state(&self, out: &mut Vec<u8>) -> Result<(), DeviceStateError> {
        put_u8(out, self.harts as u8);
        put_u32(out, self.num_ids());
        put_bool(out, self.mmode);
        for value in &self.eidelivery {
            put_u32(out, *value);
        }
        for value in &self.eithreshold {
            put_u32(out, *value);
        }
        for page in 0..self.harts {
            let base = page * self.num_irqs;
            out.extend_from_slice(&self.eistate[base + 1..base + self.num_irqs]);
        }
        Ok(())
    }

    /// Restore state encoded by [`Imsic::encode_state`], fail-closed on shape/range errors.
    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceStateError> {
        let mut decoder = StateDecoder::new(bytes);
        let harts = usize::from(decoder.u8()?);
        let num_ids = decoder.u32()?;
        let mmode = decoder.bool("imsic.mmode")?;
        if harts != self.harts || num_ids != self.num_ids() || mmode != self.mmode {
            return Err(DeviceStateError::ShapeMismatch("imsic geometry"));
        }
        let mut eidelivery = vec![0u32; self.harts];
        for value in &mut eidelivery {
            let raw = decoder.u32()?;
            if raw & !(EIDELIVERY_MASK as u32) != 0 {
                return Err(DeviceStateError::Invalid("imsic eidelivery"));
            }
            *value = raw;
        }
        let mut eithreshold = vec![0u32; self.harts];
        for value in &mut eithreshold {
            let raw = decoder.u32()?;
            if raw & !(EITHRESHOLD_MASK as u32) != 0 {
                return Err(DeviceStateError::Invalid("imsic eithreshold"));
            }
            *value = raw;
        }
        let mut eistate = vec![0u8; self.harts * self.num_irqs];
        for page in 0..self.harts {
            let base = page * self.num_irqs;
            let payload = decoder.bytes(self.num_irqs - 1)?;
            for (i, value) in payload.iter().enumerate() {
                if *value & !EISTATE_ENPEND != 0 {
                    return Err(DeviceStateError::Invalid("imsic eistate"));
                }
                eistate[base + 1 + i] = *value;
            }
        }
        decoder.finish()?;
        self.eidelivery = eidelivery;
        self.eithreshold = eithreshold;
        self.eistate = eistate;
        self.line.fill(false);
        for page in 0..self.harts {
            self.update(page);
        }
        Ok(())
    }
}

impl Device for Imsic {
    fn base(&self) -> u64 {
        self.window.base()
    }

    fn size(&self) -> u64 {
        self.window.size()
    }

    fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        Imsic::read(self, offset, width)
    }

    fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        Imsic::write(self, offset, width, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u64 = qemu_virt::IMSIC_M_BASE;

    fn dev(mmode: bool) -> Imsic {
        let base = if mmode {
            qemu_virt::IMSIC_M_BASE
        } else {
            qemu_virt::IMSIC_S_BASE
        };
        Imsic::new(base, MMIO_PAGE_SIZE, mmode)
    }

    fn write_reg(imsic: &mut Imsic, isel: u16, value: u64) {
        imsic.rmw(0, PRIV_M, isel, value, u64::MAX).unwrap();
    }

    #[test]
    fn rmw_masks_match_qemu_and_return_old_values() {
        let mut imsic = dev(true);
        // eidelivery only stores bit 0.
        assert_eq!(imsic.rmw(0, PRIV_M, ISELECT_EIDELIVERY, 3, 1), Ok(0));
        assert_eq!(imsic.rmw(0, PRIV_M, ISELECT_EIDELIVERY, 0, 0), Ok(1));
        // CSRRW with partial wr_mask merges only masked bits (raw RMW contract).
        write_reg(&mut imsic, ISELECT_EIDELIVERY, 0);
        assert_eq!(imsic.rmw(0, PRIV_M, ISELECT_EIDELIVERY, 1, 0), Ok(0));
        // eithreshold keeps 11 bits (IMSIC_TOPEI_IID_MASK), matching QEMU.
        write_reg(&mut imsic, ISELECT_EITHRESHOLD, 0x1fff);
        assert_eq!(imsic.rmw(0, PRIV_M, ISELECT_EITHRESHOLD, 0, 0), Ok(0x7ff));
        // Privilege gating and reserved selectors reject.
        assert!(imsic.rmw(0, PRIV_S, ISELECT_EIDELIVERY, 0, 0).is_err());
        assert!(imsic.rmw(0, PRIV_M, 0x73, 0, 0).is_err());
        assert!(imsic.rmw(1, PRIV_M, ISELECT_EIDELIVERY, 0, 0).is_err());
        let mut smode = dev(false);
        assert!(smode.rmw(0, PRIV_M, ISELECT_EIDELIVERY, 0, 0).is_err());
        assert_eq!(smode.rmw(0, PRIV_S, ISELECT_EIDELIVERY, 1, 1), Ok(0));
    }

    #[test]
    fn eix_lanes_enable_pending_and_reject_bad_selectors() {
        let mut imsic = dev(true);
        write_reg(&mut imsic, ISELECT_EIDELIVERY, 1);
        // EI 5 lives in word 0 (eip0/eie0, isel 0x80/0xc0), EI 66 in word 1 (0x82/0xc2).
        assert_eq!(imsic.rmw(0, PRIV_M, ISELECT_EIE0, 1 << 5, u64::MAX), Ok(0));
        assert_eq!(imsic.rmw(0, PRIV_M, ISELECT_EIE0, 0, 0), Ok(1 << 5));
        assert_eq!(imsic.rmw(0, PRIV_M, ISELECT_EIP0, 1 << 5, u64::MAX), Ok(0));
        assert_eq!(imsic.rmw(0, PRIV_M, ISELECT_EIP0, 0, 0), Ok(1 << 5));
        let top = imsic.rmw(0, PRIV_M, ISELECT_TOPEI, 0, 0).unwrap();
        assert_eq!(top, (5 << 16) | 5);
        assert!(imsic.line(0));
        // Bit 0 of eip0/eie0 is read-only zero.
        assert_eq!(imsic.rmw(0, PRIV_M, ISELECT_EIE0, 1, u64::MAX), Ok(1 << 5));
        assert_eq!(imsic.rmw(0, PRIV_M, ISELECT_EIP0, 0, 0), Ok(1 << 5));
        // Word 1: EI 66 = bit 2; the second EIP word write clears EI 5, so EI 66 wins.
        assert_eq!(
            imsic.rmw(0, PRIV_M, ISELECT_EIE0 + 2, 1 << 2, u64::MAX),
            Ok(0)
        );
        assert_eq!(
            imsic.rmw(0, PRIV_M, ISELECT_EIP0 + 2, 1 << 2, u64::MAX),
            Ok(0)
        );
        assert_eq!(
            imsic.rmw(0, PRIV_M, ISELECT_TOPEI, 0, 0),
            Ok((66 << 16) | 66)
        );
        // Odd selectors and out-of-range words are illegal for RV64.
        assert!(imsic.rmw(0, PRIV_M, ISELECT_EIE0 + 1, 0, 0).is_err());
        assert!(imsic.rmw(0, PRIV_M, ISELECT_EIP0 + 8, 0, 0).is_err());
    }

    #[test]
    fn topei_honours_threshold_and_claim_clears_pending() {
        let mut imsic = dev(false);
        imsic.rmw(0, PRIV_S, ISELECT_EIDELIVERY, 1, 1).unwrap();
        imsic
            .rmw(0, PRIV_S, ISELECT_EIE0, (1 << 7) | (1 << 3), u64::MAX)
            .unwrap();
        imsic
            .rmw(0, PRIV_S, ISELECT_EIP0, (1 << 7) | (1 << 3), u64::MAX)
            .unwrap();
        // Threshold 4 admits EI 3 but excludes EI 7.
        imsic
            .rmw(0, PRIV_S, ISELECT_EITHRESHOLD, 4, u64::MAX)
            .unwrap();
        assert_eq!(imsic.rmw(0, PRIV_S, ISELECT_TOPEI, 0, 0), Ok((3 << 16) | 3));
        // Writing topei clears only the claimed identity.
        assert_eq!(imsic.rmw(0, PRIV_S, ISELECT_TOPEI, 1, 1), Ok((3 << 16) | 3));
        assert_eq!(imsic.rmw(0, PRIV_S, ISELECT_TOPEI, 0, 0), Ok(0));
        // Raising the threshold to 8 admits EI 7 again.
        imsic
            .rmw(0, PRIV_S, ISELECT_EITHRESHOLD, 8, u64::MAX)
            .unwrap();
        assert_eq!(imsic.rmw(0, PRIV_S, ISELECT_TOPEI, 0, 0), Ok((7 << 16) | 7));
        // Masked write does not claim.
        assert_eq!(imsic.rmw(0, PRIV_S, ISELECT_TOPEI, 7, 0), Ok((7 << 16) | 7));
    }

    #[test]
    fn mmio_write_delivers_msi_and_reads_zero() {
        let mut imsic = Imsic::with_geometry(BASE, 2 * MMIO_PAGE_SIZE, 2, 0xff, true);
        imsic.rmw(0, PRIV_M, ISELECT_EIDELIVERY, 1, 1).unwrap();
        imsic
            .rmw(0, PRIV_M, ISELECT_EIE0, 1 << 9, u64::MAX)
            .unwrap();
        // Identity 9 at page offset 0 raises the line and becomes visible via topei.
        imsic.write(0, 4, 9).unwrap();
        assert!(imsic.line(0));
        assert_eq!(imsic.rmw(0, PRIV_M, ISELECT_TOPEI, 0, 0), Ok((9 << 16) | 9));
        // Reads are always zero; identity 0 and >= num_irqs are ignored.
        assert_eq!(imsic.read(0, 4), Ok(0));
        imsic.write(0, 4, 0).unwrap();
        imsic.write(0, 4, 256).unwrap();
        // Little-endian write to the big-endian half is ignored.
        imsic.write(4, 4, 9).unwrap();
        // Bad width/alignment is rejected by the fabric contract.
        assert!(matches!(
            imsic.read(2, 4),
            Err(FabricError::BadAccess { width: 4, .. })
        ));
        assert!(imsic.read(0, 8).is_err());
        assert!(imsic.write(0, 2, 1).is_err());
        // Claim page 0 and deliver identity 9 to page 1 (hart 1): independent lines.
        assert_eq!(imsic.rmw(0, PRIV_M, ISELECT_TOPEI, 1, 1), Ok((9 << 16) | 9));
        assert!(!imsic.line(0));
        imsic.rmw(1, PRIV_M, ISELECT_EIDELIVERY, 1, 1).unwrap();
        imsic
            .rmw(1, PRIV_M, ISELECT_EIE0, 1 << 9, u64::MAX)
            .unwrap();
        imsic.write(MMIO_PAGE_SIZE, 4, 9).unwrap();
        assert!(!imsic.line(0));
        assert!(imsic.line(1));
        assert_eq!(imsic.peek(0, 4), Ok(0));
    }

    #[test]
    fn reset_clears_enabled_but_preserves_pending() {
        let mut imsic = dev(true);
        imsic.rmw(0, PRIV_M, ISELECT_EIDELIVERY, 1, 1).unwrap();
        imsic
            .rmw(0, PRIV_M, ISELECT_EIE0, 1 << 4, u64::MAX)
            .unwrap();
        imsic
            .rmw(0, PRIV_M, ISELECT_EIP0, 1 << 4, u64::MAX)
            .unwrap();
        assert!(imsic.line(0));
        imsic.reset();
        assert!(!imsic.line(0));
        assert_eq!(imsic.eidelivery[0], 0);
        // Pending survives, enabled does not: re-enabling + delivery exposes it again.
        imsic.rmw(0, PRIV_M, ISELECT_EIDELIVERY, 1, 1).unwrap();
        assert_eq!(imsic.rmw(0, PRIV_M, ISELECT_TOPEI, 0, 0), Ok(0));
        imsic
            .rmw(0, PRIV_M, ISELECT_EIE0, 1 << 4, u64::MAX)
            .unwrap();
        assert_eq!(imsic.rmw(0, PRIV_M, ISELECT_TOPEI, 0, 0), Ok((4 << 16) | 4));
    }

    #[test]
    fn checkpoint_roundtrip_and_fail_closed() {
        let mut imsic = Imsic::with_geometry(BASE, 2 * MMIO_PAGE_SIZE, 2, 0xff, true);
        imsic.rmw(0, PRIV_M, ISELECT_EIDELIVERY, 1, 1).unwrap();
        imsic
            .rmw(0, PRIV_M, ISELECT_EIE0, (1 << 6) | (1 << 2), u64::MAX)
            .unwrap();
        imsic
            .rmw(0, PRIV_M, ISELECT_EIP0, 1 << 6, u64::MAX)
            .unwrap();
        imsic
            .rmw(0, PRIV_M, ISELECT_EITHRESHOLD, 8, u64::MAX)
            .unwrap();
        imsic.msi_write(MMIO_PAGE_SIZE, 33);
        let mut bytes = Vec::new();
        imsic.encode_state(&mut bytes).unwrap();
        let mut restored = Imsic::with_geometry(BASE, 2 * MMIO_PAGE_SIZE, 2, 0xff, true);
        restored.restore_state(&bytes).unwrap();
        assert_eq!(restored, imsic);
        assert_eq!(
            restored.rmw(0, PRIV_M, ISELECT_TOPEI, 0, 0),
            Ok((6 << 16) | 6)
        );
        // Shape mismatch (different geometry) rejects.
        let mut other = Imsic::with_geometry(BASE, MMIO_PAGE_SIZE, 1, 0xff, true);
        assert_eq!(
            other.restore_state(&bytes),
            Err(DeviceStateError::ShapeMismatch("imsic geometry"))
        );
        // Trailing bytes and invalid field ranges reject.
        let mut trailing = bytes.clone();
        trailing.push(0);
        let mut target = imsic.clone();
        assert_eq!(
            target.restore_state(&trailing),
            Err(DeviceStateError::TrailingBytes)
        );
        // eidelivery lives at byte offset 6 (1 harts + 4 num_ids + 1 mmode).
        let mut bad = bytes.clone();
        bad[6] = 2;
        assert_eq!(
            target.restore_state(&bad),
            Err(DeviceStateError::Invalid("imsic eidelivery"))
        );
        // Truncation rejects.
        assert_eq!(
            target.restore_state(&bytes[..bytes.len() - 1]),
            Err(DeviceStateError::Truncated)
        );
        assert_eq!(target, imsic);
    }
}
