// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Canonical virtio-blk data plane: an owned, deterministic sector image.
//!
//! The image is a `Vec<u8>` supplied at cold construction (the CLI reads and validates the
//! file); this module performs no host I/O. Only `VIRTIO_F_VERSION_1` is advertised — the
//! canonical model implements exactly what it claims. The transport frontend
//! (`virtio_mmio`) walks guest descriptor chains through the two-phase DMA seam and calls
//! the sector helpers here; [`VirtioBackend`] is implemented for the config plane so the
//! fabric seam stays exercised, while kick/poll are transport-pumped no-ops.

use std::fmt;

use fabric::{BackendError, VirtioBackend, VirtioDeviceInfo, VirtioQueue};

/// virtio-blk sector size in bytes.
pub const SECTOR_SIZE: usize = 512;
/// `VIRTIO_F_VERSION_1` (feature bit 32), the only advertised feature.
pub const VIRTIO_F_VERSION_1: u64 = 1 << 32;
/// `VIRTIO_BLK_T_IN` (device reads sectors into guest RAM).
pub const BLK_T_IN: u32 = 0;
/// `VIRTIO_BLK_T_OUT` (guest writes sectors to the image).
pub const BLK_T_OUT: u32 = 1;
/// `VIRTIO_BLK_T_FLUSH`.
pub const BLK_T_FLUSH: u32 = 4;
/// `VIRTIO_BLK_S_OK`.
pub const BLK_S_OK: u8 = 0;
/// `VIRTIO_BLK_S_IOERR`.
pub const BLK_S_IOERR: u8 = 1;
/// `VIRTIO_BLK_S_UNSUPP`.
pub const BLK_S_UNSUPP: u8 = 2;

/// Upper bound for one request's data payload; longer chains report IOERR. This bounds
/// guest-controlled allocation and per-request kernel work while covering Linux's merged
/// readahead I/O (multi-megabyte ext4/libc reads).
pub const MAX_BLK_DATA: usize = 8 * 1024 * 1024;

/// Image validation failures at bind time (configuration errors, never guest traps).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlkError {
    EmptyImage,
    UnalignedImage(usize),
}

impl fmt::Display for BlkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyImage => write!(f, "virtio-blk image is empty"),
            Self::UnalignedImage(len) => {
                write!(f, "virtio-blk image length {len} is not a multiple of 512")
            }
        }
    }
}

impl std::error::Error for BlkError {}

/// Owned canonical block image with checked sector access.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtioBlk {
    image: Vec<u8>,
}

impl VirtioBlk {
    /// Validate and own the image bytes (non-empty, multiple of [`SECTOR_SIZE`]).
    pub fn new(image: Vec<u8>) -> Result<Self, BlkError> {
        if image.is_empty() {
            return Err(BlkError::EmptyImage);
        }
        if !image.len().is_multiple_of(SECTOR_SIZE) {
            return Err(BlkError::UnalignedImage(image.len()));
        }
        Ok(Self { image })
    }

    /// Borrow the owned image bytes (diagnostics/tests; no host I/O involved).
    pub fn image_slice(&self) -> &[u8] {
        &self.image
    }

    /// Capacity in 512-byte sectors (the only modeled config field, u64 LE at offset 0).
    pub fn capacity_sectors(&self) -> u64 {
        (self.image.len() / SECTOR_SIZE) as u64
    }

    /// True when `len` bytes starting at `sector` stay inside the image and `len` is a
    /// non-zero multiple of the sector size.
    fn range_ok(&self, sector: u64, len: usize) -> bool {
        len != 0
            && len.is_multiple_of(SECTOR_SIZE)
            && len <= MAX_BLK_DATA
            && sector
                .checked_add((len / SECTOR_SIZE) as u64)
                .is_some_and(|end| end <= self.capacity_sectors())
    }

    /// Copy `len` bytes of sector data out of the image; None on any bounds violation.
    pub fn read_sectors(&self, sector: u64, len: usize) -> Option<Vec<u8>> {
        if !self.range_ok(sector, len) {
            return None;
        }
        let start = usize::try_from(sector).ok()? * SECTOR_SIZE;
        Some(self.image[start..start + len].to_vec())
    }

    /// Write sector-aligned bytes into the image; false on any bounds violation (the
    /// image is left untouched).
    pub fn write_sectors(&mut self, sector: u64, data: &[u8]) -> bool {
        if !self.range_ok(sector, data.len()) {
            return false;
        }
        let Ok(start) = usize::try_from(sector).map(|s| s * SECTOR_SIZE) else {
            return false;
        };
        self.image[start..start + data.len()].copy_from_slice(data);
        true
    }

    /// Config-space read: capacity (u64 LE) at offset 0; bytes past the modeled config
    /// read as zero (QEMU's larger blk config is not claimed by the canonical model).
    pub fn config_read(&self, offset: u64, output: &mut [u8]) {
        let capacity = self.capacity_sectors().to_le_bytes();
        let start = usize::try_from(offset).unwrap_or(usize::MAX);
        for (index, byte) in output.iter_mut().enumerate() {
            *byte = start
                .checked_add(index)
                .and_then(|at| capacity.get(at))
                .copied()
                .unwrap_or(0);
        }
    }
}

impl VirtioBackend for VirtioBlk {
    fn info(&self) -> VirtioDeviceInfo {
        VirtioDeviceInfo {
            device_id: 2,
            features: VIRTIO_F_VERSION_1,
            config: self.capacity_sectors().to_le_bytes().to_vec(),
            queue_max: 256,
        }
    }

    fn features(&self) -> u64 {
        VIRTIO_F_VERSION_1
    }

    fn set_features(&mut self, features: u64) -> Result<(), BackendError> {
        // The canonical model advertises exactly VERSION_1; the frontend already refuses
        // invalid negotiations, so this seam only re-checks the subset fail-closed.
        if features & !VIRTIO_F_VERSION_1 != 0 || features & VIRTIO_F_VERSION_1 == 0 {
            return Err(BackendError::HostFailure("canonical-blk feature subset"));
        }
        Ok(())
    }

    fn read_config(&self, offset: u64, output: &mut [u8]) -> Result<(), BackendError> {
        self.config_read(offset, output);
        Ok(())
    }

    fn write_config(&mut self, _offset: u64, _input: &[u8]) -> Result<(), BackendError> {
        // virtio-blk config space is device-owned; guest writes are ignored (QEMU parity).
        Ok(())
    }

    fn configure_queue(&mut self, _index: u16, _queue: VirtioQueue) -> Result<(), BackendError> {
        // Queue geometry lives in the transport; the canonical data plane is stateless
        // with respect to rings (the frontend owns the descriptor walk).
        Ok(())
    }

    fn kick(&mut self, _index: u16) -> Result<(), BackendError> {
        // The transport pumps requests via Device::take_dma/complete_dma; no host-side
        // worker exists in the canonical model.
        Ok(())
    }

    fn poll(&mut self) -> Result<bool, BackendError> {
        Ok(false)
    }

    fn reset(&mut self) {
        // Device reset never wipes persistent media.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(sectors: usize) -> Vec<u8> {
        (0..sectors * SECTOR_SIZE)
            .map(|index| ((index / SECTOR_SIZE) * 7 + 13) as u8)
            .collect()
    }

    #[test]
    fn image_validation_fails_closed() {
        assert_eq!(VirtioBlk::new(Vec::new()), Err(BlkError::EmptyImage));
        assert_eq!(
            VirtioBlk::new(vec![0; 513]),
            Err(BlkError::UnalignedImage(513))
        );
        let blk = VirtioBlk::new(image(4)).unwrap();
        assert_eq!(blk.capacity_sectors(), 4);
    }

    #[test]
    fn sector_io_is_checked_before_copying() {
        let mut blk = VirtioBlk::new(image(4)).unwrap();
        let data = blk.read_sectors(1, 1024).unwrap();
        assert_eq!(data[0], 20);
        assert_eq!(data[512], 27);
        assert!(blk.read_sectors(3, 1024).is_none());
        assert!(blk.read_sectors(0, 513).is_none());
        assert!(blk.read_sectors(0, 0).is_none());
        assert!(blk.read_sectors(u64::MAX, 512).is_none());
        assert!(blk.read_sectors(0, MAX_BLK_DATA + SECTOR_SIZE).is_none());
        let original = blk.clone();
        assert!(!blk.write_sectors(3, &vec![0xaa; 1024]));
        assert!(!blk.write_sectors(0, &vec![0xaa; 513]));
        assert_eq!(blk, original);
        assert!(blk.write_sectors(2, &vec![0xaa; 512]));
        assert_eq!(blk.read_sectors(2, 512).unwrap(), vec![0xaa; 512]);
        assert_eq!(blk.read_sectors(1, 512).unwrap()[0], 20);
    }

    #[test]
    fn config_exposes_only_capacity_and_features_only_version_1() {
        let mut blk = VirtioBlk::new(image(2048)).unwrap();
        assert_eq!(blk.features(), VIRTIO_F_VERSION_1);
        let info = blk.info();
        assert_eq!(info.device_id, 2);
        assert_eq!(info.queue_max, 256);
        assert_eq!(
            u64::from_le_bytes(info.config[..8].try_into().unwrap()),
            2048
        );
        assert!(blk.set_features(VIRTIO_F_VERSION_1).is_ok());
        assert!(blk.set_features(0).is_err());
        assert!(blk.set_features(VIRTIO_F_VERSION_1 | 1).is_err());
        let mut out = [0u8; 8];
        blk.config_read(0, &mut out);
        assert_eq!(u64::from_le_bytes(out), 2048);
        let mut tail = [0xffu8; 4];
        blk.config_read(8, &mut tail);
        assert_eq!(tail, [0; 4]);
        blk.write_config(0, &[1, 2, 3, 4]).unwrap();
        blk.config_read(0, &mut out);
        assert_eq!(u64::from_le_bytes(out), 2048);
        blk.reset();
        assert_eq!(blk.capacity_sectors(), 2048);
    }
}
