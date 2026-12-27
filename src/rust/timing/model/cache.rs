// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! LRU set-associative cache levels and a configurable L1/L2/L3 hierarchy.
//!
//! Policy (v1, simplified and documented):
//! - LRU replacement per set; deterministic tie-breaking (first way).
//! - Split L1I/L1D; optional unified L2 and L3. Demand access latency is the sum of the hit
//!   latencies of all levels probed until the line is found, plus the main-memory latency on a
//!   full miss. A hit at L1 therefore costs L1 latency; misses fill all probed levels.
//! - Write-back, write-allocate at L1D. Dirty L1D evictions increment writebacks; writeback
//!   traffic does not stall the pipeline and does not alter lower-level tags in v1. Lower
//!   levels are read-only backing stores for the timing model.
//! - An access uses its start address; unaligned accesses crossing a line are not split.
//! - Device/non-cacheable accesses bypass the hierarchy (latency 1, no cache statistics).

use ir::event::AccessKind;

use crate::config::{CacheConfig, MemoryHierarchyConfig, PrefetchKind, ReplacementPolicy};

/// Counters for one cache level.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub accesses: u64,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub writebacks: u64,
    /// Lines filled by the configured prefetcher (never demand accesses).
    pub prefetches: u64,
}

impl CacheStats {
    /// Hit rate in [0, 1], or None before any access.
    pub fn hit_rate(&self) -> Option<f64> {
        if self.accesses == 0 {
            None
        } else {
            Some(self.hits as f64 / self.accesses as f64)
        }
    }
}

/// Aggregate hierarchy report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheReport {
    pub l1i: CacheStats,
    pub l1d: CacheStats,
    pub l2: Option<CacheStats>,
    pub l3: Option<CacheStats>,
    pub total_accesses: u64,
    pub total_latency_cycles: u64,
    /// Cycles added while waiting for an MSHR target slot (0 with the unlimited default).
    pub mshr_wait_cycles: u64,
}

impl CacheReport {
    /// Average access latency across all cacheable accesses (AMAT-like), if any.
    pub fn average_latency(&self) -> Option<f64> {
        if self.total_accesses == 0 {
            None
        } else {
            Some(self.total_latency_cycles as f64 / self.total_accesses as f64)
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Line {
    tag: u64,
    valid: bool,
    dirty: bool,
    last_used: u64,
    /// Insertion order for FIFO replacement (never updated on a hit).
    fifo_order: u64,
}

#[derive(Debug, Clone, Copy, Default)]
struct PrefetchState {
    last_line: Option<u64>,
    last_delta: Option<i64>,
}

#[derive(Debug, Clone)]
struct CacheLevel {
    config: CacheConfig,
    sets: Vec<Vec<Line>>,
    clock: u64,
    fifo_clock: u64,
    stats: CacheStats,
    prefetch_state: PrefetchState,
}

impl CacheLevel {
    fn new(config: CacheConfig) -> Self {
        let line = Line {
            tag: 0,
            valid: false,
            dirty: false,
            last_used: 0,
            fifo_order: 0,
        };
        Self {
            config,
            sets: vec![vec![line; config.ways as usize]; config.sets as usize],
            clock: 0,
            fifo_clock: 0,
            stats: CacheStats::default(),
            prefetch_state: PrefetchState::default(),
        }
    }

    fn index_tag(&self, addr: u64) -> (usize, u64) {
        let line = addr / u64::from(self.config.line_bytes);
        let sets = u64::from(self.config.sets);
        ((line % sets) as usize, line / sets)
    }

    /// Count one demand probe; on a hit update LRU/dirty. Returns whether it hit.
    fn probe(&mut self, addr: u64, write: bool) -> bool {
        self.stats.accesses += 1;
        self.clock = self.clock.wrapping_add(1);
        let clock = self.clock;
        let lru = self.config.replacement == ReplacementPolicy::Lru;
        let (set_idx, tag) = self.index_tag(addr);
        let mut hit = false;
        {
            let set = &mut self.sets[set_idx];
            if let Some(line) = set.iter_mut().find(|line| line.valid && line.tag == tag) {
                if lru {
                    line.last_used = clock;
                }
                if write {
                    line.dirty = true;
                }
                hit = true;
            }
        }
        if hit {
            self.stats.hits += 1;
        } else {
            self.stats.misses += 1;
        }
        hit
    }

    /// Install/fill a line without counting a demand access. Returns whether a dirty line
    /// was evicted (a writeback to the next level).
    fn install(&mut self, addr: u64, dirty: bool) -> bool {
        self.clock = self.clock.wrapping_add(1);
        self.fifo_clock = self.fifo_clock.wrapping_add(1);
        let clock = self.clock;
        let fifo = self.fifo_clock;
        let lru = self.config.replacement == ReplacementPolicy::Lru;
        let (set_idx, tag) = self.index_tag(addr);
        let mut evicted_valid = false;
        let mut evicted_dirty = false;
        {
            let set = &mut self.sets[set_idx];
            if let Some(line) = set.iter_mut().find(|line| line.valid && line.tag == tag) {
                if lru {
                    line.last_used = clock;
                }
                line.dirty |= dirty;
                return false;
            }
            let way = if let Some(index) = set.iter().position(|line| !line.valid) {
                index
            } else if lru {
                set.iter()
                    .enumerate()
                    .min_by_key(|(_, line)| line.last_used)
                    .map(|(index, _)| index)
                    .unwrap_or(0)
            } else {
                set.iter()
                    .enumerate()
                    .min_by_key(|(_, line)| line.fifo_order)
                    .map(|(index, _)| index)
                    .unwrap_or(0)
            };
            if let Some(slot) = set.get_mut(way) {
                evicted_valid = slot.valid;
                evicted_dirty = slot.valid && slot.dirty;
                *slot = Line {
                    tag,
                    valid: true,
                    dirty,
                    last_used: clock,
                    fifo_order: fifo,
                };
            }
        }
        if evicted_valid {
            self.stats.evictions += 1;
        }
        if evicted_valid && (evicted_dirty || self.config.writeback_clean) {
            self.stats.writebacks += 1;
        }
        evicted_dirty
    }

    fn contains(&self, addr: u64) -> bool {
        let (set_idx, tag) = self.index_tag(addr);
        self.sets[set_idx]
            .iter()
            .any(|line| line.valid && line.tag == tag)
    }

    fn prefetch_install(&mut self, addr: u64) {
        if !self.contains(addr) {
            self.stats.prefetches += 1;
            self.install(addr, false);
        }
    }

    /// Trigger the configured prefetcher for one demand access after its hit/miss decision.
    /// Next-line prefetch fills the next `degree` lines; stride prefetch detects a repeated
    /// line-index delta and fills `degree` targets starting `distance` strides ahead. Both
    /// stop at a `page_bytes` page boundary.
    fn maybe_prefetch(&mut self, addr: u64, kind: AccessKind, miss: bool) {
        let prefetch = self.config.prefetch;
        if prefetch.kind == PrefetchKind::None {
            return;
        }
        if prefetch.on_miss && !miss {
            return;
        }
        match kind {
            AccessKind::Fetch => {
                if !prefetch.on_inst {
                    return;
                }
            }
            AccessKind::Load => {
                if !prefetch.on_data || !prefetch.on_read {
                    return;
                }
            }
            AccessKind::Store => {
                if !prefetch.on_data || !prefetch.on_write {
                    return;
                }
            }
        }
        let line_bytes = u64::from(self.config.line_bytes);
        let page_bytes = u64::from(prefetch.page_bytes);
        let page = addr / page_bytes;
        let line = addr / line_bytes;
        let base = line.saturating_mul(line_bytes);
        let mut targets = Vec::new();
        match prefetch.kind {
            PrefetchKind::None => {}
            PrefetchKind::NextLine => {
                for step in 1..=prefetch.degree {
                    let offset = u64::from(step).saturating_mul(line_bytes);
                    let target = base.saturating_add(offset);
                    if target / page_bytes != page {
                        break;
                    }
                    targets.push(target);
                }
            }
            PrefetchKind::Stride => {
                if let Some(last) = self.prefetch_state.last_line {
                    let delta = line as i64 - last as i64;
                    if delta != 0 && self.prefetch_state.last_delta == Some(delta) {
                        for step in 1..=prefetch.degree {
                            let k = i64::from(prefetch.distance) + i64::from(step);
                            let target_line = line as i64 + k * delta;
                            if target_line < 0 {
                                continue;
                            }
                            let target = (target_line as u64).saturating_mul(line_bytes);
                            if target / page_bytes != page {
                                break;
                            }
                            targets.push(target);
                        }
                    }
                    self.prefetch_state.last_delta = Some(delta);
                }
                self.prefetch_state.last_line = Some(line);
            }
        }
        for target in targets {
            self.prefetch_install(target);
        }
    }
}

/// One cache access result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessOutcome {
    pub latency_cycles: u32,
    /// 1, 2, or 3 for L1/L2/L3 hits; None on a full miss.
    pub hit_level: Option<u8>,
    /// Bitmask of missed levels: bit 0 L1, bit 1 L2, bit 2 L3.
    pub missed_levels: u8,
}

/// L1I + L1D + optional L2/L3 hierarchy with shared total counters.
#[derive(Debug, Clone)]
pub struct CacheHierarchy {
    l1i: CacheLevel,
    l1d: CacheLevel,
    l2: Option<CacheLevel>,
    l3: Option<CacheLevel>,
    memory_latency_cycles: u32,
    total_accesses: u64,
    total_latency_cycles: u64,
}

impl CacheHierarchy {
    pub(crate) fn new(config: &MemoryHierarchyConfig) -> Self {
        Self {
            l1i: CacheLevel::new(config.l1i),
            l1d: CacheLevel::new(config.l1d),
            l2: config.l2.map(CacheLevel::new),
            l3: config.l3.map(CacheLevel::new),
            memory_latency_cycles: config.memory_latency_cycles,
            total_accesses: 0,
            total_latency_cycles: 0,
        }
    }

    /// Perform one access. Cacheable fetches use L1I; loads/stores use L1D. The caller must
    /// bypass the hierarchy for device/non-cacheable accesses.
    pub(crate) fn access(&mut self, kind: AccessKind, addr: u64) -> AccessOutcome {
        let fetch = kind.is_fetch();
        let write = kind.is_write();
        let mut latency = 0u32;
        let mut missed_levels = 0u8;
        let l1_hit = if fetch {
            let hit = self.l1i.probe(addr, false);
            let config = self.l1i.config;
            latency = latency.saturating_add(config.hit_latency());
            if !hit {
                missed_levels |= 1;
                latency = latency.saturating_add(config.response_latency);
            }
            self.l1i.maybe_prefetch(addr, kind, !hit);
            hit
        } else {
            let hit = self.l1d.probe(addr, write);
            let config = self.l1d.config;
            latency = latency.saturating_add(config.hit_latency());
            if !hit {
                missed_levels |= 1;
                latency = latency.saturating_add(config.response_latency);
            }
            self.l1d.maybe_prefetch(addr, kind, !hit);
            hit
        };
        if l1_hit {
            self.finish_access(latency);
            return AccessOutcome {
                latency_cycles: latency,
                hit_level: Some(1),
                missed_levels,
            };
        }

        let mut hit_level = None;
        let mut probed_l2 = false;
        if let Some(l2) = self.l2.as_mut() {
            probed_l2 = true;
            let hit = l2.probe(addr, false);
            let config = l2.config;
            latency = latency.saturating_add(config.hit_latency());
            if hit {
                hit_level = Some(2);
            } else {
                missed_levels |= 2;
                latency = latency.saturating_add(config.response_latency);
            }
            l2.maybe_prefetch(addr, kind, !hit);
        }
        if hit_level.is_none()
            && let Some(l3) = self.l3.as_mut()
        {
            let hit = l3.probe(addr, false);
            let config = l3.config;
            latency = latency.saturating_add(config.hit_latency());
            if hit {
                hit_level = Some(3);
            } else {
                missed_levels |= 4;
                latency = latency.saturating_add(config.response_latency);
            }
            l3.maybe_prefetch(addr, kind, !hit);
        }
        if hit_level.is_none() {
            latency = latency.saturating_add(self.memory_latency_cycles);
        }

        // Fill every probed level that missed, plus L1 (write-allocate on stores).
        if fetch {
            self.l1i.install(addr, false);
        } else if !write || self.l1d.config.write_allocate {
            self.l1d.install(addr, write);
        }
        if probed_l2
            && hit_level != Some(2)
            && let Some(l2) = self.l2.as_mut()
        {
            l2.install(addr, false);
        }
        if hit_level != Some(2)
            && hit_level != Some(3)
            && let Some(l3) = self.l3.as_mut()
        {
            l3.install(addr, false);
        }

        self.finish_access(latency);
        AccessOutcome {
            latency_cycles: latency,
            hit_level,
            missed_levels,
        }
    }

    fn finish_access(&mut self, latency: u32) {
        self.total_accesses += 1;
        self.total_latency_cycles = self.total_latency_cycles.saturating_add(u64::from(latency));
    }

    pub(crate) fn report(&self) -> CacheReport {
        CacheReport {
            l1i: self.l1i.stats,
            l1d: self.l1d.stats,
            l2: self.l2.as_ref().map(|l2| l2.stats),
            l3: self.l3.as_ref().map(|l3| l3.stats),
            total_accesses: self.total_accesses,
            total_latency_cycles: self.total_latency_cycles,
            mshr_wait_cycles: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CacheConfig;

    fn level(sets: u32, ways: u32, line_bytes: u32, latency: u32) -> CacheLevel {
        CacheLevel::new(CacheConfig::new(sets, ways, line_bytes, latency))
    }

    #[test]
    fn lru_evicts_the_least_recently_used_line() {
        let mut cache = level(1, 2, 64, 1);
        assert!(!cache.probe(0x0000, false));
        cache.install(0x0000, false);
        assert!(!cache.probe(0x0040, false));
        cache.install(0x0040, false);
        assert!(cache.probe(0x0000, false)); // touch line 0 so line 1 is LRU
        assert!(!cache.probe(0x0080, false));
        cache.install(0x0080, false);
        assert_eq!(cache.stats.evictions, 1);
        assert!(cache.probe(0x0000, false));
        assert!(!cache.probe(0x0040, false), "line 1 should be evicted");
        assert!(cache.probe(0x0080, false));
    }

    #[test]
    fn dirty_eviction_counts_a_writeback() {
        let mut cache = level(1, 1, 64, 1);
        assert!(!cache.probe(0x0000, true));
        cache.install(0x0000, true);
        assert!(!cache.probe(0x0040, false));
        let dirty_evicted = cache.install(0x0040, false);
        assert!(dirty_evicted);
        assert_eq!(cache.stats.evictions, 1);
        assert_eq!(cache.stats.writebacks, 1);

        let mut clean = level(1, 1, 64, 1);
        assert!(!clean.probe(0x0000, false));
        clean.install(0x0000, false);
        assert!(!clean.probe(0x0040, false));
        assert!(!clean.install(0x0040, false));
        assert_eq!(clean.stats.writebacks, 0);
    }

    fn hierarchy(sets: u32, l2: bool) -> CacheHierarchy {
        let l1 = CacheConfig::new(sets, 1, 64, 1);
        let config = MemoryHierarchyConfig {
            l1i: l1,
            l1d: l1,
            l2: l2.then(|| CacheConfig::new(4, 1, 64, 8)),
            l3: None,
            memory_latency_cycles: 100,
            memory_channels: 1,
            memory_bus_bytes: 8,
        };
        CacheHierarchy::new(&config)
    }

    #[test]
    fn hierarchy_latency_and_fill_levels() {
        let mut h = hierarchy(2, true);
        assert_eq!(
            h.access(AccessKind::Load, 0x0000),
            AccessOutcome {
                latency_cycles: 109,
                hit_level: None,
                missed_levels: 3
            }
        );
        // Set 0: line 0 -> evict line 0 with line 2 in L1, but L2 still has line 0.
        assert_eq!(
            h.access(AccessKind::Load, 0x0080).latency_cycles,
            109,
            "L1 and L2 miss, memory"
        );
        assert_eq!(
            h.access(AccessKind::Load, 0x0000),
            AccessOutcome {
                latency_cycles: 9,
                hit_level: Some(2),
                missed_levels: 1
            }
        );
        assert_eq!(
            h.access(AccessKind::Load, 0x0000),
            AccessOutcome {
                latency_cycles: 1,
                hit_level: Some(1),
                missed_levels: 0
            }
        );
        let report = h.report();
        assert_eq!(report.l1d.accesses, 4);
        assert_eq!(report.l1d.hits, 1);
        assert_eq!(report.l1d.misses, 3);
        let l2 = report.l2.unwrap();
        assert_eq!(l2.accesses, 3);
        assert_eq!(l2.hits, 1);
        assert_eq!(l2.misses, 2);
        assert_eq!(report.total_accesses, 4);
        assert_eq!(report.total_latency_cycles, 109 + 109 + 9 + 1);
    }

    #[test]
    fn l1i_and_l1d_are_independent() {
        let mut h = hierarchy(2, false);
        assert_eq!(h.access(AccessKind::Fetch, 0x0000).hit_level, None);
        // Memory latency 100, L1 miss latency = 1 + 100.
        assert_eq!(h.access(AccessKind::Fetch, 0x0000).hit_level, Some(1));
        assert_eq!(
            h.access(AccessKind::Load, 0x0000).hit_level,
            None,
            "data miss after fetch instead of sharing L1I"
        );
        assert_eq!(h.access(AccessKind::Load, 0x0000).hit_level, Some(1));
        let report = h.report();
        assert_eq!(report.l1i.accesses, 2);
        assert_eq!(report.l1i.hits, 1);
        assert_eq!(report.l1d.accesses, 2);
        assert_eq!(report.l1d.hits, 1);
    }

    #[test]
    fn store_miss_allocates_and_marks_l1d_dirty() {
        let mut h = hierarchy(1, false);
        let first = h.access(AccessKind::Store, 0x0000);
        assert_eq!(first.latency_cycles, 101);
        let second = h.access(AccessKind::Store, 0x0000);
        assert_eq!(second.hit_level, Some(1));
        // Different line in the same single-way set evicts the dirty line.
        let third = h.access(AccessKind::Load, 0x0040);
        assert_eq!(third.hit_level, None);
        let report = h.report();
        assert_eq!(report.l1d.accesses, 3);
        assert_eq!(report.l1d.evictions, 1);
        assert_eq!(report.l1d.writebacks, 1);
    }

    #[test]
    fn hit_rate_is_none_without_accesses() {
        assert_eq!(CacheStats::default().hit_rate(), None);
        assert_eq!(
            CacheReport {
                l1i: CacheStats::default(),
                l1d: CacheStats::default(),
                l2: None,
                l3: None,
                total_accesses: 0,
                total_latency_cycles: 0,
                mshr_wait_cycles: 0,
            }
            .average_latency(),
            None
        );
    }

    #[test]
    fn fifo_evicts_in_insertion_order_not_lru_order() {
        let mut config = CacheConfig::new(1, 2, 64, 1);
        config.replacement = ReplacementPolicy::Fifo;
        let mut cache = CacheLevel::new(config);
        assert!(!cache.probe(0x0000, false));
        cache.install(0x0000, false);
        assert!(!cache.probe(0x0040, false));
        cache.install(0x0040, false);
        // Touch line 0; LRU would keep it and evict line 1, FIFO still evicts line 0.
        assert!(cache.probe(0x0000, false));
        assert!(!cache.probe(0x0080, false));
        cache.install(0x0080, false);
        assert!(
            !cache.probe(0x0000, false),
            "oldest inserted line is evicted"
        );
        assert!(cache.probe(0x0040, false));
        assert_eq!(cache.stats.evictions, 1);
    }

    #[test]
    fn sequential_access_and_response_latency_shape_hit_and_miss_latency() {
        let mut config = CacheConfig::new(2, 1, 64, 1);
        config.tag_latency = 1;
        config.data_latency = 2;
        // Parallel access derives max(tag, data) = 2.
        assert_eq!(config.hit_latency(), 2);
        config.sequential_access = true;
        assert_eq!(config.hit_latency(), 3);
        config.response_latency = 4;
        let hierarchy_config = MemoryHierarchyConfig {
            l1i: config,
            l1d: config,
            l2: None,
            l3: None,
            memory_latency_cycles: 10,
            memory_channels: 1,
            memory_bus_bytes: 8,
        };
        let mut h = CacheHierarchy::new(&hierarchy_config);
        let miss = h.access(AccessKind::Load, 0x1000);
        // L1 miss: hit latency 3 + response 4 + memory 10.
        assert_eq!(miss.latency_cycles, 17);
        assert_eq!(miss.missed_levels, 1);
        let hit = h.access(AccessKind::Load, 0x1000);
        assert_eq!(hit.latency_cycles, 3);
    }

    #[test]
    fn next_line_prefetch_fills_ahead_and_stops_at_page_boundary() {
        let mut config = CacheConfig::new(8, 1, 64, 1);
        config.prefetch.kind = PrefetchKind::NextLine;
        config.prefetch.degree = 2;
        config.prefetch.page_bytes = 4096;
        config.prefetch.on_miss = true;
        let hierarchy_config = MemoryHierarchyConfig {
            l1i: config,
            l1d: config,
            l2: None,
            l3: None,
            memory_latency_cycles: 100,
            memory_channels: 1,
            memory_bus_bytes: 8,
        };
        let mut h = CacheHierarchy::new(&hierarchy_config);
        assert_eq!(h.access(AccessKind::Load, 0x1f00).latency_cycles, 101);
        // Prefetch filled the next two lines within the same 4 KiB page (page 1).
        assert_eq!(h.access(AccessKind::Load, 0x1f40).hit_level, Some(1));
        assert_eq!(h.access(AccessKind::Load, 0x1f80).hit_level, Some(1));
        assert_eq!(h.report().l1d.prefetches, 2);
        // At the page edge (0x2000 starts page 2), prefetching stops instead of crossing.
        assert_eq!(h.access(AccessKind::Load, 0x1fc0).hit_level, None);
        assert_eq!(h.report().l1d.prefetches, 2);
        assert_eq!(h.access(AccessKind::Load, 0x2000).hit_level, None);
        assert_eq!(h.report().l1d.prefetches, 4);
    }

    #[test]
    fn stride_prefetch_confirms_a_repeated_stride() {
        let mut config = CacheConfig::new(8, 1, 64, 1);
        config.prefetch.kind = PrefetchKind::Stride;
        config.prefetch.degree = 1;
        config.prefetch.distance = 0;
        config.prefetch.on_miss = true;
        let hierarchy_config = MemoryHierarchyConfig {
            l1i: config,
            l1d: config,
            l2: None,
            l3: None,
            memory_latency_cycles: 100,
            memory_channels: 1,
            memory_bus_bytes: 8,
        };
        let mut h = CacheHierarchy::new(&hierarchy_config);
        // Line 0 misses; line 1 misses and records delta 1; line 2 confirms and prefetches line 3.
        assert_eq!(h.access(AccessKind::Load, 0x0000).hit_level, None);
        assert_eq!(h.access(AccessKind::Load, 0x0040).hit_level, None);
        assert_eq!(h.access(AccessKind::Load, 0x0080).hit_level, None);
        assert_eq!(h.access(AccessKind::Load, 0x00c0).hit_level, Some(1));
        assert_eq!(h.report().l1d.prefetches, 1);
    }

    #[test]
    fn write_no_allocate_and_writeback_clean_change_allocation_and_writebacks() {
        let mut config = CacheConfig::new(1, 1, 64, 1);
        config.write_allocate = false;
        let hierarchy_config = MemoryHierarchyConfig {
            l1i: config,
            l1d: config,
            l2: None,
            l3: None,
            memory_latency_cycles: 10,
            memory_channels: 1,
            memory_bus_bytes: 8,
        };
        let mut h = CacheHierarchy::new(&hierarchy_config);
        // A store miss with write_allocate=false does not install the line in L1D.
        assert_eq!(h.access(AccessKind::Store, 0x2000).hit_level, None);
        assert_eq!(h.access(AccessKind::Store, 0x2000).hit_level, None);
        assert_eq!(h.report().l1d.misses, 2);

        let mut clean_config = CacheConfig::new(1, 1, 64, 1);
        clean_config.writeback_clean = true;
        let clean_hierarchy = MemoryHierarchyConfig {
            l1i: clean_config,
            l1d: clean_config,
            l2: None,
            l3: None,
            memory_latency_cycles: 10,
            memory_channels: 1,
            memory_bus_bytes: 8,
        };
        let mut clean = CacheHierarchy::new(&clean_hierarchy);
        assert_eq!(clean.access(AccessKind::Load, 0x3000).hit_level, None);
        // A clean eviction now counts as a writeback with writeback_clean enabled.
        assert_eq!(clean.access(AccessKind::Load, 0x3040).hit_level, None);
        assert_eq!(clean.report().l1d.writebacks, 1);
    }
}
