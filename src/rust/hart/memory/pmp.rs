// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Physical Memory Protection (PMP): 16 entries, 4-byte granularity, 54-bit pmpaddr.
//!
//! Matches the frozen QEMU/OpenSBI oracle geometry (16 entries, 2-bit granularity,
//! 54 address bits, privilege spec v1.12): `pmpcfg0` covers entries 0..7 and `pmpcfg2`
//! entries 8..15; entries are checked from low to high; M-mode bypasses unlocked rules and
//! succeeds when no rule matches, while S/U accesses fail when no rule matches. Locked
//! entries apply to M-mode and make cfg/addr read-only. ePMP/mseccfg are not modeled and
//! there is no Smpmpmt MT field; reserved cfg bits 5:6 read as zero and pmpaddr bits 54..63
//! are WARL zero.

use isa::Privilege;

pub const PMP_ENTRIES: usize = 16;
pub const PMP_ADDR_MASK: u64 = (1u64 << 54) - 1;
pub const PMP_CFG_MASK: u8 = 0x9f; // R/W/X (0..2), A (3:4), L (7); reserved 5:6 are zero
pub const PMP_R: u8 = 1 << 0;
pub const PMP_W: u8 = 1 << 1;
pub const PMP_X: u8 = 1 << 2;
pub const PMP_A_MASK: u8 = 0b11 << 3;
pub const PMP_A_OFF: u8 = 0;
pub const PMP_A_TOR: u8 = 1 << 3;
pub const PMP_A_NA4: u8 = 2 << 3;
pub const PMP_A_NAPOT: u8 = 3 << 3;
pub const PMP_LOCK: u8 = 1 << 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PmpDecodeError {
    InvalidCfg { index: usize, value: u8 },
    InvalidAddr { index: usize, value: u64 },
}

impl std::fmt::Display for PmpDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidCfg { index, value } => {
                write!(f, "pmp cfg entry {index} has reserved bits: 0x{value:02x}")
            }
            Self::InvalidAddr { index, value } => {
                write!(
                    f,
                    "pmp addr entry {index} has reserved bits: 0x{value:016x}"
                )
            }
        }
    }
}

impl std::error::Error for PmpDecodeError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PmpAccess {
    Fetch,
    Load,
    Store,
}

impl PmpAccess {
    const fn bit(self) -> u8 {
        match self {
            PmpAccess::Fetch => PMP_X,
            PmpAccess::Load => PMP_R,
            PmpAccess::Store => PMP_W,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pmp {
    cfg: [u8; PMP_ENTRIES],
    addr: [u64; PMP_ENTRIES],
    /// Predecoded inclusive ranges (derived from `cfg`/`addr`) and the bitmask of entries
    /// with a non-empty range, so a check skips OFF/empty entries without re-decoding.
    ranges: [Option<(u64, u64)>; PMP_ENTRIES],
    active_mask: u16,
}

impl Default for Pmp {
    fn default() -> Self {
        Self::new()
    }
}

impl Pmp {
    pub const fn new() -> Self {
        Self {
            cfg: [0; PMP_ENTRIES],
            addr: [0; PMP_ENTRIES],
            ranges: [None; PMP_ENTRIES],
            active_mask: 0,
        }
    }

    pub const fn num_entries(&self) -> usize {
        PMP_ENTRIES
    }

    pub fn has_rules(&self) -> bool {
        self.cfg.iter().any(|c| (c & PMP_A_MASK) != PMP_A_OFF)
    }

    /// Raw cfg/addr arrays for deterministic state capture (checkpoint ABI).
    pub const fn raw_cfg(&self) -> &[u8; PMP_ENTRIES] {
        &self.cfg
    }

    /// Raw addr array for deterministic state capture (checkpoint ABI).
    pub const fn raw_addr(&self) -> &[u64; PMP_ENTRIES] {
        &self.addr
    }

    /// Rebuild a PMP bank from raw arrays; reserved bits fail closed.
    pub fn from_raw(
        cfg: [u8; PMP_ENTRIES],
        addr: [u64; PMP_ENTRIES],
    ) -> Result<Self, PmpDecodeError> {
        for (index, value) in cfg.iter().enumerate() {
            if value & !PMP_CFG_MASK != 0 {
                return Err(PmpDecodeError::InvalidCfg {
                    index,
                    value: *value,
                });
            }
        }
        for (index, value) in addr.iter().enumerate() {
            if value & !PMP_ADDR_MASK != 0 {
                return Err(PmpDecodeError::InvalidAddr {
                    index,
                    value: *value,
                });
            }
        }
        let mut pmp = Self {
            cfg,
            addr,
            ranges: [None; PMP_ENTRIES],
            active_mask: 0,
        };
        pmp.rebuild_ranges();
        Ok(pmp)
    }

    fn rebuild_ranges(&mut self) {
        self.active_mask = 0;
        for index in 0..PMP_ENTRIES {
            let range = self.compute_range(index);
            self.ranges[index] = range;
            if range.is_some() {
                self.active_mask |= 1 << index;
            }
        }
    }

    /// Read pmpcfg0 (base 0) or pmpcfg2 (base 8); 8 entries per RV64 CSR.
    pub fn cfg_read(&self, base: usize) -> u64 {
        let mut v = 0u64;
        for i in 0..8 {
            if let Some(c) = self.cfg.get(base + i) {
                v |= u64::from(*c) << (8 * i);
            }
        }
        v
    }

    /// Write pmpcfg0/pmpcfg2 bytes; locked entries ignore writes. Reserved bits are zero.
    pub fn cfg_write(&mut self, base: usize, value: u64) {
        for i in 0..8 {
            let b = ((value >> (8 * i)) & 0xff) as u8;
            let Some(idx) = base.checked_add(i).filter(|idx| *idx < PMP_ENTRIES) else {
                continue;
            };
            if self.cfg[idx] & PMP_LOCK != 0 {
                continue;
            }
            self.cfg[idx] = b & PMP_CFG_MASK;
        }
        self.rebuild_ranges();
    }

    pub fn addr_read(&self, index: usize) -> u64 {
        self.addr.get(index).copied().unwrap_or(0) & PMP_ADDR_MASK
    }

    /// Write pmpaddrN; ignored when entry N is locked, or when entry N+1 is a locked TOR rule.
    pub fn addr_write(&mut self, index: usize, value: u64) {
        if index >= PMP_ENTRIES {
            return;
        }
        if self.addr_readonly(index) {
            return;
        }
        self.addr[index] = value & PMP_ADDR_MASK;
        self.rebuild_ranges();
    }

    fn addr_readonly(&self, index: usize) -> bool {
        if self.cfg[index] & PMP_LOCK != 0 {
            return true;
        }
        if index + 1 < PMP_ENTRIES
            && (self.cfg[index + 1] & PMP_LOCK != 0)
            && (self.cfg[index + 1] & PMP_A_MASK) == PMP_A_TOR
        {
            return true;
        }
        false
    }

    /// Decoded inclusive physical range for entry `index`; None for OFF/empty TOR.
    pub fn range(&self, index: usize) -> Option<(u64, u64)> {
        self.ranges.get(index).copied().flatten()
    }

    fn compute_range(&self, index: usize) -> Option<(u64, u64)> {
        let cfg = *self.cfg.get(index)?;
        let a = cfg & PMP_A_MASK;
        let cur = self.addr[index] & PMP_ADDR_MASK;
        match a {
            PMP_A_OFF => None,
            PMP_A_TOR => {
                let prev = if index == 0 {
                    0
                } else {
                    self.addr[index - 1] & PMP_ADDR_MASK
                };
                if prev >= cur {
                    None
                } else {
                    Some((prev << 2, (cur << 2) - 1))
                }
            }
            PMP_A_NA4 => {
                let sa = cur << 2;
                Some((sa, sa + 3))
            }
            PMP_A_NAPOT => {
                // QEMU pmp_decode_napot: aaaa..aa0 -> 8B, aaaa..aa01 -> 16B, ...
                let a2 = (cur << 2) | 0x3;
                Some((a2 & (a2 + 1), a2 | (a2 + 1)))
            }
            _ => None,
        }
    }

    /// Check one physical access. Uses QEMU-compatible ordering:
    /// - no active rules: M succeeds, S/U fail;
    /// - a partial overlap with any entry fails immediately;
    /// - the first fully-matching entry decides (M bypasses unlocked entries);
    /// - no matching entry: M succeeds, S/U fail.
    #[inline]
    pub fn check(&self, addr: u64, size: u64, access: PmpAccess, mode: Privilege) -> bool {
        if self.active_mask == 0 {
            return mode == Privilege::Machine;
        }
        let size = size.max(1);
        let start = u128::from(addr);
        let end = start + u128::from(size) - 1;
        let mut mask = self.active_mask;
        while mask != 0 {
            let i = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            let Some((sa, ea)) = self.ranges[i] else {
                continue;
            };
            let (sa, ea) = (u128::from(sa), u128::from(ea));
            let overlaps = start <= ea && end >= sa;
            let inside = start >= sa && end <= ea;
            if overlaps && !inside {
                return false;
            }
            if inside {
                let cfg = self.cfg[i];
                let locked = cfg & PMP_LOCK != 0;
                if mode == Privilege::Machine && !locked {
                    return true;
                }
                return (access.bit() & cfg) != 0;
            }
        }
        mode == Privilege::Machine
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_byte(rwx: u8, a: u8) -> u8 {
        (rwx & 0x7) | (a & PMP_A_MASK)
    }

    #[test]
    fn default_denies_su_and_allows_m() {
        let pmp = Pmp::new();
        assert!(pmp.check(0x8000_0000, 4, PmpAccess::Fetch, Privilege::Machine));
        assert!(pmp.check(0x8000_0000, 4, PmpAccess::Load, Privilege::Machine));
        assert!(!pmp.check(0x8000_0000, 4, PmpAccess::Fetch, Privilege::Supervisor));
        assert!(!pmp.check(0x8000_0000, 4, PmpAccess::Load, Privilege::User));
    }

    #[test]
    fn tor_na4_napot_ranges_and_permissions() {
        let mut pmp = Pmp::new();
        // TOR: [0x8000_0000, 0x8000_1000) -> pmpaddr0 = 0x8000_1000 >> 2
        pmp.cfg_write(0, u64::from(cfg_byte(PMP_R | PMP_W | PMP_X, PMP_A_TOR)));
        pmp.addr_write(0, 0x8000_1000 >> 2);
        assert_eq!(pmp.range(0), Some((0, 0x8000_0fff)));
        // TOR entry 1: [0x8000_1000, 0x8000_2000)
        pmp.cfg_write(
            0,
            u64::from(cfg_byte(PMP_R | PMP_W | PMP_X, PMP_A_TOR))
                | (u64::from(cfg_byte(PMP_R, PMP_A_TOR)) << 8),
        );
        pmp.addr_write(1, 0x8000_2000 >> 2);
        assert_eq!(pmp.range(1), Some((0x8000_1000, 0x8000_1fff)));
        assert!(pmp.check(0x8000_0000, 4, PmpAccess::Fetch, Privilege::Supervisor));
        assert!(pmp.check(0x8000_1000, 4, PmpAccess::Load, Privilege::Supervisor));
        assert!(!pmp.check(0x8000_1000, 4, PmpAccess::Store, Privilege::Supervisor));
        assert!(!pmp.check(0x8000_2000, 4, PmpAccess::Load, Privilege::Supervisor));

        let mut na4 = Pmp::new();
        na4.cfg_write(0, u64::from(cfg_byte(PMP_R, PMP_A_NA4)));
        na4.addr_write(0, 0x8000_0100 >> 2);
        assert_eq!(na4.range(0), Some((0x8000_0100, 0x8000_0103)));
        assert!(na4.check(0x8000_0100, 4, PmpAccess::Load, Privilege::User));
        assert!(!na4.check(0x8000_0104, 4, PmpAccess::Load, Privilege::User));

        let mut napot = Pmp::new();
        // 4 KiB NAPOT at 0x8000_0000: pmpaddr = base>>2 | (size/2 - 1)>>2 = 0x2000_0000 | 0x1ff
        napot.cfg_write(0, u64::from(cfg_byte(PMP_R | PMP_W | PMP_X, PMP_A_NAPOT)));
        napot.addr_write(0, (0x8000_0000 >> 2) | 0x1ff);
        assert_eq!(napot.range(0), Some((0x8000_0000, 0x8000_0fff)));
        assert!(napot.check(0x8000_0fff, 1, PmpAccess::Load, Privilege::Supervisor));
        assert!(!napot.check(0x8000_1000, 1, PmpAccess::Load, Privilege::Supervisor));
    }

    #[test]
    fn locked_rules_restrict_m_and_are_readonly() {
        let mut pmp = Pmp::new();
        // Locked NAPOT read-only region covering RAM: program addr before setting L.
        pmp.cfg_write(0, u64::from(cfg_byte(PMP_R, PMP_A_NAPOT)));
        pmp.addr_write(0, (0x8000_0000 >> 2) | 0x1ff);
        pmp.cfg_write(0, u64::from(cfg_byte(PMP_R, PMP_A_NAPOT) | PMP_LOCK));
        assert!(pmp.check(0x8000_0000, 8, PmpAccess::Load, Privilege::Machine));
        assert!(!pmp.check(0x8000_0000, 8, PmpAccess::Store, Privilege::Machine));
        assert!(!pmp.check(0x8000_0000, 8, PmpAccess::Fetch, Privilege::Machine));
        // Writes to cfg/addr are ignored once locked.
        pmp.cfg_write(0, 0);
        pmp.addr_write(0, 0);
        assert_eq!(
            pmp.cfg_read(0) & 0xff,
            u64::from(cfg_byte(PMP_R, PMP_A_NAPOT) | PMP_LOCK)
        );
        assert_eq!(pmp.addr_read(0), (0x8000_0000 >> 2) | 0x1ff);
    }

    #[test]
    fn cfg_word_masks_reserved_bits_and_pmpaddr_masks_54_bits() {
        let mut pmp = Pmp::new();
        pmp.cfg_write(0, !0);
        assert_eq!(pmp.cfg_read(0), 0x9f9f_9f9f_9f9f_9f9f);
        pmp.cfg_write(0, 0);
        pmp.addr_write(15, !0);
        assert_eq!(pmp.addr_read(15), PMP_ADDR_MASK);
        assert_eq!(pmp.cfg_read(8), 0);
    }

    #[test]
    fn partial_overlap_is_rejected() {
        let mut pmp = Pmp::new();
        pmp.cfg_write(0, u64::from(cfg_byte(PMP_R | PMP_W, PMP_A_NA4)));
        pmp.addr_write(0, 0x8000_0100 >> 2);
        // 8-byte access starting at 0x8000_0100 straddles the 4-byte NA4 entry.
        assert!(!pmp.check(0x8000_0100, 8, PmpAccess::Load, Privilege::Supervisor));
        assert!(pmp.check(0x8000_0100, 4, PmpAccess::Load, Privilege::Supervisor));
    }

    #[test]
    fn tor_next_entry_lock_protects_previous_addr() {
        let mut pmp = Pmp::new();
        pmp.cfg_write(0, u64::from(cfg_byte(PMP_R | PMP_W, PMP_A_TOR)));
        pmp.addr_write(0, 0x8000_1000 >> 2);
        // Entry 1 locked TOR: pmpaddr0 is now read-only.
        pmp.cfg_write(
            0,
            u64::from(cfg_byte(PMP_R, PMP_A_TOR))
                | (u64::from(cfg_byte(PMP_R, PMP_A_TOR) | PMP_LOCK) << 8),
        );
        pmp.addr_write(0, 0);
        assert_eq!(pmp.addr_read(0), 0x8000_1000 >> 2);
    }
}
