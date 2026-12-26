//! Optional L2 semantic-equivalent acceleration leaf.
//!
//! The leaf is a derived host-side page cache for RAM integer accesses. It changes no
//! architectural state, event order, timing observation, or checkpoint content: every cache
//! hit mirrors bytes already committed to the backing `RamStore`, and every non-cached write
//! invalidates the cached page.

use std::cell::RefCell;

use fabric::{MAX_HARTS, RAM_PAGE_SIZE, RAM_PAGE_USIZE, RamError, RamStore};
use hart::IrqLines;

/// Typed acceleration tier. `Default` is L1 (baked-in deterministic fast path); `Semantic`
/// is L2 (optional semantic-equivalent host acceleration); `Fast` is L3 (explicit opt-in
/// speed-over-determinism: relaxed platform tick cadence and WFI/idle fast-forward).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PerfTier {
    #[default]
    Default,
    Semantic,
    Fast,
}

impl PerfTier {
    #[inline]
    pub const fn is_semantic(self) -> bool {
        matches!(self, Self::Semantic)
    }

    #[inline]
    pub const fn is_fast(self) -> bool {
        matches!(self, Self::Fast)
    }

    /// L2/L3 tiers enable the verified derived RAM page and interrupt-line caches.
    #[inline]
    pub const fn uses_caches(self) -> bool {
        matches!(self, Self::Semantic | Self::Fast)
    }
}

struct CachedPage {
    base: u64,
    bytes: Box<[u8; RAM_PAGE_USIZE]>,
}

/// Single-page cache for in-page RAM reads/writes.
#[derive(Default)]
pub(crate) struct RamPageCache {
    page: Option<CachedPage>,
}

impl RamPageCache {
    #[inline]
    pub(crate) fn read_le(&mut self, store: &RamStore, addr: u64, width: u32) -> u64 {
        let base = addr & !(RAM_PAGE_SIZE - 1);
        let offset = (addr & (RAM_PAGE_SIZE - 1)) as usize;
        if let Some(page) = self.page.as_ref()
            && page.base == base
        {
            return read_bytes(&page.bytes[offset..offset + width as usize], width);
        }
        let Some(source) = store.page(addr) else {
            self.page = None;
            return 0;
        };
        let bytes = match self.page.take() {
            Some(mut cached) => {
                cached.base = base;
                cached.bytes.copy_from_slice(source.as_slice());
                cached.bytes
            }
            None => Box::new(*source),
        };
        self.page = Some(CachedPage { base, bytes });
        let page = self.page.as_ref().expect("page cached");
        read_bytes(&page.bytes[offset..offset + width as usize], width)
    }

    #[inline]
    pub(crate) fn write_le(
        &mut self,
        store: &mut RamStore,
        addr: u64,
        width: u32,
        value: u64,
    ) -> Result<(), RamError> {
        store.write_le(addr, width, value)?;
        let base = addr & !(RAM_PAGE_SIZE - 1);
        let offset = (addr & (RAM_PAGE_SIZE - 1)) as usize;
        if let Some(page) = self.page.as_mut()
            && page.base == base
        {
            let bytes = value.to_le_bytes();
            page.bytes[offset..offset + width as usize].copy_from_slice(&bytes[..width as usize]);
        }
        Ok(())
    }

    #[inline]
    pub(crate) fn invalidate(&mut self) {
        self.page = None;
    }
}

/// Per-hart cached `IrqLines`; invalidated on any device access, host/DMA activity, or
/// clock tick that changes a routed interrupt level.
#[derive(Default)]
pub(crate) struct IrqCache {
    lines: RefCell<Vec<Option<IrqLines>>>,
}

impl IrqCache {
    pub(crate) fn new() -> Self {
        Self {
            lines: RefCell::new(vec![None; MAX_HARTS]),
        }
    }

    #[inline]
    pub(crate) fn get(&self, hart: usize) -> Option<IrqLines> {
        self.lines.borrow().get(hart).copied().flatten()
    }

    #[inline]
    pub(crate) fn set(&self, hart: usize, lines: IrqLines) {
        if let Some(slot) = self.lines.borrow_mut().get_mut(hart) {
            *slot = Some(lines);
        }
    }

    pub(crate) fn invalidate(&self) {
        self.lines.borrow_mut().fill(None);
    }
}

fn read_bytes(bytes: &[u8], width: u32) -> u64 {
    match width {
        1 => u64::from(bytes[0]),
        2 => u64::from(u16::from_le_bytes([bytes[0], bytes[1]])),
        4 => u64::from(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
        8 => u64::from_le_bytes(bytes.try_into().expect("8 bytes")),
        _ => unreachable!("width is validated by the bus caller"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fabric::{RAM_PAGE_SIZE, RamRegion};

    fn seeded(seed: u64) -> u64 {
        seed.wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407)
    }

    #[test]
    fn page_cache_matches_scalar_reference_bit_for_bit() {
        let region = RamRegion::new(0x8000_0000, 16 * 1024 * 1024);
        let mut cached_store = RamStore::sparse(vec![region]);
        let mut reference = RamStore::sparse(vec![region]);
        let mut cache = RamPageCache::default();
        let mut state = 0x1234_5678_9abc_def0u64;
        for step in 0..20_000u32 {
            state = seeded(state);
            let page = state % 64;
            let offset = (state >> 8) % (RAM_PAGE_SIZE / 8) * 8;
            let addr = region.base + page * RAM_PAGE_SIZE + offset;
            let width = 1u32 << (state & 3);
            if step % 3 == 0 {
                let value = seeded(state ^ 0xa5a5_5a5a);
                cache
                    .write_le(&mut cached_store, addr, width, value)
                    .unwrap();
                reference.write_le(addr, width, value).unwrap();
            } else {
                let got = cache.read_le(&cached_store, addr, width);
                let want = reference.read_le(addr, width);
                assert_eq!(got, want, "addr=0x{addr:x} width={width} step={step}");
            }
            if step % 257 == 0 {
                cache.invalidate();
            }
        }
        assert_eq!(
            cached_store.sparse_pages().unwrap().len(),
            reference.sparse_pages().unwrap().len()
        );
    }

    #[test]
    fn invalidate_reflects_external_store_writes() {
        let region = RamRegion::new(0x8000_0000, 1024 * 1024);
        let mut store = RamStore::sparse(vec![region]);
        let mut cache = RamPageCache::default();
        let addr = region.base + 16;
        cache
            .write_le(&mut store, addr, 8, 0x1122_3344_5566_7788)
            .unwrap();
        assert_eq!(cache.read_le(&store, addr, 8), 0x1122_3344_5566_7788);
        store.write_le(addr, 8, 0xdead_beef_cafe_babe).unwrap();
        cache.invalidate();
        assert_eq!(cache.read_le(&store, addr, 8), 0xdead_beef_cafe_babe);
    }
}
