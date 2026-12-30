// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Deterministic RAM stores. `Shared` is contiguous and page-aligned; `Sparse` allocates pages.

use std::fmt;

pub const RAM_PAGE_SIZE: u64 = 4096;
pub const RAM_PAGE_USIZE: usize = RAM_PAGE_SIZE as usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RamRegion {
    pub base: u64,
    pub size: u64,
}

impl RamRegion {
    pub const fn new(base: u64, size: u64) -> Self {
        Self { base, size }
    }

    pub fn end(self) -> Option<u64> {
        self.base.checked_add(self.size)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RamError {
    Unmapped(u64),
    InvalidGeometry {
        base: u64,
        size: u64,
    },
    AllocationFailed {
        size: u64,
    },
    /// Shared RAM is a contiguous external backing; it has no sparse page table to snapshot.
    SharedNotCheckpointable,
    /// A sparse page snapshot address is not page-aligned.
    MisalignedPage(u64),
    /// A sparse page snapshot is not in strictly ascending order.
    PageOutOfOrder(u64),
}

impl fmt::Display for RamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unmapped(addr) => write!(f, "unmapped RAM address 0x{addr:x}"),
            Self::InvalidGeometry { base, size } => write!(
                f,
                "shared RAM must be non-empty and page-aligned: base=0x{base:x} size=0x{size:x}"
            ),
            Self::AllocationFailed { size } => write!(f, "cannot allocate {size} shared RAM bytes"),
            Self::SharedNotCheckpointable => {
                write!(f, "shared RAM has no sparse page table to checkpoint")
            }
            Self::MisalignedPage(addr) => write!(f, "RAM page 0x{addr:x} is not page-aligned"),
            Self::PageOutOfOrder(addr) => {
                write!(f, "RAM page 0x{addr:x} is not in strictly ascending order")
            }
        }
    }
}

impl std::error::Error for RamError {}

/// Pages per second-level table: a two-level directory keyed by absolute page number keeps
/// lookup O(1) while preserving sparse allocation and arbitrary region gaps/alignment.
const PAGE_DIR_WIDTH: usize = 512;
type PageDir = Box<[Option<Box<[u8; RAM_PAGE_USIZE]>>; PAGE_DIR_WIDTH]>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SparseRam {
    regions: Vec<RamRegion>,
    first_page: u64,
    table: Vec<Option<PageDir>>,
    allocated: usize,
}

impl Default for SparseRam {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl SparseRam {
    pub fn new(regions: Vec<RamRegion>) -> Self {
        let mut first_page = u64::MAX;
        let mut last_page = 0u64;
        for region in &regions {
            let start = region.base >> 12;
            let end = region
                .end()
                .map(|end| end.saturating_sub(1) >> 12)
                .unwrap_or(start);
            first_page = first_page.min(start);
            last_page = last_page.max(end);
        }
        let (first_page, table_len) = if regions.is_empty() {
            (0, 0)
        } else {
            (
                first_page,
                ((last_page - first_page) / PAGE_DIR_WIDTH as u64 + 1) as usize,
            )
        };
        Self {
            regions,
            first_page,
            table: vec![None; table_len],
            allocated: 0,
        }
    }

    pub fn allocated_pages(&self) -> usize {
        self.allocated
    }

    #[inline]
    fn locate(&self, base: u64) -> Option<(usize, usize)> {
        let rel = (base >> 12).checked_sub(self.first_page)?;
        let top = usize::try_from(rel / PAGE_DIR_WIDTH as u64).ok()?;
        if top >= self.table.len() {
            return None;
        }
        Some((top, rel as usize % PAGE_DIR_WIDTH))
    }

    #[inline]
    fn page(&self, base: u64) -> Option<&[u8; RAM_PAGE_USIZE]> {
        let (top, leaf) = self.locate(base)?;
        self.table[top]
            .as_ref()?
            .get(leaf)?
            .as_ref()
            .map(Box::as_ref)
    }

    fn page_mut(&mut self, base: u64) -> &mut [u8; RAM_PAGE_USIZE] {
        let (top, leaf) = self.locate(base).expect("validated RAM page");
        let dir = self.table[top].get_or_insert_with(|| Box::new(std::array::from_fn(|_| None)));
        if dir[leaf].is_none() {
            dir[leaf] = Some(Box::new([0; RAM_PAGE_USIZE]));
            self.allocated += 1;
        }
        dir[leaf].as_mut().expect("page allocated")
    }

    fn page_base(&self, top: usize, leaf: usize) -> u64 {
        (self.first_page + (top * PAGE_DIR_WIDTH + leaf) as u64) << 12
    }

    fn replace_pages(&mut self, pages: Vec<(u64, Box<[u8; RAM_PAGE_USIZE]>)>) {
        let mut next = Self::new(self.regions.clone());
        for (base, page) in pages {
            let (top, leaf) = next.locate(base).expect("validated RAM page");
            let dir =
                next.table[top].get_or_insert_with(|| Box::new(std::array::from_fn(|_| None)));
            dir[leaf] = Some(page);
            next.allocated += 1;
        }
        *self = next;
    }

    fn snapshot(&self) -> Vec<(u64, &[u8; RAM_PAGE_USIZE])> {
        let mut out = Vec::with_capacity(self.allocated);
        for (top, dir) in self.table.iter().enumerate() {
            let Some(dir) = dir else { continue };
            for (leaf, page) in dir.iter().enumerate() {
                if let Some(page) = page {
                    out.push((self.page_base(top, leaf), page.as_ref()));
                }
            }
        }
        out
    }
}

/// Safe external backing for shared RAM (ADR 0008). Host leaves (e.g. the vhost memfd
/// mmap) implement this trait; fabric itself performs no host I/O and no unsafe. Ordinary
/// RAM access stays a plain slice access through `as_bytes`/`as_bytes_mut`.
pub trait SharedBacking: fmt::Debug {
    fn as_bytes(&self) -> &[u8];
    fn as_bytes_mut(&mut self) -> &mut [u8];
    /// Byte-snapshot clone. Host fd identity is not preserved; cloning is a test-only path.
    fn clone_box(&self) -> Box<dyn SharedBacking>;
}

/// Default heap backing used by `SharedRam::new` and the equivalence tests.
#[derive(Debug, Clone, PartialEq, Eq)]
struct HeapBacking(Vec<u8>);

impl SharedBacking for HeapBacking {
    fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    fn as_bytes_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }

    fn clone_box(&self) -> Box<dyn SharedBacking> {
        Box::new(self.clone())
    }
}

/// Contiguous page-aligned GPA store. The allocation mechanism is pluggable through
/// `SharedBacking` (heap by default; host shared-memory leaves may replace it without
/// changing this GPA contract).
pub struct SharedRam {
    regions: Vec<RamRegion>,
    bytes: Box<dyn SharedBacking>,
}

impl fmt::Debug for SharedRam {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedRam")
            .field("regions", &self.regions)
            .field("len", &self.bytes.as_bytes().len())
            .finish()
    }
}

impl Clone for SharedRam {
    fn clone(&self) -> Self {
        Self {
            regions: self.regions.clone(),
            bytes: self.bytes.clone_box(),
        }
    }
}

impl PartialEq for SharedRam {
    fn eq(&self, other: &Self) -> bool {
        self.regions == other.regions && self.bytes.as_bytes() == other.bytes.as_bytes()
    }
}

impl Eq for SharedRam {}

impl SharedRam {
    pub fn new(base: u64, size: u64) -> Result<Self, RamError> {
        let len = usize::try_from(size).map_err(|_| RamError::AllocationFailed { size })?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(len)
            .map_err(|_| RamError::AllocationFailed { size })?;
        bytes.resize(len, 0);
        Self::with_backing(base, size, Box::new(HeapBacking(bytes)))
    }

    /// Attach an external backing (ADR 0008). Geometry and length are validated fail-closed;
    /// the backing must already be zero-filled by its provider.
    pub fn with_backing(
        base: u64,
        size: u64,
        backing: Box<dyn SharedBacking>,
    ) -> Result<Self, RamError> {
        if size == 0
            || !base.is_multiple_of(RAM_PAGE_SIZE)
            || !size.is_multiple_of(RAM_PAGE_SIZE)
            || base.checked_add(size).is_none()
        {
            return Err(RamError::InvalidGeometry { base, size });
        }
        let len = usize::try_from(size).map_err(|_| RamError::AllocationFailed { size })?;
        if backing.as_bytes().len() != len {
            return Err(RamError::AllocationFailed { size });
        }
        Ok(Self {
            regions: vec![RamRegion::new(base, size)],
            bytes: backing,
        })
    }

    pub fn as_slice(&self) -> &[u8] {
        self.bytes.as_bytes()
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        self.bytes.as_bytes_mut()
    }

    fn offset(&self, page: u64) -> Option<usize> {
        let offset = page.checked_sub(self.regions[0].base)?;
        usize::try_from(offset)
            .ok()
            .filter(|off| *off < self.bytes.as_bytes().len())
    }

    fn page(&self, base: u64) -> Option<&[u8; RAM_PAGE_USIZE]> {
        let offset = self.offset(base)?;
        self.bytes
            .as_bytes()
            .get(offset..offset + RAM_PAGE_USIZE)?
            .try_into()
            .ok()
    }

    fn page_mut(&mut self, base: u64) -> Option<&mut [u8; RAM_PAGE_USIZE]> {
        let offset = self.offset(base)?;
        self.bytes
            .as_bytes_mut()
            .get_mut(offset..offset + RAM_PAGE_USIZE)?
            .try_into()
            .ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RamStore {
    Sparse(SparseRam),
    Shared(SharedRam),
}

impl RamStore {
    pub fn sparse(regions: Vec<RamRegion>) -> Self {
        Self::Sparse(SparseRam::new(regions))
    }

    pub fn shared(base: u64, size: u64) -> Result<Self, RamError> {
        SharedRam::new(base, size).map(Self::Shared)
    }

    /// Shared store over an external backing (ADR 0008; VhostUser bindings only).
    pub fn shared_with_backing(
        base: u64,
        size: u64,
        backing: Box<dyn SharedBacking>,
    ) -> Result<Self, RamError> {
        SharedRam::with_backing(base, size, backing).map(Self::Shared)
    }

    pub fn is_shared(&self) -> bool {
        matches!(self, Self::Shared(_))
    }

    pub fn allocated_pages(&self) -> usize {
        match self {
            Self::Sparse(ram) => ram.allocated_pages(),
            Self::Shared(ram) => ram.bytes.as_bytes().len() / RAM_PAGE_USIZE,
        }
    }

    /// Direct host-visible backing for contiguous shared RAM; `None` for sparse stores.
    pub fn shared_slice(&self) -> Option<&[u8]> {
        match self {
            Self::Shared(ram) => Some(ram.bytes.as_bytes()),
            Self::Sparse(_) => None,
        }
    }

    /// Mutable direct backing for contiguous shared RAM; `None` for sparse stores.
    pub fn shared_slice_mut(&mut self) -> Option<&mut [u8]> {
        match self {
            Self::Shared(ram) => Some(ram.bytes.as_bytes_mut()),
            Self::Sparse(_) => None,
        }
    }

    /// Base GPA of contiguous shared RAM; `None` for sparse stores.
    pub fn shared_base(&self) -> Option<u64> {
        match self {
            Self::Shared(ram) => ram.regions.first().map(|region| region.base),
            Self::Sparse(_) => None,
        }
    }

    #[inline]
    pub fn contains(&self, addr: u64, len: u64) -> bool {
        let Some(end) = addr.checked_add(len) else {
            return false;
        };
        let regions = self.regions();
        if let [region] = regions {
            let region_end = region.end().unwrap_or(u64::MAX);
            return if len == 0 {
                region.base <= addr && addr <= region_end
            } else {
                region.base <= addr && end <= region_end
            };
        }
        if len == 0 {
            return regions
                .iter()
                .any(|region| region.base <= addr && addr <= region.end().unwrap_or(u64::MAX));
        }
        let mut cursor = addr;
        while cursor < end {
            let Some(region) = regions
                .iter()
                .find(|region| region.base <= cursor && cursor < region.end().unwrap_or(0))
            else {
                return false;
            };
            cursor = region.end().unwrap_or(u64::MAX);
        }
        true
    }

    fn regions(&self) -> &[RamRegion] {
        match self {
            Self::Sparse(ram) => &ram.regions,
            Self::Shared(ram) => &ram.regions,
        }
    }

    #[inline]
    pub fn page(&self, addr: u64) -> Option<&[u8; RAM_PAGE_USIZE]> {
        let base = addr & !(RAM_PAGE_SIZE - 1);
        match self {
            Self::Sparse(ram) => ram.page(base),
            Self::Shared(ram) => ram.page(base),
        }
    }

    pub fn page_mut(&mut self, addr: u64) -> Result<&mut [u8; RAM_PAGE_USIZE], RamError> {
        if !self.contains(addr, 1) {
            return Err(RamError::Unmapped(addr));
        }
        let base = addr & !(RAM_PAGE_SIZE - 1);
        match self {
            Self::Sparse(ram) => Ok(ram.page_mut(base)),
            Self::Shared(ram) => ram.page_mut(base).ok_or(RamError::Unmapped(addr)),
        }
    }

    /// Allocated sparse pages in ascending address order. `None` for `Shared` stores, which
    /// are contiguous external backings and not checkpointable by the sparse page contract.
    pub fn sparse_pages(&self) -> Option<Vec<(u64, &[u8; RAM_PAGE_USIZE])>> {
        match self {
            Self::Sparse(ram) => Some(ram.snapshot()),
            Self::Shared(_) => None,
        }
    }

    /// Replace the sparse page table atomically after validating every page. Shared stores
    /// reject the operation; validation failures leave the existing pages untouched.
    pub fn replace_sparse_pages(
        &mut self,
        pages: impl IntoIterator<Item = (u64, Box<[u8; RAM_PAGE_USIZE]>)>,
    ) -> Result<(), RamError> {
        let Self::Sparse(ram) = self else {
            return Err(RamError::SharedNotCheckpointable);
        };
        let mut next = Vec::new();
        let mut previous: Option<u64> = None;
        for (base, page) in pages {
            if !base.is_multiple_of(RAM_PAGE_SIZE) {
                return Err(RamError::MisalignedPage(base));
            }
            if let Some(prev) = previous
                && base <= prev
            {
                return Err(RamError::PageOutOfOrder(base));
            }
            // A sparse page is backing storage for touched bytes; it is valid when it
            // overlaps any RAM region. Boards may have non-page-aligned regions or pages
            // straddling an adjacent region edge, and per-byte checks still enforce the
            // exact board ranges.
            let mapped = ram.regions.iter().any(|region| {
                region.base < base.saturating_add(RAM_PAGE_SIZE) && base < region.end().unwrap_or(0)
            });
            if !mapped {
                return Err(RamError::Unmapped(base));
            }
            previous = Some(base);
            next.push((base, page));
        }
        ram.replace_pages(next);
        Ok(())
    }

    pub fn read_in_page(&self, addr: u64, output: &mut [u8]) {
        let offset = (addr & (RAM_PAGE_SIZE - 1)) as usize;
        if let Some(page) = self.page(addr) {
            output.copy_from_slice(&page[offset..offset + output.len()]);
        } else {
            output.fill(0);
        }
    }

    /// Little-endian in-page integer read (1/2/4/8 bytes); unallocated sparse pages read zero.
    #[inline]
    pub fn read_le(&self, addr: u64, width: u32) -> u64 {
        let offset = (addr & (RAM_PAGE_SIZE - 1)) as usize;
        let Some(page) = self.page(addr) else {
            return 0;
        };
        let bytes = &page[offset..offset + width as usize];
        match width {
            1 => u64::from(bytes[0]),
            2 => u64::from(u16::from_le_bytes([bytes[0], bytes[1]])),
            4 => u64::from(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
            8 => u64::from_le_bytes(bytes.try_into().expect("8 bytes")),
            _ => unreachable!("width is validated by the bus caller"),
        }
    }

    /// Little-endian in-page integer write (1/2/4/8 bytes).
    #[inline]
    pub fn write_le(&mut self, addr: u64, width: u32, value: u64) -> Result<(), RamError> {
        let offset = (addr & (RAM_PAGE_SIZE - 1)) as usize;
        let page = self.page_mut(addr)?;
        let bytes = value.to_le_bytes();
        page[offset..offset + width as usize].copy_from_slice(&bytes[..width as usize]);
        Ok(())
    }

    pub fn read(&self, addr: u64, output: &mut [u8]) -> Result<(), RamError> {
        if !self.contains(addr, output.len() as u64) {
            return Err(RamError::Unmapped(addr));
        }
        let mut done = 0;
        while done < output.len() {
            let current = addr + done as u64;
            let offset = (current & (RAM_PAGE_SIZE - 1)) as usize;
            let count = (output.len() - done).min(RAM_PAGE_USIZE - offset);
            self.read_in_page(current, &mut output[done..done + count]);
            done += count;
        }
        Ok(())
    }

    pub fn write_in_page(&mut self, addr: u64, input: &[u8]) -> Result<(), RamError> {
        let offset = (addr & (RAM_PAGE_SIZE - 1)) as usize;
        self.page_mut(addr)?[offset..offset + input.len()].copy_from_slice(input);
        Ok(())
    }

    pub fn load(&mut self, addr: u64, input: &[u8]) -> Result<(), RamError> {
        if !self.contains(addr, input.len() as u64) {
            return Err(RamError::Unmapped(addr));
        }
        let mut done = 0;
        while done < input.len() {
            let current = addr + done as u64;
            let offset = (current & (RAM_PAGE_SIZE - 1)) as usize;
            let count = (input.len() - done).min(RAM_PAGE_USIZE - offset);
            self.write_in_page(current, &input[done..done + count])?;
            done += count;
        }
        Ok(())
    }

    pub fn zero(&mut self, addr: u64, len: u64) -> Result<(), RamError> {
        if !self.contains(addr, len) {
            return Err(RamError::Unmapped(addr));
        }
        let end = addr.checked_add(len).ok_or(RamError::Unmapped(addr))?;
        let mut current = addr;
        while current < end {
            let page_end = (current & !(RAM_PAGE_SIZE - 1)) + RAM_PAGE_SIZE;
            let count = end.min(page_end) - current;
            let offset = (current & (RAM_PAGE_SIZE - 1)) as usize;
            self.page_mut(current)?[offset..offset + count as usize].fill(0);
            current += count;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_and_shared_have_identical_visible_semantics() {
        let base = 0x8000_0000;
        let mut sparse = RamStore::sparse(vec![RamRegion::new(base, 2 * RAM_PAGE_SIZE)]);
        let mut shared = RamStore::shared(base, 2 * RAM_PAGE_SIZE).unwrap();
        let input: Vec<u8> = (0..8192).map(|index| (index % 251) as u8).collect();
        sparse.load(base, &input).unwrap();
        shared.load(base, &input).unwrap();
        for addr in [base, base + 17, base + RAM_PAGE_SIZE - 3, base + 8191] {
            let mut a = [0; 1];
            let mut b = [0; 1];
            sparse.read(addr, &mut a).unwrap();
            shared.read(addr, &mut b).unwrap();
            assert_eq!(a, b);
        }
        sparse.zero(base + 4094, 4).unwrap();
        shared.zero(base + 4094, 4).unwrap();
        let mut a = [1; 4];
        let mut b = [1; 4];
        sparse.read(base + 4094, &mut a).unwrap();
        shared.read(base + 4094, &mut b).unwrap();
        assert_eq!(a, [0; 4]);
        assert_eq!(a, b);
        assert!(sparse.load(base + 8191, &[1, 2]).is_err());
        assert!(shared.load(base + 8191, &[1, 2]).is_err());
        assert_eq!(sparse.allocated_pages(), 2);
        assert_eq!(shared.allocated_pages(), 2);
    }

    #[test]
    fn shared_geometry_is_fail_closed() {
        assert!(RamStore::shared(1, RAM_PAGE_SIZE).is_err());
        assert!(RamStore::shared(0, 0).is_err());
        assert!(RamStore::shared(0, 3).is_err());
        assert_eq!(
            RamError::Unmapped(4).to_string(),
            "unmapped RAM address 0x4"
        );
    }

    /// Stand-in for a host memfd backing: a distinct type implementing the safe seam.
    #[derive(Debug)]
    struct ExternalBacking(Vec<u8>);

    impl SharedBacking for ExternalBacking {
        fn as_bytes(&self) -> &[u8] {
            &self.0
        }

        fn as_bytes_mut(&mut self) -> &mut [u8] {
            &mut self.0
        }

        fn clone_box(&self) -> Box<dyn SharedBacking> {
            Box::new(ExternalBacking(self.0.clone()))
        }
    }

    #[test]
    fn external_backing_matches_heap_shared_semantics() {
        let base = 0x8000_0000;
        let size = 2 * RAM_PAGE_SIZE;
        let mut heap = RamStore::shared(base, size).unwrap();
        let mut external = RamStore::shared_with_backing(
            base,
            size,
            Box::new(ExternalBacking(vec![0; size as usize])),
        )
        .unwrap();
        let input: Vec<u8> = (0..8192).map(|index| (index % 251) as u8).collect();
        heap.load(base, &input).unwrap();
        external.load(base, &input).unwrap();
        assert_eq!(heap, external);
        for addr in [base, base + 17, base + RAM_PAGE_SIZE - 3, base + 8191] {
            let mut a = [0; 1];
            let mut b = [0; 1];
            heap.read(addr, &mut a).unwrap();
            external.read(addr, &mut b).unwrap();
            assert_eq!(a, b);
        }
        heap.zero(base + 4094, 4).unwrap();
        external.zero(base + 4094, 4).unwrap();
        assert_eq!(heap, external);
        assert!(external.load(base + 8191, &[1, 2]).is_err());
        assert_eq!(external.allocated_pages(), 2);
        // Clone is a byte snapshot through clone_box.
        let snapshot = external.clone();
        assert_eq!(snapshot, external);
        external.load(base, &[9]).unwrap();
        assert_ne!(snapshot, external);
    }

    #[test]
    fn sparse_pages_roundtrip_and_reject_shared_and_bad_pages() {
        let base = 0x8000_0000;
        let mut sparse = RamStore::sparse(vec![RamRegion::new(base, 4 * RAM_PAGE_SIZE)]);
        sparse.load(base + RAM_PAGE_SIZE, &[1, 2, 3]).unwrap();
        sparse.load(base + 3 * RAM_PAGE_SIZE, &[9]).unwrap();
        let snapshot: Vec<(u64, Box<[u8; RAM_PAGE_USIZE]>)> = sparse
            .sparse_pages()
            .unwrap()
            .into_iter()
            .map(|(addr, page)| (addr, Box::new(*page)))
            .collect();
        assert_eq!(snapshot.len(), 2);
        assert_eq!(snapshot[0].0, base + RAM_PAGE_SIZE);
        assert_eq!(snapshot[1].0, base + 3 * RAM_PAGE_SIZE);

        let mut target = RamStore::sparse(vec![RamRegion::new(base, 4 * RAM_PAGE_SIZE)]);
        target.replace_sparse_pages(snapshot.clone()).unwrap();
        assert_eq!(target.sparse_pages().unwrap().len(), 2);
        let mut byte = [0; 3];
        target.read(base + RAM_PAGE_SIZE, &mut byte).unwrap();
        assert_eq!(byte, [1, 2, 3]);

        let original = target.clone();
        assert_eq!(
            target.replace_sparse_pages([(base + 1, Box::new([0; RAM_PAGE_USIZE]))]),
            Err(RamError::MisalignedPage(base + 1))
        );
        assert_eq!(
            target.replace_sparse_pages([
                (base + RAM_PAGE_SIZE, Box::new([0; RAM_PAGE_USIZE])),
                (base, Box::new([0; RAM_PAGE_USIZE]))
            ]),
            Err(RamError::PageOutOfOrder(base))
        );
        assert_eq!(
            target
                .replace_sparse_pages([(base + 4 * RAM_PAGE_SIZE, Box::new([0; RAM_PAGE_USIZE]))]),
            Err(RamError::Unmapped(base + 4 * RAM_PAGE_SIZE))
        );
        assert_eq!(target, original);

        let mut shared = RamStore::shared(base, RAM_PAGE_SIZE).unwrap();
        assert_eq!(shared.sparse_pages(), None);
        assert_eq!(
            shared.replace_sparse_pages([]),
            Err(RamError::SharedNotCheckpointable)
        );
    }

    #[test]
    fn external_backing_geometry_and_length_fail_closed() {
        let base = 0x8000_0000;
        let size = RAM_PAGE_SIZE;
        assert!(
            RamStore::shared_with_backing(
                1,
                size,
                Box::new(ExternalBacking(vec![0; size as usize]))
            )
            .is_err()
        );
        assert!(
            RamStore::shared_with_backing(base, size, Box::new(ExternalBacking(vec![0; 3])))
                .is_err()
        );
        assert!(RamStore::shared_with_backing(base, 0, Box::new(ExternalBacking(vec![]))).is_err());
    }
}
