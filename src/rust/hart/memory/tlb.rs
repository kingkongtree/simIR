// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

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
//! * Every entry is tagged with its translation regime ([`TlbStage`]: HS/U first stage,
//!   VS-stage first stage, or G-stage) plus the full space tag (`satp` for first stage,
//!   `hgatp` for G-stage), its ASID and its VMID, so switching any of them simply never
//!   matches an old entry.
//! * A write to any page holding a cached PTE bumps the bus translation epoch
//!   ([`Bus::watch_pte_page`] / [`Bus::tlb_epoch`]); an entry is reused only while the epoch
//!   is unchanged. That holds even when software rewrites a page table without executing a
//!   fence, so the cache is architecturally invisible rather than merely fence-correct.
//! * `SFENCE.VMA` drops first-stage entries scoped by its rs1 (address) and rs2 (ASID)
//!   operands; with V=1 it targets the VS-stage entries of the current VMID.
//! * `HFENCE.VVMA` drops VS-stage entries of the current VMID scoped by rs1 (GVA) and rs2
//!   (ASID); `HFENCE.GVMA` drops G-stage entries scoped by rs1 (GPA) and rs2 (VMID).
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

use crate::mmu::{Leaf, PGSHIFT, hgatp_vmid, satp_asid};

/// Cache geometry: 64 sets x 4 ways = 256 live translations. The set count is a power of two
/// so the set index is a mask, and the size is fixed so two runs behave identically.
const SETS: usize = 64;
const WAYS: usize = 4;
const SET_MASK: usize = SETS - 1;
/// Fibonacci hashing constant (the 64-bit golden ratio); deterministic, unlike std's
/// randomly seeded `RandomState`.
const HASH_MUL: u64 = 0x9E37_79B9_7F4A_7C15;

/// Which translation regime produced a cached leaf. A tag is part of every lookup so
/// entries from different regimes can never alias.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum TlbStage {
    /// HS/U-mode first stage (`satp` while V=0).
    #[default]
    Host,
    /// VS-stage first stage (active `satp` while V=1, or `vsatp` in background).
    Guest,
    /// G-stage (`hgatp`) mapping guest physical addresses.
    GStage,
}

/// One cache line: a leaf PTE plus the tags that decide whether it still applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Slot {
    valid: bool,
    stage: TlbStage,
    /// Full translation-space tag: `satp` for Host/Guest, `hgatp` for GStage, compared
    /// exactly.
    space: u64,
    /// ASID of the first-stage space (from `satp`/`vsatp`); zero for GStage.
    asid: u16,
    /// VMID this entry belongs to (from `hgatp` at fill time); zero for Host.
    vmid: u16,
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
#[inline]
fn covers(slot: &Slot, vpn: u64) -> bool {
    slot.vpn >> slot.leaf.shift == vpn >> slot.leaf.shift
}

/// Set index of a leaf-granular VPN. The caller masks off the bits the leaf ignores, so one
/// superpage maps to one set no matter which of its pages is being translated.
#[inline]
fn set_of(masked_vpn: u64) -> usize {
    ((masked_vpn.wrapping_mul(HASH_MUL) >> 52) as usize) & SET_MASK
}

/// Normalize the fence-facing tags of a slot: ASID from `satp` (zero for G-stage) and
/// VMID from the argument (Guest) or from `hgatp` (G-stage; zero for Host).
fn normalize_tags(stage: TlbStage, space: u64, vmid: u16) -> (u16, u16) {
    match stage {
        TlbStage::Host => (satp_asid(space), 0),
        TlbStage::Guest => (satp_asid(space), vmid),
        TlbStage::GStage => (0, hgatp_vmid(space)),
    }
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
    /// Entries dropped by a stage- or scope-limited fence (`SFENCE.VMA`, `HFENCE.*`).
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

    /// Look up the leaf for `vpn` (= `va >> 12`) in the HS/U first stage under `satp`.
    /// Returns the slot index and a copy of the cached leaf; `None` means the caller must
    /// walk and then [`Tlb::insert`].
    ///
    /// `levels` is the satp mode's level count. The leaf may sit at any level and the level
    /// decides how many low VPN bits its tag ignores, so one set per possible leaf level is
    /// probed: 3 for Sv39, 4 for Sv48, 5 for Sv57.
    #[inline]
    pub(crate) fn lookup(
        &mut self,
        satp: u64,
        vpn: u64,
        levels: u64,
        epoch: u64,
    ) -> Option<(usize, Leaf)> {
        self.lookup_stage(TlbStage::Host, satp, 0, vpn, levels, epoch)
    }

    /// Look up a leaf in one translation stage. `space` is the full `satp` (Host/Guest) or
    /// `hgatp` (GStage); `vmid` is the current VMID for a Guest lookup and is ignored for
    /// the other stages (GStage derives its VMID from `hgatp`, Host always uses zero).
    #[inline]
    pub(crate) fn lookup_stage(
        &mut self,
        stage: TlbStage,
        space: u64,
        vmid: u16,
        vpn: u64,
        levels: u64,
        epoch: u64,
    ) -> Option<(usize, Leaf)> {
        self.stats.lookups += 1;
        let (asid, vmid_tag) = normalize_tags(stage, space, vmid);
        for level in 0..levels {
            let shift = (levels - 1 - level) * 9;
            let set = set_of(vpn >> shift);
            let base = set * WAYS;
            for way in 0..WAYS {
                let index = base + way;
                let slot = &self.slots[index];
                if !slot.valid
                    || slot.stage != stage
                    || slot.space != space
                    || slot.asid != asid
                    || slot.vmid != vmid_tag
                    || !covers(slot, vpn)
                {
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

    /// Install a freshly walked HS/U first-stage leaf and return the slot index that holds it.
    pub(crate) fn insert(&mut self, satp: u64, vpn: u64, epoch: u64, leaf: Leaf) -> usize {
        self.insert_stage(TlbStage::Host, satp, 0, vpn, epoch, leaf)
    }

    /// Install a freshly walked leaf in one translation stage and return its slot index.
    pub(crate) fn insert_stage(
        &mut self,
        stage: TlbStage,
        space: u64,
        vmid: u16,
        vpn: u64,
        epoch: u64,
        leaf: Leaf,
    ) -> usize {
        self.stats.walks += 1;
        let (asid, vmid_tag) = normalize_tags(stage, space, vmid);
        let set = set_of(vpn >> leaf.shift);
        let base = set * WAYS;
        let fresh = Slot {
            valid: true,
            stage,
            space,
            asid,
            vmid: vmid_tag,
            vpn,
            epoch,
            leaf,
        };
        for way in 0..WAYS {
            let index = base + way;
            let slot = &self.slots[index];
            if slot.valid
                && slot.stage == stage
                && slot.space == space
                && slot.asid == asid
                && slot.vmid == vmid_tag
                && covers(slot, vpn)
            {
                self.slots[index] = fresh;
                return index;
            }
        }
        for way in 0..WAYS {
            let index = base + way;
            if !self.slots[index].valid {
                self.slots[index] = fresh;
                return index;
            }
        }
        let way = self.victims[set];
        self.victims[set] = (way + 1) % WAYS;
        self.stats.evictions += 1;
        self.slots[base + way] = fresh;
        base + way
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

    /// `SFENCE.VMA rs1, rs2` executed with V=0. `None` is the x0 encoding ("all
    /// addresses" / "all ASIDs"); the unscoped form drops every entry, while a scoped fence
    /// drops only Host (HS/U first-stage) entries.
    pub(crate) fn sfence(&mut self, addr: Option<u64>, asid: Option<u16>) {
        if addr.is_none() && asid.is_none() {
            self.flush();
            return;
        }
        let vpn = addr.map(|va| va >> PGSHIFT);
        self.drop_where(|slot| {
            slot.stage == TlbStage::Host
                && asid.is_none_or(|want| slot.asid == want)
                && vpn.is_none_or(|want| covers(slot, want))
        });
    }

    /// `SFENCE.VMA rs1, rs2` executed with V=1: drops VS-stage entries of the current
    /// `hgatp.VMID` scoped by rs1 (virtual address) and rs2 (ASID). Architecturally the same
    /// scope as `HFENCE.VVMA` for the current VMID.
    pub(crate) fn sfence_guest(&mut self, vmid: u16, addr: Option<u64>, asid: Option<u16>) {
        self.hfence_vvma(vmid, addr, asid);
    }

    /// `HFENCE.VVMA rs1, rs2` for the current `hgatp.VMID`. `None` is x0 ("all virtual
    /// addresses" / "all ASIDs"); the scope is always the current VMID's VS-stage entries.
    pub(crate) fn hfence_vvma(&mut self, vmid: u16, addr: Option<u64>, asid: Option<u16>) {
        let vpn = addr.map(|va| va >> PGSHIFT);
        self.drop_where(|slot| {
            slot.stage == TlbStage::Guest
                && slot.vmid == vmid
                && asid.is_none_or(|want| slot.asid == want)
                && vpn.is_none_or(|want| covers(slot, want))
        });
    }

    /// `HFENCE.GVMA rs1, rs2`: drops G-stage entries. `addr` is a guest physical address
    /// (`None` is x0 = all GPAs), `vmid` a VMID (`None` is x0 = all VMIDs).
    pub(crate) fn hfence_gvma(&mut self, addr: Option<u64>, vmid: Option<u16>) {
        let vpn = addr.map(|gpa| gpa >> PGSHIFT);
        self.drop_where(|slot| {
            slot.stage == TlbStage::GStage
                && vmid.is_none_or(|want| slot.vmid == want)
                && vpn.is_none_or(|want| covers(slot, want))
        });
    }

    /// Invalidate every valid slot satisfying `pred` and count the drops as fence drops.
    fn drop_where(&mut self, pred: impl Fn(&Slot) -> bool) {
        let mut dropped = 0u64;
        for slot in self.slots.iter_mut() {
            if slot.valid && pred(slot) {
                slot.valid = false;
                dropped += 1;
            }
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
            pte_gpa: 0x8000_3000,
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

    fn hgatp(mode: u64, vmid: u64, ppn: u64) -> u64 {
        (mode << 60) | (vmid << 44) | ppn
    }

    #[test]
    fn stage_vmid_and_space_tags_isolate_regimes() {
        let mut tlb = Tlb::new();
        let s = satp(8, 3, 0x1000);
        let h = hgatp(8, 5, 0x2000);
        let vpn = 0x40_0000 >> PGSHIFT;
        let host_index = tlb.insert_stage(TlbStage::Host, s, 0, vpn, 1, leaf(0));
        let guest_index = tlb.insert_stage(TlbStage::Guest, s, 5, vpn, 1, leaf(0));
        let g_index = tlb.insert_stage(TlbStage::GStage, h, 0, vpn, 1, leaf(0));
        assert_eq!(tlb.entries(), 3);
        assert_eq!(
            tlb.lookup_stage(TlbStage::Host, s, 0, vpn, LEVELS, 1)
                .map(|hit| hit.0),
            Some(host_index)
        );
        assert_eq!(
            tlb.lookup_stage(TlbStage::Guest, s, 5, vpn, LEVELS, 1)
                .map(|hit| hit.0),
            Some(guest_index)
        );
        assert_eq!(
            tlb.lookup_stage(TlbStage::GStage, h, 0, vpn, LEVELS, 1)
                .map(|hit| hit.0),
            Some(g_index)
        );
        // The same satp/vpn under another VMID never matches a VS-stage entry.
        assert_eq!(
            tlb.lookup_stage(TlbStage::Guest, s, 6, vpn, LEVELS, 1),
            None
        );
        // A different hgatp root or VMID never matches a G-stage entry.
        assert_eq!(
            tlb.lookup_stage(TlbStage::GStage, hgatp(8, 5, 0x3000), 0, vpn, LEVELS, 1),
            None
        );
        assert_eq!(
            tlb.lookup_stage(TlbStage::GStage, hgatp(8, 6, 0x2000), 0, vpn, LEVELS, 1),
            None
        );
        // No tag aliases across stages.
        assert_eq!(tlb.lookup_stage(TlbStage::Host, h, 0, vpn, LEVELS, 1), None);
        assert_eq!(
            tlb.lookup_stage(TlbStage::Guest, s, 0, vpn, LEVELS, 1),
            None
        );
        assert_eq!(tlb.entries(), 3);
    }

    #[test]
    fn hfence_vvma_scopes_by_current_vmid_address_and_asid() {
        let mut tlb = Tlb::new();
        let s1 = satp(8, 1, 0x1000);
        let s2 = satp(8, 2, 0x1000);
        let va1 = 0x1000_0000u64;
        let va2 = 0x2000_0000u64;
        tlb.insert_stage(TlbStage::Guest, s1, 1, va1 >> PGSHIFT, 1, leaf(0));
        tlb.insert_stage(TlbStage::Guest, s2, 1, va1 >> PGSHIFT, 1, leaf(0));
        tlb.insert_stage(TlbStage::Guest, s1, 1, va2 >> PGSHIFT, 1, leaf(0));
        tlb.insert_stage(TlbStage::Guest, s1, 2, va1 >> PGSHIFT, 1, leaf(0));

        // Current VMID 1, address va1: both ASIDs of VMID 1 go; VMID 2 and va2 stay.
        tlb.hfence_vvma(1, Some(va1), None);
        assert_eq!(tlb.stats().fence_drops, 2);
        assert_eq!(tlb.entries(), 2);
        assert!(
            tlb.lookup_stage(TlbStage::Guest, s1, 2, va1 >> PGSHIFT, LEVELS, 1)
                .is_some()
        );
        assert!(
            tlb.lookup_stage(TlbStage::Guest, s1, 1, va2 >> PGSHIFT, LEVELS, 1)
                .is_some()
        );

        // Current VMID 1, ASID 1: drops the va2 entry; the VMID 2 entry survives.
        tlb.hfence_vvma(1, None, Some(1));
        assert_eq!(tlb.stats().fence_drops, 3);
        assert_eq!(tlb.entries(), 1);
        assert!(
            tlb.lookup_stage(TlbStage::Guest, s1, 2, va1 >> PGSHIFT, LEVELS, 1)
                .is_some()
        );

        // Current VMID 2, all addresses/ASIDs: only its own entries go.
        tlb.hfence_vvma(2, None, None);
        assert!(tlb.is_empty());
    }

    #[test]
    fn hfence_gvma_scopes_by_vmid_and_guest_physical_address() {
        let mut tlb = Tlb::new();
        let h1 = hgatp(8, 1, 0x5000);
        let h2 = hgatp(8, 2, 0x5000);
        let gpa1 = 0x4000_0000u64;
        let gpa2 = 0x6000_0000u64;
        let super_gpa = 0x0010_0000u64; // 2 MiB superpage covering 0x10_0000..0x1f_ffff
        tlb.insert_stage(TlbStage::GStage, h1, 0, gpa1 >> PGSHIFT, 1, leaf(0));
        tlb.insert_stage(TlbStage::GStage, h2, 0, gpa1 >> PGSHIFT, 1, leaf(0));
        tlb.insert_stage(TlbStage::GStage, h1, 0, gpa2 >> PGSHIFT, 1, leaf(0));
        tlb.insert_stage(TlbStage::GStage, h1, 0, super_gpa >> PGSHIFT, 1, leaf(9));

        // VMID 1, GPA gpa1: only the VMID 1 4 KiB entry goes.
        tlb.hfence_gvma(Some(gpa1), Some(1));
        assert_eq!(tlb.stats().fence_drops, 1);
        assert_eq!(tlb.entries(), 3);

        // A GPA inside the 2 MiB superpage drops the covering entry (VMID 1).
        tlb.hfence_gvma(Some(super_gpa + 0x1000), Some(1));
        assert_eq!(tlb.stats().fence_drops, 2);
        assert_eq!(tlb.entries(), 2);

        // Address only: drops gpa2 for all VMIDs. VMID only then empties the cache.
        tlb.hfence_gvma(Some(gpa2), None);
        assert_eq!(tlb.stats().fence_drops, 3);
        assert_eq!(tlb.entries(), 1);
        tlb.hfence_gvma(None, Some(2));
        assert!(tlb.is_empty());

        // x0, x0 drops every G-stage entry.
        tlb.insert_stage(TlbStage::GStage, h1, 0, gpa1 >> PGSHIFT, 1, leaf(0));
        tlb.insert_stage(TlbStage::GStage, h2, 0, gpa2 >> PGSHIFT, 1, leaf(0));
        tlb.hfence_gvma(None, None);
        assert!(tlb.is_empty());
    }

    #[test]
    fn sfence_and_stage_fences_do_not_cross_regimes() {
        let mut tlb = Tlb::new();
        let s = satp(8, 3, 0x1000);
        let h = hgatp(8, 1, 0x2000);
        let va = 0x1000_0000u64;
        let vpn = va >> PGSHIFT;
        tlb.insert_stage(TlbStage::Host, s, 0, vpn, 1, leaf(0));
        tlb.insert_stage(TlbStage::Guest, s, 1, vpn, 1, leaf(0));
        tlb.insert_stage(TlbStage::GStage, h, 0, vpn, 1, leaf(0));

        // A scoped SFENCE.VMA only drops Host entries.
        tlb.sfence(Some(va), None);
        assert_eq!(tlb.stats().fence_drops, 1);
        assert!(
            tlb.lookup_stage(TlbStage::Host, s, 0, vpn, LEVELS, 1)
                .is_none()
        );
        assert!(
            tlb.lookup_stage(TlbStage::Guest, s, 1, vpn, LEVELS, 1)
                .is_some()
        );
        assert!(
            tlb.lookup_stage(TlbStage::GStage, h, 0, vpn, LEVELS, 1)
                .is_some()
        );

        // A VS-stage fence for another VMID or ASID keeps the entry.
        tlb.hfence_vvma(2, None, None);
        tlb.hfence_vvma(1, None, Some(4));
        assert!(
            tlb.lookup_stage(TlbStage::Guest, s, 1, vpn, LEVELS, 1)
                .is_some()
        );
        // The matching VMID + ASID drops it; the G-stage entry stays.
        tlb.sfence_guest(1, Some(va), Some(3));
        assert!(
            tlb.lookup_stage(TlbStage::Guest, s, 1, vpn, LEVELS, 1)
                .is_none()
        );
        assert!(
            tlb.lookup_stage(TlbStage::GStage, h, 0, vpn, LEVELS, 1)
                .is_some()
        );

        // HFENCE.GVMA x0, x0 drops all G-stage entries but keeps the other stages.
        tlb.insert_stage(TlbStage::Guest, s, 1, vpn, 1, leaf(0));
        tlb.hfence_gvma(None, None);
        assert!(
            tlb.lookup_stage(TlbStage::GStage, h, 0, vpn, LEVELS, 1)
                .is_none()
        );
        assert!(
            tlb.lookup_stage(TlbStage::Guest, s, 1, vpn, LEVELS, 1)
                .is_some()
        );
    }
}
