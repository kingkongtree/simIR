// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Debug Spec v1.0 Sdtrig/Sdext minimal subset (ADR 0052).
//!
//! Sdtrig: 8 triggers, each supporting mcontrol6 (type 6), icount (type 3), itrigger
//! (type 4), and etrigger (type 5), with privilege filters, `mcontext`/`scontext`
//! textra filters, action=0 (breakpoint exception), and staleness-safe native M-mode
//! gating (MIE=0 suppresses action=0 matches in M-mode). Sdext: `dcsr`/`dpc`/
//! `dscratch0/1`, Debug Mode state, EBREAK entry, and `dcsr.step` single-step driven by an
//! external Debug Module seam. `tdata1` is WARL: unsupported types/fields legalize to the
//! disabled trigger (type 15), action=0, dmode=0; GDB RSP remains a separate frontend.

use isa::csr::{
    DCSR, DPC, DSCRATCH0, DSCRATCH1, MCONTEXT, MSCONTEXT, SCONTEXT, TDATA1, TDATA2, TDATA3, TINFO,
    TSELECT,
};
use isa::{CsrAddr, Extension, Privilege};

use crate::csr::{CsrError, MSTATUS_MIE};
use crate::state::State;

pub(crate) const NUM_TRIGGERS: usize = 8;
/// NAPOT ranges up to 2^12 bytes (4 KiB) are supported for mcontrol6 `match=1`.
pub(crate) const MASKSIZE6: u32 = 12;

pub(crate) const TYPE_ICOUNT: u64 = 3;
pub(crate) const TYPE_ITRIGGER: u64 = 4;
pub(crate) const TYPE_ETRIGGER: u64 = 5;
pub(crate) const TYPE_MCONTROL6: u64 = 6;
pub(crate) const TYPE_DISABLED: u64 = 15;

pub(crate) const TINFO_VALUE: u64 = (1 << 24)
    | (1 << TYPE_ICOUNT)
    | (1 << TYPE_ITRIGGER)
    | (1 << TYPE_ETRIGGER)
    | (1 << TYPE_MCONTROL6);

pub(crate) const DCSR_DEBUGVER: u64 = 4 << 28;
const DCSR_EBREAKM: u64 = 1 << 15;
const DCSR_EBREAKS: u64 = 1 << 13;
const DCSR_EBREAKU: u64 = 1 << 12;
const DCSR_CAUSE_MASK: u64 = 0b111 << 6;
const DCSR_STEP: u64 = 1 << 2;
const DCSR_PRV_MASK: u64 = 0b11;

const MCONTROL6_LOAD: u64 = 1 << 0;
const MCONTROL6_STORE: u64 = 1 << 1;
const MCONTROL6_EXEC: u64 = 1 << 2;
const MCONTROL6_U: u64 = 1 << 3;
const MCONTROL6_S: u64 = 1 << 4;
const MCONTROL6_M: u64 = 1 << 6;
const MCONTROL6_MATCH_MASK: u64 = 0xf << 7;
const MCONTROL6_SELECT: u64 = 1 << 21;
const MCONTROL6_HIT0: u64 = 1 << 22;

const ICOUNT_U: u64 = 1 << 6;
const ICOUNT_S: u64 = 1 << 7;
const ICOUNT_PENDING: u64 = 1 << 8;
const ICOUNT_M: u64 = 1 << 9;
const ICOUNT_COUNT_SHIFT: u32 = 10;
const ICOUNT_COUNT_MASK: u64 = 0x3fff << ICOUNT_COUNT_SHIFT;
const ICOUNT_HIT: u64 = 1 << 24;

const TRIGGER_HIT58: u64 = 1 << 58;
const IRQ_EXC_U: u64 = 1 << 6;
const IRQ_EXC_S: u64 = 1 << 7;
const IRQ_EXC_M: u64 = 1 << 9;

const TYPE_SHIFT: u32 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Trigger {
    pub(crate) tdata1: u64,
    pub(crate) tdata2: u64,
    pub(crate) tdata3: u64,
}

impl Trigger {
    const fn reset() -> Self {
        Self {
            tdata1: TYPE_DISABLED << TYPE_SHIFT,
            tdata2: 0,
            tdata3: 0,
        }
    }

    const fn kind(&self) -> u64 {
        (self.tdata1 >> TYPE_SHIFT) & 0xf
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DebugState {
    pub(crate) tselect: u64,
    pub(crate) mcontext: u64,
    pub(crate) scontext: u64,
    pub(crate) triggers: [Trigger; NUM_TRIGGERS],
    pub(crate) dcsr: u64,
    pub(crate) dpc: u64,
    pub(crate) dscratch: [u64; 2],
    pub(crate) debug_mode: bool,
    /// Set when a guest instruction writes tdata1 so the icount post-step update is
    /// suppressed for that instruction (Debug Spec 5.1.3; never serialized).
    pub(crate) icount_write_suppressed: bool,
}

impl Default for DebugState {
    fn default() -> Self {
        Self::reset()
    }
}

impl DebugState {
    pub(crate) const fn reset() -> Self {
        Self {
            tselect: 0,
            mcontext: 0,
            scontext: 0,
            triggers: [Trigger::reset(); NUM_TRIGGERS],
            dcsr: DCSR_DEBUGVER,
            dpc: 0,
            dscratch: [0; 2],
            debug_mode: false,
            icount_write_suppressed: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TriggerMemoryKind {
    Load,
    Store,
}

fn sanitize_mcontrol6(value: u64) -> u64 {
    let raw_match = (value & MCONTROL6_MATCH_MASK) >> 7;
    let match_kind = if raw_match == 0 || raw_match == 1 {
        raw_match
    } else {
        0
    };
    let raw_size = (value >> 16) & 0b111;
    let size = if raw_size <= TYPE_MCONTROL6 {
        raw_size
    } else {
        0
    };
    let fields = value
        & (MCONTROL6_LOAD
            | MCONTROL6_STORE
            | MCONTROL6_EXEC
            | MCONTROL6_U
            | MCONTROL6_S
            | MCONTROL6_M
            | MCONTROL6_SELECT
            | MCONTROL6_HIT0);
    (TYPE_MCONTROL6 << TYPE_SHIFT) | fields | (size << 16) | (match_kind << 7)
}

fn sanitize_icount(value: u64) -> u64 {
    (TYPE_ICOUNT << TYPE_SHIFT)
        | (value
            & (ICOUNT_U | ICOUNT_S | ICOUNT_M | ICOUNT_PENDING | ICOUNT_COUNT_MASK | ICOUNT_HIT))
}

fn sanitize_i_e_trigger(value: u64, kind: u64) -> u64 {
    (kind << TYPE_SHIFT) | (value & (TRIGGER_HIT58 | IRQ_EXC_U | IRQ_EXC_S | IRQ_EXC_M))
}

pub(crate) fn sanitize_textra(value: u64) -> u64 {
    let mhvalue = value & (0x1fff << 51);
    let raw_mhselect = (value >> 48) & 0b111;
    let mhselect = if raw_mhselect == 4 { 4 } else { 0 };
    let sbytemask = value & (0xf << 36);
    let svalue = value & (0xffff_ffff << 2);
    let raw_sselect = value & 0b11;
    let sselect = if raw_sselect == 1 { 1 } else { 0 };
    mhvalue | (mhselect << 48) | sbytemask | svalue | sselect
}

fn sanitize_dcsr(old: u64, value: u64) -> u64 {
    let cause = old & DCSR_CAUSE_MASK;
    let raw_prv = value & DCSR_PRV_MASK;
    let prv = if raw_prv == 2 {
        old & DCSR_PRV_MASK
    } else {
        raw_prv
    };
    let writable = DCSR_EBREAKM | DCSR_EBREAKS | DCSR_EBREAKU | DCSR_STEP;
    DCSR_DEBUGVER | cause | (value & writable) | prv
}

pub(crate) fn valid_dcsr(value: u64) -> bool {
    value
        & !(DCSR_DEBUGVER
            | DCSR_EBREAKM
            | DCSR_EBREAKS
            | DCSR_EBREAKU
            | DCSR_CAUSE_MASK
            | DCSR_STEP
            | DCSR_PRV_MASK)
        == 0
        && value & DCSR_PRV_MASK != 2
}

pub(crate) fn valid_trigger(trigger: &Trigger) -> bool {
    let kind = trigger.kind();
    let tdata1_ok = match kind {
        TYPE_DISABLED => trigger.tdata1 == TYPE_DISABLED << TYPE_SHIFT,
        TYPE_MCONTROL6 => trigger.tdata1 == sanitize_mcontrol6(trigger.tdata1),
        TYPE_ICOUNT => trigger.tdata1 == sanitize_icount(trigger.tdata1),
        TYPE_ITRIGGER | TYPE_ETRIGGER => {
            trigger.tdata1 == sanitize_i_e_trigger(trigger.tdata1, kind)
        }
        _ => false,
    };
    tdata1_ok && trigger.tdata3 == sanitize_textra(trigger.tdata3)
}

fn mode_enabled(type_fields: u64, mode: Privilege) -> bool {
    match mode {
        Privilege::User => type_fields & (1 << 3) != 0,
        Privilege::Supervisor => type_fields & (1 << 4) != 0,
        Privilege::Machine => type_fields & (1 << 6) != 0,
    }
}

fn icount_mode_enabled(tdata1: u64, mode: Privilege) -> bool {
    match mode {
        Privilege::User => tdata1 & ICOUNT_U != 0,
        Privilege::Supervisor => tdata1 & ICOUNT_S != 0,
        Privilege::Machine => tdata1 & ICOUNT_M != 0,
    }
}

fn irq_exc_mode_enabled(tdata1: u64, mode: Privilege) -> bool {
    match mode {
        Privilege::User => tdata1 & IRQ_EXC_U != 0,
        Privilege::Supervisor => tdata1 & IRQ_EXC_S != 0,
        Privilege::Machine => tdata1 & IRQ_EXC_M != 0,
    }
}

fn size_code_for_mem(width: u32) -> u64 {
    match width {
        1 => 1,
        2 => 2,
        4 => 3,
        8 => 5,
        16 => 6,
        _ => 0,
    }
}

fn size_matches(size: u64, code: u64) -> bool {
    size == 0 || (code != 0 && size == code)
}

fn masked_value(value: u64, width: u32) -> u64 {
    match width {
        1 => value & 0xff,
        2 => value & 0xffff,
        4 => value & 0xffff_ffff,
        _ => value,
    }
}

fn napot_value_match(tdata2: u64, compare: u64) -> bool {
    let ls_zero = (!tdata2).trailing_zeros();
    if ls_zero == 64 || ls_zero >= MASKSIZE6 {
        return false;
    }
    let mask = (1u64 << (ls_zero + 1)) - 1;
    (compare & !mask) == (tdata2 & !mask)
}

fn mcontrol6_compare_match(match_kind: u64, tdata2: u64, compare: u64) -> bool {
    if match_kind == 1 {
        napot_value_match(tdata2, compare)
    } else {
        compare == tdata2
    }
}

impl State {
    /// True when architecture (m)context/scontext textra filters accept this trigger.
    fn trigger_context_matches(&self, tdata3: u64) -> bool {
        let mhselect = (tdata3 >> 48) & 0b111;
        if mhselect == 4 {
            let mhvalue = (tdata3 >> 51) & 0x1fff;
            if (self.debug.mcontext & 0x1fff) != mhvalue {
                return false;
            }
        }
        let sselect = tdata3 & 0b11;
        if sselect == 1 {
            let svalue = (tdata3 >> 2) & 0xffff_ffff;
            let sbytemask = (tdata3 >> 36) & 0xf;
            let mut mask = 0xffff_ffffu64;
            for byte in 0..4 {
                if sbytemask & (1 << byte) != 0 {
                    mask &= !(0xffu64 << (8 * byte));
                }
            }
            if ((self.debug.scontext & 0xffff_ffff) ^ svalue) & mask != 0 {
                return false;
            }
        }
        true
    }

    /// Native-trigger staleness gate (Debug Spec 5.1.4 option 1): action=0 triggers do not
    /// match or fire in M-mode while `mstatus.MIE` is 0; Debug Mode never fires triggers.
    fn triggers_allowed(&self, mode: Privilege) -> bool {
        if !self.profile.contains(Extension::Sdtrig) || self.debug.debug_mode {
            return false;
        }
        mode != Privilege::Machine || self.mstatus & MSTATUS_MIE != 0
    }

    fn read_context_csr(&self, addr: CsrAddr) -> Result<u64, CsrError> {
        match addr {
            SCONTEXT | MSCONTEXT => Ok(self.debug.scontext),
            MCONTEXT => Ok(self.debug.mcontext),
            _ => Err(CsrError::Unknown(addr)),
        }
    }

    fn write_context_csr(&mut self, addr: CsrAddr, value: u64) -> Result<(), CsrError> {
        match addr {
            SCONTEXT | MSCONTEXT => self.debug.scontext = value & 0xffff_ffff,
            MCONTEXT => self.debug.mcontext = value & 0x1fff,
            _ => return Err(CsrError::Unknown(addr)),
        }
        Ok(())
    }

    pub(crate) fn read_debug_csr(&self, addr: CsrAddr) -> Result<u64, CsrError> {
        let value = match addr {
            SCONTEXT | MSCONTEXT | MCONTEXT => self.read_context_csr(addr)?,
            TSELECT => self.debug.tselect,
            TDATA1 | TDATA2 | TDATA3 => {
                let trigger = &self.debug.triggers[self.debug.tselect as usize];
                match addr {
                    TDATA1 => trigger.tdata1,
                    TDATA2 => trigger.tdata2,
                    TDATA3 => trigger.tdata3,
                    _ => unreachable!(),
                }
            }
            TINFO => TINFO_VALUE,
            DCSR => self.debug.dcsr,
            DPC => self.debug.dpc,
            DSCRATCH0 => self.debug.dscratch[0],
            DSCRATCH1 => self.debug.dscratch[1],
            _ => return Err(CsrError::Unknown(addr)),
        };
        Ok(value)
    }

    pub(crate) fn write_debug_csr(&mut self, addr: CsrAddr, value: u64) -> Result<(), CsrError> {
        match addr {
            SCONTEXT | MSCONTEXT | MCONTEXT => {
                self.write_context_csr(addr, value)?;
            }
            TSELECT => {
                if value < NUM_TRIGGERS as u64 {
                    self.debug.tselect = value;
                }
            }
            TINFO => { /* read-only info register: writes have no effect */ }
            TDATA1 => {
                let idx = self.debug.tselect as usize;
                let kind = (value >> TYPE_SHIFT) & 0xf;
                let sanitized = match kind {
                    TYPE_MCONTROL6 => sanitize_mcontrol6(value),
                    TYPE_ICOUNT => sanitize_icount(value),
                    TYPE_ITRIGGER => sanitize_i_e_trigger(value, TYPE_ITRIGGER),
                    TYPE_ETRIGGER => sanitize_i_e_trigger(value, TYPE_ETRIGGER),
                    TYPE_DISABLED => TYPE_DISABLED << TYPE_SHIFT,
                    _ => TYPE_DISABLED << TYPE_SHIFT,
                };
                self.debug.triggers[idx].tdata1 = sanitized;
                if kind == TYPE_MCONTROL6 {
                    let match_kind = (sanitized & MCONTROL6_MATCH_MASK) >> 7;
                    if match_kind == 1 && self.debug.triggers[idx].tdata2 & 0xfff == 0xfff {
                        self.debug.triggers[idx].tdata2 &= !(1 << (MASKSIZE6 - 1));
                    }
                }
                if !self.debug.debug_mode {
                    self.debug.icount_write_suppressed = true;
                }
            }
            TDATA2 => {
                let idx = self.debug.tselect as usize;
                let kind = self.debug.triggers[idx].kind();
                if kind != TYPE_ICOUNT {
                    self.debug.triggers[idx].tdata2 = value;
                    if kind == TYPE_MCONTROL6 {
                        let match_kind =
                            (self.debug.triggers[idx].tdata1 & MCONTROL6_MATCH_MASK) >> 7;
                        if match_kind == 1 && value & 0xfff == 0xfff {
                            self.debug.triggers[idx].tdata2 &= !(1 << (MASKSIZE6 - 1));
                        }
                    }
                }
            }
            TDATA3 => {
                let idx = self.debug.tselect as usize;
                self.debug.triggers[idx].tdata3 = sanitize_textra(value);
            }
            DCSR => {
                self.debug.dcsr = sanitize_dcsr(self.debug.dcsr, value);
            }
            DPC => {
                self.debug.dpc = value & self.epc_mask;
            }
            DSCRATCH0 => self.debug.dscratch[0] = value,
            DSCRATCH1 => self.debug.dscratch[1] = value,
            _ => return Err(CsrError::Unknown(addr)),
        }
        Ok(())
    }

    /// Set bits for every mcontrol6 trigger matching an execution fetch. Returns the
    /// breakpoint tval (`pc`) when any trigger fired; `hit0` is set for each match.
    pub(crate) fn trigger_exec(&mut self, pc: u64, bits: u32, len: u8) -> Option<u64> {
        let mode = self.mode;
        if !self.triggers_allowed(mode) {
            return None;
        }
        let size_code = match len {
            2 => 2,
            4 => 3,
            _ => 0,
        };
        let mut fired = false;
        for idx in 0..NUM_TRIGGERS {
            let trigger = &self.debug.triggers[idx];
            if trigger.kind() != TYPE_MCONTROL6 || trigger.tdata1 & MCONTROL6_EXEC == 0 {
                continue;
            }
            if !mode_enabled(trigger.tdata1, mode) || !self.trigger_context_matches(trigger.tdata3)
            {
                continue;
            }
            let size = (trigger.tdata1 >> 16) & 0b111;
            if !size_matches(size, size_code) {
                continue;
            }
            let select = trigger.tdata1 & MCONTROL6_SELECT != 0;
            let compare = if select { u64::from(bits) } else { pc };
            let match_kind = (trigger.tdata1 & MCONTROL6_MATCH_MASK) >> 7;
            if mcontrol6_compare_match(match_kind, trigger.tdata2, compare) {
                self.debug.triggers[idx].tdata1 |= MCONTROL6_HIT0;
                fired = true;
            }
        }
        fired.then_some(pc)
    }

    /// Match mcontrol6 address/data triggers for a load or store. `value` is None for the
    /// pre-access address pass of a load; data triggers skip until the value is known.
    #[inline]
    pub(crate) fn trigger_memory(
        &mut self,
        kind: TriggerMemoryKind,
        va: u64,
        width: u32,
        value: Option<u64>,
        pc: u64,
    ) -> Option<u64> {
        if !self.profile.contains(Extension::Sdtrig) {
            return None;
        }
        let mode = self.mode;
        if !self.triggers_allowed(mode) {
            return None;
        }
        let access_mask = match kind {
            TriggerMemoryKind::Load => MCONTROL6_LOAD,
            TriggerMemoryKind::Store => MCONTROL6_STORE,
        };
        if self
            .debug
            .triggers
            .iter()
            .all(|trigger| trigger.kind() != TYPE_MCONTROL6 || trigger.tdata1 & access_mask == 0)
        {
            return None;
        }
        let access_bit = match kind {
            TriggerMemoryKind::Load => MCONTROL6_LOAD,
            TriggerMemoryKind::Store => MCONTROL6_STORE,
        };
        let size_code = size_code_for_mem(width);
        let mut fired = false;
        for idx in 0..NUM_TRIGGERS {
            let trigger = &self.debug.triggers[idx];
            if trigger.kind() != TYPE_MCONTROL6 || trigger.tdata1 & access_bit == 0 {
                continue;
            }
            if !mode_enabled(trigger.tdata1, mode) || !self.trigger_context_matches(trigger.tdata3)
            {
                continue;
            }
            let size = (trigger.tdata1 >> 16) & 0b111;
            if !size_matches(size, size_code) {
                continue;
            }
            let select = trigger.tdata1 & MCONTROL6_SELECT != 0;
            let compare = if select {
                match value {
                    Some(v) if width <= 8 => masked_value(v, width),
                    _ => continue,
                }
            } else {
                va
            };
            let match_kind = (trigger.tdata1 & MCONTROL6_MATCH_MASK) >> 7;
            if mcontrol6_compare_match(match_kind, trigger.tdata2, compare) {
                self.debug.triggers[idx].tdata1 |= MCONTROL6_HIT0;
                fired = true;
            }
        }
        let _ = pc;
        fired.then_some(va)
    }

    /// Fire icount triggers whose `pending` bit is set, just before the next instruction
    /// in an enabled mode. Returns tval 0 when one or more fired.
    pub(crate) fn trigger_pending_icount(&mut self, pc: u64) -> Option<u64> {
        let _ = pc;
        if !self.triggers_allowed(self.mode) {
            return None;
        }
        let mode = self.mode;
        let mut fired = false;
        for idx in 0..NUM_TRIGGERS {
            let trigger = &self.debug.triggers[idx];
            if trigger.kind() != TYPE_ICOUNT
                || trigger.tdata1 & ICOUNT_PENDING == 0
                || !icount_mode_enabled(trigger.tdata1, mode)
                || !self.trigger_context_matches(trigger.tdata3)
            {
                continue;
            }
            self.debug.triggers[idx].tdata1 =
                (self.debug.triggers[idx].tdata1 & !ICOUNT_PENDING) | ICOUNT_HIT;
            fired = true;
        }
        fired.then_some(0u64)
    }

    /// Update icount triggers after one instruction retired or trapped in `exec_mode`.
    pub(crate) fn trigger_icount_event(&mut self, exec_mode: Privilege) {
        if !self.profile.contains(Extension::Sdtrig) || self.debug.debug_mode {
            return;
        }
        if std::mem::take(&mut self.debug.icount_write_suppressed) {
            return;
        }
        if exec_mode == Privilege::Machine && self.mstatus & MSTATUS_MIE == 0 {
            return;
        }
        for idx in 0..NUM_TRIGGERS {
            let trigger = &self.debug.triggers[idx];
            if trigger.kind() != TYPE_ICOUNT
                || !icount_mode_enabled(trigger.tdata1, exec_mode)
                || !self.trigger_context_matches(trigger.tdata3)
            {
                continue;
            }
            let count = (trigger.tdata1 & ICOUNT_COUNT_MASK) >> ICOUNT_COUNT_SHIFT;
            if count > 1 {
                let next = count - 1;
                self.debug.triggers[idx].tdata1 = (self.debug.triggers[idx].tdata1
                    & !ICOUNT_COUNT_MASK)
                    | (next << ICOUNT_COUNT_SHIFT);
            } else if count == 1 {
                self.debug.triggers[idx].tdata1 =
                    (self.debug.triggers[idx].tdata1 & !ICOUNT_COUNT_MASK & !ICOUNT_HIT)
                        | ICOUNT_PENDING;
            }
        }
    }

    /// Evaluate etrigger (exception) and itrigger (interrupt) after a trap has been entered.
    /// M-mode-handled traps are suppressed (native-trigger staleness solution option 1), and
    /// `hcause` is matched against `tdata2`; matching sets the trigger `hit` bit.
    pub(crate) fn trigger_trap(
        &mut self,
        source_mode: Privilege,
        target_mode: Privilege,
        cause: u64,
        interrupt: bool,
    ) -> bool {
        if !self.profile.contains(Extension::Sdtrig) || self.debug.debug_mode {
            return false;
        }
        if target_mode == Privilege::Machine || cause >= 64 {
            return false;
        }
        let kind = if interrupt {
            TYPE_ITRIGGER
        } else {
            TYPE_ETRIGGER
        };
        let mut fired = false;
        for idx in 0..NUM_TRIGGERS {
            let trigger = &self.debug.triggers[idx];
            if trigger.kind() != kind
                || !irq_exc_mode_enabled(trigger.tdata1, source_mode)
                || trigger.tdata2 & (1u64 << cause) == 0
                || !self.trigger_context_matches(trigger.tdata3)
            {
                continue;
            }
            self.debug.triggers[idx].tdata1 |= TRIGGER_HIT58;
            fired = true;
        }
        fired
    }

    pub(crate) fn debug_csr_blocked(&self, addr: CsrAddr) -> bool {
        matches!(addr, DCSR | DPC | DSCRATCH0 | DSCRATCH1) && !self.debug.debug_mode
    }

    pub(crate) fn debug_ebreak_enabled(&self, mode: Privilege) -> bool {
        if !self.profile.contains(Extension::Sdext) {
            return false;
        }
        let bit = match mode {
            Privilege::User => DCSR_EBREAKU,
            Privilege::Supervisor => DCSR_EBREAKS,
            Privilege::Machine => DCSR_EBREAKM,
        };
        self.debug.dcsr & bit != 0
    }

    pub(crate) fn enter_debug_ebreak(&mut self, pc: u64, len: u8) {
        self.enter_debug_common(1, pc.wrapping_add(u64::from(len)), self.mode);
    }

    /// External Debug Module seam: halt at the current pc with the supplied cause (3
    /// haltreq, 5 resethaltreq, 6 group, 7 other).
    pub fn debug_halt(&mut self, cause: u64) {
        if !self.profile.contains(Extension::Sdext) {
            return;
        }
        self.enter_debug_common(cause & 0b111, self.pc & self.epc_mask, self.mode);
    }

    fn enter_debug_common(&mut self, cause: u64, dpc: u64, prv: Privilege) {
        self.debug.debug_mode = true;
        self.debug.dpc = dpc & self.epc_mask;
        self.debug.dcsr = (self.debug.dcsr & !DCSR_CAUSE_MASK & !DCSR_PRV_MASK)
            | ((cause & 0b111) << 6)
            | u64::from(prv.bits() & 0b11);
        self.reservation = None;
    }

    pub(crate) fn enter_debug_step(&mut self, next_pc: u64) {
        let mode = self.mode;
        self.enter_debug_common(4, next_pc, mode);
    }

    /// Resume from Debug Mode through the DM seam: pc=dpc, privilege=dcsr.prv, v=0,
    /// MPRV cleared for lower privilege (Sdext 4.1.8).
    pub fn debug_resume(&mut self) -> bool {
        if !self.debug.debug_mode {
            return false;
        }
        let prv = Privilege::from_bits((self.debug.dcsr & DCSR_PRV_MASK) as u8)
            .unwrap_or(Privilege::Machine);
        self.mode = prv;
        self.virtual_enabled = false;
        self.pc = self.debug.dpc & self.epc_mask;
        if prv != Privilege::Machine {
            self.mstatus &= !crate::csr::MSTATUS_MPRV;
        }
        self.debug.debug_mode = false;
        self.reservation = None;
        true
    }

    #[inline]
    pub(crate) fn debug_mode(&self) -> bool {
        self.debug.debug_mode
    }

    #[inline]
    pub(crate) fn dcsr_step(&self) -> bool {
        self.profile.contains(Extension::Sdext) && self.debug.dcsr & DCSR_STEP != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use ir::event::MemoryAttrs;
    use isa::{Profile, Reg};

    use crate::bus::{Bus, BusError};
    use crate::csr::{MSTATUS_MPRV, MSTATUS_SIE};
    use crate::{Hart, StepOutcome};
    use isa::csr::{MTVEC, STVEC};

    const NOP: u32 = 0x0000_0013;
    const ECALL: u32 = 0x0000_0073;
    const EBREAK: u32 = 0x0010_0073;
    const LW_X5_0_X1: u32 = 0x0000_a283;
    const SW_X6_0_X1: u32 = 0x0060_a023;

    fn profile() -> Profile {
        Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sdtrig_sdext()
    }

    fn base_profile() -> Profile {
        Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs()
    }

    struct TestBus {
        code: Vec<u32>,
        mem: BTreeMap<u64, u8>,
        reads: usize,
        writes: usize,
    }

    impl TestBus {
        fn new(code: &[u32]) -> Self {
            Self {
                code: code.to_vec(),
                mem: BTreeMap::new(),
                reads: 0,
                writes: 0,
            }
        }

        fn data_base() -> u64 {
            0x8000_1000
        }

        fn put_bytes(&mut self, addr: u64, bytes: &[u8]) {
            for (i, b) in bytes.iter().enumerate() {
                self.mem.insert(addr + i as u64, *b);
            }
        }
    }

    impl Bus for TestBus {
        fn fetch_half(&mut self, pc: u64) -> Result<u16, BusError> {
            let idx = ((pc.wrapping_sub(0x8000_0000)) / 4) as usize;
            let word = *self.code.get(idx).ok_or(BusError::Unmapped(pc))?;
            Ok(if pc & 2 == 0 {
                word as u16
            } else {
                (word >> 16) as u16
            })
        }

        fn read(&mut self, addr: u64, width: u32) -> Result<u64, BusError> {
            let base = Self::data_base();
            if !(base..base + 0x1000).contains(&addr) || addr + u64::from(width) > base + 0x1000 {
                return Err(BusError::Unmapped(addr));
            }
            self.reads += 1;
            let mut value = 0u64;
            for i in 0..width {
                let b = *self.mem.get(&(addr + u64::from(i))).unwrap_or(&0);
                value |= u64::from(b) << (8 * i);
            }
            Ok(value)
        }

        fn write(&mut self, addr: u64, width: u32, value: u64) -> Result<(), BusError> {
            let base = Self::data_base();
            if !(base..base + 0x1000).contains(&addr) || addr + u64::from(width) > base + 0x1000 {
                return Err(BusError::Unmapped(addr));
            }
            self.writes += 1;
            for i in 0..width {
                self.mem
                    .insert(addr + u64::from(i), ((value >> (8 * i)) & 0xff) as u8);
            }
            Ok(())
        }

        fn memory_attrs(&self, _addr: u64) -> MemoryAttrs {
            MemoryAttrs::ram()
        }
    }

    fn hart_with_code(code: &[u32]) -> (Hart, TestBus) {
        (Hart::new(0x8000_0000, profile()), TestBus::new(code))
    }

    fn write_mcontract6(h: &mut Hart, tdata1: u64, tdata2: u64) {
        h.state.csr_write(TSELECT, 0).unwrap();
        h.state.csr_write(TDATA2, tdata2).unwrap();
        h.state.csr_write(TDATA1, tdata1).unwrap();
    }

    fn allow_supervisor_pmp(h: &mut Hart) {
        h.state.pmp.addr_write(0, (0x8000_0000u64 >> 2) | 0x1ff);
        h.state.pmp.cfg_write(0, 0x1f);
    }

    #[test]
    fn csr_gating_warl_and_debug_register_access() {
        let base = Hart::new(0x8000_0000, base_profile());
        assert!(base.state.csr_read(TSELECT).is_err());
        assert!(base.state.csr_read(TINFO).is_err());
        assert!(base.state.csr_read(DCSR).is_err());
        assert!(base.state.csr_read(SCONTEXT).is_err());

        let mut h = Hart::new(0x8000_0000, profile());
        assert_eq!(h.state.csr_read(TSELECT).unwrap(), 0);
        assert_eq!(h.state.csr_read(TINFO).unwrap(), TINFO_VALUE);
        // tinfo writes have no effect (not an illegal write).
        h.state.csr_write(TINFO, 0xffff_ffff).unwrap();
        assert_eq!(h.state.csr_read(TINFO).unwrap(), TINFO_VALUE);
        // tselect WARL ignores out-of-range indices.
        h.state.csr_write(TSELECT, 7).unwrap();
        assert_eq!(h.state.csr_read(TSELECT).unwrap(), 7);
        h.state.csr_write(TSELECT, 8).unwrap();
        assert_eq!(h.state.csr_read(TSELECT).unwrap(), 7);
        h.state.csr_write(TSELECT, 0).unwrap();

        // tcontrol is not implemented in the subset: illegal/unknown.
        assert!(h.state.csr_read(CsrAddr(0x7a5)).is_err());

        // Unsupported/reserved trigger types legalize to disabled (type 15).
        h.state.csr_write(TDATA1, 0).unwrap();
        assert_eq!(
            h.state.csr_read(TDATA1).unwrap() >> TYPE_SHIFT,
            TYPE_DISABLED
        );
        h.state.csr_write(TDATA1, 2 << TYPE_SHIFT | 1).unwrap();
        assert_eq!(
            h.state.csr_read(TDATA1).unwrap() >> TYPE_SHIFT,
            TYPE_DISABLED
        );
        h.state.csr_write(TDATA1, 7 << TYPE_SHIFT | 1).unwrap();
        assert_eq!(
            h.state.csr_read(TDATA1).unwrap() >> TYPE_SHIFT,
            TYPE_DISABLED
        );
        h.state.csr_write(TDATA1, 0).unwrap();

        // mcontrol6 reserved fields legalize: dmode/action/chain/vs/vu/uncertainen/hit1
        // clear, match 2 or size 7 normalize to 0, legal control bits survive.
        let raw = (TYPE_MCONTROL6 << TYPE_SHIFT)
            | (1 << 59)
            | (1 << 25)
            | (1 << 24)
            | (1 << 23)
            | (1 << 5)
            | (7 << 16)
            | (0xa << 12)
            | (1 << 11)
            | (2 << 7)
            | (1 << 6)
            | (1 << 4)
            | (1 << 3)
            | (1 << 2)
            | (1 << 1)
            | 1;
        h.state.csr_write(TDATA1, raw).unwrap();
        let read = h.state.csr_read(TDATA1).unwrap();
        assert_eq!(read >> TYPE_SHIFT, TYPE_MCONTROL6);
        assert_eq!(read & (1 << 59), 0, "dmode forced 0");
        assert_eq!(read & (0xa << 12), 0, "action other than 0 excluded");
        assert_eq!(read & (1 << 11), 0, "chain excluded");
        assert_eq!(read & (1 << 23), 0);
        assert_eq!(read & (1 << 24), 0);
        assert_eq!(read & (1 << 25), 0);
        assert_eq!(read & (1 << 5), 0);
        assert_eq!((read >> 16) & 0b111, 0, "size 7 normalized");
        assert_eq!((read >> 7) & 0xf, 0, "match 2 normalized");
        assert_ne!(read & MCONTROL6_LOAD, 0);
        assert_ne!(read & MCONTROL6_STORE, 0);
        assert_ne!(read & MCONTROL6_EXEC, 0);
        assert_ne!(read & MCONTROL6_U, 0);
        assert_ne!(read & MCONTROL6_S, 0);
        assert_ne!(read & MCONTROL6_M, 0);

        // Context CSRs: S-mode can touch scontext/mscontext but not mcontext/tselect.
        h.state.mode = Privilege::Supervisor;
        h.state.csr_write(SCONTEXT, u64::MAX).unwrap();
        assert_eq!(h.state.csr_read(SCONTEXT).unwrap(), 0xffff_ffff);
        h.state.csr_write(MSCONTEXT, 0x1234_5678).unwrap();
        assert_eq!(h.state.csr_read(SCONTEXT).unwrap(), 0x1234_5678);
        assert!(h.state.csr_read(MCONTEXT).is_err());
        assert!(h.state.csr_read(TSELECT).is_err());
        h.state.mode = Privilege::User;
        assert!(h.state.csr_read(SCONTEXT).is_err());
        h.state.mode = Privilege::Machine;
        h.state.csr_write(MCONTEXT, u64::MAX).unwrap();
        assert_eq!(h.state.csr_read(MCONTEXT).unwrap(), 0x1fff);

        // Core debug CSRs require Debug Mode; the DM seam enters/leaves it.
        assert!(h.state.csr_read(DCSR).is_err());
        assert!(h.debug_csr_write(DCSR, 0).is_err());
        h.state.pc = 0x8000_0040;
        h.state.mode = Privilege::Machine;
        h.state.mstatus |= MSTATUS_MPRV;
        h.debug_halt(3);
        assert!(h.in_debug_mode());
        assert_eq!(h.step(&mut TestBus::new(&[])), StepOutcome::Halted);
        let dcsr = h.debug_csr_read(DCSR).unwrap();
        assert_eq!(dcsr & DCSR_DEBUGVER, DCSR_DEBUGVER);
        assert_eq!((dcsr >> 6) & 0b111, 3);
        assert_eq!(dcsr & DCSR_PRV_MASK, 3);
        assert_eq!(h.debug_csr_read(DPC).unwrap(), 0x8000_0040);
        // Reserved prv=2 write keeps the old legal value; debugver stays 4.
        h.debug_csr_write(DCSR, 2).unwrap();
        assert_eq!(h.debug_csr_read(DCSR).unwrap() & DCSR_PRV_MASK, 3);
        assert_eq!(
            h.debug_csr_read(DCSR).unwrap() & DCSR_DEBUGVER,
            DCSR_DEBUGVER
        );
        // Lower privilege resume clears MPRV; dpc is aligned to IALIGN.
        h.debug_csr_write(DCSR, 1).unwrap();
        h.debug_csr_write(DPC, 0x8000_0041).unwrap();
        assert_eq!(h.debug_csr_read(DPC).unwrap(), 0x8000_0040);
        assert!(h.debug_resume());
        assert!(!h.in_debug_mode());
        assert_eq!(h.state.pc(), 0x8000_0040);
        assert_eq!(h.state.mode, Privilege::Supervisor);
        assert_eq!(h.state.mstatus & MSTATUS_MPRV, 0);
    }

    #[test]
    fn mcontrol6_execute_priority_and_reentrancy_gate() {
        // Illegal word below the entry trigger: execute address breakpoint has priority
        // over the illegal-instruction exception (Debug Spec Table 2).
        let (mut h, mut bus) = hart_with_code(&[0]);
        h.state.mstatus |= MSTATUS_MIE;
        h.state.csr_write(MTVEC, 0x8000_0100).unwrap();
        write_mcontract6(
            &mut h,
            (TYPE_MCONTROL6 << TYPE_SHIFT) | MCONTROL6_M | MCONTROL6_EXEC,
            0x8000_0000,
        );
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.csr_read(isa::csr::MCAUSE).unwrap(), 3);
        assert_eq!(h.state.csr_read(isa::csr::MEPC).unwrap(), 0x8000_0000);
        assert_eq!(h.state.csr_read(isa::csr::MTVAL).unwrap(), 0x8000_0000);
        assert_eq!(h.state.pc(), 0x8000_0100);
        assert_ne!(h.state.csr_read(TDATA1).unwrap() & MCONTROL6_HIT0, 0);

        // Staleness option 1: with mstatus.MIE=0, action=0 triggers do not match in M-mode.
        let (mut h, mut bus) = hart_with_code(&[0]);
        h.state.mstatus &= !MSTATUS_MIE;
        h.state.csr_write(MTVEC, 0x8000_0100).unwrap();
        write_mcontract6(
            &mut h,
            (TYPE_MCONTROL6 << TYPE_SHIFT) | MCONTROL6_M | MCONTROL6_EXEC,
            0x8000_0000,
        );
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.csr_read(isa::csr::MCAUSE).unwrap(), 2);
        assert_eq!(h.state.csr_read(TDATA1).unwrap() & MCONTROL6_HIT0, 0);

        // Address/data select and size on execute: 32-bit nop at 0x80000004 matches pc;
        // data select compares the opcode bits; 16-bit size rejects a 32-bit instruction.
        let (mut h, mut bus) = hart_with_code(&[0, NOP]);
        h.state.pc = 0x8000_0004;
        h.state.mstatus |= MSTATUS_MIE;
        h.state.csr_write(MTVEC, 0x8000_0100).unwrap();
        write_mcontract6(
            &mut h,
            (TYPE_MCONTROL6 << TYPE_SHIFT) | MCONTROL6_M | MCONTROL6_EXEC | MCONTROL6_SELECT,
            u64::from(NOP),
        );
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.csr_read(isa::csr::MCAUSE).unwrap(), 3);

        let (mut h, mut bus) = hart_with_code(&[0, NOP]);
        h.state.pc = 0x8000_0004;
        h.state.mstatus |= MSTATUS_MIE;
        h.state.csr_write(MTVEC, 0x8000_0100).unwrap();
        write_mcontract6(
            &mut h,
            (TYPE_MCONTROL6 << TYPE_SHIFT) | MCONTROL6_M | MCONTROL6_EXEC | (1 << 16),
            0x8000_0004,
        );
        assert_eq!(h.step(&mut bus), StepOutcome::Retired);
        assert_eq!(h.state.pc(), 0x8000_0008);
        assert_eq!(h.state.csr_read(TDATA1).unwrap() & MCONTROL6_HIT0, 0);
    }

    #[test]
    fn mcontrol6_load_store_match_data_size_filter_and_context() {
        let data = TestBus::data_base();
        // lw x5,0(x1): address match preempts the bus read and register write.
        let (mut h, mut bus) = hart_with_code(&[LW_X5_0_X1]);
        h.write_register(Reg::X(1), data);
        h.write_register(Reg::X(5), 0x77);
        h.state.mstatus |= MSTATUS_MIE;
        h.state.csr_write(MTVEC, 0x8000_0100).unwrap();
        write_mcontract6(
            &mut h,
            (TYPE_MCONTROL6 << TYPE_SHIFT) | MCONTROL6_M | MCONTROL6_LOAD | (3 << 16),
            data,
        );
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.csr_read(isa::csr::MCAUSE).unwrap(), 3);
        assert_eq!(h.state.csr_read(isa::csr::MTVAL).unwrap(), data);
        assert_eq!(h.state.csr_read(isa::csr::MEPC).unwrap(), 0x8000_0000);
        assert_eq!(bus.reads, 0);
        assert_eq!(h.state.read_x(Reg::X(5)), 0x77);
        assert_ne!(h.state.csr_read(TDATA1).unwrap() & MCONTROL6_HIT0, 0);

        // Size filter: a 16-bit trigger ignores a 32-bit lw; execution retires normally.
        let (mut h, mut bus) = hart_with_code(&[LW_X5_0_X1]);
        h.write_register(Reg::X(1), data);
        h.state.mstatus |= MSTATUS_MIE;
        h.state.csr_write(MTVEC, 0x8000_0100).unwrap();
        bus.put_bytes(data, &[0x78, 0x56, 0x34, 0x12]);
        write_mcontract6(
            &mut h,
            (TYPE_MCONTROL6 << TYPE_SHIFT) | MCONTROL6_M | MCONTROL6_LOAD | (2 << 16),
            data,
        );
        assert_eq!(h.step(&mut bus), StepOutcome::Retired);
        assert_eq!(h.state.read_x(Reg::X(5)), 0x1234_5678);
        assert_eq!(bus.reads, 1);

        // Load data trigger (select=1): compare the loaded value, trap before rd writeback.
        let (mut h, mut bus) = hart_with_code(&[LW_X5_0_X1]);
        h.write_register(Reg::X(1), data);
        h.write_register(Reg::X(5), 0x77);
        bus.put_bytes(data, &0x1234_5678u32.to_le_bytes());
        h.state.mstatus |= MSTATUS_MIE;
        h.state.csr_write(MTVEC, 0x8000_0100).unwrap();
        write_mcontract6(
            &mut h,
            (TYPE_MCONTROL6 << TYPE_SHIFT) | MCONTROL6_M | MCONTROL6_LOAD | MCONTROL6_SELECT,
            u64::from(0x1234_5678u32),
        );
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.csr_read(isa::csr::MCAUSE).unwrap(), 3);
        assert_eq!(h.state.read_x(Reg::X(5)), 0x77);
        assert_ne!(h.state.csr_read(TDATA1).unwrap() & MCONTROL6_HIT0, 0);

        // Store data trigger: trap before the write reaches the bus.
        let (mut h, mut bus) = hart_with_code(&[SW_X6_0_X1]);
        h.write_register(Reg::X(1), data);
        h.write_register(Reg::X(6), 0xa5a5);
        h.state.mstatus |= MSTATUS_MIE;
        h.state.csr_write(MTVEC, 0x8000_0100).unwrap();
        write_mcontract6(
            &mut h,
            (TYPE_MCONTROL6 << TYPE_SHIFT) | MCONTROL6_M | MCONTROL6_STORE | MCONTROL6_SELECT,
            0xa5a5,
        );
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(bus.writes, 0);
        assert_eq!(h.state.csr_read(isa::csr::MTVAL).unwrap(), data);

        // Context filter: mcontext must match mhvalue with mhselect=4.
        let (mut h, mut bus) = hart_with_code(&[LW_X5_0_X1]);
        h.write_register(Reg::X(1), data);
        h.state.mstatus |= MSTATUS_MIE;
        h.state.csr_write(MTVEC, 0x8000_0100).unwrap();
        h.state.csr_write(MCONTEXT, 5).unwrap();
        h.state.csr_write(TSELECT, 0).unwrap();
        h.state
            .csr_write(TDATA3, (5u64 << 51) | (4u64 << 48))
            .unwrap();
        write_mcontract6(
            &mut h,
            (TYPE_MCONTROL6 << TYPE_SHIFT) | MCONTROL6_M | MCONTROL6_LOAD,
            data,
        );
        // write_mcontract6 rewrote tselect=0/tdata2/tdata1 but kept tdata3.
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.csr_read(isa::csr::MCAUSE).unwrap(), 3);

        let (mut h, mut bus) = hart_with_code(&[LW_X5_0_X1]);
        h.write_register(Reg::X(1), data);
        h.state.mstatus |= MSTATUS_MIE;
        h.state.csr_write(MTVEC, 0x8000_0100).unwrap();
        h.state.csr_write(MCONTEXT, 6).unwrap();
        h.state
            .csr_write(TDATA3, (5u64 << 51) | (4u64 << 48))
            .unwrap();
        write_mcontract6(
            &mut h,
            (TYPE_MCONTROL6 << TYPE_SHIFT) | MCONTROL6_M | MCONTROL6_LOAD,
            data,
        );
        assert_eq!(h.step(&mut bus), StepOutcome::Retired);

        // Context filter scontext sselect=1 with sbytemask ignoring byte 0.
        let (mut h, mut bus) = hart_with_code(&[LW_X5_0_X1]);
        h.write_register(Reg::X(1), data);
        h.state.mstatus |= MSTATUS_MIE;
        h.state.csr_write(MTVEC, 0x8000_0100).unwrap();
        h.state.csr_write(SCONTEXT, 0x0000_00ff).unwrap();
        // sselect=1, svalue=0x000000aa, sbytemask bit0 ignores byte 0: match.
        h.state
            .csr_write(TDATA3, 1 | (0xaau64 << 2) | (1u64 << 36))
            .unwrap();
        write_mcontract6(
            &mut h,
            (TYPE_MCONTROL6 << TYPE_SHIFT) | MCONTROL6_M | MCONTROL6_LOAD,
            data,
        );
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);

        // Privilege filter mismatch (trigger only enabled in S while in M-mode).
        let (mut h, mut bus) = hart_with_code(&[LW_X5_0_X1]);
        h.write_register(Reg::X(1), data);
        h.state.mstatus |= MSTATUS_MIE;
        h.state.csr_write(MTVEC, 0x8000_0100).unwrap();
        write_mcontract6(
            &mut h,
            (TYPE_MCONTROL6 << TYPE_SHIFT) | MCONTROL6_S | MCONTROL6_LOAD,
            data,
        );
        assert_eq!(h.step(&mut bus), StepOutcome::Retired);
    }

    #[test]
    fn mcontrol6_napot_and_maskmax_discovery() {
        let data = TestBus::data_base();
        // NAPOT 8-byte range: tdata2 low bits 011 -> 2^(2+1)=8 bytes.
        let base = data + 0x10;
        let napot = base | 0b011;
        let (mut h, mut bus) = hart_with_code(&[LW_X5_0_X1]);
        h.write_register(Reg::X(1), data + 0x14);
        h.state.mstatus |= MSTATUS_MIE;
        h.state.csr_write(MTVEC, 0x8000_0100).unwrap();
        write_mcontract6(
            &mut h,
            (TYPE_MCONTROL6 << TYPE_SHIFT) | MCONTROL6_M | MCONTROL6_LOAD | (1 << 7),
            napot,
        );
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.csr_read(isa::csr::MCAUSE).unwrap(), 3);

        // maskmax6=12 discovery: with match=1, writing all ones clears bit 11, so reading
        // tdata2 gives 63-11+1? The most significant zero is bit 11, maskmax6=12.
        let mut h = Hart::new(0x8000_0000, profile());
        h.state.csr_write(TSELECT, 0).unwrap();
        h.state
            .csr_write(
                TDATA1,
                (TYPE_MCONTROL6 << TYPE_SHIFT) | MCONTROL6_M | MCONTROL6_LOAD | (1 << 7),
            )
            .unwrap();
        h.state.csr_write(TDATA2, u64::MAX).unwrap();
        let readback = h.state.csr_read(TDATA2).unwrap();
        assert_eq!(readback, !(1u64 << (MASKSIZE6 - 1)));
        assert_eq!(readback.leading_zeros(), 0);
        // The most-significant zero bit of the readback is bit 11 (maskmax6 = 12).
        let msb_zero = 63 - (!readback).leading_zeros() as u64;
        assert_eq!(msb_zero, 11);
    }

    #[test]
    fn icount_count_pending_hit_and_write_suppression() {
        let (mut h, mut bus) = hart_with_code(&[NOP, NOP, NOP]);
        h.state.mstatus |= MSTATUS_MIE;
        h.state.csr_write(MTVEC, 0x8000_0100).unwrap();
        h.state.csr_write(TSELECT, 0).unwrap();
        h.state
            .csr_write(TDATA1, (TYPE_ICOUNT << TYPE_SHIFT) | ICOUNT_M | (2 << 10))
            .unwrap();
        // First instruction: count 2 -> 1, no pending.
        assert_eq!(h.step(&mut bus), StepOutcome::Retired);
        let t1 = h.state.csr_read(TDATA1).unwrap();
        assert_eq!((t1 & ICOUNT_COUNT_MASK) >> 10, 1);
        assert_eq!(t1 & ICOUNT_PENDING, 0);
        // Second instruction: count 1 -> 0 and pending set.
        assert_eq!(h.step(&mut bus), StepOutcome::Retired);
        let t1 = h.state.csr_read(TDATA1).unwrap();
        assert_eq!((t1 & ICOUNT_COUNT_MASK) >> 10, 0);
        assert_ne!(t1 & ICOUNT_PENDING, 0);
        // Next step: pending fires before instruction fetch (epc=next pc, tval=0, hit set).
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.csr_read(isa::csr::MCAUSE).unwrap(), 3);
        assert_eq!(h.state.csr_read(isa::csr::MEPC).unwrap(), 0x8000_0008);
        assert_eq!(h.state.csr_read(isa::csr::MTVAL).unwrap(), 0);
        let t1 = h.state.csr_read(TDATA1).unwrap();
        assert_eq!(t1 & ICOUNT_PENDING, 0);
        assert_ne!(t1 & ICOUNT_HIT, 0);
        assert_eq!(h.state.pc(), 0x8000_0100);

        // MIE=0 suppresses icount matching in M-mode (staleness option 1).
        let (mut h, mut bus) = hart_with_code(&[NOP]);
        h.state.mstatus &= !MSTATUS_MIE;
        h.state.csr_write(TSELECT, 0).unwrap();
        h.state
            .csr_write(TDATA1, (TYPE_ICOUNT << TYPE_SHIFT) | ICOUNT_M | (1 << 10))
            .unwrap();
        assert_eq!(h.step(&mut bus), StepOutcome::Retired);
        let t1 = h.state.csr_read(TDATA1).unwrap();
        assert_eq!((t1 & ICOUNT_COUNT_MASK) >> 10, 1);
        assert_eq!(t1 & ICOUNT_PENDING, 0);

        // Context filter blocks icount decrement when mcontext mismatches.
        let (mut h, mut bus) = hart_with_code(&[NOP]);
        h.state.mstatus |= MSTATUS_MIE;
        h.state.csr_write(MCONTEXT, 9).unwrap();
        h.state
            .csr_write(TDATA3, (1u64 << 51) | (4u64 << 48))
            .unwrap();
        h.state.csr_write(TSELECT, 0).unwrap();
        h.state
            .csr_write(TDATA1, (TYPE_ICOUNT << TYPE_SHIFT) | ICOUNT_M | (1 << 10))
            .unwrap();
        assert_eq!(h.step(&mut bus), StepOutcome::Retired);
        let t1 = h.state.csr_read(TDATA1).unwrap();
        assert_eq!((t1 & ICOUNT_COUNT_MASK) >> 10, 1);

        // A guest CSR write to tdata1 suppresses the post-step decrement for that step.
        // csrw tdata1, x5 encodes csrrw x0, 0x7a1, x5.
        let csrw_tdata1 = (0x7a1u32 << 20) | (5 << 15) | (1 << 12) | 0x73;
        let (mut h, mut bus) = hart_with_code(&[csrw_tdata1, NOP]);
        h.state.mstatus |= MSTATUS_MIE;
        h.write_register(Reg::X(5), 0xdead_beef);
        h.state.csr_write(TSELECT, 0).unwrap();
        h.state
            .csr_write(TDATA1, (TYPE_ICOUNT << TYPE_SHIFT) | ICOUNT_M | (1 << 10))
            .unwrap();
        assert_eq!(h.step(&mut bus), StepOutcome::Retired);
        // Writing 0xdead_beef gives type 13 (unsupported) -> disabled (type 15), and no
        // icount update runs on that instruction.
        let t1 = h.state.csr_read(TDATA1).unwrap();
        assert_eq!(t1 >> TYPE_SHIFT, TYPE_DISABLED);
        assert_eq!(h.state.csr_read(TDATA1).unwrap() & ICOUNT_PENDING, 0);
    }

    #[test]
    fn itrigger_and_etrigger_fire_after_s_or_delegated_trap_only() {
        // etrigger on illegal instruction (cause 2) delegated to S; the breakpoint trap
        // from the S handler lands in M, tval=0, epc=handler entry, hit bit 58 set.
        let (mut h, mut bus) = hart_with_code(&[0]);
        allow_supervisor_pmp(&mut h);
        h.state.csr_write(isa::csr::MEDELEG, 1 << 2).unwrap();
        h.state.csr_write(STVEC, 0x8000_0040).unwrap();
        h.state.csr_write(MTVEC, 0x8000_0080).unwrap();
        h.state.csr_write(TSELECT, 0).unwrap();
        h.state.csr_write(TDATA2, 1 << 2).unwrap();
        h.state
            .csr_write(TDATA1, (TYPE_ETRIGGER << TYPE_SHIFT) | IRQ_EXC_S)
            .unwrap();
        h.state.debug.icount_write_suppressed = false;
        h.state.mode = Privilege::Supervisor;
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.csr_read(isa::csr::MCAUSE).unwrap(), 3);
        assert_eq!(h.state.csr_read(isa::csr::MEPC).unwrap(), 0x8000_0040);
        assert_eq!(h.state.csr_read(isa::csr::MTVAL).unwrap(), 0);
        assert_eq!(h.state.pc(), 0x8000_0080);
        assert_ne!(h.state.csr_read(TDATA1).unwrap() & TRIGGER_HIT58, 0);

        // etrigger handled in M-mode is suppressed (staleness option 1): original illegal
        // trap wins and the trigger hit stays clear.
        let (mut h, mut bus) = hart_with_code(&[0]);
        h.state.mstatus |= MSTATUS_MIE;
        h.state.csr_write(MTVEC, 0x8000_0080).unwrap();
        h.state.csr_write(TSELECT, 0).unwrap();
        h.state.csr_write(TDATA2, 1 << 2).unwrap();
        h.state
            .csr_write(TDATA1, (TYPE_ETRIGGER << TYPE_SHIFT) | IRQ_EXC_M)
            .unwrap();
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.csr_read(isa::csr::MCAUSE).unwrap(), 2);
        assert_eq!(h.state.csr_read(TDATA1).unwrap() & TRIGGER_HIT58, 0);

        // itrigger on supervisor software interrupt (code 1) delegated to S.
        let (mut h, mut bus) = hart_with_code(&[NOP]);
        h.state.csr_write(STVEC, 0x8000_0040).unwrap();
        h.state.csr_write(MTVEC, 0x8000_0080).unwrap();
        h.state.csr_write(isa::csr::MIDELEG, 1 << 1).unwrap();
        h.state.csr_write(isa::csr::MIE, 1 << 1).unwrap();
        h.state.csr_write(TSELECT, 0).unwrap();
        h.state.csr_write(TDATA2, 1 << 1).unwrap();
        h.state
            .csr_write(TDATA1, (TYPE_ITRIGGER << TYPE_SHIFT) | IRQ_EXC_S)
            .unwrap();
        h.state.debug.icount_write_suppressed = false;
        h.state.mode = Privilege::Supervisor;
        h.state.mstatus |= MSTATUS_SIE;
        h.state.mip_sw |= 1 << 1;
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.csr_read(isa::csr::MCAUSE).unwrap(), 3);
        assert_eq!(h.state.csr_read(isa::csr::MEPC).unwrap(), 0x8000_0040);
        assert_eq!(h.state.csr_read(isa::csr::MTVAL).unwrap(), 0);
        assert_eq!(h.state.pc(), 0x8000_0080);
        assert_ne!(h.state.csr_read(TDATA1).unwrap() & TRIGGER_HIT58, 0);
    }

    #[test]
    fn sdext_step_reentry_trap_and_ebreak_priority() {
        // Step one instruction: retire, then re-enter Debug Mode with cause 4 and dpc=next.
        let (mut h, mut bus) = hart_with_code(&[0x0050_0093, NOP]); // addi x1,x0,5; nop
        h.debug_halt(3);
        h.debug_csr_write(DPC, 0x8000_0000).unwrap();
        h.debug_csr_write(DCSR, 3 | DCSR_STEP).unwrap();
        assert!(h.debug_resume());
        assert_eq!(h.step(&mut bus), StepOutcome::Retired);
        assert!(h.in_debug_mode());
        assert_eq!(h.state.read_x(Reg::X(1)), 5);
        assert_eq!((h.debug_csr_read(DCSR).unwrap() >> 6) & 0b111, 4);
        assert_eq!(h.debug_csr_read(DPC).unwrap(), 0x8000_0004);
        assert_eq!(h.state.pc(), 0x8000_0004);
        assert_eq!(h.step(&mut bus), StepOutcome::Halted);

        // Step into a trap: ecall updates mepc/mcause and Debug Mode re-enters at the
        // trap handler pc (the handler instruction is not executed), cause 4.
        let (mut h, mut bus) = hart_with_code(&[ECALL, NOP]);
        h.state.csr_write(MTVEC, 0x8000_0100).unwrap();
        h.debug_halt(3);
        h.debug_csr_write(DPC, 0x8000_0000).unwrap();
        h.debug_csr_write(DCSR, 3 | DCSR_STEP).unwrap();
        assert!(h.debug_resume());
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.csr_read(isa::csr::MCAUSE).unwrap(), 11);
        assert_eq!(h.state.csr_read(isa::csr::MEPC).unwrap(), 0x8000_0000);
        assert!(h.in_debug_mode());
        assert_eq!((h.debug_csr_read(DCSR).unwrap() >> 6) & 0b111, 4);
        assert_eq!(h.debug_csr_read(DPC).unwrap(), 0x8000_0100);
        assert_eq!(h.state.pc(), 0x8000_0100);

        // EBREAK with ebreakm=1 enters Debug Mode with cause 1 (priority over step),
        // dpc = pc+4, and does not update trap CSRs.
        let (mut h, mut bus) = hart_with_code(&[EBREAK, NOP]);
        h.state.csr_write(MTVEC, 0x8000_0100).unwrap();
        h.state.csr_write(isa::csr::MEPC, 0x1234).unwrap();
        h.state.csr_write(isa::csr::MCAUSE, 0x5678).unwrap();
        h.debug_halt(3);
        h.debug_csr_write(DPC, 0x8000_0000).unwrap();
        h.debug_csr_write(DCSR, 3 | DCSR_STEP | DCSR_EBREAKM)
            .unwrap();
        assert!(h.debug_resume());
        assert_eq!(h.step(&mut bus), StepOutcome::Halted);
        assert!(h.in_debug_mode());
        assert_eq!((h.debug_csr_read(DCSR).unwrap() >> 6) & 0b111, 1);
        assert_eq!(h.debug_csr_read(DPC).unwrap(), 0x8000_0004);
        assert_eq!(h.state.csr_read(isa::csr::MEPC).unwrap(), 0x1234);
        assert_eq!(h.state.csr_read(isa::csr::MCAUSE).unwrap(), 0x5678);

        // Without ebreakm, EBREAK remains an ordinary breakpoint exception.
        let (mut h, mut bus) = hart_with_code(&[EBREAK]);
        h.state.csr_write(MTVEC, 0x8000_0100).unwrap();
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.csr_read(isa::csr::MCAUSE).unwrap(), 3);
        assert!(!h.in_debug_mode());

        // dscratch0/1 storage and DPU alignment under C (IALIGN=16).
        h.debug_halt(3);
        h.debug_csr_write(DSCRATCH0, 0x1122).unwrap();
        h.debug_csr_write(DSCRATCH1, 0x3344).unwrap();
        assert_eq!(h.debug_csr_read(DSCRATCH0).unwrap(), 0x1122);
        assert_eq!(h.debug_csr_read(DSCRATCH1).unwrap(), 0x3344);
    }

    #[test]
    fn debug_checkpoint_roundtrip_and_tamper_rejection() {
        let mut h = Hart::new(0x8000_0000, profile());
        h.state.csr_write(TSELECT, 3).unwrap();
        h.state.csr_write(MCONTEXT, 0x1abc).unwrap();
        h.state.csr_write(SCONTEXT, 0x89ab_cdef).unwrap();
        h.state.csr_write(TDATA2, 0x8000_1000).unwrap();
        h.state
            .csr_write(
                TDATA1,
                (TYPE_MCONTROL6 << TYPE_SHIFT) | MCONTROL6_M | MCONTROL6_LOAD,
            )
            .unwrap();
        h.state
            .csr_write(TDATA3, (5u64 << 51) | (4u64 << 48))
            .unwrap();
        h.state.pc = 0x8000_0100;
        h.state.debug.icount_write_suppressed = false;
        h.debug_halt(3);
        h.debug_csr_write(DPC, 0x8000_0200).unwrap();
        h.debug_csr_write(DSCRATCH0, 0x55).unwrap();
        let mut bytes = Vec::new();
        h.state.encode_checkpoint(&mut bytes);
        assert_eq!(bytes.len(), 1226 + 27 * 8 + 1 + 4 * 8);
        let back = State::decode_checkpoint(&bytes, profile(), 0).unwrap();
        assert_eq!(back.debug, h.state.debug);
        assert_eq!(back.pc, h.state.pc);
        // Base-profile payload length is unchanged (no debug section).
        let base = Hart::new(0x8000_0000, base_profile());
        let mut base_bytes = Vec::new();
        base.state.encode_checkpoint(&mut base_bytes);
        assert_eq!(base_bytes.len(), 1226);
        // Tampering the debug section fails closed with a named error.
        let mut bad = bytes.clone();
        let tselect_off = 1226;
        bad[tselect_off] = 8;
        assert_eq!(
            State::decode_checkpoint(&bad, profile(), 0),
            Err(crate::StateError::InvalidDebugState("tselect"))
        );
        let mut bad = bytes.clone();
        let mode_off = 1226 + 27 * 8;
        bad[mode_off] = 2;
        assert_eq!(
            State::decode_checkpoint(&bad, profile(), 0),
            Err(crate::StateError::InvalidDebugModeTag(2))
        );
        let mut bad = bytes.clone();
        // First trigger tdata1 starts after tselect/mcontext/scontext (3 u64); all zero
        // means type 0, which is not a valid stored trigger (disabled must be type 15).
        let trigger_off = 1226 + 3 * 8;
        for i in 0..8 {
            bad[trigger_off + i] = 0;
        }
        assert_eq!(
            State::decode_checkpoint(&bad, profile(), 0),
            Err(crate::StateError::InvalidDebugState("trigger"))
        );
        // Reserved dcsr bits fail closed.
        let mut bad = bytes.clone();
        bad[mode_off + 1 + 7] |= 0x80;
        assert_eq!(
            State::decode_checkpoint(&bad, profile(), 0),
            Err(crate::StateError::InvalidDebugState("dcsr"))
        );
    }
}
