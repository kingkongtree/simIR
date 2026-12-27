// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed observation events: commit, memory access, and trap.
//!
//! A hart emits these events to an optional observer (trace, timing, coverage/GDB).
//! Timing is a read-only consumer: events never feed back into architectural state. Each
//! event belongs to one hart step identified by `seq`; a step emits Fetch and data access
//! events followed by exactly one Commit or Trap event. A Commit always has its successful
//! Fetch access; a failed fetch becomes a Trap without an access event. Domain fields are
//! carried for trace/coverage consumers and are not interpreted by the timing model.
//!
//! `AccessEvent.addr` is the effective (virtual) address of the architectural access;
//! `attrs` come from the translated physical region. MPRV data accesses carry the effective
//! privilege in `domain`, while fetch/commit use the real architectural mode. `TrapEvent`
//! records the architectural cause/tval/epc and the target handler pc in `next_pc`; delegated
//! traps to S therefore show `next_pc = stvec`. An asynchronous interrupt is a `Trap` event
//! with the interrupt bit set in `cause` and no fetch event; there is no separate variant.

use isa::{Instruction, Privilege, RawInsn};

use crate::effects::Effects;

/// Attributes of the memory region targeted by an access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryAttrs {
    pub cacheable: bool,
    pub shareable: bool,
    pub device: bool,
    pub secure: bool,
}

impl MemoryAttrs {
    /// Ordinary cacheable RAM.
    pub const fn ram() -> Self {
        Self {
            cacheable: true,
            shareable: false,
            device: false,
            secure: false,
        }
    }

    /// Device/MMIO memory: observable side effects, never cacheable.
    pub const fn device() -> Self {
        Self {
            cacheable: false,
            shareable: false,
            device: true,
            secure: false,
        }
    }

    pub const fn cacheable(self) -> bool {
        self.cacheable
    }
}

/// Kind of a successful bus access observed by a hart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccessKind {
    Fetch,
    Load,
    Store,
}

impl AccessKind {
    pub const fn is_fetch(self) -> bool {
        matches!(self, AccessKind::Fetch)
    }

    pub const fn is_write(self) -> bool {
        matches!(self, AccessKind::Store)
    }
}

/// Execution-domain family. CPU harts emit Hart events; accelerator domains (for example
/// the `rvv-fp`-independent NPU domain) reuse the same typed event envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DomainKind {
    Hart,
    Accelerator,
}

/// Identity/security context of an event. Hart events keep `asid`/`vmid`/`dma_id` `None`;
/// accelerator events carry `kind = Accelerator`, `privilege = None` and `dma_id = Some(id)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DomainTag {
    pub kind: DomainKind,
    pub privilege: Option<Privilege>,
    pub asid: Option<u16>,
    pub vmid: Option<u16>,
    pub dma_id: Option<u16>,
}

impl DomainTag {
    /// A hart domain with the given privilege and no translation/DMA contexts.
    pub const fn hart(privilege: Privilege) -> Self {
        Self {
            kind: DomainKind::Hart,
            privilege: Some(privilege),
            asid: None,
            vmid: None,
            dma_id: None,
        }
    }

    /// An accelerator domain identified by a stable 16-bit DMA/instance id.
    pub const fn accelerator(dma_id: u16) -> Self {
        Self {
            kind: DomainKind::Accelerator,
            privilege: None,
            asid: None,
            vmid: None,
            dma_id: Some(dma_id),
        }
    }
}

/// Execution-domain contract: CPU harts identify the source of their timing/trace events
/// with a typed DomainTag; future accelerator domains would use the same trait.
pub trait ExecutionDomain {
    fn domain_tag(&self) -> DomainTag;
}

impl ExecutionDomain for DomainTag {
    fn domain_tag(&self) -> DomainTag {
        *self
    }
}

/// One successful fetch/load/store access. Failed accesses become traps and are not emitted
/// as access events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessEvent {
    pub seq: u64,
    pub pc: u64,
    pub kind: AccessKind,
    pub addr: u64,
    pub width: u32,
    pub value: Option<u64>,
    pub attrs: MemoryAttrs,
    pub domain: DomainTag,
}

/// One retired instruction.
///
/// The `*_rdata`/`rd_wdata` fields capture the architectural register values of the named
/// operands at retire: sources are sampled before execution (pre-state), `rd` after
/// execution (post-state). Values are the raw 64-bit register bits (`x` or `f` whichever
/// register the typed instruction operand names); they are 0 when the operand is absent or
/// `x0`. This is what makes a commit event a complete retire record for trace consumers
/// (RVFI-style renderers) without re-reading the final machine state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitEvent {
    pub seq: u64,
    pub pc: u64,
    pub instruction: Instruction,
    pub next_pc: u64,
    pub effects: Effects,
    pub domain: DomainTag,
    /// Pre-state value of the register named by `rs1` (0 when absent or `x0`).
    pub rs1_rdata: u64,
    /// Pre-state value of the register named by `rs2` (0 when absent or `x0`).
    pub rs2_rdata: u64,
    /// Pre-state value of the register named by `rs3` (0 when absent or `x0`).
    pub rs3_rdata: u64,
    /// Post-state value of the register named by `rd` (0 when absent or `x0`).
    pub rd_wdata: u64,
}

/// One trap entry. `cause` is the architectural mcause code (interrupt bit 63 set for an
/// asynchronous interrupt, which is emitted without a fetch event).
///
/// `insn` carries the raw instruction bits of the trapping instruction when they are known
/// (illegal instruction, privilege/FP legality, or an execute-time trap). It is `None` for
/// fetch faults and asynchronous interrupts, which have no decoded instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrapEvent {
    pub seq: u64,
    pub pc: u64,
    pub cause: u64,
    pub tval: u64,
    pub epc: u64,
    pub next_pc: u64,
    pub insn: Option<RawInsn>,
    pub domain: DomainTag,
}

/// Typed event envelope for observers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Access(AccessEvent),
    Commit(CommitEvent),
    Trap(TrapEvent),
}

impl Event {
    pub const fn seq(&self) -> u64 {
        match self {
            Event::Access(e) => e.seq,
            Event::Commit(e) => e.seq,
            Event::Trap(e) => e.seq,
        }
    }

    pub const fn domain(&self) -> DomainTag {
        match self {
            Event::Access(e) => e.domain,
            Event::Commit(e) => e.domain,
            Event::Trap(e) => e.domain,
        }
    }
}

/// Optional observer sink. Implementations must not mutate hart/machine state.
pub trait EventSink {
    fn on_event(&mut self, event: Event);
}

/// In-memory trace sink; used by tests and the CLI timing path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventTrace {
    events: Vec<Event>,
}

impl EventTrace {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn events(&self) -> &[Event] {
        &self.events
    }

    pub fn into_events(self) -> Vec<Event> {
        self.events
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn commits(&self) -> impl Iterator<Item = &CommitEvent> + '_ {
        self.events.iter().filter_map(|event| match event {
            Event::Commit(commit) => Some(commit),
            _ => None,
        })
    }
}

impl EventSink for EventTrace {
    fn on_event(&mut self, event: Event) {
        self.events.push(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_attrs_constructors() {
        let ram = MemoryAttrs::ram();
        assert!(ram.cacheable && !ram.device);
        let device = MemoryAttrs::device();
        assert!(!device.cacheable && device.device);
    }

    #[test]
    fn domain_tag_hart_sets_privilege_and_kind() {
        let tag = DomainTag::hart(Privilege::Machine);
        assert_eq!(tag.kind, DomainKind::Hart);
        assert_eq!(tag.privilege, Some(Privilege::Machine));
        assert_eq!(tag.asid, None);
        assert_eq!(tag.vmid, None);
        assert_eq!(tag.dma_id, None);
    }

    #[test]
    fn domain_tag_exposes_the_execution_domain_contract() {
        let tag = DomainTag::hart(Privilege::Machine);
        let domain = tag.domain_tag();
        assert_eq!(domain.kind, DomainKind::Hart);
        assert_eq!(domain.privilege, Some(Privilege::Machine));
        let accel = DomainTag::accelerator(3);
        assert_eq!(accel.kind, DomainKind::Accelerator);
        assert_eq!(accel.privilege, None);
        assert_eq!(accel.dma_id, Some(3));
        assert_eq!(accel.domain_tag(), accel);
    }

    #[test]
    fn trace_collects_and_filters_commits() {
        let mut trace = EventTrace::new();
        assert!(trace.is_empty());
        let domain = DomainTag::hart(Privilege::Machine);
        let access = AccessEvent {
            seq: 0,
            pc: 0x1000,
            kind: AccessKind::Fetch,
            addr: 0x1000,
            width: 4,
            value: Some(0x0000_0013),
            attrs: MemoryAttrs::ram(),
            domain,
        };
        let commit = CommitEvent {
            seq: 0,
            pc: 0x1000,
            instruction: isa::decode(0x0000_0013).unwrap(),
            next_pc: 0x1004,
            effects: crate::effects(&isa::decode(0x0000_0013).unwrap()),
            domain,
            rs1_rdata: 0,
            rs2_rdata: 0,
            rs3_rdata: 0,
            rd_wdata: 0,
        };
        trace.on_event(Event::Access(access));
        trace.on_event(Event::Commit(commit));
        assert_eq!(trace.len(), 2);
        assert_eq!(trace.commits().count(), 1);
        assert_eq!(trace.events()[0].seq(), 0);
        assert_eq!(trace.events()[1].seq(), 0);
        assert!(AccessKind::Store.is_write());
        assert!(AccessKind::Fetch.is_fetch());
    }
}
