// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

use fabric::{Device, DeviceEffect, DmaRequest, FabricError};

use crate::codec::{DeviceStateError, StateDecoder, put_u8, put_u32};
use crate::{Aclint, Aplic, FwCfg, GoldfishRtc, Imsic, Plic, Uart8250, VirtioMmio};

/// Stable identity used by validation and IRQ wiring, never for hot-path string dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DeviceKind {
    TestExit,
    Aclint,
    Plic,
    Uart8250,
    GoldfishRtc,
    FwCfg,
    VirtioMmio,
    Imsic,
    Aplic,
}

impl DeviceKind {
    /// Stable kind tag shared by device state and board checkpoint sections,
    /// never used for hot-path dispatch.
    pub const fn tag(self) -> u8 {
        match self {
            Self::TestExit => 0,
            Self::Aclint => 1,
            Self::Plic => 2,
            Self::Uart8250 => 3,
            Self::GoldfishRtc => 4,
            Self::FwCfg => 5,
            Self::VirtioMmio => 6,
            Self::Imsic => 7,
            Self::Aplic => 8,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::TestExit => "test-exit",
            Self::Aclint => "aclint",
            Self::Plic => "plic",
            Self::Uart8250 => "uart8250",
            Self::GoldfishRtc => "goldfish-rtc",
            Self::FwCfg => "fw-cfg",
            Self::VirtioMmio => "virtio-mmio",
            Self::Imsic => "imsic",
            Self::Aplic => "aplic",
        }
    }
}

/// Typed device descriptions retained as the board/DTB construction contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceSpec {
    TestExit {
        base: u64,
        size: u64,
    },
    Aclint {
        base: u64,
        size: u64,
    },
    Plic {
        base: u64,
        size: u64,
        ndev: u32,
    },
    Uart8250 {
        base: u64,
        size: u64,
    },
    GoldfishRtc {
        base: u64,
        size: u64,
    },
    FwCfg {
        base: u64,
        size: u64,
    },
    VirtioMmio {
        base: u64,
        size: u64,
    },
    Imsic {
        base: u64,
        size: u64,
        num_ids: u32,
        mmode: bool,
        /// Supervisor guest interrupt files per hart (0..=7; M-level IMSICs have none).
        guests: u8,
    },
    Aplic {
        base: u64,
        size: u64,
        num_sources: u32,
        iprio_bits: u32,
        msimode: bool,
        mmode: bool,
        children: bool,
    },
}

impl DeviceSpec {
    pub const fn base_size(&self) -> (u64, u64) {
        match *self {
            Self::TestExit { base, size }
            | Self::Aclint { base, size }
            | Self::Plic { base, size, .. }
            | Self::Uart8250 { base, size }
            | Self::GoldfishRtc { base, size }
            | Self::FwCfg { base, size }
            | Self::VirtioMmio { base, size } => (base, size),
            Self::Imsic { base, size, .. } | Self::Aplic { base, size, .. } => (base, size),
        }
    }

    pub const fn device_kind(&self) -> DeviceKind {
        match self {
            Self::TestExit { .. } => DeviceKind::TestExit,
            Self::Aclint { .. } => DeviceKind::Aclint,
            Self::Plic { .. } => DeviceKind::Plic,
            Self::Uart8250 { .. } => DeviceKind::Uart8250,
            Self::GoldfishRtc { .. } => DeviceKind::GoldfishRtc,
            Self::FwCfg { .. } => DeviceKind::FwCfg,
            Self::VirtioMmio { .. } => DeviceKind::VirtioMmio,
            Self::Imsic { .. } => DeviceKind::Imsic,
            Self::Aplic { .. } => DeviceKind::Aplic,
        }
    }

    pub const fn kind(&self) -> &'static str {
        self.device_kind().name()
    }

    pub fn range(&self) -> (u64, u64) {
        let (base, size) = self.base_size();
        (base, base.saturating_add(size))
    }

    pub fn base(&self) -> u64 {
        self.range().0
    }

    pub fn end(&self) -> u64 {
        self.range().1
    }
}

/// Native sifive_test/syscon finisher. Only pass/fail statuses become effects; reset and
/// unknown writes are accepted and ignored exactly like the previous machine implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestExit {
    base: u64,
    size: u64,
    exit: Option<u32>,
}

impl TestExit {
    pub const fn new(base: u64, size: u64) -> Self {
        Self {
            base,
            size,
            exit: None,
        }
    }

    pub const fn exit(&self) -> Option<u32> {
        self.exit
    }

    pub fn clear(&mut self) {
        self.exit = None;
    }

    /// Canonical product state: tag 0 = no exit, tag 1 + u32 = latched exit word.
    pub fn encode_state(&self, out: &mut Vec<u8>) -> Result<(), DeviceStateError> {
        match self.exit {
            None => put_u8(out, 0),
            Some(value) => {
                put_u8(out, 1);
                put_u32(out, value);
            }
        }
        Ok(())
    }

    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceStateError> {
        let mut decoder = StateDecoder::new(bytes);
        let exit = match decoder.u8()? {
            0 => None,
            1 => {
                let value = decoder.u32()?;
                if !matches!(value & 0xffff, 0x5555 | 0x3333) {
                    return Err(DeviceStateError::Invalid("test-exit status"));
                }
                Some(value)
            }
            tag => {
                return Err(DeviceStateError::BadTag {
                    field: "test-exit.state",
                    value: u64::from(tag),
                });
            }
        };
        decoder.finish()?;
        self.exit = exit;
        Ok(())
    }

    fn bad(&self, offset: u64, width: u32, write: bool) -> FabricError {
        FabricError::BadAccess {
            addr: self.base.saturating_add(offset),
            width,
            write,
        }
    }
}

impl Device for TestExit {
    fn base(&self) -> u64 {
        self.base
    }

    fn size(&self) -> u64 {
        self.size
    }

    fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        if offset
            .checked_add(u64::from(width))
            .is_none_or(|end| end > self.size)
        {
            return Err(self.bad(offset, width, false));
        }
        Ok(0)
    }

    fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        if offset != 0 || width != 4 {
            return Err(self.bad(offset, width, true));
        }
        let word = value as u32;
        if matches!(word & 0xffff, 0x5555 | 0x3333) {
            self.exit = Some(word);
        }
        Ok(())
    }
}

/// Construction-time native frontend slot. Matching this enum is static dispatch; no device
/// name, compatible string or IR node is inspected by the execution loop.
// One bounded PLIC instance per board stays inline: cold construction owns the enum and MMIO
// uses static dispatch without a heap indirection. Splitting the large state out would only
// satisfy a size heuristic at the cost of the kernel's hot-path shape.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeDevice {
    TestExit(TestExit),
    Aclint(Aclint),
    Plic(Plic),
    Uart8250(Uart8250),
    GoldfishRtc(GoldfishRtc),
    FwCfg(FwCfg),
    VirtioMmio(VirtioMmio),
    Imsic(Imsic),
    Aplic(Aplic),
}

impl NativeDevice {
    pub const fn kind(&self) -> DeviceKind {
        match self {
            Self::TestExit(_) => DeviceKind::TestExit,
            Self::Aclint(_) => DeviceKind::Aclint,
            Self::Plic(_) => DeviceKind::Plic,
            Self::Uart8250(_) => DeviceKind::Uart8250,
            Self::GoldfishRtc(_) => DeviceKind::GoldfishRtc,
            Self::FwCfg(_) => DeviceKind::FwCfg,
            Self::VirtioMmio(_) => DeviceKind::VirtioMmio,
            Self::Imsic(_) => DeviceKind::Imsic,
            Self::Aplic(_) => DeviceKind::Aplic,
        }
    }

    pub fn spec(&self) -> DeviceSpec {
        match self {
            Self::TestExit(device) => DeviceSpec::TestExit {
                base: device.base(),
                size: device.size(),
            },
            Self::Aclint(device) => DeviceSpec::Aclint {
                base: device.base(),
                size: device.size(),
            },
            Self::Plic(device) => DeviceSpec::Plic {
                base: device.base(),
                size: device.size(),
                ndev: device.ndev(),
            },
            Self::Uart8250(device) => DeviceSpec::Uart8250 {
                base: device.base(),
                size: device.size(),
            },
            Self::GoldfishRtc(device) => DeviceSpec::GoldfishRtc {
                base: device.base(),
                size: device.size(),
            },
            Self::FwCfg(device) => DeviceSpec::FwCfg {
                base: device.base(),
                size: device.size(),
            },
            Self::VirtioMmio(device) => DeviceSpec::VirtioMmio {
                base: device.base(),
                size: device.size(),
            },
            Self::Imsic(device) => DeviceSpec::Imsic {
                base: device.base(),
                size: device.size(),
                num_ids: device.num_ids(),
                mmode: device.mmode(),
                guests: device.guests(),
            },
            Self::Aplic(device) => DeviceSpec::Aplic {
                base: device.base(),
                size: device.size(),
                num_sources: device.num_sources(),
                iprio_bits: device.iprio_bits(),
                msimode: device.msimode(),
                mmode: device.mmode(),
                children: device.num_children() > 0,
            },
        }
    }

    pub fn ndev(&self) -> Option<u32> {
        match self {
            Self::Plic(device) => Some(device.ndev()),
            _ => None,
        }
    }

    #[inline]
    pub fn tick(&mut self, ticks: u64) {
        match self {
            Self::Aclint(device) => device.tick(ticks),
            Self::GoldfishRtc(device) => device.tick_ticks(ticks),
            _ => {}
        }
    }

    /// Raw ticks until the next clocked interrupt transition, if any.
    #[inline]
    pub fn next_clock_deadline_ticks(&self) -> Option<u64> {
        match self {
            Self::Aclint(device) => device.next_mtip_change_ticks(),
            Self::GoldfishRtc(device) => device.next_alarm_change_ticks(),
            _ => None,
        }
    }

    /// Advance clocked device state and report whether an interrupt line may have changed.
    #[inline]
    pub fn tick_irq_changed(&mut self, ticks: u64) -> bool {
        match self {
            Self::Aclint(device) => device.tick_reports_mtip(ticks),
            Self::GoldfishRtc(device) => device.tick_ticks_reports_irq(ticks),
            _ => {
                self.tick(ticks);
                false
            }
        }
    }

    /// Current ACLINT `mtime`, if this device is an ACLINT.
    pub fn mtime(&self) -> Option<u64> {
        match self {
            Self::Aclint(device) => Some(device.mtime()),
            _ => None,
        }
    }

    pub fn irq_level(&self) -> Option<bool> {
        match self {
            Self::Uart8250(device) => Some(device.irq()),
            Self::GoldfishRtc(device) => Some(device.irq()),
            Self::VirtioMmio(device) => Some(device.irq_pending()),
            _ => None,
        }
    }

    pub fn set_input_level(&mut self, source: u32, level: bool) -> bool {
        match self {
            Self::Plic(device) => {
                device.set_level(source, level);
                true
            }
            Self::Aplic(device) => device.request(source, level),
            _ => false,
        }
    }

    #[inline]
    pub fn hart_irqs(&self, hart: usize) -> (bool, bool, bool, bool) {
        match self {
            Self::Aclint(device) => (device.msip(hart), device.mtip(hart), false, false),
            Self::Plic(device) => (false, false, device.meip(hart), device.seip(hart)),
            Self::Aplic(device) => {
                let line = device.line(hart);
                (
                    false,
                    false,
                    line && device.drives_meip(),
                    line && device.drives_seip(),
                )
            }
            Self::Imsic(device) => {
                let line = device.line(hart);
                (
                    false,
                    false,
                    line && device.mmode(),
                    line && !device.mmode(),
                )
            }
            _ => (false, false, false, false),
        }
    }

    /// Guest external interrupt lines of `hart` as an `hgeip` mask (bit `g` = guest
    /// interrupt file `g`); zero for devices without guest files.
    pub fn guest_lines(&self, hart: usize) -> u64 {
        match self {
            Self::Imsic(device) => device.guest_lines(hart),
            _ => 0,
        }
    }

    /// Side-effect-free debugger peek: only the inspection-safe native devices (ACLINT, PLIC,
    /// UART, goldfish RTC) expose a register view; test-exit, fw_cfg and virtio-mmio fail
    /// closed with `BadAccess` so probes cannot observe exit/firmware/queue side channels.
    pub fn peek(&self, offset: u64, width: u32) -> Result<u64, FabricError> {
        match self {
            Self::Aclint(device) => device.peek(offset, width),
            Self::Plic(device) => device.peek(offset, width),
            Self::Uart8250(device) => device.peek(offset, width),
            Self::GoldfishRtc(device) => device.peek(offset, width),
            Self::Imsic(device) => device.peek(offset, width),
            Self::Aplic(device) => device.peek(offset, width),
            other => Err(FabricError::BadAccess {
                addr: other.base().saturating_add(offset),
                width,
                write: false,
            }),
        }
    }

    pub fn test_exit(&self) -> Option<u32> {
        match self {
            Self::TestExit(device) => device.exit(),
            _ => None,
        }
    }

    pub fn clear_test_exit(&mut self) {
        if let Self::TestExit(device) = self {
            device.clear();
        }
    }

    pub fn uart_output(&self) -> Option<&[u8]> {
        match self {
            Self::Uart8250(device) => Some(device.output()),
            _ => None,
        }
    }

    /// Captured UART output length without materializing the slice (BootMachine scan gate).
    #[inline]
    pub fn uart_output_len(&self) -> Option<usize> {
        match self {
            Self::Uart8250(device) => Some(device.output().len()),
            _ => None,
        }
    }

    pub fn take_uart_output(&mut self) -> Option<Vec<u8>> {
        match self {
            Self::Uart8250(device) => Some(device.take_output()),
            _ => None,
        }
    }

    /// Feed console input bytes into the UART RX FIFO (CLI `--serial-in` seam).
    pub fn push_uart_input(&mut self, bytes: &[u8]) -> bool {
        match self {
            Self::Uart8250(device) => {
                device.push_rx_bytes(bytes);
                true
            }
            _ => false,
        }
    }

    /// Stable kind tag used by checkpoint device sections (never a hot-path dispatch).
    pub const fn state_tag(&self) -> u8 {
        self.kind().tag()
    }

    /// Encode kind tag + canonical product state (ADR 0011). Host-backed devices fail closed.
    pub fn encode_state(&self, out: &mut Vec<u8>) -> Result<(), DeviceStateError> {
        put_u8(out, self.state_tag());
        match self {
            Self::TestExit(device) => device.encode_state(out),
            Self::Aclint(device) => device.encode_state(out),
            Self::Plic(device) => device.encode_state(out),
            Self::Uart8250(device) => device.encode_state(out),
            Self::GoldfishRtc(device) => device.encode_state(out),
            Self::FwCfg(device) => device.encode_state(out),
            Self::VirtioMmio(device) => device.encode_state(out),
            Self::Imsic(device) => device.encode_state(out),
            Self::Aplic(device) => device.encode_state(out),
        }
    }

    /// Restore state encoded by [`NativeDevice::encode_state`]. The kind tag must match the
    /// target device; device geometry and backend shape are re-validated by each codec.
    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceStateError> {
        let Some((&tag, payload)) = bytes.split_first() else {
            return Err(DeviceStateError::Truncated);
        };
        if tag > 8 {
            return Err(DeviceStateError::BadTag {
                field: "device.kind",
                value: u64::from(tag),
            });
        }
        if tag != self.state_tag() {
            return Err(DeviceStateError::ShapeMismatch("device kind"));
        }
        match self {
            Self::TestExit(device) => device.restore_state(payload),
            Self::Aclint(device) => device.restore_state(payload),
            Self::Plic(device) => device.restore_state(payload),
            Self::Uart8250(device) => device.restore_state(payload),
            Self::GoldfishRtc(device) => device.restore_state(payload),
            Self::FwCfg(device) => device.restore_state(payload),
            Self::VirtioMmio(device) => device.restore_state(payload),
            Self::Imsic(device) => device.restore_state(payload),
            Self::Aplic(device) => device.restore_state(payload),
        }
    }
}

impl Device for NativeDevice {
    fn base(&self) -> u64 {
        match self {
            Self::TestExit(device) => device.base(),
            Self::Aclint(device) => device.base(),
            Self::Plic(device) => device.base(),
            Self::Uart8250(device) => device.base(),
            Self::GoldfishRtc(device) => device.base(),
            Self::FwCfg(device) => device.base(),
            Self::VirtioMmio(device) => device.base(),
            Self::Imsic(device) => device.base(),
            Self::Aplic(device) => device.base(),
        }
    }

    fn size(&self) -> u64 {
        match self {
            Self::TestExit(device) => device.size(),
            Self::Aclint(device) => device.size(),
            Self::Plic(device) => device.size(),
            Self::Uart8250(device) => device.size(),
            Self::GoldfishRtc(device) => device.size(),
            Self::FwCfg(device) => device.size(),
            Self::VirtioMmio(device) => device.size(),
            Self::Imsic(device) => device.size(),
            Self::Aplic(device) => device.size(),
        }
    }

    fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        match self {
            Self::TestExit(device) => device.read(offset, width),
            Self::Aclint(device) => device.read(offset, width),
            Self::Plic(device) => device.read(offset, width),
            Self::Uart8250(device) => device.read(offset, width),
            Self::GoldfishRtc(device) => device.read(offset, width),
            Self::FwCfg(device) => device.read(offset, width),
            Self::VirtioMmio(device) => device.read(offset, width),
            Self::Imsic(device) => device.read(offset, width),
            Self::Aplic(device) => device.read(offset, width),
        }
    }

    fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        match self {
            Self::TestExit(device) => device.write(offset, width, value),
            Self::Aclint(device) => device.write(offset, width, value),
            Self::Plic(device) => device.write(offset, width, value),
            Self::Uart8250(device) => device.write(offset, width, value),
            Self::GoldfishRtc(device) => device.write(offset, width, value),
            Self::FwCfg(device) => device.write(offset, width, value),
            Self::VirtioMmio(device) => device.write(offset, width, value),
            Self::Imsic(device) => device.write(offset, width, value),
            Self::Aplic(device) => device.write(offset, width, value),
        }
    }

    fn take_dma(&mut self) -> Option<DmaRequest> {
        match self {
            Self::FwCfg(device) => device.take_dma(),
            Self::VirtioMmio(device) => device.take_dma(),
            _ => None,
        }
    }

    fn complete_dma(&mut self, request: DmaRequest, data: Vec<u8>) -> Result<(), FabricError> {
        match self {
            Self::FwCfg(device) => device.complete_dma(request, data),
            Self::VirtioMmio(device) => device.complete_dma(request, data),
            _ => Err(FabricError::BadAccess {
                addr: self.base(),
                width: 0,
                write: false,
            }),
        }
    }

    fn irq_level(&self) -> Option<bool> {
        NativeDevice::irq_level(self)
    }

    fn set_input_level(&mut self, source: u32, level: bool) -> bool {
        NativeDevice::set_input_level(self, source, level)
    }

    fn tick(&mut self, ticks: u64) {
        NativeDevice::tick(self, ticks);
    }

    fn take_effect(&mut self) -> Option<DeviceEffect> {
        match self {
            Self::TestExit(device) => {
                let exit = device.exit();
                device.clear();
                exit.map(DeviceEffect::TestExit)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trait_dispatch_forwards_ticks_and_effects() {
        let mut timer = NativeDevice::Aclint(Aclint::with_harts(0x200_0000, 0x1_0000, 10, 1));
        Device::tick(&mut timer, 3);
        assert_eq!(Device::read(&mut timer, 0xbff8, 8), Ok(3));
        let mut exit = NativeDevice::TestExit(TestExit::new(0x1000, 0x1000));
        Device::write(&mut exit, 0, 4, 0x5555).unwrap();
        assert_eq!(
            Device::take_effect(&mut exit),
            Some(DeviceEffect::TestExit(0x5555))
        );
        assert_eq!(Device::take_effect(&mut exit), None);
    }

    #[test]
    fn test_exit_preserves_qemu_status_rules() {
        let mut device = TestExit::new(0x1000, 0x1000);
        assert_eq!(device.read(0xffc, 4), Ok(0));
        assert_eq!(
            device.read(0xffe, 4),
            Err(FabricError::BadAccess {
                addr: 0x1ffe,
                width: 4,
                write: false,
            })
        );
        for ignored in [0x7777, 0x1234] {
            device.write(0, 4, ignored).unwrap();
            assert_eq!(device.exit(), None);
        }
        device.write(0, 4, 0x1_3333).unwrap();
        assert_eq!(device.exit(), Some(0x1_3333));
        device.clear();
        assert_eq!(device.exit(), None);
    }

    #[test]
    fn debug_peek_fails_closed_for_exit_device() {
        let exit = NativeDevice::TestExit(TestExit::new(0x1000, 0x1000));
        assert!(matches!(
            exit.peek(0, 4),
            Err(FabricError::BadAccess {
                addr: 0x1000,
                width: 4,
                write: false,
            })
        ));
        let timer = NativeDevice::Aclint(Aclint::with_harts(0x200_0000, 0x1_0000, 10, 1));
        assert_eq!(timer.peek(0xbff8, 8), Ok(0));
    }
}
