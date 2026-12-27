// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Pure-Rust IEEE-754 binary32/binary64 software floating point for simIR.
//!
//! This module implements the RISC-V F and D floating-point operations with
//! no host floating-point, no unsafe, no external crates, and no environment
//! dependence: every result is computed from integer bit manipulation.  It is
//! deterministic and panic-free for every raw input bit pattern and every
//! rounding-mode byte (reserved rounding modes fall back to RNE; see below).
//!
//! # API and conventions
//!
//! * Inputs and outputs of the arithmetic operations are raw IEEE-754 bit
//!   patterns (u32 for binary32, u64 for binary64).
//! * Every operation returns Fp<T>: the result bits plus the RISC-V accrued
//!   exception flags raised by that operation.  The operation never reads or
//!   updates CSR state; the caller ORs flags into fflags.
//! * Comparisons return Fp<bool>.  classify_* returns the 10-bit fclass mask
//!   and raises no flags.
//! * min/max are RISC-V FMIN/FMAX (IEEE 754-2019 minimumNumber/
//!   maximumNumber): sNaN inputs raise NV, a single qNaN is ignored, two NaNs
//!   produce the canonical qNaN, and -0.0 < +0.0 for these instructions only.
//! * The canonical qNaN is 0x7fc0_0000 / 0x7ff8_0000_0000_0000 (positive
//!   sign).  Every NaN result is canonical.  A signaling NaN input raises NV;
//!   a quiet NaN input propagates as the canonical NaN without NV, except in
//!   FMA where 0 * infinity raises NV even when the addend is a quiet NaN
//!   (required by the RISC-V ISA).
//! * Flags: NX inexact, DZ divide by zero, OF overflow, UF underflow, NV
//!   invalid operation.  Overflow and underflow follow IEEE-754 with
//!   tininess detected after rounding as if the exponent range were
//!   unbounded, as specified by RISC-V.  In particular a result may round to
//!   the minimum normal number and still raise UF|NX (for example the exact
//!   midpoint between the largest subnormal and the minimum normal under RNE).
//!   Overflow is raised only when the unbounded-exponent rounded result
//!   exceeds the largest finite number, so e.g. maxfinite + 0.25 ulp under
//!   RNE or RTZ returns maxfinite with NX only, while maxfinite + 0.5 ulp
//!   under RNE raises OF|NX and returns infinity.
//! * Floating-to-integer conversions round according to rm, then clip:
//!   invalid inputs (NaN, infinity, or a rounded value outside the target
//!   range) saturate to the RISC-V values (i32::MAX, i32::MIN, u32::MAX,
//!   etc.; NaN saturates to the maximum value, positive or unsigned) and
//!   raise NV only.  Negative values that round to zero are valid and return
//!   zero (with NX if the input was nonzero).  When NV is raised, NX is not.
//! * Integer-to-floating conversions round with rm and raise NX when
//!   inexact; they can never overflow or underflow.
//! * f32_to_f64 is exact and raises no flags (except NV for an sNaN input);
//!   f64_to_f32 rounds with rm and uses the same overflow/underflow rules.
//! * Reserved rm encodings (5, 6, 7) are not valid architectural rounding
//!   modes here; for panic-freedom they behave as RNE.  The caller is
//!   responsible for decoding frm/illegal instructions per the ISA.
//!
//! # Algorithm
//!
//! Finite nonzero values are normalized to a 128-bit integer significand with
//! its most significant bit at bit 127 and an unbiased exponent.  For add/sub
//! the smaller operand is aligned with a right-shift plus sticky-jam; for FMA
//! the exact 106-bit product and the 53-bit addend are aligned to a common
//! scale chosen so that all bits relevant to rounding (and to any deep
//! cancellation) are exact, with at most one operand contributing a sticky
//! fraction.  Multiply forms the exact 106-bit product; divide and sqrt
//! compute enough quotient/root bits (p+2 fractional bits) plus a remainder
//! sticky bit using 128-bit integer arithmetic and a restoring integer square
//! root.
//!
//! Packing uses a single rounding core that rounds the normalized significand
//! to p bits both as if the exponent range were unbounded (for overflow and
//! tininess detection) and, when the value is tiny, onto the subnormal grid.
//! Rounding increments are derived from the guard bit, lower bits, sticky bit,
//! result LSB, sign and rounding mode for RNE, RTZ, RDN, RUP and RMM.

/// RISC-V accrued exception flags packed into the low five bits of fflags.
pub type Flags = u8;
/// Inexact result.
pub const NX: u8 = 1;
/// Division by zero.
pub const DZ: u8 = 2;
/// Overflow.
pub const OF: u8 = 4;
/// Underflow (tiny after rounding and inexact).
pub const UF: u8 = 8;
/// Invalid operation.
pub const NV: u8 = 16;

/// Round to nearest, ties to even.
pub const RM_RNE: u8 = 0;
/// Round toward zero.
pub const RM_RTZ: u8 = 1;
/// Round toward -infinity.
pub const RM_RDN: u8 = 2;
/// Round toward +infinity.
pub const RM_RUP: u8 = 3;
/// Round to nearest, ties to maximum magnitude.
pub const RM_RMM: u8 = 4;

/// Result of a floating-point operation: raw result bits and exception flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct Fp<T> {
    /// Result encoded in the destination format (or a boolean for compares).
    pub value: T,
    /// Exception flags raised by this operation, to be ORed into fflags.
    pub flags: Flags,
}

impl<T> Fp<T> {
    /// Construct an operation result.
    #[inline]
    pub const fn new(value: T, flags: Flags) -> Self {
        Self { value, flags }
    }
}

// ---------------------------------------------------------------------------
// Format description and bit helpers
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Fmt {
    /// Precision in bits, including the implicit leading bit.
    p: u32,
    /// Number of stored fraction bits (p - 1).
    frac_bits: u32,
    /// Number of stored exponent bits.
    exp_bits: u32,
    /// Exponent bias.
    bias: i32,
    /// Minimum normal exponent (1 - bias).
    emin: i32,
    /// Maximum normal exponent (bias).
    emax: i32,
    /// All-ones exponent field.
    exp_max: u32,
    /// Sign bit in the raw representation.
    sign_bit: u64,
    /// Fraction field mask.
    frac_mask: u64,
    /// Canonical quiet NaN in this format.
    qnan: u64,
}

const F32: Fmt = Fmt {
    p: 24,
    frac_bits: 23,
    exp_bits: 8,
    bias: 127,
    emin: -126,
    emax: 127,
    exp_max: 0xff,
    sign_bit: 1u64 << 31,
    frac_mask: (1u64 << 23) - 1,
    qnan: 0x7fc0_0000,
};

const F64: Fmt = Fmt {
    p: 53,
    frac_bits: 52,
    exp_bits: 11,
    bias: 1023,
    emin: -1022,
    emax: 1023,
    exp_max: 0x7ff,
    sign_bit: 1u64 << 63,
    frac_mask: (1u64 << 52) - 1,
    qnan: 0x7ff8_0000_0000_0000,
};

/// Internal round-to-odd encoding used only by vector narrowing conversions
/// (`vfncvt.rod.f.f.w`).  It is deliberately outside the 0..=4 architectural
/// rounding-mode space so existing reserved-mode fallback behaviour stays
/// unchanged for the scalar FP API.
const RM_ROD_INTERNAL: u8 = 0x80;

#[inline]
fn norm_rm(rm: u8) -> u8 {
    if rm <= RM_RMM || rm == RM_ROD_INTERNAL {
        rm
    } else {
        // Reserved encodings are rejected by the decoder; RNE is a safe,
        // deterministic fallback that keeps this module panic-free.
        RM_RNE
    }
}

#[inline]
fn pack_f32(sign: bool, exp_field: u32, frac: u64) -> u64 {
    (if sign { 1u64 << 31 } else { 0 }) | ((exp_field as u64) << 23) | frac
}

#[inline]
fn pack_f64(sign: bool, exp_field: u32, frac: u64) -> u64 {
    (if sign { 1u64 << 63 } else { 0 }) | ((exp_field as u64) << 52) | frac
}

#[inline]
fn pack_for(f: &Fmt, sign: bool, exp_field: u32, frac: u64) -> u64 {
    if f.p == 24 {
        pack_f32(sign, exp_field, frac)
    } else {
        pack_f64(sign, exp_field, frac)
    }
}

#[inline]
fn sign_of(bits: u64, f: &Fmt) -> bool {
    (bits & f.sign_bit) != 0
}

#[inline]
fn exp_field_of(bits: u64, f: &Fmt) -> u32 {
    ((bits >> f.frac_bits) & ((1u64 << f.exp_bits) - 1)) as u32
}

#[inline]
fn frac_of(bits: u64, f: &Fmt) -> u64 {
    bits & f.frac_mask
}

#[inline]
fn is_nan(bits: u64, f: &Fmt) -> bool {
    exp_field_of(bits, f) == f.exp_max && frac_of(bits, f) != 0
}

#[inline]
fn is_snan(bits: u64, f: &Fmt) -> bool {
    is_nan(bits, f) && (frac_of(bits, f) & (1u64 << (f.frac_bits - 1))) == 0
}

#[inline]
fn is_inf(bits: u64, f: &Fmt) -> bool {
    exp_field_of(bits, f) == f.exp_max && frac_of(bits, f) == 0
}

#[inline]
fn is_zero(bits: u64, f: &Fmt) -> bool {
    (bits & !f.sign_bit) == 0
}

/// Decode a finite nonzero value into (sign, m, e) where m is the normalized
/// p-bit significand (2^(p-1) <= m < 2^p) and the value is
/// (-1)^sign * m * 2^(e - (p-1)).  Subnormals are normalized here.
fn decode_finite(bits: u64, f: &Fmt) -> (bool, u64, i32) {
    let sign = sign_of(bits, f);
    let ef = exp_field_of(bits, f);
    let frac = frac_of(bits, f);
    if ef == 0 {
        // Subnormal: bit k has weight emin - frac_bits + k.
        let k = 63 - frac.leading_zeros();
        let shift = f.frac_bits - k;
        let m = frac << shift;
        let e = f.emin - f.frac_bits as i32 + k as i32;
        (sign, m, e)
    } else {
        (sign, (1u64 << f.frac_bits) | frac, ef as i32 - f.bias)
    }
}

/// Split a 128-bit significand into the kept high bits q, the guard bit and
/// the aggregate lower/sticky bit when discarding shift low bits.
///
/// For shift > 128 every significant bit is below the guard position, so only
/// the sticky/lower information survives.  sticky represents an additional
/// nonzero fraction strictly below bit 0 of sig.
fn split_discard(sig: u128, sticky: bool, shift: i64) -> (u128, bool, bool) {
    if shift <= 0 {
        return (sig, false, sticky);
    }
    if shift >= 129 {
        return (0, false, sig != 0 || sticky);
    }
    if shift == 128 {
        let guard = (sig >> 127) != 0;
        let lower = (sig & ((1u128 << 127) - 1)) != 0 || sticky;
        return (0, guard, lower);
    }
    let s = shift as u32;
    let q = sig >> s;
    let guard = ((sig >> (s - 1)) & 1) != 0;
    let lower_mask = (1u128 << (s - 1)) - 1;
    let lower = (sig & lower_mask) != 0 || sticky;
    (q, guard, lower)
}

/// Decide whether the magnitude is incremented when rounding.
///
/// q is the truncated kept significand (used for ties-to-even), guard is the
/// first discarded bit (weight 1/2 ulp), and lower is true when any further
/// discarded bit or the sticky fraction is nonzero.
fn round_up(rm: u8, sign: bool, q: u128, guard: bool, lower: bool) -> bool {
    match rm {
        RM_RTZ => false,
        RM_RDN => sign && (guard || lower),
        RM_RUP => !sign && (guard || lower),
        RM_RMM => guard,
        RM_ROD_INTERNAL => (guard || lower) && (q & 1) == 0,
        _ => guard && (lower || (q & 1) != 0), // RNE and reserved fallback
    }
}

/// Round a normalized significand to p bits assuming an unbounded exponent
/// range.  Returns (rounded p-bit significand, resulting MSB exponent, inexact).
///
/// sig has its MSB at bit 127 and represents sig * 2^(exp - 127) plus a
/// nonnegative sticky fraction below bit 0 when sticky is set.
fn round_normal(
    f: &Fmt,
    sig: u128,
    exp: i32,
    sticky: bool,
    rm: u8,
    sign: bool,
) -> (u128, i32, bool) {
    let shift = (128 - f.p) as i64;
    let (q, guard, lower) = split_discard(sig, sticky, shift);
    let inexact = guard || lower;
    let mut r = q + (round_up(rm, sign, q, guard, lower) as u128);
    let mut e = exp;
    if r == (1u128 << f.p) {
        r >>= 1;
        e += 1;
    }
    (r, e, inexact)
}

/// Round a tiny value onto the subnormal grid (or up to the minimum normal).
/// exp < emin; returns (raw_bits, inexact).
fn round_subnormal(f: &Fmt, sig: u128, exp: i32, sticky: bool, rm: u8, sign: bool) -> (u64, bool) {
    // Bits to discard so that bit 0 is the smallest subnormal ulp.
    let shift = 128i64 + f.emin as i64 - f.p as i64 - exp as i64;
    let (q, guard, lower) = split_discard(sig, sticky, shift);
    let inexact = guard || lower;
    let inc = round_up(rm, sign, q, guard, lower) as u128;
    let r = q + inc;
    let min_normal_frac = 1u128 << (f.p - 1);
    let bits = if r == 0 {
        pack_for(f, sign, 0, 0)
    } else if r >= min_normal_frac {
        // Carried from the largest subnormal to the minimum normal number.
        pack_for(f, sign, 1, 0)
    } else {
        pack_for(f, sign, 0, r as u64)
    };
    (bits, inexact)
}

/// Round and pack a finite nonzero exact value.
///
/// Input: sign, normalized sig (MSB at bit 127), unbiased exponent exp of
/// that MSB, an optional positive sticky fraction below bit 0 of sig, and the
/// rounding mode.  Handles tininess after rounding as if the exponent range
/// were unbounded, overflow, subnormal results, signed zeros and all five
/// rounding modes.
fn round_pack(f: &Fmt, sign: bool, exp: i32, sig: u128, sticky: bool, rm: u8) -> Fp<u64> {
    let rm = norm_rm(rm);
    if sig == 0 {
        // No caller should pass an exact zero here; keep the function total.
        return Fp::new(pack_for(f, sign, 0, 0), 0);
    }

    // Rounding as if the exponent range were unbounded decides both overflow
    // and tininess-after-rounding.
    let (norm_q, norm_exp, norm_inexact) = round_normal(f, sig, exp, sticky, rm, sign);

    if norm_exp > f.emax {
        // Overflow: the unbounded rounded result exceeds the largest finite.
        let to_inf = match rm {
            RM_RNE | RM_RMM => true,
            RM_RTZ | RM_ROD_INTERNAL => false,
            RM_RDN => sign,
            RM_RUP => !sign,
            _ => true,
        };
        let bits = if to_inf {
            pack_for(f, sign, f.exp_max, 0)
        } else {
            pack_for(f, sign, f.exp_max - 1, f.frac_mask)
        };
        return Fp::new(bits, OF | NX);
    }

    if norm_exp >= f.emin {
        // Normal result: bounded and unbounded rounding agree, and the
        // unbounded-rounded result is not tiny.
        let exp_field = (norm_exp + f.bias) as u32;
        let frac = (norm_q & f.frac_mask as u128) as u64;
        let flags = if norm_inexact { NX } else { 0 };
        return Fp::new(pack_for(f, sign, exp_field, frac), flags);
    }

    // The unbounded rounded value is tiny (norm_exp < emin).  Round once more
    // onto the subnormal grid.  The final bounded result may be the minimum
    // normal number; RISC-V still raises UF|NX in that case.
    let (bits, sub_inexact) = round_subnormal(f, sig, exp, sticky, rm, sign);
    let flags = if sub_inexact { NX | UF } else { 0 };
    Fp::new(bits, flags)
}

// ---------------------------------------------------------------------------
// Shared arithmetic cores
// ---------------------------------------------------------------------------

fn nan_result(f: &Fmt, a: u64, b: u64, c: Option<u64>) -> Fp<u64> {
    let mut flags = 0;
    if is_snan(a, f) || is_snan(b, f) || c.is_some_and(|x| is_snan(x, f)) {
        flags |= NV;
    }
    Fp::new(f.qnan, flags)
}

/// Sign of an exact zero result from two signed terms.
///
/// Both negative terms give -0 in every mode.  Opposite signs (or a nonzero
/// cancellation, which is always opposite-sign) give +0 except under RDN,
/// which gives -0.  (+0) + (+0) is +0 even under RDN.
#[inline]
fn exact_zero_sign(a_neg: bool, b_neg: bool, rm: u8) -> bool {
    (a_neg && b_neg) || (rm == RM_RDN && (a_neg || b_neg))
}

fn add_bits(a: u64, b: u64, f: &Fmt, rm: u8) -> Fp<u64> {
    let rm = norm_rm(rm);
    if is_nan(a, f) || is_nan(b, f) {
        return nan_result(f, a, b, None);
    }
    let sa = sign_of(a, f);
    let sb = sign_of(b, f);
    let a_inf = is_inf(a, f);
    let b_inf = is_inf(b, f);
    if a_inf || b_inf {
        if a_inf && b_inf && sa != sb {
            return Fp::new(f.qnan, NV);
        }
        return Fp::new(if a_inf { a } else { b }, 0);
    }
    let a_zero = is_zero(a, f);
    let b_zero = is_zero(b, f);
    if a_zero && b_zero {
        let sign = exact_zero_sign(sa, sb, rm);
        return Fp::new(pack_for(f, sign, 0, 0), 0);
    }
    if a_zero {
        return Fp::new(b, 0);
    }
    if b_zero {
        return Fp::new(a, 0);
    }

    let (_, ma, ea) = decode_finite(a, f);
    let (_, mb, eb) = decode_finite(b, f);
    let shift_norm = 128 - f.p;
    let sig_a = (ma as u128) << shift_norm;
    let sig_b = (mb as u128) << shift_norm;

    // Put the larger magnitude first.  Equal exponents mean equal scale.
    let (big_sign, big_sig, big_exp, small_sign, small_sig, small_exp) =
        if ea > eb || (ea == eb && sig_a >= sig_b) {
            (sa, sig_a, ea, sb, sig_b, eb)
        } else {
            (sb, sig_b, eb, sa, sig_a, ea)
        };
    let sign_same = big_sign == small_sign;

    if !sign_same && big_sig == small_sig && big_exp == small_exp {
        // Exact cancellation of equal-magnitude opposite-sign operands.
        let sign = exact_zero_sign(sa, sb, rm);
        return Fp::new(pack_for(f, sign, 0, 0), 0);
    }

    let extra = shift_norm as i64;
    let d = (big_exp - small_exp) as i64;
    let exact_shift = d <= extra;

    // For addition use floor+sticky; for subtraction the same floor can be
    // adjusted with a borrow so that the remaining fraction is positive.
    let (small_shifted, rem) = if exact_shift {
        (small_sig >> d as u32, false)
    } else {
        let (q, guard, lower) = split_discard(small_sig, false, d);
        (q, guard || lower)
    };

    let (mut sig, mut exp, sticky, result_sign);
    if sign_same {
        let (sum, carry) = big_sig.overflowing_add(small_shifted);
        result_sign = big_sign;
        if carry {
            // 129-bit sum: normalize by one bit; the shifted-out low bit and
            // the incoming fraction together form the new sticky fraction.
            sig = (1u128 << 127) | (sum >> 1);
            exp = big_exp + 1;
            sticky = rem || ((sum & 1) != 0);
        } else {
            sig = sum;
            exp = big_exp;
            sticky = rem;
        }
    } else {
        // Opposite signs: the true magnitude is (big - small_floor) - f,
        // which equals (big - small_floor - 1) + (1 - f); sticky records the
        // positive (1 - f) fraction below bit 0.
        let sub = small_shifted + (rem as u128);
        sig = big_sig.wrapping_sub(sub);
        exp = big_exp;
        sticky = rem;
        result_sign = big_sign;
        if sig == 0 {
            // With our alignment, rem can only be true when the integer
            // difference is far larger than 1; zero here means exact
            // cancellation (rem == false).
            if rem {
                return Fp::new(pack_for(f, result_sign, 0, 0), NX | UF);
            }
            let sign = exact_zero_sign(sa, sb, rm);
            return Fp::new(pack_for(f, sign, 0, 0), 0);
        }
    }

    // Normalize left.  When sticky is true the shift is bounded by
    // construction (a truncated far-smaller operand cannot deeply cancel the
    // dominant MSB), so the sticky fraction remains below guard precision.
    if sig != 0 {
        let lz = sig.leading_zeros();
        sig <<= lz;
        exp -= lz as i32;
    }
    round_pack(f, result_sign, exp, sig, sticky, rm)
}

fn sub_bits(a: u64, b: u64, f: &Fmt, rm: u8) -> Fp<u64> {
    add_bits(a, b ^ f.sign_bit, f, rm)
}

fn mul_bits(a: u64, b: u64, f: &Fmt, rm: u8) -> Fp<u64> {
    let rm = norm_rm(rm);
    if is_nan(a, f) || is_nan(b, f) {
        return nan_result(f, a, b, None);
    }
    let sign = sign_of(a, f) ^ sign_of(b, f);
    let a_inf = is_inf(a, f);
    let b_inf = is_inf(b, f);
    let a_zero = is_zero(a, f);
    let b_zero = is_zero(b, f);
    if (a_inf && b_zero) || (a_zero && b_inf) {
        return Fp::new(f.qnan, NV);
    }
    if a_inf || b_inf {
        return Fp::new(pack_for(f, sign, f.exp_max, 0), 0);
    }
    if a_zero || b_zero {
        return Fp::new(pack_for(f, sign, 0, 0), 0);
    }

    let (_, ma, ea) = decode_finite(a, f);
    let (_, mb, eb) = decode_finite(b, f);
    let prod = (ma as u128) * (mb as u128); // exact, at most 106 bits
    let kp = 127 - prod.leading_zeros() as i32; // MSB position of prod
    let exp_lsb = ea + eb - 2 * f.frac_bits as i32;
    let exp = exp_lsb + kp;
    let sig = prod << (127 - kp as u32);
    round_pack(f, sign, exp, sig, false, rm)
}

fn div_bits(a: u64, b: u64, f: &Fmt, rm: u8) -> Fp<u64> {
    let rm = norm_rm(rm);
    if is_nan(a, f) || is_nan(b, f) {
        return nan_result(f, a, b, None);
    }
    let sign = sign_of(a, f) ^ sign_of(b, f);
    let a_inf = is_inf(a, f);
    let b_inf = is_inf(b, f);
    let a_zero = is_zero(a, f);
    let b_zero = is_zero(b, f);
    if a_inf && b_inf {
        return Fp::new(f.qnan, NV);
    }
    if a_inf {
        // Including infinity / zero: RISC-V/SoftFloat return infinity with no
        // DZ flag (DZ requires a finite nonzero dividend).
        return Fp::new(pack_for(f, sign, f.exp_max, 0), 0);
    }
    if b_inf {
        return Fp::new(pack_for(f, sign, 0, 0), 0);
    }
    if b_zero {
        if a_zero {
            return Fp::new(f.qnan, NV);
        }
        return Fp::new(pack_for(f, sign, f.exp_max, 0), DZ);
    }
    if a_zero {
        return Fp::new(pack_for(f, sign, 0, 0), 0);
    }

    let (_, ma, ea) = decode_finite(a, f);
    let (_, mb, eb) = decode_finite(b, f);
    // floor((ma/mb) * 2^K) with K = p + 2 gives p+3 quotient bits: the
    // normalized significand, guard, and two lower bits.
    let k = f.p + 2;
    let num = (ma as u128) << k;
    let q = num / mb as u128;
    let r = num % mb as u128;
    let msb = 127 - q.leading_zeros() as i32;
    let exp = if ma >= mb { ea - eb } else { ea - eb - 1 };
    let sig = q << (127 - msb as u32);
    // r/mb is strictly below q's LSB, which itself lies below guard precision.
    round_pack(f, sign, exp, sig, r != 0, rm)
}

/// Integer square root of a u128 (floor).  Restoring algorithm, two input bits
/// per iteration, no overflow for any u128.
fn isqrt_u128(n: u128) -> u128 {
    let mut rem: u128 = 0;
    let mut root: u128 = 0;
    let mut shift: u32 = 126;
    loop {
        rem = (rem << 2) | ((n >> shift) & 3);
        root <<= 1;
        let trial = (root << 1) | 1;
        if rem >= trial {
            rem -= trial;
            root += 1;
        }
        if shift == 0 {
            break;
        }
        shift -= 2;
    }
    root
}

fn sqrt_bits(a: u64, f: &Fmt, rm: u8) -> Fp<u64> {
    let rm = norm_rm(rm);
    if is_nan(a, f) {
        let flags = if is_snan(a, f) { NV } else { 0 };
        return Fp::new(f.qnan, flags);
    }
    if is_zero(a, f) {
        // sqrt(-0) = -0, sqrt(+0) = +0.
        return Fp::new(a, 0);
    }
    let sign = sign_of(a, f);
    if is_inf(a, f) {
        return if sign {
            Fp::new(f.qnan, NV)
        } else {
            Fp::new(pack_for(f, false, f.exp_max, 0), 0)
        };
    }
    if sign {
        // Negative finite nonzero, including negative subnormals.
        return Fp::new(f.qnan, NV);
    }

    let (_, m, e) = decode_finite(a, f);
    // With K = p + 2, Q = floor(sqrt(m * 2^(2K - (p-1) + (e mod 2)))) is
    // floor(S * 2^K) where S = sqrt(value) / 2^floor(e/2) is in [1, 2).
    let k = f.p + 2;
    let parity = (e & 1) as u32;
    let shift = 2 * k - f.frac_bits + parity;
    let rad = (m as u128) << shift;
    let q = isqrt_u128(rad);
    let sticky = q * q != rad;
    let msb = 127 - q.leading_zeros() as i32;
    let sig = q << (127 - msb as u32);
    let exp = e.div_euclid(2);
    round_pack(f, false, exp, sig, sticky, rm)
}

/// Align an unsigned integer operand val by a signed power-of-two shift
/// relative to the common base exponent.  Returns (integer_floor, sticky).
/// Positive shifts are guaranteed by the caller to fit in 128 bits.
fn align_operand(val: u128, shift: i64) -> (u128, bool) {
    if shift >= 0 {
        let s = shift as u32;
        if s >= 128 {
            // Unreachable for the alignments selected by fma_bits.
            return (0, val != 0);
        }
        (val << s, false)
    } else {
        let (q, guard, lower) = split_discard(val, false, -shift);
        (q, guard || lower)
    }
}

fn fma_bits(a: u64, b: u64, c: u64, f: &Fmt, rm: u8) -> Fp<u64> {
    let rm = norm_rm(rm);
    let sa = sign_of(a, f);
    let sb = sign_of(b, f);
    let sc = sign_of(c, f);
    let prod_sign = sa ^ sb;
    let a_nan = is_nan(a, f);
    let b_nan = is_nan(b, f);
    let c_nan = is_nan(c, f);
    let a_inf = is_inf(a, f);
    let b_inf = is_inf(b, f);
    let c_inf = is_inf(c, f);
    let a_zero = is_zero(a, f);
    let b_zero = is_zero(b, f);
    let c_zero = is_zero(c, f);
    let zero_times_inf = (a_zero && b_inf) || (a_inf && b_zero);

    if zero_times_inf || a_nan || b_nan || c_nan {
        // RISC-V requires NV for 0*inf even when the addend (or another
        // operand) is a quiet NaN; any sNaN also raises NV.
        let mut flags = 0;
        if zero_times_inf || is_snan(a, f) || is_snan(b, f) || is_snan(c, f) {
            flags |= NV;
        }
        return Fp::new(f.qnan, flags);
    }

    let prod_inf = a_inf || b_inf;
    if prod_inf {
        if c_inf && sc != prod_sign {
            return Fp::new(f.qnan, NV);
        }
        return Fp::new(pack_for(f, prod_sign, f.exp_max, 0), 0);
    }
    if c_inf {
        return Fp::new(c, 0);
    }
    let prod_zero = a_zero || b_zero;
    if prod_zero {
        if c_zero {
            let sign = exact_zero_sign(prod_sign, sc, rm);
            return Fp::new(pack_for(f, sign, 0, 0), 0);
        }
        return Fp::new(c, 0);
    }
    if c_zero {
        // Exact product plus zero: identical to a single-rounded product.
        return mul_bits(a, b, f, rm);
    }

    // All three operands are finite and nonzero.
    let (_, ma, ea) = decode_finite(a, f);
    let (_, mb, eb) = decode_finite(b, f);
    let (_, mc, ec) = decode_finite(c, f);
    let prod = (ma as u128) * (mb as u128);
    let kp = 127 - prod.leading_zeros() as i32;
    let ep = ea + eb - 2 * f.frac_bits as i32; // product LSB exponent
    let tp = ep + kp; // product MSB exponent
    let ec_lsb = ec - f.frac_bits as i32; // addend LSB exponent
    let tc = ec; // addend MSB exponent

    // Choose a common base exponent.  If the full span fits in 128 bits, align
    // both operands exactly (cancellation-safe).  Otherwise the larger-top
    // operand dominates by a wide margin: keep it exact and only jam the
    // far-smaller operand.  In the addend-dominant case reserve two extra low
    // bits so guard/round/sticky below a possible one-bit borrow remain
    // correctly represented.
    let span = (tp.max(tc) as i64) - (ep.min(ec_lsb) as i64) + 1;
    let e_align = if span <= 128 {
        ep.min(ec_lsb)
    } else if tp > tc {
        ep
    } else {
        tc - f.p as i32 - 2
    };
    let shift_p = (ep - e_align) as i64;
    let shift_c = (ec_lsb - e_align) as i64;
    let (x, sx) = align_operand(prod, shift_p);
    let (y, sy) = align_operand(mc as u128, shift_c);

    let (z, base_exp, sticky, result_sign);
    if prod_sign == sc {
        let (sum, carry) = x.overflowing_add(y);
        result_sign = prod_sign;
        if carry {
            // Exact sum is 2^128 + sum + f at scale e_align.  In units of
            // 2^(e_align+1) this is ((1<<127)|(sum>>1)) plus a fraction < 1.
            z = (1u128 << 127) | (sum >> 1);
            base_exp = e_align + 1;
            sticky = sx || sy || ((sum & 1) != 0);
        } else {
            z = sum;
            base_exp = e_align;
            sticky = sx || sy;
        }
    } else {
        // Opposite signs.  By the alignment choice at most one of sx/sy is
        // true, so the fractional adjustment is a single positive remainder
        // in (0,1).
        let (sign, diff, leftover) = if x > y {
            if sx {
                // (x + fx) - y
                (prod_sign, x - y, sx)
            } else if sy {
                // x - (y + fy) = (x - y - 1) + (1 - fy)
                if x - y >= 2 {
                    (prod_sign, x - y - 1, true)
                } else {
                    (prod_sign, 0, true)
                }
            } else {
                (prod_sign, x - y, false)
            }
        } else if y > x {
            if sy {
                // (y + fy) - x
                (sc, y - x, sy)
            } else if sx {
                // y - (x + fx) = (y - x - 1) + (1 - fx)
                if y - x >= 2 {
                    (sc, y - x - 1, true)
                } else {
                    (sc, 0, true)
                }
            } else {
                (sc, y - x, false)
            }
        } else {
            // Equal integer magnitudes.
            if sx || sy {
                // Not reachable under the alignment invariant; the magnitude
                // would be below one alignment unit.
                (prod_sign, 0, true)
            } else {
                let sign = exact_zero_sign(prod_sign, sc, rm);
                return Fp::new(pack_for(f, sign, 0, 0), 0);
            }
        };
        z = diff;
        base_exp = e_align;
        sticky = leftover;
        result_sign = sign;
        if z == 0 {
            if sticky {
                // Unreachable for p <= 53: cancellation cases are aligned
                // exactly and far-apart operands cannot cancel.
                return Fp::new(pack_for(f, result_sign, 0, 0), NX | UF);
            }
            let sign = exact_zero_sign(prod_sign, sc, rm);
            return Fp::new(pack_for(f, sign, 0, 0), 0);
        }
    }

    if z == 0 {
        return Fp::new(pack_for(f, result_sign, 0, 0), 0);
    }
    let lz = z.leading_zeros() as i32;
    let sig = z << lz as u32;
    let exp = base_exp + 127 - lz;
    round_pack(f, result_sign, exp, sig, sticky, rm)
}

// ---------------------------------------------------------------------------
// Min/max, comparisons, classification
// ---------------------------------------------------------------------------

/// FMIN/FMAX value order among non-NaNs: -0 is less than +0; otherwise
/// numeric order.  Equal encodings are not less than each other.
fn minmax_less(a: u64, b: u64, f: &Fmt) -> bool {
    let sa = sign_of(a, f);
    let sb = sign_of(b, f);
    if sa != sb {
        return sa; // any negative (including -0) is below any positive (incl +0)
    }
    let ma = a & !f.sign_bit;
    let mb = b & !f.sign_bit;
    if sa { ma > mb } else { ma < mb }
}

fn minmax_bits(a: u64, b: u64, f: &Fmt, want_max: bool) -> Fp<u64> {
    let a_nan = is_nan(a, f);
    let b_nan = is_nan(b, f);
    if a_nan || b_nan {
        let mut flags = 0;
        if (a_nan && is_snan(a, f)) || (b_nan && is_snan(b, f)) {
            flags |= NV;
        }
        if a_nan && b_nan {
            return Fp::new(f.qnan, flags);
        }
        // Return the non-NaN operand unchanged (including sign/zero bits).
        return Fp::new(if a_nan { b } else { a }, flags);
    }
    let less = minmax_less(a, b, f);
    let value = if want_max {
        if less { b } else { a }
    } else if less {
        a
    } else {
        b
    };
    Fp::new(value, 0)
}

/// IEEE numeric less-than for non-NaN values (so -0 and +0 are equal).
fn numeric_less(a: u64, b: u64, f: &Fmt) -> bool {
    if is_zero(a, f) && is_zero(b, f) {
        return false;
    }
    let sa = sign_of(a, f);
    let sb = sign_of(b, f);
    if sa != sb {
        return sa;
    }
    let ma = a & !f.sign_bit;
    let mb = b & !f.sign_bit;
    if sa { ma > mb } else { ma < mb }
}

fn eq_bits(a: u64, b: u64, f: &Fmt) -> Fp<bool> {
    let a_nan = is_nan(a, f);
    let b_nan = is_nan(b, f);
    if a_nan || b_nan {
        let mut flags = 0;
        if (a_nan && is_snan(a, f)) || (b_nan && is_snan(b, f)) {
            flags |= NV;
        }
        return Fp::new(false, flags);
    }
    let equal = (is_zero(a, f) && is_zero(b, f)) || a == b;
    Fp::new(equal, 0)
}

fn lt_bits(a: u64, b: u64, f: &Fmt) -> Fp<bool> {
    if is_nan(a, f) || is_nan(b, f) {
        return Fp::new(false, NV);
    }
    Fp::new(numeric_less(a, b, f), 0)
}

fn le_bits(a: u64, b: u64, f: &Fmt) -> Fp<bool> {
    if is_nan(a, f) || is_nan(b, f) {
        return Fp::new(false, NV);
    }
    let equal = (is_zero(a, f) && is_zero(b, f)) || a == b;
    Fp::new(equal || numeric_less(a, b, f), 0)
}

fn classify_bits(bits: u64, f: &Fmt) -> u32 {
    let sign = sign_of(bits, f);
    let ef = exp_field_of(bits, f);
    let frac = frac_of(bits, f);
    // RISC-V FCLASS returns a ten-bit mask: exactly one bit (0..=9) is set.
    if ef == f.exp_max {
        if frac == 0 {
            if sign {
                1 << 0 // -inf
            } else {
                1 << 7 // +inf
            }
        } else if (frac & (1u64 << (f.frac_bits - 1))) == 0 {
            1 << 8 // signaling NaN
        } else {
            1 << 9 // quiet NaN
        }
    } else if ef == 0 {
        if frac == 0 {
            if sign {
                1 << 3 // -0
            } else {
                1 << 4 // +0
            }
        } else if sign {
            1 << 2 // negative subnormal
        } else {
            1 << 5 // positive subnormal
        }
    } else if sign {
        1 << 1 // negative normal
    } else {
        1 << 6 // positive normal
    }
}

// ---------------------------------------------------------------------------
// Conversions
// ---------------------------------------------------------------------------

fn widen_f32_to_f64(a: u32) -> Fp<u64> {
    let bits = a as u64;
    if is_nan(bits, &F32) {
        let flags = if is_snan(bits, &F32) { NV } else { 0 };
        return Fp::new(F64.qnan, flags);
    }
    if is_inf(bits, &F32) {
        let bits_out = pack_f64(sign_of(bits, &F32), F64.exp_max, 0);
        return Fp::new(bits_out, 0);
    }
    if is_zero(bits, &F32) {
        return Fp::new(pack_f64(sign_of(bits, &F32), 0, 0), 0);
    }
    let (sign, m, e) = decode_finite(bits, &F32);
    let exp_field = (e + F64.bias) as u32;
    let frac = (m << (F64.frac_bits - F32.frac_bits)) & F64.frac_mask;
    Fp::new(pack_f64(sign, exp_field, frac), 0)
}

fn narrow_f64_to_f32(a: u64, rm: u8) -> Fp<u32> {
    let rm = norm_rm(rm);
    if is_nan(a, &F64) {
        let flags = if is_snan(a, &F64) { NV } else { 0 };
        return Fp::new(F32.qnan as u32, flags);
    }
    if is_inf(a, &F64) {
        let bits = pack_f32(sign_of(a, &F64), F32.exp_max, 0) as u32;
        return Fp::new(bits, 0);
    }
    if is_zero(a, &F64) {
        let bits = pack_f32(sign_of(a, &F64), 0, 0) as u32;
        return Fp::new(bits, 0);
    }
    let (sign, m, e) = decode_finite(a, &F64);
    let sig = (m as u128) << (128 - F64.p);
    let res = round_pack(&F32, sign, e, sig, false, rm);
    Fp::new(res.value as u32, res.flags)
}

/// Convert a fixed-width integer magnitude and sign to a float via round_pack.
fn int_to_float(mag: u128, sign: bool, f: &Fmt, rm: u8) -> Fp<u64> {
    let rm = norm_rm(rm);
    if mag == 0 {
        return Fp::new(pack_for(f, false, 0, 0), 0);
    }
    let msb = 127 - mag.leading_zeros() as i32;
    let sig = mag << (127 - msb as u32);
    round_pack(f, sign, msb, sig, false, rm)
}

/// Target description for floating-to-integer conversion.
#[derive(Clone, Copy)]
struct IntTarget {
    signed: bool,
    width: u32,
}

impl IntTarget {
    const I32: Self = Self {
        signed: true,
        width: 32,
    };
    const U32: Self = Self {
        signed: false,
        width: 32,
    };
    const I64: Self = Self {
        signed: true,
        width: 64,
    };
    const U64: Self = Self {
        signed: false,
        width: 64,
    };

    #[inline]
    fn mask(self) -> u64 {
        if self.width == 64 {
            u64::MAX
        } else {
            u32::MAX as u64
        }
    }

    #[inline]
    fn max_raw(self) -> u64 {
        if self.signed {
            if self.width == 64 {
                i64::MAX as u64
            } else {
                i32::MAX as u64
            }
        } else if self.width == 64 {
            u64::MAX
        } else {
            u32::MAX as u64
        }
    }

    #[inline]
    fn min_raw(self) -> u64 {
        if self.width == 64 {
            1u64 << 63
        } else {
            1u64 << 31
        }
    }

    #[inline]
    fn signed_max_mag(self) -> u128 {
        if self.width == 64 {
            i64::MAX as u128
        } else {
            i32::MAX as u128
        }
    }

    #[inline]
    fn unsigned_max_mag(self) -> u128 {
        if self.width == 64 {
            u64::MAX as u128
        } else {
            u32::MAX as u128
        }
    }

    #[inline]
    fn min_mag(self) -> u128 {
        if self.width == 64 {
            1u128 << 63
        } else {
            1u128 << 31
        }
    }

    /// Saturated raw bits for invalid inputs or out-of-range values.
    #[inline]
    fn saturate(self, sign: bool) -> u64 {
        if self.signed {
            if sign { self.min_raw() } else { self.max_raw() }
        } else if sign {
            0
        } else {
            self.max_raw()
        }
    }

    #[inline]
    fn neg_raw(self, mag: u128) -> u64 {
        (0u64.wrapping_sub(mag as u64)) & self.mask()
    }
}

/// Core float-to-integer conversion.  Returns raw low-width bits (two's
/// complement for signed targets) and flags.  Rounding happens before the
/// range check; invalid results saturate and raise NV only.
fn float_to_int(bits: u64, f: &Fmt, rm: u8, t: IntTarget) -> Fp<u64> {
    let rm = norm_rm(rm);
    if is_nan(bits, f) {
        return Fp::new(t.saturate(false), NV);
    }
    let sign = sign_of(bits, f);
    if is_inf(bits, f) {
        return Fp::new(t.saturate(sign), NV);
    }
    if is_zero(bits, f) {
        return Fp::new(0, 0);
    }

    let (_, m, e) = decode_finite(bits, f);

    // |value| < 1: round to 0 or 1 according to the mode.  Any nonzero such
    // input is inexact in the integer domain.
    if e < 0 {
        let half = 1u64 << f.frac_bits;
        let above_half = e > -1 || (e == -1 && m > half);
        let exact_half = e == -1 && m == half;
        let to_one = match rm {
            RM_RTZ => false,
            RM_RDN => sign,
            RM_RUP => !sign,
            RM_RNE => above_half,
            RM_RMM => above_half || exact_half,
            _ => above_half,
        };
        if !to_one {
            // Rounded result is zero: valid for signed and unsigned targets,
            // even when the input was negative (e.g. -0.4 with RNE).
            return Fp::new(0, NX);
        }
        // Magnitude 1.
        if !t.signed && sign {
            return Fp::new(0, NV);
        }
        let raw = if sign { t.neg_raw(1) } else { 1 };
        return Fp::new(raw, NX);
    }

    // |value| >= 1.  e is the MSB exponent of the finite value.  A magnitude
    // >= 2^128 can never fit any 32/64-bit integer target.
    if e >= 128 {
        return Fp::new(t.saturate(sign), NV);
    }
    let k = e - f.frac_bits as i32;
    let (mag, inexact): (u128, bool) = if k >= 0 {
        (((m as u128) << k as u32), false)
    } else {
        let sh = (-k) as u32;
        let int_part = (m as u128) >> sh;
        let guard = ((m >> (sh - 1)) & 1) != 0;
        let lower = if sh >= 2 {
            (m & ((1u64 << (sh - 1)) - 1)) != 0
        } else {
            false
        };
        let inc = round_up(rm, sign, int_part, guard, lower) as u128;
        (int_part + inc, guard || lower)
    };

    let nx = if inexact { NX } else { 0 };
    if !t.signed {
        if sign {
            // Rounded magnitude is at least 1 and negative: out of range.
            return Fp::new(0, NV);
        }
        if mag <= t.unsigned_max_mag() {
            return Fp::new(mag as u64, nx);
        }
        return Fp::new(t.max_raw(), NV);
    }

    if sign {
        if mag <= t.min_mag() {
            return Fp::new(t.neg_raw(mag), nx);
        }
        return Fp::new(t.min_raw(), NV);
    }
    if mag <= t.signed_max_mag() {
        Fp::new(mag as u64, nx)
    } else {
        Fp::new(t.max_raw(), NV)
    }
}

// ---------------------------------------------------------------------------
// Public binary32/binary64 API
// ---------------------------------------------------------------------------

#[inline]
fn f32_out(r: Fp<u64>) -> Fp<u32> {
    Fp::new(r.value as u32, r.flags)
}

/// Binary32 addition.
pub fn add_f32(a: u32, b: u32, rm: u8) -> Fp<u32> {
    f32_out(add_bits(a as u64, b as u64, &F32, rm))
}
/// Binary32 subtraction.
pub fn sub_f32(a: u32, b: u32, rm: u8) -> Fp<u32> {
    f32_out(sub_bits(a as u64, b as u64, &F32, rm))
}
/// Binary32 multiplication.
pub fn mul_f32(a: u32, b: u32, rm: u8) -> Fp<u32> {
    f32_out(mul_bits(a as u64, b as u64, &F32, rm))
}
/// Binary32 division.
pub fn div_f32(a: u32, b: u32, rm: u8) -> Fp<u32> {
    f32_out(div_bits(a as u64, b as u64, &F32, rm))
}
/// Binary32 square root.
pub fn sqrt_f32(a: u32, rm: u8) -> Fp<u32> {
    f32_out(sqrt_bits(a as u64, &F32, rm))
}
/// Binary32 fused multiply-add: a * b + c with one rounding.
pub fn fma_f32(a: u32, b: u32, c: u32, rm: u8) -> Fp<u32> {
    f32_out(fma_bits(a as u64, b as u64, c as u64, &F32, rm))
}
/// Binary32 FMIN (RISC-V semantics; sNaN raises NV).
pub fn min_f32(a: u32, b: u32) -> Fp<u32> {
    f32_out(minmax_bits(a as u64, b as u64, &F32, false))
}
/// Binary32 FMAX (RISC-V semantics; sNaN raises NV).
pub fn max_f32(a: u32, b: u32) -> Fp<u32> {
    f32_out(minmax_bits(a as u64, b as u64, &F32, true))
}
/// Binary32 FEQ: quiet comparison (NV only for sNaN).
pub fn eq_f32(a: u32, b: u32) -> Fp<bool> {
    eq_bits(a as u64, b as u64, &F32)
}
/// Binary32 FLT: signaling comparison (NV for any NaN).
pub fn lt_f32(a: u32, b: u32) -> Fp<bool> {
    lt_bits(a as u64, b as u64, &F32)
}
/// Binary32 FLE: signaling comparison (NV for any NaN).
pub fn le_f32(a: u32, b: u32) -> Fp<bool> {
    le_bits(a as u64, b as u64, &F32)
}
/// Binary32 FCLASS 10-bit mask; never raises flags.
pub fn classify_f32(a: u32) -> u32 {
    classify_bits(a as u64, &F32)
}

/// Binary64 addition.
pub fn add_f64(a: u64, b: u64, rm: u8) -> Fp<u64> {
    add_bits(a, b, &F64, rm)
}
/// Binary64 subtraction.
pub fn sub_f64(a: u64, b: u64, rm: u8) -> Fp<u64> {
    sub_bits(a, b, &F64, rm)
}
/// Binary64 multiplication.
pub fn mul_f64(a: u64, b: u64, rm: u8) -> Fp<u64> {
    mul_bits(a, b, &F64, rm)
}
/// Binary64 division.
pub fn div_f64(a: u64, b: u64, rm: u8) -> Fp<u64> {
    div_bits(a, b, &F64, rm)
}
/// Binary64 square root.
pub fn sqrt_f64(a: u64, rm: u8) -> Fp<u64> {
    sqrt_bits(a, &F64, rm)
}
/// Binary64 fused multiply-add: a * b + c with one rounding.
pub fn fma_f64(a: u64, b: u64, c: u64, rm: u8) -> Fp<u64> {
    fma_bits(a, b, c, &F64, rm)
}
/// Binary64 FMIN (RISC-V semantics; sNaN raises NV).
pub fn min_f64(a: u64, b: u64) -> Fp<u64> {
    minmax_bits(a, b, &F64, false)
}
/// Binary64 FMAX (RISC-V semantics; sNaN raises NV).
pub fn max_f64(a: u64, b: u64) -> Fp<u64> {
    minmax_bits(a, b, &F64, true)
}
/// Binary64 FEQ: quiet comparison (NV only for sNaN).
pub fn eq_f64(a: u64, b: u64) -> Fp<bool> {
    eq_bits(a, b, &F64)
}
/// Binary64 FLT: signaling comparison (NV for any NaN).
pub fn lt_f64(a: u64, b: u64) -> Fp<bool> {
    lt_bits(a, b, &F64)
}
/// Binary64 FLE: signaling comparison (NV for any NaN).
pub fn le_f64(a: u64, b: u64) -> Fp<bool> {
    le_bits(a, b, &F64)
}
/// Binary64 FCLASS 10-bit mask; never raises flags.
pub fn classify_f64(a: u64) -> u32 {
    classify_bits(a, &F64)
}

/// Exact binary32 -> binary64 conversion.  Only an sNaN input raises NV.
pub fn f32_to_f64(a: u32) -> Fp<u64> {
    widen_f32_to_f64(a)
}

/// Binary64 -> binary32 conversion with rounding and IEEE flags.
pub fn f64_to_f32(a: u64, rm: u8) -> Fp<u32> {
    narrow_f64_to_f32(a, rm)
}

/// Binary64 -> binary32 conversion with round-to-odd (`vfncvt.rod.f.f.w`).
/// Inexact results force the truncated significand LSB to one; overflow
/// saturates to the largest finite value with OF|NX.
pub fn f64_to_f32_rod(a: u64) -> Fp<u32> {
    narrow_f64_to_f32(a, RM_ROD_INTERNAL)
}

/// Binary32 -> signed 32-bit integer, rounding with rm; saturates with NV.
pub fn f32_to_i32(a: u32, rm: u8) -> Fp<i32> {
    let r = float_to_int(a as u64, &F32, rm, IntTarget::I32);
    Fp::new(r.value as u32 as i32, r.flags)
}
/// Binary32 -> unsigned 32-bit integer, rounding with rm; saturates with NV.
pub fn f32_to_u32(a: u32, rm: u8) -> Fp<u32> {
    let r = float_to_int(a as u64, &F32, rm, IntTarget::U32);
    Fp::new(r.value as u32, r.flags)
}
/// Binary32 -> signed 64-bit integer, rounding with rm; saturates with NV.
pub fn f32_to_i64(a: u32, rm: u8) -> Fp<i64> {
    let r = float_to_int(a as u64, &F32, rm, IntTarget::I64);
    Fp::new(r.value as i64, r.flags)
}
/// Binary32 -> unsigned 64-bit integer, rounding with rm; saturates with NV.
pub fn f32_to_u64(a: u32, rm: u8) -> Fp<u64> {
    let r = float_to_int(a as u64, &F32, rm, IntTarget::U64);
    Fp::new(r.value, r.flags)
}
/// Binary64 -> signed 32-bit integer, rounding with rm; saturates with NV.
pub fn f64_to_i32(a: u64, rm: u8) -> Fp<i32> {
    let r = float_to_int(a, &F64, rm, IntTarget::I32);
    Fp::new(r.value as u32 as i32, r.flags)
}
/// Binary64 -> unsigned 32-bit integer, rounding with rm; saturates with NV.
pub fn f64_to_u32(a: u64, rm: u8) -> Fp<u32> {
    let r = float_to_int(a, &F64, rm, IntTarget::U32);
    Fp::new(r.value as u32, r.flags)
}
/// Binary64 -> signed 64-bit integer, rounding with rm; saturates with NV.
pub fn f64_to_i64(a: u64, rm: u8) -> Fp<i64> {
    let r = float_to_int(a, &F64, rm, IntTarget::I64);
    Fp::new(r.value as i64, r.flags)
}
/// Binary64 -> unsigned 64-bit integer, rounding with rm; saturates with NV.
pub fn f64_to_u64(a: u64, rm: u8) -> Fp<u64> {
    let r = float_to_int(a, &F64, rm, IntTarget::U64);
    Fp::new(r.value, r.flags)
}

/// Signed 32-bit integer -> binary32, rounding with rm.
pub fn i32_to_f32(a: i32, rm: u8) -> Fp<u32> {
    let (sign, mag) = if a < 0 {
        (true, (-(a as i64)) as u128)
    } else {
        (false, a as u128)
    };
    f32_out(int_to_float(mag, sign, &F32, rm))
}
/// Unsigned 32-bit integer -> binary32, rounding with rm.
pub fn u32_to_f32(a: u32, rm: u8) -> Fp<u32> {
    f32_out(int_to_float(a as u128, false, &F32, rm))
}
/// Signed 64-bit integer -> binary32, rounding with rm.
pub fn i64_to_f32(a: i64, rm: u8) -> Fp<u32> {
    let (sign, mag) = if a < 0 {
        (true, (a as i128).unsigned_abs())
    } else {
        (false, a as u128)
    };
    f32_out(int_to_float(mag, sign, &F32, rm))
}
/// Unsigned 64-bit integer -> binary32, rounding with rm.
pub fn u64_to_f32(a: u64, rm: u8) -> Fp<u32> {
    f32_out(int_to_float(a as u128, false, &F32, rm))
}
/// Signed 32-bit integer -> binary64, rounding with rm.
pub fn i32_to_f64(a: i32, rm: u8) -> Fp<u64> {
    let (sign, mag) = if a < 0 {
        (true, (-(a as i64)) as u128)
    } else {
        (false, a as u128)
    };
    int_to_float(mag, sign, &F64, rm)
}
/// Unsigned 32-bit integer -> binary64, rounding with rm.
pub fn u32_to_f64(a: u32, rm: u8) -> Fp<u64> {
    int_to_float(a as u128, false, &F64, rm)
}
/// Signed 64-bit integer -> binary64, rounding with rm.
pub fn i64_to_f64(a: i64, rm: u8) -> Fp<u64> {
    let (sign, mag) = if a < 0 {
        (true, (a as i128).unsigned_abs())
    } else {
        (false, a as u128)
    };
    int_to_float(mag, sign, &F64, rm)
}
/// Unsigned 64-bit integer -> binary64, rounding with rm.
pub fn u64_to_f64(a: u64, rm: u8) -> Fp<u64> {
    int_to_float(a as u128, false, &F64, rm)
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;

    const QN32: u32 = 0x7fc0_0000;
    const SN32: u32 = 0x7f80_0001;
    const QN64: u64 = 0x7ff8_0000_0000_0000;
    const SN64: u64 = 0x7ff0_0000_0000_0001;

    /// Deterministic xorshift64* generator (test-only).
    struct Rng(u64);

    impl Rng {
        fn new(seed: u64) -> Self {
            Self(seed)
        }

        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            x.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }

        fn next_u32(&mut self) -> u32 {
            self.next_u64() as u32
        }

        fn chance(&mut self, n: u64) -> bool {
            self.next_u64().is_multiple_of(n)
        }
    }

    fn f32_bits(r: &mut Rng) -> u32 {
        // Mix uniform patterns with subnormal, small-exponent, huge-exponent and
        // near-one patterns so edge cases are well represented.
        match r.next_u64() % 8 {
            0 => r.next_u32(),
            1 => (r.next_u32() & 0x807f_ffff) | ((r.next_u32() % 8) << 23),
            2 => (r.next_u32() & 0x807f_ffff) | ((0xf8 + r.next_u32() % 8) << 23),
            3 => r.next_u32() & 0x807f_ffff, // subnormal / zero
            4 => {
                let ex = 125 + r.next_u32() % 5;
                ((r.next_u32() & 1) << 31) | (ex << 23) | (r.next_u32() & 0x007f_ffff)
            }
            _ => r.next_u32(),
        }
    }

    fn f64_bits(r: &mut Rng) -> u64 {
        match r.next_u64() % 8 {
            0 => r.next_u64(),
            1 => (r.next_u64() & 0x800f_ffff_ffff_ffff) | ((r.next_u64() % 8) << 52),
            2 => (r.next_u64() & 0x800f_ffff_ffff_ffff) | ((0x7f8 + r.next_u64() % 8) << 52),
            3 => r.next_u64() & 0x800f_ffff_ffff_ffff, // subnormal / zero
            4 => {
                let ex = 1021 + r.next_u64() % 5;
                ((r.next_u64() & 1) << 63) | (ex << 52) | (r.next_u64() & 0x000f_ffff_ffff_ffff)
            }
            _ => r.next_u64(),
        }
    }

    /// Bias one operand toward the other's magnitude to exercise cancellation
    /// and rounding ties rather than only huge exponent gaps.
    fn near_f32(r: &mut Rng, a: u32) -> u32 {
        let ex = ((a >> 23) & 0xff) as i32 + (r.next_u32() % 3) as i32 - 1;
        let ex = ex.clamp(0, 254) as u32;
        let sign = if r.chance(2) { 0 } else { a & 0x8000_0000 };
        let frac = if r.chance(4) {
            (a & 0x007f_ffff) ^ (r.next_u32() & 0x0000_000f)
        } else {
            r.next_u32() & 0x007f_ffff
        };
        sign | (ex << 23) | frac
    }

    fn near_f64(r: &mut Rng, a: u64) -> u64 {
        let ex = ((a >> 52) & 0x7ff) as i32 + (r.next_u64() % 3) as i32 - 1;
        let ex = ex.clamp(0, 2046) as u64;
        let sign = if r.chance(2) {
            0
        } else {
            a & 0x8000_0000_0000_0000
        };
        let frac = if r.chance(4) {
            (a & 0x000f_ffff_ffff_ffff) ^ (r.next_u64() & 0x0000_0000_0000_000f)
        } else {
            r.next_u64() & 0x000f_ffff_ffff_ffff
        };
        sign | (ex << 52) | frac
    }

    fn check_host_f32(ours: Fp<u32>, host: f32, ctx: &str) {
        if host.is_nan() {
            assert_eq!(
                ours.value, QN32,
                "{}: host NaN, ours {:#010x}",
                ctx, ours.value
            );
        } else {
            assert_eq!(
                ours.value,
                host.to_bits(),
                "{}: host {:#010x}, ours {:#010x}",
                ctx,
                host.to_bits(),
                ours.value
            );
        }
    }

    fn check_host_f64(ours: Fp<u64>, host: f64, ctx: &str) {
        if host.is_nan() {
            assert_eq!(
                ours.value, QN64,
                "{}: host NaN, ours {:#018x}",
                ctx, ours.value
            );
        } else {
            assert_eq!(
                ours.value,
                host.to_bits(),
                "{}: host {:#018x}, ours {:#018x}",
                ctx,
                host.to_bits(),
                ours.value
            );
        }
    }

    // -----------------------------------------------------------------------
    // Basic special-value and rounding-mode vectors
    // -----------------------------------------------------------------------

    #[test]
    fn special_values_and_flags() {
        // NaNs: sNaN input raises NV, qNaN does not; all NaN results canonical.
        assert_eq!(add_f32(SN32, 0x3f80_0000, RM_RNE), Fp::new(QN32, NV));
        assert_eq!(add_f32(0x7fc1_2345, 0x3f80_0000, RM_RNE), Fp::new(QN32, 0));
        assert_eq!(mul_f32(SN32, 0x0000_0000, RM_RNE), Fp::new(QN32, NV));
        assert_eq!(mul_f32(0x7fc1_2345, 0x0000_0000, RM_RNE), Fp::new(QN32, 0));
        assert_eq!(div_f32(SN32, 0x0000_0000, RM_RNE), Fp::new(QN32, NV));
        assert_eq!(div_f32(0x7fc1_2345, 0x0000_0000, RM_RNE), Fp::new(QN32, 0));
        assert_eq!(sqrt_f32(SN32, RM_RNE), Fp::new(QN32, NV));
        assert_eq!(sqrt_f32(0x7fc1_2345, RM_RNE), Fp::new(QN32, 0));
        assert_eq!(
            fma_f32(SN32, 0x3f80_0000, 0x3f80_0000, RM_RNE),
            Fp::new(QN32, NV)
        );
        assert_eq!(
            fma_f32(0x7fc1_2345, 0x3f80_0000, 0x3f80_0000, RM_RNE),
            Fp::new(QN32, 0)
        );

        // Infinity arithmetic.
        assert_eq!(add_f32(0x7f80_0000, 0xff80_0000, RM_RNE), Fp::new(QN32, NV));
        assert_eq!(sub_f32(0x7f80_0000, 0x7f80_0000, RM_RNE), Fp::new(QN32, NV));
        assert_eq!(mul_f32(0x7f80_0000, 0x0000_0000, RM_RNE), Fp::new(QN32, NV));
        assert_eq!(div_f32(0x7f80_0000, 0x7f80_0000, RM_RNE), Fp::new(QN32, NV));
        assert_eq!(div_f32(0x0000_0000, 0x0000_0000, RM_RNE), Fp::new(QN32, NV));
        assert_eq!(
            div_f32(0x3f80_0000, 0x0000_0000, RM_RNE),
            Fp::new(0x7f80_0000, DZ)
        );
        assert_eq!(
            div_f32(0xbf80_0000, 0x0000_0000, RM_RNE),
            Fp::new(0xff80_0000, DZ)
        );
        // infinity / zero is infinity without DZ; finite / infinity is zero.
        assert_eq!(
            div_f32(0x7f80_0000, 0x0000_0000, RM_RNE),
            Fp::new(0x7f80_0000, 0)
        );
        assert_eq!(
            div_f32(0x7f80_0000, 0x8000_0000, RM_RNE),
            Fp::new(0xff80_0000, 0)
        );
        assert_eq!(
            div_f32(0x3f80_0000, 0x7f80_0000, RM_RNE),
            Fp::new(0x0000_0000, 0)
        );
        assert_eq!(
            div_f32(0xbf80_0000, 0x7f80_0000, RM_RNE),
            Fp::new(0x8000_0000, 0)
        );
        assert_eq!(sqrt_f32(0xff80_0000, RM_RNE), Fp::new(QN32, NV));
        assert_eq!(sqrt_f32(0x7f80_0000, RM_RNE), Fp::new(0x7f80_0000, 0));
        assert_eq!(sqrt_f32(0x8000_0000, RM_RNE), Fp::new(0x8000_0000, 0));
        assert_eq!(sqrt_f32(0x0000_0000, RM_RNE), Fp::new(0x0000_0000, 0));
        assert_eq!(sqrt_f32(0xbf80_0000, RM_RNE), Fp::new(QN32, NV));
        assert_eq!(sqrt_f32(0x8000_0001, RM_RNE), Fp::new(QN32, NV));
    }

    #[test]
    fn f32_rounding_vectors() {
        // Exact zero signs for add/sub.
        for &rm in &[RM_RNE, RM_RTZ, RM_RDN, RM_RUP, RM_RMM] {
            let rd_zero = (rm == RM_RDN) as u32;
            assert_eq!(add_f32(0x0000_0000, 0x8000_0000, rm).value, rd_zero << 31);
            assert_eq!(add_f32(0x8000_0000, 0x0000_0000, rm).value, rd_zero << 31);
            assert_eq!(add_f32(0x3f80_0000, 0xbf80_0000, rm).value, rd_zero << 31);
            assert_eq!(sub_f32(0x3f80_0000, 0x3f80_0000, rm).value, rd_zero << 31);
            assert_eq!(add_f32(0x8000_0000, 0x8000_0000, rm).value, 0x8000_0000);
            assert_eq!(sub_f32(0x0000_0000, 0x0000_0000, rm).value, rd_zero << 31);
            assert_eq!(sub_f32(0x8000_0000, 0x8000_0000, rm).value, rd_zero << 31);
            assert_eq!(sub_f32(0x0000_0000, 0x8000_0000, rm).value, 0x0000_0000);
            assert_eq!(sub_f32(0x8000_0000, 0x0000_0000, rm).value, 0x8000_0000);
            assert_eq!(add_f32(0x0000_0000, 0x0000_0000, rm).value, 0x0000_0000);
        }

        // Exact tie at 1.0: 1 + 2^-24 is halfway between 1 and 1 + 2^-23.
        let tie_a = 0x3f80_0000;
        let tie_b = 0x3380_0000; // 2^-24
        assert_eq!(add_f32(tie_a, tie_b, RM_RNE), Fp::new(0x3f80_0000, NX));
        assert_eq!(add_f32(tie_a, tie_b, RM_RTZ), Fp::new(0x3f80_0000, NX));
        assert_eq!(add_f32(tie_a, tie_b, RM_RDN), Fp::new(0x3f80_0000, NX));
        assert_eq!(add_f32(tie_a, tie_b, RM_RUP), Fp::new(0x3f80_0001, NX));
        assert_eq!(add_f32(tie_a, tie_b, RM_RMM), Fp::new(0x3f80_0001, NX));
        // Tie above an odd LSB rounds up to even under RNE.
        let odd = 0x3f80_0001; // 1 + 2^-23
        assert_eq!(add_f32(odd, tie_b, RM_RNE), Fp::new(0x3f80_0002, NX));
        assert_eq!(add_f32(odd, tie_b, RM_RMM), Fp::new(0x3f80_0002, NX));
        assert_eq!(add_f32(odd, tie_b, RM_RTZ), Fp::new(0x3f80_0001, NX));
        assert_eq!(add_f32(odd, tie_b, RM_RDN), Fp::new(0x3f80_0001, NX));

        // Underflow, tininess after rounding. (1 - 2^-24) * 2^-126 is exactly
        // halfway between the largest subnormal and the minimum normal.
        let tiny_tie = Fp::new(0x0080_0000, NX | UF);
        assert_eq!(mul_f32(0x3f7f_ffff, 0x0080_0000, RM_RNE), tiny_tie);
        assert_eq!(mul_f32(0x3f7f_ffff, 0x0080_0000, RM_RMM), tiny_tie);
        assert_eq!(mul_f32(0x3f7f_ffff, 0x0080_0000, RM_RUP), tiny_tie);
        assert_eq!(
            mul_f32(0x3f7f_ffff, 0x0080_0000, RM_RTZ),
            Fp::new(0x007f_ffff, NX | UF)
        );
        assert_eq!(
            mul_f32(0x3f7f_ffff, 0x0080_0000, RM_RDN),
            Fp::new(0x007f_ffff, NX | UF)
        );

        // Underflow to zero: 2^-150 is the exact midpoint between 0 and the
        // smallest subnormal.
        let tiny_zero = 0x0000_0001; // 2^-149
        let half = 0x3f00_0000; // 0.5
        assert_eq!(mul_f32(tiny_zero, half, RM_RNE), Fp::new(0, NX | UF));
        assert_eq!(mul_f32(tiny_zero, half, RM_RTZ), Fp::new(0, NX | UF));
        assert_eq!(mul_f32(tiny_zero, half, RM_RDN), Fp::new(0, NX | UF));
        assert_eq!(mul_f32(tiny_zero, half, RM_RUP), Fp::new(1, NX | UF));
        assert_eq!(mul_f32(tiny_zero, half, RM_RMM), Fp::new(1, NX | UF));
        // Negative tiny rounds to -0 or -minsubnormal.
        assert_eq!(
            mul_f32(0x8000_0001, half, RM_RNE),
            Fp::new(0x8000_0000, NX | UF)
        );
        assert_eq!(
            mul_f32(0x8000_0001, half, RM_RDN),
            Fp::new(0x8000_0001, NX | UF)
        );
        assert_eq!(
            mul_f32(0x8000_0001, half, RM_RUP),
            Fp::new(0x8000_0000, NX | UF)
        );

        // Exact subnormal result raises no flags.
        assert_eq!(mul_f32(0x0080_0000, half, RM_RNE), Fp::new(0x0040_0000, 0));
        assert_eq!(
            mul_f32(0x0000_0001, 0x3f80_0000, RM_RNE),
            Fp::new(0x0000_0001, 0)
        );
        // max subnormal + minsubnormal = min normal, exact.
        assert_eq!(
            add_f32(0x007f_ffff, 0x0000_0001, RM_RNE),
            Fp::new(0x0080_0000, 0)
        );

        // Overflow boundary: maxfinite + 0.25 ulp is maxfinite with NX only
        // under RNE/RTZ; RUP overflows. maxfinite + 0.5 ulp is an RNE tie that
        // rounds to infinity.
        let maxf = 0x7f7f_ffff;
        let q_ulp = 0x7280_0000; // 2^102 = 0.25 ulp at maxfinite
        let h_ulp = 0x7300_0000; // 2^103 = 0.5 ulp
        assert_eq!(add_f32(maxf, q_ulp, RM_RNE), Fp::new(maxf, NX));
        assert_eq!(add_f32(maxf, q_ulp, RM_RTZ), Fp::new(maxf, NX));
        assert_eq!(add_f32(maxf, q_ulp, RM_RMM), Fp::new(maxf, NX));
        assert_eq!(add_f32(maxf, q_ulp, RM_RDN), Fp::new(maxf, NX));
        assert_eq!(add_f32(maxf, q_ulp, RM_RUP), Fp::new(0x7f80_0000, OF | NX));
        assert_eq!(add_f32(maxf, h_ulp, RM_RNE), Fp::new(0x7f80_0000, OF | NX));
        assert_eq!(add_f32(maxf, h_ulp, RM_RMM), Fp::new(0x7f80_0000, OF | NX));
        assert_eq!(add_f32(maxf, h_ulp, RM_RUP), Fp::new(0x7f80_0000, OF | NX));
        assert_eq!(add_f32(maxf, h_ulp, RM_RTZ), Fp::new(maxf, NX));
        assert_eq!(add_f32(maxf, h_ulp, RM_RDN), Fp::new(maxf, NX));
        assert_eq!(add_f32(maxf, maxf, RM_RNE), Fp::new(0x7f80_0000, OF | NX));
        assert_eq!(add_f32(maxf, maxf, RM_RTZ), Fp::new(maxf, OF | NX));
        assert_eq!(add_f32(maxf, maxf, RM_RUP), Fp::new(0x7f80_0000, OF | NX));
        // Negative overflow picks the directed infinity correctly.
        assert_eq!(
            add_f32(0xff7f_ffff, 0xf300_0000, RM_RDN),
            Fp::new(0xff80_0000, OF | NX)
        );
        assert_eq!(
            add_f32(0xff7f_0000, 0xff7f_0000, RM_RUP),
            Fp::new(0xff7f_ffff, OF | NX)
        );
        // Exact 2^128 overflows even under RTZ (unbounded rounded result 2^128).
        assert_eq!(
            mul_f32(0x7f00_0000, 0x4000_0000, RM_RTZ),
            Fp::new(maxf, OF | NX)
        );
        assert_eq!(
            mul_f32(0x7f00_0000, 0x4000_0000, RM_RNE),
            Fp::new(0x7f80_0000, OF | NX)
        );

        // Basic mul/div/sqrt results and rounding modes.
        assert_eq!(
            mul_f32(0x4000_0000, 0x4040_0000, RM_RNE),
            Fp::new(0x40c0_0000, 0)
        ); // 2*3=6
        assert_eq!(
            div_f32(0x3f80_0000, 0x4040_0000, RM_RNE),
            Fp::new(0x3eaaaaab, NX)
        );
        assert_eq!(
            div_f32(0x3f80_0000, 0x4040_0000, RM_RTZ),
            Fp::new(0x3eaaaaaa, NX)
        );
        assert_eq!(
            div_f32(0x3f80_0000, 0x4040_0000, RM_RDN),
            Fp::new(0x3eaaaaaa, NX)
        );
        assert_eq!(
            div_f32(0x3f80_0000, 0x4040_0000, RM_RUP),
            Fp::new(0x3eaaaaab, NX)
        );
        assert_eq!(
            div_f32(0x3f80_0000, 0x4040_0000, RM_RMM),
            Fp::new(0x3eaaaaab, NX)
        );
        assert_eq!(sqrt_f32(0x4080_0000, RM_RNE), Fp::new(0x4000_0000, 0)); // sqrt(4)=2
        assert_eq!(sqrt_f32(0x4000_0000, RM_RNE), Fp::new(0x3fb504f3, NX)); // sqrt(2)
        assert_eq!(sqrt_f32(0x4000_0000, RM_RTZ), Fp::new(0x3fb504f3, NX));
        assert_eq!(sqrt_f32(0x4000_0000, RM_RDN), Fp::new(0x3fb504f3, NX));
        assert_eq!(sqrt_f32(0x4000_0000, RM_RUP), Fp::new(0x3fb504f4, NX));
        assert_eq!(sqrt_f32(0x4000_0000, RM_RMM), Fp::new(0x3fb504f3, NX));
    }

    #[test]
    fn f64_rounding_vectors() {
        // Underflow at 2^-1022 - 2^-1075, produced exactly by
        // (1 - 2^-53) * 2^-1022.
        let tiny_tie = Fp::new(0x0010_0000_0000_0000, NX | UF);
        assert_eq!(
            mul_f64(0x3fef_ffff_ffff_ffff, 0x0010_0000_0000_0000, RM_RNE),
            tiny_tie
        );
        assert_eq!(
            mul_f64(0x3fef_ffff_ffff_ffff, 0x0010_0000_0000_0000, RM_RMM),
            tiny_tie
        );
        assert_eq!(
            mul_f64(0x3fef_ffff_ffff_ffff, 0x0010_0000_0000_0000, RM_RUP),
            tiny_tie
        );
        assert_eq!(
            mul_f64(0x3fef_ffff_ffff_ffff, 0x0010_0000_0000_0000, RM_RTZ),
            Fp::new(0x000f_ffff_ffff_ffff, NX | UF)
        );
        assert_eq!(
            mul_f64(0x3fef_ffff_ffff_ffff, 0x0010_0000_0000_0000, RM_RDN),
            Fp::new(0x000f_ffff_ffff_ffff, NX | UF)
        );
        // 1 + 2^-53 tie at 1.0.
        let tie = 0x3ca0_0000_0000_0000; // 2^-53
        assert_eq!(
            add_f64(0x3ff0_0000_0000_0000, tie, RM_RNE),
            Fp::new(0x3ff0_0000_0000_0000, NX)
        );
        assert_eq!(
            add_f64(0x3ff0_0000_0000_0000, tie, RM_RUP),
            Fp::new(0x3ff0_0000_0000_0001, NX)
        );
        assert_eq!(
            add_f64(0x3ff0_0000_0000_0000, tie, RM_RMM),
            Fp::new(0x3ff0_0000_0000_0001, NX)
        );
        assert_eq!(
            add_f64(0x3ff0_0000_0000_0001, tie, RM_RNE),
            Fp::new(0x3ff0_0000_0000_0002, NX)
        );
        // Basic f64 div/sqrt.
        assert_eq!(
            div_f64(0x3ff0_0000_0000_0000, 0x4008_0000_0000_0000, RM_RNE),
            Fp::new(0x3fd5_5555_5555_5555, NX)
        );
        assert_eq!(
            sqrt_f64(0x4000_0000_0000_0000, RM_RNE),
            Fp::new(0x3ff6_a09e_667f_3bcd, NX)
        );
        // sqrt(2) lies below 0x...bcd, so RUP leaves it at ...bcd while
        // RDN/RTZ round down to ...bcc.
        assert_eq!(
            sqrt_f64(0x4000_0000_0000_0000, RM_RUP),
            Fp::new(0x3ff6_a09e_667f_3bcd, NX)
        );
        assert_eq!(
            sqrt_f64(0x4000_0000_0000_0000, RM_RDN),
            Fp::new(0x3ff6_a09e_667f_3bcc, NX)
        );
        assert_eq!(
            sqrt_f64(0x4000_0000_0000_0000, RM_RTZ),
            Fp::new(0x3ff6_a09e_667f_3bcc, NX)
        );
        // f64 maxfinite overflow boundaries.
        let maxf = 0x7fef_ffff_ffff_ffff;
        let q_ulp = 0x7c80_0000_0000_0000; // 2^969 = 0.25 ulp at 2^1023
        let h_ulp = 0x7c90_0000_0000_0000; // 2^970 = 0.5 ulp
        assert_eq!(add_f64(maxf, q_ulp, RM_RNE), Fp::new(maxf, NX));
        assert_eq!(
            add_f64(maxf, h_ulp, RM_RNE),
            Fp::new(0x7ff0_0000_0000_0000, OF | NX)
        );
        assert_eq!(add_f64(maxf, h_ulp, RM_RTZ), Fp::new(maxf, NX));
    }

    #[test]
    fn fma_vectors() {
        // (1 + 2^-23)^2 - 1 = 2^-22 + 2^-46, an exact tie at 2^-22.
        let a = 0x3f80_0001;
        let c = 0xbf80_0000;
        assert_eq!(fma_f32(a, a, c, RM_RNE), Fp::new(0x3480_0000, NX));
        assert_eq!(fma_f32(a, a, c, RM_RMM), Fp::new(0x3480_0001, NX));
        assert_eq!(fma_f32(a, a, c, RM_RUP), Fp::new(0x3480_0001, NX));
        assert_eq!(fma_f32(a, a, c, RM_RDN), Fp::new(0x3480_0000, NX));
        assert_eq!(fma_f32(a, a, c, RM_RTZ), Fp::new(0x3480_0000, NX));
        // Deep cancellation leaves an exact power of two:
        // (1 - 2^-24)^2 - (1 - 2^-23) = 2^-48.
        assert_eq!(
            fma_f32(0x3f7f_ffff, 0x3f7f_ffff, 0xbf7f_fffe, RM_RNE),
            Fp::new(0x2780_0000, 0) // 2^-48
        );
        // Zero signs and cancellation-to-zero.
        for &rm in &[RM_RNE, RM_RTZ, RM_RDN, RM_RUP, RM_RMM] {
            let rd = (rm == RM_RDN) as u32;
            assert_eq!(
                fma_f32(0x3f80_0000, 0x3f80_0000, 0xbf80_0000, rm).value,
                rd << 31
            );
            assert_eq!(
                fma_f32(0x0000_0000, 0x0000_0000, 0x8000_0000, rm).value,
                rd << 31
            );
            assert_eq!(
                fma_f32(0x8000_0000, 0x0000_0000, 0x0000_0000, rm).value,
                rd << 31
            );
            assert_eq!(
                fma_f32(0x8000_0000, 0x0000_0000, 0x8000_0000, rm).value,
                0x8000_0000
            );
        }
        // 0*inf is invalid even with a quiet NaN addend (RISC-V requirement).
        assert_eq!(
            fma_f32(0x0000_0000, 0x7f80_0000, 0x7fc0_0000, RM_RNE),
            Fp::new(QN32, NV)
        );
        assert_eq!(
            fma_f32(0x7f80_0000, 0x0000_0000, 0x7fc1_2345, RM_RNE),
            Fp::new(QN32, NV)
        );
        assert_eq!(
            fma_f32(0x7f80_0000, 0x0000_0000, 0x3f80_0000, RM_RNE),
            Fp::new(QN32, NV)
        );
        assert_eq!(
            fma_f32(0x7f80_0000, 0x3f80_0000, 0xff80_0000, RM_RNE),
            Fp::new(QN32, NV)
        );
        assert_eq!(
            fma_f32(0x7f80_0000, 0x3f80_0000, 0x7f80_0000, RM_RNE),
            Fp::new(0x7f80_0000, 0)
        );
        // Product-dominant tiny addend (subtraction borrow), f32.
        assert_eq!(
            fma_f32(0x3f80_0000, 0x3f80_0000, 0x8000_0001, RM_RNE),
            Fp::new(0x3f80_0000, NX)
        );
        assert_eq!(
            fma_f32(0x3f80_0000, 0x3f80_0000, 0x8000_0001, RM_RDN),
            Fp::new(0x3f7f_ffff, NX)
        );
        assert_eq!(
            fma_f32(0x3f80_0000, 0x3f80_0000, 0x8000_0001, RM_RTZ),
            Fp::new(0x3f7f_ffff, NX)
        );
        assert_eq!(
            fma_f32(0x3f80_0000, 0x3f80_0000, 0x8000_0001, RM_RUP),
            Fp::new(0x3f80_0000, NX)
        );
        // Addend-dominant tiny product with a borrow below the addend LSB.
        assert_eq!(
            fma_f32(0x3f80_0000, 0x3f80_0000, 0xff7f_ffff, RM_RNE),
            Fp::new(0xff7f_ffff, NX)
        );
        assert_eq!(
            fma_f32(0x3f80_0000, 0x3f80_0000, 0xff7f_ffff, RM_RTZ),
            Fp::new(0xff7f_fffe, NX)
        );
        assert_eq!(
            fma_f32(0x3f80_0000, 0x3f80_0000, 0xff7f_ffff, RM_RDN),
            Fp::new(0xff7f_ffff, NX)
        );
        assert_eq!(
            fma_f32(0x3f80_0000, 0x3f80_0000, 0xff7f_ffff, RM_RUP),
            Fp::new(0xff7f_fffe, NX)
        );
        assert_eq!(
            fma_f32(0x3f80_0000, 0x3f80_0000, 0xff7f_ffff, RM_RMM),
            Fp::new(0xff7f_ffff, NX)
        );
        // FMA overflow boundary behaves like the correctly rounded exact sum.
        assert_eq!(
            fma_f32(0x7f7f_ffff, 0x3f80_0000, 0x7300_0000, RM_RNE),
            Fp::new(0x7f80_0000, OF | NX)
        );
        assert_eq!(
            fma_f32(0x7f7f_ffff, 0x3f80_0000, 0x7280_0000, RM_RNE),
            Fp::new(0x7f7f_ffff, NX)
        );
        // f64 FMA deep cancellation / exactness.
        let a64 = 0x3ff0_0000_0000_0001u64; // 1 + 2^-52
        assert_eq!(
            fma_f64(a64, a64, 0xbff0_0000_0000_0002u64, RM_RNE),
            Fp::new(0x3970_0000_0000_0000, 0) // 2^-104
        );
        // f64 tie: (1 + 2^-52)^2 - 1 = 2^-51 + 2^-104, an exact tie at 2^-51.
        assert_eq!(
            fma_f64(a64, a64, 0xbff0_0000_0000_0000u64, RM_RNE),
            Fp::new(0x3cc0_0000_0000_0000, NX)
        );
        assert_eq!(
            fma_f64(a64, a64, 0xbff0_0000_0000_0000u64, RM_RMM),
            Fp::new(0x3cc0_0000_0000_0001, NX)
        );
        assert_eq!(
            fma_f64(a64, a64, 0xbff0_0000_0000_0000u64, RM_RTZ),
            Fp::new(0x3cc0_0000_0000_0000, NX)
        );

        // The product is formed exactly, even when it lies far outside the
        // destination exponent range; cancellation with the addend recovers
        // an exactly representable result with no flags.
        assert_eq!(
            fma_f32(0x7f7f_ffff, 0x4000_0000, 0xff7f_ffff, RM_RNE),
            Fp::new(0x7f7f_ffff, 0)
        );
        assert_eq!(
            fma_f32(0x7f00_0000, 0x4000_0000, 0xff7f_ffff, RM_RNE),
            Fp::new(0x7380_0000, 0) // 2^128 - maxfinite = 2^104
        );
        // 2^1023 * 2 - maxfinite = 2^971 in binary64.
        assert_eq!(
            fma_f64(
                0x7fe0_0000_0000_0000,
                0x4000_0000_0000_0000,
                0xffef_ffff_ffff_ffff,
                RM_RNE
            ),
            Fp::new(0x7ca0_0000_0000_0000, 0)
        );

        // Addend-dominant tiny product: 1 +/- epsilon.
        let min_norm = 0x0080_0000u32;
        let one = 0x3f80_0000u32;
        assert_eq!(fma_f32(one, one, 0x8080_0000, RM_RNE), Fp::new(one, NX));
        assert_eq!(
            fma_f32(one, one, 0x8080_0000, RM_RDN),
            Fp::new(0x3f7f_ffff, NX)
        );
        assert_eq!(
            fma_f32(one, one, 0x8080_0000, RM_RTZ),
            Fp::new(0x3f7f_ffff, NX)
        );
        assert_eq!(fma_f32(one, one, 0x8080_0000, RM_RUP), Fp::new(one, NX));
        assert_eq!(
            fma_f32(one, one, min_norm, RM_RUP),
            Fp::new(0x3f80_0001, NX)
        );
        assert_eq!(fma_f32(min_norm, min_norm, one, RM_RNE), Fp::new(one, NX));
        assert_eq!(
            fma_f32(min_norm, min_norm, one, RM_RUP),
            Fp::new(0x3f80_0001, NX)
        );
        // Negative tiny product with addend 1: 1 - epsilon.
        assert_eq!(
            fma_f32(0x8080_0000, min_norm, one, RM_RNE),
            Fp::new(one, NX)
        );
        assert_eq!(
            fma_f32(0x8080_0000, min_norm, one, RM_RDN),
            Fp::new(0x3f7f_ffff, NX)
        );
        assert_eq!(
            fma_f32(0x8080_0000, min_norm, one, RM_RTZ),
            Fp::new(0x3f7f_ffff, NX)
        );
        assert_eq!(
            fma_f32(0x8080_0000, min_norm, one, RM_RUP),
            Fp::new(one, NX)
        );

        // Tiny (unrepresentable) product exactly combined with a subnormal
        // addend: 2^-150 + 2^-149 = 1.5 * 2^-149, a tie at the subnormal grid.
        let min_sub = 0x0000_0001u32;
        let half = 0x3f00_0000u32;
        assert_eq!(fma_f32(min_sub, half, min_sub, RM_RNE), Fp::new(2, NX | UF));
        assert_eq!(fma_f32(min_sub, half, min_sub, RM_RMM), Fp::new(2, NX | UF));
        assert_eq!(fma_f32(min_sub, half, min_sub, RM_RUP), Fp::new(2, NX | UF));
        assert_eq!(fma_f32(min_sub, half, min_sub, RM_RTZ), Fp::new(1, NX | UF));
        assert_eq!(fma_f32(min_sub, half, min_sub, RM_RDN), Fp::new(1, NX | UF));
        assert_eq!(fma_f32(min_sub, half, 0, RM_RNE), Fp::new(0, NX | UF));
        assert_eq!(fma_f32(min_sub, half, 0, RM_RUP), Fp::new(1, NX | UF));

        // (+0)*(+0) + (+0) is +0 in every mode, including RDN; both negative
        // terms give -0 even under RNE.
        for rm in [RM_RNE, RM_RTZ, RM_RDN, RM_RUP, RM_RMM] {
            assert_eq!(fma_f32(0, 0, 0, rm), Fp::new(0, 0));
            assert_eq!(
                fma_f32(0x8000_0000, 0, 0x8000_0000, rm),
                Fp::new(0x8000_0000, 0)
            );
            assert_eq!(fma_f32(0x8000_0000, 0x8000_0000, 0, rm), Fp::new(0, 0));
            assert_eq!(
                fma_f32(0, one, 0x8000_0000, rm).value,
                (rm == RM_RDN) as u32 * 0x8000_0000
            );
            assert_eq!(
                fma_f32(0x8000_0000, one, 0, rm).value,
                (rm == RM_RDN) as u32 * 0x8000_0000
            );
            assert_eq!(
                fma_f32(0x8000_0000, one, 0x8000_0000, rm),
                Fp::new(0x8000_0000, 0)
            );
        }
    }

    // -----------------------------------------------------------------------
    // Randomized RNE cross-checks against the host (test-only oracle)
    // -----------------------------------------------------------------------

    // 500k paired vectors per format (five arithmetic operations each) plus
    // 400k FMA triples and 200k conversion vectors per run.  Together with the
    // directed/QEMU corpus this exercises millions of random bit patterns.
    const RANDOM_PAIRS: usize = 500_000;
    const RANDOM_FMA: usize = 400_000;
    const RANDOM_CONV: usize = 200_000;

    #[test]
    fn random_rne_f32_arith_against_host() {
        let mut rng = Rng::new(0x1234_5678_9abc_def1);
        for _ in 0..RANDOM_PAIRS {
            let a = f32_bits(&mut rng);
            let b = if rng.chance(4) {
                near_f32(&mut rng, a)
            } else {
                f32_bits(&mut rng)
            };
            let fa = f32::from_bits(a);
            let fb = f32::from_bits(b);
            let ctx = format!("f32 a={:#010x} b={:#010x}", a, b);
            check_host_f32(add_f32(a, b, RM_RNE), fa + fb, &ctx);
            check_host_f32(sub_f32(a, b, RM_RNE), fa - fb, &ctx);
            check_host_f32(mul_f32(a, b, RM_RNE), fa * fb, &ctx);
            check_host_f32(div_f32(a, b, RM_RNE), fa / fb, &ctx);
            check_host_f32(sqrt_f32(a, RM_RNE), fa.sqrt(), &ctx);
        }
    }

    #[test]
    fn random_rne_f64_arith_against_host() {
        let mut rng = Rng::new(0xfeed_face_cafe_beef);
        for _ in 0..RANDOM_PAIRS {
            let a = f64_bits(&mut rng);
            let b = if rng.chance(4) {
                near_f64(&mut rng, a)
            } else {
                f64_bits(&mut rng)
            };
            let fa = f64::from_bits(a);
            let fb = f64::from_bits(b);
            let ctx = format!("f64 a={:#018x} b={:#018x}", a, b);
            check_host_f64(add_f64(a, b, RM_RNE), fa + fb, &ctx);
            check_host_f64(sub_f64(a, b, RM_RNE), fa - fb, &ctx);
            check_host_f64(mul_f64(a, b, RM_RNE), fa * fb, &ctx);
            check_host_f64(div_f64(a, b, RM_RNE), fa / fb, &ctx);
            check_host_f64(sqrt_f64(a, RM_RNE), fa.sqrt(), &ctx);
        }
    }

    #[test]
    fn random_rne_fma_against_host() {
        let mut rng = Rng::new(0x0f0f_1e1e_2d2d_3c3c);
        for _ in 0..RANDOM_FMA {
            let a = f32_bits(&mut rng);
            let b = if rng.chance(4) {
                near_f32(&mut rng, a)
            } else {
                f32_bits(&mut rng)
            };
            let c = if rng.chance(3) {
                near_f32(&mut rng, a)
            } else {
                f32_bits(&mut rng)
            };
            let fa = f32::from_bits(a);
            let fb = f32::from_bits(b);
            let fc = f32::from_bits(c);
            let ctx = format!("f32 fma a={:#010x} b={:#010x} c={:#010x}", a, b, c);
            check_host_f32(fma_f32(a, b, c, RM_RNE), fa.mul_add(fb, fc), &ctx);
        }
        let mut rng = Rng::new(0xa5a5_5a5a_1234_4321);
        for _ in 0..RANDOM_FMA {
            let a = f64_bits(&mut rng);
            let b = if rng.chance(4) {
                near_f64(&mut rng, a)
            } else {
                f64_bits(&mut rng)
            };
            let c = if rng.chance(3) {
                near_f64(&mut rng, a)
            } else {
                f64_bits(&mut rng)
            };
            let fa = f64::from_bits(a);
            let fb = f64::from_bits(b);
            let fc = f64::from_bits(c);
            let ctx = format!("f64 fma a={:#018x} b={:#018x} c={:#018x}", a, b, c);
            check_host_f64(fma_f64(a, b, c, RM_RNE), fa.mul_add(fb, fc), &ctx);
        }
    }

    #[test]
    fn random_rne_f64_to_f32_against_host() {
        let mut rng = Rng::new(0x3141_5926_5358_9793);
        for _ in 0..RANDOM_PAIRS {
            let a = f64_bits(&mut rng);
            let host = f64::from_bits(a) as f32;
            let ours = f64_to_f32(a, RM_RNE);
            if host.is_nan() {
                assert_eq!(ours.value, QN32, "f64->f32 a={:#018x}", a);
            } else {
                assert_eq!(ours.value, host.to_bits(), "f64->f32 a={:#018x}", a);
            }
            let a32 = rng.next_u32();
            let host64 = f32::from_bits(a32) as f64;
            let ours64 = f32_to_f64(a32);
            if host64.is_nan() {
                assert_eq!(ours64.value, QN64, "f32->f64 a={:#010x}", a32);
            } else {
                assert_eq!(ours64.value, host64.to_bits(), "f32->f64 a={:#010x}", a32);
            }
        }
    }

    #[test]
    fn random_rne_int_to_float_against_host() {
        let mut rng = Rng::new(0x2718_2818_2845_9045);
        for _ in 0..RANDOM_CONV {
            let x = rng.next_u64();
            let i32v = x as i32;
            let u32v = x as u32;
            let i64v = x as i64;
            assert_eq!(i32_to_f32(i32v, RM_RNE).value, (i32v as f32).to_bits());
            assert_eq!(u32_to_f32(u32v, RM_RNE).value, (u32v as f32).to_bits());
            assert_eq!(i64_to_f32(i64v, RM_RNE).value, (i64v as f32).to_bits());
            assert_eq!(u64_to_f32(x, RM_RNE).value, (x as f32).to_bits());
            assert_eq!(i32_to_f64(i32v, RM_RNE).value, (i32v as f64).to_bits());
            assert_eq!(u32_to_f64(u32v, RM_RNE).value, (u32v as f64).to_bits());
            assert_eq!(i64_to_f64(i64v, RM_RNE).value, (i64v as f64).to_bits());
            assert_eq!(u64_to_f64(x, RM_RNE).value, (x as f64).to_bits());
        }
        // Full boundary sweep of small values catches ties around 2^24/2^53.
        for x in 0u64..4096 {
            let i = x as i64 - 2048;
            assert_eq!(i64_to_f32(i, RM_RNE).value, (i as f32).to_bits());
            assert_eq!(i64_to_f64(i, RM_RNE).value, (i as f64).to_bits());
        }
    }

    #[test]
    fn random_rne_float_to_int_against_host() {
        // Rust's casts truncate; round_ties_even first gives the RNE integer
        // before saturating.  RISC-V returns the same saturated value, except
        // NaN saturates to the maximum for both signed and unsigned targets.
        let mut rng = Rng::new(0x1618_0339_8874_9895);
        for _ in 0..RANDOM_CONV {
            let a32 = f32_bits(&mut rng);
            let a64 = f64_bits(&mut rng);
            let c32 = f32::from_bits(a32);
            let c64 = f64::from_bits(a64);
            let c32r = c32.round_ties_even();
            let c64r = c64.round_ties_even();

            let want_i32 = if c32.is_nan() { i32::MAX } else { c32r as i32 };
            let want_u32 = if c32.is_nan() { u32::MAX } else { c32r as u32 };
            let want_i64 = if c32.is_nan() { i64::MAX } else { c32r as i64 };
            let want_u64 = if c32.is_nan() { u64::MAX } else { c32r as u64 };
            assert_eq!(f32_to_i32(a32, RM_RNE).value, want_i32, "a32={:#010x}", a32);
            assert_eq!(f32_to_u32(a32, RM_RNE).value, want_u32, "a32={:#010x}", a32);
            assert_eq!(f32_to_i64(a32, RM_RNE).value, want_i64, "a32={:#010x}", a32);
            assert_eq!(f32_to_u64(a32, RM_RNE).value, want_u64, "a32={:#010x}", a32);

            let want_i32 = if c64.is_nan() { i32::MAX } else { c64r as i32 };
            let want_u32 = if c64.is_nan() { u32::MAX } else { c64r as u32 };
            let want_i64 = if c64.is_nan() { i64::MAX } else { c64r as i64 };
            let want_u64 = if c64.is_nan() { u64::MAX } else { c64r as u64 };
            assert_eq!(f64_to_i32(a64, RM_RNE).value, want_i32, "a64={:#018x}", a64);
            assert_eq!(f64_to_u32(a64, RM_RNE).value, want_u32, "a64={:#018x}", a64);
            assert_eq!(f64_to_i64(a64, RM_RNE).value, want_i64, "a64={:#018x}", a64);
            assert_eq!(f64_to_u64(a64, RM_RNE).value, want_u64, "a64={:#018x}", a64);
        }
    }

    #[test]
    fn random_rm_reserved_fallbacks_are_panic_free() {
        // Reserved rm bytes must not panic; they behave as RNE.
        let mut rng = Rng::new(0xdead_beef_0bad_f00d);
        for _ in 0..2000 {
            let a = rng.next_u32();
            let b = rng.next_u32();
            let c = rng.next_u32();
            for rm in [5u8, 6, 7, 200, 255] {
                let x = add_f32(a, b, rm);
                assert_eq!(x, add_f32(a, b, RM_RNE));
                let x = fma_f32(a, b, c, rm);
                assert_eq!(x, fma_f32(a, b, c, RM_RNE));
                let x = f64_to_f32((a as u64) | ((b as u64) << 32), rm);
                assert_eq!(x.flags & !(NX | DZ | OF | UF | NV), 0);
            }
        }
    }

    // -----------------------------------------------------------------------
    // Min/max, comparisons, classification
    // -----------------------------------------------------------------------

    #[test]
    fn min_max_vectors() {
        // Signed-zero ordering is special to FMIN/FMAX: -0 < +0.
        assert_eq!(min_f32(0x8000_0000, 0x0000_0000), Fp::new(0x8000_0000, 0));
        assert_eq!(min_f32(0x0000_0000, 0x8000_0000), Fp::new(0x8000_0000, 0));
        assert_eq!(max_f32(0x8000_0000, 0x0000_0000), Fp::new(0x0000_0000, 0));
        assert_eq!(max_f32(0x0000_0000, 0x8000_0000), Fp::new(0x0000_0000, 0));
        assert_eq!(min_f32(0x8000_0000, 0x8000_0000), Fp::new(0x8000_0000, 0));
        assert_eq!(max_f32(0x0000_0000, 0x0000_0000), Fp::new(0x0000_0000, 0));

        // Numeric ordering.
        assert_eq!(min_f32(0x3f80_0000, 0x4000_0000), Fp::new(0x3f80_0000, 0));
        assert_eq!(max_f32(0x3f80_0000, 0x4000_0000), Fp::new(0x4000_0000, 0));
        assert_eq!(min_f32(0xbf80_0000, 0xc000_0000), Fp::new(0xc000_0000, 0));
        assert_eq!(max_f32(0xbf80_0000, 0xc000_0000), Fp::new(0xbf80_0000, 0));
        assert_eq!(min_f32(0xff80_0000, 0x7f7f_ffff), Fp::new(0xff80_0000, 0));
        assert_eq!(max_f32(0x7f80_0000, 0xff80_0000), Fp::new(0x7f80_0000, 0));
        assert_eq!(min_f32(0x7f80_0000, 0x7f80_0000), Fp::new(0x7f80_0000, 0));

        // NaN behavior: one qNaN is ignored, sNaN raises NV, two NaNs are
        // canonical, and the non-NaN operand is returned bit-exactly.
        assert_eq!(min_f32(0x3f80_0000, QN32), Fp::new(0x3f80_0000, 0));
        assert_eq!(min_f32(QN32, 0x3f80_0000), Fp::new(0x3f80_0000, 0));
        assert_eq!(max_f32(0x3f80_0000, QN32), Fp::new(0x3f80_0000, 0));
        assert_eq!(max_f32(QN32, 0x3f80_0000), Fp::new(0x3f80_0000, 0));
        assert_eq!(min_f32(0x3f80_0000, SN32), Fp::new(0x3f80_0000, NV));
        assert_eq!(min_f32(SN32, 0x3f80_0000), Fp::new(0x3f80_0000, NV));
        assert_eq!(max_f32(0x3f80_0000, SN32), Fp::new(0x3f80_0000, NV));
        assert_eq!(min_f32(SN32, 0x8000_0000), Fp::new(0x8000_0000, NV));
        assert_eq!(min_f32(0x8000_0000, SN32), Fp::new(0x8000_0000, NV));
        assert_eq!(min_f32(QN32, QN32), Fp::new(QN32, 0));
        assert_eq!(min_f32(SN32, QN32), Fp::new(QN32, NV));
        assert_eq!(max_f32(QN32, SN32), Fp::new(QN32, NV));
        assert_eq!(max_f32(SN32, 0x8000_0000), Fp::new(0x8000_0000, NV));

        // Binary64 versions.
        assert_eq!(
            min_f64(0x8000_0000_0000_0000, 0),
            Fp::new(0x8000_0000_0000_0000, 0)
        );
        assert_eq!(max_f64(0x8000_0000_0000_0000, 0), Fp::new(0, 0));
        assert_eq!(
            min_f64(0x3ff0_0000_0000_0000, 0x4000_0000_0000_0000),
            Fp::new(0x3ff0_0000_0000_0000, 0)
        );
        assert_eq!(
            max_f64(0x3ff0_0000_0000_0000, 0x4000_0000_0000_0000),
            Fp::new(0x4000_0000_0000_0000, 0)
        );
        assert_eq!(
            min_f64(0x3ff0_0000_0000_0000, QN64),
            Fp::new(0x3ff0_0000_0000_0000, 0)
        );
        assert_eq!(
            min_f64(SN64, 0x3ff0_0000_0000_0000),
            Fp::new(0x3ff0_0000_0000_0000, NV)
        );
        assert_eq!(max_f64(QN64, SN64), Fp::new(QN64, NV));
        assert_eq!(
            max_f64(SN64, 0x8000_0000_0000_0000),
            Fp::new(0x8000_0000_0000_0000, NV)
        );
    }

    #[test]
    fn compare_vectors() {
        // FEQ: quiet comparison, true for +0 == -0, NV only for sNaN.
        assert_eq!(eq_f32(0x3f80_0000, 0x3f80_0000), Fp::new(true, 0));
        assert_eq!(eq_f32(0x3f80_0000, 0x4000_0000), Fp::new(false, 0));
        assert_eq!(eq_f32(0x0000_0000, 0x8000_0000), Fp::new(true, 0));
        assert_eq!(eq_f32(0x7f80_0000, 0x7f80_0000), Fp::new(true, 0));
        assert_eq!(eq_f32(0x7f80_0000, 0xff80_0000), Fp::new(false, 0));
        assert_eq!(eq_f32(0x3f80_0000, QN32), Fp::new(false, 0));
        assert_eq!(eq_f32(QN32, 0x3f80_0000), Fp::new(false, 0));
        assert_eq!(eq_f32(QN32, QN32), Fp::new(false, 0));
        assert_eq!(eq_f32(0x3f80_0000, SN32), Fp::new(false, NV));
        assert_eq!(eq_f32(SN32, 0x3f80_0000), Fp::new(false, NV));
        assert_eq!(eq_f32(SN32, QN32), Fp::new(false, NV));

        // FLT/FLE: signaling comparisons, false with NV for any NaN.
        assert_eq!(lt_f32(0x3f80_0000, 0x4000_0000), Fp::new(true, 0));
        assert_eq!(lt_f32(0x4000_0000, 0x3f80_0000), Fp::new(false, 0));
        assert_eq!(lt_f32(0x3f80_0000, 0x3f80_0000), Fp::new(false, 0));
        assert_eq!(lt_f32(0x8000_0000, 0x0000_0000), Fp::new(false, 0)); // -0 == +0
        assert_eq!(lt_f32(0x0000_0000, 0x8000_0000), Fp::new(false, 0));
        assert_eq!(lt_f32(0xbf80_0000, 0x0000_0000), Fp::new(true, 0));
        assert_eq!(lt_f32(0xbf80_0000, 0x8000_0000), Fp::new(true, 0));
        assert_eq!(lt_f32(0xff80_0000, 0xff7f_ffff), Fp::new(true, 0));
        assert_eq!(lt_f32(0x7f80_0000, 0x7f80_0000), Fp::new(false, 0));
        assert_eq!(lt_f32(0x3f80_0000, QN32), Fp::new(false, NV));
        assert_eq!(lt_f32(QN32, 0x3f80_0000), Fp::new(false, NV));
        assert_eq!(lt_f32(0x3f80_0000, SN32), Fp::new(false, NV));
        assert_eq!(le_f32(0x3f80_0000, 0x3f80_0000), Fp::new(true, 0));
        assert_eq!(le_f32(0x8000_0000, 0x0000_0000), Fp::new(true, 0));
        assert_eq!(le_f32(0x0000_0000, 0x8000_0000), Fp::new(true, 0));
        assert_eq!(le_f32(0x4000_0000, 0x3f80_0000), Fp::new(false, 0));
        assert_eq!(le_f32(0x7f80_0000, 0x7f80_0000), Fp::new(true, 0));
        assert_eq!(le_f32(QN32, 0x3f80_0000), Fp::new(false, NV));
        assert_eq!(le_f32(0x3f80_0000, QN32), Fp::new(false, NV));
        assert_eq!(le_f32(SN32, 0x3f80_0000), Fp::new(false, NV));

        // Binary64 subset.
        assert_eq!(
            eq_f64(0x0000_0000_0000_0000, 0x8000_0000_0000_0000),
            Fp::new(true, 0)
        );
        assert_eq!(eq_f64(0x3ff0_0000_0000_0000, QN64), Fp::new(false, 0));
        assert_eq!(eq_f64(SN64, 0x3ff0_0000_0000_0000), Fp::new(false, NV));
        assert_eq!(lt_f64(0x8000_0000_0000_0000, 0), Fp::new(false, 0));
        assert_eq!(lt_f64(0xbff0_0000_0000_0000, 0), Fp::new(true, 0));
        assert_eq!(lt_f64(0x3ff0_0000_0000_0000, QN64), Fp::new(false, NV));
        assert_eq!(le_f64(0x8000_0000_0000_0000, 0), Fp::new(true, 0));
        assert_eq!(
            le_f64(0x3ff0_0000_0000_0000, 0x3ff0_0000_0000_0000),
            Fp::new(true, 0)
        );
        assert_eq!(
            le_f64(0x4000_0000_0000_0000, 0x3ff0_0000_0000_0000),
            Fp::new(false, 0)
        );
        assert_eq!(
            le_f64(0x7ff0_0000_0000_0000, 0x7ff0_0000_0000_0000),
            Fp::new(true, 0)
        );
    }

    #[test]
    fn classify_vectors() {
        let f32_cases: &[(u32, u32)] = &[
            (0xff80_0000, 1 << 0), // -inf
            (0xbf80_0000, 1 << 1), // negative normal
            (0x8000_0001, 1 << 2), // negative subnormal
            (0x8000_0000, 1 << 3), // -0
            (0x0000_0000, 1 << 4), // +0
            (0x0000_0001, 1 << 5), // positive subnormal
            (0x3f80_0000, 1 << 6), // positive normal
            (0x7f80_0000, 1 << 7), // +inf
            (0x7f80_0001, 1 << 8), // sNaN
            (0xff80_0001, 1 << 8), // negative sNaN
            (0x7fc0_0000, 1 << 9), // qNaN
            (0x7fc1_2345, 1 << 9), // payload qNaN
            (0xffc0_0000, 1 << 9), // negative qNaN
        ];
        for &(bits, want) in f32_cases {
            let got = classify_f32(bits);
            assert_eq!(got, want, "classify_f32({:#010x})", bits);
            assert_eq!(got.count_ones(), 1);
        }
        let f64_cases: &[(u64, u32)] = &[
            (0xfff0_0000_0000_0000, 1 << 0),
            (0xbff0_0000_0000_0000, 1 << 1),
            (0x8000_0000_0000_0001, 1 << 2),
            (0x8000_0000_0000_0000, 1 << 3),
            (0x0000_0000_0000_0000, 1 << 4),
            (0x0000_0000_0000_0001, 1 << 5),
            (0x3ff0_0000_0000_0000, 1 << 6),
            (0x7ff0_0000_0000_0000, 1 << 7),
            (0x7ff0_0000_0000_0001, 1 << 8),
            (0xfff0_0000_0000_0001, 1 << 8),
            (0x7ff8_0000_0000_0000, 1 << 9),
            (0x7ff8_1234_5678_9abc, 1 << 9),
            (0xfff8_0000_0000_0000, 1 << 9),
        ];
        for &(bits, want) in f64_cases {
            let got = classify_f64(bits);
            assert_eq!(got, want, "classify_f64({:#018x})", bits);
            assert_eq!(got.count_ones(), 1);
        }
        // Every floating-point value classifies into exactly one class.
        let mut rng = Rng::new(0xc1a5_51f1_0000_0000);
        for _ in 0..20_000 {
            assert_eq!(classify_f32(rng.next_u32()).count_ones(), 1);
            assert_eq!(classify_f64(rng.next_u64()).count_ones(), 1);
        }
    }

    // -----------------------------------------------------------------------
    // Conversion vectors
    // -----------------------------------------------------------------------

    #[test]
    fn f32_to_f64_vectors() {
        assert_eq!(f32_to_f64(0x0000_0000), Fp::new(0x0000_0000_0000_0000, 0));
        assert_eq!(f32_to_f64(0x8000_0000), Fp::new(0x8000_0000_0000_0000, 0));
        assert_eq!(f32_to_f64(0x3f80_0000), Fp::new(0x3ff0_0000_0000_0000, 0));
        assert_eq!(f32_to_f64(0xbf80_0000), Fp::new(0xbff0_0000_0000_0000, 0));
        assert_eq!(f32_to_f64(0x3fc0_0000), Fp::new(0x3ff8_0000_0000_0000, 0));
        assert_eq!(f32_to_f64(0x0080_0000), Fp::new(0x3810_0000_0000_0000, 0));
        assert_eq!(f32_to_f64(0x0000_0001), Fp::new(0x36a0_0000_0000_0000, 0));
        assert_eq!(f32_to_f64(0x7f7f_ffff), Fp::new(0x47ef_ffff_e000_0000, 0));
        assert_eq!(f32_to_f64(0x7f80_0000), Fp::new(0x7ff0_0000_0000_0000, 0));
        assert_eq!(f32_to_f64(0xff80_0000), Fp::new(0xfff0_0000_0000_0000, 0));
        // NaNs: canonical result; NV only for signaling NaN.
        assert_eq!(f32_to_f64(0x7fc1_2345), Fp::new(QN64, 0));
        assert_eq!(f32_to_f64(0xffc0_0000), Fp::new(QN64, 0));
        assert_eq!(f32_to_f64(0x7f80_0001), Fp::new(QN64, NV));
        assert_eq!(f32_to_f64(0xff80_0001), Fp::new(QN64, NV));
    }

    #[test]
    fn f64_to_f32_vectors() {
        assert_eq!(f64_to_f32(0, RM_RNE), Fp::new(0, 0));
        assert_eq!(
            f64_to_f32(0x8000_0000_0000_0000, RM_RNE),
            Fp::new(0x8000_0000, 0)
        );
        assert_eq!(
            f64_to_f32(0x3ff0_0000_0000_0000, RM_RNE),
            Fp::new(0x3f80_0000, 0)
        );
        assert_eq!(
            f64_to_f32(0x3ff8_0000_0000_0000, RM_RNE),
            Fp::new(0x3fc0_0000, 0)
        );
        assert_eq!(
            f64_to_f32(0x3810_0000_0000_0000, RM_RNE),
            Fp::new(0x0080_0000, 0)
        );
        assert_eq!(
            f64_to_f32(0x36a0_0000_0000_0000, RM_RNE),
            Fp::new(0x0000_0001, 0)
        );
        assert_eq!(
            f64_to_f32(0x7ff0_0000_0000_0000, RM_RNE),
            Fp::new(0x7f80_0000, 0)
        );
        assert_eq!(
            f64_to_f32(0xfff0_0000_0000_0000, RM_RNE),
            Fp::new(0xff80_0000, 0)
        );
        // NaN: canonical f32 NaN, NV only for sNaN.
        assert_eq!(f64_to_f32(0x7ff8_1234_5678_9abc, RM_RNE), Fp::new(QN32, 0));
        assert_eq!(f64_to_f32(0xfff8_0000_0000_0000, RM_RNE), Fp::new(QN32, 0));
        assert_eq!(f64_to_f32(0x7ff0_0000_0000_0001, RM_RNE), Fp::new(QN32, NV));
        assert_eq!(f64_to_f32(0xfff0_0000_0000_0001, RM_RNE), Fp::new(QN32, NV));

        // 1 + 2^-24 is an exact tie between 1.0 and the next f32.
        let tie = 0x3ff0_0000_1000_0000;
        assert_eq!(f64_to_f32(tie, RM_RNE), Fp::new(0x3f80_0000, NX));
        assert_eq!(f64_to_f32(tie, RM_RTZ), Fp::new(0x3f80_0000, NX));
        assert_eq!(f64_to_f32(tie, RM_RDN), Fp::new(0x3f80_0000, NX));
        assert_eq!(f64_to_f32(tie, RM_RUP), Fp::new(0x3f80_0001, NX));
        assert_eq!(f64_to_f32(tie, RM_RMM), Fp::new(0x3f80_0001, NX));

        // Underflow/tininess after rounding at the f32 minimum normal.
        // Exact midpoint between largest subnormal and min normal:
        let min_tie = 0x380f_ffff_e000_0000;
        for rm in [RM_RNE, RM_RMM, RM_RUP] {
            assert_eq!(f64_to_f32(min_tie, rm), Fp::new(0x0080_0000, NX | UF));
        }
        for rm in [RM_RTZ, RM_RDN] {
            assert_eq!(f64_to_f32(min_tie, rm), Fp::new(0x007f_ffff, NX | UF));
        }
        // Exact quarter-ulp-subnormal below min normal: unbounded RNE rounds
        // to min normal (so not tiny) while the bounded result is min normal;
        // RDN/RTZ are tiny and round to the largest subnormal.
        let min_quarter = 0x380f_ffff_f000_0000;
        for rm in [RM_RNE, RM_RMM, RM_RUP] {
            assert_eq!(f64_to_f32(min_quarter, rm), Fp::new(0x0080_0000, NX));
        }
        for rm in [RM_RTZ, RM_RDN] {
            assert_eq!(f64_to_f32(min_quarter, rm), Fp::new(0x007f_ffff, NX | UF));
        }
        // Half of the smallest subnormal: RNE tie to even zero.
        let half_min_sub = 0x3690_0000_0000_0000; // 2^-150
        assert_eq!(f64_to_f32(half_min_sub, RM_RNE), Fp::new(0, NX | UF));
        assert_eq!(f64_to_f32(half_min_sub, RM_RTZ), Fp::new(0, NX | UF));
        assert_eq!(f64_to_f32(half_min_sub, RM_RDN), Fp::new(0, NX | UF));
        assert_eq!(f64_to_f32(half_min_sub, RM_RUP), Fp::new(1, NX | UF));
        assert_eq!(f64_to_f32(half_min_sub, RM_RMM), Fp::new(1, NX | UF));

        // Overflow boundaries for f64 -> f32.
        let maxf = 0x47ef_ffff_e000_0000;
        assert_eq!(f64_to_f32(maxf, RM_RNE), Fp::new(0x7f7f_ffff, 0));
        let max_q = 0x47ef_ffff_e800_0000; // maxf32 + 0.25 ulp
        let max_h = 0x47ef_ffff_f000_0000; // maxf32 + 0.5 ulp
        assert_eq!(f64_to_f32(max_q, RM_RNE), Fp::new(0x7f7f_ffff, NX));
        assert_eq!(f64_to_f32(max_q, RM_RTZ), Fp::new(0x7f7f_ffff, NX));
        assert_eq!(f64_to_f32(max_q, RM_RUP), Fp::new(0x7f80_0000, OF | NX));
        assert_eq!(f64_to_f32(max_h, RM_RNE), Fp::new(0x7f80_0000, OF | NX));
        assert_eq!(f64_to_f32(max_h, RM_RMM), Fp::new(0x7f80_0000, OF | NX));
        assert_eq!(f64_to_f32(max_h, RM_RTZ), Fp::new(0x7f7f_ffff, NX));
        assert_eq!(f64_to_f32(max_h, RM_RDN), Fp::new(0x7f7f_ffff, NX));
        assert_eq!(f64_to_f32(max_h, RM_RUP), Fp::new(0x7f80_0000, OF | NX));
        // 2^128 overflows even under RTZ.
        let two128 = 0x47f0_0000_0000_0000;
        assert_eq!(f64_to_f32(two128, RM_RNE), Fp::new(0x7f80_0000, OF | NX));
        assert_eq!(f64_to_f32(two128, RM_RTZ), Fp::new(0x7f7f_ffff, OF | NX));
        assert_eq!(f64_to_f32(two128, RM_RDN), Fp::new(0x7f7f_ffff, OF | NX));
    }

    #[test]
    fn float_to_int_vectors_f32() {
        // Round-to-integer behavior for all modes, then range check.
        let modes = [RM_RNE, RM_RTZ, RM_RDN, RM_RUP, RM_RMM];
        let one_and_half = 0x3fc0_0000; // 1.5
        let want = [
            Fp::new(2, NX), // RNE: tie to even
            Fp::new(1, NX), // RTZ
            Fp::new(1, NX), // RDN
            Fp::new(2, NX), // RUP
            Fp::new(2, NX), // RMM: tie away
        ];
        for (&rm, &w) in modes.iter().zip(want.iter()) {
            assert_eq!(f32_to_i32(one_and_half, rm), w);
        }
        // 2.5: RNE to even 2, RMM 3.
        let two_and_half = 0x4020_0000;
        assert_eq!(f32_to_i32(two_and_half, RM_RNE), Fp::new(2, NX));
        assert_eq!(f32_to_i32(two_and_half, RM_RMM), Fp::new(3, NX));
        assert_eq!(f32_to_i32(two_and_half, RM_RDN), Fp::new(2, NX));
        assert_eq!(f32_to_i32(two_and_half, RM_RUP), Fp::new(3, NX));
        assert_eq!(f32_to_i32(two_and_half, RM_RTZ), Fp::new(2, NX));
        // Negative ties and directed rounding.
        let neg_two_and_half = 0xc020_0000;
        assert_eq!(f32_to_i32(neg_two_and_half, RM_RNE), Fp::new(-2, NX));
        assert_eq!(f32_to_i32(neg_two_and_half, RM_RMM), Fp::new(-3, NX));
        assert_eq!(f32_to_i32(neg_two_and_half, RM_RDN), Fp::new(-3, NX));
        assert_eq!(f32_to_i32(neg_two_and_half, RM_RUP), Fp::new(-2, NX));
        assert_eq!(f32_to_i32(neg_two_and_half, RM_RTZ), Fp::new(-2, NX));
        // Values with |x| < 1.
        let half = 0x3f00_0000;
        assert_eq!(f32_to_i32(half, RM_RNE), Fp::new(0, NX));
        assert_eq!(f32_to_i32(half, RM_RMM), Fp::new(1, NX));
        assert_eq!(f32_to_i32(half, RM_RUP), Fp::new(1, NX));
        assert_eq!(f32_to_i32(half, RM_RDN), Fp::new(0, NX));
        assert_eq!(f32_to_i32(half, RM_RTZ), Fp::new(0, NX));
        let neg_half = 0xbf00_0000;
        assert_eq!(f32_to_i32(neg_half, RM_RNE), Fp::new(0, NX));
        assert_eq!(f32_to_i32(neg_half, RM_RMM), Fp::new(-1, NX));
        assert_eq!(f32_to_i32(neg_half, RM_RDN), Fp::new(-1, NX));
        assert_eq!(f32_to_i32(neg_half, RM_RUP), Fp::new(0, NX));
        assert_eq!(f32_to_i32(neg_half, RM_RTZ), Fp::new(0, NX));
        let neg_small = 0xbecc_cccd; // -0.4
        assert_eq!(f32_to_i32(neg_small, RM_RNE), Fp::new(0, NX));
        assert_eq!(f32_to_i32(neg_small, RM_RDN), Fp::new(-1, NX));
        assert_eq!(f32_to_i32(neg_small, RM_RMM), Fp::new(0, NX));

        // Signed i32 boundaries.
        assert_eq!(f32_to_i32(0x4eff_ffff, RM_RNE), Fp::new(2_147_483_520, 0));
        for rm in modes {
            assert_eq!(f32_to_i32(0x4f00_0000, rm), Fp::new(i32::MAX, NV)); // +2^31
            assert_eq!(f32_to_i32(0xcf00_0000, rm), Fp::new(i32::MIN, 0)); // -2^31 valid
            assert_eq!(f32_to_i32(0xcf00_0001, rm), Fp::new(i32::MIN, NV));
            assert_eq!(f32_to_i32(0x7f80_0000, rm), Fp::new(i32::MAX, NV));
            assert_eq!(f32_to_i32(0xff80_0000, rm), Fp::new(i32::MIN, NV));
            assert_eq!(f32_to_i32(QN32, rm), Fp::new(i32::MAX, NV));
            assert_eq!(f32_to_i32(SN32, rm), Fp::new(i32::MAX, NV));
            assert_eq!(f32_to_i32(0x7f7f_ffff, rm), Fp::new(i32::MAX, NV));
            assert_eq!(f32_to_i32(0xff7f_ffff, rm), Fp::new(i32::MIN, NV));
        }
        assert_eq!(f32_to_i32(0x3f80_0000, RM_RNE), Fp::new(1, 0));
        assert_eq!(f32_to_i32(0xbf80_0000, RM_RNE), Fp::new(-1, 0));
        assert_eq!(f32_to_i32(0x8000_0000, RM_RNE), Fp::new(0, 0));
        assert_eq!(f32_to_i32(0x0000_0000, RM_RNE), Fp::new(0, 0));

        // Unsigned u32 boundaries and negative handling.
        assert_eq!(f32_to_u32(0x4f7f_ffff, RM_RNE), Fp::new(4_294_967_040, 0));
        assert_eq!(f32_to_u32(0x4f00_0000, RM_RNE), Fp::new(2_147_483_648, 0));
        for rm in modes {
            assert_eq!(f32_to_u32(0x4f80_0000, rm), Fp::new(u32::MAX, NV)); // 2^32
            assert_eq!(f32_to_u32(0x7f80_0000, rm), Fp::new(u32::MAX, NV));
            assert_eq!(f32_to_u32(QN32, rm), Fp::new(u32::MAX, NV));
            assert_eq!(f32_to_u32(0xff80_0000, rm), Fp::new(0, NV));
            assert_eq!(f32_to_u32(0xbf80_0000, rm), Fp::new(0, NV)); // -1
        }
        assert_eq!(f32_to_u32(0xbecc_cccd, RM_RNE), Fp::new(0, NX)); // -0.4 -> 0 valid
        assert_eq!(f32_to_u32(0xbf00_0000, RM_RNE), Fp::new(0, NX)); // -0.5 tie -> 0 valid
        assert_eq!(f32_to_u32(0xbf00_0000, RM_RTZ), Fp::new(0, NX));
        assert_eq!(f32_to_u32(0xbf00_0000, RM_RUP), Fp::new(0, NX));
        assert_eq!(f32_to_u32(0xbf00_0000, RM_RMM), Fp::new(0, NV));
        assert_eq!(f32_to_u32(0xbf00_0000, RM_RDN), Fp::new(0, NV));
        assert_eq!(f32_to_u32(0x8000_0000, RM_RNE), Fp::new(0, 0));

        // Signed/unsigned 64-bit boundaries from f32.
        assert_eq!(f32_to_i64(0x5f00_0000, RM_RNE), Fp::new(i64::MAX, NV)); // +2^63
        assert_eq!(f32_to_i64(0xdf00_0000, RM_RNE), Fp::new(i64::MIN, 0)); // -2^63 valid
        let below_i64max = ((1u64 << 63) - (1u64 << 39)) as i64;
        assert_eq!(f32_to_i64(0x5eff_ffff, RM_RNE), Fp::new(below_i64max, 0));
        assert_eq!(f32_to_i64(0xdf00_0001, RM_RNE), Fp::new(i64::MIN, NV));
        assert_eq!(f32_to_i64(QN32, RM_RNE), Fp::new(i64::MAX, NV));
        assert_eq!(f32_to_i64(0xff80_0000, RM_RNE), Fp::new(i64::MIN, NV));
        let below_u64max = u64::MAX - ((1u64 << 40) - 1);
        assert_eq!(f32_to_u64(0x5f7f_ffff, RM_RNE), Fp::new(below_u64max, 0));
        assert_eq!(f32_to_u64(0x5f80_0000, RM_RNE), Fp::new(u64::MAX, NV)); // 2^64
        assert_eq!(f32_to_u64(QN32, RM_RNE), Fp::new(u64::MAX, NV));
        assert_eq!(f32_to_u64(0xbf80_0000, RM_RNE), Fp::new(0, NV));
        assert_eq!(f32_to_u64(0x8000_0000, RM_RNE), Fp::new(0, 0));
        // -0.5 to 64-bit targets.
        assert_eq!(f32_to_i64(0xbf00_0000, RM_RNE), Fp::new(0, NX));
        assert_eq!(f32_to_i64(0xbf00_0000, RM_RMM), Fp::new(-1, NX));
        assert_eq!(f32_to_u64(0xbf00_0000, RM_RNE), Fp::new(0, NX));
        assert_eq!(f32_to_u64(0xbf00_0000, RM_RMM), Fp::new(0, NV));
    }

    #[test]
    fn float_to_int_vectors_f64() {
        // f64 -> i32 near the signed 32-bit limits (round before clipping).
        assert_eq!(
            f64_to_i32(0x41df_ffff_ffc0_0000, RM_RNE),
            Fp::new(i32::MAX, 0)
        );
        assert_eq!(
            f64_to_i32(0x41e0_0000_0000_0000, RM_RNE),
            Fp::new(i32::MAX, NV)
        );
        assert_eq!(
            f64_to_i32(0x41e0_0000_0000_0000, RM_RTZ),
            Fp::new(i32::MAX, NV)
        );
        assert_eq!(
            f64_to_i32(0xc1e0_0000_0000_0000, RM_RNE),
            Fp::new(i32::MIN, 0)
        );
        assert_eq!(
            f64_to_i32(0xc1e0_0000_0020_0000, RM_RNE),
            Fp::new(i32::MIN, NV)
        );
        // 2147483647.5: RNE/RMM/RUP round to 2^31 -> invalid, saturate max;
        // RTZ/RDN round to 2147483647 -> valid with NX.
        let pos_tie = 0x41df_ffff_ffe0_0000;
        assert_eq!(f64_to_i32(pos_tie, RM_RNE), Fp::new(i32::MAX, NV));
        assert_eq!(f64_to_i32(pos_tie, RM_RMM), Fp::new(i32::MAX, NV));
        assert_eq!(f64_to_i32(pos_tie, RM_RUP), Fp::new(i32::MAX, NV));
        assert_eq!(f64_to_i32(pos_tie, RM_RTZ), Fp::new(i32::MAX, NX));
        assert_eq!(f64_to_i32(pos_tie, RM_RDN), Fp::new(i32::MAX, NX));
        // 2147483647.25 rounds to the valid max under RNE/RTZ/RDN/RMM.
        let pos_quarter = 0x41df_ffff_ffd0_0000;
        assert_eq!(f64_to_i32(pos_quarter, RM_RNE), Fp::new(i32::MAX, NX));
        assert_eq!(f64_to_i32(pos_quarter, RM_RTZ), Fp::new(i32::MAX, NX));
        assert_eq!(f64_to_i32(pos_quarter, RM_RMM), Fp::new(i32::MAX, NX));
        assert_eq!(f64_to_i32(pos_quarter, RM_RUP), Fp::new(i32::MAX, NV));
        // -2147483648.5: RNE tie to even -2^31 is valid; RMM/RDN round away
        // to -2147483649 and saturate with NV; RTZ/RUP yield -2^31 with NX.
        let neg_tie = 0xc1e0_0000_0010_0000;
        assert_eq!(f64_to_i32(neg_tie, RM_RNE), Fp::new(i32::MIN, NX));
        assert_eq!(f64_to_i32(neg_tie, RM_RTZ), Fp::new(i32::MIN, NX));
        assert_eq!(f64_to_i32(neg_tie, RM_RUP), Fp::new(i32::MIN, NX));
        assert_eq!(f64_to_i32(neg_tie, RM_RMM), Fp::new(i32::MIN, NV));
        assert_eq!(f64_to_i32(neg_tie, RM_RDN), Fp::new(i32::MIN, NV));
        // -2147483649.5 (exact) is out of range for every mode after rounding.
        for rm in [RM_RNE, RM_RTZ, RM_RDN, RM_RUP, RM_RMM] {
            assert_eq!(f64_to_i32(0xc1e0_0000_0030_0000, rm), Fp::new(i32::MIN, NV));
            assert_eq!(f64_to_i32(0x7ff0_0000_0000_0000, rm), Fp::new(i32::MAX, NV));
            assert_eq!(f64_to_i32(0xfff0_0000_0000_0000, rm), Fp::new(i32::MIN, NV));
            assert_eq!(f64_to_i32(QN64, rm), Fp::new(i32::MAX, NV));
            assert_eq!(f64_to_i32(SN64, rm), Fp::new(i32::MAX, NV));
        }

        // f64 -> u32 boundaries.
        assert_eq!(
            f64_to_u32(0x41ef_ffff_ffe0_0000, RM_RNE),
            Fp::new(u32::MAX, 0)
        );
        assert_eq!(
            f64_to_u32(0x41ef_ffff_ffe8_0000, RM_RNE),
            Fp::new(u32::MAX, NX)
        );
        let u32_tie = 0x41ef_ffff_fff0_0000; // 4294967295.5
        assert_eq!(f64_to_u32(u32_tie, RM_RNE), Fp::new(u32::MAX, NV));
        assert_eq!(f64_to_u32(u32_tie, RM_RMM), Fp::new(u32::MAX, NV));
        assert_eq!(f64_to_u32(u32_tie, RM_RUP), Fp::new(u32::MAX, NV));
        assert_eq!(f64_to_u32(u32_tie, RM_RTZ), Fp::new(u32::MAX, NX));
        assert_eq!(f64_to_u32(u32_tie, RM_RDN), Fp::new(u32::MAX, NX));
        assert_eq!(
            f64_to_u32(0x41f0_0000_0000_0000, RM_RNE),
            Fp::new(u32::MAX, NV)
        );
        assert_eq!(f64_to_u32(0xbfe0_0000_0000_0000, RM_RNE), Fp::new(0, NX)); // -0.5 -> 0 valid
        assert_eq!(f64_to_u32(0xbfe0_0000_0000_0000, RM_RMM), Fp::new(0, NV));
        assert_eq!(f64_to_u32(0xbfe0_0000_0000_0000, RM_RDN), Fp::new(0, NV));
        assert_eq!(f64_to_u32(0xbfe0_0000_0000_0000, RM_RTZ), Fp::new(0, NX));
        assert_eq!(f64_to_u32(0xbff0_0000_0000_0000, RM_RNE), Fp::new(0, NV)); // -1
        assert_eq!(
            f64_to_u32(0x7ff0_0000_0000_0000, RM_RNE),
            Fp::new(u32::MAX, NV)
        );
        assert_eq!(f64_to_u32(0xfff0_0000_0000_0000, RM_RNE), Fp::new(0, NV));
        assert_eq!(f64_to_u32(QN64, RM_RNE), Fp::new(u32::MAX, NV));

        // f64 -> i64 / u64 boundaries.
        assert_eq!(
            f64_to_i64(0x43df_ffff_ffff_ffff, RM_RNE),
            Fp::new(((1u64 << 63) - 1024) as i64, 0)
        );
        assert_eq!(
            f64_to_i64(0x43e0_0000_0000_0000, RM_RNE),
            Fp::new(i64::MAX, NV)
        ); // +2^63
        assert_eq!(
            f64_to_i64(0xc3e0_0000_0000_0000, RM_RNE),
            Fp::new(i64::MIN, 0)
        ); // -2^63 valid
        assert_eq!(
            f64_to_i64(0xc3e0_0000_0000_0001, RM_RNE),
            Fp::new(i64::MIN, NV)
        ); // -(2^63+2048)
        for rm in [RM_RNE, RM_RTZ, RM_RDN, RM_RUP, RM_RMM] {
            assert_eq!(f64_to_i64(0x43e0_0000_0000_0000, rm), Fp::new(i64::MAX, NV));
            assert_eq!(f64_to_i64(0xc3e0_0000_0000_0001, rm), Fp::new(i64::MIN, NV));
            assert_eq!(f64_to_i64(0x7ff0_0000_0000_0000, rm), Fp::new(i64::MAX, NV));
            assert_eq!(f64_to_i64(0xfff0_0000_0000_0000, rm), Fp::new(i64::MIN, NV));
            assert_eq!(f64_to_i64(QN64, rm), Fp::new(i64::MAX, NV));
        }
        assert_eq!(
            f64_to_u64(0x43ef_ffff_ffff_ffff, RM_RNE),
            Fp::new(u64::MAX - 2047, 0) // 2^64 - 2048
        );
        assert_eq!(
            f64_to_u64(0x43f0_0000_0000_0000, RM_RNE),
            Fp::new(u64::MAX, NV)
        ); // 2^64
        assert_eq!(f64_to_u64(0xc3f0_0000_0000_0000, RM_RNE), Fp::new(0, NV)); // -2^64
        assert_eq!(f64_to_u64(0xbff0_0000_0000_0000, RM_RNE), Fp::new(0, NV)); // -1
        assert_eq!(f64_to_u64(0xbfe0_0000_0000_0000, RM_RNE), Fp::new(0, NX)); // -0.5 -> 0
        assert_eq!(f64_to_u64(0xbfe0_0000_0000_0000, RM_RMM), Fp::new(0, NV));
        assert_eq!(
            f64_to_u64(0x7ff0_0000_0000_0000, RM_RNE),
            Fp::new(u64::MAX, NV)
        );
        assert_eq!(f64_to_u64(0xfff0_0000_0000_0000, RM_RNE), Fp::new(0, NV));
        assert_eq!(f64_to_u64(QN64, RM_RNE), Fp::new(u64::MAX, NV));
        assert_eq!(
            f64_to_u64(0x43e0_0000_0000_0000, RM_RNE),
            Fp::new(1u64 << 63, 0)
        ); // 2^63 exact
    }

    #[test]
    fn int_to_float_vectors() {
        // Exact small integers and signed zero.
        assert_eq!(i32_to_f32(0, RM_RNE), Fp::new(0, 0));
        assert_eq!(i32_to_f32(1, RM_RNE), Fp::new(0x3f80_0000, 0));
        assert_eq!(i32_to_f32(-1, RM_RNE), Fp::new(0xbf80_0000, 0));
        assert_eq!(i32_to_f32(i32::MIN, RM_RNE), Fp::new(0xcf00_0000, 0));
        assert_eq!(u32_to_f32(1, RM_RNE), Fp::new(0x3f80_0000, 0));
        assert_eq!(i32_to_f64(0, RM_RNE), Fp::new(0, 0));
        assert_eq!(
            i32_to_f64(i32::MAX, RM_RNE),
            Fp::new(0x41df_ffff_ffc0_0000, 0)
        );
        assert_eq!(
            i32_to_f64(i32::MIN, RM_RNE),
            Fp::new(0xc1e0_0000_0000_0000, 0)
        );
        assert_eq!(
            u32_to_f64(u32::MAX, RM_RNE),
            Fp::new(0x41ef_ffff_ffe0_0000, 0)
        );

        // RNE tie at 2^24 + 1: 16777217 is halfway between 16777216 and
        // 16777218; ties-to-even picks 16777216, RMM/RUP pick 16777218.
        assert_eq!(i32_to_f32(16_777_217, RM_RNE), Fp::new(0x4b80_0000, NX));
        assert_eq!(i32_to_f32(16_777_217, RM_RTZ), Fp::new(0x4b80_0000, NX));
        assert_eq!(i32_to_f32(16_777_217, RM_RDN), Fp::new(0x4b80_0000, NX));
        assert_eq!(i32_to_f32(16_777_217, RM_RUP), Fp::new(0x4b80_0001, NX));
        assert_eq!(i32_to_f32(16_777_217, RM_RMM), Fp::new(0x4b80_0001, NX));
        assert_eq!(i32_to_f32(-16_777_217, RM_RNE), Fp::new(0xcb80_0000, NX));
        assert_eq!(i32_to_f32(-16_777_217, RM_RTZ), Fp::new(0xcb80_0000, NX));
        assert_eq!(i32_to_f32(-16_777_217, RM_RUP), Fp::new(0xcb80_0000, NX));
        assert_eq!(i32_to_f32(-16_777_217, RM_RDN), Fp::new(0xcb80_0001, NX));
        assert_eq!(i32_to_f32(-16_777_217, RM_RMM), Fp::new(0xcb80_0001, NX));

        // i32::MAX / u32::MAX rounding at the 2^31 / 2^32 boundaries.
        assert_eq!(i32_to_f32(i32::MAX, RM_RNE), Fp::new(0x4f00_0000, NX));
        assert_eq!(i32_to_f32(i32::MAX, RM_RTZ), Fp::new(0x4eff_ffff, NX));
        assert_eq!(i32_to_f32(i32::MAX, RM_RDN), Fp::new(0x4eff_ffff, NX));
        assert_eq!(i32_to_f32(i32::MAX, RM_RUP), Fp::new(0x4f00_0000, NX));
        assert_eq!(i32_to_f32(i32::MAX, RM_RMM), Fp::new(0x4f00_0000, NX));
        assert_eq!(u32_to_f32(u32::MAX, RM_RNE), Fp::new(0x4f80_0000, NX));
        assert_eq!(u32_to_f32(u32::MAX, RM_RTZ), Fp::new(0x4f7f_ffff, NX));
        assert_eq!(u32_to_f32(u32::MAX, RM_RDN), Fp::new(0x4f7f_ffff, NX));
        assert_eq!(u32_to_f32(u32::MAX, RM_RUP), Fp::new(0x4f80_0000, NX));

        // 64-bit integer rounding.
        assert_eq!(i64_to_f32(i64::MIN, RM_RNE), Fp::new(0xdf00_0000, 0));
        assert_eq!(i64_to_f32(i64::MAX, RM_RNE), Fp::new(0x5f00_0000, NX));
        assert_eq!(i64_to_f32(i64::MAX, RM_RTZ), Fp::new(0x5eff_ffff, NX));
        assert_eq!(i64_to_f32(i64::MAX, RM_RDN), Fp::new(0x5eff_ffff, NX));
        assert_eq!(i64_to_f32(i64::MAX, RM_RUP), Fp::new(0x5f00_0000, NX));
        assert_eq!(i64_to_f32(i64::MAX, RM_RMM), Fp::new(0x5f00_0000, NX));
        assert_eq!(u64_to_f32(u64::MAX, RM_RNE), Fp::new(0x5f80_0000, NX));
        assert_eq!(u64_to_f32(u64::MAX, RM_RTZ), Fp::new(0x5f7f_ffff, NX));
        assert_eq!(u64_to_f32(u64::MAX, RM_RDN), Fp::new(0x5f7f_ffff, NX));
        assert_eq!(u64_to_f32(u64::MAX, RM_RUP), Fp::new(0x5f80_0000, NX));
        assert_eq!(u64_to_f32(u64::MAX, RM_RMM), Fp::new(0x5f80_0000, NX));

        assert_eq!(
            i64_to_f64(i64::MIN, RM_RNE),
            Fp::new(0xc3e0_0000_0000_0000, 0)
        );
        assert_eq!(
            i64_to_f64(i64::MAX, RM_RNE),
            Fp::new(0x43e0_0000_0000_0000, NX)
        );
        assert_eq!(
            i64_to_f64(i64::MAX, RM_RTZ),
            Fp::new(0x43df_ffff_ffff_ffff, NX)
        );
        assert_eq!(
            i64_to_f64(i64::MAX, RM_RDN),
            Fp::new(0x43df_ffff_ffff_ffff, NX)
        );
        assert_eq!(
            i64_to_f64(i64::MAX, RM_RUP),
            Fp::new(0x43e0_0000_0000_0000, NX)
        );
        assert_eq!(
            i64_to_f64(i64::MAX, RM_RMM),
            Fp::new(0x43e0_0000_0000_0000, NX)
        );
        assert_eq!(
            u64_to_f64(u64::MAX, RM_RNE),
            Fp::new(0x43f0_0000_0000_0000, NX)
        );
        assert_eq!(
            u64_to_f64(u64::MAX, RM_RTZ),
            Fp::new(0x43ef_ffff_ffff_ffff, NX)
        );
        assert_eq!(
            u64_to_f64(u64::MAX, RM_RDN),
            Fp::new(0x43ef_ffff_ffff_ffff, NX)
        );
        assert_eq!(
            u64_to_f64(u64::MAX, RM_RUP),
            Fp::new(0x43f0_0000_0000_0000, NX)
        );
        assert_eq!(
            u64_to_f64(u64::MAX, RM_RMM),
            Fp::new(0x43f0_0000_0000_0000, NX)
        );

        // RNE tie at 2^53 + 1 in binary64.
        let tie53: i64 = 9_007_199_254_740_993; // 2^53 + 1
        assert_eq!(
            i64_to_f64(tie53, RM_RNE),
            Fp::new(0x4340_0000_0000_0000, NX)
        );
        assert_eq!(
            i64_to_f64(tie53, RM_RTZ),
            Fp::new(0x4340_0000_0000_0000, NX)
        );
        assert_eq!(
            i64_to_f64(tie53, RM_RDN),
            Fp::new(0x4340_0000_0000_0000, NX)
        );
        assert_eq!(
            i64_to_f64(tie53, RM_RUP),
            Fp::new(0x4340_0000_0000_0001, NX)
        );
        assert_eq!(
            i64_to_f64(tie53, RM_RMM),
            Fp::new(0x4340_0000_0000_0001, NX)
        );
        assert_eq!(
            i64_to_f64(-tie53, RM_RNE),
            Fp::new(0xc340_0000_0000_0000, NX)
        );
        assert_eq!(
            i64_to_f64(-tie53, RM_RTZ),
            Fp::new(0xc340_0000_0000_0000, NX)
        );
        assert_eq!(
            i64_to_f64(-tie53, RM_RUP),
            Fp::new(0xc340_0000_0000_0000, NX)
        );
        assert_eq!(
            i64_to_f64(-tie53, RM_RDN),
            Fp::new(0xc340_0000_0000_0001, NX)
        );
        assert_eq!(
            i64_to_f64(-tie53, RM_RMM),
            Fp::new(0xc340_0000_0000_0001, NX)
        );
    }
}
