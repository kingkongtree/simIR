// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Device-local tightly coupled memory (TCM) regions backed by the fabric RAM store.
//!
//! TCMs are device-local address spaces, not ordinary system-RAM windows: a CPU hart never
//! reaches them through the machine bus. Ownership is explicit and single-writer: a TCM is
//! owned by its accelerator by default, must be granted to the DMA engine before a DMA
//! transfer, and is released back to the accelerator when the transfer completes or faults.
//! All accesses are 4-byte aligned and range-checked fail-closed.

use std::fmt;

use super::ram::{RamError, RamRegion, RamStore};

/// Required alignment (and length granularity) for TCM accesses and DMA transfers.
pub const TCM_ALIGN: u64 = 4;
/// Upper bound for one modeled TCM region (keeps checkpoint state bounded).
pub const TCM_MAX_BYTES: u64 = 1 << 20;

/// Explicit single-writer owner of a TCM region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TcmOwner {
    Accelerator,
    Dma,
}

/// Fail-closed TCM access/ownership fault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TcmError {
    InvalidSize(u64),
    Misaligned {
        offset: u64,
        len: u64,
    },
    OutOfRange {
        offset: u64,
        len: u64,
        size: u64,
    },
    Ownership {
        expected: TcmOwner,
        actual: TcmOwner,
    },
    Backing(RamError),
}

impl fmt::Display for TcmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSize(size) => write!(
                f,
                "TCM size 0x{size:x} must be non-zero, <= 0x{TCM_MAX_BYTES:x} and {TCM_ALIGN}-byte aligned"
            ),
            Self::Misaligned { offset, len } => write!(
                f,
                "TCM access offset=0x{offset:x} len=0x{len:x} is not {TCM_ALIGN}-byte aligned"
            ),
            Self::OutOfRange { offset, len, size } => write!(
                f,
                "TCM access offset=0x{offset:x} len=0x{len:x} outside size 0x{size:x}"
            ),
            Self::Ownership { expected, actual } => {
                write!(f, "TCM owner is {actual:?}, expected {expected:?}")
            }
            Self::Backing(error) => write!(f, "TCM backing store: {error}"),
        }
    }
}

impl std::error::Error for TcmError {}

/// Deterministic checkpoint image of one TCM region.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcmSnapshot {
    pub size: u64,
    pub owner: TcmOwner,
    pub bytes: Vec<u8>,
}

/// Device-local TCM region backed by the sparse fabric RAM implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tcm {
    size: u64,
    store: RamStore,
    owner: TcmOwner,
}

impl Tcm {
    pub fn new(size: u64) -> Result<Self, TcmError> {
        if size == 0
            || size > TCM_MAX_BYTES
            || !size.is_multiple_of(TCM_ALIGN)
            || usize::try_from(size).is_err()
        {
            return Err(TcmError::InvalidSize(size));
        }
        Ok(Self {
            size,
            store: RamStore::sparse(vec![RamRegion::new(0, size)]),
            owner: TcmOwner::Accelerator,
        })
    }

    pub const fn size(&self) -> u64 {
        self.size
    }

    pub const fn owner(&self) -> TcmOwner {
        self.owner
    }

    fn check_geometry(&self, offset: u64, len: u64) -> Result<(), TcmError> {
        if !offset.is_multiple_of(TCM_ALIGN) || !len.is_multiple_of(TCM_ALIGN) {
            return Err(TcmError::Misaligned { offset, len });
        }
        let end = offset.checked_add(len).ok_or(TcmError::OutOfRange {
            offset,
            len,
            size: self.size,
        })?;
        if end > self.size {
            return Err(TcmError::OutOfRange {
                offset,
                len,
                size: self.size,
            });
        }
        Ok(())
    }

    fn require_owner(&self, expected: TcmOwner) -> Result<(), TcmError> {
        if self.owner != expected {
            return Err(TcmError::Ownership {
                expected,
                actual: self.owner,
            });
        }
        Ok(())
    }

    /// Claim the region for DMA (accelerator must currently own it).
    pub fn grant_dma(&mut self) -> Result<(), TcmError> {
        self.require_owner(TcmOwner::Accelerator)?;
        self.owner = TcmOwner::Dma;
        Ok(())
    }

    /// Return the region to the accelerator (must currently be DMA-owned).
    pub fn release_dma(&mut self) -> Result<(), TcmError> {
        self.require_owner(TcmOwner::Dma)?;
        self.owner = TcmOwner::Accelerator;
        Ok(())
    }

    /// Accelerator read of `[offset, offset+len)`; requires accelerator ownership.
    pub fn read_accel(&self, offset: u64, len: u64) -> Result<Vec<u8>, TcmError> {
        self.read_for(TcmOwner::Accelerator, offset, len)
    }

    /// Accelerator write of `data` at `offset`; requires accelerator ownership.
    pub fn write_accel(&mut self, offset: u64, data: &[u8]) -> Result<(), TcmError> {
        self.write_for(TcmOwner::Accelerator, offset, data)
    }

    /// DMA read of `[offset, offset+len)`; requires DMA ownership.
    pub fn dma_read(&self, offset: u64, len: u64) -> Result<Vec<u8>, TcmError> {
        self.read_for(TcmOwner::Dma, offset, len)
    }

    /// DMA write of `data` at `offset`; requires DMA ownership.
    pub fn dma_write(&mut self, offset: u64, data: &[u8]) -> Result<(), TcmError> {
        self.write_for(TcmOwner::Dma, offset, data)
    }

    fn read_for(&self, owner: TcmOwner, offset: u64, len: u64) -> Result<Vec<u8>, TcmError> {
        self.check_geometry(offset, len)?;
        self.require_owner(owner)?;
        let mut out = vec![0u8; len as usize];
        self.store
            .read(offset, &mut out)
            .map_err(TcmError::Backing)?;
        Ok(out)
    }

    fn write_for(&mut self, owner: TcmOwner, offset: u64, data: &[u8]) -> Result<(), TcmError> {
        let len = data.len() as u64;
        self.check_geometry(offset, len)?;
        self.require_owner(owner)?;
        self.store.load(offset, data).map_err(TcmError::Backing)
    }

    /// Zero every byte of the region (used by accelerator reset).
    pub fn zero(&mut self) -> Result<(), TcmError> {
        self.store.zero(0, self.size).map_err(TcmError::Backing)
    }

    /// Full deterministic snapshot (contents plus ownership).
    pub fn snapshot(&self) -> TcmSnapshot {
        let mut bytes = vec![0u8; self.size as usize];
        let _ = self.store.read(0, &mut bytes);
        TcmSnapshot {
            size: self.size,
            owner: self.owner,
            bytes,
        }
    }

    /// Restore a validated snapshot into a fresh region.
    pub fn from_snapshot(snapshot: &TcmSnapshot) -> Result<Self, TcmError> {
        let mut tcm = Self::new(snapshot.size)?;
        if snapshot.bytes.len() as u64 != snapshot.size {
            return Err(TcmError::InvalidSize(snapshot.size));
        }
        tcm.store
            .load(0, &snapshot.bytes)
            .map_err(TcmError::Backing)?;
        tcm.owner = snapshot.owner;
        Ok(tcm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_and_alignment_fail_closed() {
        assert_eq!(Tcm::new(0).unwrap_err(), TcmError::InvalidSize(0));
        assert_eq!(Tcm::new(3).unwrap_err(), TcmError::InvalidSize(3));
        assert_eq!(Tcm::new(2).unwrap_err(), TcmError::InvalidSize(2));
        let mut tcm = Tcm::new(64).unwrap();
        assert_eq!(
            tcm.write_accel(1, &[0; 4]).unwrap_err(),
            TcmError::Misaligned { offset: 1, len: 4 }
        );
        assert_eq!(
            tcm.write_accel(0, &[0; 3]).unwrap_err(),
            TcmError::Misaligned { offset: 0, len: 3 }
        );
        assert_eq!(
            tcm.write_accel(60, &[0; 8]).unwrap_err(),
            TcmError::OutOfRange {
                offset: 60,
                len: 8,
                size: 64
            }
        );
        assert_eq!(
            tcm.read_accel(u64::MAX - 3, 4).unwrap_err(),
            TcmError::OutOfRange {
                offset: u64::MAX - 3,
                len: 4,
                size: 64
            }
        );
    }

    #[test]
    fn ownership_is_explicit_single_writer() {
        let mut tcm = Tcm::new(64).unwrap();
        assert_eq!(tcm.owner(), TcmOwner::Accelerator);
        tcm.write_accel(0, &[1, 2, 3, 4]).unwrap();
        assert_eq!(
            tcm.dma_read(0, 4).unwrap_err(),
            TcmError::Ownership {
                expected: TcmOwner::Dma,
                actual: TcmOwner::Accelerator
            }
        );
        assert_eq!(
            tcm.release_dma().unwrap_err(),
            TcmError::Ownership {
                expected: TcmOwner::Dma,
                actual: TcmOwner::Accelerator
            }
        );
        tcm.grant_dma().unwrap();
        assert_eq!(tcm.owner(), TcmOwner::Dma);
        assert_eq!(tcm.dma_read(0, 4).unwrap(), vec![1, 2, 3, 4]);
        tcm.dma_write(4, &[9, 8, 7, 6]).unwrap();
        assert_eq!(
            tcm.read_accel(0, 4).unwrap_err(),
            TcmError::Ownership {
                expected: TcmOwner::Accelerator,
                actual: TcmOwner::Dma
            }
        );
        assert_eq!(
            tcm.grant_dma().unwrap_err(),
            TcmError::Ownership {
                expected: TcmOwner::Accelerator,
                actual: TcmOwner::Dma
            }
        );
        tcm.release_dma().unwrap();
        assert_eq!(tcm.read_accel(0, 8).unwrap(), vec![1, 2, 3, 4, 9, 8, 7, 6]);
    }

    #[test]
    fn snapshot_roundtrip_preserves_bytes_and_owner() {
        let mut tcm = Tcm::new(4096).unwrap();
        tcm.write_accel(0, &[0xaa; 16]).unwrap();
        tcm.grant_dma().unwrap();
        let snap = tcm.snapshot();
        assert_eq!(snap.size, 4096);
        assert_eq!(snap.owner, TcmOwner::Dma);
        let restored = Tcm::from_snapshot(&snap).unwrap();
        assert_eq!(restored.owner(), TcmOwner::Dma);
        assert_eq!(restored.snapshot(), snap);
        let mut bad = snap.clone();
        bad.bytes.pop();
        assert!(Tcm::from_snapshot(&bad).is_err());
        let mut zeroed = restored;
        zeroed.release_dma().unwrap();
        zeroed.zero().unwrap();
        assert_eq!(zeroed.snapshot().bytes, vec![0; 4096]);
    }
}
