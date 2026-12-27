// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Trace export renderers: an RVFI-style retired-instruction trace and a readable
//! event-text dump.
//!
//! Both renderers are pure text over the typed `EventTrace`. Text is render-only and never
//! parsed back; the typed IR/event schema stays the source of truth. Output is deterministic
//! for a fixed trace: events are emitted in `seq` order and fields are fixed-order.
//!
//! # RVFI-style trace
//!
//! `render_rvfi` emits one `rvfi_valid=1` record per retired commit, following the
//! riscv-formal RVFI field conventions ([RVFI]): per-retire source register values are the
//! pre-state values captured in the commit event, `rd` is the post-state value, memory
//! masks are low-lane byte enables with `rvfi_mem_addr` pointing at the accessed LSB (the
//! non-`RISCV_FORMAL_ALIGNED_MEM` convention), no-register operands report address/data 0,
//! and compressed instructions keep the 16-bit word zero-extended to 4 hex digits.
//!
//! Trap handling follows RVFI's `rvfi_trap=1` record convention with these simIR
//! extensions:
//! - synchronous traps emit a record with `rvfi_trap=1`, the trapping instruction bits when
//!   known (`rvfi_insn=0x00000000` for fetch faults with no decoded instruction), the fault
//!   PC as `rvfi_pc_rdata`, the handler target as `rvfi_pc_wdata` and zero register/memory
//!   fields; a leading `; trap ...` comment carries `cause`/`tval` (which RVFI has no
//!   standard field for);
//! - asynchronous interrupts have no instruction: a leading `; interrupt ...` comment is
//!   emitted instead of a record, and the next commit (first instruction of the handler)
//!   carries `rvfi_intr=1` (as does the first commit after any trap);
//! - `rvfi_order` is a gapless monotonic record index over every emitted record (commits
//!   and synchronous trap records).
//!
//! Known deviations from the RVFI wire format: `rvfi_mem_addr` is the effective (virtual)
//! address from the access event and translated physical attributes are not emitted;
//! `rvfi_mem_fault*` is not emitted (a faulting access is a `rvfi_trap=1` record with zero
//! memory fields and `; trap` cause/tval comment); `rvfi_halt` is always 0; CSR read/write
//! masks are not emitted; the proposed FP extension fields (`rvfi_frs*`/`rvfi_frd_*`) are
//! emitted from captured FP register bits; `rvfi_mode` uses U=0/S=1/M=3 and `rvfi_ixl=2`
//! (RV64).
//!
//! [RVFI]: https://yosyshq.readthedocs.io/projects/riscv-formal/en/latest/rvfi.html

use std::fmt::Write as _;

use ir::event::{AccessKind, DomainKind, DomainTag, Event, EventTrace};
use isa::{Privilege, RawInsn, Reg};

/// Byte-enable mask for a memory access of the given width (little-endian low lanes; the
/// address points at the accessed LSB).
fn byte_mask(width: u32) -> u64 {
    if width == 0 {
        return 0;
    }
    (1u64 << width) - 1
}

/// Instruction word as RVFI prints it: the compressed 16-bit word stays 16 bits wide,
/// 32-bit instructions are 8 hex digits.
fn insn_hex(raw: &RawInsn) -> String {
    if raw.len == 2 {
        format!("0x{:04x}", raw.bits)
    } else {
        format!("0x{:08x}", raw.bits)
    }
}

fn mode_bits(domain: DomainTag) -> u8 {
    match domain.privilege {
        Some(Privilege::User) => 0,
        Some(Privilege::Supervisor) => 1,
        Some(Privilege::Machine) => 3,
        None => 0,
    }
}

/// One source/destination operand split into RVFI's integer channel and the proposed FP
/// extension channel. Absent operands and `x0` report address/data 0.
struct Operand {
    x_addr: u8,
    x_data: u64,
    f_addr: u8,
    f_valid: u8,
    f_data: u64,
}

impl Operand {
    fn split(reg: Option<Reg>, value: u64) -> Self {
        match reg {
            Some(Reg::X(i)) => Self {
                x_addr: i,
                x_data: if i == 0 { 0 } else { value },
                f_addr: 0,
                f_valid: 0,
                f_data: 0,
            },
            Some(Reg::F(i)) => Self {
                x_addr: 0,
                x_data: 0,
                f_addr: i,
                f_valid: 1,
                f_data: value,
            },
            None => Self {
                x_addr: 0,
                x_data: 0,
                f_addr: 0,
                f_valid: 0,
                f_data: 0,
            },
        }
    }
}

/// Memory access observed since the last record, attached to the following commit.
#[derive(Clone, Copy, Default)]
struct PendingMem {
    present: bool,
    addr: u64,
    width: u32,
    rdata: u64,
    wdata: u64,
    is_store: bool,
}

struct Record {
    insn: String,
    pc_rdata: u64,
    pc_wdata: u64,
    rs1: Operand,
    rs2: Operand,
    rs3: Operand,
    rd: Operand,
    mem: PendingMem,
    trap: u8,
    intr: u8,
    mode: u8,
}

fn write_record(out: &mut String, order: u64, record: &Record) {
    let (mem_addr, mem_rmask, mem_wmask, mem_rdata, mem_wdata) = if record.mem.present {
        let mask = byte_mask(record.mem.width);
        if record.mem.is_store {
            (record.mem.addr, 0, mask, 0, record.mem.wdata)
        } else {
            (record.mem.addr, mask, 0, record.mem.rdata, 0)
        }
    } else {
        (0, 0, 0, 0, 0)
    };
    let _ = writeln!(
        out,
        "rvfi_valid=1 rvfi_order={order} rvfi_insn={} rvfi_trap={} rvfi_halt=0 rvfi_intr={} \
         rvfi_mode={} rvfi_ixl=2 rvfi_pc_rdata=0x{:x} rvfi_pc_wdata=0x{:x} \
         rvfi_rs1_addr={} rvfi_rs1_rdata=0x{:x} rvfi_rs2_addr={} rvfi_rs2_rdata=0x{:x} \
         rvfi_rd_addr={} rvfi_rd_wdata=0x{:x} \
         rvfi_mem_addr=0x{mem_addr:x} rvfi_mem_rmask=0x{mem_rmask:x} rvfi_mem_wmask=0x{mem_wmask:x} \
         rvfi_mem_rdata=0x{mem_rdata:x} rvfi_mem_wdata=0x{mem_wdata:x} \
         rvfi_frs1_addr={} rvfi_frs1_rvalid={} rvfi_frs1_rdata=0x{:x} \
         rvfi_frs2_addr={} rvfi_frs2_rvalid={} rvfi_frs2_rdata=0x{:x} \
         rvfi_frs3_addr={} rvfi_frs3_rvalid={} rvfi_frs3_rdata=0x{:x} \
         rvfi_frd_addr={} rvfi_frd_wvalid={} rvfi_frd_wdata=0x{:x}",
        record.insn,
        record.trap,
        record.intr,
        record.mode,
        record.pc_rdata,
        record.pc_wdata,
        record.rs1.x_addr,
        record.rs1.x_data,
        record.rs2.x_addr,
        record.rs2.x_data,
        record.rd.x_addr,
        record.rd.x_data,
        record.rs1.f_addr,
        record.rs1.f_valid,
        record.rs1.f_data,
        record.rs2.f_addr,
        record.rs2.f_valid,
        record.rs2.f_data,
        record.rs3.f_addr,
        record.rs3.f_valid,
        record.rs3.f_data,
        record.rd.f_addr,
        record.rd.f_valid,
        record.rd.f_data,
    );
}

fn zero_operand() -> Operand {
    Operand::split(None, 0)
}

fn domain_suffix(domain: DomainTag) -> String {
    match domain.kind {
        DomainKind::Hart => String::new(),
        DomainKind::Accelerator => format!(" domain=accel:{}", domain.dma_id.unwrap_or(0)),
    }
}

/// Render the full event stream as readable text: one line per event, in `seq` order.
/// Presentation only; deterministic. Hart events keep their historical format; accelerator
/// events carry an explicit `domain=accel:<id>` marker.
pub fn render_events(trace: &EventTrace) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "; simIR event trace v1 (render only; never parsed)");
    for event in trace.events() {
        match event {
            Event::Access(access) => {
                let kind = match access.kind {
                    AccessKind::Fetch => "fetch",
                    AccessKind::Load => "load",
                    AccessKind::Store => "store",
                };
                let value = access
                    .value
                    .map(|v| format!(" value=0x{v:x}"))
                    .unwrap_or_default();
                let _ = writeln!(
                    out,
                    "seq={}{} {kind} pc=0x{:x} addr=0x{:x} width={}{}",
                    access.seq,
                    domain_suffix(access.domain),
                    access.pc,
                    access.addr,
                    access.width,
                    value
                );
            }
            Event::Commit(commit) => {
                let _ = writeln!(
                    out,
                    "seq={}{} commit pc=0x{:x} next=0x{:x} insn=0x{:08x}",
                    commit.seq,
                    domain_suffix(commit.domain),
                    commit.pc,
                    commit.next_pc,
                    commit.instruction.raw.bits
                );
            }
            Event::Trap(trap) => {
                let _ = writeln!(
                    out,
                    "seq={}{} trap pc=0x{:x} cause={} tval=0x{:x} epc=0x{:x} next=0x{:x}",
                    trap.seq,
                    domain_suffix(trap.domain),
                    trap.pc,
                    trap.cause,
                    trap.tval,
                    trap.epc,
                    trap.next_pc
                );
            }
        }
    }
    out
}

/// Render the event stream in RVFI-style text form. See the module documentation for the
/// record schema and the documented deviations from the RVFI wire format.
pub fn render_rvfi(trace: &EventTrace) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "; simIR rvfi-style trace v1 (render only; rvfi_* fields; ;-lines are simIR notes)"
    );

    let mut order: u64 = 0;
    let mut pending_mem = PendingMem::default();
    let mut pending_intr = false;

    for event in trace.events() {
        // RVFI is a hart retire trace; accelerator-domain events are skipped so CPU RVFI
        // output is identical whether or not an accelerator shares the event stream.
        if event.domain().kind != DomainKind::Hart {
            continue;
        }
        match event {
            Event::Access(access) => match access.kind {
                AccessKind::Fetch => {}
                AccessKind::Load => {
                    pending_mem = PendingMem {
                        present: true,
                        addr: access.addr,
                        width: access.width,
                        rdata: access.value.unwrap_or(0),
                        wdata: 0,
                        is_store: false,
                    };
                }
                AccessKind::Store => {
                    pending_mem = PendingMem {
                        present: true,
                        addr: access.addr,
                        width: access.width,
                        rdata: 0,
                        wdata: access.value.unwrap_or(0),
                        is_store: true,
                    };
                }
            },
            Event::Commit(commit) => {
                let insn = &commit.instruction;
                let record = Record {
                    insn: insn_hex(&insn.raw),
                    pc_rdata: commit.pc,
                    pc_wdata: commit.next_pc,
                    rs1: Operand::split(insn.rs1, commit.rs1_rdata),
                    rs2: Operand::split(insn.rs2, commit.rs2_rdata),
                    rs3: Operand::split(insn.rs3, commit.rs3_rdata),
                    rd: Operand::split(insn.rd, commit.rd_wdata),
                    mem: pending_mem,
                    trap: 0,
                    intr: u8::from(pending_intr),
                    mode: mode_bits(commit.domain),
                };
                write_record(&mut out, order, &record);
                order += 1;
                pending_mem = PendingMem::default();
                pending_intr = false;
            }
            Event::Trap(trap) => {
                pending_mem = PendingMem::default();
                let is_interrupt = (trap.cause >> 63) & 1 == 1;
                if is_interrupt {
                    // No instruction: an interrupt is noted as a comment and marks the next
                    // commit (first handler instruction) with rvfi_intr=1.
                    let _ = writeln!(
                        out,
                        "; interrupt seq={} cause=0x{:x} epc=0x{:x} tgt=0x{:x}",
                        trap.seq, trap.cause, trap.epc, trap.next_pc
                    );
                    pending_intr = true;
                } else {
                    let _ = writeln!(
                        out,
                        "; trap seq={} cause=0x{:x} tval=0x{:x} epc=0x{:x} tgt=0x{:x}",
                        trap.seq, trap.cause, trap.tval, trap.epc, trap.next_pc
                    );
                    let insn = trap
                        .insn
                        .map(|raw| insn_hex(&raw))
                        .unwrap_or_else(|| "0x00000000".to_string());
                    let record = Record {
                        insn,
                        pc_rdata: trap.epc,
                        pc_wdata: trap.next_pc,
                        rs1: zero_operand(),
                        rs2: zero_operand(),
                        rs3: zero_operand(),
                        rd: zero_operand(),
                        mem: PendingMem::default(),
                        trap: 1,
                        intr: 0,
                        mode: mode_bits(trap.domain),
                    };
                    write_record(&mut out, order, &record);
                    order += 1;
                    pending_intr = true;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ir::event::{AccessEvent, CommitEvent, EventSink, MemoryAttrs, TrapEvent};
    use isa::decode;

    fn domain() -> DomainTag {
        DomainTag::hart(Privilege::Machine)
    }

    fn fetch(seq: u64, pc: u64) -> Event {
        Event::Access(AccessEvent {
            seq,
            pc,
            kind: AccessKind::Fetch,
            addr: pc,
            width: 4,
            value: Some(0x0000_0013),
            attrs: MemoryAttrs::ram(),
            domain: domain(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn commit(
        seq: u64,
        pc: u64,
        raw: u32,
        next_pc: u64,
        rs1: u64,
        rs2: u64,
        rs3: u64,
        rd: u64,
    ) -> Event {
        let insn = decode(raw).expect("decode instruction");
        Event::Commit(CommitEvent {
            seq,
            pc,
            instruction: insn,
            next_pc,
            effects: ir::effects(&decode(raw).unwrap()),
            domain: domain(),
            rs1_rdata: rs1,
            rs2_rdata: rs2,
            rs3_rdata: rs3,
            rd_wdata: rd,
        })
    }

    fn row_for(text: &str, order: u64) -> String {
        let prefix = format!("rvfi_valid=1 rvfi_order={order} ");
        text.lines()
            .find(|line| line.starts_with(&prefix))
            .unwrap_or_else(|| panic!("missing record {order}:\n{text}"))
            .to_string()
    }

    #[test]
    fn render_events_is_deterministic_and_ordered() {
        let mut trace = EventTrace::new();
        trace.on_event(fetch(0, 0x1000));
        trace.on_event(commit(0, 0x1000, 0x0073_0293, 0x1004, 7, 0, 0, 10));
        let a = render_events(&trace);
        let b = render_events(&trace);
        assert_eq!(a, b);
        assert!(a.contains("seq=0 commit pc=0x1000 next=0x1004"));
        assert!(a.contains("seq=0 fetch pc=0x1000"));
    }

    #[test]
    fn accelerator_events_are_rendered_and_skipped_by_rvfi() {
        let hart_only = golden_trace(0x17);
        let mut mixed = EventTrace::new();
        mixed.on_event(Event::Access(AccessEvent {
            seq: 7,
            pc: 3,
            kind: AccessKind::Load,
            addr: 0x8000_1000,
            width: 4,
            value: Some(0xdead_beef),
            attrs: MemoryAttrs::ram(),
            domain: DomainTag::accelerator(0),
        }));
        for event in hart_only.events() {
            mixed.on_event(event.clone());
        }
        mixed.on_event(Event::Commit(CommitEvent {
            seq: 8,
            pc: 4,
            instruction: decode(0x0000_0013).unwrap(),
            next_pc: 8,
            effects: ir::effects(&decode(0x0000_0013).unwrap()),
            domain: DomainTag::accelerator(0),
            rs1_rdata: 0,
            rs2_rdata: 0,
            rs3_rdata: 0,
            rd_wdata: 0,
        }));
        let events = render_events(&mixed);
        assert!(
            events.contains(
                "seq=7 domain=accel:0 load pc=0x3 addr=0x80001000 width=4 value=0xdeadbeef"
            )
        );
        assert!(events.contains("seq=8 domain=accel:0 commit pc=0x4"));
        assert!(events.contains("seq=0 fetch pc=0x1000"));
        assert_eq!(render_rvfi(&mixed), render_rvfi(&hart_only));
    }

    #[test]
    fn rvfi_records_use_per_retire_register_values() {
        // addi x5, x6, 7 (0x00730293) then addi x5, x5, 1 (0x00128293): rd aliases rs1 on
        // the second instruction, so the commit values must come from the event stream, not
        // from a final register-file snapshot.
        let mut trace = EventTrace::new();
        trace.on_event(fetch(0, 0x1000));
        trace.on_event(commit(0, 0x1000, 0x0073_0293, 0x1004, 0x10, 0, 0, 0x17));
        trace.on_event(fetch(1, 0x1004));
        trace.on_event(commit(1, 0x1004, 0x0012_8293, 0x1008, 0x17, 0, 0, 0x18));

        let text = render_rvfi(&trace);
        let first = row_for(&text, 0);
        assert!(first.contains("rvfi_insn=0x00730293"));
        assert!(first.contains("rvfi_pc_rdata=0x1000"));
        assert!(first.contains("rvfi_pc_wdata=0x1004"));
        assert!(first.contains("rvfi_rs1_addr=6 rvfi_rs1_rdata=0x10"));
        assert!(first.contains("rvfi_rs2_addr=0 rvfi_rs2_rdata=0x0"));
        assert!(first.contains("rvfi_rd_addr=5 rvfi_rd_wdata=0x17"));

        let second = row_for(&text, 1);
        assert!(second.contains("rvfi_rs1_addr=5 rvfi_rs1_rdata=0x17"));
        assert!(second.contains("rvfi_rd_addr=5 rvfi_rd_wdata=0x18"));
    }

    #[test]
    fn rvfi_compressed_insn_keeps_16_bit_width() {
        let insn = isa::decode_compressed(0x0001).expect("c.nop");
        let mut trace = EventTrace::new();
        trace.on_event(Event::Commit(CommitEvent {
            seq: 0,
            pc: 0x1000,
            instruction: insn.clone(),
            next_pc: 0x1002,
            effects: ir::effects(&insn),
            domain: domain(),
            rs1_rdata: 0,
            rs2_rdata: 0,
            rs3_rdata: 0,
            rd_wdata: 0,
        }));
        let text = render_rvfi(&trace);
        let row = row_for(&text, 0);
        assert!(row.contains("rvfi_insn=0x0001 "), "row: {row}");
        assert!(row.contains("rvfi_rd_addr=0 rvfi_rd_wdata=0x0"));
    }

    #[test]
    fn rvfi_memory_masks_follow_low_lane_convention() {
        let mut trace = EventTrace::new();
        trace.on_event(fetch(0, 0x1000));
        trace.on_event(Event::Access(AccessEvent {
            seq: 0,
            pc: 0x1000,
            kind: AccessKind::Store,
            addr: 0x2004,
            width: 4,
            value: Some(0x1122_3344),
            attrs: MemoryAttrs::ram(),
            domain: domain(),
        }));
        trace.on_event(commit(0, 0x1000, 0x0011_3023, 0x1004, 0, 0x1122_3344, 0, 0));
        let text = render_rvfi(&trace);
        let row = row_for(&text, 0);
        assert!(row.contains("rvfi_mem_addr=0x2004"));
        assert!(row.contains("rvfi_mem_rmask=0x0 rvfi_mem_wmask=0xf"));
        assert!(row.contains("rvfi_mem_rdata=0x0 rvfi_mem_wdata=0x11223344"));
    }

    #[test]
    fn rvfi_sync_traps_are_ordered_records_and_may_repeat() {
        let mut trace = EventTrace::new();
        trace.on_event(fetch(0, 0x1000));
        trace.on_event(commit(0, 0x1000, 0x0073_0293, 0x1004, 0, 0, 0, 0));
        // Illegal instruction with known bits.
        trace.on_event(Event::Trap(TrapEvent {
            seq: 1,
            pc: 0x1004,
            cause: 2,
            tval: 0x0000_0000,
            epc: 0x1004,
            next_pc: 0x8000_0040,
            insn: Some(RawInsn::word(0)),
            domain: domain(),
        }));
        // Handler instruction retires, then a second trap occurs.
        trace.on_event(fetch(2, 0x8000_0040));
        trace.on_event(commit(2, 0x8000_0040, 0x0000_0013, 0x8000_0044, 0, 0, 0, 0));
        trace.on_event(Event::Trap(TrapEvent {
            seq: 3,
            pc: 0x8000_0044,
            cause: 7,
            tval: 0x2000,
            epc: 0x8000_0044,
            next_pc: 0x8000_0080,
            insn: None,
            domain: domain(),
        }));

        let text = render_rvfi(&trace);
        let records: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("rvfi_valid=1 rvfi_order="))
            .collect();
        assert_eq!(records.len(), 4, "{text}");
        for (i, record) in records.iter().enumerate() {
            assert!(record.starts_with(&format!("rvfi_valid=1 rvfi_order={i} ")));
        }
        // Record 1 = first trap record, record 2 = first handler commit with intr=1.
        assert!(records[1].contains("rvfi_trap=1"));
        assert!(records[1].contains("rvfi_insn=0x00000000"));
        assert!(records[1].contains("rvfi_pc_rdata=0x1004 rvfi_pc_wdata=0x80000040"));
        assert!(records[2].contains("rvfi_trap=0"));
        assert!(records[2].contains("rvfi_intr=1"));
        // Record 3 = second trap record; the extended comment carries cause/tval.
        assert!(records[3].contains("rvfi_trap=1"));
        assert!(text.contains("; trap seq=3 cause=0x7 tval=0x2000 epc=0x80000044 tgt=0x80000080"));
        assert!(text.contains("; trap seq=1 cause=0x2 tval=0x0 epc=0x1004 tgt=0x80000040"));
    }

    #[test]
    fn rvfi_interrupt_marks_next_commit_intr_without_a_record() {
        let mut trace = EventTrace::new();
        trace.on_event(fetch(0, 0x1000));
        trace.on_event(commit(0, 0x1000, 0x0000_0013, 0x1004, 0, 0, 0, 0));
        trace.on_event(Event::Trap(TrapEvent {
            seq: 1,
            pc: 0x1004,
            cause: (1u64 << 63) | 5,
            tval: 0,
            epc: 0x1004,
            next_pc: 0x8000_0100,
            insn: None,
            domain: domain(),
        }));
        trace.on_event(fetch(2, 0x8000_0100));
        trace.on_event(commit(2, 0x8000_0100, 0x0000_0013, 0x8000_0104, 0, 0, 0, 0));

        let text = render_rvfi(&trace);
        let records: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("rvfi_valid=1 rvfi_order="))
            .collect();
        assert_eq!(records.len(), 2, "{text}");
        assert!(records[0].contains("rvfi_intr=0"));
        assert!(records[1].contains("rvfi_intr=1"));
        assert!(text.contains("; interrupt seq=1 cause=0x8000000000000005"));
    }

    #[test]
    fn byte_mask_covers_width_lanes() {
        assert_eq!(byte_mask(1), 0x1);
        assert_eq!(byte_mask(2), 0x3);
        assert_eq!(byte_mask(4), 0xf);
        assert_eq!(byte_mask(8), 0xff);
        assert_eq!(byte_mask(0), 0);
    }

    fn fnv1a_update(mut hash: u64, bytes: &[u8]) -> u64 {
        for &byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash
    }

    /// Deterministic FNV-1a 64-bit digest over the canonical event dump plus a separator and
    /// typed debug encoding of every event, so all typed fields (including operand values,
    /// effects, domains and attributes) contribute. The event dump is hashed, never parsed
    /// back; it is a compact golden fingerprint for tests and comparators.
    fn trace_digest(trace: &EventTrace) -> String {
        let mut hash = fnv1a_update(0xcbf2_9ce4_8422_2325, render_events(trace).as_bytes());
        for event in trace.events() {
            hash = fnv1a_update(hash, &[0x1e]);
            hash = fnv1a_update(hash, format!("{event:?}").as_bytes());
        }
        format!("{hash:016x}")
    }

    /// Compare two traces at the typed `Event` level and describe the first mismatch, if
    /// any; the rendered text is never parsed back.
    fn first_trace_diff(expected: &EventTrace, actual: &EventTrace) -> Option<String> {
        let expected_events = expected.events();
        let actual_events = actual.events();
        for (index, (expected_event, actual_event)) in
            expected_events.iter().zip(actual_events.iter()).enumerate()
        {
            if expected_event != actual_event {
                return Some(format!(
                    "first trace mismatch at event {index} (seq {} vs {}): expected \
                     {expected_event:?}, got {actual_event:?}",
                    expected_event.seq(),
                    actual_event.seq()
                ));
            }
        }
        if expected_events.len() != actual_events.len() {
            return Some(format!(
                "trace length mismatch: expected {} events, got {}",
                expected_events.len(),
                actual_events.len()
            ));
        }
        None
    }

    fn golden_trace(rd_wdata: u64) -> EventTrace {
        let mut trace = EventTrace::new();
        trace.on_event(fetch(0, 0x1000));
        trace.on_event(commit(0, 0x1000, 0x0073_0293, 0x1004, 0x10, 0, 0, rd_wdata));
        trace
    }

    const GOLDEN_EVENTS: &str = "; simIR event trace v1 (render only; never parsed)\n\
seq=0 fetch pc=0x1000 addr=0x1000 width=4 value=0x13\n\
seq=0 commit pc=0x1000 next=0x1004 insn=0x00730293\n";

    const GOLDEN_RVFI: &str = "; simIR rvfi-style trace v1 (render only; rvfi_* fields; ;-lines are simIR notes)\n\
rvfi_valid=1 rvfi_order=0 rvfi_insn=0x00730293 rvfi_trap=0 rvfi_halt=0 rvfi_intr=0 \
rvfi_mode=3 rvfi_ixl=2 rvfi_pc_rdata=0x1000 rvfi_pc_wdata=0x1004 \
rvfi_rs1_addr=6 rvfi_rs1_rdata=0x10 rvfi_rs2_addr=0 rvfi_rs2_rdata=0x0 \
rvfi_rd_addr=5 rvfi_rd_wdata=0x17 \
rvfi_mem_addr=0x0 rvfi_mem_rmask=0x0 rvfi_mem_wmask=0x0 \
rvfi_mem_rdata=0x0 rvfi_mem_wdata=0x0 \
rvfi_frs1_addr=0 rvfi_frs1_rvalid=0 rvfi_frs1_rdata=0x0 \
rvfi_frs2_addr=0 rvfi_frs2_rvalid=0 rvfi_frs2_rdata=0x0 \
rvfi_frs3_addr=0 rvfi_frs3_rvalid=0 rvfi_frs3_rdata=0x0 \
rvfi_frd_addr=0 rvfi_frd_wvalid=0 rvfi_frd_wdata=0x0\n";

    #[test]
    fn golden_render_text_and_digest_are_stable() {
        let trace = golden_trace(0x17);
        assert_eq!(render_events(&trace), GOLDEN_EVENTS);
        assert_eq!(render_rvfi(&trace), GOLDEN_RVFI);
        assert_eq!(trace_digest(&trace), "1eb6778889a5c082");
        assert_eq!(trace_digest(&trace), trace_digest(&trace));
        assert_ne!(
            trace_digest(&trace),
            trace_digest(&golden_trace(0x18)),
            "digest must change when a committed value changes"
        );
    }

    #[test]
    fn first_trace_diff_compares_typed_events() {
        let base = golden_trace(0x17);
        assert_eq!(first_trace_diff(&base, &base), None);

        let changed = golden_trace(0x18);
        let diff = first_trace_diff(&base, &changed).expect("expected mismatch");
        assert!(diff.contains("first trace mismatch at event 1 (seq 0 vs 0)"));
        assert!(diff.contains("rd_wdata: 23"));
        assert!(diff.contains("rd_wdata: 24"));

        let mut shorter = EventTrace::new();
        shorter.on_event(fetch(0, 0x1000));
        let diff = first_trace_diff(&base, &shorter).expect("expected length mismatch");
        assert_eq!(diff, "trace length mismatch: expected 2 events, got 1");
    }
}
