// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Instruction-level effects derived from typed ISA instructions.
//!
//! Effects are a pure, typed summary used by the IR renderer and timing models: which integer
//! registers a legal instruction reads and writes, which CSR is accessed, whether data memory
//! is read or written, and how control can leave the instruction. x0 is excluded from the
//! register sets because reads are constant zero and writes are discarded.

use isa::{AtomicOrdering, CsrAddr, Imm, Instruction, MemKind, Op, Reg, VecSrc, VectorInsn};

/// A set of architectural registers (X and F) represented as a 64-bit mask: bits 0..31 are
/// x0..x31 and bits 32..63 are f0..f31. x0 is never present (writes are dropped); f0 is an
/// ordinary register. Keeping one set lets timing/hazard checks cover FP registers too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RegSet(u64);

impl RegSet {
    pub const fn empty() -> Self {
        Self(0)
    }

    const fn bit(reg: Reg) -> u64 {
        match reg {
            Reg::X(i) => 1u64 << i,
            Reg::F(i) => 1u64 << (32 + i),
        }
    }

    pub fn insert(&mut self, reg: Reg) {
        if reg != Reg::ZERO {
            self.0 |= Self::bit(reg);
        }
    }

    pub fn contains(self, reg: Reg) -> bool {
        reg != Reg::ZERO && (self.0 & Self::bit(reg)) != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn bits(self) -> u64 {
        self.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// Iterate present registers in architectural order (x1..x31, then f0..f31).
    pub fn iter(self) -> impl Iterator<Item = Reg> {
        (1u8..32)
            .filter_map(move |index| {
                let reg = Reg::new(index)?;
                self.contains(reg).then_some(reg)
            })
            .chain((0u8..32).filter_map(move |index| {
                let reg = Reg::f(index)?;
                self.contains(reg).then_some(reg)
            }))
    }
}

/// How an instruction can redirect control flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Control {
    /// No control-flow effect (fallthrough).
    #[default]
    None,
    /// Conditional branch (rs1/rs2 compared in EX or ID depending on the timing model).
    Branch,
    /// Direct jump (jal) with a PC-relative target.
    Jump,
    /// Indirect jump (jalr) with a register-derived target.
    IndirectJump,
    /// Return from trap (mret/sret) with an mepc/sepc-derived target.
    Return,
    /// Synchronous trap (ecall/ebreak) with a runtime handler address.
    Trap,
    /// Wait-for-interrupt hint; treated as a basic-block boundary in this slice.
    Wait,
}

impl Control {
    pub const fn name(self) -> &'static str {
        match self {
            Control::None => "none",
            Control::Branch => "branch",
            Control::Jump => "jump",
            Control::IndirectJump => "indirect-jump",
            Control::Return => "return",
            Control::Trap => "trap",
            Control::Wait => "wait",
        }
    }

    pub const fn is_terminator(self) -> bool {
        !matches!(self, Control::None)
    }
}

/// Typed effects of one decoded instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Effects {
    pub reg_reads: RegSet,
    pub reg_writes: RegSet,
    pub csr_read: Option<CsrAddr>,
    pub csr_write: Option<CsrAddr>,
    pub mem_read: bool,
    pub mem_write: bool,
    pub control: Control,
    /// aq/rl annotations for LR/SC/AMO; None for non-atomics. The bits are preserved and
    /// atomics run in order on one hart; multi-hart ordering follows the deterministic SMP
    /// scheduler.
    pub atomic_ordering: Option<AtomicOrdering>,
}

impl Effects {
    pub fn reads(&self, reg: Reg) -> bool {
        self.reg_reads.contains(reg)
    }

    pub fn writes(&self, reg: Reg) -> bool {
        self.reg_writes.contains(reg)
    }

    pub const fn is_load(&self) -> bool {
        self.mem_read && !self.mem_write
    }

    pub const fn is_store(&self) -> bool {
        self.mem_write
    }

    pub const fn has_memory(&self) -> bool {
        self.mem_read || self.mem_write
    }
}

/// Classify the architectural operands and control effect of a decoded instruction.
///
/// This is a structural summary, not an execution semantics: results, traps, and CSR WARL
/// rules remain in hart. Implicit system CSR side effects (trap entry/mret) are not expanded
/// here beyond the control classification; CSR instructions get their explicit CSR operands.
pub fn effects(ins: &Instruction) -> Effects {
    let mut out = Effects::default();

    // Decoded operands: rs1/rs2/rs3 include FP registers where the format uses them; x0 is
    // ignored by RegSet, f0 is not.
    if let Some(rs1) = ins.rs1 {
        out.reg_reads.insert(rs1);
    }
    if let Some(rs2) = ins.rs2 {
        out.reg_reads.insert(rs2);
    }
    if let Some(rs3) = ins.rs3 {
        out.reg_reads.insert(rs3);
    }
    if let Some(rd) = ins.rd
        && writes_rd(ins.op)
    {
        out.reg_writes.insert(rd);
    }
    out.atomic_ordering = ins.atomic_ordering();

    // Vector instructions carry their operands in the Op::Vector payload. Vector registers
    // are not part of RegSet (which models X/F); scalar operands and memory effects are.
    if let Op::Vector(v) = ins.op {
        let mut read_x = |n: u8| {
            if let Some(r) = Reg::x(n) {
                out.reg_reads.insert(r);
            }
        };
        let mut write_x = |n: u8| {
            if let Some(r) = Reg::x(n) {
                out.reg_writes.insert(r);
            }
        };
        match v {
            VectorInsn::Vsetvli { rd, rs1, .. } => {
                read_x(rs1);
                write_x(rd);
            }
            VectorInsn::Vsetivli { rd, .. } => write_x(rd),
            VectorInsn::Vsetvl { rd, rs1, rs2 } => {
                read_x(rs1);
                read_x(rs2);
                write_x(rd);
            }
            VectorInsn::Arith { src, .. } => match src {
                VecSrc::X(n) => read_x(n),
                VecSrc::F(n) => {
                    out.reg_reads.insert(Reg::F(n));
                }
                _ => {}
            },
            VectorInsn::ToX { rd, .. } => write_x(rd),
            VectorInsn::FromX { rs1, .. } => read_x(rs1),
            VectorInsn::ToF { rd, .. } => {
                out.reg_writes.insert(Reg::F(rd));
            }
            VectorInsn::FromF { rs1, .. } => {
                out.reg_reads.insert(Reg::F(rs1));
            }
            VectorInsn::MoveWhole { .. } => {}
            VectorInsn::WholeMem { is_store, rs1, .. } => {
                read_x(rs1);
                if is_store {
                    out.mem_write = true;
                } else {
                    out.mem_read = true;
                }
            }
            VectorInsn::Mem {
                is_store,
                kind,
                rs1,
                rs2,
                ..
            } => {
                read_x(rs1);
                if kind == MemKind::Strided {
                    read_x(rs2);
                }
                if is_store {
                    out.mem_write = true;
                } else {
                    out.mem_read = true;
                }
            }
        }
    }

    match ins.op {
        Op::Lb
        | Op::Lh
        | Op::Lw
        | Op::Ld
        | Op::Lbu
        | Op::Lhu
        | Op::Lwu
        | Op::Flw
        | Op::Fld
        | Op::LrW
        | Op::LrD => out.mem_read = true,
        Op::Sb | Op::Sh | Op::Sw | Op::Sd | Op::Fsw | Op::Fsd | Op::ScW | Op::ScD => {
            out.mem_write = true;
        }
        // cbo.zero writes the zeroed 64-byte cache block; the management ops and prefetch
        // hints move no data bytes (clean/flush/inval only probe permissions).
        Op::CboZero => out.mem_write = true,
        Op::CboClean
        | Op::CboFlush
        | Op::CboInval
        | Op::PrefetchI
        | Op::PrefetchR
        | Op::PrefetchW => {}
        Op::AmoSwapW
        | Op::AmoAddW
        | Op::AmoXorW
        | Op::AmoAndW
        | Op::AmoOrW
        | Op::AmoMinW
        | Op::AmoMaxW
        | Op::AmoMinuW
        | Op::AmoMaxuW
        | Op::AmoSwapD
        | Op::AmoAddD
        | Op::AmoXorD
        | Op::AmoAndD
        | Op::AmoOrD
        | Op::AmoMinD
        | Op::AmoMaxD
        | Op::AmoMinuD
        | Op::AmoMaxuD
        | Op::AmoCasW
        | Op::AmoCasD
        | Op::AmoCasQ => {
            out.mem_read = true;
            out.mem_write = true;
        }
        Op::Beq | Op::Bne | Op::Blt | Op::Bge | Op::Bltu | Op::Bgeu => {
            out.control = Control::Branch;
        }
        Op::Jal => out.control = Control::Jump,
        Op::Jalr => out.control = Control::IndirectJump,
        Op::Mret | Op::Sret => out.control = Control::Return,
        Op::Ecall | Op::Ebreak => out.control = Control::Trap,
        Op::Wfi => out.control = Control::Wait,
        Op::Csrrw | Op::Csrrs | Op::Csrrc | Op::Csrrwi | Op::Csrrsi | Op::Csrrci => {
            // CSRRW/CSRRWI with rd=x0 do not read the old CSR value and therefore do not
            // cause CSR read side effects (privileged spec); CSRRS/CSRRC always read it.
            let suppress_read = matches!(ins.op, Op::Csrrw | Op::Csrrwi)
                && match ins.rd {
                    Some(rd) => rd == Reg::ZERO,
                    None => true,
                };
            out.csr_read = if suppress_read { None } else { ins.csr };
            if csr_is_written(ins) {
                out.csr_write = ins.csr;
            }
        }
        _ => {}
    }
    out
}

/// Ops that write rd when rd is present (x0 writes are dropped by RegSet).
fn writes_rd(op: Op) -> bool {
    !matches!(
        op,
        Op::Beq
            | Op::Bne
            | Op::Blt
            | Op::Bge
            | Op::Bltu
            | Op::Bgeu
            | Op::Sb
            | Op::Sh
            | Op::Sw
            | Op::Sd
            | Op::Fsw
            | Op::Fsd
            | Op::Fence
            | Op::FenceI
            | Op::Ecall
            | Op::Ebreak
            | Op::Mret
            | Op::Sret
            | Op::SfenceVma
            | Op::SinvalVma
            | Op::SfenceWInval
            | Op::SfenceInvalIr
            | Op::HfenceVvma
            | Op::HfenceGvma
            | Op::CboClean
            | Op::CboFlush
            | Op::CboInval
            | Op::CboZero
            | Op::PrefetchI
            | Op::PrefetchR
            | Op::PrefetchW
            | Op::Wfi
            | Op::Vector(_)
    )
}

/// CSR instructions that do not write unless the source is non-zero/register-zero rules.
fn csr_is_written(ins: &Instruction) -> bool {
    match ins.op {
        Op::Csrrw | Op::Csrrwi => true,
        Op::Csrrs | Op::Csrrc => ins.rs1 != Some(Reg::ZERO),
        Op::Csrrsi | Op::Csrrci => ins.imm.and_then(Imm::zimm) != Some(0),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use isa::{RawInsn, decode};

    fn ins(
        op: Op,
        rd: Option<Reg>,
        rs1: Option<Reg>,
        rs2: Option<Reg>,
        imm: Option<Imm>,
        csr: Option<CsrAddr>,
    ) -> Instruction {
        Instruction {
            raw: RawInsn::word(0),
            op,
            rd,
            rs1,
            rs2,
            rs3: None,
            imm,
            csr,
        }
    }

    fn r(index: u8) -> Reg {
        Reg::new(index).unwrap()
    }

    #[test]
    fn alu_reads_and_writes_exclude_x0() {
        let e = effects(&ins(
            Op::Add,
            Some(r(1)),
            Some(r(2)),
            Some(r(3)),
            None,
            None,
        ));
        assert_eq!(e.reg_reads.bits(), (1 << 2) | (1 << 3));
        assert_eq!(e.reg_writes.bits(), 1 << 1);
        assert!(!e.has_memory());
        assert_eq!(e.control, Control::None);

        let e = effects(&ins(
            Op::Addi,
            Some(Reg::ZERO),
            Some(Reg::ZERO),
            None,
            Some(Imm::I(1)),
            None,
        ));
        assert!(e.reg_reads.is_empty());
        assert!(e.reg_writes.is_empty());
    }

    #[test]
    fn loads_and_stores_have_memory_effects() {
        let load = effects(&ins(
            Op::Ld,
            Some(r(5)),
            Some(r(6)),
            None,
            Some(Imm::I(8)),
            None,
        ));
        assert!(load.is_load());
        assert!(!load.is_store());
        assert!(load.reads(r(6)));
        assert!(load.writes(r(5)));

        let store = effects(&ins(
            Op::Sw,
            None,
            Some(r(6)),
            Some(r(7)),
            Some(Imm::S(4)),
            None,
        ));
        assert!(store.is_store());
        assert!(!store.is_load());
        assert!(store.reads(r(6)));
        assert!(store.reads(r(7)));
        assert!(store.reg_writes.is_empty());
    }

    #[test]
    fn control_effects_are_classified() {
        let branch = effects(&ins(
            Op::Bne,
            None,
            Some(r(1)),
            Some(r(2)),
            Some(Imm::B(8)),
            None,
        ));
        assert_eq!(branch.control, Control::Branch);
        assert!(branch.reg_writes.is_empty());

        let jal = effects(&ins(
            Op::Jal,
            Some(r(1)),
            None,
            None,
            Some(Imm::J(16)),
            None,
        ));
        assert_eq!(jal.control, Control::Jump);
        assert!(jal.reg_writes.contains(r(1)));

        let jalr = effects(&ins(
            Op::Jalr,
            Some(r(1)),
            Some(r(2)),
            None,
            Some(Imm::I(0)),
            None,
        ));
        assert_eq!(jalr.control, Control::IndirectJump);
        assert!(jalr.reg_reads.contains(r(2)));

        assert_eq!(
            effects(&ins(Op::Mret, None, None, None, None, None)).control,
            Control::Return
        );
        assert_eq!(
            effects(&ins(Op::Sret, None, None, None, None, None)).control,
            Control::Return
        );
        assert_eq!(
            effects(&ins(
                Op::SfenceVma,
                None,
                Some(r(1)),
                Some(r(2)),
                None,
                None
            ))
            .control,
            Control::None
        );
        assert_eq!(
            effects(&ins(Op::Ecall, None, None, None, None, None)).control,
            Control::Trap
        );
        assert_eq!(
            effects(&ins(Op::Wfi, None, None, None, None, None)).control,
            Control::Wait
        );
        assert_eq!(
            effects(&ins(Op::Fence, None, None, None, None, None)).control,
            Control::None
        );
    }

    #[test]
    fn csr_read_and_conditional_write_rules() {
        let csr = CsrAddr::new(0x300);
        let set_zero = effects(&ins(
            Op::Csrrs,
            Some(r(1)),
            Some(Reg::ZERO),
            None,
            None,
            csr,
        ));
        assert_eq!(set_zero.csr_read, csr);
        assert_eq!(set_zero.csr_write, None);
        assert!(set_zero.reg_writes.contains(r(1)));

        let set_reg = effects(&ins(Op::Csrrs, Some(r(1)), Some(r(2)), None, None, csr));
        assert_eq!(set_reg.csr_write, csr);
        assert!(set_reg.reg_reads.contains(r(2)));

        let imm_zero = effects(&ins(
            Op::Csrrsi,
            Some(r(1)),
            None,
            None,
            Some(Imm::Zimm(0)),
            csr,
        ));
        assert_eq!(imm_zero.csr_read, csr);
        assert_eq!(imm_zero.csr_write, None);

        let imm_nonzero = effects(&ins(
            Op::Csrrwi,
            Some(r(1)),
            None,
            None,
            Some(Imm::Zimm(3)),
            csr,
        ));
        assert_eq!(imm_nonzero.csr_write, csr);
        assert!(imm_nonzero.reg_reads.is_empty());

        // CSRRW/CSRRWI with rd=x0 suppress the CSR read (and read side effects), but still
        // write the CSR; with a non-zero rd they read and write.
        let swap_to_zero = effects(&ins(
            Op::Csrrw,
            Some(Reg::ZERO),
            Some(r(2)),
            None,
            None,
            csr,
        ));
        assert_eq!(swap_to_zero.csr_read, None);
        assert_eq!(swap_to_zero.csr_write, csr);
        assert!(swap_to_zero.reg_reads.contains(r(2)));
        assert!(swap_to_zero.reg_writes.is_empty());

        let swap_to_reg = effects(&ins(Op::Csrrw, Some(r(1)), Some(r(2)), None, None, csr));
        assert_eq!(swap_to_reg.csr_read, csr);
        assert_eq!(swap_to_reg.csr_write, csr);
        assert!(swap_to_reg.reg_writes.contains(r(1)));

        let set_rd_zero = effects(&ins(
            Op::Csrrs,
            Some(Reg::ZERO),
            Some(Reg::ZERO),
            None,
            None,
            csr,
        ));
        assert_eq!(set_rd_zero.csr_read, csr, "CSRRS still reads the old value");
        assert_eq!(set_rd_zero.csr_write, None);
    }

    #[test]
    fn regset_iterates_in_index_order() {
        let mut set = RegSet::empty();
        set.insert(r(5));
        set.insert(r(1));
        set.insert(Reg::ZERO);
        assert_eq!(set.iter().map(Reg::index).collect::<Vec<_>>(), vec![1, 5]);
        assert!(set.contains(r(1)));
        assert!(!set.contains(Reg::ZERO));
        assert!(!set.contains(r(2)));

        // F-register bits are disjoint from X bits; f0 is a normal register.
        set.insert(Reg::f(0).unwrap());
        set.insert(Reg::f(5).unwrap());
        assert!(set.contains(Reg::f(0).unwrap()));
        assert!(set.contains(Reg::f(5).unwrap()));
        assert!(!set.contains(Reg::f(1).unwrap()));
        assert_eq!(
            set.iter().collect::<Vec<_>>(),
            vec![
                Reg::x(1).unwrap(),
                Reg::x(5).unwrap(),
                Reg::f(0).unwrap(),
                Reg::f(5).unwrap()
            ]
        );
    }

    #[test]
    fn effects_cover_fp_atomics_and_bitmanip() {
        // fadd.s fa2, fa0, fa1: reads f10/f11, writes f12; no integer/CSR/memory effects.
        let fp = effects(&decode(0x00b5_7653).unwrap());
        assert_eq!(
            fp.reg_reads.bits(),
            (1u64 << (32 + 10)) | (1u64 << (32 + 11))
        );
        assert_eq!(fp.reg_writes.bits(), 1u64 << (32 + 12));
        assert_eq!(fp.control, Control::None);
        assert!(!fp.has_memory());

        // flw fa0, 0(a0): x10 read, f10 written, one memory read.
        let flw = effects(&decode(0x0005_2507).unwrap());
        assert!(flw.reg_reads.contains(Reg::x(10).unwrap()));
        assert!(flw.reg_writes.contains(Reg::f(10).unwrap()));
        assert!(flw.mem_read && !flw.mem_write);

        // amoadd.d a3, a1, (a2): x12 address/x11 value read, x13 written, read+write memory.
        let amo = effects(&decode(0x00b6_36af).unwrap());
        assert!(amo.reg_reads.contains(Reg::x(12).unwrap()));
        assert!(amo.reg_reads.contains(Reg::x(11).unwrap()));
        assert!(amo.reg_writes.contains(Reg::x(13).unwrap()));
        assert!(amo.mem_read && amo.mem_write);

        // clz a0, a1: x11 read, x10 written, no memory/control.
        let clz = effects(&decode(0x6005_9513).unwrap());
        assert_eq!(clz.reg_reads.bits(), 1u64 << 11);
        assert_eq!(clz.reg_writes.bits(), 1u64 << 10);
        assert!(!clz.has_memory());

        // cbo.zero: reads the address register, writes the 64-byte block, no rd write.
        let cz = effects(&decode(0x0045_200f).unwrap());
        assert!(cz.reg_reads.contains(Reg::x(10).unwrap()));
        assert!(cz.reg_writes.is_empty());
        assert!(cz.mem_write && !cz.mem_read);
        // clean/flush/inval and prefetch hints move no data and write no rd.
        for word in [0x0015_200fu32, 0x0025_200f, 0x0005_200f, 0x0215_6013] {
            let e = effects(&decode(word).unwrap());
            assert!(e.reg_writes.is_empty(), "{word:#x}");
            assert!(!e.has_memory(), "{word:#x}");
            assert!(e.reg_reads.contains(Reg::x(10).unwrap()), "{word:#x}");
        }
    }

    #[test]
    fn sret_sfence_and_atomic_ordering_effects() {
        // sret: return control, no rd/memory/CSR.
        let sret = effects(&decode(0x1020_0073).unwrap());
        assert_eq!(sret.control, Control::Return);
        assert!(sret.reg_writes.is_empty());
        assert!(!sret.has_memory());
        // sfence.vma a0, a1: barrier with no control/memory effects, reads operands.
        let sf = effects(&decode(0x12b5_0073).unwrap());
        assert_eq!(sf.control, Control::None);
        assert!(sf.reg_reads.contains(r(10)));
        assert!(sf.reg_reads.contains(r(11)));
        assert!(!sf.has_memory());
        // aq/rl are preserved from raw bits: amoadd.d.aqrl a3, a1, (a2) = 0x06b6_36af.
        let aqrl = decode(0x06b6_36af).unwrap();
        let e = effects(&aqrl);
        let ord = e.atomic_ordering.expect("atomic ordering");
        assert!(ord.aq && ord.rl);
        assert_eq!(isa::encode(&aqrl).unwrap(), 0x06b6_36af);
        // Plain AMO has no ordering bits.
        let plain = effects(&decode(0x00b6_36af).unwrap());
        assert_eq!(plain.atomic_ordering, Some(AtomicOrdering::default()));
    }
}
