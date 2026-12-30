// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Optional L2 semantic-equivalent acceleration leaf.
//!
//! The leaf is a derived host-side page cache for RAM integer accesses. It changes no
//! architectural state, event order, timing observation, or checkpoint content: every cache
//! hit mirrors bytes already committed to the backing `RamStore`, and every non-cached write
//! invalidates the cached page.

use std::cell::Cell;

use fabric::{MAX_HARTS, RAM_PAGE_SIZE, RamError, RamStore};
use hart::IrqLines;

/// Typed acceleration tier. `Default` is L1 (baked-in deterministic fast path); `Semantic`
/// is L2 (optional semantic-equivalent host acceleration); `Fast` is L3 (explicit opt-in
/// speed-over-determinism: relaxed platform tick cadence and WFI/idle fast-forward).
///
/// `PerfTier` is the legacy three-value name of the two-axis model (ADR 0040):
/// `Default` = reference speed + timing accuracy, `Semantic` = semantic speed + timing
/// accuracy, `Fast` = relaxed speed + state accuracy.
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

    /// Leaf set implied by the legacy tier.
    #[inline]
    pub const fn leaves(self) -> AccelLeaves {
        match self {
            Self::Default => AccelLeaves::NONE,
            Self::Semantic => AccelLeaves::SEMANTIC,
            Self::Fast => AccelLeaves::RELAXED,
        }
    }
}

/// Accuracy floor (observation surfaces that stay valid), strongest first.
///
/// `Timing` keeps cycle/timing observations and full trace; `Events` keeps deterministic
/// event order, trace and checkpoint identity; `State` keeps architectural state plus final
/// output (relaxed cadence allowed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Accuracy {
    State,
    Events,
    Timing,
}

impl Accuracy {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Timing => "timing",
            Self::Events => "events",
            Self::State => "state",
        }
    }
}

/// Host acceleration speed, fastest last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Speed {
    Reference,
    Semantic,
    Relaxed,
    Native,
}

impl Speed {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Reference => "reference",
            Self::Semantic => "semantic",
            Self::Relaxed => "relaxed",
            Self::Native => "native",
        }
    }
}

/// Per-leaf acceleration enable mask (ADR 0040). Leaves are independent of the speed word;
/// the speed word selects a default set and `--accel`/`--no-accel` tune individual leaves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AccelLeaves(u32);

impl AccelLeaves {
    pub const NONE: Self = Self(0);
    pub const RAM_PAGE_CACHE: Self = Self(1 << 0);
    pub const IRQ_CACHE: Self = Self(1 << 1);
    pub const EFFECTS_FUSION: Self = Self(1 << 2);
    pub const DIRECT_MEMORY: Self = Self(1 << 3);
    pub const HOST_SIMD: Self = Self(1 << 4);
    pub const WFI_IDLE: Self = Self(1 << 5);
    pub const PARALLEL_BATCH: Self = Self(1 << 6);
    /// Gated native lowered-block leaf (safe-Rust DBT-lite, ADR 0059).
    pub const NATIVE_DBT: Self = Self(1 << 7);
    /// Semantic-equivalent leaves (accuracy-neutral, bit-exact).
    pub const SEMANTIC: Self = Self(
        Self::RAM_PAGE_CACHE.0
            | Self::IRQ_CACHE.0
            | Self::EFFECTS_FUSION.0
            | Self::DIRECT_MEMORY.0
            | Self::HOST_SIMD.0,
    );
    /// Relaxed-cadence leaves.
    pub const RELAXED: Self = Self(Self::SEMANTIC.0 | Self::WFI_IDLE.0 | Self::PARALLEL_BATCH.0);
    /// Native-speed leaves (relaxed cadence plus the gated lowered-block DBT leaf).
    pub const NATIVE: Self = Self(Self::RELAXED.0 | Self::NATIVE_DBT.0);

    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[inline]
    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Default leaf set for a speed word.
    #[inline]
    pub const fn for_speed(speed: Speed) -> Self {
        match speed {
            Speed::Reference => Self::NONE,
            Speed::Semantic => Self::SEMANTIC,
            Speed::Relaxed => Self::RELAXED,
            Speed::Native => Self::NATIVE,
        }
    }
}

/// One acceleration leaf's registry metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeafSpec {
    pub name: &'static str,
    /// Minimum speed that can enable the leaf.
    pub min_speed: Speed,
    /// Leaf flag bit (or NONE for a spike-gated native leaf).
    pub flag: AccelLeaves,
    /// Whether the leaf is implemented in this release.
    pub available: bool,
    pub detail: &'static str,
}

/// All acceleration leaves in registry order (semantic, relaxed, then spike-gated native).
pub const LEAF_SPECS: &[LeafSpec] = &[
    LeafSpec {
        name: "ram-page-cache",
        min_speed: Speed::Semantic,
        flag: AccelLeaves::RAM_PAGE_CACHE,
        available: true,
        detail: "bit-exact derived RAM page cache",
    },
    LeafSpec {
        name: "irq-cache",
        min_speed: Speed::Semantic,
        flag: AccelLeaves::IRQ_CACHE,
        available: true,
        detail: "bit-exact per-hart interrupt-line cache",
    },
    LeafSpec {
        name: "effects-fusion",
        min_speed: Speed::Semantic,
        flag: AccelLeaves::EFFECTS_FUSION,
        available: true,
        detail: "derived IR/dialect effects fusion cache",
    },
    LeafSpec {
        name: "direct-memory",
        min_speed: Speed::Semantic,
        flag: AccelLeaves::DIRECT_MEMORY,
        available: true,
        detail: "shared-RAM direct memory adapter",
    },
    LeafSpec {
        name: "hostsimd",
        min_speed: Speed::Semantic,
        flag: AccelLeaves::HOST_SIMD,
        available: true,
        detail: "runtime-probed host-SIMD integer kernels",
    },
    LeafSpec {
        name: "wfi-idle-fast-forward",
        min_speed: Speed::Relaxed,
        flag: AccelLeaves::WFI_IDLE,
        available: true,
        detail: "batched platform tick and tight WFI/idle fast-forward",
    },
    LeafSpec {
        name: "parallel-batch",
        min_speed: Speed::Relaxed,
        flag: AccelLeaves::PARALLEL_BATCH,
        available: true,
        detail: "independent-machine host-thread batch",
    },
    LeafSpec {
        name: "dbt",
        min_speed: Speed::Native,
        flag: AccelLeaves::NATIVE_DBT,
        available: true,
        detail: "safe-Rust native lowered-block DBT leaf (ADR 0059)",
    },
    LeafSpec {
        name: "intra-machine-mt",
        min_speed: Speed::Native,
        flag: AccelLeaves::NONE,
        available: false,
        detail: "native intra-machine hart threading (spike-gated; ADR 0060)",
    },
];

/// Look up one leaf by its CLI name.
pub fn leaf_by_name(name: &str) -> Option<&'static LeafSpec> {
    LEAF_SPECS.iter().find(|spec| spec.name == name)
}

const CACHE_LINE_SIZE: u64 = 64;

struct CachedLine {
    base: u64,
    bytes: [u8; CACHE_LINE_SIZE as usize],
}

/// Derived LRM-hot line cache for in-page RAM reads/writes. A 64-byte line is promoted
/// lazily: the first access is served directly from the backing store (no copy), and only
/// a repeat access to the same line promotes it, so one-touch sequential data pays no
/// copy cost while hot stack/code/data lines amortize a tiny copy across hits.
#[derive(Default)]
pub(crate) struct RamPageCache {
    line: Option<CachedLine>,
    candidate: Option<u64>,
}

impl RamPageCache {
    #[inline]
    pub(crate) fn read_le(&mut self, store: &RamStore, addr: u64, width: u32) -> u64 {
        let base = addr & !(CACHE_LINE_SIZE - 1);
        let offset = (addr & (CACHE_LINE_SIZE - 1)) as usize;
        let width = width as usize;
        if offset + width > CACHE_LINE_SIZE as usize {
            self.candidate = None;
            return store.read_le(addr, width as u32);
        }
        if let Some(line) = self.line.as_ref()
            && line.base == base
        {
            return read_bytes(&line.bytes[offset..offset + width], width as u32);
        }
        let Some(page) = store.page(addr) else {
            self.line = None;
            self.candidate = None;
            return 0;
        };
        let page_offset = (base & (RAM_PAGE_SIZE - 1)) as usize;
        if self.candidate == Some(base) {
            let mut bytes = [0u8; CACHE_LINE_SIZE as usize];
            bytes.copy_from_slice(
                &page.as_slice()[page_offset..page_offset + CACHE_LINE_SIZE as usize],
            );
            self.line = Some(CachedLine { base, bytes });
            let line = self.line.as_ref().expect("line cached");
            return read_bytes(&line.bytes[offset..offset + width], width as u32);
        }
        self.candidate = Some(base);
        read_bytes(
            &page.as_slice()[page_offset + offset..page_offset + offset + width],
            width as u32,
        )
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
        let bytes = value.to_le_bytes();
        if let Some(line) = self.line.as_mut() {
            for (index, byte) in bytes.iter().take(width as usize).enumerate() {
                let at = addr.wrapping_add(index as u64);
                if at >= line.base && at < line.base.saturating_add(CACHE_LINE_SIZE) {
                    line.bytes[(at - line.base) as usize] = *byte;
                }
            }
        }
        Ok(())
    }

    #[inline]
    pub(crate) fn invalidate(&mut self) {
        self.line = None;
        self.candidate = None;
    }
}

/// Per-hart cached `IrqLines`; invalidated on any device access, host/DMA activity, or
/// clock tick that changes a routed interrupt level.
#[derive(Default)]
pub(crate) struct IrqCache {
    lines: [Cell<IrqLines>; MAX_HARTS],
    valid: Cell<u64>,
    epoch: Cell<u64>,
}

impl IrqCache {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub(crate) fn get(&self, hart: usize) -> Option<IrqLines> {
        if hart < MAX_HARTS && self.valid.get() & (1u64 << hart) != 0 {
            Some(self.lines[hart].get())
        } else {
            None
        }
    }

    #[inline]
    pub(crate) fn set(&self, hart: usize, lines: IrqLines) {
        if hart < MAX_HARTS {
            self.lines[hart].set(lines);
            self.valid.set(self.valid.get() | (1u64 << hart));
        }
    }

    #[inline]
    pub(crate) fn invalidate(&self) {
        self.valid.set(0);
        self.epoch.set(self.epoch.get().wrapping_add(1));
    }

    #[inline]
    pub(crate) fn epoch(&self) -> u64 {
        self.epoch.get()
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
