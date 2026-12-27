// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! RVC (16-bit compressed instruction) decoder and expander.
//!
//! Compressed instructions are expanded at decode time into the same canonical `Instruction`
//! as their 32-bit equivalents, with `raw.len = 2` and the 16-bit parcel retained in
//! `raw.bits`. No compressed execution path exists: hart executes the expanded operation and
//! advances PC by `raw.len`. HINT encodings expand to harmless operations (usually writing
//! x0); reserved encodings return `DecodeError` and trap as illegal instructions.
//!
//! RV64C covers the C extension plus the C.FLD/C.FSD/C.FLDSP/C.FSDSP encodings valid when D
//! is enabled; RV32-only C.FLW/C.FSW are reserved on RV64 (the same funct3 values mean
//! LD/SD on RV64). Quadrant 0/1/2 only: quadrant 3 is a 32-bit parcel by definition.

use crate::decode::DecodeError;
use crate::types::{Imm, Instruction, Op, RawInsn, Reg};

fn bit(h: u16, n: u32) -> i64 {
    ((h >> n) & 1) as i64
}

fn field(h: u16, lo: u32, len: u32) -> i64 {
    ((h >> lo) & ((1u16 << len) - 1)) as i64
}

fn sext(v: i64, width: u32) -> i64 {
    let shift = 64 - width;
    (v << shift) >> shift
}

fn ci_imm(h: u16) -> i64 {
    sext((bit(h, 12) << 5) | field(h, 2, 5), 6)
}

fn cj_imm(h: u16) -> i64 {
    let v = (bit(h, 12) << 11)
        | (bit(h, 8) << 10)
        | (field(h, 9, 2) << 8)
        | (bit(h, 6) << 7)
        | (bit(h, 7) << 6)
        | (bit(h, 2) << 5)
        | (bit(h, 11) << 4)
        | (field(h, 3, 3) << 1);
    sext(v, 12)
}

fn cb_imm(h: u16) -> i64 {
    let v = (bit(h, 12) << 8)
        | (bit(h, 6) << 7)
        | (bit(h, 5) << 6)
        | (bit(h, 2) << 5)
        | (field(h, 10, 2) << 3)
        | (field(h, 3, 2) << 1);
    sext(v, 9)
}

fn addi4spn_imm(h: u16) -> i64 {
    (field(h, 7, 4) << 6) | (field(h, 11, 2) << 4) | (bit(h, 5) << 3) | (bit(h, 6) << 2)
}

fn addi16sp_imm(h: u16) -> i64 {
    let v =
        (bit(h, 12) << 5) | (field(h, 3, 2) << 3) | (bit(h, 5) << 2) | (bit(h, 2) << 1) | bit(h, 6);
    sext(v, 6) << 4
}

fn lui_imm(h: u16) -> i64 {
    ci_imm(h) << 12
}

fn uimm_lwsp(h: u16) -> i64 {
    (field(h, 2, 2) << 6) | (bit(h, 12) << 5) | (field(h, 4, 3) << 2)
}

fn uimm_ldsp(h: u16) -> i64 {
    (field(h, 2, 3) << 6) | (bit(h, 12) << 5) | (field(h, 5, 2) << 3)
}

fn uimm_swsp(h: u16) -> i64 {
    (field(h, 7, 2) << 6) | (field(h, 9, 4) << 2)
}

fn uimm_sdsp(h: u16) -> i64 {
    (field(h, 7, 3) << 6) | (field(h, 10, 3) << 3)
}

fn uimm_lw(h: u16) -> i64 {
    (bit(h, 5) << 6) | (field(h, 10, 3) << 3) | (bit(h, 6) << 2)
}

fn uimm_ld(h: u16) -> i64 {
    (field(h, 5, 2) << 6) | (field(h, 10, 3) << 3)
}

fn shamt6(h: u16) -> u32 {
    ((bit(h, 12) << 5) | field(h, 2, 5)) as u32
}

fn rp(h: u16, lo: u32) -> Reg {
    Reg::x(8 + field(h, lo, 3) as u8).expect("compressed register in 8..15")
}

fn x(h: u16, lo: u32) -> Reg {
    Reg::x(field(h, lo, 5) as u8).expect("5-bit register")
}

fn f(h: u16, lo: u32) -> Reg {
    Reg::f(field(h, lo, 5) as u8).expect("5-bit f-register")
}

fn err(h: u16, reason: &'static str) -> DecodeError {
    DecodeError {
        bits: u32::from(h),
        reason,
    }
}

fn ins(
    h: u16,
    op: Op,
    rd: Option<Reg>,
    rs1: Option<Reg>,
    rs2: Option<Reg>,
    imm: Option<Imm>,
) -> Instruction {
    Instruction {
        raw: RawInsn::half(h),
        op,
        rd,
        rs1,
        rs2,
        rs3: None,
        imm,
        csr: None,
    }
}

/// Decode and expand one 16-bit RVC parcel.
///
/// Caller (hart) selects this only when the low two bits of the first parcel are not `0b11`.
/// Extension legality is still enforced afterwards by `Profile::allows` on the expanded op.
pub fn decode_compressed(h: u16) -> Result<Instruction, DecodeError> {
    let q = h & 0x3;
    let funct3 = (h >> 13) & 0x7;
    match q {
        0b00 => decode_q0(h, funct3),
        0b01 => decode_q1(h, funct3),
        0b10 => decode_q2(h, funct3),
        _ => Err(err(h, "not a compressed instruction parcel")),
    }
}

fn decode_q0(h: u16, funct3: u16) -> Result<Instruction, DecodeError> {
    match funct3 {
        0b000 => {
            let nzuimm = addi4spn_imm(h);
            if nzuimm == 0 {
                return Err(err(h, "c.addi4spn nzuimm=0 reserved"));
            }
            Ok(ins(
                h,
                Op::Addi,
                Some(rp(h, 2)),
                Some(Reg::SP),
                None,
                Some(Imm::I(nzuimm)),
            ))
        }
        0b001 => Ok(ins(
            h,
            Op::Fld,
            Some(Reg::f(8 + field(h, 2, 3) as u8).unwrap()),
            Some(rp(h, 7)),
            None,
            Some(Imm::I(uimm_ld(h))),
        )),
        0b010 => Ok(ins(
            h,
            Op::Lw,
            Some(rp(h, 2)),
            Some(rp(h, 7)),
            None,
            Some(Imm::I(uimm_lw(h))),
        )),
        0b011 => Ok(ins(
            h,
            Op::Ld,
            Some(rp(h, 2)),
            Some(rp(h, 7)),
            None,
            Some(Imm::I(uimm_ld(h))),
        )),
        0b101 => Ok(ins(
            h,
            Op::Fsd,
            None,
            Some(rp(h, 7)),
            Some(Reg::f(8 + field(h, 2, 3) as u8).unwrap()),
            Some(Imm::S(uimm_ld(h))),
        )),
        0b110 => Ok(ins(
            h,
            Op::Sw,
            None,
            Some(rp(h, 7)),
            Some(rp(h, 2)),
            Some(Imm::S(uimm_lw(h))),
        )),
        0b111 => Ok(ins(
            h,
            Op::Sd,
            None,
            Some(rp(h, 7)),
            Some(rp(h, 2)),
            Some(Imm::S(uimm_ld(h))),
        )),
        _ => Err(err(h, "c.addi4spn/rsvd quadrant-0 funct3")),
    }
}

fn decode_q1(h: u16, funct3: u16) -> Result<Instruction, DecodeError> {
    match funct3 {
        0b000 => {
            // C.NOP and HINTs expand to addi rd, rd, 0 (writes to x0 are dropped).
            let rd = x(h, 7);
            Ok(ins(
                h,
                Op::Addi,
                Some(rd),
                Some(rd),
                None,
                Some(Imm::I(ci_imm(h))),
            ))
        }
        0b001 => {
            // RV64: C.ADDIW; rd=0 is reserved. (On RV32 this encoding is C.JAL.)
            let rd = x(h, 7);
            if rd == Reg::ZERO {
                return Err(err(h, "c.addiw rd=0 reserved"));
            }
            Ok(ins(
                h,
                Op::Addiw,
                Some(rd),
                Some(rd),
                None,
                Some(Imm::I(ci_imm(h))),
            ))
        }
        0b010 => {
            let rd = x(h, 7);
            Ok(ins(
                h,
                Op::Addi,
                Some(rd),
                Some(Reg::ZERO),
                None,
                Some(Imm::I(ci_imm(h))),
            ))
        }
        0b011 => {
            let rd = x(h, 7);
            if rd == Reg::SP {
                let imm = addi16sp_imm(h);
                if imm == 0 {
                    return Err(err(h, "c.addi16sp nzimm=0 reserved"));
                }
                Ok(ins(
                    h,
                    Op::Addi,
                    Some(Reg::SP),
                    Some(Reg::SP),
                    None,
                    Some(Imm::I(imm)),
                ))
            } else if rd == Reg::ZERO {
                Err(err(h, "c.lui rd=0 reserved"))
            } else {
                let imm = lui_imm(h);
                if imm == 0 {
                    return Err(err(h, "c.lui nzimm=0 reserved"));
                }
                Ok(ins(h, Op::Lui, Some(rd), None, None, Some(Imm::U(imm))))
            }
        }
        0b100 => {
            let rd_p = rp(h, 7);
            let shamt = shamt6(h);
            let sub = (h >> 10) & 0x3;
            match sub {
                0b00 => Ok(ins(
                    h,
                    Op::Srli,
                    Some(rd_p),
                    Some(rd_p),
                    None,
                    Some(Imm::Shamt(shamt)),
                )),
                0b01 => Ok(ins(
                    h,
                    Op::Srai,
                    Some(rd_p),
                    Some(rd_p),
                    None,
                    Some(Imm::Shamt(shamt)),
                )),
                0b10 => Ok(ins(
                    h,
                    Op::Andi,
                    Some(rd_p),
                    Some(rd_p),
                    None,
                    Some(Imm::I(ci_imm(h))),
                )),
                _ => {
                    if (h >> 12) & 1 == 0 {
                        // c.sub/xor/or/and (RV32/64C)
                        let op = match (h >> 5) & 0x3 {
                            0b00 => Op::Sub,
                            0b01 => Op::Xor,
                            0b10 => Op::Or,
                            _ => Op::And,
                        };
                        Ok(ins(h, op, Some(rd_p), Some(rd_p), Some(rp(h, 2)), None))
                    } else {
                        // RV64: c.subw/c.addw; bits 6:5 00/01.
                        let op = match (h >> 5) & 0x3 {
                            0b00 => Op::Subw,
                            0b01 => Op::Addw,
                            _ => return Err(err(h, "c.subw/c.addw reserved bits")),
                        };
                        Ok(ins(h, op, Some(rd_p), Some(rd_p), Some(rp(h, 2)), None))
                    }
                }
            }
        }
        0b101 => {
            let imm = cj_imm(h);
            Ok(ins(
                h,
                Op::Jal,
                Some(Reg::ZERO),
                None,
                None,
                Some(Imm::J(imm)),
            ))
        }
        0b110 => {
            let rs1 = rp(h, 7);
            Ok(ins(
                h,
                Op::Beq,
                None,
                Some(rs1),
                Some(Reg::ZERO),
                Some(Imm::B(cb_imm(h))),
            ))
        }
        0b111 => {
            let rs1 = rp(h, 7);
            Ok(ins(
                h,
                Op::Bne,
                None,
                Some(rs1),
                Some(Reg::ZERO),
                Some(Imm::B(cb_imm(h))),
            ))
        }
        _ => Err(err(h, "quadrant-1 reserved funct3")),
    }
}

fn decode_q2(h: u16, funct3: u16) -> Result<Instruction, DecodeError> {
    match funct3 {
        0b000 => {
            let rd = x(h, 7);
            let shamt = shamt6(h);
            Ok(ins(
                h,
                Op::Slli,
                Some(rd),
                Some(rd),
                None,
                Some(Imm::Shamt(shamt)),
            ))
        }
        0b001 => {
            // QEMU allows f0 as the destination here (unlike integer c.ldsp rd=0).
            let rd = f(h, 7);
            Ok(ins(
                h,
                Op::Fld,
                Some(rd),
                Some(Reg::SP),
                None,
                Some(Imm::I(uimm_ldsp(h))),
            ))
        }
        0b010 => {
            let rd = x(h, 7);
            if rd == Reg::ZERO {
                return Err(err(h, "c.lwsp rd=0 reserved"));
            }
            Ok(ins(
                h,
                Op::Lw,
                Some(rd),
                Some(Reg::SP),
                None,
                Some(Imm::I(uimm_lwsp(h))),
            ))
        }
        0b011 => {
            let rd = x(h, 7);
            if rd == Reg::ZERO {
                return Err(err(h, "c.ldsp rd=0 reserved"));
            }
            Ok(ins(
                h,
                Op::Ld,
                Some(rd),
                Some(Reg::SP),
                None,
                Some(Imm::I(uimm_ldsp(h))),
            ))
        }
        0b100 => {
            let rd = x(h, 7);
            let rs2 = field(h, 2, 5) as u8;
            if (h >> 12) & 1 == 0 {
                if rs2 == 0 {
                    if rd == Reg::ZERO {
                        return Err(err(h, "c.jr rs1=0 reserved"));
                    }
                    Ok(ins(
                        h,
                        Op::Jalr,
                        Some(Reg::ZERO),
                        Some(rd),
                        None,
                        Some(Imm::I(0)),
                    ))
                } else {
                    // C.MV rd, rs2 -> add rd, x0, rs2 (rd=0 is a HINT).
                    Ok(ins(
                        h,
                        Op::Add,
                        Some(rd),
                        Some(Reg::ZERO),
                        Some(Reg::x(rs2).unwrap()),
                        None,
                    ))
                }
            } else if rs2 == 0 {
                if rd == Reg::ZERO {
                    Ok(ins(h, Op::Ebreak, None, None, None, None))
                } else {
                    // C.JALR rs1 -> jalr x1, 0(rs1); link = pc+2 via raw.len.
                    Ok(ins(
                        h,
                        Op::Jalr,
                        Some(Reg::RA),
                        Some(rd),
                        None,
                        Some(Imm::I(0)),
                    ))
                }
            } else {
                // C.ADD rd, rs2 -> add rd, rd, rs2 (rd=0 is a HINT).
                Ok(ins(
                    h,
                    Op::Add,
                    Some(rd),
                    Some(rd),
                    Some(Reg::x(rs2).unwrap()),
                    None,
                ))
            }
        }
        0b101 => {
            let rs2 = f(h, 2);
            Ok(ins(
                h,
                Op::Fsd,
                None,
                Some(Reg::SP),
                Some(rs2),
                Some(Imm::S(uimm_sdsp(h))),
            ))
        }
        0b110 => {
            let rs2 = x(h, 2);
            Ok(ins(
                h,
                Op::Sw,
                None,
                Some(Reg::SP),
                Some(rs2),
                Some(Imm::S(uimm_swsp(h))),
            ))
        }
        0b111 => {
            let rs2 = x(h, 2);
            Ok(ins(
                h,
                Op::Sd,
                None,
                Some(Reg::SP),
                Some(rs2),
                Some(Imm::S(uimm_sdsp(h))),
            ))
        }
        _ => Err(err(h, "quadrant-2 reserved funct3")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_common_compressed_forms() {
        // c.addi a0, 1: 0x0505
        let ins = decode_compressed(0x0505).unwrap();
        assert_eq!(ins.op, Op::Addi);
        assert_eq!((ins.rd, ins.rs1), (Reg::x(10), Reg::x(10)));
        assert_eq!(ins.imm, Some(Imm::I(1)));
        assert_eq!(ins.raw.len, 2);
        // c.ret / c.jr ra: 0x8082 (jalr x0, 0(ra))
        let ins = decode_compressed(0x8082).unwrap();
        assert_eq!(ins.op, Op::Jalr);
        assert_eq!((ins.rd, ins.rs1), (Some(Reg::ZERO), Some(Reg::RA)));
        // c.nop: 0x0001
        let ins = decode_compressed(0x0001).unwrap();
        assert_eq!(ins.op, Op::Addi);
        assert_eq!(ins.raw.len, 2);
        // c.jr x0 is reserved; 0x8002 is c.jr x0.
        assert!(decode_compressed(0x8002).is_err());
    }

    fn dec(h: u16) -> Instruction {
        decode_compressed(h).unwrap_or_else(|e| panic!("decode 0x{h:04x}: {e}"))
    }

    #[test]
    fn decodes_clang_generated_vectors() {
        // Encodings produced by clang/llvm-mc for rv64imafdc_zicsr_zifencei_zba_zbb_zbs.
        let cases: &[(u16, Op, Option<Imm>)] = &[
            (0x0505, Op::Addi, Some(Imm::I(1))),      // c.addi a0, 1
            (0x5579, Op::Addi, Some(Imm::I(-2))),     // c.li a0, -2
            (0x250d, Op::Addiw, Some(Imm::I(3))),     // c.addiw a0, 3
            (0x6105, Op::Addi, Some(Imm::I(32))),     // c.addi16sp sp, 32
            (0x713d, Op::Addi, Some(Imm::I(-32))),    // c.addi16sp sp, -32
            (0x6505, Op::Lui, Some(Imm::U(0x1000))),  // c.lui a0, 1
            (0x657d, Op::Lui, Some(Imm::U(0x1f000))), // c.lui a0, 0x1f
            (0x810d, Op::Srli, Some(Imm::Shamt(3))),  // c.srli a0, 3
            (0x8511, Op::Srai, Some(Imm::Shamt(4))),  // c.srai a0, 4
            (0x891d, Op::Andi, Some(Imm::I(7))),      // c.andi a0, 7
            (0x8d0d, Op::Sub, None),                  // c.sub a0, a1
            (0x8d2d, Op::Xor, None),                  // c.xor a0, a1
            (0x8d4d, Op::Or, None),                   // c.or a0, a1
            (0x8d6d, Op::And, None),                  // c.and a0, a1
            (0x9d0d, Op::Subw, None),                 // c.subw a0, a1
            (0x9d2d, Op::Addw, None),                 // c.addw a0, a1
            (0xa021, Op::Jal, Some(Imm::J(8))),       // c.j 8
            (0xc501, Op::Beq, Some(Imm::B(8))),       // c.beqz a0, 8
            (0xfd65, Op::Bne, Some(Imm::B(-8))),      // c.bnez a0, -8
            (0x0516, Op::Slli, Some(Imm::Shamt(5))),  // c.slli a0, 5
            (0x4532, Op::Lw, Some(Imm::I(12))),       // c.lwsp a0, 12(sp)
            (0x6542, Op::Ld, Some(Imm::I(16))),       // c.ldsp a0, 16(sp)
            (0xc62a, Op::Sw, Some(Imm::S(12))),       // c.swsp a0, 12(sp)
            (0xe82a, Op::Sd, Some(Imm::S(16))),       // c.sdsp a0, 16(sp)
            (0x8082, Op::Jalr, Some(Imm::I(0))),      // c.jr ra
            (0x9282, Op::Jalr, Some(Imm::I(0))),      // c.jalr t0
            (0x852e, Op::Add, None),                  // c.mv a0, a1
            (0x952e, Op::Add, None),                  // c.add a0, a1
            (0x9002, Op::Ebreak, None),               // c.ebreak
            (0x1008, Op::Addi, Some(Imm::I(32))),     // c.addi4spn a0, sp, 32
            (0x4588, Op::Lw, Some(Imm::I(8))),        // c.lw a0, 8(a1)
            (0x6988, Op::Ld, Some(Imm::I(16))),       // c.ld a0, 16(a1)
            (0xc588, Op::Sw, Some(Imm::S(8))),        // c.sw a0, 8(a1)
            (0xe988, Op::Sd, Some(Imm::S(16))),       // c.sd a0, 16(a1)
            (0x2588, Op::Fld, Some(Imm::I(8))),       // c.fld fa0, 8(a1)
            (0xa988, Op::Fsd, Some(Imm::S(16))),      // c.fsd fa0, 16(a1)
            (0x2542, Op::Fld, Some(Imm::I(16))),      // c.fldsp fa0, 16(sp)
            (0xa82a, Op::Fsd, Some(Imm::S(16))),      // c.fsdsp fa0, 16(sp)
            (0x0001, Op::Addi, Some(Imm::I(0))),      // c.nop
        ];
        for (h, op, imm) in cases {
            let i = dec(*h);
            assert_eq!(i.op, *op, "0x{h:04x}");
            assert_eq!(i.imm, *imm, "0x{h:04x}");
            assert_eq!(i.raw.len, 2);
            assert_eq!(i.raw.bits, u32::from(*h));
        }
        // Link/target details for compressed control transfers.
        let j = dec(0x9282); // c.jalr t0 -> jalr ra, 0(t0)
        assert_eq!((j.rd, j.rs1), (Some(Reg::RA), Some(Reg::x(5).unwrap())));
        let mv = dec(0x852e); // c.mv a0, a1 -> add a0, x0, a1
        assert_eq!(
            (mv.rd, mv.rs1, mv.rs2),
            (
                Some(Reg::x(10).unwrap()),
                Some(Reg::ZERO),
                Some(Reg::x(11).unwrap())
            )
        );
        let add = dec(0x952e); // c.add a0, a1 -> add a0, a0, a1
        assert_eq!(
            (add.rd, add.rs1, add.rs2),
            (
                Some(Reg::x(10).unwrap()),
                Some(Reg::x(10).unwrap()),
                Some(Reg::x(11).unwrap())
            )
        );
        // Reserved forms.
        assert!(decode_compressed(0x0000).is_err()); // c.addi4spn nzuimm=0
        assert!(decode_compressed(0x2001).is_err()); // c.addiw rd=0 reserved
        assert!(decode_compressed(0x6005).is_err()); // c.lui rd=0 reserved
        assert!(decode_compressed(0x6101).is_err()); // c.addi16sp nzimm=0 reserved
        assert!(decode_compressed(0x8002).is_err()); // c.jr x0 reserved
    }

    #[test]
    fn all_parcels_decode_or_reject_without_panics() {
        for h in 0u32..=0xffff {
            let h = h as u16;
            if h & 0x3 == 0x3 {
                assert!(decode_compressed(h).is_err());
                continue;
            }
            if let Ok(ins) = decode_compressed(h) {
                assert_eq!(ins.raw.len, 2);
                // Every expansion must be encodable as its canonical 32-bit form.
                crate::encode::encode(&ins).unwrap_or_else(|e| {
                    panic!("expand 0x{h:04x} ({:?}) not encodable: {e}", ins.op)
                });
            }
        }
    }
}
