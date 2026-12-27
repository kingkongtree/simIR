// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Optional event observation for one hart step.
//!
//! An `Observation` is attached only when a caller asks for events (`Hart::step_observed`).
//! The plain `Hart::step` path carries an inactive observation: event construction is skipped,
//! so observation cannot change guest-visible behaviour. Timestamps/sequence numbers are
//! observational only and never enter architectural state or checkpoint data.

use ir::event::{
    AccessEvent, AccessKind, CommitEvent, DomainTag, Event, EventSink, MemoryAttrs, TrapEvent,
};
use isa::{Instruction, Privilege, RawInsn};

/// Register operands of one retired instruction: pre-state source values and the post-state
/// destination value. The caller captures them from architectural state around execution;
/// observation itself stays read-only.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CommitRegs {
    pub rs1_rdata: u64,
    pub rs2_rdata: u64,
    pub rs3_rdata: u64,
    pub rd_wdata: u64,
}

pub(crate) struct Observation<'a> {
    sink: Option<&'a mut dyn EventSink>,
    seq: u64,
    mode: Privilege,
}

impl<'a> Observation<'a> {
    pub(crate) fn inactive() -> Self {
        Self {
            sink: None,
            seq: 0,
            mode: Privilege::Machine,
        }
    }

    pub(crate) fn active(sink: &'a mut dyn EventSink, seq: u64, mode: Privilege) -> Self {
        Self {
            sink: Some(sink),
            seq,
            mode,
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.sink.is_some()
    }

    fn emit(&mut self, event: Event) {
        if let Some(sink) = self.sink.as_deref_mut() {
            sink.on_event(event);
        }
    }

    pub(crate) fn access(
        &mut self,
        pc: u64,
        kind: AccessKind,
        addr: u64,
        width: u32,
        value: Option<u64>,
        attrs: MemoryAttrs,
    ) {
        self.access_as(pc, kind, addr, width, value, attrs, self.mode);
    }

    /// Data accesses under MPRV carry the effective privilege (MPP) in their domain tag;
    /// fetch and commit always use the real architectural mode. `addr` is the effective
    /// (virtual) address and `attrs` reflect the translated physical region.
    #[allow(clippy::too_many_arguments)] // event schema fields are explicit
    pub(crate) fn access_as(
        &mut self,
        pc: u64,
        kind: AccessKind,
        addr: u64,
        width: u32,
        value: Option<u64>,
        attrs: MemoryAttrs,
        mode: Privilege,
    ) {
        if !self.is_active() {
            return;
        }
        self.emit(Event::Access(AccessEvent {
            seq: self.seq,
            pc,
            kind,
            addr,
            width,
            value,
            attrs,
            domain: DomainTag::hart(mode),
        }));
    }

    pub(crate) fn commit(
        &mut self,
        pc: u64,
        instruction: &Instruction,
        next_pc: u64,
        regs: CommitRegs,
        effects: ir::Effects,
    ) {
        if !self.is_active() {
            return;
        }
        self.emit(Event::Commit(CommitEvent {
            seq: self.seq,
            pc,
            instruction: instruction.clone(),
            next_pc,
            effects,
            domain: DomainTag::hart(self.mode),
            rs1_rdata: regs.rs1_rdata,
            rs2_rdata: regs.rs2_rdata,
            rs3_rdata: regs.rs3_rdata,
            rd_wdata: regs.rd_wdata,
        }));
    }

    pub(crate) fn trap(
        &mut self,
        pc: u64,
        cause: u64,
        tval: u64,
        epc: u64,
        next_pc: u64,
        insn: Option<RawInsn>,
    ) {
        if !self.is_active() {
            return;
        }
        self.emit(Event::Trap(TrapEvent {
            seq: self.seq,
            pc,
            cause,
            tval,
            epc,
            next_pc,
            insn,
            domain: DomainTag::hart(self.mode),
        }));
    }
}
