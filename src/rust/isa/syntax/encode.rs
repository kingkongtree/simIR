// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed Instruction -> 32-bit word encoder.
//!
//! Used for round-trip tests, fixture generation and future binary IR/caches. It accepts
//! only typed Instructions (normally produced by the decoder) and rejects missing,
//! ill-typed or out-of-range operands instead of silently truncating them; it is not an
//! assembler and does not resolve pseudo-instructions or labels. Opcode/funct fields are
//! fixed by the Op variant; decode validates reserved encodings.

use std::fmt;

use crate::fields::{enc_b, enc_i, enc_j, enc_r, enc_s, enc_u};
use crate::types::{Imm, Instruction, Op};

/// Encode failure for an invalid operand combination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodeError {
    MissingOperand(&'static str),
    BadOperand(&'static str),
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EncodeError::MissingOperand(x) => write!(f, "missing operand: {x}"),
            EncodeError::BadOperand(x) => write!(f, "bad operand: {x}"),
        }
    }
}

impl std::error::Error for EncodeError {}

fn rd(ins: &Instruction) -> Result<u32, EncodeError> {
    ins.rd
        .map(|r| r.bits())
        .ok_or(EncodeError::MissingOperand("rd"))
}

fn rs1(ins: &Instruction) -> Result<u32, EncodeError> {
    ins.rs1
        .map(|r| r.bits())
        .ok_or(EncodeError::MissingOperand("rs1"))
}

fn rs2(ins: &Instruction) -> Result<u32, EncodeError> {
    ins.rs2
        .map(|r| r.bits())
        .ok_or(EncodeError::MissingOperand("rs2"))
}

fn imm_i(ins: &Instruction) -> Result<u32, EncodeError> {
    match ins.imm {
        Some(Imm::I(v)) if (-2048..=2047).contains(&v) => Ok(v as u32),
        Some(Imm::I(_)) => Err(EncodeError::BadOperand("I-imm range")),
        _ => Err(EncodeError::MissingOperand("I-imm")),
    }
}

fn imm_s(ins: &Instruction) -> Result<u32, EncodeError> {
    match ins.imm {
        Some(Imm::S(v)) if (-2048..=2047).contains(&v) => Ok(v as u32),
        Some(Imm::S(_)) => Err(EncodeError::BadOperand("S-imm range")),
        _ => Err(EncodeError::MissingOperand("S-imm")),
    }
}

fn imm_b(ins: &Instruction) -> Result<u32, EncodeError> {
    match ins.imm {
        Some(Imm::B(v)) if (-4096..=4094).contains(&v) && v % 2 == 0 => Ok(v as u32),
        Some(Imm::B(_)) => Err(EncodeError::BadOperand("B-imm range/alignment")),
        _ => Err(EncodeError::MissingOperand("B-imm")),
    }
}

fn imm_u(ins: &Instruction) -> Result<u32, EncodeError> {
    match ins.imm {
        Some(Imm::U(v)) if (i32::MIN as i64..=i32::MAX as i64).contains(&v) && v & 0xfff == 0 => {
            Ok(v as u32)
        }
        Some(Imm::U(_)) => Err(EncodeError::BadOperand("U-imm range/alignment")),
        _ => Err(EncodeError::MissingOperand("U-imm")),
    }
}

fn imm_j(ins: &Instruction) -> Result<u32, EncodeError> {
    match ins.imm {
        Some(Imm::J(v)) if (-1_048_576..=1_048_574).contains(&v) && v % 2 == 0 => Ok(v as u32),
        Some(Imm::J(_)) => Err(EncodeError::BadOperand("J-imm range/alignment")),
        _ => Err(EncodeError::MissingOperand("J-imm")),
    }
}

fn zimm(ins: &Instruction) -> Result<u32, EncodeError> {
    match ins.imm {
        Some(Imm::Zimm(v)) if v <= 31 => Ok(u32::from(v)),
        Some(Imm::I(v)) if (0..=31).contains(&v) => Ok(v as u32),
        _ => Err(EncodeError::BadOperand("CSR zimm (0..=31)")),
    }
}

fn shamt(ins: &Instruction, max: u32) -> Result<u32, EncodeError> {
    match ins.imm {
        Some(Imm::Shamt(v)) if v <= max => Ok(v),
        _ => Err(EncodeError::BadOperand("shamt")),
    }
}

fn op_r(ins: &Instruction, funct7: u32, funct3: u32, opcode: u32) -> Result<u32, EncodeError> {
    Ok(enc_r(
        funct7,
        rs2(ins)?,
        rs1(ins)?,
        funct3,
        rd(ins)?,
        opcode,
    ))
}

fn op_i(ins: &Instruction, funct3: u32, opcode: u32) -> Result<u32, EncodeError> {
    Ok(enc_i(imm_i(ins)?, rs1(ins)?, funct3, rd(ins)?, opcode))
}

fn op_s(ins: &Instruction, funct3: u32) -> Result<u32, EncodeError> {
    Ok(enc_s(imm_s(ins)?, rs2(ins)?, rs1(ins)?, funct3, 0x23))
}

fn branch(ins: &Instruction, funct3: u32) -> Result<u32, EncodeError> {
    Ok(enc_b(imm_b(ins)?, rs2(ins)?, rs1(ins)?, funct3, 0x63))
}

fn load(ins: &Instruction, funct3: u32) -> Result<u32, EncodeError> {
    op_i(ins, funct3, 0x03)
}

fn store(ins: &Instruction, funct3: u32) -> Result<u32, EncodeError> {
    op_s(ins, funct3)
}

fn muldiv(ins: &Instruction, funct3: u32, opcode: u32, funct7: u32) -> Result<u32, EncodeError> {
    op_r(ins, funct7, funct3, opcode)
}

/// Encode a typed instruction to its 32-bit word.
fn ame_r3(ins: &Instruction, funct7: u32) -> Result<u32, EncodeError> {
    if ins.rs3.is_some() || ins.imm.is_some() || ins.csr.is_some() {
        return Err(EncodeError::BadOperand("ame r3 operands"));
    }
    op_r(ins, funct7, 0, 0x2b)
}

fn ame_r2(ins: &Instruction, funct7: u32, xfunct5: u32) -> Result<u32, EncodeError> {
    if ins.rs2.is_some() || ins.rs3.is_some() || ins.imm.is_some() || ins.csr.is_some() {
        return Err(EncodeError::BadOperand("ame r2 operands"));
    }
    Ok(enc_r(funct7, xfunct5, rs1(ins)?, 0, rd(ins)?, 0x2b))
}

fn ame_r1(ins: &Instruction, selector: u32) -> Result<u32, EncodeError> {
    if ins.rs1.is_some()
        || ins.rs2.is_some()
        || ins.rs3.is_some()
        || ins.imm.is_some()
        || ins.csr.is_some()
    {
        return Err(EncodeError::BadOperand("ame r1 operands"));
    }
    Ok(enc_r(0x53, 0, selector, 0, rd(ins)?, 0x2b))
}

pub fn encode(ins: &Instruction) -> Result<u32, EncodeError> {
    match ins.op {
        Op::Lui => Ok(enc_u(imm_u(ins)?, rd(ins)?, 0x37)),
        Op::Auipc => Ok(enc_u(imm_u(ins)?, rd(ins)?, 0x17)),
        Op::Jal => Ok(enc_j(imm_j(ins)?, rd(ins)?, 0x6f)),
        Op::Jalr => op_i(ins, 0, 0x67),
        Op::Beq => branch(ins, 0),
        Op::Bne => branch(ins, 1),
        Op::Blt => branch(ins, 4),
        Op::Bge => branch(ins, 5),
        Op::Bltu => branch(ins, 6),
        Op::Bgeu => branch(ins, 7),
        Op::Lb => load(ins, 0),
        Op::Lh => load(ins, 1),
        Op::Lw => load(ins, 2),
        Op::Ld => load(ins, 3),
        Op::Lbu => load(ins, 4),
        Op::Lhu => load(ins, 5),
        Op::Lwu => load(ins, 6),
        Op::Sb => store(ins, 0),
        Op::Sh => store(ins, 1),
        Op::Sw => store(ins, 2),
        Op::Sd => store(ins, 3),
        Op::Addi => op_i(ins, 0, 0x13),
        Op::Slti => op_i(ins, 2, 0x13),
        Op::Sltiu => op_i(ins, 3, 0x13),
        Op::Xori => op_i(ins, 4, 0x13),
        Op::Ori => op_i(ins, 6, 0x13),
        Op::Andi => op_i(ins, 7, 0x13),
        Op::Slli => shift_imm(ins, 0x00, 1),
        Op::Srli => shift_imm(ins, 0x00, 5),
        Op::Srai => shift_imm(ins, 0x10, 5),
        Op::Add => op_r(ins, 0x00, 0, 0x33),
        Op::Sub => op_r(ins, 0x20, 0, 0x33),
        Op::Sll => op_r(ins, 0x00, 1, 0x33),
        Op::Slt => op_r(ins, 0x00, 2, 0x33),
        Op::Sltu => op_r(ins, 0x00, 3, 0x33),
        Op::Xor => op_r(ins, 0x00, 4, 0x33),
        Op::Srl => op_r(ins, 0x00, 5, 0x33),
        Op::Sra => op_r(ins, 0x20, 5, 0x33),
        Op::Or => op_r(ins, 0x00, 6, 0x33),
        Op::And => op_r(ins, 0x00, 7, 0x33),
        Op::Addiw => op_i(ins, 0, 0x1b),
        Op::Slliw => shift_imm32(ins, 0x00, 1),
        Op::Srliw => shift_imm32(ins, 0x00, 5),
        Op::Sraiw => shift_imm32(ins, 0x20, 5),
        Op::Addw => op_r(ins, 0x00, 0, 0x3b),
        Op::Subw => op_r(ins, 0x20, 0, 0x3b),
        Op::Sllw => op_r(ins, 0x00, 1, 0x3b),
        Op::Srlw => op_r(ins, 0x00, 5, 0x3b),
        Op::Sraw => op_r(ins, 0x20, 5, 0x3b),
        // AME (Ztt) v0.6 opt-in pilot subset (ADR 0069).
        Op::Mmulacc2d => ame_r3(ins, 0x4a),
        Op::MmulaccEw => ame_r3(ins, 0x0e),
        Op::Agettyp => ame_r2(ins, 0x51, 0x00),
        Op::Asettyp => ame_r2(ins, 0x51, 0x01),
        Op::Mgettyp => ame_r2(ins, 0x51, 0x02),
        Op::Msettyp => ame_r2(ins, 0x51, 0x03),
        Op::Mls1r => ame_r2(ins, 0x51, 0x16),
        Op::MlsCm => ame_r2(ins, 0x51, 0x17),
        Op::MlsRm => ame_r2(ins, 0x51, 0x18),
        Op::Mss1r => ame_r2(ins, 0x51, 0x19),
        Op::MssCm => ame_r2(ins, 0x51, 0x1a),
        Op::MssRm => ame_r2(ins, 0x51, 0x1b),
        Op::MmovMA => ame_r2(ins, 0x51, 0x1c),
        Op::MmovAM => ame_r2(ins, 0x51, 0x1d),
        Op::MmovMM => ame_r2(ins, 0x51, 0x1e),
        Op::AmeAcquire => ame_r2(ins, 0x52, 0x09),
        Op::AmeRelease => {
            if ins.rd.is_some()
                || ins.rs1.is_some()
                || ins.rs2.is_some()
                || ins.rs3.is_some()
                || ins.imm.is_some()
                || ins.csr.is_some()
            {
                return Err(EncodeError::BadOperand("ame.release operands"));
            }
            Ok(0xa4a0_002b)
        }
        Op::MzeroAcc => ame_r1(ins, 0),
        Op::MzeroM => ame_r1(ins, 1),
        Op::Fence => {
            if ins.rd.is_some() || ins.rs1.is_some() || ins.rs2.is_some() || ins.rs3.is_some() {
                return Err(EncodeError::BadOperand("fence operands"));
            }
            if ins.csr.is_some() {
                return Err(EncodeError::BadOperand("fence csr"));
            }
            match ins.imm {
                Some(Imm::Fence(spec)) => {
                    if spec.fm >= 16 || spec.pred >= 16 || spec.succ >= 16 {
                        return Err(EncodeError::BadOperand("fence field range"));
                    }
                    Ok(spec.bits() | 0x0000_000f)
                }
                Some(_) => Err(EncodeError::BadOperand("fence fields")),
                None => Err(EncodeError::MissingOperand("fence fields")),
            }
        }
        Op::FenceI => Ok(0x0000_100f),
        // Zicbop prefetch.i/r/w: ORI x0, rs1, offset[11:5]<<5 | kind (0 i, 1 r, 3 w).
        Op::PrefetchI | Op::PrefetchR | Op::PrefetchW => {
            if ins.rd.is_some() || ins.rs2.is_some() || ins.rs3.is_some() || ins.csr.is_some() {
                return Err(EncodeError::BadOperand("prefetch operands"));
            }
            let offset = match ins.imm {
                Some(Imm::I(v)) => v,
                None => 0,
                Some(_) => return Err(EncodeError::BadOperand("prefetch offset")),
            };
            if offset & 0x1f != 0 || !(-2048..=2016).contains(&offset) {
                return Err(EncodeError::BadOperand("prefetch offset range"));
            }
            let kind: u32 = match ins.op {
                Op::PrefetchI => 0,
                Op::PrefetchR => 1,
                _ => 3,
            };
            let imm12 = ((offset as u32) & 0xfff) | kind;
            Ok((imm12 << 20) | (rs1(ins)? << 15) | (6 << 12) | 0x13)
        }
        // Zicbom/Zicboz CMO encodings (MISC-MEM funct3=2, rd=0).
        Op::CboClean | Op::CboFlush | Op::CboInval | Op::CboZero => {
            if ins.rd.is_some()
                || ins.rs2.is_some()
                || ins.rs3.is_some()
                || ins.imm.is_some()
                || ins.csr.is_some()
            {
                return Err(EncodeError::BadOperand("cbo operands"));
            }
            let sel: u32 = match ins.op {
                Op::CboInval => 0,
                Op::CboClean => 1,
                Op::CboFlush => 2,
                _ => 4,
            };
            Ok((sel << 20) | (rs1(ins)? << 15) | (2 << 12) | 0x0f)
        }
        Op::SfenceWInval => Ok(0x1800_0073),
        Op::SfenceInvalIr => Ok(0x1810_0073),
        Op::Ecall => Ok(0x0000_0073),
        Op::Ebreak => Ok(0x0010_0073),
        Op::Mret => Ok(0x3020_0073),
        Op::Sret => Ok(0x1020_0073),
        Op::SfenceVma | Op::SinvalVma | Op::HfenceVvma | Op::HfenceGvma => {
            if ins.rd.is_some() || ins.imm.is_some() || ins.csr.is_some() {
                return Err(EncodeError::BadOperand("fence operands"));
            }
            let r1 = ins.rs1.map(|r| r.bits()).unwrap_or(0);
            let r2 = ins.rs2.map(|r| r.bits()).unwrap_or(0);
            let funct7: u32 = match ins.op {
                Op::SfenceVma => 0x09,
                Op::SinvalVma => 0x0b,
                Op::HfenceVvma => 0x11,
                _ => 0x31,
            };
            Ok((funct7 << 25) | (r2 << 20) | (r1 << 15) | 0x73)
        }
        Op::Wfi => Ok(0x1050_0073),
        Op::Vector(v) => crate::vector::encode_insn(&v),
        Op::Csrrw | Op::Csrrs | Op::Csrrc | Op::Csrrwi | Op::Csrrsi | Op::Csrrci => encode_csr(ins),
        Op::Mul => muldiv(ins, 0, 0x33, 0x01),
        Op::Mulh => muldiv(ins, 1, 0x33, 0x01),
        Op::Mulhsu => muldiv(ins, 2, 0x33, 0x01),
        Op::Mulhu => muldiv(ins, 3, 0x33, 0x01),
        Op::Div => muldiv(ins, 4, 0x33, 0x01),
        Op::Divu => muldiv(ins, 5, 0x33, 0x01),
        Op::Rem => muldiv(ins, 6, 0x33, 0x01),
        Op::Remu => muldiv(ins, 7, 0x33, 0x01),
        Op::Mulw => muldiv(ins, 0, 0x3b, 0x01),
        Op::Divw => muldiv(ins, 4, 0x3b, 0x01),
        Op::Divuw => muldiv(ins, 5, 0x3b, 0x01),
        Op::Remw => muldiv(ins, 6, 0x3b, 0x01),
        Op::Remuw => muldiv(ins, 7, 0x3b, 0x01),
        // A
        Op::LrW => atomic(ins, 0x02, 2, false),
        Op::LrD => atomic(ins, 0x02, 3, false),
        Op::ScW => atomic(ins, 0x03, 2, true),
        Op::ScD => atomic(ins, 0x03, 3, true),
        Op::AmoSwapW => atomic(ins, 0x01, 2, true),
        Op::AmoAddW => atomic(ins, 0x00, 2, true),
        Op::AmoXorW => atomic(ins, 0x04, 2, true),
        Op::AmoAndW => atomic(ins, 0x0c, 2, true),
        Op::AmoOrW => atomic(ins, 0x08, 2, true),
        Op::AmoMinW => atomic(ins, 0x10, 2, true),
        Op::AmoMaxW => atomic(ins, 0x14, 2, true),
        Op::AmoMinuW => atomic(ins, 0x18, 2, true),
        Op::AmoMaxuW => atomic(ins, 0x1c, 2, true),
        Op::AmoSwapD => atomic(ins, 0x01, 3, true),
        Op::AmoAddD => atomic(ins, 0x00, 3, true),
        Op::AmoXorD => atomic(ins, 0x04, 3, true),
        Op::AmoAndD => atomic(ins, 0x0c, 3, true),
        Op::AmoOrD => atomic(ins, 0x08, 3, true),
        Op::AmoMinD => atomic(ins, 0x10, 3, true),
        Op::AmoMaxD => atomic(ins, 0x14, 3, true),
        Op::AmoMinuD => atomic(ins, 0x18, 3, true),
        Op::AmoMaxuD => atomic(ins, 0x1c, 3, true),
        // Zacas compare-and-swap.
        Op::AmoCasW => atomic(ins, 0x05, 2, true),
        Op::AmoCasD => atomic(ins, 0x05, 3, true),
        Op::AmoCasQ => {
            if rd(ins)? & 1 != 0 || rs2(ins)? & 1 != 0 {
                return Err(EncodeError::BadOperand("amocas.q even rd/rs2"));
            }
            atomic(ins, 0x05, 4, true)
        }
        // B: Zba
        Op::Sh1Add => op_r(ins, 0x10, 2, 0x33),
        Op::Sh2Add => op_r(ins, 0x10, 4, 0x33),
        Op::Sh3Add => op_r(ins, 0x10, 6, 0x33),
        Op::Sh1AddUw => op_r(ins, 0x10, 2, 0x3b),
        Op::Sh2AddUw => op_r(ins, 0x10, 4, 0x3b),
        Op::Sh3AddUw => op_r(ins, 0x10, 6, 0x3b),
        Op::AddUw => op_r(ins, 0x04, 0, 0x3b),
        Op::SlliUw => shift_imm_op(ins, 0x02, 1, 0x1b),
        // B: Zbb
        Op::Andn => op_r(ins, 0x20, 7, 0x33),
        Op::Orn => op_r(ins, 0x20, 6, 0x33),
        Op::Xnor => op_r(ins, 0x20, 4, 0x33),
        Op::Clz => r_unary(ins, 0x30, 0, 1, 0x13),
        Op::Ctz => r_unary(ins, 0x30, 1, 1, 0x13),
        Op::Cpop => r_unary(ins, 0x30, 2, 1, 0x13),
        Op::Max => op_r(ins, 0x05, 6, 0x33),
        Op::Maxu => op_r(ins, 0x05, 7, 0x33),
        Op::Min => op_r(ins, 0x05, 4, 0x33),
        Op::Minu => op_r(ins, 0x05, 5, 0x33),
        Op::SextB => r_unary(ins, 0x30, 4, 1, 0x13),
        Op::SextH => r_unary(ins, 0x30, 5, 1, 0x13),
        Op::ZextH => r_unary(ins, 0x04, 0, 4, 0x3b),
        Op::Rol => op_r(ins, 0x30, 1, 0x33),
        Op::Ror => op_r(ins, 0x30, 5, 0x33),
        Op::Rori => shift_imm_op(ins, 0x18, 5, 0x13),
        Op::OrcB => r_unary(ins, 0x14, 7, 5, 0x13),
        Op::Rev8 => r_unary(ins, 0x35, 0x18, 5, 0x13),
        Op::Rolw => op_r(ins, 0x30, 1, 0x3b),
        Op::Rorw => op_r(ins, 0x30, 5, 0x3b),
        Op::Roriw => roriw(ins),
        Op::Clzw => r_unary(ins, 0x30, 0, 1, 0x1b),
        Op::Ctzw => r_unary(ins, 0x30, 1, 1, 0x1b),
        Op::Cpopw => r_unary(ins, 0x30, 2, 1, 0x1b),
        // B: Zbs
        Op::Bclr => op_r(ins, 0x24, 1, 0x33),
        Op::Bext => op_r(ins, 0x24, 5, 0x33),
        Op::Binv => op_r(ins, 0x34, 1, 0x33),
        Op::Bset => op_r(ins, 0x14, 1, 0x33),
        Op::Bclri => shift_imm_op(ins, 0x12, 1, 0x13),
        Op::Bexti => shift_imm_op(ins, 0x12, 5, 0x13),
        Op::Binvi => shift_imm_op(ins, 0x1a, 1, 0x13),
        Op::Bseti => shift_imm_op(ins, 0x0a, 1, 0x13),
        // Zbkb: pack/packh/packw/brev8.
        Op::Pack => op_r(ins, 0x04, 4, 0x33),
        Op::Packh => op_r(ins, 0x04, 7, 0x33),
        Op::Packw => op_r(ins, 0x04, 4, 0x3b),
        Op::Brev8 => r_unary(ins, 0x34, 7, 5, 0x13),
        // Zbkc/Zbc: clmul/clmulh; Zbc adds clmulr.
        Op::Clmul => op_r(ins, 0x05, 1, 0x33),
        Op::Clmulh => op_r(ins, 0x05, 3, 0x33),
        Op::Clmulr => op_r(ins, 0x05, 2, 0x33),
        // Zicond: czero.eqz/czero.nez.
        Op::CzeroEqz => op_r(ins, 0x07, 5, 0x33),
        Op::CzeroNez => op_r(ins, 0x07, 7, 0x33),
        // Zihintntl: add x0, x0, xN HINT encodings (N=2..5).
        Op::Ntl(n) => {
            if !(2..=5).contains(&n) {
                return Err(EncodeError::BadOperand("ntl selector"));
            }
            Ok((u32::from(n) << 20) | 0x33)
        }
        Op::MopR(n) => encode_mop(ins, n, false),
        Op::MopRr(n) => encode_mop(ins, n, true),
        // Zbkx: xperm4/xperm8.
        Op::Xperm4 => op_r(ins, 0x14, 2, 0x33),
        Op::Xperm8 => op_r(ins, 0x14, 4, 0x33),
        // Zknd/Zkne: RV64 AES rounds and the shared key schedule.
        Op::Aes64Es => op_r(ins, 0x19, 0, 0x33),
        Op::Aes64Esm => op_r(ins, 0x1b, 0, 0x33),
        Op::Aes64Ds => op_r(ins, 0x1d, 0, 0x33),
        Op::Aes64Dsm => op_r(ins, 0x1f, 0, 0x33),
        Op::Aes64Ks2 => op_r(ins, 0x3f, 0, 0x33),
        Op::Aes64Im => r_unary(ins, 0x18, 0, 1, 0x13),
        Op::Aes64Ks1i => aes64ks1i(ins),
        // Zknh: SHA-2 and SM3 transforms.
        Op::Sha256Sum0 => r_unary(ins, 0x08, 0, 1, 0x13),
        Op::Sha256Sum1 => r_unary(ins, 0x08, 1, 1, 0x13),
        Op::Sha256Sig0 => r_unary(ins, 0x08, 2, 1, 0x13),
        Op::Sha256Sig1 => r_unary(ins, 0x08, 3, 1, 0x13),
        Op::Sha512Sum0 => r_unary(ins, 0x08, 4, 1, 0x13),
        Op::Sha512Sum1 => r_unary(ins, 0x08, 5, 1, 0x13),
        Op::Sha512Sig0 => r_unary(ins, 0x08, 6, 1, 0x13),
        Op::Sha512Sig1 => r_unary(ins, 0x08, 7, 1, 0x13),
        Op::Sm3P0 => r_unary(ins, 0x08, 8, 1, 0x13),
        Op::Sm3P1 => r_unary(ins, 0x08, 9, 1, 0x13),
        // Zksed: SM4 round and key schedule.
        Op::Sm4Ed => sm4(ins, 0x18),
        Op::Sm4Ks => sm4(ins, 0x1a),
        // F loads/stores and arithmetic
        Op::Flw => op_i(ins, 2, 0x07),
        Op::Fld => op_i(ins, 3, 0x07),
        Op::Fsw => fstore(ins, 2),
        Op::Fsd => fstore(ins, 3),
        Op::FaddS => fp_rm(ins, 0x00, None),
        Op::FsubS => fp_rm(ins, 0x04, None),
        Op::FmulS => fp_rm(ins, 0x08, None),
        Op::FdivS => fp_rm(ins, 0x0c, None),
        Op::FsqrtS => fp_rm(ins, 0x2c, Some(0)),
        Op::FsgnjS => op_r(ins, 0x10, 0, 0x53),
        Op::FsgnjnS => op_r(ins, 0x10, 1, 0x53),
        Op::FsgnjxS => op_r(ins, 0x10, 2, 0x53),
        Op::FminS => op_r(ins, 0x14, 0, 0x53),
        Op::FmaxS => op_r(ins, 0x14, 1, 0x53),
        Op::FmaddS => fp_fma_enc(ins, 0, 0x43),
        Op::FmsubS => fp_fma_enc(ins, 0, 0x47),
        Op::FnmsubS => fp_fma_enc(ins, 0, 0x4b),
        Op::FnmaddS => fp_fma_enc(ins, 0, 0x4f),
        Op::FeqS => op_r(ins, 0x50, 2, 0x53),
        Op::FltS => op_r(ins, 0x50, 1, 0x53),
        Op::FleS => op_r(ins, 0x50, 0, 0x53),
        Op::FclassS => fp_fix_rs2(ins, 0x70, 1),
        Op::FmvXW => fp_fix_rs2(ins, 0x70, 0),
        Op::FmvWX => fp_fix_rs2(ins, 0x78, 0),
        Op::FcvtWS => fp_rm(ins, 0x60, Some(0)),
        Op::FcvtWuS => fp_rm(ins, 0x60, Some(1)),
        Op::FcvtLS => fp_rm(ins, 0x60, Some(2)),
        Op::FcvtLuS => fp_rm(ins, 0x60, Some(3)),
        Op::FcvtSW => fp_rm(ins, 0x68, Some(0)),
        Op::FcvtSWu => fp_rm(ins, 0x68, Some(1)),
        Op::FcvtSL => fp_rm(ins, 0x68, Some(2)),
        Op::FcvtSLu => fp_rm(ins, 0x68, Some(3)),
        // D
        Op::FaddD => fp_rm(ins, 0x01, None),
        Op::FsubD => fp_rm(ins, 0x05, None),
        Op::FmulD => fp_rm(ins, 0x09, None),
        Op::FdivD => fp_rm(ins, 0x0d, None),
        Op::FsqrtD => fp_rm(ins, 0x2d, Some(0)),
        Op::FsgnjD => op_r(ins, 0x11, 0, 0x53),
        Op::FsgnjnD => op_r(ins, 0x11, 1, 0x53),
        Op::FsgnjxD => op_r(ins, 0x11, 2, 0x53),
        Op::FminD => op_r(ins, 0x15, 0, 0x53),
        Op::FmaxD => op_r(ins, 0x15, 1, 0x53),
        Op::FmaddD => fp_fma_enc(ins, 1, 0x43),
        Op::FmsubD => fp_fma_enc(ins, 1, 0x47),
        Op::FnmsubD => fp_fma_enc(ins, 1, 0x4b),
        Op::FnmaddD => fp_fma_enc(ins, 1, 0x4f),
        Op::FeqD => op_r(ins, 0x51, 2, 0x53),
        Op::FltD => op_r(ins, 0x51, 1, 0x53),
        Op::FleD => op_r(ins, 0x51, 0, 0x53),
        Op::FclassD => fp_fix_rs2(ins, 0x71, 1),
        Op::FmvXD => fp_fix_rs2(ins, 0x71, 0),
        Op::FmvDX => fp_fix_rs2(ins, 0x79, 0),
        Op::FcvtWD => fp_rm(ins, 0x61, Some(0)),
        Op::FcvtWuD => fp_rm(ins, 0x61, Some(1)),
        Op::FcvtLD => fp_rm(ins, 0x61, Some(2)),
        Op::FcvtLuD => fp_rm(ins, 0x61, Some(3)),
        Op::FcvtDW => fp_rm(ins, 0x69, Some(0)),
        Op::FcvtDWu => fp_rm(ins, 0x69, Some(1)),
        Op::FcvtDL => fp_rm(ins, 0x69, Some(2)),
        Op::FcvtDLu => fp_rm(ins, 0x69, Some(3)),
        Op::FcvtSD => fp_rm(ins, 0x20, Some(1)),
        Op::FcvtDS => fp_rm(ins, 0x21, Some(0)),
    }
}

fn rs3(ins: &Instruction) -> Result<u32, EncodeError> {
    ins.rs3
        .map(|r| r.bits())
        .ok_or(EncodeError::MissingOperand("rs3"))
}

fn rm(ins: &Instruction) -> Result<u32, EncodeError> {
    match ins.imm {
        Some(Imm::Rm(v)) if matches!(v, 0..=4 | 7) => Ok(u32::from(v)),
        Some(Imm::Rm(_)) => Err(EncodeError::BadOperand("FP rounding mode")),
        _ => Err(EncodeError::MissingOperand("FP rounding mode")),
    }
}

fn atomic(ins: &Instruction, funct5: u32, funct3: u32, has_rs2: bool) -> Result<u32, EncodeError> {
    let rs2_bits = if has_rs2 { rs2(ins)? } else { 0 };
    // aq/rl are preserved in the raw word; decode/IR exposes them and the model executes
    // atomics in program order. (No CMO or cross-hart reordering.)
    let ordering = ins.raw.bits & 0x0600_0000;
    Ok((funct5 << 27)
        | (ordering)
        | (rs2_bits << 20)
        | (rs1(ins)? << 15)
        | (funct3 << 12)
        | (rd(ins)? << 7)
        | 0x2f)
}

/// Zimop MOP.R.n (n=0..31) and MOP.RR.n (n=0..7) encodings; see decode_mop for the layout.
fn encode_mop(ins: &Instruction, n: u8, rr: bool) -> Result<u32, EncodeError> {
    let n = u32::from(n);
    let rs1 = rs1(ins)?;
    let rd = rd(ins)?;
    if rr {
        if n > 7 {
            return Err(EncodeError::BadOperand("MOP.RR.n selector"));
        }
        let fixed =
            (1 << 31) | ((n >> 2) << 30) | (((n >> 1) & 1) << 27) | ((n & 1) << 26) | (1 << 25);
        Ok(fixed | (rs2(ins)? << 20) | (rs1 << 15) | (4 << 12) | (rd << 7) | 0x73)
    } else {
        if n > 31 {
            return Err(EncodeError::BadOperand("MOP.R.n selector"));
        }
        let fixed = (1 << 31)
            | ((n >> 4) << 30)
            | (((n >> 3) & 1) << 27)
            | (((n >> 2) & 1) << 26)
            | (0x7 << 22)
            | ((n & 3) << 20);
        Ok(fixed | (rs1 << 15) | (4 << 12) | (rd << 7) | 0x73)
    }
}

fn shift_imm_op(ins: &Instruction, top: u32, funct3: u32, opcode: u32) -> Result<u32, EncodeError> {
    let sh = shamt(ins, 63)?;
    Ok((top << 26) | (sh << 20) | (rs1(ins)? << 15) | (funct3 << 12) | (rd(ins)? << 7) | opcode)
}

fn r_unary(
    ins: &Instruction,
    funct7: u32,
    rs2_sel: u32,
    funct3: u32,
    opcode: u32,
) -> Result<u32, EncodeError> {
    Ok(enc_r(funct7, rs2_sel, rs1(ins)?, funct3, rd(ins)?, opcode))
}

fn roriw(ins: &Instruction) -> Result<u32, EncodeError> {
    let sh = shamt(ins, 31)?;
    Ok(enc_r(0x30, sh, rs1(ins)?, 5, rd(ins)?, 0x1b))
}

/// aes64ks1i encodes the round number in bits 24:20 with the fixed high bit set.
fn aes64ks1i(ins: &Instruction) -> Result<u32, EncodeError> {
    let rnum = match ins.imm {
        Some(Imm::Zimm(v)) if v <= 10 => u32::from(v),
        _ => return Err(EncodeError::BadOperand("aes64ks1i rnum")),
    };
    Ok(enc_r(0x18, 0x10 | rnum, rs1(ins)?, 1, rd(ins)?, 0x13))
}

/// sm4ed/sm4ks carry the byte selector `bs` in funct7 bits 6:5.
fn sm4(ins: &Instruction, funct5: u32) -> Result<u32, EncodeError> {
    let bs = match ins.imm {
        Some(Imm::Zimm(v)) if v <= 3 => u32::from(v),
        _ => return Err(EncodeError::BadOperand("sm4 bs")),
    };
    op_r(ins, (bs << 5) | funct5, 0, 0x33)
}

fn fp_rm(ins: &Instruction, funct7: u32, rs2_sel: Option<u32>) -> Result<u32, EncodeError> {
    let rs2_bits = match rs2_sel {
        Some(v) => v,
        None => rs2(ins)?,
    };
    Ok(enc_r(funct7, rs2_bits, rs1(ins)?, rm(ins)?, rd(ins)?, 0x53))
}

fn fp_fix_rs2(ins: &Instruction, funct7: u32, funct3: u32) -> Result<u32, EncodeError> {
    Ok(enc_r(funct7, 0, rs1(ins)?, funct3, rd(ins)?, 0x53))
}

fn fp_fma_enc(ins: &Instruction, fmt: u32, opcode: u32) -> Result<u32, EncodeError> {
    Ok((rs3(ins)? << 27)
        | (fmt << 25)
        | (rs2(ins)? << 20)
        | (rs1(ins)? << 15)
        | (rm(ins)? << 12)
        | (rd(ins)? << 7)
        | opcode)
}

fn fstore(ins: &Instruction, funct3: u32) -> Result<u32, EncodeError> {
    Ok(enc_s(imm_s(ins)?, rs2(ins)?, rs1(ins)?, funct3, 0x27))
}

fn shift_imm(ins: &Instruction, top: u32, funct3: u32) -> Result<u32, EncodeError> {
    let sh = shamt(ins, 63)?;
    let word =
        (top << 26) | (sh << 20) | (rs1(ins)? << 15) | (funct3 << 12) | (rd(ins)? << 7) | 0x13;
    Ok(word)
}

fn shift_imm32(ins: &Instruction, funct7: u32, funct3: u32) -> Result<u32, EncodeError> {
    let sh = shamt(ins, 31)?;
    Ok(enc_r(funct7, sh, rs1(ins)?, funct3, rd(ins)?, 0x1b))
}

fn encode_csr(ins: &Instruction) -> Result<u32, EncodeError> {
    let csr = ins.csr.ok_or(EncodeError::MissingOperand("csr"))?.bits() as u32;
    let (funct3, field) = match ins.op {
        Op::Csrrw => (1, rs1(ins)?),
        Op::Csrrs => (2, rs1(ins)?),
        Op::Csrrc => (3, rs1(ins)?),
        Op::Csrrwi => (5, zimm(ins)?),
        Op::Csrrsi => (6, zimm(ins)?),
        Op::Csrrci => (7, zimm(ins)?),
        _ => return Err(EncodeError::BadOperand("csr op")),
    };
    Ok((csr << 20) | (field << 15) | (funct3 << 12) | (rd(ins)? << 7) | 0x73)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::decode;
    use crate::types::FenceSpec;

    fn roundtrip(word: u32) {
        let ins = decode(word).unwrap_or_else(|e| panic!("decode 0x{word:08x}: {e}"));
        assert_eq!(encode(&ins).unwrap(), word, "roundtrip 0x{word:08x}");
    }

    #[test]
    fn known_encodings_roundtrip() {
        for word in [
            0x0015_0513, // addi a0, a0, 1
            0x0010_02b7, // lui t0, 0x100
            0x0062_a023, // sw t1, 0(t0)
            0xffdf_f0ef, // jal ra, -4
            0x00b5_0463, // beq a0, a1, +8
            0x0035_1513, // slli a0, a0, 3
            0x4035_5513, // srai a0, a0, 3
            0x0000_0073, // ecall
            0x0010_0073, // ebreak
            0x3020_0073, // mret
            0x1050_0073, // wfi
            0x3405_1073, // csrrw x0, mscratch, a0
            0x3400_5073, // csrrwi x0, mscratch, 0
            0x02c5_8533, // mul a0, a1, a2
            0x02c5_d53b, // divuw a0, a1, a2
            0x0ff0_000f, // fence
            0x0330_000f, // fence rw, rw
            0x8330_000f, // fence.tso
            0x0000_100f, // fence.i
            // Zbkb / Zbkc / Zbkx
            0x08c5_c533, // pack a0, a1, a2
            0x08c5_f533, // packh a0, a1, a2
            0x08c5_c53b, // packw a0, a1, a2
            0x6875_d513, // brev8 a0, a1
            0x0ac5_9533, // clmul a0, a1, a2
            0x0ac5_b533, // clmulh a0, a1, a2
            0x28c5_a533, // xperm4 a0, a1, a2
            0x28c5_c533, // xperm8 a0, a1, a2
            // Zknd / Zkne
            0x32c5_8533, // aes64es a0, a1, a2
            0x36c5_8533, // aes64esm a0, a1, a2
            0x3ac5_8533, // aes64ds a0, a1, a2
            0x3ec5_8533, // aes64dsm a0, a1, a2
            0x3005_9513, // aes64im a0, a1
            0x3175_1513, // aes64ks1i a0, a0, 7
            0x7ec5_8533, // aes64ks2 a0, a1, a2
            // Zknh
            0x1005_9513, // sha256sum0 a0, a1
            0x1015_9513, // sha256sum1 a0, a1
            0x1025_9513, // sha256sig0 a0, a1
            0x1035_9513, // sha256sig1 a0, a1
            0x1045_9513, // sha512sum0 a0, a1
            0x1055_9513, // sha512sum1 a0, a1
            0x1065_9513, // sha512sig0 a0, a1
            0x1075_9513, // sha512sig1 a0, a1
            // Zksh / Zksed
            0x1085_9513, // sm3p0 a0, a1
            0x1095_9513, // sm3p1 a0, a1
            0x30c5_8533, // sm4ed a0, a1, a2, 0
            0x70c5_8533, // sm4ed a0, a1, a2, 1
            0xf4c5_8533, // sm4ks a0, a1, a2, 3
            // Zbc / Zicond / Zihintntl / Zimop / Zacas / Svinval (ADR 0048)
            0x0ac5_a533, // clmulr a0, a1, a2
            0x0ec5_d533, // czero.eqz a0, a1, a2
            0x0ec5_f533, // czero.nez a0, a1, a2
            0x0100_000f, // pause (fence w, 0 hint)
            0x0020_0033, // ntl.p1
            0x0030_0033, // ntl.pall
            0x0040_0033, // ntl.s1
            0x0050_0033, // ntl.all
            0x81c5_c573, // mop.r.0 a0, a1
            0x85d5_c573, // mop.r.5 a0, a1
            0xcdf5_c573, // mop.r.31 a0, a1
            0x82c5_c573, // mop.rr.0 a0, a1, a2
            0xc6c5_c573, // mop.rr.5 a0, a1, a2
            0xcec5_c573, // mop.rr.7 a0, a1, a2
            0x28b6_252f, // amocas.w a0, a1, (a2)
            0x28b6_352f, // amocas.d a0, a1, (a2)
            0x28c7_452f, // amocas.q a0, a2, (a4)
            0x2cb6_252f, // amocas.w.aq a0, a1, (a2)
            0x2ab6_352f, // amocas.d.rl a0, a1, (a2)
            0x16b5_0073, // sinval.vma a0, a1
            0x1600_0073, // sinval.vma zero, zero
            0x1800_0073, // sfence.w.inval
            0x1810_0073, // sfence.inval.ir
        ] {
            roundtrip(word);
        }
    }

    #[test]
    fn rejects_reserved_crypto_operands() {
        let mut ks1i = decode(0x3175_1513).unwrap(); // aes64ks1i rnum 7
        ks1i.imm = Some(Imm::Zimm(11));
        assert!(matches!(encode(&ks1i), Err(EncodeError::BadOperand(_))));
        ks1i.imm = None;
        assert!(encode(&ks1i).is_err());
        let mut sm4 = decode(0x30c5_8533).unwrap(); // sm4ed bs 0
        sm4.imm = Some(Imm::Zimm(4));
        assert!(matches!(encode(&sm4), Err(EncodeError::BadOperand(_))));
    }

    #[test]
    fn rejects_missing_operands() {
        let ins = decode(0x0015_0513).unwrap();
        let mut bad = ins.clone();
        bad.rs1 = None;
        assert!(matches!(
            encode(&bad),
            Err(EncodeError::MissingOperand("rs1"))
        ));
        let mut bad = ins.clone();
        bad.rd = None;
        assert!(matches!(
            encode(&bad),
            Err(EncodeError::MissingOperand("rd"))
        ));
        let mut bad = ins.clone();
        bad.imm = None;
        assert!(encode(&bad).is_err());
    }

    #[test]
    fn rejects_out_of_range_and_misaligned_operands() {
        let mut ins = decode(0x0015_0513).unwrap(); // addi
        ins.imm = Some(Imm::I(2048));
        assert!(matches!(encode(&ins), Err(EncodeError::BadOperand(_))));
        ins.imm = Some(Imm::I(-2049));
        assert!(matches!(encode(&ins), Err(EncodeError::BadOperand(_))));
        let mut br = decode(0x00b5_0463).unwrap(); // beq +8
        br.imm = Some(Imm::B(7));
        assert!(encode(&br).is_err());
        br.imm = Some(Imm::B(4096));
        assert!(encode(&br).is_err());
        let mut jal = decode(0xffdf_f0ef).unwrap(); // jal -4
        jal.imm = Some(Imm::J(-3));
        assert!(encode(&jal).is_err());
        let mut lui = decode(0x0010_02b7).unwrap(); // lui 0x100000
        lui.imm = Some(Imm::U(0x1001));
        assert!(encode(&lui).is_err());
        let mut csr = decode(0x3400_5073).unwrap(); // csrrwi zimm 0
        csr.imm = Some(Imm::Zimm(32));
        assert!(encode(&csr).is_err());
        csr.imm = Some(Imm::Zimm(31));
        assert_eq!(encode(&csr).unwrap(), 0x340f_d073);
    }

    #[test]
    fn fence_requires_fence_fields_and_no_registers() {
        let fence = decode(0x0330_000f).unwrap();
        let mut bad = fence.clone();
        bad.imm = None;
        assert!(matches!(
            encode(&bad),
            Err(EncodeError::MissingOperand("fence fields"))
        ));
        let mut bad = fence.clone();
        bad.imm = Some(Imm::I(0));
        assert!(matches!(encode(&bad), Err(EncodeError::BadOperand(_))));
        let mut bad = fence.clone();
        bad.rd = Some(crate::types::Reg::X(1));
        assert!(matches!(encode(&bad), Err(EncodeError::BadOperand(_))));
        let mut bad = fence.clone();
        bad.rs1 = Some(crate::types::Reg::X(1));
        assert!(matches!(encode(&bad), Err(EncodeError::BadOperand(_))));

        for bad_spec in [
            FenceSpec {
                fm: 16,
                pred: 0,
                succ: 0,
            },
            FenceSpec {
                fm: 0,
                pred: 0x13,
                succ: 0,
            },
            FenceSpec {
                fm: 0,
                pred: 0,
                succ: 0x20,
            },
        ] {
            let mut bad = fence.clone();
            bad.imm = Some(Imm::Fence(bad_spec));
            assert!(matches!(
                encode(&bad),
                Err(EncodeError::BadOperand("fence field range"))
            ));
        }
        let mut max = fence;
        max.imm = Some(Imm::Fence(FenceSpec {
            fm: 15,
            pred: 15,
            succ: 15,
        }));
        assert_eq!(encode(&max).unwrap(), 0xfff0_000f);
    }

    #[test]
    fn roundtrip_sampled_words() {
        let mut x = 0x9e37_79b9u32;
        let mut checked = 0;
        for _ in 0..200_000 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            if let Ok(ins) = decode(x) {
                // FENCE fm/pred/succ fields and atomic aq/rl bits are preserved in the word.
                let w = encode(&ins).unwrap_or_else(|e| panic!("encode 0x{x:08x}: {e}"));
                assert_eq!(w, x, "roundtrip sample 0x{x:08x}");
                checked += 1;
            }
        }
        assert!(
            checked > 1000,
            "sample should decode many valid words, got {checked}"
        );
    }
}
