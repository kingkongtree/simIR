// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Shared bit-field helpers for the decoder and encoder.
//!
//! Keeping field extraction/sign extension here makes the format rules explicit and keeps
//! decode/encode symmetric; tests in this module pin the immediate layouts.

use crate::types::Reg;

pub(crate) fn reg_field(bits: u32) -> Reg {
    Reg::new((bits & 0x1f) as u8).expect("5-bit register field")
}

pub(crate) fn sext(value: u32, width: u32) -> i64 {
    let shift = 64 - width;
    (((value as u64) << shift) as i64) >> shift
}

// ---- decode: immediate extraction -----------------------------------------------------

pub(crate) fn imm_i(word: u32) -> i64 {
    sext(word >> 20, 12)
}

pub(crate) fn imm_s(word: u32) -> i64 {
    let v = (((word >> 25) & 0x7f) << 5) | ((word >> 7) & 0x1f);
    sext(v, 12)
}

pub(crate) fn imm_b(word: u32) -> i64 {
    let v = (((word >> 31) & 1) << 12)
        | (((word >> 7) & 1) << 11)
        | (((word >> 25) & 0x3f) << 5)
        | (((word >> 8) & 0xf) << 1);
    sext(v, 13)
}

pub(crate) fn imm_u(word: u32) -> i64 {
    ((word & 0xffff_f000) as i32) as i64
}

pub(crate) fn imm_j(word: u32) -> i64 {
    let v = (((word >> 31) & 1) << 20)
        | (((word >> 12) & 0xff) << 12)
        | (((word >> 20) & 1) << 11)
        | (((word >> 21) & 0x3ff) << 1);
    sext(v, 21)
}

// ---- encode: word assembly ------------------------------------------------------------

pub(crate) fn enc_r(funct7: u32, rs2: u32, rs1: u32, funct3: u32, rd: u32, opcode: u32) -> u32 {
    (funct7 << 25) | (rs2 << 20) | (rs1 << 15) | (funct3 << 12) | (rd << 7) | opcode
}

pub(crate) fn enc_i(imm: u32, rs1: u32, funct3: u32, rd: u32, opcode: u32) -> u32 {
    ((imm & 0x0fff) << 20) | (rs1 << 15) | (funct3 << 12) | (rd << 7) | opcode
}

pub(crate) fn enc_s(imm: u32, rs2: u32, rs1: u32, funct3: u32, opcode: u32) -> u32 {
    let imm = imm & 0x0fff;
    (((imm >> 5) & 0x7f) << 25)
        | (rs2 << 20)
        | (rs1 << 15)
        | (funct3 << 12)
        | ((imm & 0x1f) << 7)
        | opcode
}

pub(crate) fn enc_b(imm: u32, rs2: u32, rs1: u32, funct3: u32, opcode: u32) -> u32 {
    let imm = imm & 0x1fff;
    (((imm >> 12) & 1) << 31)
        | (((imm >> 5) & 0x3f) << 25)
        | (rs2 << 20)
        | (rs1 << 15)
        | (funct3 << 12)
        | (((imm >> 1) & 0xf) << 8)
        | (((imm >> 11) & 1) << 7)
        | opcode
}

pub(crate) fn enc_u(imm: u32, rd: u32, opcode: u32) -> u32 {
    (imm & 0xffff_f000) | (rd << 7) | opcode
}

pub(crate) fn enc_j(imm: u32, rd: u32, opcode: u32) -> u32 {
    let imm = imm & 0x1f_ffff;
    (((imm >> 20) & 1) << 31)
        | (((imm >> 1) & 0x3ff) << 21)
        | (((imm >> 11) & 1) << 20)
        | (((imm >> 12) & 0xff) << 12)
        | (rd << 7)
        | opcode
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immediate_extraction_layouts() {
        // addi a0, a0, -1 -> imm[11:0] = 0xfff
        assert_eq!(imm_i(0xfff5_0513), -1);
        // sw t1, -4(t0): S-immediate high/low split
        assert_eq!(imm_s(0xfe62_ae23), -4);
        // beq a0, a1, +8
        assert_eq!(imm_b(0x00b5_0463), 8);
        // lui t0, 0x100
        assert_eq!(imm_u(0x0010_02b7), 0x0010_0000);
        // jal ra, -4
        assert_eq!(imm_j(0xffdf_f0ef), -4);
    }

    #[test]
    fn sign_extension() {
        assert_eq!(sext(0xfff, 12), -1);
        assert_eq!(sext(0x800, 12), -2048);
        assert_eq!(sext(0x7ff, 12), 2047);
    }
}
