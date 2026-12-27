// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Shared memory-system layer: cache hierarchy plus optional TLB and multi-hart contention.
//!
//! With the default config (`tlb: None`, `contention: None`) this layer is a pure pass-through
//! to the cache hierarchy, so existing rows stay byte-identical. Device/non-cacheable accesses
//! are filtered by the callers before reaching this layer and bypass it (one cycle, no stats).

use ir::event::AccessKind;

use crate::cache::{AccessOutcome, CacheHierarchy, CacheReport};
use crate::config::{ContentionConfig, MemoryHierarchyConfig, TlbConfig};
use crate::report::{ContentionReport, TlbReport};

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

    /// Round-robin shared-port penalty factor: ceil(harts / shared_ports) - 1.
    fn factor(&self) -> u32 {
        self.config
            .harts
            .div_ceil(self.config.shared_ports)
            .saturating_sub(1)
    }
}

/// Cache hierarchy plus optional TLB and multi-hart contention for one model instance.
pub(crate) struct MemorySystem {
    hierarchy: CacheHierarchy,
    tlb: Option<Tlb>,
    contention: Option<ContentionState>,
    tlb_report: TlbReport,
}

impl MemorySystem {
    pub(crate) fn new(
        memory: &MemoryHierarchyConfig,
        tlb: Option<&TlbConfig>,
        contention: Option<&ContentionConfig>,
    ) -> Self {
        Self {
            hierarchy: CacheHierarchy::new(memory),
            tlb: tlb.map(|config| Tlb::new(*config)),
            contention: contention.map(|config| ContentionState::new(*config)),
            tlb_report: TlbReport::default(),
        }
    }

    /// Perform one cacheable access. The latency includes the TLB walk (on a miss), the
    /// cache-hierarchy latency, and any shared-port contention for accesses that miss L1.
    pub(crate) fn access(&mut self, kind: AccessKind, addr: u64) -> AccessOutcome {
        let mut latency = 0u32;
        if let Some(tlb) = self.tlb.as_mut() {
            latency = latency.saturating_add(tlb.lookup(addr, &mut self.tlb_report));
        }
        let outcome = self.hierarchy.access(kind, addr);
        latency = latency.saturating_add(outcome.latency_cycles);
        if let Some(contention) = self.contention.as_mut()
            && outcome.hit_level != Some(1)
        {
            let factor = contention.factor();
            if factor > 0 {
                let extra = outcome.latency_cycles.saturating_mul(factor);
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
        }
    }

    pub(crate) fn report_cache(&self) -> CacheReport {
        self.hierarchy.report()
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
        }
    }

    fn system(tlb: Option<TlbConfig>, contention: Option<ContentionConfig>) -> MemorySystem {
        MemorySystem::new(&memory(), tlb.as_ref(), contention.as_ref())
    }

    #[test]
    fn default_layer_is_byte_identical_to_the_cache_hierarchy() {
        let mut plain = CacheHierarchy::new(&memory());
        let mut mem = system(None, None);
        for (kind, addr) in [
            (AccessKind::Load, 0x1000),
            (AccessKind::Load, 0x1040),
            (AccessKind::Load, 0x1000),
            (AccessKind::Store, 0x1040),
            (AccessKind::Fetch, 0x2000),
        ] {
            assert_eq!(mem.access(kind, addr), plain.access(kind, addr));
        }
        assert_eq!(mem.report_cache(), plain.report());
        assert!(mem.report_tlb().is_none());
        assert!(mem.report_contention().is_none());
    }

    #[test]
    fn tlb_miss_charges_the_walk_latency_and_lru_keeps_the_page() {
        let mut mem = system(Some(TlbConfig::new(2, 4096, 20)), None);
        // Cold L1/L2/memory miss: 1 + 8 + 100 = 109, plus a 20-cycle walk.
        assert_eq!(mem.access(AccessKind::Load, 0x1000).latency_cycles, 129);
        // Same page hits the TLB (no walk), but a new line still misses the cache.
        let same_page = mem.access(AccessKind::Load, 0x1040);
        assert_eq!(same_page.hit_level, None);
        assert_eq!(same_page.latency_cycles, 109);
        // Touch page 2 then page 3: page 1 is evicted by LRU, page 2 stays.
        assert_eq!(mem.access(AccessKind::Load, 0x2000).latency_cycles, 129);
        assert_eq!(mem.access(AccessKind::Load, 0x3000).latency_cycles, 129);
        assert_eq!(mem.access(AccessKind::Load, 0x2040).latency_cycles, 109);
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
        assert_eq!(mem.access(AccessKind::Load, 0x1000).latency_cycles, 109 * 2);
        // L1 hit: no contention.
        let hit = mem.access(AccessKind::Load, 0x1000);
        assert_eq!(hit.hit_level, Some(1));
        assert_eq!(hit.latency_cycles, 1);
        // L1 miss: shared latency doubles (1 + (1 + 8 + 100) * 1).
        let miss = mem.access(AccessKind::Load, 0x5000);
        assert_eq!(miss.hit_level, None);
        assert_eq!(miss.latency_cycles, 109 * 2);
        let report = mem.report_contention().unwrap();
        assert_eq!(report.harts, 2);
        assert_eq!(report.shared_ports, 1);
        assert_eq!(report.shared_accesses, 2);
        assert_eq!(report.contention_cycles, 109 * 2);

        // Two shared ports serve two harts with no added latency.
        let mut wide = system(None, Some(ContentionConfig::new(2, 2)));
        assert_eq!(wide.access(AccessKind::Load, 0x5000).latency_cycles, 109);
        let report = wide.report_contention().unwrap();
        assert_eq!(report.shared_accesses, 0);
        assert_eq!(report.contention_cycles, 0);
    }
}
