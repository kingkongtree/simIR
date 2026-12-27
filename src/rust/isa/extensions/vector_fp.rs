// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Pure scalar reference model for the full-V floating-point instructions
//! (ADR 0035). Every helper operates on one element (or one reduction step)
//! with no host floating point, no environment dependence and explicit
//! rounding-mode / exception-flag outputs. The hart executes vector FP by
//! looping these helpers over active lanes in ascending index order.

use super::fp::{self, DZ, Fp, NV, NX, OF, RM_RDN, RM_RMM, RM_RNE, RM_RTZ, RM_RUP};
use crate::types::VectorOp;

/// SEW=16 log2 encoding used by the vector execution layer (`vtype.vsew`).
pub const SEW16: u8 = 1;
/// SEW=32 log2 encoding used by the vector execution layer (`vtype.vsew`).
pub const SEW32: u8 = 2;
/// SEW=64 log2 encoding used by the vector execution layer (`vtype.vsew`).
pub const SEW64: u8 = 3;

const F32_SIGN: u64 = 1 << 31;
const F32_MASK: u64 = 0xffff_ffff;
const F64_SIGN: u64 = 1 << 63;

#[inline]
const fn mask(sew_log2: u8) -> u64 {
    if sew_log2 == SEW32 {
        F32_MASK
    } else {
        u64::MAX
    }
}

#[inline]
const fn sign_bit(sew_log2: u8) -> u64 {
    if sew_log2 == SEW32 {
        F32_SIGN
    } else {
        F64_SIGN
    }
}

#[inline]
fn out32(r: Fp<u32>) -> Fp<u64> {
    Fp::new(u64::from(r.value), r.flags)
}

#[inline]
fn out64(r: Fp<u64>) -> Fp<u64> {
    r
}

/// Single-width binary FP operation. `a` is `vs2`, `b` is `vs1` or the scalar
/// FP source; `vfrsub`/`vfrdiv` compute `b - a` / `b / a` per RVV operand order.
pub fn binary(op: VectorOp, sew_log2: u8, a: u64, b: u64, rm: u8) -> Option<Fp<u64>> {
    if sew_log2 != SEW32 && sew_log2 != SEW64 {
        return None;
    }
    let m = mask(sew_log2);
    let (a, b) = (a & m, b & m);
    match op {
        VectorOp::Vfsgnj | VectorOp::Vfsgnjn | VectorOp::Vfsgnjx => {
            let s = sign_bit(sew_log2);
            let sign = match op {
                VectorOp::Vfsgnj => b & s,
                VectorOp::Vfsgnjn => (!b) & s,
                _ => (a ^ b) & s,
            };
            return Some(Fp::new((a & !s) | sign, 0));
        }
        _ => {}
    }
    let r = if sew_log2 == SEW32 {
        let (a, b) = (a as u32, b as u32);
        match op {
            VectorOp::Vfadd => out32(fp::add_f32(a, b, rm)),
            VectorOp::Vfsub => out32(fp::sub_f32(a, b, rm)),
            VectorOp::Vfrsub => out32(fp::sub_f32(b, a, rm)),
            VectorOp::Vfmul => out32(fp::mul_f32(a, b, rm)),
            VectorOp::Vfdiv => out32(fp::div_f32(a, b, rm)),
            VectorOp::Vfrdiv => out32(fp::div_f32(b, a, rm)),
            VectorOp::Vfmin => out32(fp::min_f32(a, b)),
            VectorOp::Vfmax => out32(fp::max_f32(a, b)),
            _ => return None,
        }
    } else {
        match op {
            VectorOp::Vfadd => out64(fp::add_f64(a, b, rm)),
            VectorOp::Vfsub => out64(fp::sub_f64(a, b, rm)),
            VectorOp::Vfrsub => out64(fp::sub_f64(b, a, rm)),
            VectorOp::Vfmul => out64(fp::mul_f64(a, b, rm)),
            VectorOp::Vfdiv => out64(fp::div_f64(a, b, rm)),
            VectorOp::Vfrdiv => out64(fp::div_f64(b, a, rm)),
            VectorOp::Vfmin => out64(fp::min_f64(a, b)),
            VectorOp::Vfmax => out64(fp::max_f64(a, b)),
            _ => return None,
        }
    };
    Some(Fp::new(r.value & m, r.flags))
}

/// Single-width FP compare; returns 0/1 mask bits and the operation's flags.
pub fn compare(op: VectorOp, sew_log2: u8, a: u64, b: u64) -> Option<Fp<bool>> {
    let r = if sew_log2 == SEW32 {
        let (a, b) = (a as u32, b as u32);
        match op {
            VectorOp::Vmfeq => fp::eq_f32(a, b),
            VectorOp::Vmfne => {
                let r = fp::eq_f32(a, b);
                Fp::new(!r.value, r.flags)
            }
            VectorOp::Vmflt => fp::lt_f32(a, b),
            VectorOp::Vmfle => fp::le_f32(a, b),
            VectorOp::Vmfgt => fp::lt_f32(b, a),
            VectorOp::Vmfge => fp::le_f32(b, a),
            _ => return None,
        }
    } else if sew_log2 == SEW64 {
        match op {
            VectorOp::Vmfeq => fp::eq_f64(a, b),
            VectorOp::Vmfne => {
                let r = fp::eq_f64(a, b);
                Fp::new(!r.value, r.flags)
            }
            VectorOp::Vmflt => fp::lt_f64(a, b),
            VectorOp::Vmfle => fp::le_f64(a, b),
            VectorOp::Vmfgt => fp::lt_f64(b, a),
            VectorOp::Vmfge => fp::le_f64(b, a),
            _ => return None,
        }
    } else {
        return None;
    };
    Some(r)
}

/// Single-width unary FP operation (`vfsqrt`, `vfrec7`, `vfrsqrt7`, `vfclass`).
pub fn unary(op: VectorOp, sew_log2: u8, a: u64, rm: u8) -> Option<Fp<u64>> {
    if sew_log2 != SEW32 && sew_log2 != SEW64 {
        return None;
    }
    let a = a & mask(sew_log2);
    match op {
        VectorOp::Vfsqrt => Some(if sew_log2 == SEW32 {
            out32(fp::sqrt_f32(a as u32, rm))
        } else {
            fp::sqrt_f64(a, rm)
        }),
        VectorOp::Vfrec7 => Some(if sew_log2 == SEW32 {
            frec7_f32(a as u32, rm)
        } else {
            frec7_f64(a, rm)
        }),
        VectorOp::Vfrsqrt7 => Some(if sew_log2 == SEW32 {
            frsqrt7_f32(a as u32)
        } else {
            frsqrt7_f64(a)
        }),
        VectorOp::Vfclass => Some(Fp::new(
            if sew_log2 == SEW32 {
                u64::from(fp::classify_f32(a as u32))
            } else {
                u64::from(fp::classify_f64(a))
            },
            0,
        )),
        _ => None,
    }
}

#[inline]
fn negate(x: u64, sew_log2: u8) -> u64 {
    (x ^ sign_bit(sew_log2)) & mask(sew_log2)
}

/// Single-width fused multiply-add family. Operands follow RVV naming:
/// `a = vs2`, `b = vs1/fs1`, `d = vd` (the accumulator).
pub fn fma(op: VectorOp, sew_log2: u8, a: u64, b: u64, d: u64, rm: u8) -> Option<Fp<u64>> {
    if sew_log2 != SEW32 && sew_log2 != SEW64 {
        return None;
    }
    let m = mask(sew_log2);
    let (a, b, d) = (a & m, b & m, d & m);
    let (pa, pb, pc) = match op {
        VectorOp::Vfmacc => (a, b, d),
        VectorOp::Vfnmacc => (negate(a, sew_log2), b, negate(d, sew_log2)),
        VectorOp::Vfmsac => (a, b, negate(d, sew_log2)),
        VectorOp::Vfnmsac => (negate(a, sew_log2), b, d),
        VectorOp::Vfmadd => (d, b, a),
        VectorOp::Vfnmadd => (negate(d, sew_log2), b, negate(a, sew_log2)),
        VectorOp::Vfmsub => (d, b, negate(a, sew_log2)),
        VectorOp::Vfnmsub => (negate(d, sew_log2), b, a),
        _ => return None,
    };
    let r = if sew_log2 == SEW32 {
        out32(fp::fma_f32(pa as u32, pb as u32, pc as u32, rm))
    } else {
        fp::fma_f64(pa, pb, pc, rm)
    };
    Some(Fp::new(r.value & m, r.flags))
}

fn widen(a: u32) -> Fp<u64> {
    fp::f32_to_f64(a)
}

fn combine(a: Fp<u64>, b: Fp<u64>) -> (u64, u64, u8) {
    (a.value, b.value, a.flags | b.flags)
}

/// Widening binary arithmetic (SEW=32). For the `.w*` forms `a` is already a
/// 64-bit wide element (`vs2`) and `b` is the narrow 32-bit source.
pub fn widen_binary(op: VectorOp, a: u64, b: u64, rm: u8) -> Option<Fp<u64>> {
    let r = match op {
        VectorOp::Vfwadd | VectorOp::Vfwsub | VectorOp::Vfwmul => {
            let (fa, fb) = (widen(a as u32), widen(b as u32));
            let (av, bv, fl) = combine(fa, fb);
            let res = match op {
                VectorOp::Vfwadd => fp::add_f64(av, bv, rm),
                VectorOp::Vfwsub => fp::sub_f64(av, bv, rm),
                _ => fp::mul_f64(av, bv, rm),
            };
            Fp::new(res.value, res.flags | fl)
        }
        VectorOp::VfwaddW | VectorOp::VfwsubW => {
            let fb = widen(b as u32);
            let res = if op == VectorOp::VfwaddW {
                fp::add_f64(a, fb.value, rm)
            } else {
                fp::sub_f64(a, fb.value, rm)
            };
            Fp::new(res.value, res.flags | fb.flags)
        }
        _ => return None,
    };
    Some(r)
}

/// Widening FMA family (SEW=32): narrow `a = vs2`, `b = vs1/fs1`, wide `d = vd`.
pub fn widen_fma(op: VectorOp, a: u64, b: u64, d: u64, rm: u8) -> Option<Fp<u64>> {
    let (fa, fb) = (widen(a as u32), widen(b as u32));
    let (av, bv, fl) = combine(fa, fb);
    let (pa, pc) = match op {
        VectorOp::Vfwmacc => (av, d),
        VectorOp::Vfwnmacc => (av ^ F64_SIGN, d ^ F64_SIGN),
        VectorOp::Vfwmsac => (av, d ^ F64_SIGN),
        VectorOp::Vfwnmsac => (av ^ F64_SIGN, d),
        _ => return None,
    };
    let res = fp::fma_f64(pa, bv, pc, rm);
    Some(Fp::new(res.value, res.flags | fl))
}

/// FP reductions (`vfred*`): sequential ascending active-lane order.
pub fn reduce(op: VectorOp, sew_log2: u8, acc: u64, elem: u64, rm: u8) -> Option<Fp<u64>> {
    match op {
        VectorOp::Vfredusum | VectorOp::Vfredosum => {
            binary(VectorOp::Vfadd, sew_log2, acc, elem, rm)
        }
        VectorOp::Vfredmin => binary(VectorOp::Vfmin, sew_log2, acc, elem, rm),
        VectorOp::Vfredmax => binary(VectorOp::Vfmax, sew_log2, acc, elem, rm),
        _ => None,
    }
}

/// Widening FP reductions (`vfwred*`): wide f64 accumulator plus f32 elements.
pub fn widen_reduce(op: VectorOp, acc: u64, elem: u64, rm: u8) -> Option<Fp<u64>> {
    if op != VectorOp::Vfwredusum && op != VectorOp::Vfwredosum {
        return None;
    }
    let fe = widen(elem as u32);
    let res = fp::add_f64(acc, fe.value, rm);
    Some(Fp::new(res.value, res.flags | fe.flags))
}

/// Low-bit mask for a log2 element width in 0..=4 (8/16/32/64 bits).
#[inline]
const fn width_mask(log2: u8) -> u64 {
    match log2 {
        0 => 0xff,
        1 => 0xffff,
        2 => 0xffff_ffff,
        _ => u64::MAX,
    }
}

/// Integer <-> floating-point conversions. `sew_log2` is the instruction SEW
/// (source width for widening, destination width for narrowing); results are
/// returned in the low bits of the destination element width.
pub fn convert(op: VectorOp, sew_log2: u8, a: u64, rm: u8) -> Option<Fp<u64>> {
    let (r, out_log2) = match op {
        // Single-width conversions: SEW=32 or SEW=64.
        VectorOp::VfcvtXuF
        | VectorOp::VfcvtXF
        | VectorOp::VfcvtFXu
        | VectorOp::VfcvtFX
        | VectorOp::VfcvtRtzXuF
        | VectorOp::VfcvtRtzXF => {
            let rtz = matches!(op, VectorOp::VfcvtRtzXuF | VectorOp::VfcvtRtzXF);
            let r = if rtz { RM_RTZ } else { rm };
            let res = if sew_log2 == SEW32 {
                let a = a as u32;
                match op {
                    VectorOp::VfcvtXuF | VectorOp::VfcvtRtzXuF => out32(fp::f32_to_u32(a, r)),
                    VectorOp::VfcvtXF | VectorOp::VfcvtRtzXF => {
                        let v = fp::f32_to_i32(a, r);
                        Fp::new(u64::from(v.value as u32), v.flags)
                    }
                    VectorOp::VfcvtFXu => out32(fp::u32_to_f32(a, r)),
                    VectorOp::VfcvtFX => out32(fp::i32_to_f32(a as i32, r)),
                    _ => unreachable!(),
                }
            } else if sew_log2 == SEW64 {
                match op {
                    VectorOp::VfcvtXuF | VectorOp::VfcvtRtzXuF => fp::f64_to_u64(a, r),
                    VectorOp::VfcvtXF | VectorOp::VfcvtRtzXF => {
                        let v = fp::f64_to_i64(a, r);
                        Fp::new(v.value as u64, v.flags)
                    }
                    VectorOp::VfcvtFXu => fp::u64_to_f64(a, r),
                    VectorOp::VfcvtFX => fp::i64_to_f64(a as i64, r),
                    _ => unreachable!(),
                }
            } else {
                return None;
            };
            (res, sew_log2)
        }
        // Widening conversions: SEW=16 (integer source only) or SEW=32.
        VectorOp::VfwcvtXuF
        | VectorOp::VfwcvtXF
        | VectorOp::VfwcvtFXu
        | VectorOp::VfwcvtFX
        | VectorOp::VfwcvtFF
        | VectorOp::VfwcvtRtzXuF
        | VectorOp::VfwcvtRtzXF => {
            let rtz = matches!(op, VectorOp::VfwcvtRtzXuF | VectorOp::VfwcvtRtzXF);
            let r = if rtz { RM_RTZ } else { rm };
            let res = match op {
                VectorOp::VfwcvtFXu => match sew_log2 {
                    SEW16 => out32(fp::u32_to_f32(u32::from(a as u16), r)),
                    SEW32 => fp::u32_to_f64(a as u32, r),
                    _ => return None,
                },
                VectorOp::VfwcvtFX => match sew_log2 {
                    SEW16 => out32(fp::i32_to_f32(i32::from(a as u16 as i16), r)),
                    SEW32 => fp::i32_to_f64(a as u32 as i32, r),
                    _ => return None,
                },
                _ if sew_log2 != SEW32 => return None,
                VectorOp::VfwcvtXuF | VectorOp::VfwcvtRtzXuF => fp::f32_to_u64(a as u32, r),
                VectorOp::VfwcvtXF | VectorOp::VfwcvtRtzXF => {
                    let v = fp::f32_to_i64(a as u32, r);
                    Fp::new(v.value as u64, v.flags)
                }
                VectorOp::VfwcvtFF => widen(a as u32),
                _ => unreachable!(),
            };
            (res, sew_log2 + 1)
        }
        // Narrowing conversions: integer targets allow SEW=16 or 32; FP targets SEW=32.
        VectorOp::VfncvtXuF
        | VectorOp::VfncvtXF
        | VectorOp::VfncvtFXu
        | VectorOp::VfncvtFX
        | VectorOp::VfncvtFF
        | VectorOp::VfncvtRodFF
        | VectorOp::VfncvtRtzXuF
        | VectorOp::VfncvtRtzXF => {
            let rtz = matches!(op, VectorOp::VfncvtRtzXuF | VectorOp::VfncvtRtzXF);
            let r = if rtz { RM_RTZ } else { rm };
            let res = match op {
                VectorOp::VfncvtXuF | VectorOp::VfncvtRtzXuF => match sew_log2 {
                    SEW16 => f32_to_u16(a as u32, r),
                    SEW32 => out32(fp::f64_to_u32(a, r)),
                    _ => return None,
                },
                VectorOp::VfncvtXF | VectorOp::VfncvtRtzXF => match sew_log2 {
                    SEW16 => f32_to_i16(a as u32, r),
                    SEW32 => {
                        let v = fp::f64_to_i32(a, r);
                        Fp::new(u64::from(v.value as u32), v.flags)
                    }
                    _ => return None,
                },
                VectorOp::VfncvtFXu if sew_log2 == SEW32 => out32(fp::u64_to_f32(a, r)),
                VectorOp::VfncvtFX if sew_log2 == SEW32 => out32(fp::i64_to_f32(a as i64, r)),
                VectorOp::VfncvtFF if sew_log2 == SEW32 => out32(fp::f64_to_f32(a, r)),
                VectorOp::VfncvtRodFF if sew_log2 == SEW32 => out32(fp::f64_to_f32_rod(a)),
                _ => return None,
            };
            (res, sew_log2)
        }
        _ => return None,
    };
    Some(Fp::new(r.value & width_mask(out_log2), r.flags))
}

fn f32_to_u16(a: u32, rm: u8) -> Fp<u64> {
    let r = fp::f32_to_u32(a, rm);
    if r.value > 0xffff {
        Fp::new(0xffff, NV)
    } else {
        Fp::new(u64::from(r.value), r.flags)
    }
}

fn f32_to_i16(a: u32, rm: u8) -> Fp<u64> {
    let r = fp::f32_to_i32(a, rm);
    if r.value > i32::from(i16::MAX) {
        Fp::new(0x7fff, NV)
    } else if r.value < i32::from(i16::MIN) {
        Fp::new(0x8000, NV)
    } else {
        Fp::new(u64::from(r.value as i16 as u16), r.flags)
    }
}

const FREC7_TABLE: [u8; 128] = [
    127, 125, 123, 121, 119, 117, 116, 114, 112, 110, 109, 107, 105, 104, 102, 100, 99, 97, 96, 94,
    93, 91, 90, 88, 87, 85, 84, 83, 81, 80, 79, 77, 76, 75, 74, 72, 71, 70, 69, 68, 66, 65, 64, 63,
    62, 61, 60, 59, 58, 57, 56, 55, 54, 53, 52, 51, 50, 49, 48, 47, 46, 45, 44, 43, 42, 41, 40, 40,
    39, 38, 37, 36, 35, 35, 34, 33, 32, 31, 31, 30, 29, 28, 28, 27, 26, 25, 25, 24, 23, 23, 22, 21,
    21, 20, 19, 19, 18, 17, 17, 16, 15, 15, 14, 14, 13, 12, 12, 11, 11, 10, 9, 9, 8, 8, 7, 7, 6, 5,
    5, 4, 4, 3, 3, 2, 2, 1, 1, 0,
];

const FRSQRT7_TABLE: [u8; 128] = [
    52, 51, 50, 48, 47, 46, 44, 43, 42, 41, 40, 39, 38, 36, 35, 34, 33, 32, 31, 30, 30, 29, 28, 27,
    26, 25, 24, 23, 23, 22, 21, 20, 19, 19, 18, 17, 16, 16, 15, 14, 14, 13, 12, 12, 11, 10, 10, 9,
    9, 8, 7, 7, 6, 6, 5, 4, 4, 3, 3, 2, 2, 1, 1, 0, 127, 125, 123, 121, 119, 118, 116, 114, 113,
    111, 109, 108, 106, 105, 103, 102, 100, 99, 97, 96, 95, 93, 92, 91, 90, 88, 87, 86, 85, 84, 83,
    82, 80, 79, 78, 77, 76, 75, 74, 73, 72, 71, 70, 70, 69, 68, 67, 66, 65, 64, 63, 63, 62, 61, 60,
    59, 59, 58, 57, 56, 56, 55, 54, 53,
];

const fn canonical_qnan(exp_size: u32, frac_size: u32) -> u64 {
    let exp_mask = (1u64 << exp_size) - 1;
    (exp_mask << frac_size) | (1u64 << (frac_size - 1))
}

fn frec7_core(bits: u64, exp_size: u32, frac_size: u32, rm: u8) -> Fp<u64> {
    let sign = (bits >> (frac_size + exp_size)) & 1;
    let exp_mask = (1u64 << exp_size) - 1;
    let frac_mask = (1u64 << frac_size) - 1;
    let mut exp = (bits >> frac_size) & exp_mask;
    let mut frac = bits & frac_mask;

    if exp == 0 && frac != 0 {
        while (frac >> (frac_size - 1)) & 1 == 0 {
            exp = exp.wrapping_sub(1);
            frac <<= 1;
        }
        frac = (frac << 1) & frac_mask;
        if exp != 0 && exp != u64::MAX {
            let max_finite =
                (sign << (exp_size + frac_size)) | ((exp_mask - 1) << frac_size) | frac_mask;
            let inf = (sign << (exp_size + frac_size)) | (exp_mask << frac_size);
            let to_max = rm == RM_RTZ || (rm == RM_RDN && sign == 0) || (rm == RM_RUP && sign != 0);
            return Fp::new(if to_max { max_finite } else { inf }, OF | NX);
        }
    }

    let precision = 7u32;
    let idx = (frac >> (frac_size - precision)) as usize;
    let mut out_frac = u64::from(FREC7_TABLE[idx]) << (frac_size - precision);
    let max_half = (1u64 << (exp_size - 1)) - 1;
    let mut out_exp = (2 * max_half).wrapping_add(!exp);

    if out_exp == 0 || out_exp == u64::MAX {
        out_frac = (out_frac >> 1) | (1u64 << (frac_size - 1));
        if out_exp == u64::MAX {
            out_frac >>= 1;
            out_exp = 0;
        }
    }
    let val = (sign << (exp_size + frac_size))
        | ((out_exp & exp_mask) << frac_size)
        | (out_frac & frac_mask);
    Fp::new(val, 0)
}

fn frec7_bits(bits: u64, exp_size: u32, frac_size: u32, rm: u8) -> Fp<u64> {
    let sign = (bits >> (frac_size + exp_size)) & 1;
    let exp_mask = (1u64 << exp_size) - 1;
    let frac_mask = (1u64 << frac_size) - 1;
    let exp = (bits >> frac_size) & exp_mask;
    let frac = bits & frac_mask;
    let qnan = canonical_qnan(exp_size, frac_size);
    let sign_shift = exp_size + frac_size;

    if exp == exp_mask && frac == 0 {
        // frec7(+-inf) = +-0
        return Fp::new(sign << sign_shift, 0);
    }
    if exp == 0 && frac == 0 {
        // frec7(+-0) = +-inf, DZ
        return Fp::new((sign << sign_shift) | (exp_mask << frac_size), DZ);
    }
    if exp == exp_mask && frac != 0 {
        let snan = (frac & (1u64 << (frac_size - 1))) == 0;
        return Fp::new(qnan, if snan { NV } else { 0 });
    }
    frec7_core(bits, exp_size, frac_size, rm)
}

fn frsqrt7_core(bits: u64, exp_size: u32, frac_size: u32) -> u64 {
    let sign = (bits >> (frac_size + exp_size)) & 1;
    let exp_mask = (1u64 << exp_size) - 1;
    let frac_mask = (1u64 << frac_size) - 1;
    let mut exp = (bits >> frac_size) & exp_mask;
    let mut frac = bits & frac_mask;

    if exp == 0 && frac != 0 {
        while (frac >> (frac_size - 1)) & 1 == 0 {
            exp = exp.wrapping_sub(1);
            frac <<= 1;
        }
        frac = (frac << 1) & frac_mask;
    }

    let precision = 7u32;
    let idx = (((exp & 1) << (precision - 1)) | (frac >> (frac_size - precision + 1))) as usize;
    let out_frac = u64::from(FRSQRT7_TABLE[idx]) << (frac_size - precision);
    let max_half = (1u64 << (exp_size - 1)) - 1;
    let out_exp = (3 * max_half).wrapping_add(!exp) / 2;
    (sign << (exp_size + frac_size)) | ((out_exp & exp_mask) << frac_size) | (out_frac & frac_mask)
}

fn frsqrt7_bits(bits: u64, exp_size: u32, frac_size: u32) -> Fp<u64> {
    let sign = (bits >> (frac_size + exp_size)) & 1;
    let exp_mask = (1u64 << exp_size) - 1;
    let frac_mask = (1u64 << frac_size) - 1;
    let exp = (bits >> frac_size) & exp_mask;
    let frac = bits & frac_mask;
    let qnan = canonical_qnan(exp_size, frac_size);
    let sign_shift = exp_size + frac_size;

    let is_nan = exp == exp_mask && frac != 0;
    let is_inf = exp == exp_mask && frac == 0;
    let is_zero = exp == 0 && frac == 0;
    let is_subnormal = exp == 0 && frac != 0;
    let is_normal = exp != 0 && exp != exp_mask;
    let is_snan = is_nan && (frac & (1u64 << (frac_size - 1))) == 0;

    if is_snan || (sign != 0 && (is_inf || is_normal || is_subnormal)) {
        return Fp::new(qnan, NV);
    }
    if is_nan {
        return Fp::new(qnan, 0);
    }
    if is_zero {
        return Fp::new((sign << sign_shift) | (exp_mask << frac_size), DZ);
    }
    if is_inf {
        // Only +inf reaches here: frsqrt7(+inf) = +0.
        return Fp::new(0, 0);
    }
    Fp::new(frsqrt7_core(bits, exp_size, frac_size), 0)
}

fn frec7_f32(bits: u32, rm: u8) -> Fp<u64> {
    let r = frec7_bits(u64::from(bits), 8, 23, rm);
    Fp::new(r.value & F32_MASK, r.flags)
}

fn frec7_f64(bits: u64, rm: u8) -> Fp<u64> {
    frec7_bits(bits, 11, 52, rm)
}

fn frsqrt7_f32(bits: u32) -> Fp<u64> {
    let r = frsqrt7_bits(u64::from(bits), 8, 23);
    Fp::new(r.value & F32_MASK, r.flags)
}

fn frsqrt7_f64(bits: u64) -> Fp<u64> {
    frsqrt7_bits(bits, 11, 52)
}

/// Map an architectural rounding mode to the FP reference encoding.
pub const fn arch_rm(rm: u8) -> u8 {
    match rm {
        RM_RNE => fp::RM_RNE,
        RM_RTZ => fp::RM_RTZ,
        RM_RDN => fp::RM_RDN,
        RM_RUP => fp::RM_RUP,
        RM_RMM => fp::RM_RMM,
        _ => RM_RNE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::fp::UF;

    const QNAN32: u64 = 0x7fc0_0000;
    const SNAN32: u64 = 0x7f80_0001;
    const QNAN64: u64 = 0x7ff8_0000_0000_0000;
    const SNAN64: u64 = 0x7ff0_0000_0000_0001;

    fn bin(op: VectorOp, a: u64, b: u64, rm: u8) -> Fp<u64> {
        binary(op, SEW32, a, b, rm).unwrap()
    }

    #[test]
    fn binary_rounding_nan_and_flags() {
        // 1.0 + 2^-24 is exactly halfway between 1.0 and nextafter(1.0).
        let half = 0x3380_0000u64;
        let one = 0x3f80_0000u64;
        let cases = [
            (RM_RNE, 0x3f80_0000u64),
            (RM_RTZ, 0x3f80_0000),
            (RM_RDN, 0x3f80_0000),
            (RM_RUP, 0x3f80_0001),
            (RM_RMM, 0x3f80_0001),
        ];
        for (rm, expect) in cases {
            let r = bin(VectorOp::Vfadd, one, half, rm);
            assert_eq!((r.value, r.flags), (expect, NX), "rm={rm}");
        }
        // Negative tie: RDN rounds away from zero, RUP toward zero.
        let neg_half = 0xb380_0000u64;
        assert_eq!(
            bin(VectorOp::Vfadd, 0xbf80_0000, neg_half, RM_RDN).value,
            0xbf80_0001
        );
        assert_eq!(
            bin(VectorOp::Vfadd, 0xbf80_0000, neg_half, RM_RUP).value,
            0xbf80_0000
        );
        // Canonical qNaN propagation, sNaN raises NV.
        assert_eq!(
            (
                bin(VectorOp::Vfadd, QNAN32, one, RM_RNE).value,
                bin(VectorOp::Vfadd, QNAN32, one, RM_RNE).flags
            ),
            (QNAN32, 0)
        );
        assert_eq!(
            (
                bin(VectorOp::Vfmul, SNAN32, one, RM_RNE).value,
                bin(VectorOp::Vfmul, SNAN32, one, RM_RNE).flags
            ),
            (QNAN32, NV)
        );
        // Scalar-operand reversed forms: vfrsub = scalar - vs2, vfrdiv = scalar / vs2.
        assert_eq!(
            bin(VectorOp::Vfrsub, one, 0x4000_0000, RM_RNE).value,
            0x3f80_0000
        );
        assert_eq!(
            bin(VectorOp::Vfrdiv, 0x4000_0000, 0x4040_0000, RM_RNE).value,
            0x3fc0_0000
        );
        // Division by zero and invalid 0/0 flags.
        let dz = bin(VectorOp::Vfdiv, one, 0, RM_RNE);
        assert_eq!((dz.value, dz.flags), (0x7f80_0000, DZ));
        let inv = bin(VectorOp::Vfdiv, 0, 0, RM_RNE);
        assert_eq!((inv.value, inv.flags), (QNAN32, NV));
        // f64 operations use the same contract.
        let r64 = binary(
            VectorOp::Vfadd,
            SEW64,
            0x3ff0_0000_0000_0000,
            0x3ca0_0000_0000_0000,
            RM_RNE,
        )
        .unwrap();
        assert_eq!((r64.value, r64.flags), (0x3ff0_0000_0000_0000, NX));
        let r64s = binary(VectorOp::Vfadd, SEW64, SNAN64, 1, RM_RNE).unwrap();
        assert_eq!((r64s.value, r64s.flags), (QNAN64, NV));
        // SEW=16 single-width arithmetic is not part of full V.
        assert!(binary(VectorOp::Vfadd, SEW16, one, one, RM_RNE).is_none());
    }

    #[test]
    fn sign_injection_minmax_and_compare() {
        let nan_payload = 0x7fc0_0001u64;
        let r = bin(VectorOp::Vfsgnj, nan_payload, 0xbf80_0000, RM_RNE);
        assert_eq!((r.value, r.flags), (0xffc0_0001, 0));
        assert_eq!(
            bin(VectorOp::Vfsgnjn, 0x3f80_0000, 0x3f80_0000, RM_RNE).value,
            0xbf80_0000
        );
        assert_eq!(
            bin(VectorOp::Vfsgnjx, 0xbf80_0000, 0xc000_0000, RM_RNE).value,
            0x3f80_0000
        );
        // Signed zero ordering.
        assert_eq!(
            bin(VectorOp::Vfmin, 0x8000_0000, 0, RM_RNE).value,
            0x8000_0000
        );
        assert_eq!(bin(VectorOp::Vfmax, 0x8000_0000, 0, RM_RNE).value, 0);
        // One NaN returns the other operand; both NaN returns canonical qNaN.
        assert_eq!(
            bin(VectorOp::Vfmin, QNAN32, 0x3f80_0000, RM_RNE).value,
            0x3f80_0000
        );
        assert_eq!(bin(VectorOp::Vfmin, SNAN32, 0x3f80_0000, RM_RNE).flags, NV);
        assert_eq!(bin(VectorOp::Vfmin, QNAN32, SNAN32, RM_RNE).value, QNAN32);
        assert_eq!(bin(VectorOp::Vfmin, QNAN32, SNAN32, RM_RNE).flags, NV);
        assert_eq!(bin(VectorOp::Vfmax, QNAN32, QNAN32, RM_RNE).value, QNAN32);

        // Quiet comparisons do not raise on qNaN; signaling comparisons do.
        assert!(
            compare(VectorOp::Vmfeq, SEW32, 0x3f80_0000, 0x3f80_0000)
                .unwrap()
                .value
        );
        assert_eq!(
            compare(VectorOp::Vmfeq, SEW32, QNAN32, 0x3f80_0000)
                .unwrap()
                .flags,
            0
        );
        assert_eq!(
            compare(VectorOp::Vmfeq, SEW32, SNAN32, 0x3f80_0000)
                .unwrap()
                .flags,
            NV
        );
        assert!(
            compare(VectorOp::Vmfne, SEW32, QNAN32, 0x3f80_0000)
                .unwrap()
                .value
        );
        let lt_nan = compare(VectorOp::Vmflt, SEW32, QNAN32, 0x3f80_0000).unwrap();
        assert_eq!((lt_nan.value, lt_nan.flags), (false, NV));
        assert!(
            !compare(VectorOp::Vmflt, SEW32, 0x8000_0000, 0)
                .unwrap()
                .value
        );
        assert!(
            compare(VectorOp::Vmfle, SEW32, 0x8000_0000, 0)
                .unwrap()
                .value
        );
        assert!(
            compare(VectorOp::Vmfgt, SEW32, 0x4000_0000, 0x3f80_0000)
                .unwrap()
                .value
        );
        assert!(
            !compare(VectorOp::Vmfge, SEW32, 0x3f80_0000, 0x4000_0000)
                .unwrap()
                .value
        );
        assert!(compare(VectorOp::Vmfeq, SEW16, 0, 0).is_none());
    }

    #[test]
    fn fma_is_fused_and_operand_order_matches_rvv() {
        // vfmadd: vd = vd * vs1 + vs2; vfmacc: vd = vs2 * vs1 + vd.
        let r = fma(
            VectorOp::Vfmadd,
            SEW32,
            0x4000_0000,
            0x4040_0000,
            0x4080_0000,
            RM_RNE,
        )
        .unwrap();
        assert_eq!(r.value, 0x4160_0000); // 4*3 + 2 = 14
        let r = fma(
            VectorOp::Vfmacc,
            SEW32,
            0x4000_0000,
            0x4040_0000,
            0x4080_0000,
            RM_RNE,
        )
        .unwrap();
        assert_eq!(r.value, 0x4120_0000); // 2*3 + 4 = 10
        // Single-rounding probe: (1+2^-23)*(1-2^-24) - 1 = 2^-24 - 2^-47.
        // The non-fused product rounds to 1.0 first, so subtract yields 0.
        let a = 0x3f80_0001u64; // 1 + 2^-23
        let b = 0x3f7f_ffffu64; // 1 - 2^-24
        let neg_one = 0xbf80_0000u64;
        let fused = fma(VectorOp::Vfmacc, SEW32, a, b, neg_one, RM_RNE).unwrap();
        assert_eq!((fused.value, fused.flags), (0x337f_fffe, 0));
        // Non-fused multiply then add would round the product to 1.0 and yield 0.
        let mul = bin(VectorOp::Vfmul, a, b, RM_RNE);
        assert_eq!(mul.value, 0x3f80_0000);
        // FMA NaN/flags.
        let n = fma(
            VectorOp::Vfmadd,
            SEW32,
            SNAN32,
            0x3f80_0000,
            0x3f80_0000,
            RM_RNE,
        )
        .unwrap();
        assert_eq!((n.value, n.flags), (QNAN32, NV));
        // FMA f64 and rejected SEW16.
        let f64 = fma(
            VectorOp::Vfmacc,
            SEW64,
            0x4000_0000_0000_0000,
            0x4008_0000_0000_0000,
            0x4010_0000_0000_0000,
            RM_RNE,
        )
        .unwrap();
        assert_eq!(f64.value, 0x4024_0000_0000_0000); // 2*3+4=10
        assert!(fma(VectorOp::Vfmacc, SEW16, 1, 1, 1, RM_RNE).is_none());
    }

    #[test]
    fn widening_narrowing_and_rod() {
        // Exact f32 -> f64 widening; sNaN canonicalized with NV.
        let w = convert(VectorOp::VfwcvtFF, SEW32, 0x3fc0_0000, RM_RNE).unwrap();
        assert_eq!((w.value, w.flags), (0x3ff8_0000_0000_0000, 0));
        let ws = convert(VectorOp::VfwcvtFF, SEW32, SNAN32, RM_RNE).unwrap();
        assert_eq!((ws.value, ws.flags), (QNAN64, NV));
        assert!(convert(VectorOp::VfwcvtFF, SEW16, 0, RM_RNE).is_none());

        // f64 -> f32 rounding, overflow, and ROD.
        let near = 0x3ff0_0000_1000_0000u64; // 1 + 2^-24
        let rne = convert(VectorOp::VfncvtFF, SEW32, near, RM_RNE).unwrap();
        assert_eq!((rne.value, rne.flags), (0x3f80_0000, NX));
        let rup = convert(VectorOp::VfncvtFF, SEW32, near, RM_RUP).unwrap();
        assert_eq!((rup.value, rup.flags), (0x3f80_0001, NX));
        let rod = convert(VectorOp::VfncvtRodFF, SEW32, near, RM_RNE).unwrap();
        assert_eq!((rod.value, rod.flags), (0x3f80_0001, NX));
        // ROD ignores the dynamic rounding mode and saturates overflow to max finite.
        let rod2 = convert(VectorOp::VfncvtRodFF, SEW32, near, RM_RUP).unwrap();
        assert_eq!((rod2.value, rod2.flags), (0x3f80_0001, NX));
        let huge = 0x7fef_ffff_ffff_ffffu64; // f64::MAX
        let ov = convert(VectorOp::VfncvtFF, SEW32, huge, RM_RNE).unwrap();
        assert_eq!((ov.value, ov.flags), (0x7f80_0000, OF | NX));
        let ovr = convert(VectorOp::VfncvtRodFF, SEW32, huge, RM_RNE).unwrap();
        assert_eq!((ovr.value, ovr.flags), (0x7f7f_ffff, OF | NX));
        // Exact narrowing has no flags.
        let exact = convert(VectorOp::VfncvtFF, SEW32, 0x3ff8_0000_0000_0000, RM_RNE).unwrap();
        assert_eq!((exact.value, exact.flags), (0x3fc0_0000, 0));
        // f64 -> f32 integer conversions and overflow flags.
        let r = convert(VectorOp::VfncvtXF, SEW32, 0x41f0_0000_0000_0000, RM_RNE).unwrap(); // 2^32
        assert_eq!((r.value, r.flags), (0x7fff_ffff, NV));
        let r = convert(VectorOp::VfncvtXuF, SEW32, 0xc1f0_0000_0000_0000, RM_RNE).unwrap(); // -2^32
        assert_eq!((r.value, r.flags), (0, NV));
        // Tiny f64 to f32: underflow/inexact and ROD low bit.
        let tiny = 0x3690_0000_0000_0000u64; // 2^-150
        let t = convert(VectorOp::VfncvtFF, SEW32, tiny, RM_RNE).unwrap();
        assert_eq!((t.value, t.flags), (0, UF | NX));
        let trod = convert(VectorOp::VfncvtRodFF, SEW32, tiny, RM_RNE).unwrap();
        assert_eq!((trod.value, trod.flags), (1, UF | NX));

        // Widening integer -> f32 (SEW16) and narrowing f32 -> i16/u16.
        let wu = convert(VectorOp::VfwcvtFXu, SEW16, 0xffff, RM_RNE).unwrap();
        assert_eq!((wu.value, wu.flags), (0x477f_ff00, 0));
        let wi = convert(VectorOp::VfwcvtFX, SEW16, 0xffff, RM_RNE).unwrap();
        assert_eq!((wi.value, wi.flags), (0xbf80_0000, 0));
        let nu = convert(VectorOp::VfncvtXuF, SEW16, 0x4780_0000, RM_RNE).unwrap(); // 65536.0
        assert_eq!((nu.value, nu.flags), (0xffff, NV));
        let ni = convert(VectorOp::VfncvtXF, SEW16, 0x471c_4000, RM_RNE).unwrap(); // 40000.0
        assert_eq!((ni.value, ni.flags), (0x7fff, NV));
        let ni2 = convert(VectorOp::VfncvtXF, SEW16, 0xc71c_4000, RM_RNE).unwrap(); // -40000.0
        assert_eq!((ni2.value, ni2.flags), (0x8000, NV));
        let ni3 = convert(VectorOp::VfncvtXF, SEW16, 0xbf80_0000, RM_RNE).unwrap(); // -1.0
        assert_eq!((ni3.value, ni3.flags), (0xffff, 0));
        // SEW16 FP-target narrowing is illegal without Zvfh.
        assert!(convert(VectorOp::VfncvtFF, SEW16, 0, RM_RNE).is_none());
        assert!(convert(VectorOp::VfcvtXF, SEW16, 0, RM_RNE).is_none());

        // SEW64 integer <-> f64 conversions.
        let u = convert(VectorOp::VfcvtFXu, SEW64, u64::MAX, RM_RNE).unwrap();
        assert_eq!((u.value, u.flags), (0x43f0_0000_0000_0000, NX)); // rounds to 2^64
        let i = convert(VectorOp::VfcvtFX, SEW64, 1u64 << 63, RM_RNE).unwrap();
        assert_eq!(i.value, 0xc3e0_0000_0000_0000); // i64::MIN as f64
        let back = convert(VectorOp::VfcvtXF, SEW64, 0x43f0_0000_0000_0000, RM_RNE).unwrap(); // 2^64
        assert_eq!((back.value, back.flags), (0x7fff_ffff_ffff_ffff, NV));
        let backu = convert(VectorOp::VfcvtXuF, SEW64, 0xbff0_0000_0000_0000, RM_RNE).unwrap(); // -1.0
        assert_eq!((backu.value, backu.flags), (0, NV));
    }

    #[test]
    fn rec7_rsqrt7_special_cases_and_classify() {
        let rec = |v: u64, rm: u8| unary(VectorOp::Vfrec7, SEW32, v, rm).unwrap();
        assert_eq!(
            (rec(0, RM_RNE).value, rec(0, RM_RNE).flags),
            (0x7f80_0000, DZ)
        );
        assert_eq!(
            (
                rec(0x8000_0000, RM_RNE).value,
                rec(0x8000_0000, RM_RNE).flags
            ),
            (0xff80_0000, DZ)
        );
        assert_eq!(rec(0x7f80_0000, RM_RNE).value, 0);
        assert_eq!(rec(0xff80_0000, RM_RNE).value, 0x8000_0000);
        assert_eq!(
            (rec(QNAN32, RM_RNE).value, rec(QNAN32, RM_RNE).flags),
            (QNAN32, 0)
        );
        assert_eq!(
            (rec(SNAN32, RM_RNE).value, rec(SNAN32, RM_RNE).flags),
            (QNAN32, NV)
        );
        // Overflow of frec7 on the smallest subnormal: RNE -> inf, RTZ -> max finite.
        let min_sub = 1u64;
        let ov = rec(min_sub, RM_RNE);
        assert_eq!((ov.value, ov.flags), (0x7f80_0000, OF | NX));
        let ovz = rec(min_sub, RM_RTZ);
        assert_eq!((ovz.value, ovz.flags), (0x7f7f_ffff, OF | NX));
        let ov64 = unary(VectorOp::Vfrec7, SEW64, 1, RM_RNE).unwrap();
        assert_eq!((ov64.value, ov64.flags), (0x7ff0_0000_0000_0000, OF | NX));

        let rsq = |v: u64| unary(VectorOp::Vfrsqrt7, SEW32, v, RM_RNE).unwrap();
        assert_eq!((rsq(0).value, rsq(0).flags), (0x7f80_0000, DZ));
        assert_eq!(
            (rsq(0x8000_0000).value, rsq(0x8000_0000).flags),
            (0xff80_0000, DZ)
        );
        assert_eq!(
            (rsq(0xbf80_0000).value, rsq(0xbf80_0000).flags),
            (QNAN32, NV)
        );
        assert_eq!((rsq(0x7f80_0000).value, rsq(0x7f80_0000).flags), (0, 0));
        assert_eq!((rsq(QNAN32).value, rsq(QNAN32).flags), (QNAN32, 0));
        assert_eq!((rsq(SNAN32).value, rsq(SNAN32).flags), (QNAN32, NV));
        // Positive normal and subnormal are finite estimates with no flags.
        let r = rsq(0x4080_0000); // 4.0
        assert_eq!(r.flags, 0);
        assert!(r.value > 0 && r.value < 0x7f80_0000);
        let sub = rsq(1);
        assert_eq!(sub.flags, 0);
        assert_eq!(
            rsq(0x4080_0000).value,
            unary(VectorOp::Vfrsqrt7, SEW32, 0x4080_0000, RM_RNE)
                .unwrap()
                .value
        );

        let cls = |v: u64| unary(VectorOp::Vfclass, SEW32, v, RM_RNE).unwrap();
        assert_eq!(cls(0x3f80_0000).value, 1 << 6); // +normal
        assert_eq!(cls(0x8000_0000).value, 1 << 3); // -0
        assert_eq!(cls(0).value, 1 << 4); // +0
        assert_eq!(cls(0x7f80_0000).value, 1 << 7); // +inf
        assert_eq!(cls(0xff80_0000).value, 1 << 0); // -inf
        assert_eq!(cls(QNAN32).value, 1 << 9);
        assert_eq!(cls(SNAN32).value, 1 << 8);
        assert_eq!(cls(QNAN32).flags, 0);
        let cls64 = unary(VectorOp::Vfclass, SEW64, 0x7ff0_0000_0000_0000, RM_RNE).unwrap();
        assert_eq!((cls64.value, cls64.flags), (1 << 7, 0));
    }

    #[test]
    fn reductions_widen_reductions_and_wide_ops() {
        // Sequential reduction order and flag accumulation.
        let r = reduce(VectorOp::Vfredusum, SEW32, 0x3f80_0000, 0x3380_0000, RM_RNE).unwrap();
        assert_eq!((r.value, r.flags), (0x3f80_0000, NX));
        let rmin = reduce(VectorOp::Vfredmin, SEW32, 0x8000_0000, 0, RM_RNE).unwrap();
        assert_eq!(rmin.value, 0x8000_0000);
        let rmax = reduce(VectorOp::Vfredmax, SEW32, QNAN32, 0x4000_0000, RM_RNE).unwrap();
        assert_eq!((rmax.value, rmax.flags), (0x4000_0000, 0));
        assert!(reduce(VectorOp::Vfredusum, SEW16, 0, 0, RM_RNE).is_none());
        let wr = widen_reduce(
            VectorOp::Vfwredosum,
            0x3ff0_0000_0000_0000,
            0x3380_0000,
            RM_RNE,
        )
        .unwrap();
        assert_eq!((wr.value, wr.flags), (0x3ff0_0000_1000_0000, 0));
        let wrs =
            widen_reduce(VectorOp::Vfwredusum, 0x3ff0_0000_0000_0000, SNAN32, RM_RNE).unwrap();
        assert_eq!((wrs.value, wrs.flags), (QNAN64, NV));

        // Widening binary and FMA forms.
        let w = widen_binary(VectorOp::Vfwadd, 0x3f80_0000, 0x4000_0000, RM_RNE).unwrap();
        assert_eq!((w.value, w.flags), (0x4008_0000_0000_0000, 0));
        let ww = widen_binary(
            VectorOp::VfwaddW,
            0x3ff0_0000_0000_0000,
            0x4000_0000,
            RM_RNE,
        )
        .unwrap();
        assert_eq!(ww.value, 0x4008_0000_0000_0000);
        let wsub = widen_binary(
            VectorOp::VfwsubW,
            0x4000_0000_0000_0000,
            0x3f80_0000,
            RM_RNE,
        )
        .unwrap();
        assert_eq!(wsub.value, 0x3ff0_0000_0000_0000);
        let wmul = widen_binary(VectorOp::Vfwmul, 0x3fc0_0000, 0x4000_0000, RM_RNE).unwrap();
        assert_eq!(wmul.value, 0x4008_0000_0000_0000); // 1.5 * 2
        let wn = widen_binary(VectorOp::Vfwadd, SNAN32, 0x3f80_0000, RM_RNE).unwrap();
        assert_eq!((wn.value, wn.flags), (QNAN64, NV));

        let wf = widen_fma(
            VectorOp::Vfwmacc,
            0x4000_0000,
            0x4040_0000,
            0x4010_0000_0000_0000,
            RM_RNE,
        )
        .unwrap();
        assert_eq!((wf.value, wf.flags), (0x4024_0000_0000_0000, 0)); // 2*3+4 = 10
        let wfn = widen_fma(
            VectorOp::Vfwnmacc,
            0x4000_0000,
            0x4040_0000,
            0x4010_0000_0000_0000,
            RM_RNE,
        )
        .unwrap();
        assert_eq!(wfn.value, 0xc024_0000_0000_0000); // -(2*3) - 4 = -10
    }

    #[test]
    fn arch_rm_and_convert_rounding_modes() {
        assert_eq!(arch_rm(0), fp::RM_RNE);
        assert_eq!(arch_rm(1), fp::RM_RTZ);
        assert_eq!(arch_rm(2), fp::RM_RDN);
        assert_eq!(arch_rm(3), fp::RM_RUP);
        assert_eq!(arch_rm(4), fp::RM_RMM);
        assert_eq!(arch_rm(5), fp::RM_RNE); // reserved; hart traps before here

        // f32 -> u32 rounding uses dynamic rm; negative saturates with NV.
        let pos = 0x3fc0_0000u64; // 1.5
        assert_eq!(
            (
                convert(VectorOp::VfcvtXuF, SEW32, pos, RM_RNE)
                    .unwrap()
                    .value,
                convert(VectorOp::VfcvtXuF, SEW32, pos, RM_RNE)
                    .unwrap()
                    .flags
            ),
            (2, NX)
        );
        assert_eq!(
            convert(VectorOp::VfcvtXuF, SEW32, pos, RM_RTZ)
                .unwrap()
                .value,
            1
        );
        assert_eq!(
            convert(VectorOp::VfcvtXuF, SEW32, pos, RM_RDN)
                .unwrap()
                .value,
            1
        );
        assert_eq!(
            convert(VectorOp::VfcvtXuF, SEW32, pos, RM_RUP)
                .unwrap()
                .value,
            2
        );
        let neg = convert(VectorOp::VfcvtXuF, SEW32, 0xbf80_0000, RM_RNE).unwrap();
        assert_eq!((neg.value, neg.flags), (0, NV));
        let negi = convert(VectorOp::VfcvtXF, SEW32, 0xbf80_0000, RM_RNE).unwrap();
        assert_eq!((negi.value, negi.flags), (0xffff_ffff, 0));
        let rtz = convert(VectorOp::VfcvtRtzXuF, SEW32, pos, RM_RUP).unwrap();
        assert_eq!((rtz.value, rtz.flags), (1, NX)); // fixed RTZ ignores rm
    }
}
