//! Architecturally invisible translation cache (a real TLB) for the Sv39/Sv48/Sv57 walker.
//!
//! The TLB caches *walk results only*: the leaf PTE value, that PTE's physical address, and
//! the leaf's page shift. It never caches a permission decision, a PMP verdict, or the A/D
//! state, so a hit re-runs exactly the checks the uncached walker runs (MXR/SUM, the U bit
//! against the effective privilege, the required access, the leaf PMP check, and the
//! hardware A/D write-back). `mstatus`, privilege, MPRV and PMP *matching* therefore need
//! no invalidation hook at all.
//!
//! What does need invalidation, and how it is covered:
//! * `satp` is part of every tag, so a new address space simply never matches an old entry.
//! * A write to any page holding a cached PTE bumps the bus translation epoch
//!   ([`Bus::watch_pte_page`] / [`Bus::tlb_epoch`]); an entry is reused only while the epoch
//!   is unchanged. That holds even when software rewrites a page table without executing a
//!   fence, so the cache is architecturally invisible rather than merely fence-correct.
//! * `SFENCE.VMA` drops entries scoped by its rs1 (address) and rs2 (ASID) operands.
//! * A PMP *rule* change drops everything, because a cached walk skips the implicit PTE
//!   reads that PMP gates.
//! * Checkpoint restore starts cold: the TLB is derived state and is never serialized, so
//!   `STATE_ABI` is unchanged by its existence.
//!
//! Replacement is set-associative with a per-set round-robin victim and a fixed geometry (no
//! runtime knob), and [`TlbStats`] is observation-only: the same program reaches the same
//! architectural state with or without this cache, which is what the differential test in
//! [`crate::mmu`] asserts against the uncached walker.
//!
//! [`Bus::watch_pte_page`]: crate::bus::Bus::watch_pte_page
//! [`Bus::tlb_epoch`]: crate::bus::Bus::tlb_epoch

use crate::mmu::{Leaf, PGSHIFT, satp_asid};

/// Cache geometry: 64 sets x 4 ways = 256 live translations. The set count is a power of two
/// so the set index is a mask, and the size is fixed so two runs behave identically.
const SETS: usize = 64;
const WAYS: usize = 4;
const SET_MASK: usize = SETS - 1;
/// Fibonacci hashing constant (the 64-bit golden ratio); deterministic, unlike std's
/// randomly seeded `RandomState`.
const HASH_MUL: u64 = 0x9E37_79B9_7F4A_7C15;

/// One cache line: a leaf PTE plus the tags that decide whether it still applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Slot {
    valid: bool,
    /// `satp` at fill time (mode + ASID + root PPN), compared exactly.
    satp: u64,
    /// `va >> 12` of a virtual address that produced this leaf. Stored unmasked: the leaf
    /// shift decides how many low bits a lookup ignores, which is what lets one entry cover
    /// a whole superpage.
    vpn: u64,
    /// Bus translation epoch at fill time; a moved epoch abandons the entry.
    epoch: u64,
    leaf: Leaf,
}

/// True when `slot` also translates `vpn`: equal above the leaf's own page granularity, which
/// is what lets one entry cover a whole 2 MiB / 1 GiB superpage.
fn covers(slot: &Slot, vpn: u64) -> bool {
    slot.vpn >> slot.leaf.shift == vpn >> slot.leaf.shift
}

/// Set index of a leaf-granular VPN. The caller masks off the bits the leaf ignores, so one
/// superpage maps to one set no matter which of its pages is being translated.
fn set_of(masked_vpn: u64) -> usize {
    ((masked_vpn.wrapping_mul(HASH_MUL) >> 52) as usize) & SET_MASK
}

/// Observation-only cache counters. Never serialized and never consulted by execution, so
/// two runs of the same program can differ in these numbers and in nothing else.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TlbStats {
    /// Translations that asked the cache (paging active, first stage).
    pub lookups: u64,
    /// Reuses of a still-valid entry.
    pub hits: u64,
    /// Page-table walks performed: miss, stale epoch, or fence-invalidated.
    pub walks: u64,
    /// Valid slots overwritten by the round-robin victim.
    pub evictions: u64,
    /// Full flushes (restore, PMP rule change, unscoped `SFENCE.VMA`).
    pub flushes: u64,
    /// Entries dropped by an address- or ASID-scoped `SFENCE.VMA`.
    pub fence_drops: u64,
    /// Entries abandoned because a watched page-table page was written.
    pub epoch_drops: u64,
}

/// Per-hart translation cache. Derived state: not part of the architectural hart state and
/// not part of any checkpoint payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tlb {
    slots: Vec<Slot>,
    /// Per-set round-robin victim pointer; deterministic replacement.
    victims: Vec<usize>,
    stats: TlbStats,
}

impl Default for Tlb {
    fn default() -> Self {
        Self::new()
    }
}

impl Tlb {
    pub fn new() -> Self {
        Self {
            slots: vec![Slot::default(); SETS * WAYS],
            victims: vec![0; SETS],
            stats: TlbStats::default(),
        }
    }

    /// Maximum number of live translations.
    pub fn capacity(&self) -> usize {
        SETS * WAYS
    }

    /// Number of currently live translations.
    pub fn entries(&self) -> usize {
        self.slots.iter().filter(|slot| slot.valid).count()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.iter().all(|slot| !slot.valid)
    }

    pub fn stats(&self) -> TlbStats {
        self.stats
    }

    /// Look up the leaf for `vpn` (= `va >> 12`) under `satp`. Returns the slot index and a
    /// copy of the cached leaf; `None` means the caller must walk and then [`Tlb::insert`].
    ///
    /// `levels` is the satp mode's level count. The leaf may sit at any level and the level
    /// decides how many low VPN bits its tag ignores, so one set per possible leaf level is
    /// probed: 3 for Sv39, 4 for Sv48, 5 for Sv57.
    pub(crate) fn lookup(
        &mut self,
        satp: u64,
        vpn: u64,
        levels: u64,
        epoch: u64,
    ) -> Option<(usize, Leaf)> {
        self.stats.lookups += 1;
        for level in 0..levels {
            let shift = (levels - 1 - level) * 9;
            let set = set_of(vpn >> shift);
            for way in 0..WAYS {
                let index = set * WAYS + way;
                let slot = self.slots[index];
                if !slot.valid || slot.satp != satp || !covers(&slot, vpn) {
                    continue;
                }
                if slot.epoch != epoch {
                    // A watched page-table page was rewritten; the cached leaf is no longer a
                    // fact about memory. Drop it here so the slot is reusable immediately.
                    self.slots[index].valid = false;
                    self.stats.epoch_drops += 1;
                    return None;
                }
                self.stats.hits += 1;
                return Some((index, slot.leaf));
            }
        }
        None
    }

    /// Install a freshly walked leaf and return the slot index that holds it.
    pub(crate) fn insert(&mut self, satp: u64, vpn: u64, epoch: u64, leaf: Leaf) -> usize {
        self.stats.walks += 1;
        let set = set_of(vpn >> leaf.shift);
        let base = set * WAYS;
        for way in 0..WAYS {
            let index = base + way;
            let slot = self.slots[index];
            if slot.valid && slot.satp == satp && covers(&slot, vpn) {
                return self.fill(index, satp, vpn, epoch, leaf);
            }
        }
        for way in 0..WAYS {
            let index = base + way;
            if !self.slots[index].valid {
                return self.fill(index, satp, vpn, epoch, leaf);
            }
        }
        let way = self.victims[set];
        self.victims[set] = (way + 1) % WAYS;
        self.stats.evictions += 1;
        self.fill(base + way, satp, vpn, epoch, leaf)
    }

    fn fill(&mut self, index: usize, satp: u64, vpn: u64, epoch: u64, leaf: Leaf) -> usize {
        self.slots[index] = Slot {
            valid: true,
            satp,
            vpn,
            epoch,
            leaf,
        };
        index
    }

    /// Record the leaf PTE after a hardware A/D write-back so the cache converges on memory.
    /// Only A/D bits can have changed: the write-back is derived from the cached PTE. Every
    /// slot holding that same PTE is refreshed, because a superpage can be cached under more
    /// than one tag and a lagging copy would issue a redundant (though value-identical) store.
    pub(crate) fn update_pte(&mut self, index: usize, pte: u64) {
        let Some(addr) = self.slots.get(index).map(|slot| slot.leaf.pte_addr) else {
            return;
        };
        for slot in self.slots.iter_mut() {
            if slot.valid && slot.leaf.pte_addr == addr {
                slot.leaf.pte = pte;
            }
        }
    }

    /// `SFENCE.VMA rs1, rs2`. `None` is the x0 encoding ("all addresses" / "all ASIDs").
    pub(crate) fn sfence(&mut self, addr: Option<u64>, asid: Option<u16>) {
        if addr.is_none() && asid.is_none() {
            self.flush();
            return;
        }
        let vpn = addr.map(|va| va >> PGSHIFT);
        let mut dropped = 0u64;
        for slot in self.slots.iter_mut() {
            if !slot.valid {
                continue;
            }
            if asid.is_some_and(|want| satp_asid(slot.satp) != want) {
                continue;
            }
            if vpn.is_some_and(|want| !covers(slot, want)) {
                continue;
            }
            slot.valid = false;
            dropped += 1;
        }
        self.stats.fence_drops += dropped;
    }

    /// Drop everything: checkpoint restore, a PMP rule change, or an unscoped fence.
    pub(crate) fn flush(&mut self) {
        for slot in self.slots.iter_mut() {
            slot.valid = false;
        }
        self.stats.flushes += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(shift: u64) -> Leaf {
        Leaf {
            pte: 0xef | (1 << 6),
            pte_addr: 0x8000_3000,
            shift,
        }
    }

    /// Sv39: three levels, so the leaf may sit at shift 0, 9 or 18.
    const LEVELS: u64 = 3;

    fn satp(mode: u64, asid: u64, ppn: u64) -> u64 {
        (mode << 60) | (asid << 44) | ppn
    }

    #[test]
    fn set_index_is_deterministic_and_in_range() {
        for vpn in [0u64, 1, 0x3f, 0x40, 0x1234_5678, u64::MAX] {
            let a = set_of(vpn);
            assert_eq!(a, set_of(vpn));
            assert!(a < SETS);
        }
    }

    #[test]
    fn lookup_returns_the_inserted_leaf_and_counts_once() {
        let mut tlb = Tlb::new();
        let s = satp(8, 3, 0x1000);
        let vpn = 0x40_0000 >> PGSHIFT;
        assert_eq!(tlb.lookup(s, vpn, LEVELS, 7), None);
        let index = tlb.insert(s, vpn, 7, leaf(0));
        let (hit_index, hit_leaf) = tlb.lookup(s, vpn, LEVELS, 7).expect("hit");
        assert_eq!(hit_index, index);
        assert_eq!(hit_leaf, leaf(0));
        assert_eq!(tlb.entries(), 1);
        let stats = tlb.stats();
        assert_eq!((stats.lookups, stats.hits, stats.walks), (2, 1, 1));
    }

    #[test]
    fn tags_are_satp_and_epoch_exact() {
        let mut tlb = Tlb::new();
        let s = satp(8, 3, 0x1000);
        let vpn = 0x40_0000 >> PGSHIFT;
        tlb.insert(s, vpn, 7, leaf(0));
        // A different ASID, root, mode, or epoch never matches.
        assert_eq!(tlb.lookup(satp(8, 4, 0x1000), vpn, LEVELS, 7), None);
        assert_eq!(tlb.lookup(satp(8, 3, 0x2000), vpn, LEVELS, 7), None);
        assert_eq!(tlb.lookup(satp(9, 3, 0x1000), vpn, LEVELS, 7), None);
        assert_eq!(tlb.lookup(s, vpn, LEVELS, 8), None);
        // The stale entry was dropped, so the cache is empty again.
        assert!(tlb.is_empty());
        assert_eq!(tlb.stats().epoch_drops, 1);
    }

    #[test]
    fn one_superpage_entry_covers_every_page_inside_it() {
        let mut tlb = Tlb::new();
        let s = satp(8, 0, 0x1000);
        // A 2 MiB leaf (shift 9) filled from VA 0x4000_0000 covers 0x4000_0000..0x401f_ffff.
        let base = 0x4000_0000u64 >> PGSHIFT;
        tlb.insert(s, base, 1, leaf(9));
        for offset in [0u64, 1, 0x1ff] {
            assert!(
                tlb.lookup(s, base + offset, LEVELS, 1).is_some(),
                "offset={offset}"
            );
        }
        // The next 2 MiB page is outside the leaf.
        assert_eq!(tlb.lookup(s, base + 0x200, LEVELS, 1), None);
    }

    #[test]
    fn sfence_scopes_by_address_and_asid() {
        let mut tlb = Tlb::new();
        let a = satp(8, 1, 0x1000);
        let b = satp(8, 2, 0x1000);
        let va1 = 0x1000_0000u64;
        let va2 = 0x2000_0000u64;
        tlb.insert(a, va1 >> PGSHIFT, 1, leaf(0));
        tlb.insert(a, va2 >> PGSHIFT, 1, leaf(0));
        tlb.insert(b, va1 >> PGSHIFT, 1, leaf(0));
        assert_eq!(tlb.entries(), 3);

        // rs1 = address only: every ASID mapping that page goes.
        tlb.sfence(Some(va1), None);
        assert_eq!(tlb.stats().fence_drops, 2);
        assert_eq!(tlb.entries(), 1);
        assert!(tlb.lookup(a, va2 >> PGSHIFT, LEVELS, 1).is_some());

        // rs2 = ASID only: the remaining entry belongs to ASID 1.
        tlb.sfence(None, Some(2));
        assert_eq!(tlb.entries(), 1);
        tlb.sfence(None, Some(1));
        assert!(tlb.is_empty());

        // x0, x0 flushes and is counted as a flush, not a scoped drop.
        tlb.insert(a, va1 >> PGSHIFT, 1, leaf(0));
        let before = tlb.stats().fence_drops;
        tlb.sfence(None, None);
        assert!(tlb.is_empty());
        assert_eq!(tlb.stats().fence_drops, before);
        assert_eq!(tlb.stats().flushes, 1);
    }

    #[test]
    fn a_scoped_fence_keeps_an_unrelated_superpage_entry() {
        let mut tlb = Tlb::new();
        let s = satp(8, 0, 0x1000);
        tlb.insert(s, 0x4000_0000 >> PGSHIFT, 1, leaf(9));
        tlb.sfence(Some(0x6000_0000), None);
        assert_eq!(tlb.entries(), 1);
        tlb.sfence(Some(0x4010_0000), None);
        assert!(tlb.is_empty());
    }

    #[test]
    fn round_robin_eviction_is_deterministic_when_a_set_is_full() {
        let mut tlb = Tlb::new();
        let s = satp(8, 0, 0x1000);
        // Four distinct VPNs that hash to the same set fill it; the fifth evicts way 0.
        let mut same_set: Vec<u64> = Vec::new();
        let mut vpn = 1u64;
        while same_set.len() < WAYS + 1 {
            if set_of(vpn) == 0 {
                same_set.push(vpn);
            }
            vpn += 1;
        }
        for (n, v) in same_set.iter().enumerate() {
            tlb.insert(s, *v, 1, leaf(0));
            assert_eq!(tlb.stats().evictions, if n >= WAYS { 1 } else { 0 });
        }
        assert_eq!(tlb.entries(), WAYS);
        // The first inserted VPN is gone; the last WAYS remain.
        assert_eq!(tlb.lookup(s, same_set[0], LEVELS, 1), None);
        for v in &same_set[1..] {
            assert!(tlb.lookup(s, *v, LEVELS, 1).is_some());
        }
        // Re-inserting the same VPN reuses its slot instead of evicting another way.
        let evictions = tlb.stats().evictions;
        let index = tlb.insert(s, same_set[1], 1, leaf(0));
        assert_eq!(tlb.stats().evictions, evictions);
        assert_eq!(tlb.entries(), WAYS);
        assert_eq!(
            tlb.lookup(s, same_set[1], LEVELS, 1).map(|hit| hit.0),
            Some(index)
        );
    }

    #[test]
    fn update_pte_converges_the_cached_a_and_d_bits() {
        let mut tlb = Tlb::new();
        let s = satp(8, 0, 0x1000);
        let vpn = 0x4000_0000 >> PGSHIFT;
        let index = tlb.insert(s, vpn, 1, leaf(0));
        tlb.update_pte(index, leaf(0).pte | (1 << 7));
        let (_, hit) = tlb.lookup(s, vpn, LEVELS, 1).expect("hit");
        assert_eq!(hit.pte & (1 << 7), 1 << 7);
    }
}
