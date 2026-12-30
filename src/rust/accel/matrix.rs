// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Matrix tile accelerator reference model (ACC-02, ADR 0037).
//!
//! Pure deterministic tile/accumulator types plus a software reference for INT8, BF16
//! and FP32 GEMM-accumulate, transpose and 2D DTCM load/store streaming. No host floating
//! point is used: FP32/BF16 operations are implemented with integer bit arithmetic and
//! round-to-nearest-even, and INT8 accumulation saturates to `i8` at output.
//!
//! The model stays inside the `accel` domain: it is never a CPU hart ISA extension.

use crate::AccelError;

/// Number of matrix tile registers `mt0..mt15`.
pub const MATRIX_TILES: usize = 16;
/// Maximum rows or columns of one tile.
pub const MAX_MATRIX_DIM: u32 = 32;
/// Matrix submodule ABI version reported by the accelerator mailbox.
pub const MATRIX_ABI_VERSION: u32 = 1;

/// Element storage type for matrix tiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElemType {
    I8,
    Bf16,
    Fp32,
}

impl ElemType {
    pub const fn from_u32(value: u32) -> Option<Self> {
        match value {
            0 => Some(Self::I8),
            1 => Some(Self::Bf16),
            2 => Some(Self::Fp32),
            _ => None,
        }
    }

    pub const fn tag(self) -> u32 {
        match self {
            Self::I8 => 0,
            Self::Bf16 => 1,
            Self::Fp32 => 2,
        }
    }

    pub const fn bytes(self) -> u32 {
        match self {
            Self::I8 => 1,
            Self::Bf16 => 2,
            Self::Fp32 => 4,
        }
    }
}

/// Tile shape and element type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileConfig {
    pub elem: ElemType,
    pub rows: u32,
    pub cols: u32,
}

impl TileConfig {
    pub fn new(elem: ElemType, rows: u32, cols: u32) -> Result<Self, AccelError> {
        let config = Self { elem, rows, cols };
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), AccelError> {
        if self.rows == 0
            || self.cols == 0
            || self.rows > MAX_MATRIX_DIM
            || self.cols > MAX_MATRIX_DIM
        {
            return Err(AccelError::TileShape);
        }
        Ok(())
    }

    pub const fn row_bytes(&self) -> u32 {
        self.cols * self.elem.bytes()
    }

    pub fn byte_len(&self) -> usize {
        self.rows as usize * self.row_bytes() as usize
    }
}

/// One matrix tile register with raw little-endian element bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    config: TileConfig,
    configured: bool,
    data: Vec<u8>,
}

impl Tile {
    /// Unconfigured default tile (`1x1` I8, zero data).
    pub fn empty() -> Self {
        Self {
            config: TileConfig {
                elem: ElemType::I8,
                rows: 1,
                cols: 1,
            },
            configured: false,
            data: vec![0; 1],
        }
    }

    pub fn new(config: TileConfig) -> Result<Self, AccelError> {
        config.validate()?;
        Ok(Self {
            config,
            configured: true,
            data: vec![0; config.byte_len()],
        })
    }

    pub fn configure(&mut self, config: TileConfig) -> Result<(), AccelError> {
        config.validate()?;
        self.config = config;
        self.configured = true;
        self.data = vec![0; config.byte_len()];
        Ok(())
    }

    pub const fn config(&self) -> TileConfig {
        self.config
    }

    pub const fn is_configured(&self) -> bool {
        self.configured
    }

    pub fn bytes(&self) -> &[u8] {
        &self.data
    }

    pub(crate) fn from_state_parts(
        config: TileConfig,
        configured: bool,
        data: Vec<u8>,
    ) -> Result<Self, AccelError> {
        config.validate()?;
        if data.len() != config.byte_len() {
            return Err(AccelError::StateCorrupt);
        }
        Ok(Self {
            config,
            configured,
            data,
        })
    }

    fn require_configured(&self) -> Result<(), AccelError> {
        if self.configured {
            Ok(())
        } else {
            Err(AccelError::TileUnconfigured)
        }
    }

    fn elem_offset(&self, row: u32, col: u32) -> Result<usize, AccelError> {
        self.require_configured()?;
        if row >= self.config.rows || col >= self.config.cols {
            return Err(AccelError::MatrixRange);
        }
        let elem = self.config.elem.bytes() as usize;
        Ok((row as usize * self.config.cols as usize + col as usize) * elem)
    }

    pub fn i8_at(&self, row: u32, col: u32) -> Result<i8, AccelError> {
        if self.config.elem != ElemType::I8 {
            return Err(AccelError::TileTypeMismatch);
        }
        let off = self.elem_offset(row, col)?;
        Ok(self.data[off] as i8)
    }

    pub fn bf16_bits_at(&self, row: u32, col: u32) -> Result<u16, AccelError> {
        if self.config.elem != ElemType::Bf16 {
            return Err(AccelError::TileTypeMismatch);
        }
        let off = self.elem_offset(row, col)?;
        Ok(u16::from_le_bytes([self.data[off], self.data[off + 1]]))
    }

    pub fn f32_bits_at(&self, row: u32, col: u32) -> Result<u32, AccelError> {
        if self.config.elem != ElemType::Fp32 {
            return Err(AccelError::TileTypeMismatch);
        }
        let off = self.elem_offset(row, col)?;
        Ok(u32::from_le_bytes([
            self.data[off],
            self.data[off + 1],
            self.data[off + 2],
            self.data[off + 3],
        ]))
    }

    pub fn set_i8(&mut self, row: u32, col: u32, value: i8) -> Result<(), AccelError> {
        if self.config.elem != ElemType::I8 {
            return Err(AccelError::TileTypeMismatch);
        }
        let off = self.elem_offset(row, col)?;
        self.data[off] = value as u8;
        Ok(())
    }

    pub fn set_bf16_bits(&mut self, row: u32, col: u32, bits: u16) -> Result<(), AccelError> {
        if self.config.elem != ElemType::Bf16 {
            return Err(AccelError::TileTypeMismatch);
        }
        let off = self.elem_offset(row, col)?;
        self.data[off..off + 2].copy_from_slice(&bits.to_le_bytes());
        Ok(())
    }

    pub fn set_f32_bits(&mut self, row: u32, col: u32, bits: u32) -> Result<(), AccelError> {
        if self.config.elem != ElemType::Fp32 {
            return Err(AccelError::TileTypeMismatch);
        }
        let off = self.elem_offset(row, col)?;
        self.data[off..off + 4].copy_from_slice(&bits.to_le_bytes());
        Ok(())
    }

    pub fn from_i8(rows: u32, cols: u32, values: &[i8]) -> Result<Self, AccelError> {
        let mut tile = Self::new(TileConfig::new(ElemType::I8, rows, cols)?)?;
        if values.len() != tile.config.byte_len() {
            return Err(AccelError::TileShape);
        }
        for row in 0..rows {
            for col in 0..cols {
                let idx = (row * cols + col) as usize;
                tile.set_i8(row, col, values[idx])?;
            }
        }
        Ok(tile)
    }

    pub fn from_bf16_bits(rows: u32, cols: u32, values: &[u16]) -> Result<Self, AccelError> {
        let mut tile = Self::new(TileConfig::new(ElemType::Bf16, rows, cols)?)?;
        if values.len() != rows as usize * cols as usize {
            return Err(AccelError::TileShape);
        }
        for row in 0..rows {
            for col in 0..cols {
                let idx = (row * cols + col) as usize;
                tile.set_bf16_bits(row, col, values[idx])?;
            }
        }
        Ok(tile)
    }

    pub fn from_f32_bits(rows: u32, cols: u32, values: &[u32]) -> Result<Self, AccelError> {
        let mut tile = Self::new(TileConfig::new(ElemType::Fp32, rows, cols)?)?;
        if values.len() != rows as usize * cols as usize {
            return Err(AccelError::TileShape);
        }
        for row in 0..rows {
            for col in 0..cols {
                let idx = (row * cols + col) as usize;
                tile.set_f32_bits(row, col, values[idx])?;
            }
        }
        Ok(tile)
    }

    fn check_stream_geometry(
        &self,
        len: usize,
        offset: usize,
        stride: usize,
    ) -> Result<(), AccelError> {
        self.require_configured()?;
        let row_bytes = self.config.row_bytes() as usize;
        if stride < row_bytes || !stride.is_multiple_of(4) {
            return Err(AccelError::InvalidStride);
        }
        let last = (self.config.rows as usize - 1)
            .checked_mul(stride)
            .and_then(|v| v.checked_add(row_bytes))
            .ok_or(AccelError::MatrixRange)?;
        let end = offset.checked_add(last).ok_or(AccelError::MatrixRange)?;
        if end > len {
            return Err(AccelError::MatrixRange);
        }
        Ok(())
    }

    /// Pure 2D tile load from a byte buffer with row stride (bytes).
    pub fn load_from_bytes(
        &mut self,
        source: &[u8],
        offset: usize,
        stride: usize,
    ) -> Result<(), AccelError> {
        self.check_stream_geometry(source.len(), offset, stride)?;
        let row_bytes = self.config.row_bytes() as usize;
        for row in 0..self.config.rows as usize {
            let src = offset + row * stride;
            let dst = row * row_bytes;
            self.data[dst..dst + row_bytes].copy_from_slice(&source[src..src + row_bytes]);
        }
        Ok(())
    }

    /// Pure 2D tile store into a byte buffer with row stride (bytes); padding bytes stay.
    pub fn store_to_bytes(
        &self,
        dest: &mut [u8],
        offset: usize,
        stride: usize,
    ) -> Result<(), AccelError> {
        self.check_stream_geometry(dest.len(), offset, stride)?;
        let row_bytes = self.config.row_bytes() as usize;
        for row in 0..self.config.rows as usize {
            let dst = offset + row * stride;
            let src = row * row_bytes;
            dest[dst..dst + row_bytes].copy_from_slice(&self.data[src..src + row_bytes]);
        }
        Ok(())
    }
}

/// Transpose a configured tile (shape swapped, element type preserved).
pub fn transpose_tile(src: &Tile) -> Result<Tile, AccelError> {
    src.require_configured()?;
    let cfg = src.config;
    let mut out = Tile::new(TileConfig::new(cfg.elem, cfg.cols, cfg.rows)?)?;
    for row in 0..cfg.rows {
        for col in 0..cfg.cols {
            let bits = read_elem_bits(src, row, col)?;
            write_elem_bits(&mut out, col, row, bits)?;
        }
    }
    Ok(out)
}

fn read_elem_bits(tile: &Tile, row: u32, col: u32) -> Result<u32, AccelError> {
    match tile.config.elem {
        ElemType::I8 => Ok(u32::from(tile.i8_at(row, col)? as u8)),
        ElemType::Bf16 => Ok(u32::from(tile.bf16_bits_at(row, col)?)),
        ElemType::Fp32 => tile.f32_bits_at(row, col),
    }
}

fn write_elem_bits(tile: &mut Tile, row: u32, col: u32, bits: u32) -> Result<(), AccelError> {
    match tile.config.elem {
        ElemType::I8 => tile.set_i8(row, col, bits as u8 as i8),
        ElemType::Bf16 => tile.set_bf16_bits(row, col, bits as u16),
        ElemType::Fp32 => tile.set_f32_bits(row, col, bits),
    }
}

/// Deterministic scalar GEMM accumulate: `C += A * B` with optional transpose of A/B.
pub fn gemm_accumulate(
    a: &Tile,
    b: &Tile,
    c: &Tile,
    transpose_a: bool,
    transpose_b: bool,
) -> Result<Tile, AccelError> {
    gemm_accumulate_with_backend(a, b, c, transpose_a, transpose_b, hostsimd::Backend::Scalar)
}

/// GEMM accumulate with a host-SIMD backend for the INT8 path; BF16/FP32 and the scalar
/// backend keep the canonical integer/soft-float loop unchanged.
pub fn gemm_accumulate_with_backend(
    a: &Tile,
    b: &Tile,
    c: &Tile,
    transpose_a: bool,
    transpose_b: bool,
    backend: hostsimd::Backend,
) -> Result<Tile, AccelError> {
    a.require_configured()?;
    b.require_configured()?;
    c.require_configured()?;
    if a.config.elem != b.config.elem || a.config.elem != c.config.elem {
        return Err(AccelError::TileTypeMismatch);
    }
    let (a_rows, a_cols) = if transpose_a {
        (a.config.cols, a.config.rows)
    } else {
        (a.config.rows, a.config.cols)
    };
    let (b_rows, b_cols) = if transpose_b {
        (b.config.cols, b.config.rows)
    } else {
        (b.config.rows, b.config.cols)
    };
    if a_cols != b_rows {
        return Err(AccelError::TileShape);
    }
    if c.config.rows != a_rows || c.config.cols != b_cols {
        return Err(AccelError::TileShape);
    }
    let mut out = c.clone();
    if a.config.elem == ElemType::I8 && !backend.is_scalar() {
        let mut a_logical = vec![0i8; (a_rows * a_cols) as usize];
        for i in 0..a_rows {
            for k in 0..a_cols {
                let value = if transpose_a {
                    a.i8_at(k, i)?
                } else {
                    a.i8_at(i, k)?
                };
                a_logical[(i * a_cols + k) as usize] = value;
            }
        }
        let mut b_logical = vec![0i8; (b_rows * b_cols) as usize];
        for k in 0..b_rows {
            for j in 0..b_cols {
                let value = if transpose_b {
                    b.i8_at(j, k)?
                } else {
                    b.i8_at(k, j)?
                };
                b_logical[(k * b_cols + j) as usize] = value;
            }
        }
        let mut acc_row = vec![0i32; b_cols as usize];
        let mut fast_ok = true;
        for i in 0..a_rows {
            for (j, slot) in acc_row.iter_mut().enumerate() {
                *slot = i32::from(c.i8_at(i, j as u32)?);
            }
            let a_row = &a_logical[(i * a_cols) as usize..((i + 1) * a_cols) as usize];
            if !hostsimd::i8_row_mac(a_row, &b_logical, b_cols as usize, &mut acc_row, backend) {
                fast_ok = false;
                break;
            }
            for (j, slot) in acc_row.iter().enumerate() {
                out.set_i8(i, j as u32, (*slot).clamp(-128, 127) as i8)?;
            }
        }
        if fast_ok {
            return Ok(out);
        }
    }
    for i in 0..a_rows {
        for j in 0..b_cols {
            match a.config.elem {
                ElemType::I8 => {
                    let mut acc = i32::from(c.i8_at(i, j)?);
                    for k in 0..a_cols {
                        let av = if transpose_a {
                            a.i8_at(k, i)?
                        } else {
                            a.i8_at(i, k)?
                        };
                        let bv = if transpose_b {
                            b.i8_at(j, k)?
                        } else {
                            b.i8_at(k, j)?
                        };
                        acc = acc.saturating_add(i32::from(av) * i32::from(bv));
                    }
                    out.set_i8(i, j, acc.clamp(-128, 127) as i8)?;
                }
                ElemType::Bf16 => {
                    let mut acc = bf16_to_f32_bits(c.bf16_bits_at(i, j)?);
                    for k in 0..a_cols {
                        let av = if transpose_a {
                            a.bf16_bits_at(k, i)?
                        } else {
                            a.bf16_bits_at(i, k)?
                        };
                        let bv = if transpose_b {
                            b.bf16_bits_at(j, k)?
                        } else {
                            b.bf16_bits_at(k, j)?
                        };
                        let prod = f32_mul(bf16_to_f32_bits(av), bf16_to_f32_bits(bv));
                        acc = f32_add(acc, prod);
                    }
                    out.set_bf16_bits(i, j, f32_to_bf16_bits(acc))?;
                }
                ElemType::Fp32 => {
                    let mut acc = c.f32_bits_at(i, j)?;
                    for k in 0..a_cols {
                        let av = if transpose_a {
                            a.f32_bits_at(k, i)?
                        } else {
                            a.f32_bits_at(i, k)?
                        };
                        let bv = if transpose_b {
                            b.f32_bits_at(j, k)?
                        } else {
                            b.f32_bits_at(k, j)?
                        };
                        let prod = f32_mul(av, bv);
                        acc = f32_add(acc, prod);
                    }
                    out.set_f32_bits(i, j, acc)?;
                }
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Shared deterministic integer-only FP32/BF16 soft-float primitives (ADR 0067).
// ---------------------------------------------------------------------------

pub use matrix_kernel::{bf16_to_f32_bits, f32_add, f32_mul, f32_to_bf16_bits};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soft_float_known_vectors_round_to_nearest_even() {
        assert_eq!(f32_mul(0x3fc0_0000, 0x4000_0000), 0x4040_0000); // 1.5 * 2.0 = 3.0
        assert_eq!(f32_add(0x3f80_0000, 0x4000_0000), 0x4040_0000); // 1.0 + 2.0 = 3.0
        assert_eq!(f32_add(0x3f80_0000, 0xbf00_0000), 0x3f00_0000); // 1.0 - 0.5 = 0.5
        assert_eq!(f32_add(0x3dcc_cccd, 0x3e4c_cccd), 0x3e99_999a); // 0.1 + 0.2
        assert_eq!(f32_mul(0xbfc0_0000, 0x4000_0000), 0xc040_0000); // -1.5 * 2.0 = -3.0
        assert_eq!(f32_mul(0x7f80_0000, 0x0000_0000), 0x7fc0_0000); // inf * 0
        assert_eq!(f32_add(0x7f80_0000, 0xff80_0000), 0x7fc0_0000); // inf + -inf
        assert_eq!(f32_add(0x0000_0001, 0x8000_0001), 0); // min subnormals cancel
        assert_eq!(f32_to_bf16_bits(0x3f80_0000), 0x3f80); // 1.0
        assert_eq!(f32_to_bf16_bits(0x3f80_8000), 0x3f80); // tie to even
        assert_eq!(f32_to_bf16_bits(0x3f81_8000), 0x3f82); // tie to even up
        assert_eq!(bf16_to_f32_bits(0x3fc0), 0x3fc0_0000); // 1.5
    }

    fn assert_i8(tile: &Tile, expected: &[i8]) {
        assert_eq!(tile.config().elem, ElemType::I8);
        let rows = tile.config().rows;
        let cols = tile.config().cols;
        assert_eq!(expected.len(), (rows * cols) as usize);
        for row in 0..rows {
            for col in 0..cols {
                let idx = (row * cols + col) as usize;
                assert_eq!(tile.i8_at(row, col).unwrap(), expected[idx]);
            }
        }
    }

    #[test]
    fn int8_gemm_golden_and_saturation() {
        let a = Tile::from_i8(2, 2, &[1, 2, 3, 4]).unwrap();
        let b = Tile::from_i8(2, 2, &[5, 6, 7, 8]).unwrap();
        let c = Tile::from_i8(2, 2, &[0, 0, 0, 0]).unwrap();
        let out = gemm_accumulate(&a, &b, &c, false, false).unwrap();
        assert_i8(&out, &[19, 22, 43, 50]);
        // Accumulate into a non-zero C tile.
        let c2 = Tile::from_i8(2, 2, &[1, 1, 1, 1]).unwrap();
        let out2 = gemm_accumulate(&a, &b, &c2, false, false).unwrap();
        assert_i8(&out2, &[20, 23, 44, 51]);
        // INT8 output saturates.
        let hi = Tile::from_i8(1, 1, &[100]).unwrap();
        let two = Tile::from_i8(1, 1, &[2]).unwrap();
        let zero = Tile::from_i8(1, 1, &[0]).unwrap();
        assert_i8(
            &gemm_accumulate(&hi, &two, &zero, false, false).unwrap(),
            &[127],
        );
        let lo = Tile::from_i8(1, 1, &[-100]).unwrap();
        assert_i8(
            &gemm_accumulate(&lo, &two, &zero, false, false).unwrap(),
            &[-128],
        );
    }

    #[test]
    fn fp32_gemm_golden_and_transpose_flags() {
        let f = |v: f32| v.to_bits();
        let a = Tile::from_f32_bits(2, 2, &[f(1.0), f(2.0), f(3.0), f(4.0)]).unwrap();
        let b = Tile::from_f32_bits(2, 2, &[f(5.0), f(6.0), f(7.0), f(8.0)]).unwrap();
        let c = Tile::from_f32_bits(2, 2, &[f(0.0), f(0.0), f(0.0), f(0.0)]).unwrap();
        let out = gemm_accumulate(&a, &b, &c, false, false).unwrap();
        for (row, col, expected) in [(0, 0, 19.0), (0, 1, 22.0), (1, 0, 43.0), (1, 1, 50.0)] {
            assert_eq!(out.f32_bits_at(row, col).unwrap(), f(expected));
        }
        // A^T * B^T with 1x2 and 2x1 boundary shapes.
        let row = Tile::from_f32_bits(1, 2, &[f(1.0), f(2.0)]).unwrap();
        let col = Tile::from_f32_bits(2, 1, &[f(3.0), f(4.0)]).unwrap();
        let scalar = Tile::from_f32_bits(1, 1, &[f(0.0)]).unwrap();
        let out = gemm_accumulate(&row, &col, &scalar, false, false).unwrap();
        assert_eq!(out.f32_bits_at(0, 0).unwrap(), f(11.0));
        let transposed = transpose_tile(&row).unwrap();
        assert_eq!(transposed.config().rows, 2);
        assert_eq!(transposed.config().cols, 1);
        let out_t = gemm_accumulate(&transposed, &transposed, &scalar, false, false);
        assert_eq!(out_t, Err(AccelError::TileShape));
    }

    #[test]
    fn bf16_gemm_golden_and_boundary_shapes() {
        let b = |v: u16| v;
        let a = Tile::from_bf16_bits(
            2,
            2,
            &[b(0x3f80), b(0x4000), b(0x4040), b(0x4080)], // 1,2,3,4
        )
        .unwrap();
        let rhs = Tile::from_bf16_bits(
            2,
            2,
            &[b(0x40a0), b(0x40c0), b(0x40e0), b(0x4100)], // 5,6,7,8
        )
        .unwrap();
        let c = Tile::from_bf16_bits(2, 2, &[0; 4]).unwrap();
        let out = gemm_accumulate(&a, &rhs, &c, false, false).unwrap();
        for (row, col, expected) in [
            (0, 0, 0x4198u16), // 19
            (0, 1, 0x41b0),    // 22
            (1, 0, 0x422c),    // 43
            (1, 1, 0x4248),    // 50
        ] {
            assert_eq!(out.bf16_bits_at(row, col).unwrap(), expected);
        }
        // 1x4 * 4x1 dot product and 4x1 * 1x4 outer product boundaries.
        let dot_a = Tile::from_bf16_bits(1, 4, &[0x3f80, 0x4000, 0x4040, 0x4080]).unwrap();
        let dot_b = Tile::from_bf16_bits(4, 1, &[0x3f80, 0x3f80, 0x3f80, 0x3f80]).unwrap();
        let scalar = Tile::from_bf16_bits(1, 1, &[0]).unwrap();
        let dot = gemm_accumulate(&dot_a, &dot_b, &scalar, false, false).unwrap();
        assert_eq!(dot.bf16_bits_at(0, 0).unwrap(), 0x4120); // 10.0
        let outer_a = Tile::from_bf16_bits(4, 1, &[0x3f80, 0x4000, 0x4040, 0x4080]).unwrap();
        let outer_b = Tile::from_bf16_bits(1, 4, &[0x3f80, 0x4000, 0x4040, 0x4080]).unwrap();
        let outer_c = Tile::from_bf16_bits(4, 4, &[0; 16]).unwrap();
        let outer = gemm_accumulate(&outer_a, &outer_b, &outer_c, false, false).unwrap();
        assert_eq!(outer.bf16_bits_at(3, 3).unwrap(), 0x4180); // 16.0
    }

    #[test]
    fn tile_load_store_streaming_preserves_stride_padding() {
        let mut tile = Tile::new(TileConfig::new(ElemType::I8, 2, 2).unwrap()).unwrap();
        let source = [1u8, 2, 0xee, 0xee, 3, 4, 0xee, 0xee];
        tile.load_from_bytes(&source, 0, 4).unwrap();
        assert_i8(&tile, &[1, 2, 3, 4]);
        let mut dest = [0xaau8; 8];
        tile.store_to_bytes(&mut dest, 0, 4).unwrap();
        assert_eq!(dest, [1, 2, 0xaa, 0xaa, 3, 4, 0xaa, 0xaa]);
        assert_eq!(
            tile.load_from_bytes(&source, 0, 2),
            Err(AccelError::InvalidStride)
        );
        assert_eq!(
            tile.load_from_bytes(&source, 0, 8),
            Err(AccelError::MatrixRange)
        );
    }

    #[test]
    fn matrix_validation_errors_fail_closed() {
        assert_eq!(
            TileConfig::new(ElemType::I8, 0, 1),
            Err(AccelError::TileShape)
        );
        assert_eq!(
            TileConfig::new(ElemType::Fp32, 33, 1),
            Err(AccelError::TileShape)
        );
        let empty = Tile::empty();
        assert_eq!(transpose_tile(&empty), Err(AccelError::TileUnconfigured));
        let a = Tile::from_i8(2, 2, &[1; 4]).unwrap();
        let b = Tile::from_i8(2, 2, &[1; 4]).unwrap();
        let bf = Tile::from_bf16_bits(2, 2, &[0; 4]).unwrap();
        assert_eq!(
            gemm_accumulate(&a, &b, &bf, false, false),
            Err(AccelError::TileTypeMismatch)
        );
        assert_eq!(
            gemm_accumulate(&a, &b, &Tile::from_i8(3, 2, &[0; 6]).unwrap(), false, false),
            Err(AccelError::TileShape)
        );
    }

    #[test]
    fn int8_gemm_host_simd_backends_match_scalar_reference() {
        let mut backends = vec![hostsimd::Backend::Scalar];
        for backend in [hostsimd::Backend::Sse2, hostsimd::Backend::Avx2] {
            if backend.is_available() {
                backends.push(backend);
            }
        }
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
        ];
        for (rows, inner, cols) in shapes {
            for transpose_a in [false, true] {
                for transpose_b in [false, true] {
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
                    let a = Tile::from_i8(a_dims.0, a_dims.1, &a_vals).unwrap();
                    let b = Tile::from_i8(b_dims.0, b_dims.1, &b_vals).unwrap();
                    let c = Tile::from_i8(rows, cols, &c_vals).unwrap();
                    let want = gemm_accumulate(&a, &b, &c, transpose_a, transpose_b).unwrap();
                    for &backend in &backends {
                        let got = gemm_accumulate_with_backend(
                            &a,
                            &b,
                            &c,
                            transpose_a,
                            transpose_b,
                            backend,
                        )
                        .unwrap();
                        assert_eq!(
                            got,
                            want,
                            "backend {} shape {rows}x{inner}x{cols} ta={transpose_a} tb={transpose_b}",
                            backend.name()
                        );
                    }
                }
            }
        }
    }
}
