// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed RV64IM+Zicsr+Zifencei decoder (32-bit instruction words).
//!
//! Structure: extract the fixed fields once, then dispatch by major opcode to a small
//! decoder per instruction family. Reserved encodings return DecodeError (the core turns it
//! into an illegal-instruction trap with tval = raw bits). No strings, no LLVM.

use std::fmt;

use crate::fields::{imm_b, imm_i, imm_j, imm_s, imm_u, reg_field};
use crate::types::{CsrAddr, FenceSpec, Imm, Instruction, Op, RawInsn, Reg};

/// A rejected instruction word. Every error maps to an illegal-instruction trap (cause 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeError {
    pub bits: u32,
    pub reason: &'static str,
}

impl DecodeError {
    const fn new(bits: u32, reason: &'static str) -> Self {
        Self { bits, reason }
    }
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "illegal instruction 0x{:08x}: {}",
            self.bits, self.reason
        )
    }
}

impl std::error::Error for DecodeError {}

/// Common fields of a 32-bit instruction word.
struct Fields {
    word: u32,
    opcode: u32,
    rd_bits: u32,
    rs1_bits: u32,
    rs2_bits: u32,
    rs3_bits: u32,
    funct3: u32,
    funct7: u32,
    rd: Reg,
    rs1: Reg,
    rs2: Reg,
}

impl Fields {
    fn new(word: u32) -> Self {
        let bits = |shift: u32| (word >> shift) & 0x1f;
        Self {
            word,
            opcode: word & 0x7f,
            rd_bits: bits(7),
            rs1_bits: bits(15),
            rs2_bits: bits(20),
            rs3_bits: bits(27),
            funct3: (word >> 12) & 0x7,
            funct7: (word >> 25) & 0x7f,
            rd: reg_field(bits(7)),
            rs1: reg_field(bits(15)),
            rs2: reg_field(bits(20)),
        }
    }

    fn raw(&self) -> RawInsn {
        RawInsn::word(self.word)
    }

    fn r(&self, op: Op) -> Instruction {
        Instruction {
            raw: self.raw(),
            op,
            rd: Some(self.rd),
            rs1: Some(self.rs1),
            rs2: Some(self.rs2),
            rs3: None,
            imm: None,
            csr: None,
        }
    }

    fn i(&self, op: Op, imm: Imm) -> Instruction {
        Instruction {
            raw: self.raw(),
            op,
            rd: Some(self.rd),
            rs1: Some(self.rs1),
            rs2: None,
            rs3: None,
            imm: Some(imm),
            csr: None,
        }
    }

    fn s(&self, op: Op, imm: Imm) -> Instruction {
        Instruction {
            raw: self.raw(),
            op,
            rd: None,
            rs1: Some(self.rs1),
            rs2: Some(self.rs2),
            rs3: None,
            imm: Some(imm),
            csr: None,
        }
    }

    fn b(&self, op: Op, imm: Imm) -> Instruction {
        Instruction {
            raw: self.raw(),
            op,
            rd: None,
            rs1: Some(self.rs1),
            rs2: Some(self.rs2),
            rs3: None,
            imm: Some(imm),
            csr: None,
        }
    }

    fn u(&self, op: Op, imm: Imm) -> Instruction {
        Instruction {
            raw: self.raw(),
            op,
            rd: Some(self.rd),
            rs1: None,
            rs2: None,
            rs3: None,
            imm: Some(imm),
            csr: None,
        }
    }

    fn j(&self, op: Op, imm: Imm) -> Instruction {
        Instruction {
            raw: self.raw(),
            op,
            rd: Some(self.rd),
            rs1: None,
            rs2: None,
            rs3: None,
            imm: Some(imm),
            csr: None,
        }
    }

    fn system(&self, op: Op) -> Instruction {
        Instruction {
            raw: self.raw(),
            op,
            rd: None,
            rs1: None,
            rs2: None,
            rs3: None,
            imm: None,
            csr: None,
        }
    }

    fn csr(&self, op: Op, rs1: Option<Reg>, zimm: Option<u8>) -> Instruction {
        Instruction {
            raw: self.raw(),
            op,
            rd: Some(self.rd),
            rs1,
            rs2: None,
            rs3: None,
            imm: zimm.map(Imm::Zimm),
            csr: CsrAddr::new((self.word >> 20) as u16),
        }
    }

    // ---- FP constructors (rd/rs1/rs2/rs3 are f-registers where named) --------------------
    fn fp_rr(&self, op: Op, rm: u8) -> Instruction {
        Instruction {
            raw: self.raw(),
            op,
            rd: Reg::f(self.rd_bits as u8),
            rs1: Reg::f(self.rs1_bits as u8),
            rs2: Reg::f(self.rs2_bits as u8),
            rs3: None,
            imm: Some(Imm::Rm(rm)),
            csr: None,
        }
    }

    fn fp_rr_no_rm(&self, op: Op) -> Instruction {
        Instruction {
            raw: self.raw(),
            op,
            rd: Reg::f(self.rd_bits as u8),
            rs1: Reg::f(self.rs1_bits as u8),
            rs2: Reg::f(self.rs2_bits as u8),
            rs3: None,
            imm: None,
            csr: None,
        }
    }

    fn fp_rr_int_rs(&self, op: Op, rm: u8) -> Instruction {
        // e.g. fcvt.s.w, fcvt.d.l: FP rd, integer rs1.
        Instruction {
            raw: self.raw(),
            op,
            rd: Reg::f(self.rd_bits as u8),
            rs1: Reg::x(self.rs1_bits as u8),
            rs2: None,
            rs3: None,
            imm: Some(Imm::Rm(rm)),
            csr: None,
        }
    }

    fn fp_rr_int_rd(&self, op: Op, rm: u8) -> Instruction {
        // e.g. fcvt.w.s, fcvt.l.d: integer rd, FP rs1.
        Instruction {
            raw: self.raw(),
            op,
            rd: Reg::x(self.rd_bits as u8),
            rs1: Reg::f(self.rs1_bits as u8),
            rs2: None,
            rs3: None,
            imm: Some(Imm::Rm(rm)),
            csr: None,
        }
    }

    fn fp_fma(&self, op: Op, rm: u8) -> Instruction {
        Instruction {
            raw: self.raw(),
            op,
            rd: Reg::f(self.rd_bits as u8),
            rs1: Reg::f(self.rs1_bits as u8),
            rs2: Reg::f(self.rs2_bits as u8),
            rs3: Reg::f(self.rs3_bits as u8),
            imm: Some(Imm::Rm(rm)),
            csr: None,
        }
    }

    fn fload(&self, op: Op) -> Instruction {
        Instruction {
            raw: self.raw(),
            op,
            rd: Reg::f(self.rd_bits as u8),
            rs1: Some(self.rs1),
            rs2: None,
            rs3: None,
            imm: Some(Imm::I(imm_i(self.word))),
            csr: None,
        }
    }

    fn fstore(&self, op: Op) -> Instruction {
        Instruction {
            raw: self.raw(),
            op,
            rd: None,
            rs1: Some(self.rs1),
            rs2: Reg::f(self.rs2_bits as u8),
            rs3: None,
            imm: Some(Imm::S(imm_s(self.word))),
            csr: None,
        }
    }
}

/// Decode one 32-bit instruction word.
pub fn decode(word: u32) -> Result<Instruction, DecodeError> {
    let f = Fields::new(word);
    match f.opcode {
        0x37 => Ok(f.u(Op::Lui, Imm::U(imm_u(word)))),
        0x17 => Ok(f.u(Op::Auipc, Imm::U(imm_u(word)))),
        0x6f => Ok(f.j(Op::Jal, Imm::J(imm_j(word)))),
        0x67 => decode_jalr(&f),
        0x63 => decode_branch(&f),
        0x03 => decode_load(&f),
        0x23 => decode_store(&f),
        0x13 => decode_op_imm(&f),
        0x33 => decode_op(&f),
        0x1b => decode_op_imm_32(&f),
        0x3b => decode_op_32(&f),
        0x0f => decode_misc_mem(&f),
        0x73 => decode_system(&f),
        0x2f => decode_atomic(&f),
        0x2b => decode_ame(&f),
        0x07 => {
            if matches!(f.funct3, 0 | 5 | 6 | 7) {
                decode_vector_word(&f)
            } else {
                decode_fload(&f)
            }
        }
        0x27 => {
            if matches!(f.funct3, 0 | 5 | 6 | 7) {
                decode_vector_word(&f)
            } else {
                decode_fstore(&f)
            }
        }
        0x57 => decode_vector_word(&f),
        0x43 | 0x47 | 0x4b | 0x4f => decode_fma(&f),
        0x53 => decode_op_fp(&f),
        _ => Err(DecodeError::new(word, "unknown opcode")),
    }
}

fn ame_r2(f: &Fields, op: Op) -> Instruction {
    Instruction {
        raw: f.raw(),
        op,
        rd: Some(f.rd),
        rs1: Some(f.rs1),
        rs2: None,
        rs3: None,
        imm: None,
        csr: None,
    }
}

fn ame_r1(f: &Fields, op: Op) -> Instruction {
    Instruction {
        raw: f.raw(),
        op,
        rd: Some(f.rd),
        rs1: None,
        rs2: None,
        rs3: None,
        imm: None,
        csr: None,
    }
}

/// Decode the AME (Ztt) v0.6 opt-in pilot subset (opcode 0x2b, funct3=0). Encodings follow
/// the pinned v0.6 allocation table and QEMU `ame-0.6` `ztt.decode`; unlisted AME
/// instructions stay undecoded and therefore illegal.
fn decode_ame(f: &Fields) -> Result<Instruction, DecodeError> {
    if f.funct3 != 0 {
        return Err(DecodeError::new(
            f.word,
            "ame instructions require funct3=0",
        ));
    }
    match f.funct7 {
        // mmulacc.2d acc, ms1, ms2 (R3 funct7=0x4a).
        0x4a => Ok(f.r(Op::Mmulacc2d)),
        0x0e => Ok(f.r(Op::MmulaccEw)),
        // R2 bank 0 (funct7=0x51): xfunct5 in rs2 slot.
        0x51 => match f.rs2_bits {
            0x00 => Ok(ame_r2(f, Op::Agettyp)),
            0x01 => Ok(ame_r2(f, Op::Asettyp)),
            0x02 => Ok(ame_r2(f, Op::Mgettyp)),
            0x03 => Ok(ame_r2(f, Op::Msettyp)),
            0x16 => Ok(ame_r2(f, Op::Mls1r)),
            0x17 => Ok(ame_r2(f, Op::MlsCm)),
            0x18 => Ok(ame_r2(f, Op::MlsRm)),
            0x19 => Ok(ame_r2(f, Op::Mss1r)),
            0x1a => Ok(ame_r2(f, Op::MssCm)),
            0x1b => Ok(ame_r2(f, Op::MssRm)),
            0x1c => Ok(ame_r2(f, Op::MmovMA)),
            0x1d => Ok(ame_r2(f, Op::MmovAM)),
            0x1e => Ok(ame_r2(f, Op::MmovMM)),
            _ => Err(DecodeError::new(f.word, "unimplemented ame r2 bank0")),
        },
        // R2 bank 1 (funct7=0x52): ame.acquire + fixed ame.release.
        0x52 => match f.rs2_bits {
            0x09 => Ok(ame_r2(f, Op::AmeAcquire)),
            0x0a if f.word == 0xa4a0_002b => Ok(Instruction {
                raw: f.raw(),
                op: Op::AmeRelease,
                rd: None,
                rs1: None,
                rs2: None,
                rs3: None,
                imm: None,
                csr: None,
            }),
            _ => Err(DecodeError::new(f.word, "reserved ame r2 bank1")),
        },
        // R1 bank (funct7=0x53): mzero.2d.acc / mzero.2d.m (rs2=0, rs1 selector 0/1).
        0x53 if f.rs2_bits == 0 => match f.rs1_bits {
            0 => Ok(ame_r1(f, Op::MzeroAcc)),
            1 => Ok(ame_r1(f, Op::MzeroM)),
            _ => Err(DecodeError::new(f.word, "reserved ame r1")),
        },
        _ => Err(DecodeError::new(f.word, "unimplemented ame instruction")),
    }
}

fn decode_vector_word(f: &Fields) -> Result<Instruction, DecodeError> {
    crate::vector::decode_insn(f.word)
        .map(|v| Instruction {
            raw: f.raw(),
            op: Op::Vector(v),
            rd: None,
            rs1: None,
            rs2: None,
            rs3: None,
            imm: None,
            csr: None,
        })
        .map_err(|reason| DecodeError::new(f.word, reason))
}

fn decode_jalr(f: &Fields) -> Result<Instruction, DecodeError> {
    if f.funct3 != 0 {
        return Err(DecodeError::new(f.word, "jalr funct3 must be 0"));
    }
    Ok(f.i(Op::Jalr, Imm::I(imm_i(f.word))))
}

fn branch_op(funct3: u32) -> Option<Op> {
    Some(match funct3 {
        0 => Op::Beq,
        1 => Op::Bne,
        4 => Op::Blt,
        5 => Op::Bge,
        6 => Op::Bltu,
        7 => Op::Bgeu,
        _ => return None,
    })
}

fn decode_branch(f: &Fields) -> Result<Instruction, DecodeError> {
    let op = branch_op(f.funct3).ok_or(DecodeError::new(f.word, "reserved branch funct3"))?;
    Ok(f.b(op, Imm::B(imm_b(f.word))))
}

fn load_op(funct3: u32) -> Option<Op> {
    Some(match funct3 {
        0 => Op::Lb,
        1 => Op::Lh,
        2 => Op::Lw,
        3 => Op::Ld,
        4 => Op::Lbu,
        5 => Op::Lhu,
        6 => Op::Lwu,
        _ => return None,
    })
}

fn decode_load(f: &Fields) -> Result<Instruction, DecodeError> {
    let op = load_op(f.funct3).ok_or(DecodeError::new(f.word, "reserved load funct3"))?;
    Ok(f.i(op, Imm::I(imm_i(f.word))))
}

fn store_op(funct3: u32) -> Option<Op> {
    Some(match funct3 {
        0 => Op::Sb,
        1 => Op::Sh,
        2 => Op::Sw,
        3 => Op::Sd,
        _ => return None,
    })
}

fn decode_store(f: &Fields) -> Result<Instruction, DecodeError> {
    let op = store_op(f.funct3).ok_or(DecodeError::new(f.word, "reserved store funct3"))?;
    Ok(f.s(op, Imm::S(imm_s(f.word))))
}

fn decode_op_imm(f: &Fields) -> Result<Instruction, DecodeError> {
    let imm = Imm::I(imm_i(f.word));
    let funct6 = (f.word >> 26) & 0x3f;
    let shamt = (f.word >> 20) & 0x3f;
    match f.funct3 {
        0 => Ok(f.i(Op::Addi, imm)),
        2 => Ok(f.i(Op::Slti, imm)),
        3 => Ok(f.i(Op::Sltiu, imm)),
        4 => Ok(f.i(Op::Xori, imm)),
        6 => {
            // Zicbop prefetch.i/r/w: ORI with rd=x0 and imm[4:0] = 0/1/3; the upper
            // immediate bits hold a 32-byte-scaled signed offset. The degenerate
            // ori x0, x0, imm hint stays ORI.
            let low = (f.word >> 20) & 0x1f;
            if f.rd_bits == 0 && f.rs1_bits != 0 && matches!(low, 0 | 1 | 3) {
                let op = match low {
                    0 => Op::PrefetchI,
                    1 => Op::PrefetchR,
                    _ => Op::PrefetchW,
                };
                let offset = imm_i(f.word) & !0x1f;
                return Ok(Instruction {
                    raw: f.raw(),
                    op,
                    rd: None,
                    rs1: Some(f.rs1),
                    rs2: None,
                    rs3: None,
                    imm: Some(Imm::I(offset)),
                    csr: None,
                });
            }
            Ok(f.i(Op::Ori, imm))
        }
        7 => Ok(f.i(Op::Andi, imm)),
        1 => match funct6 {
            0x00 => Ok(f.i(Op::Slli, Imm::Shamt(shamt))),
            // Zbb unary (clz/ctz/cpop/sext.b/sext.h): funct6=011000, sub-op in bits 24:20.
            0x18 => {
                let op = match shamt {
                    0 => Op::Clz,
                    1 => Op::Ctz,
                    2 => Op::Cpop,
                    4 => Op::SextB,
                    5 => Op::SextH,
                    _ => return Err(DecodeError::new(f.word, "reserved Zbb unary sub-op")),
                };
                Ok(f.i(op, Imm::I(0)))
            }
            // Zknh SHA-2/SM3 unary (funct7=0001000): sub-op selector in bits 24:20.
            0x04 => {
                let op = match shamt {
                    0 => Op::Sha256Sum0,
                    1 => Op::Sha256Sum1,
                    2 => Op::Sha256Sig0,
                    3 => Op::Sha256Sig1,
                    4 => Op::Sha512Sum0,
                    5 => Op::Sha512Sum1,
                    6 => Op::Sha512Sig0,
                    7 => Op::Sha512Sig1,
                    8 => Op::Sm3P0,
                    9 => Op::Sm3P1,
                    _ => return Err(DecodeError::new(f.word, "reserved Zknh unary sub-op")),
                };
                Ok(f.i(op, Imm::I(0)))
            }
            // Zknd/Zkne aes64im (rs2 field 0) and aes64ks1i (bit 24 = 1, rnum 0..=10).
            0x0c => {
                if shamt >= 0x20 {
                    return Err(DecodeError::new(f.word, "reserved aes64 op-imm bits"));
                }
                match shamt {
                    0 => Ok(f.i(Op::Aes64Im, Imm::I(0))),
                    s if s & 0x10 != 0 && (s & 0x0f) <= 10 => {
                        Ok(f.i(Op::Aes64Ks1i, Imm::Zimm((s & 0x0f) as u8)))
                    }
                    _ => Err(DecodeError::new(f.word, "reserved aes64 op-imm encoding")),
                }
            }
            // Zbs immediate forms (funct6 = funct7 without the shamt high bit).
            0x12 => Ok(f.i(Op::Bclri, Imm::Shamt(shamt))),
            0x0a => Ok(f.i(Op::Bseti, Imm::Shamt(shamt))),
            0x1a => Ok(f.i(Op::Binvi, Imm::Shamt(shamt))),
            _ => Err(DecodeError::new(f.word, "reserved op-imm shift funct6")),
        },
        5 => match funct6 {
            0x00 => Ok(f.i(Op::Srli, Imm::Shamt(shamt))),
            0x10 => Ok(f.i(Op::Srai, Imm::Shamt(shamt))),
            0x18 => Ok(f.i(Op::Rori, Imm::Shamt(shamt))),
            0x12 => Ok(f.i(Op::Bexti, Imm::Shamt(shamt))),
            0x0a if shamt == 7 => Ok(f.i(Op::OrcB, Imm::I(0))),
            0x1a if shamt == 0x38 => Ok(f.i(Op::Rev8, Imm::I(0))),
            0x1a if shamt == 7 => Ok(f.i(Op::Brev8, Imm::I(0))),
            _ => Err(DecodeError::new(f.word, "srli/srai/rori/Zbb reserved bits")),
        },
        _ => Err(DecodeError::new(f.word, "reserved op-imm funct3")),
    }
}

fn muldiv_op(funct3: u32, word32: bool) -> Option<Op> {
    Some(match (word32, funct3) {
        (false, 0) => Op::Mul,
        (false, 1) => Op::Mulh,
        (false, 2) => Op::Mulhsu,
        (false, 3) => Op::Mulhu,
        (false, 4) => Op::Div,
        (false, 5) => Op::Divu,
        (false, 6) => Op::Rem,
        (false, 7) => Op::Remu,
        (true, 0) => Op::Mulw,
        (true, 4) => Op::Divw,
        (true, 5) => Op::Divuw,
        (true, 6) => Op::Remw,
        (true, 7) => Op::Remuw,
        _ => return None,
    })
}

fn decode_op(f: &Fields) -> Result<Instruction, DecodeError> {
    // Zihintntl hints (ADR 0048): add x0, x0, xN with N=2..5; the encoding is an ordinary
    // ADD writing x0 (a HINT) in base profiles too.
    if f.funct7 == 0
        && f.funct3 == 0
        && f.rd_bits == 0
        && f.rs1_bits == 0
        && (2..=5).contains(&f.rs2_bits)
    {
        return Ok(Instruction {
            raw: f.raw(),
            op: Op::Ntl(f.rs2_bits as u8),
            rd: Some(f.rd),
            rs1: Some(f.rs1),
            rs2: None,
            rs3: None,
            imm: None,
            csr: None,
        });
    }
    if f.funct7 == 0x01 {
        let op = muldiv_op(f.funct3, false).ok_or(DecodeError::new(f.word, "reserved M funct3"))?;
        return Ok(f.r(op));
    }
    // Zksed sm4ed/sm4ks: opcode 0x33, funct3=0, funct7 = (bs << 5) | 0x18 / 0x1a.
    if f.funct3 == 0 && matches!(f.funct7 & 0x1f, 0x18 | 0x1a) {
        let op = if f.funct7 & 0x1f == 0x18 {
            Op::Sm4Ed
        } else {
            Op::Sm4Ks
        };
        let mut ins = f.r(op);
        ins.imm = Some(Imm::Zimm(((f.funct7 >> 5) & 0x3) as u8));
        return Ok(ins);
    }
    let op = match (f.funct7, f.funct3) {
        (0x00, 0) => Op::Add,
        (0x00, 1) => Op::Sll,
        (0x00, 2) => Op::Slt,
        (0x00, 3) => Op::Sltu,
        (0x00, 4) => Op::Xor,
        (0x00, 5) => Op::Srl,
        (0x00, 6) => Op::Or,
        (0x00, 7) => Op::And,
        (0x20, 0) => Op::Sub,
        (0x20, 5) => Op::Sra,
        // Zba: sh1add/sh2add/sh3add.
        (0x10, 2) => Op::Sh1Add,
        (0x10, 4) => Op::Sh2Add,
        (0x10, 6) => Op::Sh3Add,
        // Zbb: andn/orn/xnor, rol/ror, min/max.
        (0x20, 7) => Op::Andn,
        (0x20, 6) => Op::Orn,
        (0x20, 4) => Op::Xnor,
        (0x30, 1) => Op::Rol,
        (0x30, 5) => Op::Ror,
        (0x05, 4) => Op::Min,
        (0x05, 5) => Op::Minu,
        (0x05, 6) => Op::Max,
        (0x05, 7) => Op::Maxu,
        // Zbs: bclr/bext/binv/bset.
        (0x24, 1) => Op::Bclr,
        (0x24, 5) => Op::Bext,
        (0x34, 1) => Op::Binv,
        (0x14, 1) => Op::Bset,
        // Zbkb: pack/packh.
        (0x04, 4) => Op::Pack,
        (0x04, 7) => Op::Packh,
        // Zbkc/Zbc: clmul/clmulh; Zbc adds clmulr.
        (0x05, 1) => Op::Clmul,
        (0x05, 2) => Op::Clmulr,
        (0x05, 3) => Op::Clmulh,
        // Zicond: czero.eqz/czero.nez.
        (0x07, 5) => Op::CzeroEqz,
        (0x07, 7) => Op::CzeroNez,
        // Zbkx: xperm4/xperm8.
        (0x14, 2) => Op::Xperm4,
        (0x14, 4) => Op::Xperm8,
        // Zkne/Zknd: aes64 round instructions and the shared key-schedule XOR.
        (0x19, 0) => Op::Aes64Es,
        (0x1b, 0) => Op::Aes64Esm,
        (0x1d, 0) => Op::Aes64Ds,
        (0x1f, 0) => Op::Aes64Dsm,
        (0x3f, 0) => Op::Aes64Ks2,
        _ => return Err(DecodeError::new(f.word, "reserved op funct7/funct3")),
    };
    Ok(f.r(op))
}

fn decode_op_imm_32(f: &Fields) -> Result<Instruction, DecodeError> {
    let shamt5 = (f.word >> 20) & 0x1f;
    let shamt6 = (f.word >> 20) & 0x3f;
    match f.funct3 {
        0 => Ok(f.i(Op::Addiw, Imm::I(imm_i(f.word)))),
        1 => match f.funct7 {
            0x00 => Ok(f.i(Op::Slliw, Imm::Shamt(shamt5))),
            0x30 => {
                // RV64 Zbb word unary forms.
                let op = match shamt5 {
                    0 => Op::Clzw,
                    1 => Op::Ctzw,
                    2 => Op::Cpopw,
                    _ => return Err(DecodeError::new(f.word, "reserved Zbb word unary")),
                };
                Ok(f.i(op, Imm::I(0)))
            }
            // slli.uw: funct6=000010, imm[5:0] is the 6-bit shamt, so shamt[5]
            // sits in funct7 bit 0 (funct7 is 0x04 for shamt<32 and 0x05 otherwise).
            0x04 | 0x05 => Ok(f.i(Op::SlliUw, Imm::Shamt(shamt6))),
            _ => Err(DecodeError::new(f.word, "op-imm-32 funct3=1 reserved bits")),
        },
        5 => {
            let op = match f.funct7 {
                0x00 => Op::Srliw,
                0x20 => Op::Sraiw,
                0x30 => Op::Roriw,
                _ => return Err(DecodeError::new(f.word, "srlw/sraw/roriw reserved bits")),
            };
            Ok(f.i(op, Imm::Shamt(shamt5)))
        }
        _ => Err(DecodeError::new(f.word, "reserved op-imm-32 funct3")),
    }
}

fn decode_op_32(f: &Fields) -> Result<Instruction, DecodeError> {
    if f.funct7 == 0x01 {
        let op =
            muldiv_op(f.funct3, true).ok_or(DecodeError::new(f.word, "reserved op-32 M funct3"))?;
        return Ok(f.r(op));
    }
    // RV64 Zbb zext.h: opcode 0x3b, funct7=0x04, funct3=4, rs2=0.
    if f.funct7 == 0x04 && f.funct3 == 4 && f.rs2_bits == 0 {
        let mut ins = f.r(Op::ZextH);
        ins.rs2 = None;
        return Ok(ins);
    }
    let op = match (f.funct7, f.funct3) {
        (0x00, 0) => Op::Addw,
        (0x00, 1) => Op::Sllw,
        (0x00, 5) => Op::Srlw,
        (0x20, 0) => Op::Subw,
        (0x20, 5) => Op::Sraw,
        // Zba word forms.
        (0x04, 0) => Op::AddUw,
        // Zbkb packw (rs2 = 0 is the Zbb zext.h alias handled above).
        (0x04, 4) => Op::Packw,
        (0x10, 2) => Op::Sh1AddUw,
        (0x10, 4) => Op::Sh2AddUw,
        (0x10, 6) => Op::Sh3AddUw,
        // Zbb word rotates.
        (0x30, 1) => Op::Rolw,
        (0x30, 5) => Op::Rorw,
        _ => return Err(DecodeError::new(f.word, "reserved op-32 funct7/funct3")),
    };
    Ok(f.r(op))
}

fn decode_misc_mem(f: &Fields) -> Result<Instruction, DecodeError> {
    match f.funct3 {
        0 => {
            if f.rd_bits != 0 || f.rs1_bits != 0 {
                return Err(DecodeError::new(f.word, "fence reserved fields"));
            }
            Ok(Instruction {
                raw: f.raw(),
                op: Op::Fence,
                rd: None,
                rs1: None,
                rs2: None,
                rs3: None,
                imm: Some(Imm::Fence(FenceSpec::from_word(f.word))),
                csr: None,
            })
        }
        1 => {
            if f.rd_bits != 0 || f.rs1_bits != 0 || (f.word >> 20) != 0 {
                return Err(DecodeError::new(f.word, "fence.i reserved fields"));
            }
            Ok(f.system(Op::FenceI))
        }
        2 => {
            // Zicbom/Zicboz CMO encodings: funct7=0, rd=0, and bits 24:20 select the
            // operation (0 inval, 1 clean, 2 flush, 4 zero).
            if f.rd_bits != 0 || f.funct7 != 0 {
                return Err(DecodeError::new(f.word, "reserved CMO encoding"));
            }
            let op = match f.rs2_bits {
                0 => Op::CboInval,
                1 => Op::CboClean,
                2 => Op::CboFlush,
                4 => Op::CboZero,
                _ => return Err(DecodeError::new(f.word, "reserved CMO selector")),
            };
            Ok(Instruction {
                raw: f.raw(),
                op,
                rd: None,
                rs1: Some(f.rs1),
                rs2: None,
                rs3: None,
                imm: None,
                csr: None,
            })
        }
        _ => Err(DecodeError::new(f.word, "reserved misc-mem funct3")),
    }
}

fn decode_system(f: &Fields) -> Result<Instruction, DecodeError> {
    if f.funct3 == 0 {
        // sfence.vma: funct7=0x09, rd=0, rs1/rs2 arbitrary (x0 means all). S-mode
        // privileged instruction; legality (TVM/privilege) is checked in execute.
        let fence_op = match f.word >> 25 {
            0x09 => Some(Op::SfenceVma),
            0x0b => Some(Op::SinvalVma),
            0x11 => Some(Op::HfenceVvma),
            0x31 => Some(Op::HfenceGvma),
            _ => None,
        };
        if let Some(op) = fence_op {
            if f.rd_bits != 0 {
                return Err(DecodeError::new(f.word, "fence requires rd=0"));
            }
            return Ok(Instruction {
                raw: f.raw(),
                op,
                rd: None,
                rs1: Some(f.rs1),
                rs2: Some(f.rs2),
                rs3: None,
                imm: None,
                csr: None,
            });
        }
        // Svinval ordering fences: sfence.w.inval (rs2=0) and sfence.inval.ir (rs2=1)
        // share funct7=0x0c with fixed rd=0, rs1=0.
        if f.word >> 25 == 0x0c && f.rd_bits == 0 && f.rs1_bits == 0 {
            let op = match f.rs2_bits {
                0 => Op::SfenceWInval,
                1 => Op::SfenceInvalIr,
                _ => return Err(DecodeError::new(f.word, "reserved Svinval fence operand")),
            };
            return Ok(f.system(op));
        }
        if f.rd_bits != 0 || f.rs1_bits != 0 {
            return Err(DecodeError::new(
                f.word,
                "system instruction reserved fields",
            ));
        }
        let op = match f.word >> 20 {
            0x000 => Op::Ecall,
            0x001 => Op::Ebreak,
            0x102 => Op::Sret,
            0x302 => Op::Mret,
            0x105 => Op::Wfi,
            _ => return Err(DecodeError::new(f.word, "reserved system instruction")),
        };
        return Ok(f.system(op));
    }
    if f.funct3 == 4 {
        return decode_mop(f);
    }
    let (op, imm_form) = match f.funct3 {
        1 => (Op::Csrrw, false),
        2 => (Op::Csrrs, false),
        3 => (Op::Csrrc, false),
        5 => (Op::Csrrwi, true),
        6 => (Op::Csrrsi, true),
        7 => (Op::Csrrci, true),
        _ => return Err(DecodeError::new(f.word, "reserved system funct3")),
    };
    if imm_form {
        Ok(f.csr(op, None, Some(f.rs1_bits as u8)))
    } else {
        Ok(f.csr(op, Some(f.rs1), None))
    }
}

/// Zimop may-be-operations: MOP.R.n (n=0..31) and MOP.RR.n (n=0..7) in SYSTEM funct3=4.
/// The `n` bits are spread across funct7 to leave room for future operand redefinition:
/// bit31=1, bits29:28=0; MOP.R has bit25=0 with bits24:22=111 and n={bit30,bit27,bit26,
/// bits21:20}; MOP.RR has bit25=1 with n={bit30,bit27,bit26} and rs2 in bits24:20.
fn decode_mop(f: &Fields) -> Result<Instruction, DecodeError> {
    if (f.word >> 31) & 1 == 0 || (f.word >> 28) & 0x3 != 0 {
        return Err(DecodeError::new(f.word, "reserved Zimop encoding"));
    }
    if (f.word >> 25) & 1 == 0 {
        if (f.word >> 22) & 0x7 != 0x7 {
            return Err(DecodeError::new(f.word, "reserved MOP.R encoding"));
        }
        let n = (((f.word >> 30) & 1) << 4)
            | (((f.word >> 27) & 1) << 3)
            | (((f.word >> 26) & 1) << 2)
            | ((f.word >> 20) & 0x3);
        return Ok(Instruction {
            raw: f.raw(),
            op: Op::MopR(n as u8),
            rd: Some(f.rd),
            rs1: Some(f.rs1),
            rs2: None,
            rs3: None,
            imm: None,
            csr: None,
        });
    }
    let n = (((f.word >> 30) & 1) << 2) | (((f.word >> 27) & 1) << 1) | ((f.word >> 26) & 1);
    Ok(Instruction {
        raw: f.raw(),
        op: Op::MopRr(n as u8),
        rd: Some(f.rd),
        rs1: Some(f.rs1),
        rs2: Some(f.rs2),
        rs3: None,
        imm: None,
        csr: None,
    })
}

// ---- A (atomics): opcode 0x2f ---------------------------------------------------------

fn decode_atomic(f: &Fields) -> Result<Instruction, DecodeError> {
    let funct5 = (f.word >> 27) & 0x1f;
    // Zacas compare-and-swap carries a 16-byte width (funct3=4; qword) in addition to 2/3.
    if funct5 == 0x05 {
        let op = match f.funct3 {
            2 => Op::AmoCasW,
            3 => Op::AmoCasD,
            4 => {
                if f.rd_bits & 1 != 0 || f.rs2_bits & 1 != 0 {
                    return Err(DecodeError::new(f.word, "amocas.q requires even rd/rs2"));
                }
                Op::AmoCasQ
            }
            _ => return Err(DecodeError::new(f.word, "reserved Zacas width funct3")),
        };
        return Ok(atom(f, op, true));
    }
    let is_d = match f.funct3 {
        2 => false,
        3 => true,
        _ => return Err(DecodeError::new(f.word, "reserved atomic width funct3")),
    };
    match funct5 {
        // LR.W/LR.D: rs2 must be zero; aq/rl bits (26:25) are exposed via atomic_ordering().
        0x02 => {
            if f.rs2_bits != 0 {
                return Err(DecodeError::new(f.word, "lr requires rs2=0"));
            }
            Ok(atom(f, if is_d { Op::LrD } else { Op::LrW }, false))
        }
        0x03 => Ok(atom(f, if is_d { Op::ScD } else { Op::ScW }, true)),
        0x00 | 0x01 | 0x04 | 0x08 | 0x0c | 0x10 | 0x14 | 0x18 | 0x1c => {
            let op = match (funct5, is_d) {
                (0x00, false) => Op::AmoAddW,
                (0x00, true) => Op::AmoAddD,
                (0x01, false) => Op::AmoSwapW,
                (0x01, true) => Op::AmoSwapD,
                (0x04, false) => Op::AmoXorW,
                (0x04, true) => Op::AmoXorD,
                (0x08, false) => Op::AmoOrW,
                (0x08, true) => Op::AmoOrD,
                (0x0c, false) => Op::AmoAndW,
                (0x0c, true) => Op::AmoAndD,
                (0x10, false) => Op::AmoMinW,
                (0x10, true) => Op::AmoMinD,
                (0x14, false) => Op::AmoMaxW,
                (0x14, true) => Op::AmoMaxD,
                (0x18, false) => Op::AmoMinuW,
                (0x18, true) => Op::AmoMinuD,
                (0x1c, false) => Op::AmoMaxuW,
                (0x1c, true) => Op::AmoMaxuD,
                _ => unreachable!(),
            };
            Ok(atom(f, op, true))
        }
        _ => Err(DecodeError::new(f.word, "reserved atomic funct5")),
    }
}

fn atom(f: &Fields, op: Op, read_rs2: bool) -> Instruction {
    Instruction {
        raw: f.raw(),
        op,
        rd: Some(f.rd),
        rs1: Some(f.rs1),
        rs2: read_rs2.then_some(f.rs2),
        rs3: None,
        imm: None,
        csr: None,
    }
}

// ---- F/D loads, stores and fused multiply-add -----------------------------------------

fn decode_fload(f: &Fields) -> Result<Instruction, DecodeError> {
    let op = match f.funct3 {
        2 => Op::Flw,
        3 => Op::Fld,
        _ => return Err(DecodeError::new(f.word, "reserved FP load funct3")),
    };
    Ok(f.fload(op))
}

fn decode_fstore(f: &Fields) -> Result<Instruction, DecodeError> {
    let op = match f.funct3 {
        2 => Op::Fsw,
        3 => Op::Fsd,
        _ => return Err(DecodeError::new(f.word, "reserved FP store funct3")),
    };
    Ok(f.fstore(op))
}

fn decode_fma(f: &Fields) -> Result<Instruction, DecodeError> {
    let fmt = (f.word >> 25) & 0x3;
    let rm = f.funct3 as u8;
    if !valid_rm(rm) {
        return Err(DecodeError::new(f.word, "reserved FP rounding mode"));
    }
    let op = match (fmt, f.opcode) {
        (0, 0x43) => Op::FmaddS,
        (0, 0x47) => Op::FmsubS,
        (0, 0x4b) => Op::FnmsubS,
        (0, 0x4f) => Op::FnmaddS,
        (1, 0x43) => Op::FmaddD,
        (1, 0x47) => Op::FmsubD,
        (1, 0x4b) => Op::FnmsubD,
        (1, 0x4f) => Op::FnmaddD,
        _ => return Err(DecodeError::new(f.word, "reserved FMA format")),
    };
    Ok(f.fp_fma(op, rm))
}

/// RISC-V rounding-mode field: 0..4 (RNE/RTZ/RDN/RUP/RMM), 7 (dynamic frm); 5/6 reserved.
fn valid_rm(rm: u8) -> bool {
    matches!(rm, 0..=4 | 7)
}

fn rm_or_err(f: &Fields) -> Result<u8, DecodeError> {
    let rm = f.funct3 as u8;
    if valid_rm(rm) {
        Ok(rm)
    } else {
        Err(DecodeError::new(f.word, "reserved FP rounding mode"))
    }
}

fn fp_cmp(f: &Fields, op: Op) -> Instruction {
    Instruction {
        raw: f.raw(),
        op,
        rd: Some(f.rd),
        rs1: Reg::f(f.rs1_bits as u8),
        rs2: Reg::f(f.rs2_bits as u8),
        rs3: None,
        imm: None,
        csr: None,
    }
}

fn fp_f_to_x(f: &Fields, op: Op) -> Instruction {
    Instruction {
        raw: f.raw(),
        op,
        rd: Some(f.rd),
        rs1: Reg::f(f.rs1_bits as u8),
        rs2: None,
        rs3: None,
        imm: None,
        csr: None,
    }
}

fn fp_x_to_f(f: &Fields, op: Op) -> Instruction {
    Instruction {
        raw: f.raw(),
        op,
        rd: Reg::f(f.rd_bits as u8),
        rs1: Some(f.rs1),
        rs2: None,
        rs3: None,
        imm: None,
        csr: None,
    }
}

// ---- F/D arithmetic, compare, convert: opcode 0x53 ------------------------------------

fn decode_op_fp(f: &Fields) -> Result<Instruction, DecodeError> {
    let funct7 = f.funct7;
    let funct3 = f.funct3;
    let rs2 = f.rs2_bits;
    // Arithmetic with an explicit/dynamic rounding mode.
    match funct7 {
        0x00 => return Ok(f.fp_rr(Op::FaddS, rm_or_err(f)?)),
        0x04 => return Ok(f.fp_rr(Op::FsubS, rm_or_err(f)?)),
        0x08 => return Ok(f.fp_rr(Op::FmulS, rm_or_err(f)?)),
        0x0c => return Ok(f.fp_rr(Op::FdivS, rm_or_err(f)?)),
        0x2c => {
            if rs2 != 0 {
                return Err(DecodeError::new(f.word, "fsqrt.s requires rs2=0"));
            }
            return Ok(f.fp_rr(Op::FsqrtS, rm_or_err(f)?));
        }
        0x01 => return Ok(f.fp_rr(Op::FaddD, rm_or_err(f)?)),
        0x05 => return Ok(f.fp_rr(Op::FsubD, rm_or_err(f)?)),
        0x09 => return Ok(f.fp_rr(Op::FmulD, rm_or_err(f)?)),
        0x0d => return Ok(f.fp_rr(Op::FdivD, rm_or_err(f)?)),
        0x2d => {
            if rs2 != 0 {
                return Err(DecodeError::new(f.word, "fsqrt.d requires rs2=0"));
            }
            return Ok(f.fp_rr(Op::FsqrtD, rm_or_err(f)?));
        }
        // Sign injection / min / max (funct3 selects the operation; no rounding field).
        0x10 => {
            let op = match funct3 {
                0 => Op::FsgnjS,
                1 => Op::FsgnjnS,
                2 => Op::FsgnjxS,
                _ => return Err(DecodeError::new(f.word, "reserved fsgnj.s funct3")),
            };
            return Ok(f.fp_rr_no_rm(op));
        }
        0x11 => {
            let op = match funct3 {
                0 => Op::FsgnjD,
                1 => Op::FsgnjnD,
                2 => Op::FsgnjxD,
                _ => return Err(DecodeError::new(f.word, "reserved fsgnj.d funct3")),
            };
            return Ok(f.fp_rr_no_rm(op));
        }
        0x14 => {
            let op = match funct3 {
                0 => Op::FminS,
                1 => Op::FmaxS,
                _ => return Err(DecodeError::new(f.word, "reserved fmin/fmax.s funct3")),
            };
            return Ok(f.fp_rr_no_rm(op));
        }
        0x15 => {
            let op = match funct3 {
                0 => Op::FminD,
                1 => Op::FmaxD,
                _ => return Err(DecodeError::new(f.word, "reserved fmin/fmax.d funct3")),
            };
            return Ok(f.fp_rr_no_rm(op));
        }
        // Comparisons: rd is an integer register; funct3 selects eq/lt/le.
        0x50 => {
            let op = match funct3 {
                2 => Op::FeqS,
                1 => Op::FltS,
                0 => Op::FleS,
                _ => return Err(DecodeError::new(f.word, "reserved FP compare.s funct3")),
            };
            return Ok(fp_cmp(f, op));
        }
        0x51 => {
            let op = match funct3 {
                2 => Op::FeqD,
                1 => Op::FltD,
                0 => Op::FleD,
                _ => return Err(DecodeError::new(f.word, "reserved FP compare.d funct3")),
            };
            return Ok(fp_cmp(f, op));
        }
        // F->int conversions (rs2 selects w/wu/l/lu; funct3 is the rounding mode).
        0x60 => {
            let op = match rs2 {
                0 => Op::FcvtWS,
                1 => Op::FcvtWuS,
                2 => Op::FcvtLS,
                3 => Op::FcvtLuS,
                _ => return Err(DecodeError::new(f.word, "reserved fcvt.w/l.s selector")),
            };
            return Ok(f.fp_rr_int_rd(op, rm_or_err(f)?));
        }
        0x61 => {
            let op = match rs2 {
                0 => Op::FcvtWD,
                1 => Op::FcvtWuD,
                2 => Op::FcvtLD,
                3 => Op::FcvtLuD,
                _ => return Err(DecodeError::new(f.word, "reserved fcvt.w/l.d selector")),
            };
            return Ok(f.fp_rr_int_rd(op, rm_or_err(f)?));
        }
        // int->F conversions.
        0x68 => {
            let op = match rs2 {
                0 => Op::FcvtSW,
                1 => Op::FcvtSWu,
                2 => Op::FcvtSL,
                3 => Op::FcvtSLu,
                _ => return Err(DecodeError::new(f.word, "reserved fcvt.s.w/l selector")),
            };
            return Ok(f.fp_rr_int_rs(op, rm_or_err(f)?));
        }
        0x69 => {
            let op = match rs2 {
                0 => Op::FcvtDW,
                1 => Op::FcvtDWu,
                2 => Op::FcvtDL,
                3 => Op::FcvtDLu,
                _ => return Err(DecodeError::new(f.word, "reserved fcvt.d.w/l selector")),
            };
            return Ok(f.fp_rr_int_rs(op, rm_or_err(f)?));
        }
        // fclass / fmv.x.w / fmv.w.x and their double counterparts (rs2=0).
        0x70 => {
            if rs2 != 0 {
                return Err(DecodeError::new(f.word, "fclass.s/fmv.x.w requires rs2=0"));
            }
            return match funct3 {
                1 => Ok(fp_f_to_x(f, Op::FclassS)),
                0 => Ok(fp_f_to_x(f, Op::FmvXW)),
                _ => Err(DecodeError::new(f.word, "reserved fclass.s/fmv.x.w funct3")),
            };
        }
        0x71 => {
            if rs2 != 0 {
                return Err(DecodeError::new(f.word, "fclass.d/fmv.x.d requires rs2=0"));
            }
            return match funct3 {
                1 => Ok(fp_f_to_x(f, Op::FclassD)),
                0 => Ok(fp_f_to_x(f, Op::FmvXD)),
                _ => Err(DecodeError::new(f.word, "reserved fclass.d/fmv.x.d funct3")),
            };
        }
        0x78 => {
            if rs2 != 0 || funct3 != 0 {
                return Err(DecodeError::new(f.word, "fmv.w.x requires rs2=0, funct3=0"));
            }
            return Ok(fp_x_to_f(f, Op::FmvWX));
        }
        0x79 => {
            if rs2 != 0 || funct3 != 0 {
                return Err(DecodeError::new(f.word, "fmv.d.x requires rs2=0, funct3=0"));
            }
            return Ok(fp_x_to_f(f, Op::FmvDX));
        }
        // Precision conversions: fcvt.s.d (rs2=1) and fcvt.d.s (rs2=0).
        0x20 => {
            if rs2 != 1 {
                return Err(DecodeError::new(f.word, "fcvt.s.d requires rs2=1"));
            }
            return Ok(f.fp_rr(Op::FcvtSD, rm_or_err(f)?));
        }
        0x21 => {
            if rs2 != 0 {
                return Err(DecodeError::new(f.word, "fcvt.d.s requires rs2=0"));
            }
            return Ok(f.fp_rr(Op::FcvtDS, rm_or_err(f)?));
        }
        _ => {}
    }
    Err(DecodeError::new(f.word, "reserved OP-FP funct7"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ins(word: u32) -> Instruction {
        decode(word).unwrap_or_else(|e| panic!("decode failed: {e}"))
    }

    #[test]
    fn decodes_upper_and_control() {
        let i = ins(0x0010_02b7);
        assert_eq!(
            (i.op, i.rd, i.imm),
            (Op::Lui, Reg::new(5), Some(Imm::U(0x0010_0000)))
        );
        let i = ins(0x0015_0513);
        assert_eq!(
            (i.op, i.rd, i.imm),
            (Op::Addi, Reg::new(10), Some(Imm::I(1)))
        );
        let i = ins(0xffdf_f0ef);
        assert_eq!(
            (i.op, i.rd, i.imm),
            (Op::Jal, Reg::new(1), Some(Imm::J(-4)))
        );
        let i = ins(0x00b5_0463);
        assert_eq!((i.op, i.imm), (Op::Beq, Some(Imm::B(8))));
    }

    #[test]
    fn decodes_loads_stores_and_alu() {
        let i = ins(0x0062_a023);
        assert_eq!(
            (i.op, i.rs1, i.rs2, i.imm),
            (Op::Sw, Reg::new(5), Reg::new(6), Some(Imm::S(0)))
        );
        let i = ins(0x0035_1513);
        assert_eq!((i.op, i.imm), (Op::Slli, Some(Imm::Shamt(3))));
        let i = ins(0x4035_5513);
        assert_eq!((i.op, i.imm), (Op::Srai, Some(Imm::Shamt(3))));
        let i = ins(0x02c5_8533);
        assert_eq!(i.op, Op::Mul);
        let i = ins(0x02c5_d53b);
        assert_eq!(i.op, Op::Divuw);
    }

    #[test]
    fn decodes_system_and_csr() {
        assert_eq!(ins(0x0000_0073).op, Op::Ecall);
        assert_eq!(ins(0x0010_0073).op, Op::Ebreak);
        assert_eq!(ins(0x3020_0073).op, Op::Mret);
        assert_eq!(ins(0x1050_0073).op, Op::Wfi);
        let i = ins(0x3405_1073);
        assert_eq!(i.op, Op::Csrrw);
        assert_eq!(i.csr, Some(crate::csr::MSCRATCH));
        let i = ins(0x3400_5073);
        assert_eq!((i.op, i.imm), (Op::Csrrwi, Some(Imm::Zimm(0))));
    }

    #[test]
    fn decodes_fence_fields_and_atomic_ordering() {
        let i = ins(0x0ff0_000f);
        assert_eq!(i.op, Op::Fence);
        assert_eq!(
            i.imm,
            Some(Imm::Fence(FenceSpec {
                fm: 0,
                pred: 0xf,
                succ: 0xf
            }))
        );
        let i = ins(0x0330_000f);
        assert_eq!(
            i.imm,
            Some(Imm::Fence(FenceSpec {
                fm: 0,
                pred: 3,
                succ: 3
            }))
        );
        let i = ins(0x8330_000f);
        assert_eq!(
            i.imm,
            Some(Imm::Fence(FenceSpec {
                fm: 8,
                pred: 3,
                succ: 3
            }))
        );
        let lr = ins(0x1405_a52f); // lr.w.aq a0, (a1)
        assert_eq!(
            lr.atomic_ordering(),
            Some(crate::types::AtomicOrdering {
                aq: true,
                rl: false
            })
        );
        let amo = ins(0x06b6_252f); // amoadd.w.aqrl a0, a1, (a2)
        assert_eq!(
            amo.atomic_ordering(),
            Some(crate::types::AtomicOrdering { aq: true, rl: true })
        );
    }

    #[test]
    fn decodes_scalar_crypto_extensions() {
        // Zbkb / Zbkc / Zbkx (rd=a0, rs1=a1, rs2=a2).
        for (word, op) in [
            (0x08c5_c533, Op::Pack),
            (0x08c5_f533, Op::Packh),
            (0x08c5_c53b, Op::Packw),
            (0x0ac5_9533, Op::Clmul),
            (0x0ac5_b533, Op::Clmulh),
            (0x28c5_a533, Op::Xperm4),
            (0x28c5_c533, Op::Xperm8),
            // Zknd / Zkne
            (0x32c5_8533, Op::Aes64Es),
            (0x36c5_8533, Op::Aes64Esm),
            (0x3ac5_8533, Op::Aes64Ds),
            (0x3ec5_8533, Op::Aes64Dsm),
            (0x3005_9513, Op::Aes64Im),
            (0x7ec5_8533, Op::Aes64Ks2),
            // Zknh
            (0x1005_9513, Op::Sha256Sum0),
            (0x1015_9513, Op::Sha256Sum1),
            (0x1025_9513, Op::Sha256Sig0),
            (0x1035_9513, Op::Sha256Sig1),
            (0x1045_9513, Op::Sha512Sum0),
            (0x1055_9513, Op::Sha512Sum1),
            (0x1065_9513, Op::Sha512Sig0),
            (0x1075_9513, Op::Sha512Sig1),
            // Zksh
            (0x1085_9513, Op::Sm3P0),
            (0x1095_9513, Op::Sm3P1),
        ] {
            let i = ins(word);
            assert_eq!(i.op, op, "word 0x{word:08x}");
        }
        let i = ins(0x6875_d513);
        assert_eq!((i.op, i.rd, i.rs1), (Op::Brev8, Reg::new(10), Reg::new(11)));
        let i = ins(0x3175_1513);
        assert_eq!((i.op, i.imm), (Op::Aes64Ks1i, Some(Imm::Zimm(7))));
        // Zksed carries the byte select in bits 31:30.
        let i = ins(0x30c5_8533);
        assert_eq!(
            (i.op, i.rs2, i.imm),
            (Op::Sm4Ed, Reg::new(12), Some(Imm::Zimm(0)))
        );
        let i = ins(0x70c5_8533);
        assert_eq!((i.op, i.imm), (Op::Sm4Ed, Some(Imm::Zimm(1))));
        let i = ins(0x34c5_8533);
        assert_eq!((i.op, i.imm), (Op::Sm4Ks, Some(Imm::Zimm(0))));
        let i = ins(0xf4c5_8533);
        assert_eq!((i.op, i.imm), (Op::Sm4Ks, Some(Imm::Zimm(3))));
    }

    #[test]
    fn rejects_reserved_crypto_encodings() {
        // aes64ks1i rnum=11 is reserved.
        assert!(decode(0x31b5_1513).is_err());
        // Zknh selector 10 is reserved.
        assert!(decode(0x10a5_9513).is_err());
        // aes32esi is RV32-only.
        assert!(decode(0x22c5_8533).is_err());
        // clmulr belongs to Zbc, not Zbkc; decode accepts it as the Zbc op.
        assert_eq!(ins(0x0ac5_a533).op, Op::Clmulr);
    }

    #[test]
    fn rejects_reserved_encodings() {
        assert!(decode(0x0000_0000).is_err());
        assert!(decode(0x0000_2000 | (7 << 12) | 0x03).is_err());
        assert!(decode((0x02 << 12) | 0x63).is_err());
        assert!(decode(0x4205_1513).is_err());
        assert!(decode(0x0000_0073 | (1 << 15)).is_err());
        // FENCE rd/rs1 are reserved and must be zero.
        assert!(decode(0x0ff0_000f | (1 << 7)).is_err());
        assert!(decode(0x0ff0_000f | (1 << 15)).is_err());
    }

    #[test]
    fn decodes_cmo_and_prefetch_hints() {
        for (word, op) in [
            (0x0005_200f, Op::CboInval),
            (0x0015_200f, Op::CboClean),
            (0x0025_200f, Op::CboFlush),
            (0x0045_200f, Op::CboZero),
        ] {
            let i = ins(word);
            assert_eq!(i.op, op, "{word:#x}");
            assert_eq!(i.rd, None);
            assert_eq!(i.rs1, Reg::new(10));
            assert_eq!(i.rs2, None);
            assert_eq!(i.imm, None);
            assert_eq!(crate::encode(&i).unwrap(), word, "{word:#x}");
            assert_eq!(
                crate::format_instruction(&i),
                format!("{} (a0)", op.mnemonic()),
                "{word:#x}"
            );
        }
        // Zicbom/Zicboz errors: reserved selector, rd != 0, funct7 != 0.
        assert!(decode(0x0035_200f).is_err());
        assert!(decode(0x0045_200f | (1 << 7)).is_err());
        assert!(decode(0x0045_200f | (1 << 25)).is_err());

        // Zicbop prefetch.i/r/w: ORI x0, rs1, offset<<5 | kind (0/1/3).
        for (word, op, offset, text) in [
            (0x0005_6013, Op::PrefetchI, 0i64, "prefetch.i 0(a0)"),
            (0x0205_6013, Op::PrefetchI, 32, "prefetch.i 32(a0)"),
            (0xfe05_6013, Op::PrefetchI, -32, "prefetch.i -32(a0)"),
            (0x0215_6013, Op::PrefetchR, 32, "prefetch.r 32(a0)"),
            (0x0435_6013, Op::PrefetchW, 64, "prefetch.w 64(a0)"),
        ] {
            let i = ins(word);
            assert_eq!(i.op, op, "{word:#x}");
            assert_eq!(i.rs1, Reg::new(10));
            assert_eq!(i.imm, Some(Imm::I(offset)), "{word:#x}");
            assert_eq!(crate::encode(&i).unwrap(), word, "{word:#x}");
            assert_eq!(crate::format_instruction(&i), text, "{word:#x}");
        }
        // ORI x0, a0, imm with a non-prefetch low-5 selector stays ORI; the
        // canonical ori x0, x0, 0 HINT also stays ORI.
        assert_eq!(ins(0x0025_6013).op, Op::Ori);
        assert_eq!(ins(0x0000_6013).op, Op::Ori);
        // Encoding rejects misaligned/out-of-range prefetch offsets.
        let mut bad = ins(0x0205_6013);
        bad.imm = Some(Imm::I(1));
        assert!(crate::encode(&bad).is_err());
        bad.imm = Some(Imm::I(2048));
        assert!(crate::encode(&bad).is_err());
    }

    #[test]
    fn slli_uw_decodes_6_bit_shamt_with_bit5_in_funct7() {
        for sh in [0u32, 1, 31, 32, 39, 43, 63] {
            let word = (0x02u32 << 26) | (sh << 20) | (13 << 15) | (1 << 12) | (14 << 7) | 0x1b;
            let i = ins(word);
            assert_eq!(i.op, Op::SlliUw, "shamt {sh}");
            assert_eq!(i.imm, Some(Imm::Shamt(sh)), "shamt {sh}");
            assert_eq!(crate::encode(&i).unwrap(), word, "shamt {sh}");
            assert_eq!(
                crate::format_instruction(&i),
                format!("slli.uw a4, a3, {sh}")
            );
        }
        // funct6=000011 is reserved: 0x06/0x07 stay rejected.
        let bad = (0x03u32 << 26) | (1 << 12) | 0x1b;
        assert_eq!(decode(bad).unwrap_err().bits, bad);
    }

    #[test]
    fn decoder_never_panics_on_sample_space() {
        let mut x = 0x1234_5678u32;
        for _ in 0..100_000 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            if let Ok(i) = decode(x) {
                assert_eq!(i.raw.bits, x);
            }
        }
    }
}

#[cfg(test)]
mod ame_tests {
    use super::*;
    use crate::{encode, format_instruction};

    #[test]
    fn decodes_encodes_and_formats_ame_pilot_subset() {
        let samples = [
            (0xa4a0_002b, Op::AmeRelease, "ame.release"),
            (0xa495_852b, Op::AmeAcquire, "ame.acquire a0, a1"),
            (0xa205_852b, Op::Agettyp, "agettyp a0, a11"),
            (0xa215_852b, Op::Asettyp, "asettyp a10, a1"),
            (0xa225_852b, Op::Mgettyp, "mgettyp a0, m11"),
            (0xa235_852b, Op::Msettyp, "msettyp m10, a1"),
            (0xa600_052b, Op::MzeroAcc, "mzero.2d.acc a10"),
            (0xa600_852b, Op::MzeroM, "mzero.2d.m m10"),
            (0xa3c5_852b, Op::MmovMA, "mmov.m.a m10, a11"),
            (0xa3d5_852b, Op::MmovAM, "mmov.a.m a10, m11"),
            (0xa3e5_852b, Op::MmovMM, "mmov.m.m m10, m11"),
            (0x94c5_852b, Op::Mmulacc2d, "mmulacc.2d a10, m11, m12"),
            (0x1cc5_852b, Op::MmulaccEw, "mmulacc.ew a10, m11, m12"),
            (0xa385_852b, Op::MlsRm, "mls.rm m10, a1"),
            (0xa375_852b, Op::MlsCm, "mls.cm m10, a1"),
            (0xa365_852b, Op::Mls1r, "mls.1r m10, a1"),
            (0xa3b5_852b, Op::MssRm, "mss.rm m10, a1"),
            (0xa3a5_852b, Op::MssCm, "mss.cm m10, a1"),
            (0xa395_852b, Op::Mss1r, "mss.1r m10, a1"),
        ];
        for (word, op, text) in samples {
            let ins = decode(word).unwrap_or_else(|e| panic!("decode 0x{word:08x}: {e}"));
            assert_eq!(ins.op, op, "0x{word:08x}");
            assert_eq!(encode(&ins).unwrap(), word, "roundtrip 0x{word:08x}");
            assert_eq!(format_instruction(&ins), text);
        }
    }

    #[test]
    fn rejects_reserved_and_unimplemented_ame_encodings() {
        // opcode 0x2b with unimplemented funct7=0x00.
        assert!(decode(0x0000_002b).is_err());
        // agettyp with funct3=1.
        assert!(decode(0xa205_952b).is_err());
        // mzero with reserved R1 selector 2.
        assert!(decode(0xa601_052b).is_err());
        // ame.release with nonzero fixed fields.
        assert!(decode(0xa4a1_802b).is_err());
    }

    #[test]
    fn ame_instructions_are_profile_gated() {
        let base = crate::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        let ame = crate::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_ame();
        let ins = decode(0xa4a0_002b).unwrap();
        assert!(!base.allows(&ins));
        assert!(ame.allows(&ins));
        let ins = decode(0x94c5_852b).unwrap();
        assert!(!base.allows(&ins));
        assert!(ame.allows(&ins));
    }
}
