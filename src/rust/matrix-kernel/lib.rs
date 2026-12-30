// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Host matrix kernel leaf for the PERF-16 AME/MME pilot subset (ADR 0067).
//!
//! This bounded, unsafe-free leaf crate provides the scalar canonical model and x86
//! INT8 fast path over raw row-major element buffers using [`matrix_ir::DType`] and
//! [`matrix_ir::MmaShape`]. INT8 accumulates in i32 and saturates to i8; BF16/FP32 use
//! the shared integer-only RNE soft-float primitives; transpose flags follow the neutral
//! matrix IR. Scalar and host-SIMD paths are byte-identical. No host floating point, no
//! default runtime path, and no CPU profile/encoding claim is made here.
#![forbid(unsafe_code)]

pub mod softfloat;

pub use softfloat::{bf16_to_f32_bits, f32_add, f32_mul, f32_to_bf16_bits};

use hostsimd::Backend;
use matrix_ir::{DType, MmaShape};

/// Fail-closed kernel error set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KernelError {
    /// Zero dimension or dimension equation mismatch.
    Shape,
    /// Buffer length does not match the declared shape/dtype.
    Buffer,
    /// Arithmetic mode/type is not supported by the v0.1 pilot subset.
    Unsupported,
}

/// Select the backend actually used for the dtype; non-INT8 or unavailable x86 backends
/// deterministically fall back to scalar.
pub fn active_backend(dtype: DType, requested: Backend) -> Backend {
    if dtype == DType::I8 && !requested.is_scalar() && requested.is_available() {
        requested
    } else {
        Backend::Scalar
    }
}

fn matrix_len(dtype: DType, rows: u32, cols: u32) -> Result<usize, KernelError> {
    if rows == 0 || cols == 0 {
        return Err(KernelError::Shape);
    }
    let elems = rows.checked_mul(cols).ok_or(KernelError::Shape)? as usize;
    elems
        .checked_mul(dtype.bytes() as usize)
        .ok_or(KernelError::Buffer)
}

fn load_i8(data: &[u8], index: usize) -> i8 {
    data[index] as i8
}

fn store_i8(data: &mut [u8], index: usize, value: i32) {
    data[index] = value.clamp(-128, 127) as i8 as u8;
}

fn load_u16(data: &[u8], index: usize) -> u16 {
    let off = index * 2;
    u16::from_le_bytes([data[off], data[off + 1]])
}

fn store_u16(data: &mut [u8], index: usize, value: u16) {
    let off = index * 2;
    data[off..off + 2].copy_from_slice(&value.to_le_bytes());
}

fn load_u32(data: &[u8], index: usize) -> u32 {
    let off = index * 4;
    u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}

fn store_u32(data: &mut [u8], index: usize, value: u32) {
    let off = index * 4;
    data[off..off + 4].copy_from_slice(&value.to_le_bytes());
}

/// Accumulate `C += A * B` (or `C = A * B` when `accumulate` is false) over row-major
/// element buffers.
///
/// `A` is `a_rows x a_cols` and `B` is `b_rows x b_cols`; the transposed logical shapes
/// must match `shape{m,n,k}` and `C` is `m x n`. Returns the backend actually used:
/// SSE2/AVX2 only for INT8 when available and within the hostsimd bounds, otherwise
/// deterministic scalar fallback. All arithmetic is integer-only and byte-exact.
#[allow(clippy::too_many_arguments)]
pub fn gemm_accumulate(
    dtype: DType,
    shape: MmaShape,
    a: &[u8],
    a_rows: u32,
    a_cols: u32,
    b: &[u8],
    b_rows: u32,
    b_cols: u32,
    c: &mut [u8],
    transpose_a: bool,
    transpose_b: bool,
    accumulate: bool,
    backend: Backend,
) -> Result<Backend, KernelError> {
    if shape.m == 0 || shape.n == 0 || shape.k == 0 {
        return Err(KernelError::Shape);
    }
    if a.len() != matrix_len(dtype, a_rows, a_cols)?
        || b.len() != matrix_len(dtype, b_rows, b_cols)?
        || c.len() != matrix_len(dtype, shape.m, shape.n)?
    {
        return Err(KernelError::Buffer);
    }
    let a_logical_rows = if transpose_a { a_cols } else { a_rows };
    let a_logical_cols = if transpose_a { a_rows } else { a_cols };
    let b_logical_rows = if transpose_b { b_cols } else { b_rows };
    let b_logical_cols = if transpose_b { b_rows } else { b_cols };
    if a_logical_rows != shape.m
        || a_logical_cols != shape.k
        || b_logical_rows != shape.k
        || b_logical_cols != shape.n
    {
        return Err(KernelError::Shape);
    }
    let rows = shape.m as usize;
    let cols = shape.n as usize;
    let inner = shape.k as usize;

    if dtype == DType::I8 {
        let chosen = active_backend(dtype, backend);
        if !chosen.is_scalar() && inner <= 32 && cols <= 32 {
            let mut a_logical = vec![0i8; rows * inner];
            for i in 0..rows {
                for kk in 0..inner {
                    let index = if transpose_a {
                        kk * a_cols as usize + i
                    } else {
                        i * a_cols as usize + kk
                    };
                    a_logical[i * inner + kk] = load_i8(a, index);
                }
            }
            let mut b_logical = vec![0i8; inner * cols];
            for kk in 0..inner {
                for j in 0..cols {
                    let index = if transpose_b {
                        j * b_cols as usize + kk
                    } else {
                        kk * b_cols as usize + j
                    };
                    b_logical[kk * cols + j] = load_i8(b, index);
                }
            }
            let mut out = vec![0u8; c.len()];
            let mut fast_ok = true;
            let mut acc_row = vec![0i32; cols];
            for i in 0..rows {
                for (j, slot) in acc_row.iter_mut().enumerate() {
                    *slot = if accumulate {
                        i32::from(load_i8(c, i * cols + j))
                    } else {
                        0
                    };
                }
                let a_row = &a_logical[i * inner..(i + 1) * inner];
                if !hostsimd::i8_row_mac(a_row, &b_logical, cols, &mut acc_row, chosen) {
                    fast_ok = false;
                    break;
                }
                for (j, slot) in acc_row.iter().enumerate() {
                    store_i8(&mut out, i * cols + j, *slot);
                }
            }
            if fast_ok {
                c.copy_from_slice(&out);
                return Ok(chosen);
            }
        }
        for i in 0..rows {
            for j in 0..cols {
                let mut acc = if accumulate {
                    i32::from(load_i8(c, i * cols + j))
                } else {
                    0
                };
                for kk in 0..inner {
                    let a_idx = if transpose_a {
                        kk * a_cols as usize + i
                    } else {
                        i * a_cols as usize + kk
                    };
                    let b_idx = if transpose_b {
                        j * b_cols as usize + kk
                    } else {
                        kk * b_cols as usize + j
                    };
                    let av = load_i8(a, a_idx);
                    let bv = load_i8(b, b_idx);
                    acc = acc.saturating_add(i32::from(av) * i32::from(bv));
                }
                store_i8(c, i * cols + j, acc);
            }
        }
        return Ok(Backend::Scalar);
    }

    for i in 0..rows {
        for j in 0..cols {
            let out_index = i * cols + j;
            match dtype {
                DType::Bf16 => {
                    let mut acc = if accumulate {
                        bf16_to_f32_bits(load_u16(c, out_index))
                    } else {
                        0
                    };
                    for kk in 0..inner {
                        let a_idx = if transpose_a {
                            kk * a_cols as usize + i
                        } else {
                            i * a_cols as usize + kk
                        };
                        let b_idx = if transpose_b {
                            j * b_cols as usize + kk
                        } else {
                            kk * b_cols as usize + j
                        };
                        let av = bf16_to_f32_bits(load_u16(a, a_idx));
                        let bv = bf16_to_f32_bits(load_u16(b, b_idx));
                        let prod = f32_mul(av, bv);
                        acc = f32_add(acc, prod);
                    }
                    store_u16(c, out_index, f32_to_bf16_bits(acc));
                }
                DType::Fp32 => {
                    let mut acc = if accumulate {
                        load_u32(c, out_index)
                    } else {
                        0
                    };
                    for kk in 0..inner {
                        let a_idx = if transpose_a {
                            kk * a_cols as usize + i
                        } else {
                            i * a_cols as usize + kk
                        };
                        let b_idx = if transpose_b {
                            j * b_cols as usize + kk
                        } else {
                            kk * b_cols as usize + j
                        };
                        let av = load_u32(a, a_idx);
                        let bv = load_u32(b, b_idx);
                        let prod = f32_mul(av, bv);
                        acc = f32_add(acc, prod);
                    }
                    store_u32(c, out_index, acc);
                }
                DType::I8 => unreachable!(),
            }
        }
    }
    Ok(Backend::Scalar)
}

/// Transpose a row-major `rows x cols` element buffer into `cols x rows`.
pub fn transpose(
    dtype: DType,
    src: &[u8],
    rows: u32,
    cols: u32,
    dst: &mut [u8],
) -> Result<(), KernelError> {
    let width = dtype.bytes() as usize;
    if src.len() != matrix_len(dtype, rows, cols)? || dst.len() != matrix_len(dtype, cols, rows)? {
        return Err(KernelError::Buffer);
    }
    for row in 0..rows as usize {
        for col in 0..cols as usize {
            let src_off = (row * cols as usize + col) * width;
            let dst_off = (col * rows as usize + row) * width;
            dst[dst_off..dst_off + width].copy_from_slice(&src[src_off..src_off + width]);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_ir::{MmaShape, golden_i8_gemm};

    fn available_backends() -> Vec<Backend> {
        let mut list = vec![Backend::Scalar];
        for backend in [Backend::Sse2, Backend::Avx2] {
            if backend.is_available() && !list.contains(&backend) {
                list.push(backend);
            }
        }
        list
    }

    fn i8_bytes(values: &[i8]) -> Vec<u8> {
        values.iter().map(|value| *value as u8).collect()
    }

    fn u16_bytes(values: &[u16]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }

    fn u32_bytes(values: &[u32]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }

    #[test]
    fn soft_float_known_vectors_round_to_nearest_even() {
        assert_eq!(f32_mul(0x3fc0_0000, 0x4000_0000), 0x4040_0000);
        assert_eq!(f32_add(0x3f80_0000, 0x4000_0000), 0x4040_0000);
        assert_eq!(f32_add(0x3f80_0000, 0xbf00_0000), 0x3f00_0000);
        assert_eq!(f32_add(0x3dcc_cccd, 0x3e4c_cccd), 0x3e99_999a);
        assert_eq!(f32_mul(0xbfc0_0000, 0x4000_0000), 0xc040_0000);
        assert_eq!(f32_mul(0x7f80_0000, 0x0000_0000), 0x7fc0_0000);
        assert_eq!(f32_add(0x7f80_0000, 0xff80_0000), 0x7fc0_0000);
        assert_eq!(f32_add(0x0000_0001, 0x8000_0001), 0);
        assert_eq!(f32_to_bf16_bits(0x3f80_0000), 0x3f80);
        assert_eq!(f32_to_bf16_bits(0x3f80_8000), 0x3f80);
        assert_eq!(f32_to_bf16_bits(0x3f81_8000), 0x3f82);
        assert_eq!(bf16_to_f32_bits(0x3fc0), 0x3fc0_0000);
    }

    #[test]
    fn shared_golden_matches_neutral_shape_and_int8_saturation() {
        let golden = golden_i8_gemm();
        let mma = golden
            .ops
            .iter()
            .find_map(|op| match &op.kind {
                matrix_ir::MatrixOpKind::Mma { shape, .. } => Some(*shape),
                _ => None,
            })
            .expect("golden mma op");
        assert_eq!(mma, MmaShape::new(2, 2, 2));
        let a = i8_bytes(&[1, 2, 3, 4]);
        let b = i8_bytes(&[5, 6, 7, 8]);
        let mut c = vec![0u8; 4];
        let backend = gemm_accumulate(
            DType::I8,
            mma,
            &a,
            2,
            2,
            &b,
            2,
            2,
            &mut c,
            false,
            false,
            false,
            Backend::Scalar,
        )
        .unwrap();
        assert_eq!(backend, Backend::Scalar);
        assert_eq!(c, i8_bytes(&[19, 22, 43, 50]));

        let a = i8_bytes(&[100]);
        let b = i8_bytes(&[2]);
        let mut c = i8_bytes(&[0]);
        gemm_accumulate(
            DType::I8,
            MmaShape::new(1, 1, 1),
            &a,
            1,
            1,
            &b,
            1,
            1,
            &mut c,
            false,
            false,
            false,
            Backend::Scalar,
        )
        .unwrap();
        assert_eq!(c, i8_bytes(&[127]));

        let mut c = i8_bytes(&[1, 1, 1, 1]);
        let a = i8_bytes(&[1, 2, 3, 4]);
        let b = i8_bytes(&[5, 6, 7, 8]);
        gemm_accumulate(
            DType::I8,
            MmaShape::new(2, 2, 2),
            &a,
            2,
            2,
            &b,
            2,
            2,
            &mut c,
            false,
            false,
            true,
            Backend::Scalar,
        )
        .unwrap();
        assert_eq!(c, i8_bytes(&[20, 23, 44, 51]));
    }

    #[test]
    fn bf16_and_fp32_goldens_and_transpose_flags() {
        let bf_a = u16_bytes(&[0x3f80, 0x4000, 0x4040, 0x4080]);
        let bf_b = u16_bytes(&[0x40a0, 0x40c0, 0x40e0, 0x4100]);
        let mut bf_c = u16_bytes(&[0, 0, 0, 0]);
        gemm_accumulate(
            DType::Bf16,
            MmaShape::new(2, 2, 2),
            &bf_a,
            2,
            2,
            &bf_b,
            2,
            2,
            &mut bf_c,
            false,
            false,
            false,
            Backend::Scalar,
        )
        .unwrap();
        assert_eq!(bf_c, u16_bytes(&[0x4198, 0x41b0, 0x422c, 0x4248]));

        let f = |value: f32| value.to_bits();
        let fp_a = u32_bytes(&[f(1.0), f(2.0), f(3.0), f(4.0)]);
        let fp_b = u32_bytes(&[f(5.0), f(6.0), f(7.0), f(8.0)]);
        let mut fp_c = u32_bytes(&[f(0.0); 4]);
        gemm_accumulate(
            DType::Fp32,
            MmaShape::new(2, 2, 2),
            &fp_a,
            2,
            2,
            &fp_b,
            2,
            2,
            &mut fp_c,
            false,
            false,
            false,
            Backend::Scalar,
        )
        .unwrap();
        assert_eq!(fp_c, u32_bytes(&[f(19.0), f(22.0), f(43.0), f(50.0)]));

        let row = u32_bytes(&[f(1.0), f(2.0)]);
        let col = u32_bytes(&[f(3.0), f(4.0)]);
        let mut scalar = u32_bytes(&[f(0.0)]);
        gemm_accumulate(
            DType::Fp32,
            MmaShape::new(1, 1, 2),
            &row,
            1,
            2,
            &col,
            2,
            1,
            &mut scalar,
            false,
            false,
            false,
            Backend::Scalar,
        )
        .unwrap();
        assert_eq!(scalar, u32_bytes(&[f(11.0)]));

        let mut transposed = vec![0u8; 2 * 4];
        transpose(DType::Fp32, &row, 1, 2, &mut transposed).unwrap();
        assert_eq!(transposed, u32_bytes(&[f(1.0), f(2.0)]));
        let mut rows = vec![0u8; 2 * 2];
        transpose(DType::I8, &i8_bytes(&[1, 2, 3, 4]), 2, 2, &mut rows).unwrap();
        assert_eq!(rows, i8_bytes(&[1, 3, 2, 4]));
    }

    #[test]
    fn scalar_and_host_simd_paths_are_byte_identical() {
        let backends = available_backends();
        let mut state = 0x1357_9bdf_2468_ace0u64;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 32) as i8
        };
        let shapes = [
            (1, 1, 1),
            (1, 4, 1),
            (4, 1, 4),
            (2, 3, 4),
            (7, 5, 9),
            (16, 17, 18),
            (32, 32, 32),
            (4, 2, 33),
        ];
        for (rows, inner, cols) in shapes {
            for transpose_a in [false, true] {
                for transpose_b in [false, true] {
                    for accumulate in [false, true] {
                        let a_dims = if transpose_a {
                            (inner, rows)
                        } else {
                            (rows, inner)
                        };
                        let b_dims = if transpose_b {
                            (cols, inner)
                        } else {
                            (inner, cols)
                        };
                        let a_vals: Vec<i8> = (0..a_dims.0 * a_dims.1).map(|_| next()).collect();
                        let b_vals: Vec<i8> = (0..b_dims.0 * b_dims.1).map(|_| next()).collect();
                        let c_vals: Vec<i8> = (0..rows * cols).map(|_| next()).collect();
                        let a = i8_bytes(&a_vals);
                        let b = i8_bytes(&b_vals);
                        let c_seed = i8_bytes(&c_vals);
                        let shape = MmaShape::new(rows, cols, inner);
                        let mut want = c_seed.clone();
                        gemm_accumulate(
                            DType::I8,
                            shape,
                            &a,
                            a_dims.0,
                            a_dims.1,
                            &b,
                            b_dims.0,
                            b_dims.1,
                            &mut want,
                            transpose_a,
                            transpose_b,
                            accumulate,
                            Backend::Scalar,
                        )
                        .unwrap();
                        for &backend in &backends {
                            let mut got = c_seed.clone();
                            gemm_accumulate(
                                DType::I8,
                                shape,
                                &a,
                                a_dims.0,
                                a_dims.1,
                                &b,
                                b_dims.0,
                                b_dims.1,
                                &mut got,
                                transpose_a,
                                transpose_b,
                                accumulate,
                                backend,
                            )
                            .unwrap();
                            assert_eq!(
                                got,
                                want,
                                "backend {} shape {rows}x{inner}x{cols} ta={transpose_a} tb={transpose_b} acc={accumulate}",
                                backend.name()
                            );
                        }
                    }
                }
            }
        }
        assert_eq!(active_backend(DType::Fp32, Backend::Avx2), Backend::Scalar);
    }

    #[test]
    fn fallback_beyond_hostsimd_bounds_is_scalar_and_deterministic() {
        let shape = MmaShape::new(4, 33, 2);
        let a = i8_bytes(&[1; 8]);
        let b = i8_bytes(&[2; 66]);
        let mut first = i8_bytes(&[0; 4 * 33]);
        let mut second = first.clone();
        let backend = gemm_accumulate(
            DType::I8,
            shape,
            &a,
            4,
            2,
            &b,
            2,
            33,
            &mut first,
            false,
            false,
            false,
            if Backend::Avx2.is_available() {
                Backend::Avx2
            } else {
                Backend::Scalar
            },
        )
        .unwrap();
        assert_eq!(backend, Backend::Scalar);
        gemm_accumulate(
            DType::I8,
            shape,
            &a,
            4,
            2,
            &b,
            2,
            33,
            &mut second,
            false,
            false,
            false,
            Backend::Scalar,
        )
        .unwrap();
        assert_eq!(first, second);
        assert!(first.iter().all(|byte| *byte == 4));
    }

    #[test]
    fn shape_buffer_and_zero_dimension_errors_fail_closed() {
        let mut c = vec![0u8; 4];
        assert_eq!(
            gemm_accumulate(
                DType::I8,
                MmaShape::new(2, 2, 0),
                &[0; 4],
                2,
                2,
                &[0; 4],
                2,
                2,
                &mut c,
                false,
                false,
                false,
                Backend::Scalar,
            ),
            Err(KernelError::Shape)
        );
        assert_eq!(
            gemm_accumulate(
                DType::I8,
                MmaShape::new(2, 2, 2),
                &[0; 8],
                2,
                4,
                &[0; 4],
                2,
                2,
                &mut c,
                false,
                false,
                false,
                Backend::Scalar,
            ),
            Err(KernelError::Shape)
        );
        assert_eq!(
            gemm_accumulate(
                DType::I8,
                MmaShape::new(2, 2, 2),
                &[0; 3],
                2,
                2,
                &[0; 4],
                2,
                2,
                &mut c,
                false,
                false,
                false,
                Backend::Scalar,
            ),
            Err(KernelError::Buffer)
        );
        assert_eq!(
            transpose(DType::I8, &[0; 4], 2, 2, &mut [0; 3]),
            Err(KernelError::Buffer)
        );
    }

    #[test]
    fn ame_pilot_golden_matches_scalar_and_hostsimd_paths() {
        let golden = hex_bytes(
            "5b5d5f616360626466686567696b6d6a6c5e616467606366696c65686b6e716a6c7063676b6064686c7065696d71756a696b6d5e605d5f616365626466686a67696c6f72645d606366696265686b6e67696d7175795d6165696d62666a6e726766686a6c6e6b5c5e60625f616365676466696c6f726b6e6063665f6265686b64666a6e72766b6f73666a5f63676b6f64636567696b686a6c6e5f5c5e606264616366696c6f686b6e71745c5f6265686163676b6f73686c7074786d6064686c6160626466686567696b6d6a6c5d5f615e606366696c65686b6e716a6d7062655e6064686c7065696d71756a6e7276695e5d5f616365626466686a67696b6d6f5b",
        );
        let shape = MmaShape::new(16, 16, 16);
        let a_vals: Vec<i8> = (0..256).map(|i| ((i % 3) + 1) as i8).collect();
        let b_vals: Vec<i8> = (0..256).map(|i| ((i % 5) + 1) as i8).collect();
        let bias: Vec<i32> = (0..256).map(|i| i % 17).collect();
        let a = i8_bytes(&a_vals);
        let b = i8_bytes(&b_vals);
        let mut reference = vec![0u8; 256];
        for &backend in &available_backends() {
            let mut raw = vec![0u8; 256];
            let used = gemm_accumulate(
                DType::I8,
                shape,
                &a,
                16,
                16,
                &b,
                16,
                16,
                &mut raw,
                false,
                false,
                false,
                backend,
            )
            .unwrap();
            assert_eq!(used, active_backend(DType::I8, backend));
            // This workload's INT8 GEMM values (75..121) fit the host leaf's i8 output
            // and the AME INT32 accumulator without saturation; bias/ReLU/truncate is the
            // shared epilogue outside the kernel.
            let mut epilogue = Vec::with_capacity(256);
            for idx in 0..256 {
                let acc = raw[idx] as i8 as i32;
                assert!((75..=121).contains(&acc), "raw acc {acc}");
                let total = acc + bias[idx];
                assert!((0..=255).contains(&total));
                epilogue.push((total & 0xff) as u8);
            }
            assert_eq!(epilogue, golden, "backend {}", backend.name());
            if backend == Backend::Scalar {
                reference = raw;
            } else {
                assert_eq!(
                    raw,
                    reference,
                    "backend {} diverged from scalar",
                    backend.name()
                );
            }
        }

        // BF16 and FP32 all-ones 16x16x16: ISA-13 FP subset expectation is 16.0.
        let bf_ones: Vec<u8> = (0..256).flat_map(|_| 0x3f80u16.to_le_bytes()).collect();
        let mut bf_c = vec![0u8; 256 * 2];
        let used = gemm_accumulate(
            DType::Bf16,
            shape,
            &bf_ones,
            16,
            16,
            &bf_ones,
            16,
            16,
            &mut bf_c,
            false,
            false,
            false,
            Backend::Scalar,
        )
        .unwrap();
        assert_eq!(used, Backend::Scalar);
        assert!(
            bf_c.chunks(2)
                .all(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]) == 0x4180)
        );
        let fp_one = 1.0f32.to_bits().to_le_bytes();
        let fp_ones: Vec<u8> = (0..256).flat_map(|_| fp_one).collect();
        let mut fp_c = vec![0u8; 256 * 4];
        let used = gemm_accumulate(
            DType::Fp32,
            shape,
            &fp_ones,
            16,
            16,
            &fp_ones,
            16,
            16,
            &mut fp_c,
            false,
            false,
            false,
            Backend::Scalar,
        )
        .unwrap();
        assert_eq!(used, Backend::Scalar);
        assert!(
            fp_c.chunks(4).all(|chunk| {
                u32::from_le_bytes(chunk.try_into().unwrap()) == 16.0f32.to_bits()
            })
        );
    }

    fn hex_bytes(hex: &str) -> Vec<u8> {
        hex.as_bytes()
            .chunks(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }
}
