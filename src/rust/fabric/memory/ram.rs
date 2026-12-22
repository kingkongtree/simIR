//! Deterministic RAM stores. `Shared` is contiguous and page-aligned; `Sparse` allocates pages.

use std::collections::BTreeMap;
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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SparseRam {
    regions: Vec<RamRegion>,
    pages: BTreeMap<u64, Box<[u8; RAM_PAGE_USIZE]>>,
}

impl SparseRam {
    pub fn new(regions: Vec<RamRegion>) -> Self {
        Self {
            regions,
            pages: BTreeMap::new(),
        }
    }

    pub fn allocated_pages(&self) -> usize {
        self.pages.len()
    }

    fn page(&self, base: u64) -> Option<&[u8; RAM_PAGE_USIZE]> {
        self.pages.get(&base).map(Box::as_ref)
    }

    fn page_mut(&mut self, base: u64) -> &mut [u8; RAM_PAGE_USIZE] {
        self.pages
            .entry(base)
            .or_insert_with(|| Box::new([0; RAM_PAGE_USIZE]))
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

    pub fn contains(&self, addr: u64, len: u64) -> bool {
        let Some(end) = addr.checked_add(len) else {
            return false;
        };
        if len == 0 {
            return self
                .regions()
                .iter()
                .any(|region| region.base <= addr && addr <= region.end().unwrap_or(u64::MAX));
        }
        let mut cursor = addr;
        while cursor < end {
            let Some(region) = self
                .regions()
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
            Self::Sparse(ram) => Some(
                ram.pages
                    .iter()
                    .map(|(base, page)| (*base, page.as_ref()))
                    .collect(),
            ),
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
        let mut next = BTreeMap::new();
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
            next.insert(base, page);
        }
        ram.pages = next;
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
