// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Deterministic integer-only FP32/BF16 soft-float primitives for the host matrix kernel
//! leaf (ADR 0067). Shared with `accel::matrix` by re-export so there is one canonical
//! round-to-nearest-even implementation and no host floating point.
#![allow(dead_code)]

// ---------------------------------------------------------------------------
// Deterministic integer soft-float for FP32/BF16 (no host floating point).
// ---------------------------------------------------------------------------

const F32_QNAN: u32 = 0x7fc0_0000;
const F32_INF: u32 = 0x7f80_0000;

/// Expand BF16 bits to FP32 bits exactly.
pub const fn bf16_to_f32_bits(bits: u16) -> u32 {
    (bits as u32) << 16
}

/// Round FP32 bits to BF16 (round-to-nearest-even, canonical NaN).
pub const fn f32_to_bf16_bits(bits: u32) -> u16 {
    if (bits & 0x7f80_0000) == 0x7f80_0000 && (bits & 0x007f_ffff) != 0 {
        return 0x7fc0;
    }
    let lsb = (bits >> 16) & 1;
    let rounded = bits.wrapping_add(0x7fff + lsb);
    (rounded >> 16) as u16
}

const fn is_nan(bits: u32) -> bool {
    (bits & 0x7f80_0000) == 0x7f80_0000 && (bits & 0x007f_ffff) != 0
}

const fn is_inf(bits: u32) -> bool {
    (bits & 0x7fff_ffff) == F32_INF
}

const fn is_zero(bits: u32) -> bool {
    (bits & 0x7fff_ffff) == 0
}

/// Decode a finite FP32 value into sign, unbiased exponent and 24-bit normalized
/// significand (`sig = 0` only for zero).
const fn decode_finite(bits: u32) -> (bool, i32, u32) {
    let sign = (bits >> 31) != 0;
    let exp_bits = ((bits >> 23) & 0xff) as i32;
    let frac = bits & 0x007f_ffff;
    if exp_bits == 0 {
        if frac == 0 {
            return (sign, 0, 0);
        }
        let msb = 31 - frac.leading_zeros();
        let sig = frac << (23 - msb);
        (sign, msb as i32 - 149, sig)
    } else {
        (sign, exp_bits - 127, (1 << 23) | frac)
    }
}

/// Round `value >> shift` to nearest-even (ties to even).
const fn round_shift(value: u64, shift: u32) -> u64 {
    if shift == 0 {
        return value;
    }
    if shift >= 64 {
        return 0;
    }
    let quotient = value >> shift;
    let rem_mask = (1u64 << shift) - 1;
    let remainder = value & rem_mask;
    let half = 1u64 << (shift - 1);
    if remainder > half || (remainder == half && (quotient & 1) == 1) {
        quotient + 1
    } else {
        quotient
    }
}

/// Pack sign/exponent/24-bit normalized significand into FP32 bits with RNE.
const fn pack_finite(sign: bool, exp: i32, sig: u32) -> u32 {
    if sig == 0 {
        return (sign as u32) << 31;
    }
    let e = exp + 127;
    if e >= 255 {
        return ((sign as u32) << 31) | F32_INF;
    }
    if e <= 0 {
        let shift = (1 - e) as u32;
        let rounded = round_shift(sig as u64, shift);
        if rounded >= (1u64 << 23) {
            return ((sign as u32) << 31) | (1u32 << 23);
        }
        return ((sign as u32) << 31) | (rounded as u32);
    }
    ((sign as u32) << 31) | ((e as u32) << 23) | (sig & 0x007f_ffff)
}

/// Deterministic IEEE-754 binary32 multiply with round-to-nearest-even.
pub fn f32_mul(a: u32, b: u32) -> u32 {
    if is_nan(a) || is_nan(b) {
        return F32_QNAN;
    }
    let sign = ((a ^ b) >> 31) != 0;
    if is_inf(a) {
        return if is_zero(b) {
            F32_QNAN
        } else {
            ((sign as u32) << 31) | F32_INF
        };
    }
    if is_inf(b) {
        return if is_zero(a) {
            F32_QNAN
        } else {
            ((sign as u32) << 31) | F32_INF
        };
    }
    if is_zero(a) || is_zero(b) {
        return (sign as u32) << 31;
    }
    let (_, ea, ma) = decode_finite(a);
    let (_, eb, mb) = decode_finite(b);
    let prod = u64::from(ma) * u64::from(mb);
    let top = 63 - prod.leading_zeros();
    let shift = top - 23;
    let mut sig = round_shift(prod, shift) as u32;
    let mut exp = ea + eb + shift as i32 - 23;
    if sig >= (1 << 24) {
        sig >>= 1;
        exp += 1;
    }
    pack_finite(sign, exp, sig)
}

/// Deterministic IEEE-754 binary32 add with round-to-nearest-even.
pub fn f32_add(a: u32, b: u32) -> u32 {
    if is_nan(a) || is_nan(b) {
        return F32_QNAN;
    }
    if is_inf(a) || is_inf(b) {
        if is_inf(a) && is_inf(b) && ((a ^ b) >> 31) != 0 {
            return F32_QNAN;
        }
        return if is_inf(a) { a } else { b };
    }
    if is_zero(a) && is_zero(b) {
        let same_sign = ((a ^ b) >> 31) == 0;
        return if same_sign { a } else { 0 };
    }
    if is_zero(a) {
        return b;
    }
    if is_zero(b) {
        return a;
    }
    let (sa, ea, ma) = decode_finite(a);
    let (sb, eb, mb) = decode_finite(b);
    let (big_sign, big_exp, big_sig, small_sign, small_exp, small_sig) = if (ea, ma) >= (eb, mb) {
        (sa, ea, ma, sb, eb, mb)
    } else {
        (sb, eb, mb, sa, ea, ma)
    };
    let diff = (big_exp - small_exp) as u32;
    let big_ext = u64::from(big_sig) << 3;
    let (small_ext, sticky) = if diff >= 27 {
        (0u64, true)
    } else if diff == 0 {
        (u64::from(small_sig) << 3, false)
    } else {
        let shifted = u64::from(small_sig) << 3;
        let mask = (1u64 << diff) - 1;
        ((shifted >> diff), (shifted & mask) != 0)
    };
    let small_ext = if sticky { small_ext | 1 } else { small_ext };
    let mut sign = big_sign;
    let mut mag = if big_sign == small_sign {
        big_ext + small_ext
    } else if big_ext >= small_ext {
        big_ext - small_ext
    } else {
        sign = !big_sign;
        small_ext - big_ext
    };
    if mag == 0 {
        return 0;
    }
    let mut exp = big_exp;
    let top = 63 - mag.leading_zeros();
    if top > 26 {
        let sh = top - 26;
        mag = round_shift(mag, sh);
        exp += sh as i32;
        if mag >= (1u64 << 27) {
            mag >>= 1;
            exp += 1;
        }
    } else if top < 26 {
        let sh = 26 - top;
        mag <<= sh;
        exp -= sh as i32;
    }
    let round_bits = mag & 0x7;
    let mut sig = (mag >> 3) as u32;
    if round_bits > 4 || (round_bits == 4 && (sig & 1) == 1) {
        sig += 1;
    }
    if sig >= (1 << 24) {
        sig >>= 1;
        exp += 1;
    }
    pack_finite(sign, exp, sig)
}
