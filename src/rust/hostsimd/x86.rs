// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! x86_64 SSE2/AVX2 integer kernels. Every `unsafe` block in the crate lives here.
//!
//! Invariants: callers in `lib.rs` validate equal, 4-byte-multiple slice lengths and
//! `Backend::is_available()` before calling; intrinsics use unaligned loads/stores, so
//! no slice alignment is required; processed byte/column counts are returned so `lib.rs`
//! finishes any remainder with the scalar reference.

use std::arch::x86_64::*;

use crate::{Backend, VecOp};

#[inline]
fn available(backend: Backend) -> bool {
    match backend {
        Backend::Scalar => true,
        Backend::Sse2 => std::arch::is_x86_feature_detected!("sse2"),
        Backend::Avx2 => std::arch::is_x86_feature_detected!("avx2"),
    }
}

#[target_feature(enable = "sse2")]
unsafe fn mul_epi32_sse2(a: __m128i, b: __m128i) -> __m128i {
    // SSE2 has 32x32->64 multiply on the low 32 bits of each 64-bit lane. Compute even
    // lanes directly and odd lanes by shifting each 64-bit lane down 32 bits, then merge
    // the low 32-bit products back into four 32-bit lanes.
    let even = _mm_mul_epu32(a, b);
    let odd = _mm_mul_epu32(_mm_srli_epi64(a, 32), _mm_srli_epi64(b, 32));
    let even = _mm_and_si128(even, _mm_set1_epi64x(0xffff_ffff));
    _mm_or_si128(even, _mm_slli_epi64(odd, 32))
}

#[target_feature(enable = "sse2")]
unsafe fn lane_op_sse2(op: VecOp, a: __m128i, b: __m128i, d: __m128i) -> __m128i {
    match op {
        VecOp::Add => _mm_add_epi32(a, b),
        VecOp::Mul => unsafe { mul_epi32_sse2(a, b) },
        VecOp::Madd => unsafe { _mm_add_epi32(mul_epi32_sse2(a, b), d) },
    }
}

#[target_feature(enable = "avx2")]
unsafe fn lane_op_avx2(op: VecOp, a: __m256i, b: __m256i, d: __m256i) -> __m256i {
    match op {
        VecOp::Add => _mm256_add_epi32(a, b),
        VecOp::Mul => _mm256_mullo_epi32(a, b),
        VecOp::Madd => _mm256_add_epi32(_mm256_mullo_epi32(a, b), d),
    }
}

/// Apply `op` to as many 16/32-byte lane blocks as the backend supports; returns the byte
/// offset of the unprocessed scalar tail.
pub(crate) fn vec_u32(
    op: VecOp,
    a: &[u8],
    b: &[u8],
    d: &[u8],
    out: &mut [u8],
    backend: Backend,
) -> usize {
    let len = a.len();
    let mut off = 0usize;
    if backend == Backend::Avx2 && available(Backend::Avx2) {
        while off + 32 <= len {
            unsafe {
                let av = _mm256_loadu_si256(a.as_ptr().add(off).cast());
                let bv = _mm256_loadu_si256(b.as_ptr().add(off).cast());
                let dv = _mm256_loadu_si256(d.as_ptr().add(off).cast());
                let result = lane_op_avx2(op, av, bv, dv);
                _mm256_storeu_si256(out.as_mut_ptr().add(off).cast(), result);
            }
            off += 32;
        }
    }
    if (backend == Backend::Avx2 || backend == Backend::Sse2) && available(Backend::Sse2) {
        while off + 16 <= len {
            unsafe {
                let av = _mm_loadu_si128(a.as_ptr().add(off).cast());
                let bv = _mm_loadu_si128(b.as_ptr().add(off).cast());
                let dv = _mm_loadu_si128(d.as_ptr().add(off).cast());
                let result = lane_op_sse2(op, av, bv, dv);
                _mm_storeu_si128(out.as_mut_ptr().add(off).cast(), result);
            }
            off += 16;
        }
    }
    off
}

/// Sign-extend 8 packed i8 bytes at `ptr` to 8 i16 in an SSE2 register.
#[target_feature(enable = "sse2")]
unsafe fn load_i8_as_i16_sse2(ptr: *const i8) -> __m128i {
    unsafe {
        let bytes = _mm_loadl_epi64(ptr.cast());
        let sign = _mm_cmpgt_epi8(_mm_setzero_si128(), bytes);
        _mm_unpacklo_epi8(bytes, sign)
    }
}

/// Multiply 8 i16 by a broadcast i16 and sign-extend the 8 i32 products into two registers.
#[target_feature(enable = "sse2")]
unsafe fn mul_i16_to_i32_pair(values: __m128i, factor: i16) -> (__m128i, __m128i) {
    let product = _mm_mullo_epi16(values, _mm_set1_epi16(factor));
    let sign = _mm_srai_epi16(product, 15);
    (
        _mm_unpacklo_epi16(product, sign),
        _mm_unpackhi_epi16(product, sign),
    )
}

/// AVX2: load 16 i8, multiply by `factor`, and sign-extend to two 8-lane i32 registers.
#[target_feature(enable = "avx2")]
unsafe fn mul_i8_to_i32_pair_avx2(ptr: *const i8, factor: i8) -> (__m256i, __m256i) {
    unsafe {
        let bytes = _mm_loadu_si128(ptr.cast());
        let wide = _mm256_cvtepi8_epi16(bytes);
        let product = _mm256_mullo_epi16(wide, _mm256_set1_epi16(i16::from(factor)));
        let lo = _mm256_castsi256_si128(product);
        let hi = _mm256_extracti128_si256(product, 1);
        (_mm256_cvtepi16_epi32(lo), _mm256_cvtepi16_epi32(hi))
    }
}

#[inline]
fn read_mxcsr() -> u32 {
    let mut value = 0u32;
    unsafe {
        std::arch::asm!("stmxcsr [{}]", in(reg) &mut value, options(nostack));
    }
    value
}

#[inline]
fn write_mxcsr(value: u32) {
    unsafe {
        std::arch::asm!("ldmxcsr [{}]", in(reg) &value, options(nostack, readonly));
    }
}

#[inline]
fn map_mxcsr_flags(csr: u32) -> u8 {
    let mut flags = 0u8;
    if csr & 0x20 != 0 {
        flags |= 1; // NX <- PE
    }
    if csr & 0x04 != 0 {
        flags |= 2; // DZ <- ZE
    }
    if csr & 0x08 != 0 {
        flags |= 4; // OF <- OE
    }
    if csr & 0x10 != 0 {
        flags |= 8; // UF <- UE
    }
    if csr & 0x01 != 0 {
        flags |= 16; // NV <- IE
    }
    flags
}

/// AVX2+FMA FP32 16x16 GEMM accumulation. Returns the RISC-V sticky flags mapped from
/// MXCSR; `None` when the backend/CPU cannot run the fused path.
pub(crate) fn f32_mmulacc_16x16(a: &[u8], b: &[u8], c: &mut [u8], backend: Backend) -> Option<u8> {
    if backend != Backend::Avx2
        || !available(Backend::Avx2)
        || !std::arch::is_x86_feature_detected!("fma")
    {
        return None;
    }
    unsafe {
        let flags = f32_mmulacc_avx2(a, b, c);
        Some(flags)
    }
}

#[target_feature(enable = "avx2,fma")]
unsafe fn f32_mmulacc_avx2(a: &[u8], b: &[u8], c: &mut [u8]) -> u8 {
    // Save the host MXCSR, clear sticky exception flags and force RNE with DAZ/FTZ off;
    // restore the original control/status word before returning.
    let old = read_mxcsr();
    let ctl = old & !0x003f & !0x6000 & !(1 << 6) & !(1 << 15);
    write_mxcsr(ctl);
    let ap = a.as_ptr().cast::<f32>();
    let bp = b.as_ptr().cast::<f32>();
    let cp = c.as_mut_ptr().cast::<f32>();
    for i in 0..16 {
        let mut lo = unsafe { _mm256_loadu_ps(cp.add(i * 16)) };
        let mut hi = unsafe { _mm256_loadu_ps(cp.add(i * 16 + 8)) };
        for k in 0..16 {
            let av = _mm256_set1_ps(unsafe { std::ptr::read_unaligned(ap.add(i * 16 + k)) });
            let brow = unsafe { bp.add(k * 16) };
            lo = unsafe { _mm256_fmadd_ps(av, _mm256_loadu_ps(brow), lo) };
            hi = unsafe { _mm256_fmadd_ps(av, _mm256_loadu_ps(brow.add(8)), hi) };
        }
        unsafe {
            _mm256_storeu_ps(cp.add(i * 16), lo);
            _mm256_storeu_ps(cp.add(i * 16 + 8), hi);
        }
    }
    let csr = read_mxcsr();
    write_mxcsr(old);
    map_mxcsr_flags(csr)
}

/// Accumulate `acc[j] += sum_k a_row[k] * b[k*cols + j]` for as many column blocks as the
/// backend supports; returns the first unprocessed column.
pub(crate) fn i8_row_mac(
    a_row: &[i8],
    b_rows: &[i8],
    cols: usize,
    acc: &mut [i32],
    backend: Backend,
) -> usize {
    let mut j = 0usize;
    if backend == Backend::Avx2 && available(Backend::Avx2) {
        while j + 16 <= cols {
            unsafe {
                let mut lo = _mm256_loadu_si256(acc.as_ptr().add(j).cast());
                let mut hi = _mm256_loadu_si256(acc.as_ptr().add(j + 8).cast());
                for (ki, &av) in a_row.iter().enumerate() {
                    let (plo, phi) =
                        mul_i8_to_i32_pair_avx2(b_rows.as_ptr().add(ki * cols + j), av);
                    lo = _mm256_add_epi32(lo, plo);
                    hi = _mm256_add_epi32(hi, phi);
                }
                _mm256_storeu_si256(acc.as_mut_ptr().add(j).cast(), lo);
                _mm256_storeu_si256(acc.as_mut_ptr().add(j + 8).cast(), hi);
            }
            j += 16;
        }
    }
    if (backend == Backend::Avx2 || backend == Backend::Sse2) && available(Backend::Sse2) {
        while j + 8 <= cols {
            unsafe {
                let mut lo = _mm_loadu_si128(acc.as_ptr().add(j).cast());
                let mut hi = _mm_loadu_si128(acc.as_ptr().add(j + 4).cast());
                for (ki, &av) in a_row.iter().enumerate() {
                    let values = load_i8_as_i16_sse2(b_rows.as_ptr().add(ki * cols + j));
                    let (plo, phi) = mul_i16_to_i32_pair(values, i16::from(av));
                    lo = _mm_add_epi32(lo, plo);
                    hi = _mm_add_epi32(hi, phi);
                }
                _mm_storeu_si128(acc.as_mut_ptr().add(j).cast(), lo);
                _mm_storeu_si128(acc.as_mut_ptr().add(j + 4).cast(), hi);
            }
            j += 8;
        }
    }
    j
}
