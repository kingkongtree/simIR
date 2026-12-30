// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Optional bit-exact host-SIMD integer kernels (ACC-03, ADR 0038) plus a bounded
//! FP32 16x16 tile FMA kernel used by the AME Ztt pilot host path (v0.6).
//!
//! This leaf crate has no project dependency and exposes only safe functions. The
//! canonical scalar reference stays in the callers (`accel` vector/matrix models and
//! `hart` RVV/AME execution); callers select a [`Backend`] only under the L2 semantic tier
//! and only after [`Backend::detect`] reports a usable host feature. Every kernel returns
//! `false` when its inputs or the requested backend cannot be handled so the caller can
//! keep the scalar path. Integer kernels use wrapping integer arithmetic; the FP32 tile
//! kernel only runs when AVX2+FMA is available, returns the sticky RISC-V FP flags from
//! the host MXCSR exception bits, and falls back to the caller's canonical soft-float
//! loop otherwise.
//!
//! `unsafe` is confined to the x86_64 intrinsic module; the crate itself denies it.
#![deny(unsafe_code)]

#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
mod x86;

/// Selected host-SIMD backend.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Backend {
    #[default]
    Scalar,
    Sse2,
    Avx2,
}

impl Backend {
    /// Deterministic selection from probed feature flags (used by [`Self::detect`] and tests).
    pub const fn select(avx2: bool, sse2: bool) -> Self {
        if avx2 {
            Self::Avx2
        } else if sse2 {
            Self::Sse2
        } else {
            Self::Scalar
        }
    }

    /// Runtime feature probe. Non-x86 hosts and x86 hosts without usable features get
    /// [`Backend::Scalar`].
    pub fn detect() -> Self {
        #[cfg(target_arch = "x86_64")]
        {
            let avx2 = std::arch::is_x86_feature_detected!("avx2");
            let sse2 = std::arch::is_x86_feature_detected!("sse2");
            Self::select(avx2, sse2)
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            Self::Scalar
        }
    }

    pub const fn is_scalar(self) -> bool {
        matches!(self, Self::Scalar)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Scalar => "scalar",
            Self::Sse2 => "sse2",
            Self::Avx2 => "avx2",
        }
    }

    /// True when this backend can run on the current host.
    pub fn is_available(self) -> bool {
        match self {
            Self::Scalar => true,
            #[cfg(target_arch = "x86_64")]
            Self::Sse2 => std::arch::is_x86_feature_detected!("sse2"),
            #[cfg(target_arch = "x86_64")]
            Self::Avx2 => std::arch::is_x86_feature_detected!("avx2"),
            #[cfg(not(target_arch = "x86_64"))]
            Self::Sse2 | Self::Avx2 => false,
        }
    }
}

/// Bounded integer vector lane operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VecOp {
    /// `out = a + b`
    Add,
    /// `out = a * b`
    Mul,
    /// `out = a * b + d` (wrapping 32-bit lanes)
    Madd,
}

/// Apply a wrapping 32-bit lane operation over little-endian lane byte slices.
///
/// `a`, `b`, `d` and `out` must have equal lengths that are multiples of 4. `d` is ignored
/// for [`VecOp::Add`] and [`VecOp::Mul`]. Returns `false` when the inputs are malformed or
/// the requested backend is unavailable on this host; callers then use their scalar path.
pub fn vec_u32(op: VecOp, a: &[u8], b: &[u8], d: &[u8], out: &mut [u8], backend: Backend) -> bool {
    let len = a.len();
    if len != b.len()
        || len != d.len()
        || len != out.len()
        || !len.is_multiple_of(4)
        || !backend.is_available()
    {
        return false;
    }
    if backend.is_scalar() {
        scalar_vec_u32(op, a, b, d, out);
        return true;
    }
    #[cfg(target_arch = "x86_64")]
    let done = x86::vec_u32(op, a, b, d, out, backend);
    #[cfg(not(target_arch = "x86_64"))]
    let done = 0;
    scalar_vec_u32_range(op, a, b, d, out, done..len);
    true
}

/// Scalar reference for [`vec_u32`] over a byte range.
fn scalar_vec_u32_range(
    op: VecOp,
    a: &[u8],
    b: &[u8],
    d: &[u8],
    out: &mut [u8],
    range: std::ops::Range<usize>,
) {
    for off in range.step_by(4) {
        let av = u32::from_le_bytes([a[off], a[off + 1], a[off + 2], a[off + 3]]);
        let bv = u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]]);
        let value = match op {
            VecOp::Add => av.wrapping_add(bv),
            VecOp::Mul => av.wrapping_mul(bv),
            VecOp::Madd => {
                let dv = u32::from_le_bytes([d[off], d[off + 1], d[off + 2], d[off + 3]]);
                av.wrapping_mul(bv).wrapping_add(dv)
            }
        };
        out[off..off + 4].copy_from_slice(&value.to_le_bytes());
    }
}

fn scalar_vec_u32(op: VecOp, a: &[u8], b: &[u8], d: &[u8], out: &mut [u8]) {
    let len = a.len();
    scalar_vec_u32_range(op, a, b, d, out, 0..len);
}

/// Accumulate one INT8 GEMM row: for each column `j`, `acc[j] += sum_k a_row[k] * b[k][j]`.
///
/// `a_row.len() == k`, `b_rows.len() == k * cols`, `acc.len() == cols`; the model bounds
/// `k, cols <= 32`, so the wrapping `i32` accumulation is identical to the scalar
/// saturating step. Returns `false` when shapes are out of contract or the requested
/// backend is unavailable; callers then keep the scalar row loop.
pub fn i8_row_mac(
    a_row: &[i8],
    b_rows: &[i8],
    cols: usize,
    acc: &mut [i32],
    backend: Backend,
) -> bool {
    let k = a_row.len();
    if k > 32
        || cols > 32
        || acc.len() != cols
        || b_rows.len() != k.saturating_mul(cols)
        || !backend.is_available()
    {
        return false;
    }
    if backend.is_scalar() {
        scalar_i8_row_mac(a_row, b_rows, cols, acc, 0..cols);
        return true;
    }
    #[cfg(target_arch = "x86_64")]
    let done = x86::i8_row_mac(a_row, b_rows, cols, acc, backend);
    #[cfg(not(target_arch = "x86_64"))]
    let done = 0;
    scalar_i8_row_mac(a_row, b_rows, cols, acc, done..cols);
    true
}

fn scalar_i8_row_mac(
    a_row: &[i8],
    b_rows: &[i8],
    cols: usize,
    acc: &mut [i32],
    range: std::ops::Range<usize>,
) {
    for (j, slot) in acc.iter_mut().enumerate().take(range.end).skip(range.start) {
        let mut sum = *slot;
        for (ki, &av) in a_row.iter().enumerate() {
            let bv = b_rows[ki * cols + j];
            sum = sum.wrapping_add(i32::from(av) * i32::from(bv));
        }
        *slot = sum;
    }
}

fn tile_finite(bytes: &[u8]) -> bool {
    for i in (0..bytes.len()).step_by(4) {
        let bits = u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
        if bits & 0x7f80_0000 == 0x7f80_0000 {
            return false;
        }
    }
    true
}

/// Accumulate one FP32 16x16 GEMM tile: `C[i*16+j] += sum_k A[i*16+k] * B[k*16+j]`.
///
/// `a`, `b` and `c` are little-endian float32 byte slices of exactly 1024 bytes
/// (row-major 16x16). On success returns `true`, stores the result in `c`, and writes the
/// union of the host FMA RISC-V flags (`NX=1, DZ=2, OF=4, UF=8, NV=16`) to `out_flags`.
/// Only the AVX2+FMA backend is implemented; other backends or hosts return `false` so
/// the caller keeps the exact scalar `isa::fp::fma_f32` loop.
pub fn f32_mmulacc_16x16(
    a: &[u8],
    b: &[u8],
    c: &mut [u8],
    out_flags: &mut u8,
    backend: Backend,
) -> bool {
    if a.len() != 1024 || b.len() != 1024 || c.len() != 1024 || !backend.is_available() {
        return false;
    }
    if backend.is_scalar() || !tile_finite(a) || !tile_finite(b) || !tile_finite(c) {
        return false;
    }
    #[cfg(target_arch = "x86_64")]
    {
        if let Some(flags) = x86::f32_mmulacc_16x16(a, b, c, backend) {
            *out_flags = flags;
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backends() -> Vec<Backend> {
        let mut list = vec![Backend::Scalar];
        for backend in [Backend::Sse2, Backend::Avx2] {
            if backend.is_available() {
                list.push(backend);
            }
        }
        list
    }

    fn next(state: &mut u64) -> u64 {
        *state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        *state
    }

    #[test]
    fn feature_selection_falls_back_to_scalar() {
        assert_eq!(Backend::select(true, true), Backend::Avx2);
        assert_eq!(Backend::select(true, false), Backend::Avx2);
        assert_eq!(Backend::select(false, true), Backend::Sse2);
        assert_eq!(Backend::select(false, false), Backend::Scalar);
        let detected = Backend::detect();
        assert!(detected.is_available(), "detected backend must be usable");
        assert!(Backend::Scalar.is_available());
    }

    #[test]
    fn unavailable_backend_reports_fallback() {
        for backend in [Backend::Sse2, Backend::Avx2] {
            if !backend.is_available() {
                let a = [1u8; 16];
                let mut out = [0u8; 16];
                assert!(!vec_u32(VecOp::Add, &a, &a, &a, &mut out, backend));
                let mut acc = [0i32; 4];
                assert!(!i8_row_mac(&[1, 2], &[3, 4, 5, 6], 2, &mut acc, backend));
            }
        }
    }

    #[test]
    fn f32_mmulacc_matches_scalar_fused_and_flags() {
        let mut a = [0u8; 1024];
        let mut b = [0u8; 1024];
        let mut c0 = [0u8; 1024];
        let mut state = 0x1234_5678_9abc_def1u64;
        for idx in 0..256 {
            let av = (((next(&mut state) >> 11) as f32 / (1u64 << 53) as f32) - 0.5) * 3.0;
            let bv = (((next(&mut state) >> 11) as f32 / (1u64 << 53) as f32) - 0.5) * 3.0;
            let cv = (((next(&mut state) >> 11) as f32 / (1u64 << 53) as f32) - 0.5) * 3.0;
            a[idx * 4..idx * 4 + 4].copy_from_slice(&av.to_le_bytes());
            b[idx * 4..idx * 4 + 4].copy_from_slice(&bv.to_le_bytes());
            c0[idx * 4..idx * 4 + 4].copy_from_slice(&cv.to_le_bytes());
        }
        let mut reference = c0;
        for i in 0..16 {
            for j in 0..16 {
                let mut value =
                    f32::from_le_bytes(reference[(i * 16 + j) * 4..][..4].try_into().unwrap());
                for k in 0..16 {
                    let av = f32::from_le_bytes(a[(i * 16 + k) * 4..][..4].try_into().unwrap());
                    let bv = f32::from_le_bytes(b[(k * 16 + j) * 4..][..4].try_into().unwrap());
                    value = av.mul_add(bv, value);
                }
                reference[(i * 16 + j) * 4..][..4].copy_from_slice(&value.to_le_bytes());
            }
        }
        for backend in backends() {
            let mut c = c0;
            let mut flags = 0u8;
            let ok = f32_mmulacc_16x16(&a, &b, &mut c, &mut flags, backend);
            if backend.is_scalar() {
                assert!(!ok);
                continue;
            }
            if !ok {
                continue;
            }
            assert_eq!(c, reference, "backend {}", backend.name());
            assert_ne!(flags & 1, 0, "random inexact tile should set NX");
        }
        let mut nan_in = a;
        nan_in[0..4].copy_from_slice(&f32::NAN.to_le_bytes());
        for backend in backends() {
            let mut c = c0;
            let mut flags = 0u8;
            assert!(!f32_mmulacc_16x16(&nan_in, &b, &mut c, &mut flags, backend));
        }
        // Exact identity tile: A=I, B arbitrary, C zero -> flags stay clear.
        let mut ident = [0u8; 1024];
        for i in 0..16 {
            let v = 1.0f32.to_le_bytes();
            ident[(i * 16 + i) * 4..][..4].copy_from_slice(&v);
        }
        for backend in backends() {
            let mut c = [0u8; 1024];
            let mut flags = 0xffu8;
            if f32_mmulacc_16x16(&ident, &b, &mut c, &mut flags, backend) {
                assert_eq!(flags, 0);
                assert_eq!(c, b);
            }
        }
    }

    #[test]
    fn vec_u32_matches_scalar_over_generators() {
        let mut state = 0x0123_4567_89ab_cdefu64;
        for len in [0usize, 4, 8, 12, 16, 20, 32, 36, 64, 100] {
            for op in [VecOp::Add, VecOp::Mul, VecOp::Madd] {
                for _ in 0..64 {
                    let a: Vec<u8> = (0..len).map(|_| next(&mut state) as u8).collect();
                    let b: Vec<u8> = (0..len).map(|_| next(&mut state) as u8).collect();
                    let d: Vec<u8> = (0..len).map(|_| next(&mut state) as u8).collect();
                    let mut want = vec![0u8; len];
                    assert!(vec_u32(op, &a, &b, &d, &mut want, Backend::Scalar));
                    for backend in backends() {
                        let mut got = vec![0u8; len];
                        assert!(
                            vec_u32(op, &a, &b, &d, &mut got, backend),
                            "backend {} len {len}",
                            backend.name()
                        );
                        assert_eq!(got, want, "op {op:?} backend {} len {len}", backend.name());
                    }
                }
            }
        }
        assert!(!vec_u32(
            VecOp::Add,
            &[0; 5],
            &[0; 5],
            &[0; 5],
            &mut [0; 5],
            Backend::Scalar
        ));
    }

    #[test]
    fn i8_row_mac_matches_scalar_over_generators() {
        let mut state = 0xdead_beef_cafe_babeu64;
        for k in [0usize, 1, 3, 7, 16, 32] {
            for cols in [0usize, 1, 4, 7, 8, 15, 16, 17, 31, 32] {
                for _ in 0..16 {
                    let a: Vec<i8> = (0..k).map(|_| next(&mut state) as i8).collect();
                    let b: Vec<i8> = (0..k * cols).map(|_| next(&mut state) as i8).collect();
                    let base: Vec<i32> = (0..cols)
                        .map(|_| i32::from(next(&mut state) as i8))
                        .collect();
                    let mut want = base.clone();
                    assert!(i8_row_mac(&a, &b, cols, &mut want, Backend::Scalar));
                    for backend in backends() {
                        let mut got = base.clone();
                        assert!(
                            i8_row_mac(&a, &b, cols, &mut got, backend),
                            "backend {} k {k} cols {cols}",
                            backend.name()
                        );
                        assert_eq!(got, want, "backend {} k {k} cols {cols}", backend.name());
                    }
                }
            }
        }
        let mut acc = [0i32; 2];
        assert!(!i8_row_mac(
            &[1; 33],
            &[1; 66],
            2,
            &mut acc,
            Backend::Scalar
        ));
        assert!(!i8_row_mac(&[1; 2], &[1; 4], 3, &mut acc, Backend::Scalar));
    }
}
