// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Simulation-kernel contracts: typed MMIO errors, device windows, ports and RAM storage.
//!
//! Concrete device models live in `devices`; host and external transports live in leaf crates.
//! These contracts contain no host I/O, clocks, locks or dynamic plugin discovery.
#![forbid(unsafe_code)]

use std::fmt;

mod device;
mod memory;

pub use device::backend;
pub(crate) use device::route;
pub(crate) use memory::ram;

/// Maximum number of harts modeled by the fabric and machine layers.
pub const MAX_HARTS: usize = 8;

pub use backend::{
    BackendError, BlobBackend, BlobHandle, ByteBackend, BytePort, CaptureHandle, MAX_RX_QUEUE,
    MAX_TX_CAPTURE, NullBackend, VirtioBackend, VirtioDeviceInfo, VirtioQueue,
};
pub use memory::tcm::{TCM_ALIGN, TCM_MAX_BYTES, Tcm, TcmError, TcmOwner, TcmSnapshot};
pub use ram::{
    RAM_PAGE_SIZE, RAM_PAGE_USIZE, RamError, RamRegion, RamStore, SharedBacking, SharedRam,
    SparseRam,
};
pub use route::{
    BackendBinding, BackendPlan, BackendSpec, RouteError, RoutePlan, RouteSelector, RouteTable,
    RouteTarget,
};

/// Failure of a fabric device MMIO access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FabricError {
    /// The access range is not fully inside the device window.
    Unmapped { addr: u64 },
    /// The register offset or width is unsupported.
    BadAccess { addr: u64, width: u32, write: bool },
}

impl fmt::Display for FabricError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unmapped { addr } => write!(f, "unmapped fabric address 0x{addr:x}"),
            Self::BadAccess { addr, width, write } => {
                let op = if *write { "write" } else { "read" };
                write!(f, "bad fabric {op} addr=0x{addr:x} width={width}")
            }
        }
    }
}

impl std::error::Error for FabricError {}

/// Two-phase DMA request. A device releases its borrow before the kernel accesses RAM.
///
/// Convention: for reads (`write == false`) `bytes` is a zero-filled buffer whose length is
/// the transfer size; for writes it carries the payload. The kernel completes every taken
/// request: `complete_dma` receives the RAM contents for reads and an echo of the written
/// payload for writes. A short or empty `data` vector signals a failed transfer (the range
/// is outside board RAM); devices must fail closed on it, never panic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmaRequest {
    pub addr: u64,
    pub bytes: Vec<u8>,
    pub write: bool,
}

/// Optional effect exported by a device at a step/access boundary.
///
/// The schema owns this shared type so native and lowered devices cannot drift apart.
pub use platform_ir::DeviceEffect;

/// Uniform MMIO and edge interface implemented by every frontend.
pub trait Device {
    fn base(&self) -> u64;
    fn size(&self) -> u64;
    fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError>;
    fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError>;

    fn contains(&self, addr: u64) -> bool {
        addr >= self.base() && addr - self.base() < self.size()
    }

    fn offset_of(&self, addr: u64) -> Option<u64> {
        addr.checked_sub(self.base())
            .filter(|&off| off < self.size())
    }

    fn irq_level(&self) -> Option<bool> {
        None
    }

    fn set_input_level(&mut self, _source: u32, _level: bool) -> bool {
        false
    }

    fn tick(&mut self, _ticks: u64) {}

    fn take_effect(&mut self) -> Option<DeviceEffect> {
        None
    }

    fn take_dma(&mut self) -> Option<DmaRequest> {
        None
    }

    fn complete_dma(&mut self, _request: DmaRequest, _data: Vec<u8>) -> Result<(), FabricError> {
        Err(FabricError::BadAccess {
            addr: self.base(),
            width: 0,
            write: false,
        })
    }
}

/// Half-open MMIO window `[base, base + size)` shared by device models and routers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    base: u64,
    size: u64,
}

impl Window {
    pub const fn new(base: u64, size: u64) -> Self {
        Self { base, size }
    }

    pub const fn base(&self) -> u64 {
        self.base
    }

    pub const fn size(&self) -> u64 {
        self.size
    }

    pub fn contains(&self, addr: u64) -> bool {
        addr >= self.base && addr - self.base < self.size
    }

    pub fn offset_of(&self, addr: u64) -> Option<u64> {
        addr.checked_sub(self.base).filter(|&off| off < self.size)
    }

    pub fn check(&self, offset: u64, width: u32) -> Result<u64, FabricError> {
        let addr = self.base.saturating_add(offset);
        match offset.checked_add(u64::from(width)) {
            Some(end) if end <= self.size => Ok(addr),
            _ => Err(FabricError::Unmapped { addr }),
        }
    }

    pub fn bad(&self, offset: u64, width: u32, write: bool) -> FabricError {
        FabricError::BadAccess {
            addr: self.base.saturating_add(offset),
            width,
            write,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_and_windows_are_precise() {
        let window = Window::new(0x1000, 0x100);
        assert!(window.contains(0x10ff));
        assert!(!window.contains(0x1100));
        assert_eq!(window.offset_of(0x1010), Some(0x10));
        assert_eq!(window.check(0xfc, 4), Ok(0x10fc));
        assert_eq!(
            window.check(0xfe, 4),
            Err(FabricError::Unmapped { addr: 0x10fe })
        );
        assert_eq!(
            FabricError::Unmapped { addr: 0x1234 }.to_string(),
            "unmapped fabric address 0x1234"
        );
        assert_eq!(
            window.bad(0x20, 2, true).to_string(),
            "bad fabric write addr=0x1020 width=2"
        );
    }
}
