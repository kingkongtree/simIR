// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Shared memory-system layer: cache hierarchy plus optional TLB, MSHR bounds, and
//! multi-hart contention.
//!
//! With the default config (`tlb: None`, `contention: None`, every level `mshrs = 0`,
//! single 64-bit memory channel) this layer is a pure pass-through to the cache hierarchy,
//! so existing rows stay byte-identical. Device/non-cacheable accesses are filtered by the
//! callers before reaching this layer and bypass it (one cycle, no stats).

use ir::event::AccessKind;

use crate::cache::{AccessOutcome, CacheHierarchy, CacheReport};
use crate::config::{CacheConfig, ContentionConfig, MemoryHierarchyConfig, TlbConfig};
use crate::report::{CacheModelReport, ContentionReport, TlbReport};

/// Fully-associative LRU TLB model. `clock` is an internal per-access counter, never host time.
struct Tlb {
    config: TlbConfig,
    pages: Vec<(u64, u64)>,
    clock: u64,
}

impl Tlb {
    fn new(config: TlbConfig) -> Self {
        Self {
            config,
            pages: Vec::with_capacity(config.entries as usize),
            clock: 0,
        }
    }

    fn page_tag(&self, addr: u64) -> u64 {
        addr / u64::from(self.config.page_bytes)
    }

    /// Translate one access: returns the added walk latency (0 on a hit).
    fn lookup(&mut self, addr: u64, report: &mut TlbReport) -> u32 {
        report.accesses += 1;
        self.clock = self.clock.wrapping_add(1);
        let clock = self.clock;
        let tag = self.page_tag(addr);
        if let Some(entry) = self.pages.iter_mut().find(|(page, _)| *page == tag) {
            entry.1 = clock;
            report.hits += 1;
            return 0;
        }
        report.misses += 1;
        report.walks += 1;
        report.walk_cycles = report
            .walk_cycles
            .saturating_add(u64::from(self.config.walk_latency_cycles));
        if self.pages.len() >= self.config.entries as usize {
            // Evict the least-recently-used page; deterministic first-minimum tie break.
            if let Some((index, _)) = self
                .pages
                .iter()
                .enumerate()
                .min_by_key(|(_, (_, last_used))| *last_used)
            {
                self.pages.swap_remove(index);
            }
        }
        self.pages.push((tag, clock));
        self.config.walk_latency_cycles
    }
}

struct ContentionState {
    config: ContentionConfig,
    report: ContentionReport,
}

impl ContentionState {
    fn new(config: ContentionConfig) -> Self {
        Self {
            config,
            report: ContentionReport {
                harts: config.harts,
                shared_ports: config.shared_ports,
                shared_accesses: 0,
                contention_cycles: 0,
            },
        }
    }
}

/// MSHR target accounting for one cache level (`mshrs * tgts_per_mshr` slots; 0 = unlimited).
struct MshrState {
    capacity: u32,
    active: Vec<u64>,
}

impl MshrState {
    fn new(config: &CacheConfig) -> Self {
        let capacity = if config.mshrs == 0 {
            0
        } else {
            config.mshrs.saturating_mul(config.tgts_per_mshr)
        };
        Self {
            capacity,
            active: Vec::new(),
        }
    }

    /// Reserve one miss target slot starting at `cycle`; returns the added wait cycles.
    fn reserve(&mut self, cycle: u64, level_latency: u32) -> u64 {
        if self.capacity == 0 {
            return 0;
        }
        self.active.retain(|&completion| completion > cycle);
        let start = if self.active.len() >= self.capacity as usize {
            let mut best: Option<(usize, u64)> = None;
            for (index, completion) in self.active.iter().enumerate() {
                let completion = *completion;
                if best.is_none_or(|(_, value)| completion < value) {
                    best = Some((index, completion));
                }
            }
            let (index, free) = best.unwrap_or((0, cycle));
            if index < self.active.len() {
                self.active.swap_remove(index);
            }
            free.max(cycle)
        } else {
            cycle
        };
        let completion = start.saturating_add(u64::from(level_latency.max(1)));
        self.active.push(completion);
        start.saturating_sub(cycle)
    }
}

/// Cache hierarchy plus optional TLB, MSHR bounds, and multi-hart contention.
pub(crate) struct MemorySystem {
    hierarchy: CacheHierarchy,
    tlb: Option<Tlb>,
    contention: Option<ContentionState>,
    tlb_report: TlbReport,
    mshrs: [MshrState; 4],
    mshr_wait_cycles: u64,
    memory_latency_cycles: u32,
    memory_channels: u32,
    memory_bus_bytes: u32,
    extended_cache: bool,
}

impl MemorySystem {
    pub(crate) fn new(
        memory: &MemoryHierarchyConfig,
        tlb: Option<&TlbConfig>,
        contention: Option<&ContentionConfig>,
    ) -> Self {
        let extended_cache = memory.l1i.uses_extended_dimensions()
            || memory.l1d.uses_extended_dimensions()
            || memory
                .l2
                .is_some_and(|level| level.uses_extended_dimensions())
            || memory
                .l3
                .is_some_and(|level| level.uses_extended_dimensions())
            || memory.memory_channels != 1
            || memory.memory_bus_bytes != 8;
        Self {
            hierarchy: CacheHierarchy::new(memory),
            tlb: tlb.map(|config| Tlb::new(*config)),
            contention: contention.map(|config| ContentionState::new(*config)),
            tlb_report: TlbReport::default(),
            mshrs: [
                MshrState::new(&memory.l1i),
                MshrState::new(&memory.l1d),
                MshrState::new(memory.l2.as_ref().unwrap_or(&memory.l1i)),
                MshrState::new(memory.l3.as_ref().unwrap_or(&memory.l1i)),
            ],
            mshr_wait_cycles: 0,
            memory_latency_cycles: memory.memory_latency_cycles,
            memory_channels: memory.memory_channels,
            memory_bus_bytes: memory.memory_bus_bytes,
            extended_cache,
        }
    }

    /// Perform one cacheable access at model `cycle`. The latency includes the TLB walk (on
    /// a miss), the cache-hierarchy latency, MSHR wait cycles when a level's target slots
    /// are full, and shared-port contention for accesses that miss L1.
    pub(crate) fn access(&mut self, kind: AccessKind, addr: u64, cycle: u64) -> AccessOutcome {
        let mut latency = 0u32;
        if let Some(tlb) = self.tlb.as_mut() {
            latency = latency.saturating_add(tlb.lookup(addr, &mut self.tlb_report));
        }
        let outcome = self.hierarchy.access(kind, addr);
        latency = latency.saturating_add(outcome.latency_cycles);
        let mut mshr_wait = 0u64;
        let missed = outcome.missed_levels;
        if missed != 0 {
            let miss_latency = outcome.latency_cycles.max(1);
            if missed & 1 != 0 {
                let idx = if kind.is_fetch() { 0 } else { 1 };
                mshr_wait = mshr_wait.saturating_add(self.mshrs[idx].reserve(cycle, miss_latency));
            }
            if missed & 2 != 0 {
                mshr_wait = mshr_wait.saturating_add(self.mshrs[2].reserve(cycle, miss_latency));
            }
            if missed & 4 != 0 {
                mshr_wait = mshr_wait.saturating_add(self.mshrs[3].reserve(cycle, miss_latency));
            }
        }
        if mshr_wait > 0 {
            self.mshr_wait_cycles = self.mshr_wait_cycles.saturating_add(mshr_wait);
            latency = latency.saturating_add(u32::try_from(mshr_wait).unwrap_or(u32::MAX));
        }
        if let Some(contention) = self.contention.as_mut()
            && outcome.hit_level != Some(1)
        {
            let memory_cycles = if outcome.hit_level.is_none() {
                self.memory_latency_cycles
            } else {
                0
            };
            let cache_cycles = outcome.latency_cycles.saturating_sub(memory_cycles);
            let cache_factor = contention
                .config
                .harts
                .div_ceil(contention.config.shared_ports)
                .saturating_sub(1);
            let bus_factor = (self.memory_bus_bytes / 8).max(1);
            let memory_ports = contention
                .config
                .shared_ports
                .saturating_mul(self.memory_channels)
                .saturating_mul(bus_factor);
            let memory_factor = contention
                .config
                .harts
                .div_ceil(memory_ports.max(1))
                .saturating_sub(1);
            if cache_factor > 0 || memory_factor > 0 {
                let extra = cache_cycles
                    .saturating_mul(cache_factor)
                    .saturating_add(memory_cycles.saturating_mul(memory_factor));
                contention.report.shared_accesses += 1;
                contention.report.contention_cycles = contention
                    .report
                    .contention_cycles
                    .saturating_add(u64::from(extra));
                latency = latency.saturating_add(extra);
            }
        }
        AccessOutcome {
            latency_cycles: latency,
            hit_level: outcome.hit_level,
            missed_levels: outcome.missed_levels,
        }
    }

    pub(crate) fn report_cache(&self) -> CacheReport {
        let mut report = self.hierarchy.report();
        report.mshr_wait_cycles = self.mshr_wait_cycles;
        report
    }

    pub(crate) fn report_cache_model(&self) -> Option<CacheModelReport> {
        if !self.extended_cache {
            return None;
        }
        let report = self.hierarchy.report();
        Some(CacheModelReport {
            mshr_wait_cycles: self.mshr_wait_cycles,
            prefetches_l1i: report.l1i.prefetches,
            prefetches_l1d: report.l1d.prefetches,
            prefetches_l2: report.l2.map_or(0, |stats| stats.prefetches),
            prefetches_l3: report.l3.map_or(0, |stats| stats.prefetches),
        })
    }

    pub(crate) fn report_tlb(&self) -> Option<TlbReport> {
        self.tlb.as_ref().map(|_| self.tlb_report)
    }

    pub(crate) fn report_contention(&self) -> Option<ContentionReport> {
        self.contention.as_ref().map(|state| state.report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CacheConfig;

    fn memory() -> MemoryHierarchyConfig {
        let l1 = CacheConfig::new(2, 1, 64, 1);
        MemoryHierarchyConfig {
            l1i: l1,
            l1d: l1,
            l2: Some(CacheConfig::new(4, 1, 64, 8)),
            l3: None,
            memory_latency_cycles: 100,
            memory_channels: 1,
            memory_bus_bytes: 8,
        }
    }

    fn system(tlb: Option<TlbConfig>, contention: Option<ContentionConfig>) -> MemorySystem {
        MemorySystem::new(&memory(), tlb.as_ref(), contention.as_ref())
    }

    #[test]
    fn default_layer_is_byte_identical_to_the_cache_hierarchy() {
        let mut plain = CacheHierarchy::new(&memory());
        let mut mem = system(None, None);
        for (cycle, (kind, addr)) in [
            (0u64, (AccessKind::Load, 0x1000)),
            (1, (AccessKind::Load, 0x1040)),
            (2, (AccessKind::Load, 0x1000)),
            (3, (AccessKind::Store, 0x1040)),
            (4, (AccessKind::Fetch, 0x2000)),
        ] {
            assert_eq!(mem.access(kind, addr, cycle), plain.access(kind, addr));
        }
        assert_eq!(mem.report_cache(), plain.report());
        assert!(mem.report_tlb().is_none());
        assert!(mem.report_contention().is_none());
        assert!(mem.report_cache_model().is_none());
    }

    #[test]
    fn tlb_miss_charges_the_walk_latency_and_lru_keeps_the_page() {
        let mut mem = system(Some(TlbConfig::new(2, 4096, 20)), None);
        // Cold L1/L2/memory miss: 1 + 8 + 100 = 109, plus a 20-cycle walk.
        assert_eq!(mem.access(AccessKind::Load, 0x1000, 0).latency_cycles, 129);
        // Same page hits the TLB (no walk), but a new line still misses the cache.
        let same_page = mem.access(AccessKind::Load, 0x1040, 1);
        assert_eq!(same_page.hit_level, None);
        assert_eq!(same_page.latency_cycles, 109);
        // Touch page 2 then page 3: page 1 is evicted by LRU, page 2 stays.
        assert_eq!(mem.access(AccessKind::Load, 0x2000, 2).latency_cycles, 129);
        assert_eq!(mem.access(AccessKind::Load, 0x3000, 3).latency_cycles, 129);
        assert_eq!(mem.access(AccessKind::Load, 0x2040, 4).latency_cycles, 109);
        let report = mem.report_tlb().unwrap();
        assert_eq!(report.accesses, 5);
        assert_eq!(report.hits, 2);
        assert_eq!(report.misses, 3);
        assert_eq!(report.walks, 3);
        assert_eq!(report.walk_cycles, 60);
        // The cache report stays cache-only.
        assert_eq!(mem.report_cache().total_accesses, 5);
    }

    #[test]
    fn contention_adds_shared_latency_only_on_l1_misses() {
        let mut mem = system(None, Some(ContentionConfig::new(2, 1)));
        // Cold L1 miss: 1 + 8 + 100 = 109 plus the same shared latency again.
        assert_eq!(
            mem.access(AccessKind::Load, 0x1000, 0).latency_cycles,
            109 * 2
        );
        // L1 hit: no contention.
        let hit = mem.access(AccessKind::Load, 0x1000, 1);
        assert_eq!(hit.hit_level, Some(1));
        assert_eq!(hit.latency_cycles, 1);
        // L1 miss: shared latency doubles (1 + (1 + 8 + 100) * 1).
        let miss = mem.access(AccessKind::Load, 0x5000, 2);
        assert_eq!(miss.hit_level, None);
        assert_eq!(miss.latency_cycles, 109 * 2);
        let report = mem.report_contention().unwrap();
        assert_eq!(report.harts, 2);
        assert_eq!(report.shared_ports, 1);
        assert_eq!(report.shared_accesses, 2);
        assert_eq!(report.contention_cycles, 109 * 2);

        // Two shared ports serve two harts with no added latency.
        let mut wide = system(None, Some(ContentionConfig::new(2, 2)));
        assert_eq!(wide.access(AccessKind::Load, 0x5000, 0).latency_cycles, 109);
        let report = wide.report_contention().unwrap();
        assert_eq!(report.shared_accesses, 0);
        assert_eq!(report.contention_cycles, 0);
    }

    #[test]
    fn memory_channels_reduce_contention_on_the_memory_portion() {
        let mut one_channel = memory();
        one_channel.l1d = CacheConfig::new(2, 1, 64, 1);
        one_channel.l2 = Some(CacheConfig::new(4, 1, 64, 8));
        let mut two_channels = one_channel.clone();
        two_channels.memory_channels = 2;
        let contention = ContentionConfig::new(2, 1);
        let mut one = MemorySystem::new(&one_channel, None, Some(&contention));
        let mut two = MemorySystem::new(&two_channels, None, Some(&contention));
        // Full miss: cache portion 1 + 8 = 9, memory 100. One channel doubles both;
        // two channels double only the cache portion.
        assert_eq!(one.access(AccessKind::Load, 0x1000, 0).latency_cycles, 218);
        assert_eq!(
            two.access(AccessKind::Load, 0x1000, 0).latency_cycles,
            109 + 9
        );
        assert_eq!(two.report_contention().unwrap().contention_cycles, 9);
        assert!(two.report_cache_model().is_some());
    }

    #[test]
    fn mshr_capacity_serializes_concurrent_misses_and_waits_for_a_slot() {
        let mut config = memory();
        config.l1d = CacheConfig {
            mshrs: 1,
            tgts_per_mshr: 1,
            ..config.l1d
        };
        let mut mem = MemorySystem::new(&config, None, None);
        // First miss reserves the single slot for the miss latency (109) from cycle 1.
        assert_eq!(mem.access(AccessKind::Load, 0x1000, 1).latency_cycles, 109);
        // A second miss at the same cycle waits 109 cycles for the slot, then pays its
        // own miss latency.
        let second = mem.access(AccessKind::Load, 0x2000, 1);
        assert_eq!(second.latency_cycles, 109 + 109);
        assert_eq!(mem.report_cache().mshr_wait_cycles, 109);
        let model = mem.report_cache_model().unwrap();
        assert_eq!(model.mshr_wait_cycles, 109);
    }
}
