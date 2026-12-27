// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Scalar cryptography execution (ADR 0047): RISC-V Cryptography Extensions Volume I
//! (v1.0.1) Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh on RV64.
//!
//! Functional semantics only: the instructions are defined to be data-independent, but
//! simIR does not model or claim Zkt timing equivalence.

use isa::{Imm, Op};

const AES_SBOX: [u8; 256] = [
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
    0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
    0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
    0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
    0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
    0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
    0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
    0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
    0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
    0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
    0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
    0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
    0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
    0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
    0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
    0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
];

const AES_ISBOX: [u8; 256] = [
    0x52, 0x09, 0x6a, 0xd5, 0x30, 0x36, 0xa5, 0x38, 0xbf, 0x40, 0xa3, 0x9e, 0x81, 0xf3, 0xd7, 0xfb,
    0x7c, 0xe3, 0x39, 0x82, 0x9b, 0x2f, 0xff, 0x87, 0x34, 0x8e, 0x43, 0x44, 0xc4, 0xde, 0xe9, 0xcb,
    0x54, 0x7b, 0x94, 0x32, 0xa6, 0xc2, 0x23, 0x3d, 0xee, 0x4c, 0x95, 0x0b, 0x42, 0xfa, 0xc3, 0x4e,
    0x08, 0x2e, 0xa1, 0x66, 0x28, 0xd9, 0x24, 0xb2, 0x76, 0x5b, 0xa2, 0x49, 0x6d, 0x8b, 0xd1, 0x25,
    0x72, 0xf8, 0xf6, 0x64, 0x86, 0x68, 0x98, 0x16, 0xd4, 0xa4, 0x5c, 0xcc, 0x5d, 0x65, 0xb6, 0x92,
    0x6c, 0x70, 0x48, 0x50, 0xfd, 0xed, 0xb9, 0xda, 0x5e, 0x15, 0x46, 0x57, 0xa7, 0x8d, 0x9d, 0x84,
    0x90, 0xd8, 0xab, 0x00, 0x8c, 0xbc, 0xd3, 0x0a, 0xf7, 0xe4, 0x58, 0x05, 0xb8, 0xb3, 0x45, 0x06,
    0xd0, 0x2c, 0x1e, 0x8f, 0xca, 0x3f, 0x0f, 0x02, 0xc1, 0xaf, 0xbd, 0x03, 0x01, 0x13, 0x8a, 0x6b,
    0x3a, 0x91, 0x11, 0x41, 0x4f, 0x67, 0xdc, 0xea, 0x97, 0xf2, 0xcf, 0xce, 0xf0, 0xb4, 0xe6, 0x73,
    0x96, 0xac, 0x74, 0x22, 0xe7, 0xad, 0x35, 0x85, 0xe2, 0xf9, 0x37, 0xe8, 0x1c, 0x75, 0xdf, 0x6e,
    0x47, 0xf1, 0x1a, 0x71, 0x1d, 0x29, 0xc5, 0x89, 0x6f, 0xb7, 0x62, 0x0e, 0xaa, 0x18, 0xbe, 0x1b,
    0xfc, 0x56, 0x3e, 0x4b, 0xc6, 0xd2, 0x79, 0x20, 0x9a, 0xdb, 0xc0, 0xfe, 0x78, 0xcd, 0x5a, 0xf4,
    0x1f, 0xdd, 0xa8, 0x33, 0x88, 0x07, 0xc7, 0x31, 0xb1, 0x12, 0x10, 0x59, 0x27, 0x80, 0xec, 0x5f,
    0x60, 0x51, 0x7f, 0xa9, 0x19, 0xb5, 0x4a, 0x0d, 0x2d, 0xe5, 0x7a, 0x9f, 0x93, 0xc9, 0x9c, 0xef,
    0xa0, 0xe0, 0x3b, 0x4d, 0xae, 0x2a, 0xf5, 0xb0, 0xc8, 0xeb, 0xbb, 0x3c, 0x83, 0x53, 0x99, 0x61,
    0x17, 0x2b, 0x04, 0x7e, 0xba, 0x77, 0xd6, 0x26, 0xe1, 0x69, 0x14, 0x63, 0x55, 0x21, 0x0c, 0x7d,
];

const SM4_SBOX: [u8; 256] = [
    0xd6, 0x90, 0xe9, 0xfe, 0xcc, 0xe1, 0x3d, 0xb7, 0x16, 0xb6, 0x14, 0xc2, 0x28, 0xfb, 0x2c, 0x05,
    0x2b, 0x67, 0x9a, 0x76, 0x2a, 0xbe, 0x04, 0xc3, 0xaa, 0x44, 0x13, 0x26, 0x49, 0x86, 0x06, 0x99,
    0x9c, 0x42, 0x50, 0xf4, 0x91, 0xef, 0x98, 0x7a, 0x33, 0x54, 0x0b, 0x43, 0xed, 0xcf, 0xac, 0x62,
    0xe4, 0xb3, 0x1c, 0xa9, 0xc9, 0x08, 0xe8, 0x95, 0x80, 0xdf, 0x94, 0xfa, 0x75, 0x8f, 0x3f, 0xa6,
    0x47, 0x07, 0xa7, 0xfc, 0xf3, 0x73, 0x17, 0xba, 0x83, 0x59, 0x3c, 0x19, 0xe6, 0x85, 0x4f, 0xa8,
    0x68, 0x6b, 0x81, 0xb2, 0x71, 0x64, 0xda, 0x8b, 0xf8, 0xeb, 0x0f, 0x4b, 0x70, 0x56, 0x9d, 0x35,
    0x1e, 0x24, 0x0e, 0x5e, 0x63, 0x58, 0xd1, 0xa2, 0x25, 0x22, 0x7c, 0x3b, 0x01, 0x21, 0x78, 0x87,
    0xd4, 0x00, 0x46, 0x57, 0x9f, 0xd3, 0x27, 0x52, 0x4c, 0x36, 0x02, 0xe7, 0xa0, 0xc4, 0xc8, 0x9e,
    0xea, 0xbf, 0x8a, 0xd2, 0x40, 0xc7, 0x38, 0xb5, 0xa3, 0xf7, 0xf2, 0xce, 0xf9, 0x61, 0x15, 0xa1,
    0xe0, 0xae, 0x5d, 0xa4, 0x9b, 0x34, 0x1a, 0x55, 0xad, 0x93, 0x32, 0x30, 0xf5, 0x8c, 0xb1, 0xe3,
    0x1d, 0xf6, 0xe2, 0x2e, 0x82, 0x66, 0xca, 0x60, 0xc0, 0x29, 0x23, 0xab, 0x0d, 0x53, 0x4e, 0x6f,
    0xd5, 0xdb, 0x37, 0x45, 0xde, 0xfd, 0x8e, 0x2f, 0x03, 0xff, 0x6a, 0x72, 0x6d, 0x6c, 0x5b, 0x51,
    0x8d, 0x1b, 0xaf, 0x92, 0xbb, 0xdd, 0xbc, 0x7f, 0x11, 0xd9, 0x5c, 0x41, 0x1f, 0x10, 0x5a, 0xd8,
    0x0a, 0xc1, 0x31, 0x88, 0xa5, 0xcd, 0x7b, 0xbd, 0x2d, 0x74, 0xd0, 0x12, 0xb8, 0xe5, 0xb4, 0xb0,
    0x89, 0x69, 0x97, 0x4a, 0x0c, 0x96, 0x77, 0x7e, 0x65, 0xb9, 0xf1, 0x09, 0xc5, 0x6e, 0xc6, 0x84,
    0x18, 0xf0, 0x7d, 0xec, 0x3a, 0xdc, 0x4d, 0x20, 0x79, 0xee, 0x5f, 0x3e, 0xd7, 0xcb, 0x39, 0x48,
];

const fn sext32(v: u32) -> u64 {
    (v as i32 as i64) as u64
}

fn getbyte(x: u64, i: u32) -> u8 {
    (x >> (8 * i)) as u8
}

fn bytes_u64(bytes: [u8; 8]) -> u64 {
    u64::from_le_bytes(bytes)
}

fn fwd_sbox_bytes(x: u64) -> u64 {
    bytes_u64(x.to_le_bytes().map(|b| AES_SBOX[usize::from(b)]))
}

fn inv_sbox_bytes(x: u64) -> u64 {
    bytes_u64(x.to_le_bytes().map(|b| AES_ISBOX[usize::from(b)]))
}

fn xt2(x: u8) -> u8 {
    (x << 1) ^ if x & 0x80 != 0 { 0x1b } else { 0 }
}

fn xt3(x: u8) -> u8 {
    x ^ xt2(x)
}

fn gfmul(x: u8, y: u8) -> u8 {
    let mut out = 0u8;
    let mut a = x;
    let mut b = y;
    while b != 0 {
        if b & 1 != 0 {
            out ^= a;
        }
        a = xt2(a);
        b >>= 1;
    }
    out
}

fn mixcolumn_fwd(x: u32) -> u32 {
    let [s0, s1, s2, s3] = x.to_le_bytes();
    let b0 = xt2(s0) ^ xt3(s1) ^ s2 ^ s3;
    let b1 = s0 ^ xt2(s1) ^ xt3(s2) ^ s3;
    let b2 = s0 ^ s1 ^ xt2(s2) ^ xt3(s3);
    let b3 = xt3(s0) ^ s1 ^ s2 ^ xt2(s3);
    u32::from_le_bytes([b0, b1, b2, b3])
}

fn mixcolumn_inv(x: u32) -> u32 {
    let [s0, s1, s2, s3] = x.to_le_bytes();
    let b0 = gfmul(s0, 0x0e) ^ gfmul(s1, 0x0b) ^ gfmul(s2, 0x0d) ^ gfmul(s3, 0x09);
    let b1 = gfmul(s0, 0x09) ^ gfmul(s1, 0x0e) ^ gfmul(s2, 0x0b) ^ gfmul(s3, 0x0d);
    let b2 = gfmul(s0, 0x0d) ^ gfmul(s1, 0x09) ^ gfmul(s2, 0x0e) ^ gfmul(s3, 0x0b);
    let b3 = gfmul(s0, 0x0b) ^ gfmul(s1, 0x0d) ^ gfmul(s2, 0x09) ^ gfmul(s3, 0x0e);
    u32::from_le_bytes([b0, b1, b2, b3])
}

fn aes_rv64_shiftrows_fwd(rs2: u64, rs1: u64) -> u64 {
    bytes_u64([
        getbyte(rs1, 0),
        getbyte(rs1, 5),
        getbyte(rs2, 2),
        getbyte(rs2, 7),
        getbyte(rs1, 4),
        getbyte(rs2, 1),
        getbyte(rs2, 6),
        getbyte(rs1, 3),
    ])
}

fn aes_rv64_shiftrows_inv(rs2: u64, rs1: u64) -> u64 {
    bytes_u64([
        getbyte(rs1, 0),
        getbyte(rs2, 5),
        getbyte(rs2, 2),
        getbyte(rs1, 7),
        getbyte(rs1, 4),
        getbyte(rs1, 1),
        getbyte(rs2, 6),
        getbyte(rs2, 3),
    ])
}

fn aes_subword_fwd(x: u32) -> u32 {
    u32::from_le_bytes(x.to_le_bytes().map(|b| AES_SBOX[usize::from(b)]))
}

fn aes_decode_rcon(rnum: u8) -> u32 {
    const RCON: [u32; 10] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36];
    if rnum == 0xa {
        0
    } else {
        RCON[usize::from(rnum)]
    }
}

fn aes64ks1i(rs1: u64, rnum: u8) -> u64 {
    let tmp1 = (rs1 >> 32) as u32;
    let rc = aes_decode_rcon(rnum);
    let tmp2 = if rnum == 0xa {
        tmp1
    } else {
        tmp1.rotate_right(8)
    };
    let t = aes_subword_fwd(tmp2) ^ rc;
    (u64::from(t) << 32) | u64::from(t)
}

fn aes64ks2(rs1: u64, rs2: u64) -> u64 {
    let rs1_hi = (rs1 >> 32) as u32;
    let rs2_lo = rs2 as u32;
    let rs2_hi = (rs2 >> 32) as u32;
    let w0 = rs1_hi ^ rs2_lo;
    let w1 = rs1_hi ^ rs2_lo ^ rs2_hi;
    (u64::from(w1) << 32) | u64::from(w0)
}

fn sm4_ed(rs1: u64, rs2: u64, bs: u8) -> u64 {
    let shamt = u32::from(bs) * 8;
    let sb_in = ((rs2 as u32) >> shamt) & 0xff;
    let x = u32::from(SM4_SBOX[sb_in as usize]);
    let y = x ^ (x << 8) ^ (x << 2) ^ (x << 18) ^ ((x & 0x3f) << 26) ^ ((x & 0xc0) << 10);
    sext32(y.rotate_left(shamt) ^ (rs1 as u32))
}

fn sm4_ks(rs1: u64, rs2: u64, bs: u8) -> u64 {
    let shamt = u32::from(bs) * 8;
    let sb_in = ((rs2 as u32) >> shamt) & 0xff;
    let x = u32::from(SM4_SBOX[sb_in as usize]);
    let y = x ^ ((x & 0x07) << 29) ^ ((x & 0xfe) << 7) ^ ((x & 0x01) << 23) ^ ((x & 0xf8) << 13);
    sext32(y.rotate_left(shamt) ^ (rs1 as u32))
}

pub(crate) fn exec_crypto(op: Op, a: u64, b: u64, imm: Option<Imm>) -> u64 {
    let zimm = imm.and_then(Imm::zimm).unwrap_or(0);
    match op {
        // Zbkb
        Op::Pack => (a & 0xffff_ffff) | ((b & 0xffff_ffff) << 32),
        Op::Packh => (a & 0xff) | ((b & 0xff) << 8),
        Op::Packw => sext32(((a & 0xffff) | ((b & 0xffff) << 16)) as u32),
        Op::Brev8 => bytes_u64(a.to_le_bytes().map(|byte| byte.reverse_bits())),
        // Zbkc
        Op::Clmul => {
            let mut out = 0u64;
            for i in 0..64 {
                if (b >> i) & 1 != 0 {
                    out ^= a.wrapping_shl(i);
                }
            }
            out
        }
        Op::Clmulh => {
            let mut out = 0u64;
            for i in 1..64 {
                if (b >> i) & 1 != 0 {
                    out ^= a >> (64 - i);
                }
            }
            out
        }
        // Zbkx
        Op::Xperm4 => {
            let mut out = 0u64;
            for i in 0..16u32 {
                let idx = (b >> (4 * i)) & 0xf;
                out |= ((a >> (4 * idx)) & 0xf) << (4 * i);
            }
            out
        }
        Op::Xperm8 => {
            let mut out = 0u64;
            for i in 0..8u32 {
                let idx = (b >> (8 * i)) & 0xff;
                if idx < 8 {
                    out |= ((a >> (8 * idx)) & 0xff) << (8 * i);
                }
            }
            out
        }
        // Zkne/Zknd (RV64 AES)
        Op::Aes64Es => fwd_sbox_bytes(aes_rv64_shiftrows_fwd(b, a)),
        Op::Aes64Esm => {
            let sb = fwd_sbox_bytes(aes_rv64_shiftrows_fwd(b, a));
            (u64::from(mixcolumn_fwd((sb >> 32) as u32)) << 32)
                | u64::from(mixcolumn_fwd(sb as u32))
        }
        Op::Aes64Ds => inv_sbox_bytes(aes_rv64_shiftrows_inv(b, a)),
        Op::Aes64Dsm => {
            let sb = inv_sbox_bytes(aes_rv64_shiftrows_inv(b, a));
            (u64::from(mixcolumn_inv((sb >> 32) as u32)) << 32)
                | u64::from(mixcolumn_inv(sb as u32))
        }
        Op::Aes64Im => {
            (u64::from(mixcolumn_inv((a >> 32) as u32)) << 32) | u64::from(mixcolumn_inv(a as u32))
        }
        Op::Aes64Ks1i => aes64ks1i(a, zimm),
        Op::Aes64Ks2 => aes64ks2(a, b),
        // Zknh (SHA-2)
        Op::Sha256Sig0 => {
            let x = a as u32;
            sext32(x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3))
        }
        Op::Sha256Sig1 => {
            let x = a as u32;
            sext32(x.rotate_right(17) ^ x.rotate_right(19) ^ (x >> 10))
        }
        Op::Sha256Sum0 => {
            let x = a as u32;
            sext32(x.rotate_right(2) ^ x.rotate_right(13) ^ x.rotate_right(22))
        }
        Op::Sha256Sum1 => {
            let x = a as u32;
            sext32(x.rotate_right(6) ^ x.rotate_right(11) ^ x.rotate_right(25))
        }
        Op::Sha512Sig0 => a.rotate_right(1) ^ a.rotate_right(8) ^ (a >> 7),
        Op::Sha512Sig1 => a.rotate_right(19) ^ a.rotate_right(61) ^ (a >> 6),
        Op::Sha512Sum0 => a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39),
        Op::Sha512Sum1 => a.rotate_right(14) ^ a.rotate_right(18) ^ a.rotate_right(41),
        // Zksh (SM3)
        Op::Sm3P0 => {
            let x = a as u32;
            sext32(x ^ x.rotate_left(9) ^ x.rotate_left(17))
        }
        Op::Sm3P1 => {
            let x = a as u32;
            sext32(x ^ x.rotate_left(15) ^ x.rotate_left(23))
        }
        // Zksed (SM4)
        Op::Sm4Ed => sm4_ed(a, b, zimm),
        Op::Sm4Ks => sm4_ks(a, b, zimm),
        _ => unreachable!("exec_crypto called for non-crypto op"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(op: Op, a: u64, b: u64) -> u64 {
        exec_crypto(op, a, b, None)
    }

    #[test]
    fn bitmanip_crypto_ops() {
        assert_eq!(
            ev(Op::Pack, 0x1122_3344, 0x5566_7788),
            0x5566_7788_1122_3344
        );
        assert_eq!(ev(Op::Packh, 0xaa, 0xbb), 0xbbaa);
        assert_eq!(ev(Op::Packw, 0x8000, 0), 0x8000);
        assert_eq!(ev(Op::Packw, 0x8000, 0x8000), 0xffff_ffff_8000_8000);
        assert_eq!(ev(Op::Packw, 0x1234, 0x5678), 0x5678_1234);
        assert_eq!(
            ev(Op::Brev8, 0x0123_4567_89ab_cdef, 0),
            0x80c4_a2e6_91d5_b3f7
        );
        assert_eq!(ev(Op::Clmul, 0b1011, 0b1101), 0b111_1111);
        assert_eq!(ev(Op::Clmulh, 1 << 63, 2), 1);
        assert_eq!(ev(Op::Xperm4, 0x7654_3210, 0x7654_3210), 0x7654_3210);
        assert_eq!(
            ev(Op::Xperm8, 0x1122_3344_5566_7788, 0x0001_0203_0405_0607),
            0x8877_6655_4433_2211
        );
        // Out-of-range xperm8 index clears that byte.
        assert_eq!(
            ev(Op::Xperm8, 0xffff_ffff_ffff_ffff, 0x0808_0808_0808_0808),
            0
        );
    }

    #[test]
    fn sha_and_sm3_transforms() {
        let x = 0x1234_5678u64;
        let w = x as u32;
        assert_eq!(
            ev(Op::Sha256Sig0, x, 0),
            sext32(w.rotate_right(7) ^ w.rotate_right(18) ^ (w >> 3))
        );
        assert_eq!(
            ev(Op::Sha256Sum1, x, 0),
            sext32(w.rotate_right(6) ^ w.rotate_right(11) ^ w.rotate_right(25))
        );
        let y = 0x0123_4567_89ab_cdefu64;
        assert_eq!(
            ev(Op::Sha512Sig1, y, 0),
            y.rotate_right(19) ^ y.rotate_right(61) ^ (y >> 6)
        );
        assert_eq!(
            ev(Op::Sha512Sum0, y, 0),
            y.rotate_right(28) ^ y.rotate_right(34) ^ y.rotate_right(39)
        );
        assert_eq!(
            ev(Op::Sm3P0, x, 0),
            sext32(w ^ w.rotate_left(9) ^ w.rotate_left(17))
        );
    }

    fn rotl64(v: u64, n: u32) -> u64 {
        v.rotate_left(n)
    }

    #[test]
    fn sha256_single_block_abc() {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
            0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
            0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
            0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
            0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
            0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
            0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
            0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
            0xc67178f2,
        ];
        let mut block = [0u8; 64];
        block[..3].copy_from_slice(b"abc");
        block[3] = 0x80;
        block[63] = 24;
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(block[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = ev(Op::Sha256Sig0, u64::from(w[i - 15]), 0) as u32;
            let s1 = ev(Op::Sha256Sig1, u64::from(w[i - 2]), 0) as u32;
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut h: [u32; 8] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
            0x5be0cd19,
        ];
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = ev(Op::Sha256Sum1, u64::from(e), 0) as u32;
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = ev(Op::Sha256Sum0, u64::from(a), 0) as u32;
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(v);
        }
        let digest: Vec<u8> = h.iter().flat_map(|v| v.to_be_bytes()).collect();
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn sha512_rotation_helpers_cover_table() {
        // The four SHA-512 transforms are pure rotations/XORs; exercise the op wiring with
        // the SHA-512 specification exponents.
        let x = 0xfedc_ba98_7654_3210u64;
        assert_eq!(
            ev(Op::Sha512Sig0, x, 0),
            rotl64(x, 64 - 1) ^ rotl64(x, 64 - 8) ^ (x >> 7)
        );
        assert_eq!(
            ev(Op::Sha512Sum1, x, 0),
            rotl64(x, 64 - 14) ^ rotl64(x, 64 - 18) ^ rotl64(x, 64 - 41)
        );
    }

    #[test]
    fn sm4_known_vector() {
        const FK: [u32; 4] = [0xa3b1bac6, 0x56aa3350, 0x677d9197, 0xb27022dc];
        const CK: [u32; 32] = [
            0x00070e15, 0x1c232a31, 0x383f464d, 0x545b6269, 0x70777e85, 0x8c939aa1, 0xa8afb6bd,
            0xc4cbd2d9, 0xe0e7eef5, 0xfc030a11, 0x181f262d, 0x343b4249, 0x50575e65, 0x6c737a81,
            0x888f969d, 0xa4abb2b9, 0xc0c7ced5, 0xdce3eaf1, 0xf8ff060d, 0x141b2229, 0x30373e45,
            0x4c535a61, 0x686f767d, 0x848b9299, 0xa0a7aeb5, 0xbcc3cad1, 0xd8dfe6ed, 0xf4fb0209,
            0x10171e25, 0x2c333a41, 0x484f565d, 0x646b7279,
        ];
        // The instructions work on the byte-swapped word representation R = bswap(W) used
        // by the AES/SM4 state words; the SM4 ciphertext is (X35, X34, X33, X32).
        let key: [u32; 4] = [0x01234567, 0x89abcdef, 0xfedcba98, 0x76543210];
        let key_r: [u32; 4] = key.map(u32::swap_bytes);
        let fk_r: [u32; 4] = FK.map(u32::swap_bytes);
        let ck_r: [u32; 32] = CK.map(u32::swap_bytes);
        let mut k = [0u32; 4];
        for i in 0..4 {
            k[i] = key_r[i] ^ fk_r[i];
        }
        let mut rk = [0u32; 32];
        for r in 0..32 {
            let b = k[1] ^ k[2] ^ k[3] ^ ck_r[r];
            let mut acc = 0u64;
            for bs in 0..4u8 {
                acc = exec_crypto(Op::Sm4Ks, acc, u64::from(b), Some(Imm::Zimm(bs)));
            }
            rk[r] = k[0] ^ (acc as u32);
            k = [k[1], k[2], k[3], rk[r]];
        }
        let mut x = key_r;
        for &round_key in &rk {
            let b = x[1] ^ x[2] ^ x[3] ^ round_key;
            let mut acc = 0u64;
            for bs in 0..4u8 {
                acc = exec_crypto(Op::Sm4Ed, acc, u64::from(b), Some(Imm::Zimm(bs)));
            }
            let next = x[0] ^ (acc as u32);
            x = [x[1], x[2], x[3], next];
        }
        let ct_r = [x[3], x[2], x[1], x[0]];
        let ct: [u32; 4] = ct_r.map(u32::swap_bytes);
        assert_eq!(ct, [0x681edf34, 0xd206965e, 0x86b3e94f, 0x536e4246]);
    }

    fn aes128_key_schedule(key: &[u8; 16]) -> [(u64, u64); 11] {
        let mut lo = u64::from_le_bytes(key[0..8].try_into().unwrap());
        let mut hi = u64::from_le_bytes(key[8..16].try_into().unwrap());
        let mut rk = [(0u64, 0u64); 11];
        rk[0] = (lo, hi);
        for (r, slot) in rk.iter_mut().enumerate().skip(1) {
            let t = aes64ks1i(hi, (r - 1) as u8);
            let new_lo = aes64ks2(t, lo);
            let new_hi = aes64ks2(new_lo, hi);
            lo = new_lo;
            hi = new_hi;
            *slot = (lo, hi);
        }
        rk
    }

    fn aes128_encrypt(key: &[u8; 16], pt: &[u8; 16]) -> [u8; 16] {
        let rk = aes128_key_schedule(key);
        let mut lo = u64::from_le_bytes(pt[0..8].try_into().unwrap()) ^ rk[0].0;
        let mut hi = u64::from_le_bytes(pt[8..16].try_into().unwrap()) ^ rk[0].1;
        for &(rk_lo, rk_hi) in &rk[1..10] {
            let nlo = ev(Op::Aes64Esm, lo, hi) ^ rk_lo;
            let nhi = ev(Op::Aes64Esm, hi, lo) ^ rk_hi;
            lo = nlo;
            hi = nhi;
        }
        let clo = ev(Op::Aes64Es, lo, hi) ^ rk[10].0;
        let chi = ev(Op::Aes64Es, hi, lo) ^ rk[10].1;
        let mut out = [0u8; 16];
        out[0..8].copy_from_slice(&clo.to_le_bytes());
        out[8..16].copy_from_slice(&chi.to_le_bytes());
        out
    }

    fn aes128_decrypt(key: &[u8; 16], ct: &[u8; 16]) -> [u8; 16] {
        let rk = aes128_key_schedule(key);
        let mut lo = u64::from_le_bytes(ct[0..8].try_into().unwrap()) ^ rk[10].0;
        let mut hi = u64::from_le_bytes(ct[8..16].try_into().unwrap()) ^ rk[10].1;
        for &(rk_lo, rk_hi) in rk[1..10].iter().rev() {
            let dk_lo = ev(Op::Aes64Im, rk_lo, 0);
            let dk_hi = ev(Op::Aes64Im, rk_hi, 0);
            let nlo = ev(Op::Aes64Dsm, lo, hi) ^ dk_lo;
            let nhi = ev(Op::Aes64Dsm, hi, lo) ^ dk_hi;
            lo = nlo;
            hi = nhi;
        }
        let plo = ev(Op::Aes64Ds, lo, hi) ^ rk[0].0;
        let phi = ev(Op::Aes64Ds, hi, lo) ^ rk[0].1;
        let mut out = [0u8; 16];
        out[0..8].copy_from_slice(&plo.to_le_bytes());
        out[8..16].copy_from_slice(&phi.to_le_bytes());
        out
    }

    #[test]
    fn aes64ks1i_rnum_10_has_no_rotate_or_rcon() {
        // rnum=0xa skips the RotWord rotation and uses a zero round constant.
        let out = exec_crypto(Op::Aes64Ks1i, 0x0102_0304_0506_0708, 0, Some(Imm::Zimm(10)));
        assert_eq!(out, 0x7c77_7bf2_7c77_7bf2);
    }

    #[test]
    fn aes128_fips197_encrypt_decrypt() {
        let key: [u8; 16] = [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d,
            0x0e, 0x0f,
        ];
        let pt: [u8; 16] = [
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
            0xee, 0xff,
        ];
        let expected: [u8; 16] = [
            0x69, 0xc4, 0xe0, 0xd8, 0x6a, 0x7b, 0x04, 0x30, 0xd8, 0xcd, 0xb7, 0x80, 0x70, 0xb4,
            0xc5, 0x5a,
        ];
        let ct = aes128_encrypt(&key, &pt);
        assert_eq!(ct, expected);
        assert_eq!(aes128_decrypt(&key, &ct), pt);
    }
}
