// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Direct-memory adapter (PERF-05 A1 + L2 extension): explicit host-visible direct memory
//! paths behind the PERF-03 tier contract, with deterministic fallback to the canonical bus
//! path for sparse RAM, device windows and invalid accesses. Safe Rust only; no cached raw
//! pointers.
//!
//! A1 exposes contiguous shared-RAM scalar access. The L2 extension adds host bulk byte
//! transfers (shared-RAM slice fast path with byte-wise canonical fallback) and a direct
//! page-slice view for allocated sparse/shared RAM pages. Every path is derived host state:
//! it preserves traps, side effects, reservations and checkpoint identity.

use fabric::{RamError, RamStore};
use hart::{Bus, BusError};

use super::memory::Memory;

/// Host-visible direct-memory adapter over a [`Memory`].
///
/// `read_le`/`write_le` route through the machine bus: under the L2/L3 tier contract the
/// contiguous shared-RAM range uses a direct slice access, while sparse RAM, device
/// windows, default tier and invalid accesses keep the canonical path. `read_bytes`/
/// `write_bytes` extend the same contract to host bulk transfers, and `page_slice` exposes
/// the direct backing page when the store has one (allocated sparse page or shared RAM).
pub struct DirectMemory<'a> {
    memory: &'a mut Memory,
}

impl<'a> DirectMemory<'a> {
    pub(crate) fn new(memory: &'a mut Memory) -> Self {
        Self { memory }
    }

    pub fn is_shared(&self) -> bool {
        self.memory.shared_ram_base().is_some()
    }

    pub fn base(&self) -> Option<u64> {
        self.memory.shared_ram_base()
    }

    pub fn shared_slice(&self) -> Option<&[u8]> {
        self.memory.shared_ram_slice()
    }

    /// Direct page backing for `addr` when present. Unallocated sparse pages return `None`
    /// and callers fall back to the canonical bus path.
    pub fn page_slice(&self, addr: u64) -> Option<&[u8]> {
        self.memory.direct_page_slice(addr)
    }

    pub fn read_le(&mut self, addr: u64, width: u32) -> Result<u64, BusError> {
        Bus::read(self.memory, addr, width)
    }

    pub fn write_le(&mut self, addr: u64, width: u32, value: u64) -> Result<(), BusError> {
        Bus::write(self.memory, addr, width, value)
    }

    /// Host bulk read: shared RAM uses one direct slice copy under L2/L3; everything else
    /// falls back to canonical byte accesses so devices, sparse RAM and traps behave exactly
    /// like the bus.
    pub fn read_bytes(&mut self, addr: u64, output: &mut [u8]) -> Result<(), BusError> {
        self.memory.direct_read_bytes(addr, output)
    }

    /// Host bulk write: shared RAM uses one direct slice copy under L2/L3 and updates the
    /// same reservation/PTE/cache hooks as the canonical path; other ranges fall back to
    /// canonical byte writes.
    pub fn write_bytes(&mut self, addr: u64, input: &[u8]) -> Result<(), BusError> {
        self.memory.direct_write_bytes(addr, input)
    }
}

pub(crate) fn read_le_shared(store: &RamStore, addr: u64, width: u32) -> Option<u64> {
    let bytes = shared_slice_at(store, addr, usize::try_from(width).ok()?)?;
    let mut value = 0u64;
    for (index, byte) in bytes.iter().enumerate() {
        value |= u64::from(*byte) << (8 * index);
    }
    Some(value)
}

pub(crate) fn write_le_shared(
    store: &mut RamStore,
    addr: u64,
    width: u32,
    value: u64,
) -> Option<Result<(), RamError>> {
    let bytes = shared_slice_at_mut(store, addr, usize::try_from(width).ok()?)?;
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = (value >> (8 * index)) as u8;
    }
    Some(Ok(()))
}

pub(crate) fn shared_slice_at(store: &RamStore, addr: u64, len: usize) -> Option<&[u8]> {
    let base = store.shared_base()?;
    let bytes = store.shared_slice()?;
    let offset = usize::try_from(addr.checked_sub(base)?).ok()?;
    let end = offset.checked_add(len)?;
    bytes.get(offset..end)
}

pub(crate) fn shared_slice_at_mut(
    store: &mut RamStore,
    addr: u64,
    len: usize,
) -> Option<&mut [u8]> {
    let base = store.shared_base()?;
    let bytes = store.shared_slice_mut()?;
    let offset = usize::try_from(addr.checked_sub(base)?).ok()?;
    let end = offset.checked_add(len)?;
    bytes.get_mut(offset..end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fabric::RamStore;

    #[test]
    fn shared_direct_helpers_are_bit_exact_and_bounds_checked() {
        let mut store = RamStore::shared(0x8000_0000, 0x2000).unwrap();
        let base = store.shared_base().unwrap();
        for width in [1u32, 2, 4, 8] {
            let addr = base + 0x7fe;
            let value = if width == 8 {
                0x0123_4567_89ab_cdef
            } else {
                (1u64 << (8 * width)) - 1
            };
            assert!(
                write_le_shared(&mut store, addr, width, value)
                    .unwrap()
                    .is_ok()
            );
            assert_eq!(read_le_shared(&store, addr, width), Some(value));
            assert_eq!(store.read_le(addr, width), value);
        }
        assert_eq!(read_le_shared(&store, base - 1, 1), None);
        assert_eq!(read_le_shared(&store, base + 0x1ffd, 4), None);
        assert!(write_le_shared(&mut store, base + 0x1ffd, 4, 0).is_none());
        assert!(shared_slice_at(&store, base, 0x2001).is_none());
        assert!(shared_slice_at_mut(&mut store, base + 0x1fff, 2).is_none());
        let sparse = RamStore::sparse(vec![fabric::RamRegion::new(base, 0x2000)]);
        assert_eq!(read_le_shared(&sparse, base, 8), None);
    }
}
