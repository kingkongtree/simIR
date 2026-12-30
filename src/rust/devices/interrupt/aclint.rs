// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! RISC-V ACLINT (MSWI + MTIMER) at QEMU `virt` `0x0200_0000` for 1..=8 harts.
//!
//! The oracle DTB describes `clint@2000000` (`sifive,clint0`, `riscv,clint0`, 64 KiB,
//! `timebase-frequency = 10 MHz`). OpenSBI v1.9 binds it as `aclint-mswi` +
//! `aclint-mtimer`; a Linux built with `CONFIG_CLINT_TIMER` uses the same legacy CLINT
//! offsets. Layout (QEMU `hw/intc/riscv_aclint.c`):
//!
//! - MSWI at `+0x0000`: 32-bit per-hart `msip` at `+0x0000 + 4 * hart`; bit 0 sets/clears
//!   MSIP.
//! - MTIMER at `+0x4000`: 64-bit `mtimecmp` for hart `h` at `+0x4000 + 8 * h`; shared 64-bit
//!   `mtime` at `+0xbff8` (`MTIMER + 0x7ff8`).
//!
//! `mtime` advances only through [`Aclint::tick`]; there is no host clock. Reset clears
//! every hart's `msip` and `mtimecmp` and the shared `mtime` to 0, so [`Aclint::mtip`] is
//! true for all harts at reset (QEMU also resets `mip.MTIP` set); OpenSBI clears it by
//! writing `-1` to `mtimecmp`. `mtip` is the combinational comparison
//! `mtime >= mtimecmp[hart]`, and a compare value at or below the current `mtime` raises it
//! immediately, matching QEMU's `riscv_aclint_mtimer_write_timecmp`.
//!
//! Access rules match QEMU: MSWI accepts 4-byte accesses; MTIMER accepts 4-byte halves and
//! 8-byte accesses aligned to 8 bytes per hart. Unsupported widths/offsets inside the window
//! return [`FabricError::BadAccess`]; access ranges outside the window return
//! [`FabricError::Unmapped`].

use fabric::{Device, FabricError, MAX_HARTS, Window};

use crate::codec::{DeviceStateError, StateDecoder, put_bool, put_u64};
use crate::virt;

/// MSWI offset from the ACLINT base; hart `h`'s 32-bit `msip` is at `+4 * h`.
pub const MSWI_OFFSET: u64 = 0x0000;
/// MTIMER block offset from the ACLINT base.
pub const MTIMER_OFFSET: u64 = 0x4000;
/// Hart 0 `mtimecmp` offset: `MTIMER + 0x0000`.
pub const MTIMECMP_OFFSET: u64 = MTIMER_OFFSET;
/// `mtime` offset: `MTIMER + 0x7ff8` = ACLINT `+0xbff8` (QEMU `0x0200_bff8`).
pub const MTIME_OFFSET: u64 = MTIMER_OFFSET + 0x7ff8;

/// High 32-bit half of `mtime`.
const MTIME_HI_OFFSET: u64 = MTIME_OFFSET + 4;
/// Bytes of `mtimecmp` registers allocated per hart.
const MTIMECMP_STRIDE: u64 = 8;

/// Multi-hart ACLINT MSWI + MTIMER model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Aclint {
    window: Window,
    timebase_hz: u64,
    harts: usize,
    msip: [bool; MAX_HARTS],
    mtime: u64,
    mtimecmp: [u64; MAX_HARTS],
}

impl Aclint {
    /// Build an ACLINT for one hart with the given window and timebase frequency.
    ///
    /// The standard QEMU-virt device is `Aclint::new(0x0200_0000, 0x1_0000, 10_000_000)`, or
    /// [`Aclint::virt`]. The window should cover the MTIMER block (`>= 0xc000` bytes) for
    /// `mtime` to be reachable; a narrower window simply reports those offsets as unmapped.
    pub const fn new(base: u64, size: u64, timebase_hz: u64) -> Self {
        Self::with_harts(base, size, timebase_hz, 1)
    }

    /// Build an ACLINT for `harts` harts (1..=[`MAX_HARTS`]).
    pub const fn with_harts(base: u64, size: u64, timebase_hz: u64, harts: usize) -> Self {
        assert!(
            harts >= 1 && harts <= MAX_HARTS,
            "ACLINT harts must be 1..=MAX_HARTS"
        );
        Self {
            window: Window::new(base, size),
            timebase_hz,
            harts,
            msip: [false; MAX_HARTS],
            mtime: 0,
            mtimecmp: [0; MAX_HARTS],
        }
    }

    /// QEMU `virt` ACLINT for one hart: base `0x0200_0000`, size `0x1_0000`, 10 MHz timebase.
    pub const fn virt() -> Self {
        Self::new(virt::ACLINT_BASE, virt::ACLINT_SIZE, virt::TIMEBASE_HZ)
    }

    /// QEMU `virt` ACLINT for `harts` harts (1..=[`MAX_HARTS`]).
    pub const fn virt_with_harts(harts: usize) -> Self {
        Self::with_harts(
            virt::ACLINT_BASE,
            virt::ACLINT_SIZE,
            virt::TIMEBASE_HZ,
            harts,
        )
    }

    /// Absolute base address of the device window.
    pub const fn base(&self) -> u64 {
        self.window.base()
    }

    /// Size in bytes of the device window.
    pub const fn size(&self) -> u64 {
        self.window.size()
    }

    /// Timebase frequency in Hz (10 MHz for QEMU `virt`); `mtime` counts at this rate.
    pub const fn timebase_hz(&self) -> u64 {
        self.timebase_hz
    }

    /// Number of harts this ACLINT exposes (1..=[`MAX_HARTS`]).
    pub const fn harts(&self) -> usize {
        self.harts
    }

    /// True when `addr` lies inside the device window.
    pub fn contains(&self, addr: u64) -> bool {
        self.window.contains(addr)
    }

    /// Offset of `addr` relative to the base, if it lies inside the device window.
    pub fn offset_of(&self, addr: u64) -> Option<u64> {
        self.window.offset_of(addr)
    }

    /// Machine software interrupt output for `hart` (`mip.MSIP`); false for an invalid hart.
    #[inline]
    pub const fn msip(&self, hart: usize) -> bool {
        if hart < self.harts {
            self.msip[hart]
        } else {
            false
        }
    }

    /// Machine timer interrupt output for `hart` (`mip.MTIP`): `mtime >= mtimecmp[hart]`;
    /// false for an invalid hart.
    #[inline]
    pub const fn mtip(&self, hart: usize) -> bool {
        if hart < self.harts {
            self.mtime >= self.mtimecmp[hart]
        } else {
            false
        }
    }

    /// Current shared 64-bit `mtime` value.
    pub const fn mtime(&self) -> u64 {
        self.mtime
    }

    /// Current 64-bit `mtimecmp` value for `hart` (0 for an invalid hart).
    pub const fn mtimecmp(&self, hart: usize) -> u64 {
        if hart < self.harts {
            self.mtimecmp[hart]
        } else {
            0
        }
    }

    /// Set shared `mtime` directly (helper for tests and state restore).
    pub fn set_mtime(&mut self, value: u64) {
        self.mtime = value;
    }

    /// Set `mtimecmp` for `hart` directly (helper for tests and state restore).
    pub fn set_mtimecmp(&mut self, hart: usize, value: u64) {
        if hart < self.harts {
            self.mtimecmp[hart] = value;
        }
    }

    /// Set `msip` for `hart` directly (helper for tests and state restore).
    pub fn set_msip(&mut self, hart: usize, value: bool) {
        if hart < self.harts {
            self.msip[hart] = value;
        }
    }

    /// Number of raw ticks until any hart's `mtip` comparison can next change, or `None`
    /// when no comparison is pending within representable time (all harts already true at
    /// the exact compare value and only a 2^64 wrap would clear it).
    #[inline]
    pub fn next_mtip_change_ticks(&self) -> Option<u64> {
        let mut best: Option<u64> = None;
        for hart in 0..self.harts {
            let delta = self.mtimecmp[hart].wrapping_sub(self.mtime);
            if delta != 0 {
                best = Some(best.map_or(delta, |current| current.min(delta)));
            }
        }
        best
    }

    /// Advance `mtime` by `ticks` timebase ticks (wrapping at 64 bits, like the hardware
    /// counter). Every hart's `mtip` reflects the new comparison immediately.
    pub fn tick(&mut self, ticks: u64) {
        self.mtime = self.mtime.wrapping_add(ticks);
    }

    /// Advance `mtime` and report whether any hart's `mtip` comparison changed.
    #[inline]
    pub fn tick_reports_mtip(&mut self, ticks: u64) -> bool {
        let before = self.mtime;
        let after = before.wrapping_add(ticks);
        self.mtime = after;
        (0..self.harts)
            .any(|hart| (before >= self.mtimecmp[hart]) != (after >= self.mtimecmp[hart]))
    }

    /// Restore the QEMU reset state: all `msip` clear, `mtime = 0`, all `mtimecmp = 0` (so
    /// every hart's `mtip` is true). The window, timebase and hart count are unchanged.
    pub fn reset(&mut self) {
        self.msip = [false; MAX_HARTS];
        self.mtime = 0;
        self.mtimecmp = [0; MAX_HARTS];
    }

    /// Canonical checkpoint state (ADR 0011): geometry, timebase, `mtime`, per-hart state.
    pub fn encode_state(&self, out: &mut Vec<u8>) -> Result<(), DeviceStateError> {
        out.push(self.harts as u8);
        put_u64(out, self.timebase_hz);
        put_u64(out, self.mtime);
        for hart in 0..self.harts {
            put_bool(out, self.msip[hart]);
            put_u64(out, self.mtimecmp[hart]);
        }
        Ok(())
    }

    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceStateError> {
        let mut decoder = StateDecoder::new(bytes);
        let harts = usize::from(decoder.u8()?);
        let timebase_hz = decoder.u64()?;
        let mtime = decoder.u64()?;
        if harts != self.harts {
            return Err(DeviceStateError::ShapeMismatch("aclint harts"));
        }
        if timebase_hz != self.timebase_hz {
            return Err(DeviceStateError::ShapeMismatch("aclint timebase_hz"));
        }
        let mut msip = [false; MAX_HARTS];
        let mut mtimecmp = [0u64; MAX_HARTS];
        for hart in 0..self.harts {
            msip[hart] = decoder.bool("aclint.msip")?;
            mtimecmp[hart] = decoder.u64()?;
        }
        decoder.finish()?;
        self.msip = msip;
        self.mtime = mtime;
        self.mtimecmp = mtimecmp;
        Ok(())
    }

    /// Decode a 32-bit MSWI access to a hart index, if the offset addresses one.
    fn mswi_hart(&self, offset: u64, width: u32) -> Option<usize> {
        if width != 4 {
            return None;
        }
        let rel = offset.checked_sub(MSWI_OFFSET)?;
        if !rel.is_multiple_of(4) {
            return None;
        }
        let hart = (rel / 4) as usize;
        (hart < self.harts).then_some(hart)
    }

    /// Decode a hart `mtimecmp` access into `(hart, part)`, where `part` is 0 for the full
    /// 64-bit value, 1 for the low half and 2 for the high half.
    fn mtimecmp_slot(&self, offset: u64, width: u32) -> Option<(usize, u8)> {
        let rel = offset.checked_sub(MTIMECMP_OFFSET)?;
        if rel >= self.harts as u64 * MTIMECMP_STRIDE {
            return None;
        }
        let hart = (rel / MTIMECMP_STRIDE) as usize;
        match (rel % MTIMECMP_STRIDE, width) {
            (0, 8) => Some((hart, 0)),
            (0, 4) => Some((hart, 1)),
            (4, 4) => Some((hart, 2)),
            _ => None,
        }
    }

    /// Read `width` bytes at `offset` relative to the ACLINT base.
    ///
    /// Implemented registers: 32-bit MSWI at `0x0000 + 4 * hart`; 64-bit `mtimecmp` at
    /// `0x4000 + 8 * hart` (4-byte low/high halves or one 8-byte access); shared 64-bit
    /// `mtime` at `0xbff8` (4-byte low/high halves or one 8-byte access).
    pub fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        self.peek(offset, width)
    }

    /// Side-effect-free peek with the same register map and errors as [`Aclint::read`].
    /// The ACLINT model has no read side effects, so the debugger can inspect it safely.
    pub fn peek(&self, offset: u64, width: u32) -> Result<u64, FabricError> {
        self.window.check(offset, width)?;
        if let Some(hart) = self.mswi_hart(offset, width) {
            return Ok(u64::from(self.msip[hart]));
        }
        if let Some((hart, part)) = self.mtimecmp_slot(offset, width) {
            let value = self.mtimecmp[hart];
            return Ok(match part {
                0 => value,
                1 => value & 0xffff_ffff,
                _ => value >> 32,
            });
        }
        match (offset, width) {
            (MTIME_OFFSET, 8) => Ok(self.mtime),
            (MTIME_OFFSET, 4) => Ok(self.mtime & 0xffff_ffff),
            (MTIME_HI_OFFSET, 4) => Ok(self.mtime >> 32),
            _ => Err(self.window.bad(offset, width, false)),
        }
    }

    /// Write `width` bytes at `offset` relative to the ACLINT base.
    ///
    /// MSWI stores only bit 0 of a 32-bit write (bit 0 set -> MSIP set, bit 0 clear -> MSIP
    /// clear). MTIMER 32-bit writes update the addressed low/high half and preserve the other
    /// half; 8-byte writes replace the full 64-bit value.
    pub fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        self.window.check(offset, width)?;
        if let Some(hart) = self.mswi_hart(offset, width) {
            self.msip[hart] = value & 1 != 0;
            return Ok(());
        }
        if let Some((hart, part)) = self.mtimecmp_slot(offset, width) {
            let old = self.mtimecmp[hart];
            self.mtimecmp[hart] = match part {
                0 => value,
                1 => (old & 0xffff_ffff_0000_0000) | (value & 0xffff_ffff),
                _ => (old & 0xffff_ffff) | ((value & 0xffff_ffff) << 32),
            };
            return Ok(());
        }
        match (offset, width) {
            (MTIME_OFFSET, 8) => self.mtime = value,
            (MTIME_OFFSET, 4) => {
                self.mtime = (self.mtime & 0xffff_ffff_0000_0000) | (value & 0xffff_ffff);
            }
            (MTIME_HI_OFFSET, 4) => {
                self.mtime = (self.mtime & 0xffff_ffff) | ((value & 0xffff_ffff) << 32);
            }
            _ => return Err(self.window.bad(offset, width, true)),
        }
        Ok(())
    }
}

impl Device for Aclint {
    fn base(&self) -> u64 {
        self.window.base()
    }

    fn size(&self) -> u64 {
        self.window.size()
    }

    fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        Aclint::read(self, offset, width)
    }

    fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        Aclint::write(self, offset, width, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::virt;

    const BASE: u64 = virt::ACLINT_BASE;
    const SIZE: u64 = virt::ACLINT_SIZE;

    fn dev() -> Aclint {
        Aclint::virt()
    }

    fn bad(offset: u64, width: u32, write: bool) -> FabricError {
        FabricError::BadAccess {
            addr: BASE + offset,
            width,
            write,
        }
    }

    fn unmapped(offset: u64) -> FabricError {
        FabricError::Unmapped {
            addr: BASE + offset,
        }
    }

    #[test]
    fn offsets_match_qemu_clint_layout() {
        assert_eq!(MSWI_OFFSET, 0x0000);
        assert_eq!(MTIMER_OFFSET, 0x4000);
        assert_eq!(MTIMECMP_OFFSET, 0x4000);
        assert_eq!(MTIME_OFFSET, 0xbff8);
        assert_eq!(BASE + MTIME_OFFSET, 0x0200_bff8);
    }

    #[test]
    fn reset_state_matches_qemu_clint() {
        let mut d = dev();
        assert_eq!(d.base(), BASE);
        assert_eq!(d.size(), SIZE);
        assert_eq!(d.timebase_hz(), 10_000_000);
        assert_eq!(d.harts(), 1);
        assert!(!d.msip(0));
        assert!(
            d.mtip(0),
            "mtime == mtimecmp == 0, so MTIP is asserted at reset"
        );
        assert_eq!(d.mtime(), 0);
        assert_eq!(d.mtimecmp(0), 0);
        assert_eq!(d.read(MSWI_OFFSET, 4).unwrap(), 0);
        assert_eq!(d.read(MTIMECMP_OFFSET, 8).unwrap(), 0);
        assert_eq!(d.read(MTIME_OFFSET, 8).unwrap(), 0);
        assert!(d.contains(BASE));
        assert!(d.contains(BASE + SIZE - 1));
        assert!(!d.contains(BASE + SIZE));
        assert_eq!(d.offset_of(BASE + MTIME_OFFSET), Some(MTIME_OFFSET));
        assert_eq!(d.offset_of(BASE - 1), None);
    }

    #[test]
    fn mswi_bit0_sets_and_clears_msip() {
        let mut d = dev();
        d.write(MSWI_OFFSET, 4, 1).unwrap();
        assert!(d.msip(0));
        assert_eq!(d.read(MSWI_OFFSET, 4).unwrap(), 1);
        d.write(MSWI_OFFSET, 4, 0).unwrap();
        assert!(!d.msip(0));
        assert_eq!(d.read(MSWI_OFFSET, 4).unwrap(), 0);
        // Only bit 0 is MSIP; all other written bits are ignored.
        d.write(MSWI_OFFSET, 4, 0xffff_fffe).unwrap();
        assert!(!d.msip(0));
        d.write(MSWI_OFFSET, 4, 0xffff_ffff).unwrap();
        assert!(d.msip(0));
        d.write(MSWI_OFFSET, 4, 2).unwrap();
        assert!(!d.msip(0));
        d.write(MSWI_OFFSET, 4, 3).unwrap();
        assert!(d.msip(0));
        assert_eq!(d.read(MSWI_OFFSET, 4).unwrap(), 1);
    }

    #[test]
    fn tick_advances_mtime_and_64bit_reads() {
        let mut d = dev();
        d.tick(0);
        assert_eq!(d.mtime(), 0);
        d.tick(1);
        d.tick(99);
        assert_eq!(d.mtime(), 100);
        assert_eq!(d.read(MTIME_OFFSET, 8).unwrap(), 100);
        assert_eq!(d.read(MTIME_OFFSET, 4).unwrap(), 100);
        assert_eq!(d.read(MTIME_OFFSET + 4, 4).unwrap(), 0);
        d.tick(0x1_0000_0000);
        assert_eq!(d.mtime(), 0x1_0000_0064);
        assert_eq!(d.read(MTIME_OFFSET, 4).unwrap(), 0x64);
        assert_eq!(d.read(MTIME_OFFSET + 4, 4).unwrap(), 1);
        assert_eq!(d.read(MTIME_OFFSET, 8).unwrap(), 0x1_0000_0064);
    }

    #[test]
    fn mtime_mmio_writes_merge_32bit_halves_and_full_64bit() {
        let mut d = dev();
        d.write(MTIME_OFFSET, 8, 0x0123_4567_89ab_cdef).unwrap();
        assert_eq!(d.mtime(), 0x0123_4567_89ab_cdef);
        assert_eq!(d.read(MTIME_OFFSET, 4).unwrap(), 0x89ab_cdef);
        assert_eq!(d.read(MTIME_OFFSET + 4, 4).unwrap(), 0x0123_4567);
        // A 32-bit low write preserves the high word; a high write preserves the low word.
        d.write(MTIME_OFFSET, 4, 0xdead_beef).unwrap();
        assert_eq!(d.mtime(), 0x0123_4567_dead_beef);
        d.write(MTIME_OFFSET + 4, 4, 0xfeed_face).unwrap();
        assert_eq!(d.mtime(), 0xfeed_face_dead_beef);
        assert_eq!(d.read(MTIME_OFFSET, 8).unwrap(), 0xfeed_face_dead_beef);
        d.set_mtime(7);
        assert_eq!(d.mtime(), 7);
        assert_eq!(d.read(MTIME_OFFSET, 8).unwrap(), 7);
    }

    #[test]
    fn mtimecmp_compare_drives_mtip_like_qemu() {
        let mut d = dev();
        assert!(d.mtip(0));
        // OpenSBI's timer stop: writing -1 clears MTIP.
        d.write(MTIMECMP_OFFSET, 8, u64::MAX).unwrap();
        assert!(!d.mtip(0));
        assert_eq!(d.mtimecmp(0), u64::MAX);
        assert_eq!(d.read(MTIMECMP_OFFSET, 8).unwrap(), u64::MAX);
        // Equality fires MTIP: mtime >= mtimecmp.
        d.set_mtime(10);
        d.set_mtimecmp(0, 11);
        assert!(!d.mtip(0));
        d.tick(1);
        assert!(d.mtip(0), "mtime == mtimecmp must assert MTIP");
        d.set_mtimecmp(0, 11);
        assert!(d.mtip(0));
        d.set_mtimecmp(0, 12);
        assert!(!d.mtip(0));
        d.tick(1);
        assert!(d.mtip(0));
        // A compare value at or below mtime asserts MTIP immediately.
        d.set_mtime(1_000);
        d.set_mtimecmp(0, 500);
        assert!(d.mtip(0));
        d.set_mtimecmp(0, 1_000);
        assert!(d.mtip(0));
        d.set_mtimecmp(0, 1_001);
        assert!(!d.mtip(0));
    }

    #[test]
    fn mtimecmp_mmio_32bit_halves_and_open_sbi_sequence() {
        let mut d = dev();
        d.write(MTIMECMP_OFFSET, 4, 0x89ab_cdef).unwrap();
        assert_eq!(d.mtimecmp(0), 0x89ab_cdef);
        assert_eq!(d.read(MTIMECMP_OFFSET, 4).unwrap(), 0x89ab_cdef);
        assert_eq!(d.read(MTIMECMP_OFFSET + 4, 4).unwrap(), 0);
        d.write(MTIMECMP_OFFSET + 4, 4, 0x0123_4567).unwrap();
        assert_eq!(d.mtimecmp(0), 0x0123_4567_89ab_cdef);
        assert_eq!(d.read(MTIMECMP_OFFSET, 8).unwrap(), 0x0123_4567_89ab_cdef);

        // OpenSBI-style stop/start: clear with -1, read mtime, arm at mtime + delta.
        d.set_mtime(0x20);
        d.write(MTIMECMP_OFFSET, 8, u64::MAX).unwrap();
        assert!(!d.mtip(0));
        let now = d.read(MTIME_OFFSET, 8).unwrap();
        d.write(MTIMECMP_OFFSET, 8, now + 100).unwrap();
        assert!(!d.mtip(0));
        d.tick(99);
        assert!(!d.mtip(0));
        d.tick(1);
        assert!(d.mtip(0));

        // 32-bit software fallback: write -1 to hi, then the target high word, then low.
        d.write(MTIMECMP_OFFSET, 4, 0xffff_ffff).unwrap();
        d.write(MTIMECMP_OFFSET + 4, 4, 0xffff_ffff).unwrap();
        assert_eq!(d.mtimecmp(0), u64::MAX);
        d.write(MTIMECMP_OFFSET, 4, 0x1234_5678).unwrap();
        d.write(MTIMECMP_OFFSET + 4, 4, 0x0000_0001).unwrap();
        assert_eq!(d.mtimecmp(0), 0x0000_0001_1234_5678);
    }

    #[test]
    fn mtime_wraps_64bit_and_mtip_follows_compare() {
        let mut d = dev();
        d.set_mtime(u64::MAX);
        d.set_mtimecmp(0, 0);
        assert!(d.mtip(0));
        d.tick(1);
        assert_eq!(d.mtime(), 0);
        assert!(d.mtip(0));
        d.set_mtimecmp(0, 1);
        assert!(!d.mtip(0));
    }

    #[test]
    fn msip_and_mtip_are_independent() {
        let mut d = dev();
        d.set_mtimecmp(0, 10);
        assert!(!d.mtip(0));
        d.write(MSWI_OFFSET, 4, 1).unwrap();
        assert!(d.msip(0));
        assert!(!d.mtip(0));
        d.tick(10);
        assert!(d.mtip(0));
        d.write(MSWI_OFFSET, 4, 0).unwrap();
        assert!(!d.msip(0));
        assert!(d.mtip(0));
    }

    #[test]
    fn widths_and_unmapped_offsets_are_rejected() {
        let mut d = dev();
        // MSWI is 32-bit only.
        assert_eq!(d.read(MSWI_OFFSET, 8), Err(bad(MSWI_OFFSET, 8, false)));
        assert_eq!(d.read(MSWI_OFFSET, 2), Err(bad(MSWI_OFFSET, 2, false)));
        assert_eq!(d.read(MSWI_OFFSET, 1), Err(bad(MSWI_OFFSET, 1, false)));
        assert_eq!(d.write(MSWI_OFFSET, 8, 1), Err(bad(MSWI_OFFSET, 8, true)));
        assert_eq!(d.write(MSWI_OFFSET, 1, 1), Err(bad(MSWI_OFFSET, 1, true)));
        // Only hart 0 exists: MSWI +4 is not implemented.
        assert_eq!(d.read(0x4, 4), Err(bad(0x4, 4, false)));
        assert_eq!(d.write(0x4, 4, 1), Err(bad(0x4, 4, true)));
        // MTIMER supports 4-byte halves and 8-byte accesses aligned to 8 bytes only.
        assert_eq!(
            d.read(MTIMECMP_OFFSET, 2),
            Err(bad(MTIMECMP_OFFSET, 2, false))
        );
        assert_eq!(
            d.read(MTIMECMP_OFFSET + 4, 8),
            Err(bad(MTIMECMP_OFFSET + 4, 8, false))
        );
        assert_eq!(
            d.write(MTIMECMP_OFFSET + 4, 8, 1),
            Err(bad(MTIMECMP_OFFSET + 4, 8, true))
        );
        assert_eq!(d.read(MTIME_OFFSET, 1), Err(bad(MTIME_OFFSET, 1, false)));
        assert_eq!(
            d.read(MTIME_OFFSET + 4, 8),
            Err(bad(MTIME_OFFSET + 4, 8, false))
        );
        // Other offsets inside the 64 KiB window are unimplemented.
        assert_eq!(d.read(0x1000, 4), Err(bad(0x1000, 4, false)));
        assert_eq!(d.write(0xbff0, 4, 1), Err(bad(0xbff0, 4, true)));
        assert_eq!(
            d.read(MTIME_OFFSET - 4, 4),
            Err(bad(MTIME_OFFSET - 4, 4, false))
        );
        // Range checks win over register checks: outside the window is unmapped.
        assert_eq!(d.read(SIZE, 4), Err(unmapped(SIZE)));
        assert_eq!(d.write(SIZE - 2, 4, 1), Err(unmapped(SIZE - 2)));
        assert_eq!(
            d.read(u64::MAX, 8),
            Err(FabricError::Unmapped { addr: u64::MAX })
        );
    }

    #[test]
    fn narrower_window_makes_mtime_unmapped() {
        let mut d = Aclint::new(BASE, 0x8000, 10_000_000);
        assert_eq!(
            d.read(MTIME_OFFSET, 8),
            Err(FabricError::Unmapped {
                addr: BASE + MTIME_OFFSET
            })
        );
        assert_eq!(
            d.write(MTIME_OFFSET, 8, 1),
            Err(FabricError::Unmapped {
                addr: BASE + MTIME_OFFSET
            })
        );
        // MSWI and mtimecmp still fit in this artificial window.
        assert!(d.write(MSWI_OFFSET, 4, 1).is_ok());
        assert!(d.write(MTIMECMP_OFFSET, 8, 5).is_ok());
    }

    #[test]
    fn reset_restores_qemu_reset_values() {
        let mut d = Aclint::new(BASE, SIZE, 10_000_000);
        d.write(MSWI_OFFSET, 4, 1).unwrap();
        d.set_mtime(123);
        d.set_mtimecmp(0, 456);
        assert!(!d.mtip(0));
        d.reset();
        assert!(!d.msip(0));
        assert_eq!(d.mtime(), 0);
        assert_eq!(d.mtimecmp(0), 0);
        assert!(d.mtip(0));
        assert_eq!(d.read(MTIME_OFFSET, 8).unwrap(), 0);
        // Reset must not change the window or timebase.
        assert_eq!(d.base(), BASE);
        assert_eq!(d.size(), SIZE);
        assert_eq!(d.timebase_hz(), 10_000_000);
    }

    #[test]
    fn multi_hart_mswi_and_mtimecmp_are_per_hart() {
        let mut d = Aclint::virt_with_harts(2);
        assert_eq!(d.harts(), 2);
        // Independent MSWI registers at +0x0 and +0x4.
        d.write(MSWI_OFFSET, 4, 1).unwrap();
        assert!(d.msip(0) && !d.msip(1));
        d.write(MSWI_OFFSET + 4, 4, 1).unwrap();
        assert!(d.msip(0) && d.msip(1));
        assert_eq!(d.read(MSWI_OFFSET + 4, 4).unwrap(), 1);
        d.write(MSWI_OFFSET, 4, 0).unwrap();
        assert!(!d.msip(0) && d.msip(1));
        // Independent mtimecmp registers at +0x4000 and +0x4008.
        d.write(MTIMECMP_OFFSET, 8, 10).unwrap();
        d.write(MTIMECMP_OFFSET + 8, 8, 5).unwrap();
        assert_eq!(d.mtimecmp(0), 10);
        assert_eq!(d.mtimecmp(1), 5);
        assert_eq!(d.read(MTIMECMP_OFFSET + 8, 4).unwrap(), 5);
        assert_eq!(d.read(MTIMECMP_OFFSET + 12, 4).unwrap(), 0);
        d.write(MTIMECMP_OFFSET + 8, 4, 0x89ab_cdef).unwrap();
        d.write(MTIMECMP_OFFSET + 12, 4, 0x0123_4567).unwrap();
        assert_eq!(d.mtimecmp(1), 0x0123_4567_89ab_cdef);
        assert_eq!(d.mtimecmp(0), 10);
        // Shared mtime gates each hart's MTIP independently.
        assert_eq!(d.mtime(), 0);
        assert!(!d.mtip(0) && !d.mtip(1));
        d.set_mtime(5);
        d.set_mtimecmp(1, 3);
        assert!(!d.mtip(0) && d.mtip(1));
        d.set_mtimecmp(0, 5);
        assert!(d.mtip(0) && d.mtip(1));
        d.set_mtimecmp(0, 6);
        assert!(!d.mtip(0) && d.mtip(1));
        d.tick(1);
        assert!(d.mtip(0) && d.mtip(1));
        // Hart 2 does not exist: MSWI +8 and mtimecmp +0x4010 are bad accesses.
        assert_eq!(d.read(MSWI_OFFSET + 8, 4), Err(bad(0x8, 4, false)));
        assert_eq!(d.write(MSWI_OFFSET + 8, 4, 1), Err(bad(0x8, 4, true)));
        assert_eq!(d.read(MTIMECMP_OFFSET + 16, 8), Err(bad(0x4010, 8, false)));
        assert_eq!(
            d.write(MTIMECMP_OFFSET + 16, 4, 1),
            Err(bad(0x4010, 4, true))
        );
        // Out-of-range API accessors are inert.
        assert!(!d.msip(2));
        assert!(!d.mtip(2));
        assert_eq!(d.mtimecmp(2), 0);
        d.set_mtimecmp(2, 1);
        d.set_msip(2, true);
        assert_eq!(d.mtimecmp(2), 0);
        // Reset clears every hart's state.
        d.reset();
        assert!(!d.msip(0) && !d.msip(1));
        assert_eq!(d.mtimecmp(0), 0);
        assert_eq!(d.mtimecmp(1), 0);
        assert_eq!(d.mtime(), 0);
        assert!(d.mtip(0) && d.mtip(1));
        assert_eq!(d.harts(), 2);
    }

    #[test]
    fn device_trait_forwards_accesses() {
        let mut d = dev();
        let dev: &mut dyn Device = &mut d;
        assert_eq!(dev.base(), BASE);
        assert_eq!(dev.size(), SIZE);
        assert!(dev.contains(BASE + MTIME_OFFSET));
        assert_eq!(dev.offset_of(BASE + MTIME_OFFSET), Some(MTIME_OFFSET));
        dev.write(MSWI_OFFSET, 4, 1).unwrap();
        assert_eq!(dev.read(MSWI_OFFSET, 4).unwrap(), 1);
        dev.write(MTIME_OFFSET, 8, 42).unwrap();
        assert_eq!(dev.read(MTIME_OFFSET, 8).unwrap(), 42);
    }

    #[test]
    fn peek_matches_read_without_mutation() {
        let mut d = dev();
        d.write(MSWI_OFFSET, 4, 1).unwrap();
        d.write(MTIME_OFFSET, 8, 0x1_0000_0042).unwrap();
        assert_eq!(d.peek(MSWI_OFFSET, 4), Ok(1));
        assert_eq!(d.peek(MTIME_OFFSET, 8), Ok(0x1_0000_0042));
        assert_eq!(d.peek(MTIME_OFFSET, 4), Ok(0x42));
        assert_eq!(d.peek(MTIME_HI_OFFSET, 4), Ok(1));
        assert_eq!(d.peek(MTIME_OFFSET, 2), Err(bad(MTIME_OFFSET, 2, false)));
        assert_eq!(d.peek(0x1_0000, 4), Err(unmapped(0x1_0000)));
    }
}
