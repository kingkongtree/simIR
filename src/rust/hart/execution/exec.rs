// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed instruction execution (RV64IMAFDC, bitmanip, M/S/U/HS/VS system operations).
//!
//! execute() never touches memory directly: loads/stores go through Bus and bus errors become
//! load/store access faults. Every fault path returns Exec::Trap before committing destination
//! register writes; trap entry (CSR/pc/mode updates) is done by Hart::step via take_trap.
//! ecall/ebreak/mret/sret/sfence/hfence/wfi are the privileged operations; privilege,
//! delegation and virtualization legality are checked here and in csr.rs.

use ir::event::AccessKind;
use isa::{Extension, Imm, Instruction, Op, Privilege, Reg, fp};

use crate::bus::Bus;
use crate::csr::{
    AiaOutcome, CsrError, HSTATUS_VTSR, HSTATUS_VTVM, ISELECT_IMSIC_TOPEI, MSTATUS_MXR,
    MSTATUS_SUM, MSTATUS_TSR, MSTATUS_TVM, is_aia_csr, is_pmp_csr, is_xatp_csr, wfi_legal,
    wfi_trap_h,
};
use crate::debug::TriggerMemoryKind;
use crate::hart::{Hart, PageTranslationEntry};
use crate::mmu;
use crate::observe::Observation;
use crate::trap::{Trap, TrapCause, mmu_fault_cause};

pub(crate) enum Exec {
    Next(u64),
    Trap(Trap),
}

/// Pre-resolved operands for the gated native lowered block leaf (ADR 0059). Lowering only
/// selects handlers whose semantics are shared with the canonical executor; unsupported
/// instructions fall back to `execute` on the same step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LoweredInsn {
    Lui {
        rd: Reg,
        imm: i64,
    },
    Auipc {
        rd: Reg,
        imm: i64,
    },
    Jal {
        rd: Reg,
        imm: i64,
    },
    Jalr {
        rd: Reg,
        rs1: Reg,
        imm: i64,
    },
    Branch {
        cond: BranchCond,
        rs1: Reg,
        rs2: Reg,
        imm: i64,
    },
    Imm {
        kind: ImmOp,
        rd: Reg,
        rs1: Reg,
        imm: i64,
    },
    ShiftImm {
        kind: ShiftOp,
        rd: Reg,
        rs1: Reg,
        shamt: u32,
        word: bool,
    },
    Reg {
        kind: RegOp,
        rd: Reg,
        rs1: Reg,
        rs2: Reg,
    },
    Load {
        kind: LoadKind,
        rd: Reg,
        rs1: Reg,
        imm: i64,
    },
    Store {
        width: u32,
        rs1: Reg,
        rs2: Reg,
        imm: i64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BranchCond {
    Eq,
    Ne,
    Lt,
    Ge,
    Ltu,
    Geu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ImmOp {
    Addi,
    Slti,
    Sltiu,
    Xori,
    Ori,
    Andi,
    Addiw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShiftOp {
    Sll,
    Srl,
    Sra,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RegOp {
    Add,
    Sub,
    Sll,
    Slt,
    Sltu,
    Xor,
    Srl,
    Sra,
    Or,
    And,
    Addw,
    Subw,
    Sllw,
    Srlw,
    Sraw,
}

pub(super) fn lower_insn(ins: &Instruction) -> Option<LoweredInsn> {
    let rd = ins.rd.unwrap_or(Reg::ZERO);
    let rs1 = ins.rs1.unwrap_or(Reg::ZERO);
    let rs2 = ins.rs2.unwrap_or(Reg::ZERO);
    let imm = ins.imm.and_then(Imm::as_i64).unwrap_or(0);
    let sh = ins.imm.and_then(Imm::shamt).unwrap_or(0);
    Some(match ins.op {
        Op::Lui => LoweredInsn::Lui { rd, imm },
        Op::Auipc => LoweredInsn::Auipc { rd, imm },
        Op::Jal => LoweredInsn::Jal { rd, imm },
        Op::Jalr => LoweredInsn::Jalr { rd, rs1, imm },
        Op::Beq => LoweredInsn::Branch {
            cond: BranchCond::Eq,
            rs1,
            rs2,
            imm,
        },
        Op::Bne => LoweredInsn::Branch {
            cond: BranchCond::Ne,
            rs1,
            rs2,
            imm,
        },
        Op::Blt => LoweredInsn::Branch {
            cond: BranchCond::Lt,
            rs1,
            rs2,
            imm,
        },
        Op::Bge => LoweredInsn::Branch {
            cond: BranchCond::Ge,
            rs1,
            rs2,
            imm,
        },
        Op::Bltu => LoweredInsn::Branch {
            cond: BranchCond::Ltu,
            rs1,
            rs2,
            imm,
        },
        Op::Bgeu => LoweredInsn::Branch {
            cond: BranchCond::Geu,
            rs1,
            rs2,
            imm,
        },
        Op::Addi => LoweredInsn::Imm {
            kind: ImmOp::Addi,
            rd,
            rs1,
            imm,
        },
        Op::Slti => LoweredInsn::Imm {
            kind: ImmOp::Slti,
            rd,
            rs1,
            imm,
        },
        Op::Sltiu => LoweredInsn::Imm {
            kind: ImmOp::Sltiu,
            rd,
            rs1,
            imm,
        },
        Op::Xori => LoweredInsn::Imm {
            kind: ImmOp::Xori,
            rd,
            rs1,
            imm,
        },
        Op::Ori => LoweredInsn::Imm {
            kind: ImmOp::Ori,
            rd,
            rs1,
            imm,
        },
        Op::Andi => LoweredInsn::Imm {
            kind: ImmOp::Andi,
            rd,
            rs1,
            imm,
        },
        Op::Addiw => LoweredInsn::Imm {
            kind: ImmOp::Addiw,
            rd,
            rs1,
            imm,
        },
        Op::Slli => LoweredInsn::ShiftImm {
            kind: ShiftOp::Sll,
            rd,
            rs1,
            shamt: sh & 63,
            word: false,
        },
        Op::Srli => LoweredInsn::ShiftImm {
            kind: ShiftOp::Srl,
            rd,
            rs1,
            shamt: sh & 63,
            word: false,
        },
        Op::Srai => LoweredInsn::ShiftImm {
            kind: ShiftOp::Sra,
            rd,
            rs1,
            shamt: sh & 63,
            word: false,
        },
        Op::Slliw => LoweredInsn::ShiftImm {
            kind: ShiftOp::Sll,
            rd,
            rs1,
            shamt: sh & 31,
            word: true,
        },
        Op::Srliw => LoweredInsn::ShiftImm {
            kind: ShiftOp::Srl,
            rd,
            rs1,
            shamt: sh & 31,
            word: true,
        },
        Op::Sraiw => LoweredInsn::ShiftImm {
            kind: ShiftOp::Sra,
            rd,
            rs1,
            shamt: sh & 31,
            word: true,
        },
        Op::Add => LoweredInsn::Reg {
            kind: RegOp::Add,
            rd,
            rs1,
            rs2,
        },
        Op::Sub => LoweredInsn::Reg {
            kind: RegOp::Sub,
            rd,
            rs1,
            rs2,
        },
        Op::Sll => LoweredInsn::Reg {
            kind: RegOp::Sll,
            rd,
            rs1,
            rs2,
        },
        Op::Slt => LoweredInsn::Reg {
            kind: RegOp::Slt,
            rd,
            rs1,
            rs2,
        },
        Op::Sltu => LoweredInsn::Reg {
            kind: RegOp::Sltu,
            rd,
            rs1,
            rs2,
        },
        Op::Xor => LoweredInsn::Reg {
            kind: RegOp::Xor,
            rd,
            rs1,
            rs2,
        },
        Op::Srl => LoweredInsn::Reg {
            kind: RegOp::Srl,
            rd,
            rs1,
            rs2,
        },
        Op::Sra => LoweredInsn::Reg {
            kind: RegOp::Sra,
            rd,
            rs1,
            rs2,
        },
        Op::Or => LoweredInsn::Reg {
            kind: RegOp::Or,
            rd,
            rs1,
            rs2,
        },
        Op::And => LoweredInsn::Reg {
            kind: RegOp::And,
            rd,
            rs1,
            rs2,
        },
        Op::Addw => LoweredInsn::Reg {
            kind: RegOp::Addw,
            rd,
            rs1,
            rs2,
        },
        Op::Subw => LoweredInsn::Reg {
            kind: RegOp::Subw,
            rd,
            rs1,
            rs2,
        },
        Op::Sllw => LoweredInsn::Reg {
            kind: RegOp::Sllw,
            rd,
            rs1,
            rs2,
        },
        Op::Srlw => LoweredInsn::Reg {
            kind: RegOp::Srlw,
            rd,
            rs1,
            rs2,
        },
        Op::Sraw => LoweredInsn::Reg {
            kind: RegOp::Sraw,
            rd,
            rs1,
            rs2,
        },
        Op::Lb => LoweredInsn::Load {
            kind: LoadKind::Lb,
            rd,
            rs1,
            imm,
        },
        Op::Lh => LoweredInsn::Load {
            kind: LoadKind::Lh,
            rd,
            rs1,
            imm,
        },
        Op::Lw => LoweredInsn::Load {
            kind: LoadKind::Lw,
            rd,
            rs1,
            imm,
        },
        Op::Ld => LoweredInsn::Load {
            kind: LoadKind::Ld,
            rd,
            rs1,
            imm,
        },
        Op::Lbu => LoweredInsn::Load {
            kind: LoadKind::Lbu,
            rd,
            rs1,
            imm,
        },
        Op::Lhu => LoweredInsn::Load {
            kind: LoadKind::Lhu,
            rd,
            rs1,
            imm,
        },
        Op::Lwu => LoweredInsn::Load {
            kind: LoadKind::Lwu,
            rd,
            rs1,
            imm,
        },
        Op::Sb => LoweredInsn::Store {
            width: 1,
            rs1,
            rs2,
            imm,
        },
        Op::Sh => LoweredInsn::Store {
            width: 2,
            rs1,
            rs2,
            imm,
        },
        Op::Sw => LoweredInsn::Store {
            width: 4,
            rs1,
            rs2,
            imm,
        },
        Op::Sd => LoweredInsn::Store {
            width: 8,
            rs1,
            rs2,
            imm,
        },
        _ => return None,
    })
}

impl Hart {
    pub(crate) fn execute(
        &mut self,
        ins: &Instruction,
        pc: u64,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Exec {
        let next = pc.wrapping_add(u64::from(ins.raw.len));
        let rd = ins.rd.unwrap_or(Reg::ZERO);
        let rs1 = ins.rs1.unwrap_or(Reg::ZERO);
        let rs2 = ins.rs2.unwrap_or(Reg::ZERO);
        let a = self.state.read_x(rs1);
        let b = self.state.read_x(rs2);
        let imm = ins.imm.and_then(Imm::as_i64).unwrap_or(0);
        let illegal = |pc: u64, bits: u32| {
            Exec::Trap(Trap::new(
                TrapCause::IllegalInstruction,
                u64::from(bits),
                pc,
            ))
        };
        match ins.op {
            Op::Vector(v) => self.execute_vector(&v, ins, pc, next, bus, obs),
            Op::Lui => {
                self.state.write_x(rd, imm as u64);
                Exec::Next(next)
            }
            Op::Auipc => {
                self.state.write_x(rd, pc.wrapping_add(imm as u64));
                Exec::Next(next)
            }
            Op::Jal => {
                let target = pc.wrapping_add(imm as u64);
                self.state.write_x(rd, next);
                Exec::Next(target)
            }
            Op::Jalr => {
                let target = a.wrapping_add(imm as u64) & !1;
                self.state.write_x(rd, next);
                Exec::Next(target)
            }
            Op::Beq | Op::Bne | Op::Blt | Op::Bge | Op::Bltu | Op::Bgeu => {
                let taken = match ins.op {
                    Op::Beq => a == b,
                    Op::Bne => a != b,
                    Op::Blt => (a as i64) < (b as i64),
                    Op::Bge => (a as i64) >= (b as i64),
                    Op::Bltu => a < b,
                    Op::Bgeu => a >= b,
                    _ => unreachable!(),
                };
                Exec::Next(if taken {
                    pc.wrapping_add(imm as u64)
                } else {
                    next
                })
            }
            Op::Lb => self.load(rd, rs1, imm, LoadKind::Lb, pc, next, bus, obs),
            Op::Lh => self.load(rd, rs1, imm, LoadKind::Lh, pc, next, bus, obs),
            Op::Lw => self.load(rd, rs1, imm, LoadKind::Lw, pc, next, bus, obs),
            Op::Ld => self.load(rd, rs1, imm, LoadKind::Ld, pc, next, bus, obs),
            Op::Lbu => self.load(rd, rs1, imm, LoadKind::Lbu, pc, next, bus, obs),
            Op::Lhu => self.load(rd, rs1, imm, LoadKind::Lhu, pc, next, bus, obs),
            Op::Lwu => self.load(rd, rs1, imm, LoadKind::Lwu, pc, next, bus, obs),
            Op::Sb => self.store(rs1, rs2, imm, 1, pc, next, bus, obs),
            Op::Sh => self.store(rs1, rs2, imm, 2, pc, next, bus, obs),
            Op::Sw => self.store(rs1, rs2, imm, 4, pc, next, bus, obs),
            Op::Sd => self.store(rs1, rs2, imm, 8, pc, next, bus, obs),
            Op::Addi => {
                self.state.write_x(rd, a.wrapping_add(imm as u64));
                Exec::Next(next)
            }
            Op::Slti => {
                self.state.write_x(rd, u64::from((a as i64) < imm));
                Exec::Next(next)
            }
            Op::Sltiu => {
                self.state.write_x(rd, u64::from(a < imm as u64));
                Exec::Next(next)
            }
            Op::Xori => {
                self.state.write_x(rd, a ^ imm as u64);
                Exec::Next(next)
            }
            Op::Ori => {
                self.state.write_x(rd, a | imm as u64);
                Exec::Next(next)
            }
            Op::Andi => {
                self.state.write_x(rd, a & imm as u64);
                Exec::Next(next)
            }
            Op::Slli | Op::Srli | Op::Srai => {
                let sh = ins.imm.and_then(Imm::shamt).unwrap_or(0) & 63;
                let v = match ins.op {
                    Op::Slli => a << sh,
                    Op::Srli => a >> sh,
                    Op::Srai => ((a as i64) >> sh) as u64,
                    _ => unreachable!(),
                };
                self.state.write_x(rd, v);
                Exec::Next(next)
            }
            Op::Add => {
                self.state.write_x(rd, a.wrapping_add(b));
                Exec::Next(next)
            }
            Op::Sub => {
                self.state.write_x(rd, a.wrapping_sub(b));
                Exec::Next(next)
            }
            Op::Sll => {
                self.state.write_x(rd, a << ((b & 63) as u32));
                Exec::Next(next)
            }
            Op::Slt => {
                self.state.write_x(rd, u64::from((a as i64) < (b as i64)));
                Exec::Next(next)
            }
            Op::Sltu => {
                self.state.write_x(rd, u64::from(a < b));
                Exec::Next(next)
            }
            Op::Xor => {
                self.state.write_x(rd, a ^ b);
                Exec::Next(next)
            }
            Op::Srl => {
                self.state.write_x(rd, a >> ((b & 63) as u32));
                Exec::Next(next)
            }
            Op::Sra => {
                self.state
                    .write_x(rd, ((a as i64) >> ((b & 63) as u32)) as u64);
                Exec::Next(next)
            }
            Op::Or => {
                self.state.write_x(rd, a | b);
                Exec::Next(next)
            }
            Op::And => {
                self.state.write_x(rd, a & b);
                Exec::Next(next)
            }
            Op::Addiw => {
                self.state.write_x(rd, sext32(a.wrapping_add(imm as u64)));
                Exec::Next(next)
            }
            Op::Slliw | Op::Srliw | Op::Sraiw => {
                let sh = ins.imm.and_then(Imm::shamt).unwrap_or(0) & 31;
                let v = match ins.op {
                    Op::Slliw => (a as u32) << sh,
                    Op::Srliw => (a as u32) >> sh,
                    Op::Sraiw => ((a as i32) >> sh) as u32,
                    _ => unreachable!(),
                };
                self.state.write_x(rd, sext32(u64::from(v)));
                Exec::Next(next)
            }
            Op::Addw => {
                self.state.write_x(rd, sext32(a.wrapping_add(b)));
                Exec::Next(next)
            }
            Op::Subw => {
                self.state.write_x(rd, sext32(a.wrapping_sub(b)));
                Exec::Next(next)
            }
            Op::Sllw => {
                self.state
                    .write_x(rd, sext32(u64::from((a as u32) << ((b & 31) as u32))));
                Exec::Next(next)
            }
            Op::Srlw => {
                self.state
                    .write_x(rd, sext32(u64::from((a as u32) >> ((b & 31) as u32))));
                Exec::Next(next)
            }
            Op::Sraw => {
                let v = ((a as i32) >> ((b & 31) as u32)) as u32;
                self.state.write_x(rd, sext32(u64::from(v)));
                Exec::Next(next)
            }
            // A: LR/SC/AMO (ordering hints aq/rl are accepted but not modeled).
            Op::LrW
            | Op::LrD
            | Op::ScW
            | Op::ScD
            | Op::AmoSwapW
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
            | Op::AmoCasQ => self.exec_atomic(ins, a, b, pc, next, bus, obs),
            // B: Zba/Zbb/Zbs (integer register operations).
            Op::Sh1Add
            | Op::Sh2Add
            | Op::Sh3Add
            | Op::Sh1AddUw
            | Op::Sh2AddUw
            | Op::Sh3AddUw
            | Op::AddUw
            | Op::SlliUw
            | Op::Andn
            | Op::Orn
            | Op::Xnor
            | Op::Clz
            | Op::Ctz
            | Op::Cpop
            | Op::Max
            | Op::Maxu
            | Op::Min
            | Op::Minu
            | Op::SextB
            | Op::SextH
            | Op::ZextH
            | Op::Rol
            | Op::Ror
            | Op::Rori
            | Op::OrcB
            | Op::Rev8
            | Op::Rolw
            | Op::Rorw
            | Op::Roriw
            | Op::Clzw
            | Op::Ctzw
            | Op::Cpopw
            | Op::Bclr
            | Op::Bclri
            | Op::Bext
            | Op::Bexti
            | Op::Binv
            | Op::Binvi
            | Op::Bset
            | Op::Bseti
            | Op::Clmulr
            | Op::CzeroEqz
            | Op::CzeroNez => {
                self.state.write_x(rd, exec_b(ins.op, a, b, ins.imm));
                Exec::Next(next)
            }
            // Zihintntl hints and Zimop may-be-operations write zero to rd (NTL writes x0).
            Op::Ntl(_) | Op::MopR(_) | Op::MopRr(_) => {
                self.state.write_x(rd, 0);
                Exec::Next(next)
            }
            // Scalar cryptography (ADR 0047): Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh.
            Op::Pack
            | Op::Packh
            | Op::Packw
            | Op::Brev8
            | Op::Clmul
            | Op::Clmulh
            | Op::Xperm4
            | Op::Xperm8
            | Op::Aes64Es
            | Op::Aes64Esm
            | Op::Aes64Ds
            | Op::Aes64Dsm
            | Op::Aes64Im
            | Op::Aes64Ks1i
            | Op::Aes64Ks2
            | Op::Sha256Sig0
            | Op::Sha256Sig1
            | Op::Sha256Sum0
            | Op::Sha256Sum1
            | Op::Sha512Sig0
            | Op::Sha512Sig1
            | Op::Sha512Sum0
            | Op::Sha512Sum1
            | Op::Sm4Ed
            | Op::Sm4Ks
            | Op::Sm3P0
            | Op::Sm3P1 => {
                self.state
                    .write_x(rd, super::crypto::exec_crypto(ins.op, a, b, ins.imm));
                Exec::Next(next)
            }
            // F/D: loads/stores, arithmetic, compare, classify, moves and conversions.
            Op::Flw
            | Op::Fld
            | Op::Fsw
            | Op::Fsd
            | Op::FaddS
            | Op::FsubS
            | Op::FmulS
            | Op::FdivS
            | Op::FsqrtS
            | Op::FsgnjS
            | Op::FsgnjnS
            | Op::FsgnjxS
            | Op::FminS
            | Op::FmaxS
            | Op::FmaddS
            | Op::FmsubS
            | Op::FnmsubS
            | Op::FnmaddS
            | Op::FeqS
            | Op::FltS
            | Op::FleS
            | Op::FclassS
            | Op::FmvXW
            | Op::FmvWX
            | Op::FcvtWS
            | Op::FcvtWuS
            | Op::FcvtLS
            | Op::FcvtLuS
            | Op::FcvtSW
            | Op::FcvtSWu
            | Op::FcvtSL
            | Op::FcvtSLu
            | Op::FaddD
            | Op::FsubD
            | Op::FmulD
            | Op::FdivD
            | Op::FsqrtD
            | Op::FsgnjD
            | Op::FsgnjnD
            | Op::FsgnjxD
            | Op::FminD
            | Op::FmaxD
            | Op::FmaddD
            | Op::FmsubD
            | Op::FnmsubD
            | Op::FnmaddD
            | Op::FeqD
            | Op::FltD
            | Op::FleD
            | Op::FclassD
            | Op::FmvXD
            | Op::FmvDX
            | Op::FcvtWD
            | Op::FcvtWuD
            | Op::FcvtLD
            | Op::FcvtLuD
            | Op::FcvtDW
            | Op::FcvtDWu
            | Op::FcvtDL
            | Op::FcvtDLu
            | Op::FcvtSD
            | Op::FcvtDS => self.exec_fp(ins, pc, next, bus, obs),
            Op::AmeAcquire
            | Op::AmeRelease
            | Op::Agettyp
            | Op::Asettyp
            | Op::Mgettyp
            | Op::Msettyp
            | Op::MzeroAcc
            | Op::MzeroM
            | Op::MmovMA
            | Op::MmovAM
            | Op::MmovMM
            | Op::Mmulacc2d
            | Op::MmulaccEw
            | Op::MlsRm
            | Op::MlsCm
            | Op::Mls1r
            | Op::MssRm
            | Op::MssCm
            | Op::Mss1r => self.execute_ame(ins, pc, next, bus, obs),
            Op::Fence | Op::FenceI => Exec::Next(next),
            // Zicbop prefetch hints move no data and raise no exceptions (QEMU maps them
            // to ORI with rd=x0).
            Op::PrefetchI | Op::PrefetchR | Op::PrefetchW => Exec::Next(next),
            Op::CboClean | Op::CboFlush | Op::CboInval | Op::CboZero => {
                self.exec_cbo(ins, a, pc, next, bus, obs)
            }
            Op::Wfi => {
                if self.profile().contains(Extension::H) {
                    // QEMU helper_wfi with H: VS/VU legality depends on hstatus.VTW and the
                    // HS/VS banks; the trap cause distinguishes illegal from virtual.
                    match wfi_trap_h(
                        self.state.mode,
                        self.state.mstatus,
                        self.state.hstatus,
                        self.state.virtual_enabled,
                    ) {
                        None => {
                            if self.idle_detect {
                                self.wfi_this_step = true;
                            }
                            Exec::Next(next)
                        }
                        Some(cause) => Exec::Trap(Trap::new(cause, u64::from(ins.raw.bits), pc)),
                    }
                } else if wfi_legal(self.state.mode, self.state.mstatus) {
                    // WFI is modeled as a NOP; the hart does not halt inside step (interrupts
                    // are sampled at the next step boundary). Legality (U illegal; S+TW
                    // illegal) matches QEMU.
                    if self.idle_detect {
                        self.wfi_this_step = true;
                    }
                    Exec::Next(next)
                } else {
                    illegal(pc, ins.raw.bits)
                }
            }
            Op::SfenceVma | Op::SinvalVma | Op::SfenceWInval | Op::SfenceInvalIr => {
                // sfence.vma: legal in M and S; U illegal; S with TVM illegal. It orders the
                // preceding page-table writes before the following accesses and drops the
                // matching cached translations (rs1 = address, rs2 = ASID, x0 = all). A satp
                // change needs no fence here because satp is part of every TLB tag.
                let is_h = self.profile().contains(Extension::H);
                if is_h && self.state.virtual_enabled {
                    // QEMU helper_tlb_flush: with V=1 the HS TVM bit does not apply; a VU
                    // access or hstatus.VTVM raises a virtual-instruction trap, otherwise
                    // the fence is guest-scoped (current VMID, VS-stage entries).
                    if self.state.mode == Privilege::User || self.state.hstatus & HSTATUS_VTVM != 0
                    {
                        Exec::Trap(Trap::new(
                            TrapCause::VirtualInstruction,
                            u64::from(ins.raw.bits),
                            pc,
                        ))
                    } else {
                        if matches!(ins.op, Op::SfenceVma | Op::SinvalVma) {
                            let addr = self.operand_or_all(ins.rs1);
                            let asid = self.operand_or_all(ins.rs2).map(|v| (v & 0xffff) as u16);
                            let vmid = mmu::hgatp_vmid(self.state.hgatp);
                            self.sfence_guest(vmid, addr, asid);
                        }
                        Exec::Next(next)
                    }
                } else {
                    let legal = match self.state.mode {
                        Privilege::Machine => true,
                        Privilege::Supervisor => self.state.mstatus & MSTATUS_TVM == 0,
                        Privilege::User => false,
                    };
                    if legal {
                        if matches!(ins.op, Op::SfenceVma | Op::SinvalVma) {
                            let addr = self.operand_or_all(ins.rs1);
                            let asid = self.operand_or_all(ins.rs2).map(|v| (v & 0xffff) as u16);
                            self.sfence_vma(addr, asid);
                        }
                        Exec::Next(next)
                    } else {
                        illegal(pc, ins.raw.bits)
                    }
                }
            }
            Op::HfenceVvma | Op::HfenceGvma => {
                let raw = u64::from(ins.raw.bits);
                let is_gvma = ins.op == Op::HfenceGvma;
                if self.state.virtual_enabled {
                    Exec::Trap(Trap::new(TrapCause::VirtualInstruction, raw, pc))
                } else {
                    let legal = match self.state.mode {
                        Privilege::Machine => true,
                        Privilege::Supervisor => !is_gvma || self.state.mstatus & MSTATUS_TVM == 0,
                        Privilege::User => false,
                    };
                    if legal {
                        if is_gvma {
                            // HFENCE.GVMA rs1 holds GPA >> 2 and rs2 the 14-bit VMID; x0 means
                            // all GPAs / all VMIDs.
                            let gpa = self.operand_or_all(ins.rs1).map(|v| v.wrapping_shl(2));
                            let vmid = self.operand_or_all(ins.rs2).map(|v| (v & 0x3fff) as u16);
                            self.hfence_gvma(gpa, vmid);
                        } else {
                            // HFENCE.VVMA rs1 is a guest virtual address and rs2 an ASID for
                            // the current hgatp.VMID.
                            let gva = self.operand_or_all(ins.rs1);
                            let asid = self.operand_or_all(ins.rs2).map(|v| (v & 0xffff) as u16);
                            let vmid = mmu::hgatp_vmid(self.state.hgatp);
                            self.hfence_vvma(vmid, gva, asid);
                        }
                        Exec::Next(next)
                    } else {
                        illegal(pc, ins.raw.bits)
                    }
                }
            }
            Op::Ecall => Exec::Trap(Trap::new(
                TrapCause::ecall_in(self.state.mode, self.state.virtual_enabled),
                0,
                pc,
            )),
            Op::Ebreak => Exec::Trap(Trap::new(TrapCause::Breakpoint, pc, pc)),
            Op::Mret => {
                if self.state.mode == Privilege::Machine {
                    Exec::Next(self.state.leave_m_trap())
                } else {
                    // QEMU check_ret_from_m_mode: MRET below M is illegal.
                    illegal(pc, ins.raw.bits)
                }
            }
            Op::Sret => {
                // QEMU helper_sret: with V=1, SRET in VU or with hstatus.VTSR raises a
                // virtual-instruction trap before the ordinary legality checks. Otherwise
                // legal in M and S; U illegal; S with TSR illegal (M-mode SRET ignores TSR).
                if self.profile().contains(Extension::H)
                    && self.state.virtual_enabled
                    && (self.state.mode < Privilege::Supervisor
                        || self.state.hstatus & HSTATUS_VTSR != 0)
                {
                    Exec::Trap(Trap::new(
                        TrapCause::VirtualInstruction,
                        u64::from(ins.raw.bits),
                        pc,
                    ))
                } else {
                    let legal = match self.state.mode {
                        Privilege::Machine => true,
                        Privilege::Supervisor => self.state.mstatus & MSTATUS_TSR == 0,
                        Privilege::User => false,
                    };
                    if legal {
                        Exec::Next(self.state.leave_s_trap())
                    } else {
                        illegal(pc, ins.raw.bits)
                    }
                }
            }
            Op::Csrrw | Op::Csrrs | Op::Csrrc | Op::Csrrwi | Op::Csrrsi | Op::Csrrci => {
                self.exec_csr(ins, pc, next, bus)
            }
            Op::Mul => {
                self.state.write_x(rd, a.wrapping_mul(b));
                Exec::Next(next)
            }
            Op::Mulh => {
                let v = (((a as i64 as i128) * (b as i64 as i128)) >> 64) as u64;
                self.state.write_x(rd, v);
                Exec::Next(next)
            }
            Op::Mulhsu => {
                let v = (((a as i64 as i128) * (b as i128)) >> 64) as u64;
                self.state.write_x(rd, v);
                Exec::Next(next)
            }
            Op::Mulhu => {
                let v = (((a as u128) * (b as u128)) >> 64) as u64;
                self.state.write_x(rd, v);
                Exec::Next(next)
            }
            Op::Div => {
                self.state.write_x(rd, div64(a, b));
                Exec::Next(next)
            }
            Op::Divu => {
                self.state.write_x(rd, a.checked_div(b).unwrap_or(u64::MAX));
                Exec::Next(next)
            }
            Op::Rem => {
                self.state.write_x(rd, rem64(a, b));
                Exec::Next(next)
            }
            Op::Remu => {
                self.state.write_x(rd, a.checked_rem(b).unwrap_or(a));
                Exec::Next(next)
            }
            Op::Mulw => {
                self.state
                    .write_x(rd, sext32(u64::from((a as u32).wrapping_mul(b as u32))));
                Exec::Next(next)
            }
            Op::Divw => {
                let x = a as i32;
                let y = b as i32;
                let v = if y == 0 {
                    u32::MAX
                } else if x == i32::MIN && y == -1 {
                    x as u32
                } else {
                    x.wrapping_div(y) as u32
                };
                self.state.write_x(rd, sext32(u64::from(v)));
                Exec::Next(next)
            }
            Op::Divuw => {
                let v = (a as u32).checked_div(b as u32).unwrap_or(u32::MAX);
                self.state.write_x(rd, sext32(u64::from(v)));
                Exec::Next(next)
            }
            Op::Remw => {
                let x = a as i32;
                let y = b as i32;
                let v = if y == 0 {
                    x as u32
                } else if x == i32::MIN && y == -1 {
                    0
                } else {
                    x.wrapping_rem(y) as u32
                };
                self.state.write_x(rd, sext32(u64::from(v)));
                Exec::Next(next)
            }
            Op::Remuw => {
                let v = (a as u32).checked_rem(b as u32).unwrap_or(a as u32);
                self.state.write_x(rd, sext32(u64::from(v)));
                Exec::Next(next)
            }
        }
    }

    /// Gated native lowered-block execution path (ADR 0059). Constructor/lowering and
    /// operand formulas mirror the canonical `execute` arms; memory operations call the
    /// same `load`/`store` helpers until the next canonical fallback step.
    pub(super) fn execute_lowered(
        &mut self,
        low: &LoweredInsn,
        pc: u64,
        next: u64,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Exec {
        match *low {
            LoweredInsn::Lui { rd, imm } => {
                self.state.write_x(rd, imm as u64);
                Exec::Next(next)
            }
            LoweredInsn::Auipc { rd, imm } => {
                self.state.write_x(rd, pc.wrapping_add(imm as u64));
                Exec::Next(next)
            }
            LoweredInsn::Jal { rd, imm } => {
                let target = pc.wrapping_add(imm as u64);
                self.state.write_x(rd, next);
                Exec::Next(target)
            }
            LoweredInsn::Jalr { rd, rs1, imm } => {
                let target = self.state.read_x(rs1).wrapping_add(imm as u64) & !1;
                self.state.write_x(rd, next);
                Exec::Next(target)
            }
            LoweredInsn::Branch {
                cond,
                rs1,
                rs2,
                imm,
            } => {
                let a = self.state.read_x(rs1);
                let b = self.state.read_x(rs2);
                let taken = match cond {
                    BranchCond::Eq => a == b,
                    BranchCond::Ne => a != b,
                    BranchCond::Lt => (a as i64) < (b as i64),
                    BranchCond::Ge => (a as i64) >= (b as i64),
                    BranchCond::Ltu => a < b,
                    BranchCond::Geu => a >= b,
                };
                Exec::Next(if taken {
                    pc.wrapping_add(imm as u64)
                } else {
                    next
                })
            }
            LoweredInsn::Imm { kind, rd, rs1, imm } => {
                let a = self.state.read_x(rs1);
                let value = match kind {
                    ImmOp::Addi => a.wrapping_add(imm as u64),
                    ImmOp::Slti => u64::from((a as i64) < imm),
                    ImmOp::Sltiu => u64::from(a < imm as u64),
                    ImmOp::Xori => a ^ imm as u64,
                    ImmOp::Ori => a | imm as u64,
                    ImmOp::Andi => a & imm as u64,
                    ImmOp::Addiw => sext32(a.wrapping_add(imm as u64)),
                };
                self.state.write_x(rd, value);
                Exec::Next(next)
            }
            LoweredInsn::ShiftImm {
                kind,
                rd,
                rs1,
                shamt,
                word,
            } => {
                let a = self.state.read_x(rs1);
                let value = if word {
                    let sh = shamt & 31;
                    let v = match kind {
                        ShiftOp::Sll => (a as u32) << sh,
                        ShiftOp::Srl => (a as u32) >> sh,
                        ShiftOp::Sra => ((a as i32) >> sh) as u32,
                    };
                    sext32(u64::from(v))
                } else {
                    let sh = shamt & 63;
                    match kind {
                        ShiftOp::Sll => a << sh,
                        ShiftOp::Srl => a >> sh,
                        ShiftOp::Sra => ((a as i64) >> sh) as u64,
                    }
                };
                self.state.write_x(rd, value);
                Exec::Next(next)
            }
            LoweredInsn::Reg { kind, rd, rs1, rs2 } => {
                let a = self.state.read_x(rs1);
                let b = self.state.read_x(rs2);
                let value = match kind {
                    RegOp::Add => a.wrapping_add(b),
                    RegOp::Sub => a.wrapping_sub(b),
                    RegOp::Sll => a << ((b & 63) as u32),
                    RegOp::Slt => u64::from((a as i64) < (b as i64)),
                    RegOp::Sltu => u64::from(a < b),
                    RegOp::Xor => a ^ b,
                    RegOp::Srl => a >> ((b & 63) as u32),
                    RegOp::Sra => ((a as i64) >> ((b & 63) as u32)) as u64,
                    RegOp::Or => a | b,
                    RegOp::And => a & b,
                    RegOp::Addw => sext32(a.wrapping_add(b)),
                    RegOp::Subw => sext32(a.wrapping_sub(b)),
                    RegOp::Sllw => sext32(u64::from((a as u32) << ((b & 31) as u32))),
                    RegOp::Srlw => sext32(u64::from((a as u32) >> ((b & 31) as u32))),
                    RegOp::Sraw => {
                        let v = ((a as i32) >> ((b & 31) as u32)) as u32;
                        sext32(u64::from(v))
                    }
                };
                self.state.write_x(rd, value);
                Exec::Next(next)
            }
            LoweredInsn::Load { kind, rd, rs1, imm } => {
                self.load(rd, rs1, imm, kind, pc, next, bus, obs)
            }
            LoweredInsn::Store {
                width,
                rs1,
                rs2,
                imm,
            } => self.store(rs1, rs2, imm, width, pc, next, bus, obs),
        }
    }

    /// Zacas compare-and-swap (`amocas.w/d/q`): read the current value, compare with `rs2`
    /// (even register pair for q), swap in `rs2` on equality, and return the old value in
    /// `rd` (even register pair for q).
    #[allow(clippy::too_many_arguments)]
    fn exec_amocas(
        &mut self,
        ins: &Instruction,
        va: u64,
        b: u64,
        pa: u64,
        pc: u64,
        next: u64,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
        mode: Privilege,
        is_q: bool,
        is_d: bool,
    ) -> Exec {
        let width = if is_q {
            16
        } else if is_d {
            8
        } else {
            4
        };
        if is_q {
            let rs2_idx = ins.rs2.unwrap_or(Reg::ZERO).index();
            let cmp_lo = b;
            let cmp_hi = self
                .state
                .read_x(Reg::x((rs2_idx + 1) as u8).unwrap_or(Reg::ZERO));
            let old_lo = match bus.read(pa, 8) {
                Ok(v) => v,
                Err(_) => return Exec::Trap(Trap::new(TrapCause::StoreAccess, va, pc)),
            };
            let old_hi = match bus.read(pa.wrapping_add(8), 8) {
                Ok(v) => v,
                Err(_) => return Exec::Trap(Trap::new(TrapCause::StoreAccess, va, pc)),
            };
            if old_lo == cmp_lo && old_hi == cmp_hi {
                if bus.write(pa, 8, cmp_lo).is_err()
                    || bus.write(pa.wrapping_add(8), 8, cmp_hi).is_err()
                {
                    return Exec::Trap(Trap::new(TrapCause::StoreAccess, va, pc));
                }
                if obs.is_active() {
                    let attrs = bus.memory_attrs(pa);
                    obs.access_as(pc, AccessKind::Load, va, 8, Some(old_lo), attrs, mode);
                    obs.access_as(
                        pc,
                        AccessKind::Load,
                        va.wrapping_add(8),
                        8,
                        Some(old_hi),
                        attrs,
                        mode,
                    );
                    obs.access_as(pc, AccessKind::Store, va, 8, Some(cmp_lo), attrs, mode);
                    obs.access_as(
                        pc,
                        AccessKind::Store,
                        va.wrapping_add(8),
                        8,
                        Some(cmp_hi),
                        attrs,
                        mode,
                    );
                }
            } else if obs.is_active() {
                let attrs = bus.memory_attrs(pa);
                obs.access_as(pc, AccessKind::Load, va, 8, Some(old_lo), attrs, mode);
                obs.access_as(
                    pc,
                    AccessKind::Load,
                    va.wrapping_add(8),
                    8,
                    Some(old_hi),
                    attrs,
                    mode,
                );
            }
            let rd_idx = ins.rd.unwrap_or(Reg::ZERO).index();
            self.state
                .write_x(Reg::x(rd_idx as u8).unwrap_or(Reg::ZERO), old_lo);
            self.state
                .write_x(Reg::x((rd_idx + 1) as u8).unwrap_or(Reg::ZERO), old_hi);
            return Exec::Next(next);
        }
        let old = match bus.read(pa, width) {
            Ok(v) => v,
            Err(_) => return Exec::Trap(Trap::new(TrapCause::StoreAccess, va, pc)),
        };
        let took = if is_d {
            old == b
        } else {
            (old as u32) == (b as u32)
        };
        if took
            && bus
                .write(pa, width, if is_d { b } else { b & 0xffff_ffff })
                .is_err()
        {
            return Exec::Trap(Trap::new(TrapCause::StoreAccess, va, pc));
        }
        if obs.is_active() {
            let attrs = bus.memory_attrs(pa);
            obs.access_as(pc, AccessKind::Load, va, width, Some(old), attrs, mode);
            if took {
                obs.access_as(
                    pc,
                    AccessKind::Store,
                    va,
                    width,
                    Some(if is_d { b } else { b & 0xffff_ffff }),
                    attrs,
                    mode,
                );
            }
        }
        let rd_value = if is_d { old } else { sext32(old) };
        self.state.write_x(ins.rd.unwrap_or(Reg::ZERO), rd_value);
        Exec::Next(next)
    }

    /// QEMU `check_zicbo_envcfg`: CMO legality across M/S/U and HS/VS/VU using the
    /// `menvcfg`/`henvcfg`/`senvcfg` enable masks (CBIE field nonzero, CBCFE/CBZE bits).
    fn zicbo_envcfg(&self, mask: u64) -> Result<(), TrapCause> {
        let env = self.state.menvcfg;
        if self.state.mode != Privilege::Machine && env & mask == 0 {
            return Err(TrapCause::IllegalInstruction);
        }
        if self.state.virtual_enabled {
            if matches!(self.state.mode, Privilege::Supervisor | Privilege::User)
                && self.state.henvcfg & mask == 0
            {
                return Err(TrapCause::VirtualInstruction);
            }
            if self.state.mode == Privilege::User && self.state.senvcfg & mask == 0 {
                return Err(TrapCause::VirtualInstruction);
            }
        }
        if self.state.mode == Privilege::User && self.state.senvcfg & mask == 0 {
            return Err(TrapCause::IllegalInstruction);
        }
        Ok(())
    }

    /// Zicbom/Zicboz cache management (ADR 0049). The cache block is 64 bytes aligned
    /// down from rs1. cbo.clean/cbo.flush/cbo.inval only probe the effective translation
    /// for load-or-store permission (no data moves, matching QEMU's coherent memory
    /// model); cbo.zero requires store permission for the whole block and writes eight
    /// 8-byte zero stores through the translated address.
    fn exec_cbo(
        &mut self,
        ins: &Instruction,
        address: u64,
        pc: u64,
        next: u64,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Exec {
        const CBIE: u64 = 0x30;
        const CBCFE: u64 = 1 << 6;
        const CBZE: u64 = 1 << 7;
        const BLOCK: u64 = 64;
        let mask = match ins.op {
            Op::CboClean | Op::CboFlush => CBCFE,
            Op::CboInval => CBIE,
            _ => CBZE,
        };
        if let Err(cause) = self.zicbo_envcfg(mask) {
            return Exec::Trap(Trap::new(cause, u64::from(ins.raw.bits), pc));
        }
        let base = address & !(BLOCK - 1);
        if ins.op == Op::CboZero {
            let pa = match self.translate_data(base, BLOCK, AccessKind::Store, pc, bus) {
                Ok(pa) => pa,
                Err(trap) => return Exec::Trap(trap),
            };
            let (mode, _virt) = self.state.effective_data_priv();
            for i in 0..(BLOCK / 8) {
                let va = base + i * 8;
                let p = pa + i * 8;
                if bus.write(p, 8, 0).is_err() {
                    return Exec::Trap(Trap::new(TrapCause::StoreAccess, va, pc));
                }
                if obs.is_active() {
                    let attrs = bus.memory_attrs(p);
                    obs.access_as(pc, AccessKind::Store, va, 8, Some(0), attrs, mode);
                }
            }
            return Exec::Next(next);
        }
        match self.translate_data(base, BLOCK, AccessKind::Load, pc, bus) {
            Ok(_) => Exec::Next(next),
            Err(_) => match self.translate_data(base, BLOCK, AccessKind::Store, pc, bus) {
                Ok(_) => Exec::Next(next),
                Err(trap) => Exec::Trap(trap),
            },
        }
    }

    /// Fence/address operand as `Option`: x0 means "all" (`None`), otherwise the register
    /// value.
    fn operand_or_all(&self, reg: Option<Reg>) -> Option<u64> {
        match reg {
            Some(reg) if reg != Reg::ZERO => Some(self.state.read_x(reg)),
            _ => None,
        }
    }

    pub(super) fn translate_data(
        &mut self,
        va: u64,
        size: u64,
        access: AccessKind,
        pc: u64,
        bus: &mut impl Bus,
    ) -> Result<u64, Trap> {
        let (mode, virt) = self.state.effective_data_priv();
        let ctx = self.state.translation_context(mode, virt);
        let slot_base = match access {
            AccessKind::Load => Some(0usize),
            AccessKind::Store => Some(256usize),
            _ => None,
        };
        let cache_key = if self.native_dbt && !virt && mode != Privilege::Machine {
            slot_base.map(|base| {
                let mixed = (va >> 12).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                let index = base + ((mixed >> 56) as usize & 255);
                let key = PageTranslationEntry {
                    va_page: va >> 12,
                    va_offset: (va & 0xfff) as u16,
                    width: size.min(8) as u8,
                    satp: self.state.satp,
                    mode,
                    mstatus_flags: self.state.mstatus & (MSTATUS_SUM | MSTATUS_MXR),
                    menvcfg: self.state.menvcfg,
                    tlb_epoch: bus.tlb_epoch(),
                    pa_page: 0,
                };
                (index, key)
            })
        } else {
            None
        };
        if let Some((index, key)) = cache_key
            && let Some(entry) = self.data_page_cache[index]
            && entry.va_page == key.va_page
            && entry.va_offset == key.va_offset
            && entry.width == key.width
            && entry.satp == key.satp
            && entry.mode == key.mode
            && entry.mstatus_flags == key.mstatus_flags
            && entry.menvcfg == key.menvcfg
            && entry.tlb_epoch == key.tlb_epoch
        {
            return Ok(entry.pa_page | (va & 0xfff));
        }
        // QEMU tlb_fill clears guest_phys_fault_addr on entry; a successful translation
        // followed by a bus failure reports two_stage from the mmu index and no indirect
        // guest-physical address.
        self.state.guest_phys_fault_addr = 0;
        self.state.two_stage_lookup = virt;
        self.state.two_stage_indirect_lookup = false;
        match mmu::translate_cached_fault(&self.state, &mut self.tlb, va, size, access, ctx, bus) {
            Ok(pa) => {
                if let Some((index, mut key)) = cache_key {
                    key.tlb_epoch = bus.tlb_epoch();
                    key.pa_page = pa & !0xfff;
                    self.data_page_cache[index] = Some(key);
                }
                Ok(pa)
            }
            Err(fault) => {
                self.state.two_stage_lookup = fault.two_stage;
                self.state.two_stage_indirect_lookup = fault.indirect;
                self.state.guest_phys_fault_addr = fault.guest_phys;
                Err(Trap::new(mmu_fault_cause(access, fault.kind), va, pc))
            }
        }
    }

    /// Load from an effective (virtual) address: page walk/PMP when translation is active,
    /// then the physical Bus. Unaligned accesses that cross a page with paging enabled are
    /// split per byte (each page checked/updated); aligned/within-page accesses use one
    /// translation and one Bus operation. The emitted access event carries the effective VA
    /// and the physical region's memory attributes.
    pub(super) fn read_data(
        &mut self,
        va: u64,
        width: u32,
        pc: u64,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Result<u64, Trap> {
        if let Some(tval) = self
            .state
            .trigger_memory(TriggerMemoryKind::Load, va, width, None, pc)
        {
            return Err(Trap::new(TrapCause::Breakpoint, tval, pc));
        }
        let (mode, virt) = self.state.effective_data_priv();
        let paging = mode != Privilege::Machine && mmu::paging_active(&self.state, virt);
        let crosses_page = (va & 0xfff) + u64::from(width) > 0x1000;
        if paging && crosses_page {
            // Split at the page boundary into at most two segments and translate/PMP-check
            // each segment as a whole (PMP partial-overlap rules must not be weakened by
            // byte-wise checks at a PMP boundary inside one page). Bus accesses are byte-
            // wise because a segment length may be 3/5/6/7 bytes.
            let first = (0x1000 - (va & 0xfff)) as u32;
            let len1 = first.min(width);
            let len2 = width - len1;
            let mut value = 0u64;
            let pa1 = self.translate_data(va, u64::from(len1), AccessKind::Load, pc, bus)?;
            let attrs = bus.memory_attrs(pa1);
            for i in 0..len1 {
                let b = bus.read(pa1 + u64::from(i), 1).map_err(|_| {
                    Trap::new(TrapCause::LoadAccess, va.wrapping_add(u64::from(i)), pc)
                })?;
                value |= (b & 0xff) << (8 * i);
            }
            if len2 > 0 {
                let va2 = va.wrapping_add(u64::from(len1));
                let pa2 = self.translate_data(va2, u64::from(len2), AccessKind::Load, pc, bus)?;
                for i in 0..len2 {
                    let b = bus.read(pa2 + u64::from(i), 1).map_err(|_| {
                        Trap::new(TrapCause::LoadAccess, va2.wrapping_add(u64::from(i)), pc)
                    })?;
                    value |= (b & 0xff) << (8 * (len1 + i));
                }
            }
            if let Some(tval) =
                self.state
                    .trigger_memory(TriggerMemoryKind::Load, va, width, Some(value), pc)
            {
                return Err(Trap::new(TrapCause::Breakpoint, tval, pc));
            }
            if obs.is_active() {
                obs.access_as(pc, AccessKind::Load, va, width, Some(value), attrs, mode);
            }
            return Ok(value);
        }
        let pa = self.translate_data(va, u64::from(width), AccessKind::Load, pc, bus)?;
        let raw = bus
            .read(pa, width)
            .map_err(|_| Trap::new(TrapCause::LoadAccess, va, pc))?;
        if let Some(tval) =
            self.state
                .trigger_memory(TriggerMemoryKind::Load, va, width, Some(raw), pc)
        {
            return Err(Trap::new(TrapCause::Breakpoint, tval, pc));
        }
        if obs.is_active() {
            let attrs = bus.memory_attrs(pa);
            obs.access_as(pc, AccessKind::Load, va, width, Some(raw), attrs, mode);
        }
        Ok(raw)
    }

    /// Store to an effective (virtual) address; mirrors `read_data` (paging split, PMP and
    /// A/D updates via `translate_data`).
    pub(super) fn write_data(
        &mut self,
        va: u64,
        width: u32,
        value: u64,
        pc: u64,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Result<(), Trap> {
        if let Some(tval) =
            self.state
                .trigger_memory(TriggerMemoryKind::Store, va, width, Some(value), pc)
        {
            return Err(Trap::new(TrapCause::Breakpoint, tval, pc));
        }
        let (mode, virt) = self.state.effective_data_priv();
        let paging = mode != Privilege::Machine && mmu::paging_active(&self.state, virt);
        let crosses_page = (va & 0xfff) + u64::from(width) > 0x1000;
        if paging && crosses_page {
            // Mirror read_data: translate/PMP-check the two page segments as whole units,
            // then write bytes (segment lengths may not be 1/2/4/8).
            let first = (0x1000 - (va & 0xfff)) as u32;
            let len1 = first.min(width);
            let len2 = width - len1;
            let pa1 = self.translate_data(va, u64::from(len1), AccessKind::Store, pc, bus)?;
            let attrs = bus.memory_attrs(pa1);
            for i in 0..len1 {
                let b = (value >> (8 * i)) & 0xff;
                bus.write(pa1 + u64::from(i), 1, b).map_err(|_| {
                    Trap::new(TrapCause::StoreAccess, va.wrapping_add(u64::from(i)), pc)
                })?;
            }
            if len2 > 0 {
                let va2 = va.wrapping_add(u64::from(len1));
                let pa2 = self.translate_data(va2, u64::from(len2), AccessKind::Store, pc, bus)?;
                for i in 0..len2 {
                    let b = (value >> (8 * (len1 + i))) & 0xff;
                    bus.write(pa2 + u64::from(i), 1, b).map_err(|_| {
                        Trap::new(TrapCause::StoreAccess, va2.wrapping_add(u64::from(i)), pc)
                    })?;
                }
            }
            if obs.is_active() {
                obs.access_as(pc, AccessKind::Store, va, width, Some(value), attrs, mode);
            }
            return Ok(());
        }
        let pa = self.translate_data(va, u64::from(width), AccessKind::Store, pc, bus)?;
        bus.write(pa, width, value)
            .map_err(|_| Trap::new(TrapCause::StoreAccess, va, pc))?;
        if obs.is_active() {
            let attrs = bus.memory_attrs(pa);
            obs.access_as(pc, AccessKind::Store, va, width, Some(value), attrs, mode);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn load(
        &mut self,
        rd: Reg,
        rs1: Reg,
        imm: i64,
        kind: LoadKind,
        pc: u64,
        next: u64,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Exec {
        let va = self.state.read_x(rs1).wrapping_add(imm as u64);
        match self.read_data(va, kind.width(), pc, bus, obs) {
            Ok(raw) => {
                self.state.write_x(rd, kind.extend(raw));
                Exec::Next(next)
            }
            Err(trap) => Exec::Trap(trap),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn store(
        &mut self,
        rs1: Reg,
        rs2: Reg,
        imm: i64,
        width: u32,
        pc: u64,
        next: u64,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Exec {
        let va = self.state.read_x(rs1).wrapping_add(imm as u64);
        let value = self.state.read_x(rs2);
        match self.write_data(va, width, value, pc, bus, obs) {
            Ok(()) => Exec::Next(next),
            Err(trap) => Exec::Trap(trap),
        }
    }

    /// LR/SC/AMO with address translation, PMP and A/D updates. LR/SC/AMO run with no
    /// interleaving inside one step; the machine invalidates any hart's LR reservation on a
    /// write to an overlapping physical range. SC also checks the reserved value (QEMU models
    /// SC as a cmpxchg), and the reservation is always cleared by SC. AMO and SC translate
    /// as stores (QEMU access type), LR as a load; faults map to load/store page/access causes
    /// using the effective virtual address.
    #[allow(clippy::too_many_arguments)]
    fn exec_atomic(
        &mut self,
        ins: &Instruction,
        a: u64,
        b: u64,
        pc: u64,
        next: u64,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Exec {
        let is_d = matches!(
            ins.op,
            Op::LrD
                | Op::ScD
                | Op::AmoSwapD
                | Op::AmoAddD
                | Op::AmoXorD
                | Op::AmoAndD
                | Op::AmoOrD
                | Op::AmoMinD
                | Op::AmoMaxD
                | Op::AmoMinuD
                | Op::AmoMaxuD
                | Op::AmoCasD
        );
        let is_q = ins.op == Op::AmoCasQ;
        let width = if is_q {
            16
        } else if is_d {
            8
        } else {
            4
        };
        let va = a;
        let rd = ins.rd.unwrap_or(Reg::ZERO);
        let (mode, virt) = self.state.effective_data_priv();
        if matches!(ins.op, Op::LrW | Op::LrD) {
            if let Some(tval) =
                self.state
                    .trigger_memory(TriggerMemoryKind::Load, va, width, None, pc)
            {
                return Exec::Trap(Trap::new(TrapCause::Breakpoint, tval, pc));
            }
            if !va.is_multiple_of(u64::from(width)) {
                // QEMU do_unaligned_access: report a GVA when the access uses a two-stage
                // context and never an indirect guest-physical address.
                self.state.two_stage_lookup = virt;
                self.state.two_stage_indirect_lookup = false;
                return Exec::Trap(Trap::new(TrapCause::LoadMisaligned, va, pc));
            }
            let pa = match self.translate_data(va, u64::from(width), AccessKind::Load, pc, bus) {
                Ok(pa) => pa,
                Err(trap) => return Exec::Trap(trap),
            };
            let raw = match bus.read(pa, width) {
                Ok(v) => v,
                Err(_) => return Exec::Trap(Trap::new(TrapCause::LoadAccess, va, pc)),
            };
            if let Some(tval) =
                self.state
                    .trigger_memory(TriggerMemoryKind::Load, va, width, Some(raw), pc)
            {
                return Exec::Trap(Trap::new(TrapCause::Breakpoint, tval, pc));
            }
            if obs.is_active() {
                let attrs = bus.memory_attrs(pa);
                obs.access_as(pc, AccessKind::Load, va, width, Some(raw), attrs, mode);
            }
            self.state.reservation = Some((va, pa, width, raw));
            bus.set_reservation(self.state.hartid, pa, width);
            let value = if is_d { raw } else { sext32(raw) };
            self.state.write_x(rd, value);
            return Exec::Next(next);
        }
        if let Some(tval) = self
            .state
            .trigger_memory(TriggerMemoryKind::Load, va, width, None, pc)
        {
            return Exec::Trap(Trap::new(TrapCause::Breakpoint, tval, pc));
        }
        if let Some(tval) =
            self.state
                .trigger_memory(TriggerMemoryKind::Store, va, width, Some(b), pc)
        {
            return Exec::Trap(Trap::new(TrapCause::Breakpoint, tval, pc));
        }
        if !va.is_multiple_of(u64::from(width)) {
            self.state.two_stage_lookup = virt;
            self.state.two_stage_indirect_lookup = false;
            return Exec::Trap(Trap::new(TrapCause::StoreMisaligned, va, pc));
        }
        // SC and AMO translate as stores (QEMU access type STORE), including A/D updates.
        let pa = match self.translate_data(va, u64::from(width), AccessKind::Store, pc, bus) {
            Ok(pa) => pa,
            Err(trap) => return Exec::Trap(trap),
        };
        if matches!(ins.op, Op::AmoCasW | Op::AmoCasD | Op::AmoCasQ) {
            return self.exec_amocas(ins, a, b, pa, pc, next, bus, obs, mode, is_q, is_d);
        }
        if matches!(ins.op, Op::ScW | Op::ScD) {
            // SC succeeds only if the reservation matches, the bus has not invalidated it
            // (a write to an overlapping range from any hart clears it), and the value is
            // unchanged (QEMU models this as a cmpxchg; the reservation is always cleared).
            let reserved = self.state.take_reservation();
            let valid = reserved.is_some() && bus.reservation_valid(self.state.hartid);
            bus.clear_reservation(self.state.hartid);
            let mut success = false;
            if valid
                && let Some((ra, rpa, rw, expected)) = reserved
                && ra == va
                && rpa == pa
                && rw == width
            {
                match bus.read(pa, width) {
                    Ok(current) if current == expected => match bus.write(pa, width, b) {
                        Ok(()) => success = true,
                        Err(_) => {
                            return Exec::Trap(Trap::new(TrapCause::StoreAccess, va, pc));
                        }
                    },
                    Ok(_) => {}
                    Err(_) => return Exec::Trap(Trap::new(TrapCause::StoreAccess, va, pc)),
                }
            }
            if success {
                let value = if is_d { b } else { b & 0xffff_ffff };
                if obs.is_active() {
                    let attrs = bus.memory_attrs(pa);
                    obs.access_as(pc, AccessKind::Store, va, width, Some(value), attrs, mode);
                }
                self.state.write_x(rd, 0);
            } else {
                self.state.write_x(rd, 1);
            }
            return Exec::Next(next);
        }
        // AMO: read, compute, write.
        let old = match bus.read(pa, width) {
            Ok(v) => v,
            Err(_) => return Exec::Trap(Trap::new(TrapCause::StoreAccess, va, pc)),
        };
        let new = if is_d {
            match ins.op {
                Op::AmoSwapD => b,
                Op::AmoAddD => old.wrapping_add(b),
                Op::AmoXorD => old ^ b,
                Op::AmoAndD => old & b,
                Op::AmoOrD => old | b,
                Op::AmoMinD => {
                    if (old as i64) < (b as i64) {
                        old
                    } else {
                        b
                    }
                }
                Op::AmoMaxD => {
                    if (old as i64) > (b as i64) {
                        old
                    } else {
                        b
                    }
                }
                Op::AmoMinuD => old.min(b),
                Op::AmoMaxuD => old.max(b),
                _ => unreachable!("non-AMO op in AMO path"),
            }
        } else {
            let old32 = old as u32;
            let b32 = b as u32;
            let new32 = match ins.op {
                Op::AmoSwapW => b32,
                Op::AmoAddW => old32.wrapping_add(b32),
                Op::AmoXorW => old32 ^ b32,
                Op::AmoAndW => old32 & b32,
                Op::AmoOrW => old32 | b32,
                Op::AmoMinW => {
                    if (old32 as i32) < (b32 as i32) {
                        old32
                    } else {
                        b32
                    }
                }
                Op::AmoMaxW => {
                    if (old32 as i32) > (b32 as i32) {
                        old32
                    } else {
                        b32
                    }
                }
                Op::AmoMinuW => old32.min(b32),
                Op::AmoMaxuW => old32.max(b32),
                _ => unreachable!("non-AMO op in AMO path"),
            };
            u64::from(new32)
        };
        if bus.write(pa, width, new).is_err() {
            return Exec::Trap(Trap::new(TrapCause::StoreAccess, va, pc));
        }
        if obs.is_active() {
            let attrs = bus.memory_attrs(pa);
            obs.access_as(pc, AccessKind::Load, va, width, Some(old), attrs, mode);
            obs.access_as(pc, AccessKind::Store, va, width, Some(new), attrs, mode);
        }
        let rd_value = if is_d { old } else { sext32(old) };
        self.state.write_x(rd, rd_value);
        Exec::Next(next)
    }

    /// Execute one F/D instruction (no-op for non-FP ops; callers dispatch only FP ops).
    #[allow(clippy::too_many_arguments)]
    fn exec_fp(
        &mut self,
        ins: &Instruction,
        pc: u64,
        next: u64,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Exec {
        let rd = ins.rd.unwrap_or(Reg::ZERO);
        let imm = ins.imm.and_then(Imm::as_i64).unwrap_or(0);
        let f1 = self.state.read_f(ins.rs1.unwrap_or(Reg::ZERO));
        let f2 = self.state.read_f(ins.rs2.unwrap_or(Reg::ZERO));
        let f3 = self.state.read_f(ins.rs3.unwrap_or(Reg::ZERO));
        let x1 = self.state.read_x(ins.rs1.unwrap_or(Reg::ZERO));
        let illegal = |pc: u64, bits: u32| {
            Exec::Trap(Trap::new(
                TrapCause::IllegalInstruction,
                u64::from(bits),
                pc,
            ))
        };
        match ins.op {
            Op::Flw | Op::Fld => {
                let addr = x1.wrapping_add(imm as u64);
                let width = if ins.op == Op::Flw { 4 } else { 8 };
                match self.read_data(addr, width, pc, bus, obs) {
                    Err(trap) => Exec::Trap(trap),
                    Ok(raw) => {
                        let value = if width == 4 {
                            nanbox_f32(raw as u32)
                        } else {
                            raw
                        };
                        self.state.write_f(rd, value);
                        Exec::Next(next)
                    }
                }
            }
            Op::Fsw | Op::Fsd => {
                let addr = x1.wrapping_add(imm as u64);
                let width = if ins.op == Op::Fsw { 4 } else { 8 };
                let raw = self.state.read_f(ins.rs2.unwrap_or(Reg::ZERO));
                let value = if width == 4 { raw & 0xffff_ffff } else { raw };
                match self.write_data(addr, width, value, pc, bus, obs) {
                    Err(trap) => Exec::Trap(trap),
                    Ok(()) => Exec::Next(next),
                }
            }
            Op::FaddS | Op::FsubS | Op::FmulS | Op::FdivS | Op::FsqrtS => {
                let rm = match self.fp_rm(ins) {
                    Ok(rm) => rm,
                    Err(()) => return illegal(pc, ins.raw.bits),
                };
                let a = unbox_f32(f1);
                let b = unbox_f32(f2);
                let r = match ins.op {
                    Op::FaddS => fp::add_f32(a, b, rm),
                    Op::FsubS => fp::sub_f32(a, b, rm),
                    Op::FmulS => fp::mul_f32(a, b, rm),
                    Op::FdivS => fp::div_f32(a, b, rm),
                    _ => fp::sqrt_f32(a, rm),
                };
                self.fp_accrue(r.flags);
                self.state.write_f(rd, nanbox_f32(r.value));
                Exec::Next(next)
            }
            Op::FmaddS | Op::FmsubS | Op::FnmsubS | Op::FnmaddS => {
                let rm = match self.fp_rm(ins) {
                    Ok(rm) => rm,
                    Err(()) => return illegal(pc, ins.raw.bits),
                };
                let a = unbox_f32(f1);
                let b = unbox_f32(f2);
                let c = unbox_f32(f3);
                let r = match ins.op {
                    Op::FmaddS => fp::fma_f32(a, b, c, rm),
                    Op::FmsubS => {
                        // fmsub = a*b - c; fnmadd = -(a*b) - c; fnmsub = -(a*b) + c.
                        let c_neg = c ^ 0x8000_0000;
                        fp::fma_f32(a, b, c_neg, rm)
                    }
                    Op::FnmsubS => {
                        // fnmsub = -(a*b) + c
                        let a_neg = a ^ 0x8000_0000;
                        fp::fma_f32(a_neg, b, c, rm)
                    }
                    _ => {
                        // fnmadd = -(a*b) - c
                        let a_neg = a ^ 0x8000_0000;
                        let c_neg = c ^ 0x8000_0000;
                        fp::fma_f32(a_neg, b, c_neg, rm)
                    }
                };
                self.fp_accrue(r.flags);
                self.state.write_f(rd, nanbox_f32(r.value));
                Exec::Next(next)
            }
            Op::FaddD | Op::FsubD | Op::FmulD | Op::FdivD | Op::FsqrtD => {
                let rm = match self.fp_rm(ins) {
                    Ok(rm) => rm,
                    Err(()) => return illegal(pc, ins.raw.bits),
                };
                let r = match ins.op {
                    Op::FaddD => fp::add_f64(f1, f2, rm),
                    Op::FsubD => fp::sub_f64(f1, f2, rm),
                    Op::FmulD => fp::mul_f64(f1, f2, rm),
                    Op::FdivD => fp::div_f64(f1, f2, rm),
                    _ => fp::sqrt_f64(f1, rm),
                };
                self.fp_accrue(r.flags);
                self.state.write_f(rd, r.value);
                Exec::Next(next)
            }
            Op::FmaddD | Op::FmsubD | Op::FnmsubD | Op::FnmaddD => {
                let rm = match self.fp_rm(ins) {
                    Ok(rm) => rm,
                    Err(()) => return illegal(pc, ins.raw.bits),
                };
                let r = match ins.op {
                    Op::FmaddD => fp::fma_f64(f1, f2, f3, rm),
                    Op::FmsubD => fp::fma_f64(f1, f2, f3 ^ (1 << 63), rm),
                    Op::FnmsubD => fp::fma_f64(f1 ^ (1 << 63), f2, f3, rm),
                    _ => fp::fma_f64(f1 ^ (1 << 63), f2, f3 ^ (1 << 63), rm),
                };
                self.fp_accrue(r.flags);
                self.state.write_f(rd, r.value);
                Exec::Next(next)
            }
            Op::FsgnjS | Op::FsgnjnS | Op::FsgnjxS | Op::FsgnjD | Op::FsgnjnD | Op::FsgnjxD => {
                let s = matches!(ins.op, Op::FsgnjS | Op::FsgnjnS | Op::FsgnjxS);
                if s {
                    let a = unbox_f32(f1);
                    let b = unbox_f32(f2);
                    let sign = 0x8000_0000u32;
                    let mag = 0x7fff_ffffu32;
                    let v = match ins.op {
                        Op::FsgnjS => (a & mag) | (b & sign),
                        Op::FsgnjnS => (a & mag) | ((!b) & sign),
                        _ => (a & mag) | ((a ^ b) & sign),
                    };
                    self.state.write_f(rd, nanbox_f32(v));
                } else {
                    let sign = 1u64 << 63;
                    let mag = !sign;
                    let v = match ins.op {
                        Op::FsgnjD => (f1 & mag) | (f2 & sign),
                        Op::FsgnjnD => (f1 & mag) | ((!f2) & sign),
                        _ => (f1 & mag) | ((f1 ^ f2) & sign),
                    };
                    self.state.write_f(rd, v);
                }
                Exec::Next(next)
            }
            Op::FminS | Op::FmaxS => {
                let a = unbox_f32(f1);
                let b = unbox_f32(f2);
                let r = if ins.op == Op::FminS {
                    fp::min_f32(a, b)
                } else {
                    fp::max_f32(a, b)
                };
                self.fp_accrue(r.flags);
                self.state.write_f(rd, nanbox_f32(r.value));
                Exec::Next(next)
            }
            Op::FminD | Op::FmaxD => {
                let r = if ins.op == Op::FminD {
                    fp::min_f64(f1, f2)
                } else {
                    fp::max_f64(f1, f2)
                };
                self.fp_accrue(r.flags);
                self.state.write_f(rd, r.value);
                Exec::Next(next)
            }
            Op::FeqS | Op::FltS | Op::FleS => {
                let a = unbox_f32(f1);
                let b = unbox_f32(f2);
                let r = match ins.op {
                    Op::FeqS => fp::eq_f32(a, b),
                    Op::FltS => fp::lt_f32(a, b),
                    _ => fp::le_f32(a, b),
                };
                self.fp_accrue(r.flags);
                self.state.write_x(rd, u64::from(r.value));
                Exec::Next(next)
            }
            Op::FeqD | Op::FltD | Op::FleD => {
                let r = match ins.op {
                    Op::FeqD => fp::eq_f64(f1, f2),
                    Op::FltD => fp::lt_f64(f1, f2),
                    _ => fp::le_f64(f1, f2),
                };
                self.fp_accrue(r.flags);
                self.state.write_x(rd, u64::from(r.value));
                Exec::Next(next)
            }
            Op::FclassS => {
                self.state
                    .write_x(rd, u64::from(fp::classify_f32(unbox_f32(f1))));
                Exec::Next(next)
            }
            Op::FclassD => {
                self.state.write_x(rd, u64::from(fp::classify_f64(f1)));
                Exec::Next(next)
            }
            Op::FmvXW => {
                self.state.write_x(rd, sext32(f1));
                Exec::Next(next)
            }
            Op::FmvXD => {
                self.state.write_x(rd, f1);
                Exec::Next(next)
            }
            Op::FmvWX => {
                self.state.write_f(rd, nanbox_f32(x1 as u32));
                Exec::Next(next)
            }
            Op::FmvDX => {
                self.state.write_f(rd, x1);
                Exec::Next(next)
            }
            Op::FcvtWS
            | Op::FcvtWuS
            | Op::FcvtLS
            | Op::FcvtLuS
            | Op::FcvtWD
            | Op::FcvtWuD
            | Op::FcvtLD
            | Op::FcvtLuD => {
                let rm = match self.fp_rm(ins) {
                    Ok(rm) => rm,
                    Err(()) => return illegal(pc, ins.raw.bits),
                };
                let s = matches!(ins.op, Op::FcvtWS | Op::FcvtWuS | Op::FcvtLS | Op::FcvtLuS);
                let r = match (s, ins.op) {
                    (true, Op::FcvtWS) => {
                        let v = fp::f32_to_i32(unbox_f32(f1), rm);
                        (v.value as i64 as u64, v.flags)
                    }
                    (true, Op::FcvtWuS) => {
                        let v = fp::f32_to_u32(unbox_f32(f1), rm);
                        (sext32(u64::from(v.value)), v.flags)
                    }
                    (true, Op::FcvtLS) => {
                        let v = fp::f32_to_i64(unbox_f32(f1), rm);
                        (v.value as u64, v.flags)
                    }
                    (true, Op::FcvtLuS) => {
                        let v = fp::f32_to_u64(unbox_f32(f1), rm);
                        (v.value, v.flags)
                    }
                    (false, Op::FcvtWD) => {
                        let v = fp::f64_to_i32(f1, rm);
                        (v.value as i64 as u64, v.flags)
                    }
                    (false, Op::FcvtWuD) => {
                        let v = fp::f64_to_u32(f1, rm);
                        (sext32(u64::from(v.value)), v.flags)
                    }
                    (false, Op::FcvtLD) => {
                        let v = fp::f64_to_i64(f1, rm);
                        (v.value as u64, v.flags)
                    }
                    _ => {
                        let v = fp::f64_to_u64(f1, rm);
                        (v.value, v.flags)
                    }
                };
                self.fp_accrue(r.1);
                self.state.write_x(rd, r.0);
                Exec::Next(next)
            }
            Op::FcvtSW
            | Op::FcvtSWu
            | Op::FcvtSL
            | Op::FcvtSLu
            | Op::FcvtDW
            | Op::FcvtDWu
            | Op::FcvtDL
            | Op::FcvtDLu => {
                let rm = match self.fp_rm(ins) {
                    Ok(rm) => rm,
                    Err(()) => return illegal(pc, ins.raw.bits),
                };
                let to_d = matches!(ins.op, Op::FcvtDW | Op::FcvtDWu | Op::FcvtDL | Op::FcvtDLu);
                if to_d {
                    let r = match ins.op {
                        Op::FcvtDW => fp::i32_to_f64(x1 as i32, rm),
                        Op::FcvtDWu => fp::u32_to_f64(x1 as u32, rm),
                        Op::FcvtDL => fp::i64_to_f64(x1 as i64, rm),
                        _ => fp::u64_to_f64(x1, rm),
                    };
                    self.fp_accrue(r.flags);
                    self.state.write_f(rd, r.value);
                } else {
                    let r = match ins.op {
                        Op::FcvtSW => fp::i32_to_f32(x1 as i32, rm),
                        Op::FcvtSWu => fp::u32_to_f32(x1 as u32, rm),
                        Op::FcvtSL => fp::i64_to_f32(x1 as i64, rm),
                        _ => fp::u64_to_f32(x1, rm),
                    };
                    self.fp_accrue(r.flags);
                    self.state.write_f(rd, nanbox_f32(r.value));
                }
                Exec::Next(next)
            }
            Op::FcvtSD | Op::FcvtDS => {
                let rm = match self.fp_rm(ins) {
                    Ok(rm) => rm,
                    Err(()) => return illegal(pc, ins.raw.bits),
                };
                if ins.op == Op::FcvtSD {
                    let r = fp::f64_to_f32(f1, rm);
                    self.fp_accrue(r.flags);
                    self.state.write_f(rd, nanbox_f32(r.value));
                } else {
                    let r = fp::f32_to_f64(unbox_f32(f1));
                    self.fp_accrue(r.flags);
                    self.state.write_f(rd, r.value);
                }
                Exec::Next(next)
            }
            _ => unreachable!("exec_fp called for a non-FP op"),
        }
    }

    /// Resolve a static/dynamic rounding mode; reserved dynamic frm values are illegal.
    fn fp_rm(&self, ins: &Instruction) -> Result<u8, ()> {
        let rm = ins.imm.and_then(Imm::rm).unwrap_or(7);
        let rm = if rm == 7 {
            ((self.state.fcsr >> 5) & 0x7) as u8
        } else {
            rm
        };
        if rm > 4 { Err(()) } else { Ok(rm) }
    }

    /// OR exception flags into fflags and mark mstatus.FS dirty.
    ///
    /// isa::fp uses the constants NX=1, DZ=2, OF=4, UF=8, NV=16; architectural fflags order
    /// is NX=bit0, UF=bit1, OF=bit2, DZ=bit3, NV=bit4, so translate before accruing.
    fn fp_accrue(&mut self, module_flags: u8) {
        let mut f = 0u32;
        if module_flags & fp::NX != 0 {
            f |= 1 << 0;
        }
        if module_flags & fp::UF != 0 {
            f |= 1 << 1;
        }
        if module_flags & fp::OF != 0 {
            f |= 1 << 2;
        }
        if module_flags & fp::DZ != 0 {
            f |= 1 << 3;
        }
        if module_flags & fp::NV != 0 {
            f |= 1 << 4;
        }
        let old = self.state.fcsr & 0x1f;
        self.state.fcsr = (self.state.fcsr & !0x1f) | (old | f);
        self.state.mark_fs_dirty();
    }

    fn exec_csr(&mut self, ins: &Instruction, pc: u64, next: u64, bus: &mut impl Bus) -> Exec {
        let raw = u64::from(ins.raw.bits);
        let Some(csr) = ins.csr else {
            return Exec::Trap(Trap::new(TrapCause::IllegalInstruction, raw, pc));
        };
        let illegal_trap = || Exec::Trap(Trap::new(TrapCause::IllegalInstruction, raw, pc));
        let is_imm = matches!(ins.op, Op::Csrrwi | Op::Csrrsi | Op::Csrrci);
        let src = if is_imm {
            u64::from(ins.imm.and_then(Imm::zimm).unwrap_or(0))
        } else {
            self.state.read_x(ins.rs1.unwrap_or(Reg::ZERO))
        };
        let rs1_is_zero = ins.rs1 == Some(Reg::ZERO);
        let zimm_is_zero = is_imm && src == 0;
        let do_write = match ins.op {
            Op::Csrrw | Op::Csrrwi => true,
            Op::Csrrs | Op::Csrrc => !rs1_is_zero,
            Op::Csrrsi | Op::Csrrci => !zimm_is_zero,
            _ => false,
        };
        if self.profile().contains(Extension::H) {
            // QEMU riscv_csrrw_check + csr handler under H: raw `(new_val, wr_mask)` RMW for
            // the interrupt/delegation CSRs and merged read-modify-write otherwise. A
            // predicate or privilege failure targeting a VS/H-relative CSR raises a
            // virtual-instruction trap; all other failures are illegal instructions.
            let (new_val, wr_mask) = if do_write {
                match ins.op {
                    Op::Csrrw | Op::Csrrwi => (src, u64::MAX),
                    Op::Csrrs | Op::Csrrsi => (u64::MAX, src),
                    Op::Csrrc | Op::Csrrci => (0, src),
                    _ => unreachable!(),
                }
            } else {
                (u64::MAX, 0)
            };
            let outcome = match self.state.h_csr_rmw(csr, new_val, wr_mask, do_write) {
                Ok(o) => o,
                Err(CsrError::VirtualInstruction(_)) => {
                    return Exec::Trap(Trap::new(TrapCause::VirtualInstruction, raw, pc));
                }
                Err(_) => return illegal_trap(),
            };
            let old = match outcome {
                AiaOutcome::Done(v) => v,
                AiaOutcome::Imsic {
                    privilege,
                    virt,
                    vgein,
                    isel,
                    new_val,
                    wr_mask,
                } => match bus.imsic_rmw(
                    self.state.hartid(),
                    privilege,
                    virt,
                    u32::from(vgein),
                    isel,
                    new_val,
                    wr_mask,
                ) {
                    Ok(v) => v,
                    Err(_) => {
                        return Exec::Trap(Trap::new(
                            if self.state.virtual_enabled && virt {
                                TrapCause::VirtualInstruction
                            } else {
                                TrapCause::IllegalInstruction
                            },
                            raw,
                            pc,
                        ));
                    }
                },
                AiaOutcome::Vstopi { query_gein } => {
                    let topei = if ins.rd == Some(Reg::ZERO) {
                        None
                    } else {
                        query_gein.and_then(|gein| {
                            match bus.imsic_rmw(
                                self.state.hartid(),
                                Privilege::Supervisor,
                                true,
                                u32::from(gein),
                                ISELECT_IMSIC_TOPEI,
                                0,
                                0,
                            ) {
                                Ok(v) if v != 0 => Some(v),
                                _ => None,
                            }
                        })
                    };
                    self.state.h_aia_vstopi_value(topei)
                }
            };
            if do_write && (is_pmp_csr(csr) || is_xatp_csr(csr)) {
                self.flush_tlb();
            }
            if let Some(rd) = ins.rd {
                self.state.write_x(rd, old);
            }
            return Exec::Next(next);
        }
        if is_aia_csr(csr) {
            // QEMU CSR instructions pass raw `(new_val, wr_mask)` to AIA RMW handlers:
            // CSRRW writes all bits; CSRRS sets the rs1/zimm bits; CSRRC clears them.
            let (new_val, wr_mask) = if do_write {
                match ins.op {
                    Op::Csrrw | Op::Csrrwi => (src, u64::MAX),
                    Op::Csrrs | Op::Csrrsi => (u64::MAX, src),
                    Op::Csrrc | Op::Csrrci => (0, src),
                    _ => unreachable!(),
                }
            } else {
                (u64::MAX, 0)
            };
            // QEMU's read-only check uses the instruction's write intent (rs1 != x0 or a
            // write form), so a write-intent CSRRS with a zero source still traps.
            if do_write
                && isa::csr::lookup_profile(csr, self.state.profile)
                    .is_some_and(|spec| spec.read_only)
            {
                return illegal_trap();
            }
            let outcome = self.state.aia_rmw(csr, new_val, wr_mask);
            let old = match outcome {
                Ok(AiaOutcome::Done(old)) => old,
                Ok(AiaOutcome::Imsic {
                    privilege,
                    virt,
                    vgein,
                    isel,
                    new_val,
                    wr_mask,
                }) => match bus.imsic_rmw(
                    self.state.hartid(),
                    privilege,
                    virt,
                    u32::from(vgein),
                    isel,
                    new_val,
                    wr_mask,
                ) {
                    Ok(old) => old,
                    Err(_) => return illegal_trap(),
                },
                Ok(AiaOutcome::Vstopi { .. }) | Err(_) => return illegal_trap(),
            };
            if let Some(rd) = ins.rd {
                self.state.write_x(rd, old);
            }
            return Exec::Next(next);
        }
        let old = match self.state.csr_read(csr) {
            Ok(v) => v,
            Err(_) => return illegal_trap(),
        };
        let new = match ins.op {
            Op::Csrrw | Op::Csrrwi => src,
            Op::Csrrs | Op::Csrrsi => old | src,
            Op::Csrrc | Op::Csrrci => old & !src,
            _ => unreachable!(),
        };
        if do_write {
            if self.state.csr_write(csr, new).is_err() {
                return illegal_trap();
            }
            if is_pmp_csr(csr) {
                self.flush_tlb();
            }
        }
        if let Some(rd) = ins.rd {
            self.state.write_x(rd, old);
        }
        Exec::Next(next)
    }
}

/// NaN-box a binary32 result into an f-register (upper 32 bits all ones).
fn nanbox_f32(bits: u32) -> u64 {
    0xffff_ffff_0000_0000 | u64::from(bits)
}

/// Unbox a binary32 operand; a non-NaN-boxed value is treated as canonical qNaN (QEMU).
fn unbox_f32(raw: u64) -> u32 {
    if (raw >> 32) == 0xffff_ffff {
        raw as u32
    } else {
        0x7fc0_0000
    }
}

/// Load width and sign-extension policy; keeps load dispatch readable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LoadKind {
    Lb,
    Lh,
    Lw,
    Ld,
    Lbu,
    Lhu,
    Lwu,
}

impl LoadKind {
    const fn width(self) -> u32 {
        match self {
            LoadKind::Lb | LoadKind::Lbu => 1,
            LoadKind::Lh | LoadKind::Lhu => 2,
            LoadKind::Lw | LoadKind::Lwu => 4,
            LoadKind::Ld => 8,
        }
    }

    const fn extend(self, raw: u64) -> u64 {
        match self {
            LoadKind::Lb => (raw as u8 as i8 as i64) as u64,
            LoadKind::Lh => (raw as u16 as i16 as i64) as u64,
            LoadKind::Lw => (raw as u32 as i32 as i64) as u64,
            LoadKind::Ld | LoadKind::Lbu | LoadKind::Lhu | LoadKind::Lwu => raw,
        }
    }
}

/// Execute one Zba/Zbb/Zbs integer operation (pure bit-level semantics).
fn exec_b(op: Op, a: u64, b: u64, imm: Option<Imm>) -> u64 {
    let sh = imm.and_then(Imm::shamt).unwrap_or(0);
    match op {
        Op::Sh1Add => a.wrapping_shl(1).wrapping_add(b),
        Op::Sh2Add => a.wrapping_shl(2).wrapping_add(b),
        Op::Sh3Add => a.wrapping_shl(3).wrapping_add(b),
        Op::Sh1AddUw => u64::from(a as u32).wrapping_shl(1).wrapping_add(b),
        Op::Sh2AddUw => u64::from(a as u32).wrapping_shl(2).wrapping_add(b),
        Op::Sh3AddUw => u64::from(a as u32).wrapping_shl(3).wrapping_add(b),
        Op::AddUw => u64::from(a as u32).wrapping_add(b),
        Op::SlliUw => u64::from(a as u32).wrapping_shl(sh),
        Op::Andn => a & !b,
        Op::Orn => a | !b,
        Op::Xnor => !(a ^ b),
        Op::Clz => u64::from(a.leading_zeros()),
        Op::Ctz => u64::from(a.trailing_zeros()),
        Op::Cpop => u64::from(a.count_ones()),
        Op::Clzw => u64::from((a as u32).leading_zeros()),
        Op::Ctzw => u64::from((a as u32).trailing_zeros()),
        Op::Cpopw => u64::from((a as u32).count_ones()),
        Op::Max => {
            if (a as i64) > (b as i64) {
                a
            } else {
                b
            }
        }
        Op::Maxu => a.max(b),
        Op::Min => {
            if (a as i64) < (b as i64) {
                a
            } else {
                b
            }
        }
        Op::Minu => a.min(b),
        Op::SextB => (a as u8 as i8 as i64) as u64,
        Op::SextH => (a as u16 as i16 as i64) as u64,
        Op::ZextH => u64::from(a as u16),
        Op::Rol => a.rotate_left((b & 63) as u32),
        Op::Ror => a.rotate_right((b & 63) as u32),
        Op::Rori => a.rotate_right(sh & 63),
        Op::Rolw => sext32(u64::from((a as u32).rotate_left((b & 31) as u32))),
        Op::Rorw => sext32(u64::from((a as u32).rotate_right((b & 31) as u32))),
        Op::Roriw => sext32(u64::from((a as u32).rotate_right(sh & 31))),
        Op::OrcB => {
            let mut v = a;
            for i in 0..8 {
                if ((a >> (i * 8)) & 0xff) != 0 {
                    v |= 0xffu64 << (i * 8);
                }
            }
            v
        }
        Op::Rev8 => a.swap_bytes(),
        Op::Bclr => a & !(1u64 << (b & 63)),
        Op::Bclri => a & !(1u64 << (sh & 63)),
        Op::Bext => (a >> (b & 63)) & 1,
        Op::Bexti => (a >> (sh & 63)) & 1,
        Op::Binv => a ^ (1u64 << (b & 63)),
        Op::Binvi => a ^ (1u64 << (sh & 63)),
        Op::Bset => a | (1u64 << (b & 63)),
        Op::Bseti => a | (1u64 << (sh & 63)),
        Op::Clmulr => {
            let mut out = 0u64;
            for i in 0..64u32 {
                if (b >> i) & 1 != 0 {
                    out ^= a >> (63 - i);
                }
            }
            out
        }
        Op::CzeroEqz => {
            if b == 0 {
                0
            } else {
                a
            }
        }
        Op::CzeroNez => {
            if b != 0 {
                0
            } else {
                a
            }
        }
        _ => unreachable!("exec_b called for non-bitmanip op"),
    }
}

fn sext32(v: u64) -> u64 {
    (v as u32 as i32 as i64) as u64
}

fn div64(a: u64, b: u64) -> u64 {
    if b == 0 {
        u64::MAX
    } else if a == i64::MIN as u64 && b == u64::MAX {
        a
    } else {
        (a as i64).wrapping_div(b as i64) as u64
    }
}

fn rem64(a: u64, b: u64) -> u64 {
    if b == 0 {
        a
    } else if a == i64::MIN as u64 && b == u64::MAX {
        0
    } else {
        (a as i64).wrapping_rem(b as i64) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn division_edges_match_riscv() {
        assert_eq!(div64(7, 0), u64::MAX);
        assert_eq!(rem64(7, 0), 7);
        assert_eq!(div64(i64::MIN as u64, u64::MAX), i64::MIN as u64);
        assert_eq!(rem64(i64::MIN as u64, u64::MAX), 0);
        assert_eq!(div64(7, 2), 3);
        assert_eq!(rem64(7, 2), 1);
    }

    #[test]
    fn sign_extend_helpers() {
        assert_eq!(sext32(0xffff_ffff), u64::MAX);
        assert_eq!(sext32(0x7fff_ffff), 0x7fff_ffff);
        assert_eq!(sext32(0x8000_0000), 0xffff_ffff_8000_0000);
    }

    #[test]
    fn unpriv_breadth_bitmanip_ops() {
        // Zbc clmulr: bit i of b selects a >> (63 - i).
        assert_eq!(exec_b(Op::Clmulr, 0, u64::MAX, None), 0);
        assert_eq!(exec_b(Op::Clmulr, 1, 1, None), 0);
        assert_eq!(exec_b(Op::Clmulr, 1, 1u64 << 63, None), 1);
        assert_eq!(exec_b(Op::Clmulr, 1u64 << 63, 1, None), 1);
        assert_eq!(exec_b(Op::Clmulr, 0x8000_0000_0000_0001, 3, None), 3);
        // Zicond czero.eqz/czero.nez: result is rs1 iff the condition holds, else 0.
        assert_eq!(exec_b(Op::CzeroEqz, 0x1234, 0, None), 0);
        assert_eq!(exec_b(Op::CzeroEqz, 0x1234, 7, None), 0x1234);
        assert_eq!(exec_b(Op::CzeroNez, 0x1234, 0, None), 0x1234);
        assert_eq!(exec_b(Op::CzeroNez, 0x1234, 7, None), 0);
        // slli.uw zero-extends the low 32 bits and shifts by the 6-bit shamt.
        for (sh, expected) in [
            (0u32, 0x0000_0000_ffff_ffffu64),
            (31, 0x7fff_ffff_8000_0000),
            (32, 0xffff_ffff_0000_0000),
            (39, 0xffff_ff80_0000_0000),
            (43, 0xffff_f800_0000_0000),
            (63, 0x8000_0000_0000_0000),
        ] {
            assert_eq!(
                exec_b(Op::SlliUw, u64::MAX, 0, Some(Imm::Shamt(sh))),
                expected,
                "slli.uw shamt {sh}"
            );
        }
        assert_eq!(
            exec_b(Op::SlliUw, 0x2121_2121, 0, Some(Imm::Shamt(43))),
            0x0909_0800_0000_0000
        );
    }
}
