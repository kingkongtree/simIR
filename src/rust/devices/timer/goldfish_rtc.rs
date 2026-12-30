// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Goldfish RTC at QEMU `virt` `0x0010_1000` (PLIC source 11).
//!
//! The oracle DTB describes `rtc@101000` (`google,goldfish-rtc`, 4 KiB window,
//! `interrupts = <11>`). Linux's `rtc-goldfish` driver reads wall time with 32-bit
//! `readl`/`writel` accesses and uses the alarm interrupt. Registers (all 32-bit):
//!
//! | Offset | Name | Read | Write |
//! |---|---|---|---|
//! | `0x00` | TIME_LOW | low 32 bits of the ns counter; latches the current high word | set low 32 bits of the counter |
//! | `0x04` | TIME_HIGH | high word latched by the last TIME_LOW read | set high 32 bits of the counter |
//! | `0x08` | ALARM_LOW | low 32 bits of the alarm | set low 32 bits, then arm/re-arm the alarm |
//! | `0x0c` | ALARM_HIGH | high 32 bits of the alarm | set high 32 bits only (does not arm) |
//! | `0x10` | IRQ_ENABLED | 0 or 1 | store bit 0; gates the alarm IRQ |
//! | `0x14` | CLEAR_ALARM | 0 | disarm the alarm (does not clear pending) |
//! | `0x18` | ALARM_STATUS | 1 while an alarm is armed | ignored |
//! | `0x1c` | CLEAR_INTERRUPT | 0 | clear the pending alarm interrupt |
//!
//! # Time and alarm model
//!
//! The counter is in nanoseconds, starts at 0 and has no host clock: it advances only via
//! [`GoldfishRtc::tick`] (nanoseconds) or [`GoldfishRtc::tick_ticks`] (10 MHz QEMU-virt
//! ticks, 100 ns each). Writes to TIME_LOW/TIME_HIGH adjust the counter, matching QEMU's
//! tick-offset adjustment.
//!
//! The alarm semantics mirror QEMU `hw/rtc/goldfish_rtc.c`:
//! - Writing ALARM_LOW programs the full 64-bit alarm and arms it: if `alarm <= now` the
//!   alarm fires immediately; otherwise ALARM_STATUS reads 1 until it fires or is cleared.
//! - Writing ALARM_HIGH only updates the high word and does not arm or re-arm (Linux always
//!   writes ALARM_HIGH then ALARM_LOW).
//! - Firing clears ALARM_STATUS and sets the pending interrupt; `irq()` is
//!   `pending & IRQ_ENABLED`. Pending is sticky across IRQ_ENABLED changes and is cleared only
//!   by CLEAR_INTERRUPT (or reset); CLEAR_ALARM only disarms.
//! - A tick fires the alarm when the counter reaches or passes `alarm`; setting the counter
//!   past an armed alarm likewise fires it (QEMU's timer expiry is immediately due).
//!
//! [`GoldfishRtc::reset`] clears the counter, alarm, status, pending and enable bits. The
//! original QEMU RTC powers up at the host wall clock; simIR deliberately uses 0 for
//! determinism (Linux reads it and sets the system clock; that value is not a boot gate).

use fabric::{Device, FabricError, Window};

use crate::codec::{DeviceStateError, StateDecoder, put_bool, put_u32, put_u64};
use crate::virt;

/// TIME_LOW register offset: low 32 bits of the ns counter, and high-word latch on read.
pub const TIME_LOW: u64 = 0x00;
/// TIME_HIGH register offset: high 32 bits of the ns counter (latched).
pub const TIME_HIGH: u64 = 0x04;
/// ALARM_LOW register offset: low 32 bits of the alarm; write arms the alarm.
pub const ALARM_LOW: u64 = 0x08;
/// ALARM_HIGH register offset: high 32 bits of the alarm; write does not arm.
pub const ALARM_HIGH: u64 = 0x0c;
/// IRQ_ENABLED register offset: bit 0 gates the alarm IRQ.
pub const IRQ_ENABLED: u64 = 0x10;
/// CLEAR_ALARM register offset: write disarms the alarm.
pub const CLEAR_ALARM: u64 = 0x14;
/// ALARM_STATUS register offset: reads 1 while an alarm is armed.
pub const ALARM_STATUS: u64 = 0x18;
/// CLEAR_INTERRUPT register offset: write clears the pending alarm interrupt.
pub const CLEAR_INTERRUPT: u64 = 0x1c;

/// Goldfish RTC with a deterministic nanosecond counter and alarm IRQ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoldfishRtc {
    window: Window,
    time_ns: u64,
    time_high_latch: u32,
    alarm_ns: u64,
    alarm_running: bool,
    irq_pending: bool,
    irq_enabled: bool,
    timebase_hz: u64,
    /// Exact nanoseconds per tick when `1e9 % timebase_hz == 0`; avoids per-step u128 division.
    ns_per_tick: Option<u64>,
}

impl GoldfishRtc {
    /// Build a Goldfish RTC in `[base, base + size)` with the counter and alarm cleared.
    ///
    /// The standard QEMU-virt device is `GoldfishRtc::new(0x0010_1000, 0x1000)`, or
    /// [`GoldfishRtc::virt`].
    pub const fn new(base: u64, size: u64) -> Self {
        Self::with_timebase(base, size, virt::TIMEBASE_HZ)
    }

    /// Build an RTC whose tick input uses the board's `timebase-frequency`.
    pub const fn with_timebase(base: u64, size: u64, timebase_hz: u64) -> Self {
        assert!(timebase_hz > 0, "RTC timebase must be non-zero");
        Self {
            window: Window::new(base, size),
            time_ns: 0,
            time_high_latch: 0,
            alarm_ns: 0,
            alarm_running: false,
            irq_pending: false,
            irq_enabled: false,
            timebase_hz,
            ns_per_tick: if 1_000_000_000u64.is_multiple_of(timebase_hz) {
                Some(1_000_000_000u64 / timebase_hz)
            } else {
                None
            },
        }
    }

    /// QEMU `virt` Goldfish RTC: base `0x0010_1000`, size `0x1000`, PLIC source 11.
    pub const fn virt() -> Self {
        Self::new(virt::RTC_BASE, virt::RTC_SIZE)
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

    /// Current counter value in nanoseconds.
    pub const fn time_ns(&self) -> u64 {
        self.time_ns
    }

    /// Current 64-bit alarm value in nanoseconds.
    pub const fn alarm_ns(&self) -> u64 {
        self.alarm_ns
    }

    /// Alarm interrupt level for PLIC source 11: `irq_pending && IRQ_ENABLED`.
    pub const fn irq(&self) -> bool {
        self.irq_pending && self.irq_enabled
    }

    /// Advance the counter by `ns` nanoseconds (wrapping at 64 bits) and fire a due alarm.
    pub fn tick(&mut self, ns: u64) {
        self.time_ns = self.time_ns.wrapping_add(ns);
        self.check_alarm();
    }

    /// Advance the counter by `ticks` board-timebase ticks, then fire a due alarm.
    #[inline]
    pub fn tick_ticks(&mut self, ticks: u64) {
        let ns = match self.ns_per_tick {
            Some(scale) => ticks.wrapping_mul(scale),
            None => (u128::from(ticks) * 1_000_000_000u128 / u128::from(self.timebase_hz)) as u64,
        };
        self.tick(ns);
    }

    /// Advance the counter and report whether the alarm interrupt level changed.
    #[inline]
    pub fn tick_ticks_reports_irq(&mut self, ticks: u64) -> bool {
        let before = self.irq();
        self.tick_ticks(ticks);
        before != self.irq()
    }

    /// Raw ticks until an armed alarm can fire (or `Some(0)` when it is already due / the
    /// timebase cannot express exact ticks), or `None` while no alarm is armed.
    #[inline]
    pub fn next_alarm_change_ticks(&self) -> Option<u64> {
        if !self.alarm_running {
            return None;
        }
        if self.time_ns >= self.alarm_ns {
            return Some(0);
        }
        let Some(scale) = self.ns_per_tick else {
            return Some(0);
        };
        let remaining = self.alarm_ns - self.time_ns;
        Some(remaining.div_ceil(scale).max(1))
    }

    /// Restore reset state: counter 0, alarm 0, disarmed, no pending interrupt, IRQ disabled,
    /// high-word latch 0. The window is unchanged.
    pub fn reset(&mut self) {
        self.time_ns = 0;
        self.time_high_latch = 0;
        self.alarm_ns = 0;
        self.alarm_running = false;
        self.irq_pending = false;
        self.irq_enabled = false;
    }

    /// Canonical checkpoint state (ADR 0011): counter, latch, alarm and IRQ flags.
    pub fn encode_state(&self, out: &mut Vec<u8>) -> Result<(), DeviceStateError> {
        put_u64(out, self.time_ns);
        put_u32(out, self.time_high_latch);
        put_u64(out, self.alarm_ns);
        put_bool(out, self.alarm_running);
        put_bool(out, self.irq_pending);
        put_bool(out, self.irq_enabled);
        put_u64(out, self.timebase_hz);
        Ok(())
    }

    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceStateError> {
        let mut decoder = StateDecoder::new(bytes);
        let time_ns = decoder.u64()?;
        let time_high_latch = decoder.u32()?;
        let alarm_ns = decoder.u64()?;
        let alarm_running = decoder.bool("rtc.alarm_running")?;
        let irq_pending = decoder.bool("rtc.irq_pending")?;
        let irq_enabled = decoder.bool("rtc.irq_enabled")?;
        let timebase_hz = decoder.u64()?;
        if timebase_hz != self.timebase_hz {
            return Err(DeviceStateError::ShapeMismatch("rtc timebase_hz"));
        }
        decoder.finish()?;
        self.time_ns = time_ns;
        self.time_high_latch = time_high_latch;
        self.alarm_ns = alarm_ns;
        self.alarm_running = alarm_running;
        self.irq_pending = irq_pending;
        self.irq_enabled = irq_enabled;
        Ok(())
    }

    fn check_alarm(&mut self) {
        if self.alarm_running && self.time_ns >= self.alarm_ns {
            self.alarm_running = false;
            self.irq_pending = true;
        }
    }

    fn arm_alarm(&mut self) {
        if self.alarm_ns <= self.time_ns {
            // Alarm is due now: fire immediately (QEMU goldfish_rtc_set_alarm).
            self.alarm_running = false;
            self.irq_pending = true;
        } else {
            self.alarm_running = true;
        }
    }

    /// Side-effect-free peek with the same register map and errors as [`GoldfishRtc::read`].
    ///
    /// Unlike [`GoldfishRtc::read`], TIME_LOW does not latch the high word and TIME_HIGH
    /// returns the live high word, so a debugger probe never mutates the torn-read latch.
    pub fn peek(&self, offset: u64, width: u32) -> Result<u64, FabricError> {
        self.window.check(offset, width)?;
        if width != 4 {
            return Err(self.window.bad(offset, width, false));
        }
        match offset {
            TIME_LOW => Ok(self.time_ns & 0xffff_ffff),
            TIME_HIGH => Ok(self.time_ns >> 32),
            ALARM_LOW => Ok(self.alarm_ns & 0xffff_ffff),
            ALARM_HIGH => Ok(self.alarm_ns >> 32),
            IRQ_ENABLED => Ok(u64::from(self.irq_enabled)),
            ALARM_STATUS => Ok(u64::from(self.alarm_running)),
            CLEAR_ALARM | CLEAR_INTERRUPT => Ok(0),
            _ => Err(self.window.bad(offset, width, false)),
        }
    }

    /// Read a 32-bit register at `offset` relative to the base.
    ///
    /// Reading TIME_LOW latches the current high 32 bits for subsequent TIME_HIGH reads (a
    /// torn-read guard used by Linux). Reads of CLEAR_ALARM/CLEAR_INTERRUPT return 0.
    pub fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        self.window.check(offset, width)?;
        if width != 4 {
            return Err(self.window.bad(offset, width, false));
        }
        match offset {
            TIME_LOW => {
                self.time_high_latch = (self.time_ns >> 32) as u32;
                Ok(self.time_ns & 0xffff_ffff)
            }
            TIME_HIGH => Ok(u64::from(self.time_high_latch)),
            ALARM_LOW => Ok(self.alarm_ns & 0xffff_ffff),
            ALARM_HIGH => Ok(self.alarm_ns >> 32),
            IRQ_ENABLED => Ok(u64::from(self.irq_enabled)),
            ALARM_STATUS => Ok(u64::from(self.alarm_running)),
            CLEAR_ALARM | CLEAR_INTERRUPT => Ok(0),
            _ => Err(self.window.bad(offset, width, false)),
        }
    }

    /// Write a 32-bit register at `offset` relative to the base.
    ///
    /// TIME_LOW/TIME_HIGH adjust the counter and fire an armed alarm that is now due.
    /// ALARM_LOW programs and arms the alarm; ALARM_HIGH only updates the high word.
    /// IRQ_ENABLED stores bit 0. CLEAR_ALARM disarms; CLEAR_INTERRUPT clears pending.
    /// ALARM_STATUS is read-only and ignores writes.
    pub fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        self.window.check(offset, width)?;
        if width != 4 {
            return Err(self.window.bad(offset, width, true));
        }
        let word = value as u32;
        match offset {
            TIME_LOW => {
                self.time_ns = (self.time_ns & 0xffff_ffff_0000_0000) | u64::from(word);
                self.check_alarm();
            }
            TIME_HIGH => {
                self.time_ns = (u64::from(word) << 32) | (self.time_ns & 0xffff_ffff);
                self.check_alarm();
            }
            ALARM_LOW => {
                self.alarm_ns = (self.alarm_ns & 0xffff_ffff_0000_0000) | u64::from(word);
                self.arm_alarm();
            }
            ALARM_HIGH => {
                self.alarm_ns = (self.alarm_ns & 0xffff_ffff) | (u64::from(word) << 32);
            }
            IRQ_ENABLED => self.irq_enabled = word & 1 != 0,
            CLEAR_ALARM => self.alarm_running = false,
            CLEAR_INTERRUPT => self.irq_pending = false,
            // ALARM_STATUS is read-only; QEMU logs and ignores the write.
            ALARM_STATUS => {}
            _ => return Err(self.window.bad(offset, width, true)),
        }
        Ok(())
    }
}

impl Device for GoldfishRtc {
    fn base(&self) -> u64 {
        self.window.base()
    }

    fn size(&self) -> u64 {
        self.window.size()
    }

    fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        GoldfishRtc::read(self, offset, width)
    }

    fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        GoldfishRtc::write(self, offset, width, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::virt;

    const BASE: u64 = virt::RTC_BASE;

    fn dev() -> GoldfishRtc {
        GoldfishRtc::virt()
    }

    fn wr(d: &mut GoldfishRtc, offset: u64, value: u32) {
        d.write(offset, 4, u64::from(value)).unwrap();
    }

    fn rd(d: &mut GoldfishRtc, offset: u64) -> u32 {
        d.read(offset, 4).unwrap() as u32
    }

    fn bad(offset: u64, width: u32, write: bool) -> FabricError {
        FabricError::BadAccess {
            addr: BASE + offset,
            width,
            write,
        }
    }

    #[test]
    fn reset_state_is_zero_and_quiet() {
        let mut d = dev();
        assert_eq!(d.base(), BASE);
        assert_eq!(d.size(), virt::RTC_SIZE);
        assert_eq!(d.time_ns(), 0);
        assert_eq!(d.alarm_ns(), 0);
        assert!(!d.irq());
        assert_eq!(rd(&mut d, TIME_LOW), 0);
        assert_eq!(rd(&mut d, TIME_HIGH), 0);
        assert_eq!(rd(&mut d, ALARM_LOW), 0);
        assert_eq!(rd(&mut d, ALARM_HIGH), 0);
        assert_eq!(rd(&mut d, IRQ_ENABLED), 0);
        assert_eq!(rd(&mut d, ALARM_STATUS), 0);
        assert_eq!(rd(&mut d, CLEAR_ALARM), 0);
        assert_eq!(rd(&mut d, CLEAR_INTERRUPT), 0);
        assert!(d.contains(BASE));
        assert!(d.contains(BASE + virt::RTC_SIZE - 1));
        assert!(!d.contains(BASE + virt::RTC_SIZE));
        assert_eq!(d.offset_of(BASE + ALARM_STATUS), Some(ALARM_STATUS));
    }

    #[test]
    fn time_low_latches_high_word_for_torn_read_guard() {
        let mut d = dev();
        // At reset, TIME_HIGH returns the latch (0) even before any TIME_LOW read.
        assert_eq!(rd(&mut d, TIME_HIGH), 0);
        d.tick(0x1_0000_1234);
        assert_eq!(d.time_ns(), 0x1_0000_1234);
        // TIME_LOW latches high = 1 and returns the low word.
        assert_eq!(rd(&mut d, TIME_LOW), 0x1234);
        // Tick across a 32-bit boundary before reading TIME_HIGH: the latch keeps the old
        // high word, so a low/high reader sees a consistent snapshot.
        d.tick(0x2_0000_0000);
        assert_eq!(d.time_ns(), 0x3_0000_1234);
        assert_eq!(rd(&mut d, TIME_HIGH), 1);
        // A fresh TIME_LOW read latches high = 3; TIME_HIGH now returns 3.
        assert_eq!(rd(&mut d, TIME_LOW), 0x1234);
        assert_eq!(rd(&mut d, TIME_HIGH), 3);
    }

    #[test]
    fn time_writes_adjust_counter_and_preserve_other_half() {
        let mut d = dev();
        // Linux set_time writes TIME_HIGH then TIME_LOW.
        wr(&mut d, TIME_HIGH, 2);
        wr(&mut d, TIME_LOW, 1);
        assert_eq!(d.time_ns(), 0x2_0000_0001);
        assert_eq!(rd(&mut d, TIME_LOW), 1);
        assert_eq!(rd(&mut d, TIME_HIGH), 2);
        // Low write preserves the high half.
        wr(&mut d, TIME_LOW, 0xdead_beef);
        assert_eq!(d.time_ns(), 0x2_dead_beef);
        assert_eq!(rd(&mut d, TIME_LOW), 0xdead_beef);
        assert_eq!(rd(&mut d, TIME_HIGH), 2);
        // High write preserves the low half; TIME_HIGH returns the stale latch until
        // TIME_LOW is read again.
        wr(&mut d, TIME_HIGH, 7);
        assert_eq!(d.time_ns(), 0x7_dead_beef);
        assert_eq!(
            rd(&mut d, TIME_HIGH),
            2,
            "latch is only refreshed by TIME_LOW"
        );
        assert_eq!(rd(&mut d, TIME_LOW), 0xdead_beef);
        assert_eq!(rd(&mut d, TIME_HIGH), 7);
    }

    #[test]
    fn tick_ticks_uses_the_10mhz_timebase() {
        assert_eq!(virt::NS_PER_TICK, 100);
        let mut d = dev();
        d.tick(0);
        assert_eq!(d.time_ns(), 0);
        d.tick_ticks(1);
        assert_eq!(d.time_ns(), 100);
        d.tick_ticks(10_000_000);
        assert_eq!(d.time_ns(), 1_000_000_100, "10M ticks = 1 second");
        d.tick(999_999_900);
        assert_eq!(d.time_ns(), 2_000_000_000);
    }

    #[test]
    fn alarm_arms_at_future_time_and_fires_on_exact_expiry() {
        let mut d = dev();
        wr(&mut d, IRQ_ENABLED, 1);
        assert!(!d.irq());
        wr(&mut d, ALARM_HIGH, 0);
        wr(&mut d, ALARM_LOW, 100);
        assert_eq!(d.alarm_ns(), 100);
        assert_eq!(rd(&mut d, ALARM_LOW), 100);
        assert_eq!(rd(&mut d, ALARM_HIGH), 0);
        assert_eq!(rd(&mut d, ALARM_STATUS), 1, "alarm is armed");
        assert!(!d.irq());
        d.tick(99);
        assert_eq!(rd(&mut d, ALARM_STATUS), 1);
        assert!(!d.irq());
        d.tick(1);
        assert_eq!(rd(&mut d, ALARM_STATUS), 0, "alarm fired");
        assert!(d.irq(), "pending & enabled");
        assert_eq!(d.alarm_ns(), 100, "alarm value is retained after firing");
        // CLEAR_INTERRUPT drops the line; status stays 0.
        wr(&mut d, CLEAR_INTERRUPT, 1);
        assert!(!d.irq());
        assert_eq!(rd(&mut d, ALARM_STATUS), 0);
        // Ticking further does not re-fire a fired alarm.
        d.tick(1_000);
        assert!(!d.irq());
    }

    #[test]
    fn alarm_at_or_before_now_fires_immediately() {
        let mut d = dev();
        d.tick(50);
        wr(&mut d, IRQ_ENABLED, 1);
        // Alarm exactly at the current counter value fires on write (alarm <= now).
        wr(&mut d, ALARM_LOW, 50);
        assert_eq!(rd(&mut d, ALARM_STATUS), 0);
        assert!(d.irq());
        wr(&mut d, CLEAR_INTERRUPT, 1);
        assert!(!d.irq());
        // Alarm in the past fires immediately too.
        wr(&mut d, ALARM_LOW, 10);
        assert_eq!(rd(&mut d, ALARM_STATUS), 0);
        assert!(d.irq());
        // With IRQ disabled the alarm still fires and pends; enabling raises the line.
        wr(&mut d, IRQ_ENABLED, 0);
        wr(&mut d, CLEAR_INTERRUPT, 1);
        wr(&mut d, ALARM_LOW, 0);
        assert!(!d.irq());
        assert_eq!(rd(&mut d, ALARM_STATUS), 0);
        wr(&mut d, IRQ_ENABLED, 1);
        assert!(d.irq(), "pending alarm becomes visible when enabled");
    }

    #[test]
    fn irq_enabled_gates_pending_and_pending_survives_disable() {
        let mut d = dev();
        // Fire an alarm at t=0 while disabled.
        wr(&mut d, ALARM_LOW, 0);
        assert_eq!(rd(&mut d, ALARM_STATUS), 0);
        assert!(!d.irq(), "pending alarm not enabled");
        d.tick(1);
        wr(&mut d, IRQ_ENABLED, 1);
        assert!(d.irq());
        wr(&mut d, IRQ_ENABLED, 0);
        assert!(!d.irq());
        // Pending is sticky across enable toggles.
        wr(&mut d, IRQ_ENABLED, 1);
        assert!(d.irq());
        // Only bit 0 is stored.
        wr(&mut d, IRQ_ENABLED, 0xffff_fffe);
        assert_eq!(rd(&mut d, IRQ_ENABLED), 0);
        assert!(!d.irq());
        wr(&mut d, IRQ_ENABLED, 0xffff_ffff);
        assert_eq!(rd(&mut d, IRQ_ENABLED), 1);
        assert!(d.irq(), "pending was retained while disabled");
        // CLEAR_INTERRUPT ignores its written value and clears pending.
        wr(&mut d, CLEAR_INTERRUPT, 0);
        assert!(!d.irq());
        assert_eq!(rd(&mut d, IRQ_ENABLED), 1);
    }

    #[test]
    fn clear_alarm_disarms_without_clearing_pending() {
        let mut d = dev();
        wr(&mut d, IRQ_ENABLED, 1);
        wr(&mut d, ALARM_LOW, 100);
        assert_eq!(rd(&mut d, ALARM_STATUS), 1);
        wr(&mut d, CLEAR_ALARM, 1);
        assert_eq!(rd(&mut d, ALARM_STATUS), 0);
        assert!(
            !d.irq(),
            "clearing a future alarm does not raise the interrupt"
        );
        d.tick(1_000);
        assert!(!d.irq(), "disarmed alarm never fires");
        // CLEAR_ALARM leaves a pending interrupt untouched; CLEAR_INTERRUPT clears it.
        wr(&mut d, ALARM_LOW, 0);
        assert!(d.irq());
        wr(&mut d, CLEAR_ALARM, 1);
        assert_eq!(rd(&mut d, ALARM_STATUS), 0);
        assert!(d.irq());
        wr(&mut d, CLEAR_INTERRUPT, 1);
        assert!(!d.irq());
    }

    #[test]
    fn alarm_high_alone_does_not_arm_or_fire() {
        let mut d = dev();
        wr(&mut d, IRQ_ENABLED, 1);
        wr(&mut d, ALARM_HIGH, 1);
        assert_eq!(rd(&mut d, ALARM_HIGH), 1);
        assert_eq!(rd(&mut d, ALARM_STATUS), 0, "ALARM_HIGH does not arm");
        d.tick(0x1_0000_0000);
        assert!(
            !d.irq(),
            "no alarm was armed, so reaching the value does not fire"
        );
        // ALARM_LOW completes the 64-bit alarm and arms it; it is at now -> fires.
        wr(&mut d, ALARM_LOW, 0);
        assert_eq!(rd(&mut d, ALARM_STATUS), 0);
        assert!(d.irq());
    }

    #[test]
    fn alarm_64bit_across_32bit_boundary() {
        let mut d = dev();
        wr(&mut d, IRQ_ENABLED, 1);
        wr(&mut d, ALARM_HIGH, 1);
        wr(&mut d, ALARM_LOW, 0x64);
        assert_eq!(d.alarm_ns(), 0x1_0000_0064);
        assert_eq!(rd(&mut d, ALARM_LOW), 0x64);
        assert_eq!(rd(&mut d, ALARM_HIGH), 1);
        assert_eq!(rd(&mut d, ALARM_STATUS), 1);
        d.tick(0xffff_ffff);
        assert_eq!(d.time_ns(), 0xffff_ffff);
        assert_eq!(rd(&mut d, ALARM_STATUS), 1);
        assert!(!d.irq());
        d.tick(0x65);
        assert_eq!(d.time_ns(), 0x1_0000_0064);
        assert_eq!(rd(&mut d, ALARM_STATUS), 0);
        assert!(d.irq());
    }

    #[test]
    fn rearm_after_firing_and_ignore_stale_pending() {
        let mut d = dev();
        wr(&mut d, IRQ_ENABLED, 1);
        wr(&mut d, ALARM_LOW, 100);
        d.tick(100);
        assert!(d.irq());
        wr(&mut d, CLEAR_INTERRUPT, 1);
        assert!(!d.irq());
        // Re-arm at a later time; the still-zeroed pending bit means a quiet line.
        wr(&mut d, ALARM_LOW, 200);
        assert_eq!(rd(&mut d, ALARM_STATUS), 1);
        assert!(!d.irq());
        d.tick(99);
        assert!(!d.irq());
        d.tick(1);
        assert!(d.irq());
        assert_eq!(rd(&mut d, ALARM_STATUS), 0);
        // Re-arming an alarm at/below now fires immediately, even if it was already armed.
        d.tick(500);
        wr(&mut d, ALARM_LOW, 300);
        assert_eq!(rd(&mut d, ALARM_STATUS), 0);
        assert!(d.irq());
    }

    #[test]
    fn setting_time_past_an_armed_alarm_fires_it() {
        let mut d = dev();
        wr(&mut d, IRQ_ENABLED, 1);
        wr(&mut d, ALARM_LOW, 100);
        assert_eq!(rd(&mut d, ALARM_STATUS), 1);
        // Jump the counter past the alarm via TIME_LOW: the alarm is now due.
        wr(&mut d, TIME_LOW, 200);
        assert_eq!(rd(&mut d, ALARM_STATUS), 0);
        assert!(d.irq());
        wr(&mut d, CLEAR_INTERRUPT, 1);
        assert!(!d.irq());
        // Same via TIME_HIGH: arm at 0x1_0000_0064, advance high to 1 (still before), then
        // low to 200 (past).
        wr(&mut d, TIME_LOW, 0);
        wr(&mut d, ALARM_HIGH, 1);
        wr(&mut d, ALARM_LOW, 100);
        assert_eq!(d.alarm_ns(), 0x1_0000_0064);
        assert_eq!(rd(&mut d, ALARM_STATUS), 1);
        wr(&mut d, TIME_HIGH, 1);
        assert_eq!(d.time_ns(), 0x1_0000_0000);
        assert_eq!(rd(&mut d, ALARM_STATUS), 1, "not due yet at 0x1_0000_0000");
        assert!(!d.irq());
        wr(&mut d, TIME_LOW, 200);
        assert_eq!(d.time_ns(), 0x1_0000_00c8);
        assert_eq!(rd(&mut d, ALARM_STATUS), 0);
        assert!(d.irq());
    }

    #[test]
    fn read_only_and_clear_register_semantics() {
        let mut d = dev();
        wr(&mut d, IRQ_ENABLED, 1);
        // ALARM_STATUS ignores writes.
        wr(&mut d, ALARM_STATUS, 1);
        assert_eq!(rd(&mut d, ALARM_STATUS), 0);
        wr(&mut d, ALARM_LOW, 50);
        wr(&mut d, ALARM_STATUS, 0);
        assert_eq!(
            rd(&mut d, ALARM_STATUS),
            1,
            "status cannot be cleared by writing it"
        );
        // CLEAR_ALARM/CLEAR_INTERRUPT read as zero.
        assert_eq!(rd(&mut d, CLEAR_ALARM), 0);
        assert_eq!(rd(&mut d, CLEAR_INTERRUPT), 0);
        // Writing CLEAR_INTERRUPT while nothing is pending is harmless.
        wr(&mut d, CLEAR_INTERRUPT, 1);
        assert!(!d.irq());
        d.tick(50);
        assert!(d.irq());
    }

    #[test]
    fn widths_offsets_and_windows_are_validated() {
        let mut d = dev();
        // All registers are 32-bit.
        for width in [1u32, 2, 8] {
            assert_eq!(d.read(TIME_LOW, width), Err(bad(TIME_LOW, width, false)));
            assert_eq!(d.write(TIME_LOW, width, 1), Err(bad(TIME_LOW, width, true)));
            assert_eq!(
                d.read(IRQ_ENABLED, width),
                Err(bad(IRQ_ENABLED, width, false))
            );
            assert_eq!(
                d.write(ALARM_LOW, width, 1),
                Err(bad(ALARM_LOW, width, true))
            );
        }
        // Unaligned and unimplemented offsets inside the page are bad accesses.
        for offset in [1u64, 2, 3, 5, 0x1e, 0x20, 0x24, 0x100, 0xffc] {
            assert_eq!(
                d.read(offset, 4),
                Err(bad(offset, 4, false)),
                "read {offset:#x}"
            );
            assert_eq!(
                d.write(offset, 4, 1),
                Err(bad(offset, 4, true)),
                "write {offset:#x}"
            );
        }
        // Outside the 4 KiB window is unmapped, including ranges crossing the end.
        assert_eq!(
            d.read(0x1000, 4),
            Err(FabricError::Unmapped {
                addr: BASE + 0x1000
            })
        );
        assert_eq!(
            d.write(0x1000, 4, 1),
            Err(FabricError::Unmapped {
                addr: BASE + 0x1000
            })
        );
        assert_eq!(
            d.read(0xffe, 4),
            Err(FabricError::Unmapped { addr: BASE + 0xffe })
        );
        assert_eq!(
            d.read(u64::MAX, 4),
            Err(FabricError::Unmapped { addr: u64::MAX })
        );
        // Error addresses follow a custom base/window.
        let custom_base = 0x5000;
        let mut custom = GoldfishRtc::new(custom_base, 0x10);
        assert!(custom.read(TIME_LOW, 4).is_ok());
        assert!(custom.write(ALARM_HIGH, 4, 1).is_ok());
        assert_eq!(custom.read(ALARM_HIGH, 4).unwrap(), 1);
        assert_eq!(
            custom.read(IRQ_ENABLED, 4),
            Err(FabricError::Unmapped {
                addr: custom_base + IRQ_ENABLED
            })
        );
        assert_eq!(
            custom.write(CLEAR_ALARM, 4, 1),
            Err(FabricError::Unmapped {
                addr: custom_base + CLEAR_ALARM
            })
        );
    }

    #[test]
    fn reset_clears_time_alarm_pending_and_enable() {
        let mut d = dev();
        wr(&mut d, IRQ_ENABLED, 1);
        wr(&mut d, ALARM_HIGH, 1);
        wr(&mut d, ALARM_LOW, 0);
        d.tick(0x1_0000_0000);
        assert!(d.irq());
        assert_eq!(d.time_ns(), 0x1_0000_0000);
        assert_eq!(rd(&mut d, ALARM_STATUS), 0);
        d.reset();
        assert_eq!(d.time_ns(), 0);
        assert_eq!(d.alarm_ns(), 0);
        assert!(!d.irq());
        assert_eq!(rd(&mut d, TIME_LOW), 0);
        assert_eq!(rd(&mut d, TIME_HIGH), 0);
        assert_eq!(rd(&mut d, ALARM_LOW), 0);
        assert_eq!(rd(&mut d, ALARM_HIGH), 0);
        assert_eq!(rd(&mut d, IRQ_ENABLED), 0);
        assert_eq!(rd(&mut d, ALARM_STATUS), 0);
        assert_eq!(d.base(), BASE);
        assert_eq!(d.size(), virt::RTC_SIZE);
        // The device works normally after reset.
        d.tick(10);
        wr(&mut d, IRQ_ENABLED, 1);
        wr(&mut d, ALARM_LOW, 20);
        d.tick(10);
        assert!(d.irq());
    }

    #[test]
    fn device_trait_forwards_accesses() {
        let mut d = dev();
        let dev: &mut dyn Device = &mut d;
        assert_eq!(dev.base(), BASE);
        assert_eq!(dev.size(), virt::RTC_SIZE);
        assert!(dev.contains(BASE + TIME_LOW));
        assert_eq!(dev.offset_of(BASE + CLEAR_INTERRUPT), Some(CLEAR_INTERRUPT));
        dev.write(IRQ_ENABLED, 4, 1).unwrap();
        assert_eq!(dev.read(IRQ_ENABLED, 4).unwrap(), 1);
        dev.write(ALARM_LOW, 4, 0).unwrap();
        assert_eq!(dev.read(ALARM_STATUS, 4).unwrap(), 0);
        assert_eq!(dev.read(IRQ_ENABLED, 4).unwrap(), 1);
    }

    #[test]
    fn peek_does_not_latch_time_high() {
        let mut d = dev();
        wr(&mut d, TIME_HIGH, 1); // time_ns = 1 << 32; latch stays 0
        assert_eq!(d.peek(TIME_LOW, 4), Ok(0));
        assert_eq!(d.peek(TIME_HIGH, 4), Ok(1));
        assert_eq!(rd(&mut d, TIME_HIGH), 0); // peek left the latch untouched
        assert_eq!(rd(&mut d, TIME_LOW), 0); // now latches high = 1
        assert_eq!(rd(&mut d, TIME_HIGH), 1);
        assert_eq!(d.peek(0x20, 4), Err(bad(0x20, 4, false)));
    }
}
