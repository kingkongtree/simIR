// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! SiFive PLIC at QEMU `virt` `0x0c00_0000`, 95 sources, 1..=8 harts, two contexts each.
//!
//! Layout matches QEMU `hw/intc/sifive_plic.c` and the oracle DTB
//! (`interrupt-controller@c000000`, `riscv,ndev = 95`, `interrupts-extended` has one M/S pair
//! per hart):
//!
//! | Region | Offset | Notes |
//! |---|---|---|
//! | source priority | `0x000000` | one 32-bit word per source; source 0 reserved (reads 0, writes ignored) |
//! | pending | `0x001000` | 3 read-only 32-bit words for sources 0..=95 (writes ignored) |
//! | enable | `0x002000 + ctx * 0x80` | 3 32-bit words per context |
//! | threshold | `0x200000 + ctx * 0x1000` | 32-bit priority threshold |
//! | claim / complete | `0x200004 + ctx * 0x1000` | read claims, write completes |
//!
//! Hart `h` owns contexts `2*h` (M-mode, `meip(h)`) and `2*h + 1` (S-mode, `seip(h)`), the
//! same ordering as QEMU's DTB (`interrupts-extended` lists each hart's M then S line).
//! OpenSBI configures both contexts; Linux (`irq-sifive-plic`) skips M-mode contexts and
//! handles each hart's S-mode context (hwirq 9 in `interrupts-extended`).
//!
//! # Gateway semantics
//!
//! Sources are level-triggered. [`Plic::set_level`] records the input level per source; a
//! source is *pending* while its level is high and it is not currently claimed
//! (`pending = level & !claimed`). Claiming returns the highest-priority pending source that
//! is enabled for the context and whose priority is strictly greater than the context
//! threshold (lowest source ID wins ties, as in QEMU), marks it claimed and records the
//! claiming context as its owner. Only the owning context can complete the source; other
//! contexts' completes are ignored. Completing clears the claimed bit; if the input level
//! is still high the source becomes pending again (re-pends), so a device that has not yet
//! deasserted its level is not lost. This is deliberately a little stronger than QEMU's
//! edge-set pending bit, which requires the level to toggle before re-pending.
//!
//! # Priorities and widths
//!
//! Every register is 4 bytes; wider or narrower accesses are rejected with
//! [`FabricError::BadAccess`] (QEMU: `min_access_size = max_access_size = 4`). Priority and
//! threshold values are stored as full unsigned 32-bit values (max priority `0xffff_ffff`,
//! claimable when `priority > threshold`). QEMU's `virt` machine programs 3 priority bits
//! (0..=7); OpenSBI writes 0 and Linux writes 1 with thresholds 7 and 0, so the 32-bit model
//! is a strict superset for the boot path and never depends on WARL masking. Unimplemented
//! register offsets inside the aperture read as zero and ignore writes, matching QEMU's
//! guest-error fallback (for example Zephyr writes enable word 3 because its devicetree
//! advertises 1024 sources); only accesses outside the aperture are unmapped.
//!
//! [`Plic::meip`] and [`Plic::seip`] are cached combinational outputs per hart (recomputed
//! on every state change), so the machine can sample them cheaply on every step.

use fabric::{Device, FabricError, MAX_HARTS, Window};

use crate::codec::{DeviceStateError, StateDecoder, put_u8, put_u32};
use crate::virt;

/// Number of interrupt source IDs exposed to software (`riscv,ndev`): sources 1..=95.
pub const NUM_SOURCES: u32 = virt::PLIC_NDEV;
/// Contexts per hart: M-mode first, then S-mode.
pub const CONTEXTS_PER_HART: usize = 2;
/// Maximum contexts across [`MAX_HARTS`] harts.
pub const MAX_CONTEXTS: usize = MAX_HARTS * CONTEXTS_PER_HART;
/// M-mode context role within a hart (`hart * CONTEXTS_PER_HART + CONTEXT_M`).
pub const CONTEXT_M: usize = 0;
/// S-mode context role within a hart (`hart * CONTEXTS_PER_HART + CONTEXT_S`).
pub const CONTEXT_S: usize = 1;

/// Source priority region base.
pub const PRIORITY_BASE: u64 = 0x0000;
/// Pending bits region base.
pub const PENDING_BASE: u64 = 0x1000;
/// Per-context enable region base.
pub const ENABLE_BASE: u64 = 0x2000;
/// Stride between context enable regions.
pub const ENABLE_STRIDE: u64 = 0x80;
/// Per-context threshold/claim region base.
pub const CONTEXT_BASE: u64 = 0x20_0000;
/// Stride between context regions.
pub const CONTEXT_STRIDE: u64 = 0x1000;
/// Threshold offset within a context region.
pub const THRESHOLD_OFFSET: u64 = 0x0;
/// Claim-read / complete-write offset within a context region.
pub const CLAIM_OFFSET: u64 = 0x4;
/// Complete-write offset within a context region (the claim register is shared).
pub const COMPLETE_OFFSET: u64 = CLAIM_OFFSET;

/// Bit slots for sources 0..=95 (source 0 is reserved).
const SOURCE_SLOTS: usize = NUM_SOURCES as usize + 1;
/// 32-bit words needed to hold sources 0..=95.
const NUM_WORDS: usize = SOURCE_SLOTS.div_ceil(32);
/// End of the source priority region (exclusive).
const PRIORITY_END: u64 = PRIORITY_BASE + SOURCE_SLOTS as u64 * 4;
/// End of the pending region (exclusive).
const PENDING_END: u64 = PENDING_BASE + NUM_WORDS as u64 * 4;
/// Sentinel owner for an unclaimed source.
const NO_OWNER: u8 = u8::MAX;

/// Bit mask of source IDs `1..=ndev` that can legally appear in pending/claimed words.
fn valid_source_mask(ndev: u32, word: usize) -> u32 {
    let mut mask = 0u32;
    for bit in 0..32u32 {
        let source = (word as u32) * 32 + bit;
        if (1..=ndev).contains(&source) {
            mask |= 1 << bit;
        }
    }
    mask
}

/// Multi-hart, two-context-per-hart SiFive PLIC with 95 level-triggered sources.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plic {
    window: Window,
    harts: usize,
    contexts: usize,
    ndev: u32,
    /// Priority per source; slot 0 is reserved and always reads 0.
    priority: [u32; SOURCE_SLOTS],
    /// Enable bits per context.
    enable: [[u32; NUM_WORDS]; MAX_CONTEXTS],
    /// Priority threshold per context.
    threshold: [u32; MAX_CONTEXTS],
    /// Input level per source (bit per source; source 0 is never set).
    level: [u32; NUM_WORDS],
    /// Global claimed bitset (a source is claimed by at most one context at a time).
    claimed: [u32; NUM_WORDS],
    /// Owning context per source, or [`NO_OWNER`] when unclaimed.
    owners: [u8; SOURCE_SLOTS],
    /// Cached external interrupt outputs per context.
    irq: [bool; MAX_CONTEXTS],
}

impl Plic {
    /// Build a one-hart PLIC with 95 sources (1..=95) and two contexts (M=0, S=1) in
    /// `[base, base+size)`.
    ///
    /// The standard QEMU-virt device is `Plic::new(0x0c00_0000, 0x60_0000)`, or
    /// [`Plic::virt`]. Use [`Plic::with_harts`] or [`Plic::virt_with_harts`] for a
    /// multi-hart board.
    pub const fn new(base: u64, size: u64) -> Self {
        Self::with_harts(base, size, 1)
    }

    /// Build a PLIC for `harts` harts (1..=[`MAX_HARTS`]): `2 * harts` contexts.
    pub const fn with_harts(base: u64, size: u64, harts: usize) -> Self {
        Self::with_geometry(base, size, harts, NUM_SOURCES)
    }

    /// Build a PLIC with the geometry advertised by its devicetree node.
    pub const fn with_geometry(base: u64, size: u64, harts: usize, ndev: u32) -> Self {
        assert!(
            harts >= 1 && harts <= MAX_HARTS,
            "PLIC harts must be 1..=MAX_HARTS"
        );
        assert!(ndev >= 1 && ndev <= NUM_SOURCES, "invalid PLIC ndev");
        Self {
            window: Window::new(base, size),
            harts,
            contexts: harts * CONTEXTS_PER_HART,
            ndev,
            priority: [0; SOURCE_SLOTS],
            enable: [[0; NUM_WORDS]; MAX_CONTEXTS],
            threshold: [0; MAX_CONTEXTS],
            level: [0; NUM_WORDS],
            claimed: [0; NUM_WORDS],
            owners: [NO_OWNER; SOURCE_SLOTS],
            irq: [false; MAX_CONTEXTS],
        }
    }

    /// QEMU `virt` PLIC for one hart: base `0x0c00_0000`, size `0x60_0000`, 95 sources.
    pub const fn virt() -> Self {
        Self::new(virt::PLIC_BASE, virt::PLIC_SIZE)
    }

    /// QEMU `virt` PLIC for `harts` harts (1..=[`MAX_HARTS`]).
    pub const fn virt_with_harts(harts: usize) -> Self {
        Self::with_harts(virt::PLIC_BASE, virt::PLIC_SIZE, harts)
    }

    /// Absolute base address of the device window.
    pub const fn base(&self) -> u64 {
        self.window.base()
    }

    /// Size in bytes of the device window.
    pub const fn size(&self) -> u64 {
        self.window.size()
    }

    /// Number of harts this PLIC exposes (1..=[`MAX_HARTS`]).
    pub const fn harts(&self) -> usize {
        self.harts
    }

    /// Number of contexts (`harts * 2`).
    pub const fn contexts(&self) -> usize {
        self.contexts
    }

    /// Highest implemented source ID, from `riscv,ndev`.
    pub const fn ndev(&self) -> u32 {
        self.ndev
    }

    /// True when `addr` lies inside the device window.
    pub fn contains(&self, addr: u64) -> bool {
        self.window.contains(addr)
    }

    /// Offset of `addr` relative to the base, if it lies inside the device window.
    pub fn offset_of(&self, addr: u64) -> Option<u64> {
        self.window.offset_of(addr)
    }

    const fn enable_end(&self) -> u64 {
        ENABLE_BASE + self.contexts as u64 * ENABLE_STRIDE
    }

    const fn context_end(&self) -> u64 {
        CONTEXT_BASE + self.contexts as u64 * CONTEXT_STRIDE
    }

    /// M-mode external interrupt output for `hart` (`mip.MEIP`), i.e. context
    /// `2 * hart` has a claimable interrupt; false for an invalid hart.
    #[inline]
    pub fn meip(&self, hart: usize) -> bool {
        self.irq_output(hart, CONTEXT_M)
    }

    /// S-mode external interrupt output for `hart` (`mip.SEIP`), i.e. context
    /// `2 * hart + 1` has a claimable interrupt; false for an invalid hart.
    #[inline]
    pub fn seip(&self, hart: usize) -> bool {
        self.irq_output(hart, CONTEXT_S)
    }

    #[inline]
    fn irq_output(&self, hart: usize, role: usize) -> bool {
        if hart >= self.harts {
            return false;
        }
        self.irq[hart * CONTEXTS_PER_HART + role]
    }

    /// Drive the level-triggered gateway input for `source` (1..=95).
    ///
    /// Source 0 (reserved) and IDs above [`NUM_SOURCES`] are ignored. Any pending/IRQ change
    /// is reflected immediately; re-pending while a source is claimed is handled on
    /// [`Plic::complete`].
    pub fn set_level(&mut self, source: u32, level: bool) {
        if !(1..=self.ndev).contains(&source) {
            return;
        }
        let word = Self::word_of(source);
        let bit = Self::bit_of(source);
        if (self.level[word] & bit != 0) == level {
            return; // unchanged input level: pending/claimed/IRQ state is unchanged
        }
        if level {
            self.level[word] |= bit;
        } else {
            self.level[word] &= !bit;
        }
        self.refresh_irq();
    }

    /// Driven gateway input level for `source` (1..=ndev), or `None` for reserved/absent
    /// sources. Used by checkpoint restore to cross-check the PLIC against routed devices.
    pub fn input_level(&self, source: u32) -> Option<bool> {
        if !(1..=self.ndev).contains(&source) {
            return None;
        }
        Some(self.level[Self::word_of(source)] & Self::bit_of(source) != 0)
    }

    /// Claim the highest-priority claimable interrupt for context `ctx`
    /// (`hart * 2 + role`, role 0 = M, 1 = S).
    ///
    /// Returns the claimed source ID, or 0 when nothing is claimable (also for an invalid
    /// context). A claimed source is owned by `ctx`, is no longer pending, and can only be
    /// released by that context with [`Plic::complete`]. Reading the MMIO claim register
    /// performs this operation.
    pub fn claim(&mut self, ctx: usize) -> u32 {
        if ctx >= self.contexts {
            return 0;
        }
        let source = self.claimable(ctx);
        if source != 0 {
            self.claimed[Self::word_of(source)] |= Self::bit_of(source);
            self.owners[source as usize] = ctx as u8;
            self.refresh_irq();
        }
        source
    }

    /// Complete `source` for context `ctx`, clearing its claimed bit if `ctx` owns it.
    ///
    /// If the source's input level is still high, it becomes pending again (the gateway
    /// re-forwards it). Source 0, IDs above [`NUM_SOURCES`], invalid contexts, and contexts
    /// that do not own `source` are ignored. Writing the MMIO claim/complete register
    /// performs this operation.
    pub fn complete(&mut self, ctx: usize, source: u32) {
        if ctx >= self.contexts || !(1..=self.ndev).contains(&source) {
            return;
        }
        if self.owners[source as usize] as usize != ctx {
            return;
        }
        self.owners[source as usize] = NO_OWNER;
        self.claimed[Self::word_of(source)] &= !Self::bit_of(source);
        self.refresh_irq();
    }

    /// Restore the QEMU reset state: all priorities, enables, thresholds, levels, claims and
    /// IRQ outputs clear. The window and hart count are unchanged.
    pub fn reset(&mut self) {
        self.priority = [0; SOURCE_SLOTS];
        self.enable = [[0; NUM_WORDS]; MAX_CONTEXTS];
        self.threshold = [0; MAX_CONTEXTS];
        self.level = [0; NUM_WORDS];
        self.claimed = [0; NUM_WORDS];
        self.owners = [NO_OWNER; SOURCE_SLOTS];
        self.irq = [false; MAX_CONTEXTS];
    }

    /// Canonical checkpoint state (ADR 0011). The cached `irq` outputs are derived and not
    /// serialized; they are recomputed from the restored registers and gateway state.
    pub fn encode_state(&self, out: &mut Vec<u8>) -> Result<(), DeviceStateError> {
        put_u8(out, self.harts as u8);
        put_u32(out, self.ndev);
        for value in self.priority {
            put_u32(out, value);
        }
        for ctx in 0..self.contexts {
            for word in self.enable[ctx] {
                put_u32(out, word);
            }
            put_u32(out, self.threshold[ctx]);
        }
        for word in self.level {
            put_u32(out, word);
        }
        for word in self.claimed {
            put_u32(out, word);
        }
        for &owner in &self.owners {
            put_u8(out, owner);
        }
        Ok(())
    }

    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceStateError> {
        let mut decoder = StateDecoder::new(bytes);
        let harts = usize::from(decoder.u8()?);
        let ndev = decoder.u32()?;
        if harts != self.harts {
            return Err(DeviceStateError::ShapeMismatch("plic harts"));
        }
        if ndev != self.ndev {
            return Err(DeviceStateError::ShapeMismatch("plic ndev"));
        }
        let mut priority = [0u32; SOURCE_SLOTS];
        for slot in &mut priority {
            *slot = decoder.u32()?;
        }
        if priority[0] != 0 {
            return Err(DeviceStateError::Invalid("plic priority[0]"));
        }
        let mut enable = [[0u32; NUM_WORDS]; MAX_CONTEXTS];
        let mut threshold = [0u32; MAX_CONTEXTS];
        for ctx in 0..self.contexts {
            for word in &mut enable[ctx] {
                *word = decoder.u32()?;
            }
            threshold[ctx] = decoder.u32()?;
        }
        let mut level = [0u32; NUM_WORDS];
        for word in &mut level {
            *word = decoder.u32()?;
        }
        let mut claimed = [0u32; NUM_WORDS];
        for word in &mut claimed {
            *word = decoder.u32()?;
        }
        let mut owners = [NO_OWNER; SOURCE_SLOTS];
        for owner in &mut owners {
            *owner = decoder.u8()?;
        }
        decoder.finish()?;
        for word in 0..NUM_WORDS {
            let allowed = valid_source_mask(ndev, word);
            if level[word] & !allowed != 0 {
                return Err(DeviceStateError::Invalid("plic level"));
            }
            if claimed[word] & !allowed != 0 {
                return Err(DeviceStateError::Invalid("plic claimed"));
            }
        }
        for source in 0..SOURCE_SLOTS {
            let is_claimed =
                claimed[Self::word_of(source as u32)] & Self::bit_of(source as u32) != 0;
            let owner = owners[source];
            if is_claimed {
                if usize::from(owner) >= self.contexts {
                    return Err(DeviceStateError::Invalid("plic owners"));
                }
            } else if owner != NO_OWNER {
                return Err(DeviceStateError::Invalid("plic owners"));
            }
        }
        self.priority = priority;
        self.enable = enable;
        self.threshold = threshold;
        self.level = level;
        self.claimed = claimed;
        self.owners = owners;
        self.irq = [false; MAX_CONTEXTS];
        self.refresh_irq();
        Ok(())
    }

    const fn word_of(source: u32) -> usize {
        (source / 32) as usize
    }

    const fn bit_of(source: u32) -> u32 {
        1 << (source % 32)
    }

    fn pending_word(&self, word: usize) -> u32 {
        // level is only ever driven for sources 1..=NUM_SOURCES, and source 0's bit is never
        // set, so level & !claimed already contains only valid pending sources.
        self.level[word] & !self.claimed[word]
    }

    fn is_pending(&self, source: u32) -> bool {
        self.pending_word(Self::word_of(source)) & Self::bit_of(source) != 0
    }

    fn is_enabled(&self, ctx: usize, source: u32) -> bool {
        self.enable[ctx][Self::word_of(source)] & Self::bit_of(source) != 0
    }

    /// Highest-priority pending + enabled source for `ctx` with `priority > threshold`;
    /// lowest source ID wins ties. Returns 0 when none is claimable.
    fn claimable(&self, ctx: usize) -> u32 {
        let mut best = 0;
        let mut best_priority = self.threshold[ctx];
        for source in 1..=self.ndev {
            if !self.is_pending(source) || !self.is_enabled(ctx, source) {
                continue;
            }
            let priority = self.priority[source as usize];
            if priority > best_priority {
                best = source;
                best_priority = priority;
            }
        }
        best
    }

    fn refresh_irq(&mut self) {
        self.irq = [false; MAX_CONTEXTS];
        for ctx in 0..self.contexts {
            self.irq[ctx] = self.claimable(ctx) != 0;
        }
    }

    /// Side-effect-free peek with the same register map and errors as [`Plic::read`],
    /// except that the claim register reports the source that *would* be claimed via the
    /// pure [`Plic::claimable`] scan without claiming it or refreshing interrupt lines.
    /// A debugger probe therefore never steals an interrupt from the guest.
    pub fn peek(&self, offset: u64, width: u32) -> Result<u64, FabricError> {
        self.window.check(offset, width)?;
        if width != 4 || !offset.is_multiple_of(4) {
            return Err(self.window.bad(offset, width, false));
        }
        if (PRIORITY_BASE..PRIORITY_END).contains(&offset) {
            let source = (offset / 4) as usize;
            return Ok(u64::from(self.priority[source]));
        }
        if (PENDING_BASE..PENDING_END).contains(&offset) {
            let word = ((offset - PENDING_BASE) / 4) as usize;
            return Ok(u64::from(self.pending_word(word)));
        }
        if (ENABLE_BASE..self.enable_end()).contains(&offset) {
            let ctx = ((offset - ENABLE_BASE) / ENABLE_STRIDE) as usize;
            let in_ctx = (offset - ENABLE_BASE) % ENABLE_STRIDE;
            if in_ctx < NUM_WORDS as u64 * 4 {
                let word = (in_ctx / 4) as usize;
                return Ok(u64::from(self.enable[ctx][word]));
            }
            return Ok(0);
        }
        if (CONTEXT_BASE..self.context_end()).contains(&offset) {
            let ctx = ((offset - CONTEXT_BASE) / CONTEXT_STRIDE) as usize;
            let in_ctx = (offset - CONTEXT_BASE) % CONTEXT_STRIDE;
            return match in_ctx {
                THRESHOLD_OFFSET => Ok(u64::from(self.threshold[ctx])),
                CLAIM_OFFSET => Ok(u64::from(self.claimable(ctx))),
                _ => Ok(0),
            };
        }
        // QEMU logs and returns 0 for unimplemented registers inside the PLIC aperture.
        Ok(0)
    }

    /// Read a 4-byte PLIC register at `offset` relative to the base.
    ///
    /// Reads of the claim register have the side effect of claiming (see [`Plic::claim`]).
    /// Pending reads return the current pending bits; source 0 priority reads 0.
    /// Unimplemented registers inside the aperture read 0, as in QEMU.
    pub fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        self.window.check(offset, width)?;
        if width != 4 || !offset.is_multiple_of(4) {
            return Err(self.window.bad(offset, width, false));
        }
        if (PRIORITY_BASE..PRIORITY_END).contains(&offset) {
            let source = (offset / 4) as usize;
            return Ok(u64::from(self.priority[source]));
        }
        if (PENDING_BASE..PENDING_END).contains(&offset) {
            let word = ((offset - PENDING_BASE) / 4) as usize;
            return Ok(u64::from(self.pending_word(word)));
        }
        if (ENABLE_BASE..self.enable_end()).contains(&offset) {
            let ctx = ((offset - ENABLE_BASE) / ENABLE_STRIDE) as usize;
            let in_ctx = (offset - ENABLE_BASE) % ENABLE_STRIDE;
            if in_ctx < NUM_WORDS as u64 * 4 {
                let word = (in_ctx / 4) as usize;
                return Ok(u64::from(self.enable[ctx][word]));
            }
            return Ok(0);
        }
        if (CONTEXT_BASE..self.context_end()).contains(&offset) {
            let ctx = ((offset - CONTEXT_BASE) / CONTEXT_STRIDE) as usize;
            let in_ctx = (offset - CONTEXT_BASE) % CONTEXT_STRIDE;
            return match in_ctx {
                THRESHOLD_OFFSET => Ok(u64::from(self.threshold[ctx])),
                CLAIM_OFFSET => Ok(u64::from(self.claim(ctx))),
                _ => Ok(0),
            };
        }
        // QEMU logs and returns 0 for unimplemented registers inside the PLIC aperture.
        Ok(0)
    }

    /// Write a 4-byte PLIC register at `offset` relative to the base.
    ///
    /// Writing the claim/complete register completes the written source for that context
    /// (see [`Plic::complete`]). Pending is a read-only status region: writes are ignored,
    /// as in QEMU. Source 0 priority writes and unimplemented registers inside the
    /// aperture are ignored, as in QEMU (guest-error log only).
    pub fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        self.window.check(offset, width)?;
        if width != 4 || !offset.is_multiple_of(4) {
            return Err(self.window.bad(offset, width, true));
        }
        if (PRIORITY_BASE..PRIORITY_END).contains(&offset) {
            let source = (offset / 4) as usize;
            if source != 0 {
                let value = value as u32;
                if self.priority[source] != value {
                    self.priority[source] = value;
                    self.refresh_irq();
                }
            }
            return Ok(());
        }
        if (PENDING_BASE..PENDING_END).contains(&offset) {
            // Pending is hardware status; QEMU logs and ignores writes.
            return Ok(());
        }
        if (ENABLE_BASE..self.enable_end()).contains(&offset) {
            let ctx = ((offset - ENABLE_BASE) / ENABLE_STRIDE) as usize;
            let in_ctx = (offset - ENABLE_BASE) % ENABLE_STRIDE;
            // Words beyond the modeled source set are ignored, as in QEMU.
            if in_ctx < NUM_WORDS as u64 * 4 {
                let word = (in_ctx / 4) as usize;
                self.enable[ctx][word] = value as u32;
                self.refresh_irq();
            }
            return Ok(());
        }
        if (CONTEXT_BASE..self.context_end()).contains(&offset) {
            let ctx = ((offset - CONTEXT_BASE) / CONTEXT_STRIDE) as usize;
            let in_ctx = (offset - CONTEXT_BASE) % CONTEXT_STRIDE;
            return match in_ctx {
                THRESHOLD_OFFSET => {
                    self.threshold[ctx] = value as u32;
                    self.refresh_irq();
                    Ok(())
                }
                COMPLETE_OFFSET => {
                    self.complete(ctx, value as u32);
                    Ok(())
                }
                _ => Ok(()),
            };
        }
        // QEMU logs and ignores writes to unimplemented registers inside the aperture.
        Ok(())
    }
}

impl Device for Plic {
    fn base(&self) -> u64 {
        self.window.base()
    }

    fn size(&self) -> u64 {
        self.window.size()
    }

    fn read(&mut self, offset: u64, width: u32) -> Result<u64, FabricError> {
        Plic::read(self, offset, width)
    }

    fn write(&mut self, offset: u64, width: u32, value: u64) -> Result<(), FabricError> {
        Plic::write(self, offset, width, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::virt;

    const BASE: u64 = virt::PLIC_BASE;

    fn dev() -> Plic {
        Plic::virt()
    }

    fn prio(source: u32) -> u64 {
        PRIORITY_BASE + u64::from(source) * 4
    }

    fn pending(word: u64) -> u64 {
        PENDING_BASE + word * 4
    }

    fn enable(ctx: usize, word: u64) -> u64 {
        ENABLE_BASE + ctx as u64 * ENABLE_STRIDE + word * 4
    }

    fn threshold(ctx: usize) -> u64 {
        CONTEXT_BASE + ctx as u64 * CONTEXT_STRIDE + THRESHOLD_OFFSET
    }

    fn claim_reg(ctx: usize) -> u64 {
        CONTEXT_BASE + ctx as u64 * CONTEXT_STRIDE + CLAIM_OFFSET
    }

    fn set_prio(d: &mut Plic, source: u32, value: u32) {
        d.write(prio(source), 4, u64::from(value)).unwrap();
    }

    fn set_threshold(d: &mut Plic, ctx: usize, value: u32) {
        d.write(threshold(ctx), 4, u64::from(value)).unwrap();
    }

    fn set_enable(d: &mut Plic, ctx: usize, source: u32, enabled: bool) {
        let off = enable(ctx, u64::from(source / 32));
        let bit = 1u64 << (source % 32);
        let mut word = d.read(off, 4).unwrap();
        if enabled {
            word |= bit;
        } else {
            word &= !bit;
        }
        d.write(off, 4, word).unwrap();
    }

    fn setup(d: &mut Plic, ctx: usize, source: u32, priority: u32) {
        set_prio(d, source, priority);
        set_enable(d, ctx, source, true);
    }

    fn bad(offset: u64, width: u32, write: bool) -> FabricError {
        FabricError::BadAccess {
            addr: BASE + offset,
            width,
            write,
        }
    }

    fn unmapped(offset: u64) -> FabricError {
        FabricError::Unmapped {
            addr: BASE + offset,
        }
    }

    #[test]
    fn geometry_matches_virt() {
        assert_eq!(NUM_SOURCES, 95);
        assert_eq!(virt::PLIC_NDEV, 95);
        assert_eq!(CONTEXTS_PER_HART, 2);
        let d = dev();
        assert_eq!(d.harts(), 1);
        assert_eq!(d.contexts(), 2);
        assert_eq!(MAX_CONTEXTS, 16);
        assert_eq!(NUM_WORDS, 3);
        assert_eq!(CONTEXT_M, 0);
        assert_eq!(CONTEXT_S, 1);
        assert_eq!(PRIORITY_END, 0x180);
        assert_eq!(PENDING_END, 0x100c);
        assert_eq!(d.enable_end(), 0x2100);
        assert_eq!(d.context_end(), 0x202000);
        // Source 95 lands in word 2 bit 31; source 95 priority is the last word of the region.
        assert_eq!(prio(95), 0x17c);
        assert_eq!(enable(CONTEXT_S, 2), 0x2088);
        assert_eq!(threshold(CONTEXT_S), 0x201000);
        assert_eq!(claim_reg(CONTEXT_S), 0x201004);
    }

    #[test]
    fn reset_state_is_quiet() {
        let mut d = dev();
        assert_eq!(d.base(), BASE);
        assert_eq!(d.size(), virt::PLIC_SIZE);
        assert!(!d.meip(0));
        assert!(!d.seip(0));
        assert_eq!(d.read(prio(0), 4).unwrap(), 0);
        assert_eq!(d.read(prio(1), 4).unwrap(), 0);
        assert_eq!(d.read(prio(95), 4).unwrap(), 0);
        for word in 0..NUM_WORDS as u64 {
            assert_eq!(d.read(pending(word), 4).unwrap(), 0);
        }
        for ctx in 0..CONTEXTS_PER_HART {
            for word in 0..NUM_WORDS as u64 {
                assert_eq!(d.read(enable(ctx, word), 4).unwrap(), 0);
            }
            assert_eq!(d.read(threshold(ctx), 4).unwrap(), 0);
            assert_eq!(d.read(claim_reg(ctx), 4).unwrap(), 0);
            assert_eq!(d.claim(ctx), 0);
        }
        assert!(d.contains(BASE));
        assert!(d.contains(BASE + virt::PLIC_SIZE - 1));
        assert!(!d.contains(BASE + virt::PLIC_SIZE));
        assert_eq!(d.offset_of(BASE + 0x201004), Some(0x201004));
    }

    #[test]
    fn priority_registers_are_32bit_and_source0_is_reserved() {
        let mut d = dev();
        set_prio(&mut d, 1, 1);
        assert_eq!(d.read(prio(1), 4).unwrap(), 1);
        // Full 32-bit WARL: all bits are stored, unlike QEMU's 3-bit priority (0..=7).
        set_prio(&mut d, 2, 0xffff_ffff);
        assert_eq!(d.read(prio(2), 4).unwrap(), 0xffff_ffff);
        set_prio(&mut d, 95, 0x1234_5678);
        assert_eq!(d.read(prio(95), 4).unwrap(), 0x1234_5678);
        set_prio(&mut d, 95, 0);
        assert_eq!(d.read(prio(95), 4).unwrap(), 0);
        // Source 0 is reserved: reads 0 and ignores writes.
        d.write(prio(0), 4, 0xffff_ffff).unwrap();
        assert_eq!(d.read(prio(0), 4).unwrap(), 0);
        // Adjacent registers are independent (no aliasing between 32-bit words).
        set_prio(&mut d, 10, 0x1111_1111);
        set_prio(&mut d, 11, 0x2222_2222);
        assert_eq!(d.read(prio(10), 4).unwrap(), 0x1111_1111);
        assert_eq!(d.read(prio(11), 4).unwrap(), 0x2222_2222);
    }

    #[test]
    fn pending_reflects_levels_and_is_read_only() {
        let mut d = dev();
        d.set_level(10, true);
        assert_eq!(d.read(pending(0), 4).unwrap(), 1 << 10);
        d.set_level(10, false);
        assert_eq!(d.read(pending(0), 4).unwrap(), 0);
        // Word boundaries: source 31 is word 0 bit 31; 32 is word 1 bit 0; 95 is word 2 bit 31.
        d.set_level(31, true);
        d.set_level(32, true);
        d.set_level(95, true);
        assert_eq!(d.read(pending(0), 4).unwrap(), 1 << 31);
        assert_eq!(d.read(pending(1), 4).unwrap(), 1 << 0);
        assert_eq!(d.read(pending(2), 4).unwrap(), 1 << 31);
        // Pending is a status register: writes are ignored (QEMU behavior).
        d.write(pending(0), 4, 0xffff_ffff).unwrap();
        d.write(pending(2), 4, 0).unwrap();
        assert_eq!(d.read(pending(0), 4).unwrap(), 1 << 31);
        assert_eq!(d.read(pending(2), 4).unwrap(), 1 << 31);
        // Reserved source 0 and out-of-range sources are ignored.
        d.set_level(0, true);
        d.set_level(96, true);
        d.set_level(u32::MAX, true);
        assert_eq!(d.read(pending(0), 4).unwrap(), 1 << 31);
        assert_eq!(d.read(pending(2), 4).unwrap(), 1 << 31);
    }

    #[test]
    fn claim_requires_enable_and_priority_above_threshold() {
        let mut d = dev();
        setup(&mut d, CONTEXT_S, 10, 1);
        d.set_level(10, true);
        assert_eq!(d.read(pending(0), 4).unwrap(), 1 << 10);
        // Disabled: pending, but no claimable interrupt and no IRQ line.
        set_enable(&mut d, CONTEXT_S, 10, false);
        assert!(!d.seip(0));
        assert_eq!(d.claim(CONTEXT_S), 0);
        assert!(!d.meip(0), "context 0 does not have source 10 enabled");
        assert_eq!(d.claim(CONTEXT_M), 0);
        set_enable(&mut d, CONTEXT_S, 10, true);
        assert!(d.seip(0));
        assert!(!d.meip(0));
        // Claim returns the source, marks it claimed and drops the line.
        assert_eq!(d.claim(CONTEXT_S), 10);
        assert!(!d.seip(0));
        assert_eq!(d.claim(CONTEXT_S), 0);
        assert_eq!(d.read(pending(0), 4).unwrap(), 0);
        // Complete while the level is still high: source re-pends and is claimable again.
        d.complete(CONTEXT_S, 10);
        assert!(d.seip(0));
        assert_eq!(d.read(pending(0), 4).unwrap(), 1 << 10);
        assert_eq!(d.claim(CONTEXT_S), 10);
        d.complete(CONTEXT_S, 10);
        // Priority must be strictly greater than the threshold.
        set_threshold(&mut d, CONTEXT_S, 1);
        assert!(!d.seip(0), "priority 1 is not above threshold 1");
        assert_eq!(d.claim(CONTEXT_S), 0);
        assert_eq!(
            d.read(pending(0), 4).unwrap(),
            1 << 10,
            "still pending, just not claimable"
        );
        set_threshold(&mut d, CONTEXT_S, 0);
        assert!(d.seip(0));
        assert_eq!(d.claim(CONTEXT_S), 10);
        d.complete(CONTEXT_S, 10);
        // Priority 0 can never exceed threshold 0.
        set_prio(&mut d, 10, 0);
        assert!(!d.seip(0));
        assert_eq!(d.claim(CONTEXT_S), 0);
    }

    #[test]
    fn threshold_and_priority_compare_as_full_32bit_values() {
        let mut d = dev();
        setup(&mut d, CONTEXT_M, 10, 0xffff_ffff);
        set_threshold(&mut d, CONTEXT_M, 0xffff_fffe);
        d.set_level(10, true);
        assert!(d.meip(0), "0xffff_ffff > 0xffff_fffe");
        assert_eq!(d.claim(CONTEXT_M), 10);
        d.complete(CONTEXT_M, 10);
        set_threshold(&mut d, CONTEXT_M, 0xffff_ffff);
        assert!(!d.meip(0), "priority equal to threshold is not claimable");
        assert_eq!(d.claim(CONTEXT_M), 0);
        set_threshold(&mut d, CONTEXT_M, 0);
        assert!(d.meip(0));
        // A threshold of u32::MAX and a priority of 0 stays blocked; reading threshold
        // returns the full value (no WARL masking).
        set_threshold(&mut d, CONTEXT_M, 0xffff_ffff);
        assert_eq!(d.read(threshold(CONTEXT_M), 4).unwrap(), 0xffff_ffff);
        set_prio(&mut d, 10, 0xffff_ffff);
        assert!(!d.meip(0));
    }

    #[test]
    fn priority_ordering_and_lowest_id_tie_break() {
        let mut d = dev();
        for source in [5u32, 10, 20, 95] {
            setup(&mut d, CONTEXT_S, source, 1);
            d.set_level(source, true);
        }
        assert!(d.seip(0));
        set_prio(&mut d, 5, 2);
        set_prio(&mut d, 10, 5);
        set_prio(&mut d, 20, 5);
        set_prio(&mut d, 95, 7);
        // 95 (7) > 10/20 (5, lowest ID first) > 5 (2).
        // Claim without completing so the still-high sources stay claimed and do not re-pend.
        assert_eq!(d.claim(CONTEXT_S), 95);
        assert_eq!(d.claim(CONTEXT_S), 10);
        assert_eq!(d.claim(CONTEXT_S), 20);
        assert_eq!(d.claim(CONTEXT_S), 5);
        assert_eq!(d.claim(CONTEXT_S), 0);
        for source in [95, 10, 20, 5] {
            d.complete(CONTEXT_S, source);
        }
        // Equal priorities claim in ascending source order while levels stay high.
        for source in [5u32, 10, 20, 95] {
            set_prio(&mut d, source, 3);
        }
        set_threshold(&mut d, CONTEXT_S, 2);
        let mut claimed = Vec::new();
        loop {
            let source = d.claim(CONTEXT_S);
            if source == 0 {
                break;
            }
            claimed.push(source);
        }
        assert_eq!(claimed, vec![5, 10, 20, 95]);
        for source in &claimed {
            d.complete(CONTEXT_S, *source);
        }
        // Threshold equal to the common priority blocks all of them.
        set_threshold(&mut d, CONTEXT_S, 3);
        assert!(!d.seip(0));
        assert_eq!(d.claim(CONTEXT_S), 0);
        set_threshold(&mut d, CONTEXT_S, 2);
        assert!(d.seip(0));
    }

    #[test]
    fn claims_are_owned_by_one_context() {
        let mut d = dev();
        set_prio(&mut d, 10, 1);
        set_enable(&mut d, CONTEXT_M, 10, true);
        set_enable(&mut d, CONTEXT_S, 10, true);
        d.set_level(10, true);
        assert!(d.meip(0) && d.seip(0));
        // One context claims; the other can no longer claim the same source.
        assert_eq!(d.claim(CONTEXT_M), 10);
        assert!(!d.meip(0));
        assert!(!d.seip(0));
        assert_eq!(d.claim(CONTEXT_S), 0);
        // Only the owning context can complete; another context's complete is ignored.
        d.complete(CONTEXT_S, 10);
        assert!(!d.meip(0) && !d.seip(0));
        assert_eq!(d.claim(CONTEXT_S), 0);
        // The owner's complete clears the claim; still-high level re-pends for both.
        d.complete(CONTEXT_M, 10);
        assert!(d.meip(0) && d.seip(0));
        assert_eq!(d.claim(CONTEXT_S), 10);
        assert!(!d.meip(0) && !d.seip(0));
        d.complete(CONTEXT_M, 10);
        assert!(!d.meip(0) && !d.seip(0));
        d.complete(CONTEXT_S, 10);
        assert!(d.meip(0) && d.seip(0));
        d.set_level(10, false);
        d.complete(CONTEXT_S, 10);
        assert_eq!(d.read(pending(0), 4).unwrap(), 0);
    }

    #[test]
    fn level_drop_or_toggle_while_claimed_controls_repend() {
        let mut d = dev();
        setup(&mut d, CONTEXT_S, 10, 1);
        d.set_level(10, true);
        assert_eq!(d.claim(CONTEXT_S), 10);
        // Level drops while claimed: completing must not re-pend.
        d.set_level(10, false);
        d.complete(CONTEXT_S, 10);
        assert_eq!(d.read(pending(0), 4).unwrap(), 0);
        assert!(!d.seip(0));
        assert_eq!(d.claim(CONTEXT_S), 0);
        // Level drops and rises again before completion: still claimed, so not pending yet.
        d.set_level(10, true);
        assert_eq!(d.claim(CONTEXT_S), 10);
        d.set_level(10, false);
        d.set_level(10, true);
        assert_eq!(d.read(pending(0), 4).unwrap(), 0);
        assert!(!d.seip(0));
        d.complete(CONTEXT_S, 10);
        assert_eq!(d.read(pending(0), 4).unwrap(), 1 << 10);
        assert!(d.seip(0));
        assert_eq!(d.claim(CONTEXT_S), 10);
        d.complete(CONTEXT_S, 10);
        // Disabling a source while it is pending removes it from claimability.
        set_enable(&mut d, CONTEXT_S, 10, false);
        assert!(!d.seip(0));
        assert_eq!(d.claim(CONTEXT_S), 0);
        assert_eq!(d.read(pending(0), 4).unwrap(), 1 << 10);
        set_enable(&mut d, CONTEXT_S, 10, true);
        assert!(d.seip(0));
    }

    #[test]
    fn enable_words_cover_sources_1_to_95_and_are_per_context() {
        let mut d = dev();
        // Program every implemented enable word to all ones, as a stress case.
        for ctx in [CONTEXT_M, CONTEXT_S] {
            for word in 0..NUM_WORDS as u64 {
                d.write(enable(ctx, word), 4, 0xffff_ffff).unwrap();
                assert_eq!(d.read(enable(ctx, word), 4).unwrap(), 0xffff_ffff);
            }
        }
        // Source 0's enable bit is stored (QEMU does not mask it) but never claimable.
        d.set_level(0, true);
        d.set_level(95, true);
        set_prio(&mut d, 95, 1);
        assert_eq!(d.claim(CONTEXT_S), 95);
        assert_eq!(d.claim(CONTEXT_M), 0, "source 95 already claimed by S");
        d.complete(CONTEXT_S, 95);
        // Contexts have independent enable maps.
        let mut d = dev();
        set_prio(&mut d, 10, 1);
        set_enable(&mut d, CONTEXT_S, 10, true);
        d.set_level(10, true);
        assert!(d.seip(0) && !d.meip(0));
        set_enable(&mut d, CONTEXT_M, 10, true);
        set_enable(&mut d, CONTEXT_S, 10, false);
        assert!(d.meip(0) && !d.seip(0));
        assert_eq!(d.claim(CONTEXT_M), 10);
        d.complete(CONTEXT_M, 10);
        // Disabling/enabling in one context does not disturb the other's word.
        assert_eq!(d.read(enable(CONTEXT_M, 0), 4).unwrap(), 1 << 10);
        assert_eq!(d.read(enable(CONTEXT_S, 0), 4).unwrap(), 0);
    }

    #[test]
    fn mmio_claim_and_complete_have_side_effects() {
        let mut d = dev();
        setup(&mut d, CONTEXT_S, 10, 1);
        setup(&mut d, CONTEXT_S, 11, 2);
        d.set_level(10, true);
        d.set_level(11, true);
        assert!(d.seip(0));
        // Reading the claim register claims the highest-priority source...
        assert_eq!(d.read(claim_reg(CONTEXT_S), 4).unwrap(), 11);
        // ...and a direct claim sees the remaining source as the next candidate.
        assert_eq!(d.claim(CONTEXT_S), 10);
        assert_eq!(d.read(claim_reg(CONTEXT_S), 4).unwrap(), 0);
        assert!(!d.seip(0));
        // Writing the claim/complete register completes source 11; its level is still high,
        // so it re-pends and is claimable again.
        d.write(claim_reg(CONTEXT_S), 4, 11).unwrap();
        assert!(d.seip(0));
        assert_eq!(d.read(claim_reg(CONTEXT_S), 4).unwrap(), 11);
        // Completing source 10 and 11 after dropping both levels retires everything.
        d.set_level(10, false);
        d.set_level(11, false);
        d.write(claim_reg(CONTEXT_S), 4, 10).unwrap();
        d.write(claim_reg(CONTEXT_S), 4, 11).unwrap();
        assert!(!d.seip(0));
        assert_eq!(d.read(claim_reg(CONTEXT_S), 4).unwrap(), 0);
        // M-mode context uses its own registers.
        setup(&mut d, CONTEXT_M, 10, 1);
        d.set_level(10, true);
        assert!(d.meip(0));
        assert_eq!(d.read(claim_reg(CONTEXT_M), 4).unwrap(), 10);
        assert!(!d.meip(0));
        d.write(claim_reg(CONTEXT_M), 4, 10).unwrap();
        assert!(
            d.meip(0),
            "level still high: completes re-pends on context 0 too"
        );
    }

    #[test]
    fn invalid_widths_are_rejected_and_unimplemented_offsets_ignore() {
        let mut d = dev();
        // Every register is 4 bytes wide.
        for width in [1u32, 2, 8] {
            assert_eq!(d.read(prio(1), width), Err(bad(prio(1), width, false)));
            assert_eq!(d.write(prio(1), width, 1), Err(bad(prio(1), width, true)));
            assert_eq!(
                d.read(pending(0), width),
                Err(bad(pending(0), width, false))
            );
            assert_eq!(
                d.read(enable(CONTEXT_S, 0), width),
                Err(bad(enable(CONTEXT_S, 0), width, false))
            );
            assert_eq!(
                d.read(claim_reg(CONTEXT_S), width),
                Err(bad(claim_reg(CONTEXT_S), width, false))
            );
        }
        // Unaligned offsets inside valid regions are bad accesses.
        assert_eq!(d.read(0x2, 4), Err(bad(0x2, 4, false)));
        assert_eq!(d.read(0x1002, 4), Err(bad(0x1002, 4, false)));
        assert_eq!(d.write(0x200002, 4, 1), Err(bad(0x200002, 4, true)));
        // QEMU parity: unimplemented offsets inside the aperture read 0 and ignore writes.
        // Zephyr's PLIC driver writes enable word 3 because its DT advertises 1024 sources;
        // QEMU ignores that write instead of faulting the store.
        assert_eq!(d.read(0x180, 4), Ok(0));
        assert_eq!(d.write(0x180, 4, 1), Ok(()));
        assert_eq!(d.read(pending(3), 4), Ok(0));
        assert_eq!(d.write(pending(3), 4, 1), Ok(()));
        assert_eq!(d.read(enable(CONTEXT_M, 3), 4), Ok(0));
        assert_eq!(
            d.write(enable(CONTEXT_M, 3), 4, u64::from(u32::MAX)),
            Ok(())
        );
        assert_eq!(d.read(enable(CONTEXT_S, 3), 4), Ok(0));
        assert_eq!(
            d.write(enable(CONTEXT_S, 3), 4, u64::from(u32::MAX)),
            Ok(())
        );
        assert_eq!(d.read(enable(CONTEXT_S, 0), 4), Ok(0));
        assert_eq!(d.read(enable(CONTEXT_S, 0) + 0x7c, 4), Ok(0));
        assert_eq!(d.read(0x200008, 4), Ok(0));
        assert_eq!(d.write(0x200008, 4, 1), Ok(()));
        assert_eq!(d.read(0x201008, 4), Ok(0));
        assert_eq!(d.read(0x202000, 4), Ok(0));
        assert_eq!(d.read(0x5ffffc, 4), Ok(0));
        // Outside the 6 MiB aperture is unmapped.
        assert_eq!(d.read(0x600000, 4), Err(unmapped(0x600000)));
        assert_eq!(d.write(0x600000, 4, 1), Err(unmapped(0x600000)));
        assert_eq!(d.read(0x5ffffe, 4), Err(unmapped(0x5ffffe)));
        assert_eq!(
            d.read(u64::MAX, 4),
            Err(FabricError::Unmapped { addr: u64::MAX })
        );
        // Unimplemented in-aperture offsets ignore on a custom base as well.
        let custom_base = 0x3000_0000;
        let mut custom = Plic::new(custom_base, 0x1000);
        assert_eq!(custom.read(0x180, 4), Ok(0));
        assert_eq!(
            custom.read(0x201004, 4),
            Err(FabricError::Unmapped {
                addr: custom_base + 0x201004
            })
        );
    }

    #[test]
    fn invalid_contexts_and_sources_are_ignored() {
        let mut d = dev();
        setup(&mut d, CONTEXT_S, 10, 1);
        d.set_level(10, true);
        d.claim(CONTEXT_S);
        // Invalid contexts do nothing and never panic.
        assert_eq!(d.claim(2), 0);
        assert_eq!(d.claim(usize::MAX), 0);
        d.complete(2, 10);
        assert!(
            !d.seip(0),
            "invalid context complete must not release source 10"
        );
        // Invalid source IDs on complete are ignored.
        d.complete(CONTEXT_S, 0);
        d.complete(CONTEXT_S, 96);
        d.complete(CONTEXT_S, u32::MAX);
        assert!(!d.seip(0));
        // The source is still claimed: completing with a valid context releases it.
        d.complete(CONTEXT_S, 10);
        assert!(d.seip(0));
        // Out-of-range level inputs never become pending.
        d.set_level(0, true);
        d.set_level(96, true);
        assert_eq!(d.read(pending(0), 4).unwrap(), 1 << 10);
    }

    #[test]
    fn reset_clears_all_register_and_gateway_state() {
        let mut d = dev();
        setup(&mut d, CONTEXT_S, 10, 5);
        setup(&mut d, CONTEXT_M, 11, 3);
        set_threshold(&mut d, CONTEXT_S, 1);
        d.set_level(10, true);
        d.set_level(11, true);
        assert_eq!(d.claim(CONTEXT_S), 10);
        assert_eq!(d.claim(CONTEXT_M), 11);
        assert!(!d.seip(0) && !d.meip(0));
        d.reset();
        assert!(!d.meip(0) && !d.seip(0));
        assert_eq!(d.read(prio(10), 4).unwrap(), 0);
        assert_eq!(d.read(prio(11), 4).unwrap(), 0);
        assert_eq!(d.read(pending(0), 4).unwrap(), 0);
        for ctx in 0..CONTEXTS_PER_HART {
            for word in 0..NUM_WORDS as u64 {
                assert_eq!(d.read(enable(ctx, word), 4).unwrap(), 0);
            }
            assert_eq!(d.read(threshold(ctx), 4).unwrap(), 0);
            assert_eq!(d.read(claim_reg(ctx), 4).unwrap(), 0);
        }
        // Re-arming after reset works from a clean state.
        setup(&mut d, CONTEXT_S, 10, 1);
        d.set_level(10, true);
        assert_eq!(d.claim(CONTEXT_S), 10);
    }

    #[test]
    fn open_sbi_then_linux_plic_boot_sequence() {
        let mut d = dev();
        // OpenSBI cold init: clear source priorities.
        for source in 1..=NUM_SOURCES {
            set_prio(&mut d, source, 0);
        }
        // OpenSBI warm init for both contexts: disable all sources, threshold 7.
        for ctx in [CONTEXT_M, CONTEXT_S] {
            for word in 0..NUM_WORDS as u64 {
                d.write(enable(ctx, word), 4, 0).unwrap();
            }
            set_threshold(&mut d, ctx, 7);
        }
        // Linux irq-sifive-plic: skip context 0 (M external = 11), use context 1 (S external
        // = 9); disable all source enables in that context, write priority 1 for every
        // source, and set threshold 0.
        for source in 1..=NUM_SOURCES {
            set_enable(&mut d, CONTEXT_S, source, false);
            set_prio(&mut d, source, 1);
        }
        set_threshold(&mut d, CONTEXT_S, 0);
        // The 8250 driver requests source 10 and enables it in the S context.
        set_enable(&mut d, CONTEXT_S, 10, true);
        assert!(!d.meip(0), "M context keeps threshold 7 and priorities 1");
        assert!(!d.seip(0));

        // UART THRI level high: claimable only on the S context.
        d.set_level(10, true);
        assert!(d.seip(0));
        assert!(!d.meip(0));
        assert_eq!(d.read(claim_reg(CONTEXT_S), 4).unwrap(), 10);
        assert!(!d.seip(0));
        // 8250 handler disables THRI; Linux irq_eoi completes source 10.
        d.set_level(10, false);
        d.write(claim_reg(CONTEXT_S), 4, 10).unwrap();
        assert!(!d.seip(0));

        // RTC alarm source 11 is enabled on request; level high -> claim -> ISR clears it ->
        // complete.
        set_enable(&mut d, CONTEXT_S, 11, true);
        d.set_level(11, true);
        assert!(d.seip(0));
        assert_eq!(d.read(claim_reg(CONTEXT_S), 4).unwrap(), 11);
        d.set_level(11, false);
        d.write(claim_reg(CONTEXT_S), 4, 11).unwrap();
        assert!(!d.seip(0));

        // An unenabled source (e.g. an unused virtio IRQ) with priority 1 never claims.
        set_prio(&mut d, 1, 1);
        d.set_level(1, true);
        assert!(!d.seip(0));
        assert_eq!(d.claim(CONTEXT_S), 0);
        d.set_level(1, false);
    }

    #[test]
    fn multi_hart_contexts_and_owners_are_isolated() {
        let mut d = Plic::virt_with_harts(2);
        assert_eq!(d.harts(), 2);
        assert_eq!(d.contexts(), 4);
        // Hart 1's contexts are 2 (M) and 3 (S), with the same register geometry as hart 0.
        assert_eq!(enable(2, 0), 0x2100);
        assert_eq!(enable(3, 0), 0x2180);
        assert_eq!(threshold(2), 0x202000);
        assert_eq!(claim_reg(3), 0x203004);
        setup(&mut d, 3, 10, 1);
        d.set_level(10, true);
        assert!(d.seip(1));
        assert!(!d.seip(0) && !d.meip(0) && !d.meip(1));
        // Claim on hart 1 S; completes from other contexts are ignored.
        assert_eq!(d.read(claim_reg(3), 4).unwrap(), 10);
        assert!(!d.seip(1));
        d.complete(2, 10);
        d.complete(1, 10);
        assert!(!d.seip(1));
        assert_eq!(d.claim(3), 0);
        // Owner completes while the level is still high: source re-pends on hart 1 S.
        d.write(claim_reg(3), 4, 10).unwrap();
        assert!(d.seip(1));
        assert_eq!(d.claim(3), 10);
        d.set_level(10, false);
        d.complete(3, 10);
        assert!(!d.seip(1));
        // Hart 1 M context is independent from hart 1 S and hart 0.
        setup(&mut d, 2, 11, 2);
        d.set_level(11, true);
        assert!(d.meip(1));
        assert!(!d.seip(1) && !d.meip(0) && !d.seip(0));
        assert_eq!(d.claim(2), 11);
        d.complete(3, 11);
        assert!(!d.meip(1));
        d.complete(2, 11);
        assert!(d.meip(1));
        d.set_level(11, false);
        d.complete(2, 11);
        // Out-of-range contexts/harts are inert, and reset clears every context.
        assert_eq!(d.claim(4), 0);
        d.complete(4, 10);
        assert!(!d.meip(2) && !d.seip(2));
        d.reset();
        for hart in 0..2 {
            assert!(!d.meip(hart) && !d.seip(hart));
        }
        for ctx in 0..4 {
            assert_eq!(d.read(threshold(ctx), 4).unwrap(), 0);
            assert_eq!(d.read(claim_reg(ctx), 4).unwrap(), 0);
        }
        assert_eq!(d.read(prio(10), 4).unwrap(), 0);
        assert_eq!(d.read(prio(11), 4).unwrap(), 0);
        assert_eq!(d.harts(), 2);
        assert_eq!(d.contexts(), 4);
    }

    #[test]
    fn device_trait_forwards_accesses() {
        let mut d = dev();
        let dev: &mut dyn Device = &mut d;
        assert_eq!(dev.base(), BASE);
        assert_eq!(dev.size(), virt::PLIC_SIZE);
        assert!(dev.contains(BASE + 0x201004));
        assert_eq!(dev.offset_of(BASE + 0x201004), Some(0x201004));
        dev.write(prio(10), 4, 1).unwrap();
        assert_eq!(dev.read(prio(10), 4).unwrap(), 1);
    }

    #[test]
    fn claim_peek_reports_without_claiming() {
        let mut d = dev();
        setup(&mut d, CONTEXT_M, 10, 3);
        d.set_level(10, true);
        assert_eq!(d.peek(claim_reg(CONTEXT_M), 4).unwrap(), 10);
        assert_eq!(d.peek(claim_reg(CONTEXT_M), 4).unwrap(), 10);
        // The source is still pending and the real claim still succeeds once.
        assert_eq!(d.read(pending(0), 4).unwrap(), 1 << 10);
        assert_eq!(d.read(claim_reg(CONTEXT_M), 4).unwrap(), 10);
        assert_eq!(d.peek(claim_reg(CONTEXT_M), 4).unwrap(), 0);
        assert_eq!(
            d.peek(claim_reg(CONTEXT_M), 8),
            Err(bad(claim_reg(CONTEXT_M), 8, false))
        );
    }
}
