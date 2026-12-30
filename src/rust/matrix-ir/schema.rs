// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Neutral matrix IR dialect schema (ADR 0066).
//!
//! This is the closed semantic middle between compiler lowering and the three backend
//! dialects (`ame-ztt-v06`, `c950-mme-v06`, `virt-accel-matrix`). It borrows Linalg's
//! structured-op vocabulary (named ops, static iteration domain/shape, layout/exchange
//! descriptors, explicit storage movement) but never embeds MLIR/LLVM, regions, SSA, or
//! arbitrary payload code. Backends own encoding/transport constraints in their lowering.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use dialect::{DialectId, Render, Verify, VerifyError, Version};

/// Maximum accepted number of ops in one neutral document.
pub const MAX_OPS: usize = 4096;
/// Schema-level dimension bound; backend lowerings enforce tighter hardware limits.
pub const MAX_DIM: u32 = 4096;
/// Maximum tile register index plus one (`tile_reg[0..15]`).
pub const MAX_TILE_REGS: u8 = 16;
/// Maximum accumulator register index plus one (`acc_reg[0..15]`).
pub const MAX_ACC_REGS: u8 = 16;

/// Element storage type of a neutral matrix op.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DType {
    I8,
    Bf16,
    Fp32,
}

impl DType {
    pub const fn name(self) -> &'static str {
        match self {
            Self::I8 => "i8",
            Self::Bf16 => "bf16",
            Self::Fp32 => "fp32",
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

/// Accumulator type of a matrix multiply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AccDType {
    I32,
    Fp32,
}

impl AccDType {
    pub const fn name(self) -> &'static str {
        match self {
            Self::I32 => "i32",
            Self::Fp32 => "fp32",
        }
    }
}

/// Arithmetic rounding mode. Integer products require `Exact`; float products require an
/// explicit IEEE mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rounding {
    Exact,
    Rne,
    Rtz,
    Rdn,
    Rup,
}

impl Rounding {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Rne => "rne",
            Self::Rtz => "rtz",
            Self::Rdn => "rdn",
            Self::Rup => "rup",
        }
    }
}

/// Element layout within a memory or tile resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Layout {
    RowMajor,
    ColMajor,
}

impl Layout {
    pub const fn name(self) -> &'static str {
        match self {
            Self::RowMajor => "row_major",
            Self::ColMajor => "col_major",
        }
    }
}

/// Abstract memory space for neutral resource references.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MemSpace {
    Shared,
    Itcm,
    Dtcm,
}

impl MemSpace {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::Itcm => "itcm",
            Self::Dtcm => "dtcm",
        }
    }
}

/// Fence ordering scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FenceScope {
    Device,
    Matrix,
    System,
}

impl FenceScope {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::Matrix => "matrix",
            Self::System => "system",
        }
    }
}

/// Abstract storage reference: tile/accumulator register or memory space offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Resource {
    TileReg(u8),
    AccReg(u8),
    Mem { space: MemSpace, offset: u32 },
}

impl Resource {
    pub const fn is_register(self) -> bool {
        matches!(self, Self::TileReg(_) | Self::AccReg(_))
    }

    pub fn render(self) -> String {
        match self {
            Self::TileReg(index) => format!("tile_reg[{index}]"),
            Self::AccReg(index) => format!("acc_reg[{index}]"),
            Self::Mem { space, offset } => format!("mem[{}:{offset}]", space.name()),
        }
    }
}

/// Two-dimensional shape for load/store/transpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    pub rows: u32,
    pub cols: u32,
}

impl Shape {
    pub const fn new(rows: u32, cols: u32) -> Self {
        Self { rows, cols }
    }
}

/// Matrix multiply shape `m x n x k`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MmaShape {
    pub m: u32,
    pub n: u32,
    pub k: u32,
}

impl MmaShape {
    pub const fn new(m: u32, n: u32, k: u32) -> Self {
        Self { m, n, k }
    }
}

/// Closed v0.1 neutral matrix operation set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatrixOpKind {
    Load {
        dst: Resource,
        src: Resource,
        shape: Shape,
        dtype: DType,
        layout: Layout,
    },
    Store {
        src: Resource,
        dst: Resource,
        shape: Shape,
        dtype: DType,
        layout: Layout,
    },
    Mma {
        dst: Resource,
        lhs: Resource,
        rhs: Resource,
        shape: MmaShape,
        dtype: DType,
        acc: AccDType,
        rounding: Rounding,
        transpose_a: bool,
        transpose_b: bool,
        accumulate: bool,
    },
    Transpose {
        dst: Resource,
        src: Resource,
        rows: u32,
        cols: u32,
        dtype: DType,
        layout: Layout,
    },
    Fence {
        targets: Vec<u32>,
        scope: FenceScope,
    },
}

/// One neutral op with a stable document-local id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatrixOp {
    pub id: u32,
    pub kind: MatrixOpKind,
}

impl MatrixOp {
    pub fn new(id: u32, kind: MatrixOpKind) -> Self {
        Self { id, kind }
    }
}

/// Neutral matrix IR document (`matrix-ir` 0.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatrixIr {
    pub dialect: DialectId,
    pub version: Version,
    pub ops: Vec<MatrixOp>,
}

impl Default for MatrixIr {
    fn default() -> Self {
        Self::new()
    }
}

impl MatrixIr {
    pub const DIALECT: &'static str = "matrix-ir";
    pub const VERSION: Version = Version::new(0, 1);

    pub fn new() -> Self {
        Self {
            dialect: DialectId::new(Self::DIALECT),
            version: Self::VERSION,
            ops: Vec::new(),
        }
    }

    pub fn from_ops(ops: Vec<MatrixOp>) -> Self {
        Self {
            dialect: DialectId::new(Self::DIALECT),
            version: Self::VERSION,
            ops,
        }
    }

    pub fn push(&mut self, op: MatrixOp) -> &mut Self {
        self.ops.push(op);
        self
    }

    pub fn push_op(&mut self, kind: MatrixOpKind) -> u32 {
        let id = self.ops.len() as u32;
        self.ops.push(MatrixOp::new(id, kind));
        id
    }
}

/// Shared golden neutral sequence used by backend lowering tests (ADR 0066):
/// two 2x2 INT8 tile loads, one INT8->INT32 GEMM into `tile_reg[2]`, a transpose to
/// `tile_reg[3]`, a store to shared memory, and a fence over the data ops.
pub fn golden_i8_gemm() -> MatrixIr {
    let load = |id: u32, tile: u8, offset: u32| {
        MatrixOp::new(
            id,
            MatrixOpKind::Load {
                dst: Resource::TileReg(tile),
                src: Resource::Mem {
                    space: MemSpace::Dtcm,
                    offset,
                },
                shape: Shape::new(2, 2),
                dtype: DType::I8,
                layout: Layout::RowMajor,
            },
        )
    };
    MatrixIr::from_ops(vec![
        load(0, 0, 0),
        load(1, 1, 4),
        MatrixOp::new(
            2,
            MatrixOpKind::Mma {
                dst: Resource::TileReg(2),
                lhs: Resource::TileReg(0),
                rhs: Resource::TileReg(1),
                shape: MmaShape::new(2, 2, 2),
                dtype: DType::I8,
                acc: AccDType::I32,
                rounding: Rounding::Exact,
                transpose_a: false,
                transpose_b: false,
                accumulate: false,
            },
        ),
        MatrixOp::new(
            3,
            MatrixOpKind::Transpose {
                dst: Resource::TileReg(3),
                src: Resource::TileReg(2),
                rows: 2,
                cols: 2,
                dtype: DType::I8,
                layout: Layout::RowMajor,
            },
        ),
        MatrixOp::new(
            4,
            MatrixOpKind::Store {
                src: Resource::TileReg(3),
                dst: Resource::Mem {
                    space: MemSpace::Shared,
                    offset: 64,
                },
                shape: Shape::new(2, 2),
                dtype: DType::I8,
                layout: Layout::RowMajor,
            },
        ),
        MatrixOp::new(
            5,
            MatrixOpKind::Fence {
                targets: vec![2, 3, 4],
                scope: FenceScope::Device,
            },
        ),
    ])
}

fn check_dim(value: u32, path: &str, name: &str) -> Result<(), VerifyError> {
    if value == 0 || value > MAX_DIM {
        return Err(VerifyError::out_of_range(
            format!("{path}.{name}"),
            format!("dimension must be in 1..={MAX_DIM}"),
        ));
    }
    Ok(())
}

fn check_resource(resource: Resource, path: &str) -> Result<(), VerifyError> {
    match resource {
        Resource::TileReg(index) if index < MAX_TILE_REGS => Ok(()),
        Resource::TileReg(index) => Err(VerifyError::out_of_range(
            path,
            format!("tile_reg[{index}] is outside 0..{MAX_TILE_REGS}"),
        )),
        Resource::AccReg(index) if index < MAX_ACC_REGS => Ok(()),
        Resource::AccReg(index) => Err(VerifyError::out_of_range(
            path,
            format!("acc_reg[{index}] is outside 0..{MAX_ACC_REGS}"),
        )),
        Resource::Mem { .. } => Ok(()),
    }
}

fn check_register(resource: Resource, path: &str) -> Result<(), VerifyError> {
    check_resource(resource, path)?;
    if resource.is_register() {
        Ok(())
    } else {
        Err(VerifyError::invalid(
            path,
            "expected a tile or accumulator register resource",
        ))
    }
}

fn check_memory(resource: Resource, path: &str) -> Result<(), VerifyError> {
    check_resource(resource, path)?;
    if matches!(resource, Resource::Mem { .. }) {
        Ok(())
    } else {
        Err(VerifyError::invalid(path, "expected a memory resource"))
    }
}

impl Verify for MatrixIr {
    fn verify(&self) -> Result<(), VerifyError> {
        if self.dialect != DialectId::new(Self::DIALECT) {
            return Err(VerifyError::new(
                dialect::VerifyErrorKind::UnknownDialect,
                "dialect",
                format!("expected {}, got {}", Self::DIALECT, self.dialect),
            ));
        }
        if self.version != Self::VERSION {
            return Err(VerifyError::new(
                dialect::VerifyErrorKind::UnsupportedVersion,
                "version",
                format!("supported {}, got {}", Self::VERSION, self.version),
            ));
        }
        if self.ops.len() > MAX_OPS {
            return Err(VerifyError::out_of_range(
                "ops",
                format!("too many ops (limit {MAX_OPS})"),
            ));
        }
        for (index, op) in self.ops.iter().enumerate() {
            let path = format!("ops[{index}]");
            if op.id != index as u32 {
                return Err(VerifyError::new(
                    dialect::VerifyErrorKind::Duplicate,
                    format!("{path}.id"),
                    format!("expected contiguous id {}, got {}", index, op.id),
                ));
            }
            match &op.kind {
                MatrixOpKind::Load {
                    dst,
                    src,
                    shape,
                    dtype: _,
                    layout: _,
                } => {
                    check_register(*dst, &format!("{path}.dst"))?;
                    check_memory(*src, &format!("{path}.src"))?;
                    check_dim(shape.rows, &path, "rows")?;
                    check_dim(shape.cols, &path, "cols")?;
                }
                MatrixOpKind::Store {
                    src,
                    dst,
                    shape,
                    dtype: _,
                    layout: _,
                } => {
                    check_register(*src, &format!("{path}.src"))?;
                    check_memory(*dst, &format!("{path}.dst"))?;
                    check_dim(shape.rows, &path, "rows")?;
                    check_dim(shape.cols, &path, "cols")?;
                }
                MatrixOpKind::Mma {
                    dst,
                    lhs,
                    rhs,
                    shape,
                    dtype,
                    acc,
                    rounding,
                    transpose_a: _,
                    transpose_b: _,
                    accumulate: _,
                } => {
                    check_register(*dst, &format!("{path}.dst"))?;
                    check_register(*lhs, &format!("{path}.lhs"))?;
                    check_register(*rhs, &format!("{path}.rhs"))?;
                    check_dim(shape.m, &path, "m")?;
                    check_dim(shape.n, &path, "n")?;
                    check_dim(shape.k, &path, "k")?;
                    let arithmetic = match (*dtype, *acc, *rounding) {
                        (DType::I8, AccDType::I32, Rounding::Exact) => Ok(()),
                        (DType::I8, _, _) => Err(VerifyError::invalid(
                            path,
                            "i8 mma requires acc i32 and rounding exact",
                        )),
                        (DType::Bf16 | DType::Fp32, AccDType::Fp32, Rounding::Exact) => {
                            Err(VerifyError::invalid(
                                path,
                                "float mma requires an explicit IEEE rounding mode",
                            ))
                        }
                        (DType::Bf16 | DType::Fp32, AccDType::Fp32, _) => Ok(()),
                        (DType::Bf16 | DType::Fp32, AccDType::I32, _) => {
                            Err(VerifyError::invalid(path, "float mma requires acc fp32"))
                        }
                    };
                    arithmetic?;
                }
                MatrixOpKind::Transpose {
                    dst,
                    src,
                    rows,
                    cols,
                    dtype: _,
                    layout: _,
                } => {
                    check_register(*dst, &format!("{path}.dst"))?;
                    check_register(*src, &format!("{path}.src"))?;
                    check_dim(*rows, &path, "rows")?;
                    check_dim(*cols, &path, "cols")?;
                }
                MatrixOpKind::Fence { targets, scope: _ } => {
                    if targets.is_empty() {
                        return Err(VerifyError::invalid(
                            format!("{path}.targets"),
                            "fence must name at least one prior op id",
                        ));
                    }
                    let mut seen = BTreeSet::new();
                    for (index, target) in targets.iter().enumerate() {
                        let target_path = format!("{path}.targets[{index}]");
                        if !seen.insert(*target) {
                            return Err(VerifyError::duplicate(
                                target_path,
                                "duplicate fence target",
                            ));
                        }
                        if *target >= op.id {
                            return Err(VerifyError::out_of_range(
                                target_path,
                                format!("fence target {target} must reference a prior op id"),
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

fn render_kind(kind: &MatrixOpKind, out: &mut String) {
    match kind {
        MatrixOpKind::Load {
            dst,
            src,
            shape,
            dtype,
            layout,
        } => {
            let _ = writeln!(
                out,
                "  load {} <- {} shape={}x{} dtype={} layout={}",
                dst.render(),
                src.render(),
                shape.rows,
                shape.cols,
                dtype.name(),
                layout.name()
            );
        }
        MatrixOpKind::Store {
            src,
            dst,
            shape,
            dtype,
            layout,
        } => {
            let _ = writeln!(
                out,
                "  store {} -> {} shape={}x{} dtype={} layout={}",
                src.render(),
                dst.render(),
                shape.rows,
                shape.cols,
                dtype.name(),
                layout.name()
            );
        }
        MatrixOpKind::Mma {
            dst,
            lhs,
            rhs,
            shape,
            dtype,
            acc,
            rounding,
            transpose_a,
            transpose_b,
            accumulate,
        } => {
            let _ = writeln!(
                out,
                "  mma {} = {} x {} shape={}x{}x{} dtype={} acc={} rounding={} transpose_a={} \
                 transpose_b={} accumulate={}",
                dst.render(),
                lhs.render(),
                rhs.render(),
                shape.m,
                shape.n,
                shape.k,
                dtype.name(),
                acc.name(),
                rounding.name(),
                transpose_a,
                transpose_b,
                accumulate
            );
        }
        MatrixOpKind::Transpose {
            dst,
            src,
            rows,
            cols,
            dtype,
            layout,
        } => {
            let _ = writeln!(
                out,
                "  transpose {} <- {} shape={}x{} dtype={} layout={}",
                dst.render(),
                src.render(),
                rows,
                cols,
                dtype.name(),
                layout.name()
            );
        }
        MatrixOpKind::Fence { targets, scope } => {
            let rendered: Vec<String> = targets.iter().map(u32::to_string).collect();
            let _ = writeln!(
                out,
                "  fence targets=[{}] scope={}",
                rendered.join(","),
                scope.name()
            );
        }
    }
}

impl Render for MatrixIr {
    fn render(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "dialect {} version {}", self.dialect, self.version);
        let _ = writeln!(
            out,
            "ops {} ids 0..{}",
            self.ops.len(),
            self.ops.len().saturating_sub(1)
        );
        for op in &self.ops {
            let _ = write!(out, "op {}:", op.id);
            render_kind(&op.kind, &mut out);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn golden_sequence_verifies_and_renders_deterministically() {
        let ir = golden_i8_gemm();
        ir.verify().unwrap();
        let text = ir.render();
        assert!(text.contains("dialect matrix-ir version 0.1"));
        assert!(text.contains("load tile_reg[0] <- mem[dtcm:0] shape=2x2 dtype=i8"));
        assert!(text.contains("mma tile_reg[2] = tile_reg[0] x tile_reg[1] shape=2x2x2"));
        assert!(text.contains("transpose tile_reg[3] <- tile_reg[2] shape=2x2"));
        assert!(text.contains("store tile_reg[3] -> mem[shared:64]"));
        assert!(text.contains("fence targets=[2,3,4] scope=device"));
        assert_eq!(text, ir.clone().render());
    }

    #[test]
    fn envelope_rejects_wrong_dialect_and_version() {
        let mut ir = golden_i8_gemm();
        ir.dialect = DialectId::new("other");
        assert!(matches!(
            ir.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::UnknownDialect,
                ..
            })
        ));
        let mut ir = golden_i8_gemm();
        ir.version = Version::new(0, 2);
        assert!(matches!(
            ir.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::UnsupportedVersion,
                ..
            })
        ));
    }

    #[test]
    fn op_ids_must_be_contiguous_and_unique() {
        let mut ir = golden_i8_gemm();
        ir.ops[1].id = 5;
        assert!(matches!(
            ir.verify(),
            Err(VerifyError {
                kind: dialect::VerifyErrorKind::Duplicate,
                ..
            })
        ));
    }

    #[test]
    fn shape_and_resource_bounds_fail_closed() {
        let mut ir = MatrixIr::new();
        ir.push_op(MatrixOpKind::Load {
            dst: Resource::TileReg(16),
            src: Resource::Mem {
                space: MemSpace::Dtcm,
                offset: 0,
            },
            shape: Shape::new(1, 1),
            dtype: DType::I8,
            layout: Layout::RowMajor,
        });
        assert!(ir.verify().is_err());

        let mut ir = MatrixIr::new();
        ir.push_op(MatrixOpKind::Load {
            dst: Resource::TileReg(0),
            src: Resource::Mem {
                space: MemSpace::Dtcm,
                offset: 0,
            },
            shape: Shape::new(0, 1),
            dtype: DType::I8,
            layout: Layout::RowMajor,
        });
        assert!(ir.verify().is_err());

        let mut ir = MatrixIr::new();
        ir.push_op(MatrixOpKind::Load {
            dst: Resource::Mem {
                space: MemSpace::Dtcm,
                offset: 0,
            },
            src: Resource::AccReg(0),
            shape: Shape::new(1, 1),
            dtype: DType::I8,
            layout: Layout::RowMajor,
        });
        assert!(ir.verify().is_err());
    }

    #[test]
    fn dtype_acc_and_rounding_combinations_are_checked() {
        let mma = |dtype: DType, acc: AccDType, rounding: Rounding| {
            MatrixIr::from_ops(vec![MatrixOp::new(
                0,
                MatrixOpKind::Mma {
                    dst: Resource::TileReg(2),
                    lhs: Resource::TileReg(0),
                    rhs: Resource::TileReg(1),
                    shape: MmaShape::new(2, 2, 2),
                    dtype,
                    acc,
                    rounding,
                    transpose_a: false,
                    transpose_b: false,
                    accumulate: true,
                },
            )])
        };
        assert!(
            mma(DType::I8, AccDType::I32, Rounding::Exact)
                .verify()
                .is_ok()
        );
        assert!(
            mma(DType::I8, AccDType::I32, Rounding::Rne)
                .verify()
                .is_err()
        );
        assert!(
            mma(DType::I8, AccDType::Fp32, Rounding::Exact)
                .verify()
                .is_err()
        );
        assert!(
            mma(DType::Bf16, AccDType::Fp32, Rounding::Rne)
                .verify()
                .is_ok()
        );
        assert!(
            mma(DType::Fp32, AccDType::Fp32, Rounding::Rtz)
                .verify()
                .is_ok()
        );
        assert!(
            mma(DType::Fp32, AccDType::Fp32, Rounding::Exact)
                .verify()
                .is_err()
        );
        assert!(
            mma(DType::Bf16, AccDType::I32, Rounding::Rne)
                .verify()
                .is_err()
        );
    }

    #[test]
    fn fence_targets_must_be_prior_unique_ids() {
        let mut ir = golden_i8_gemm();
        if let MatrixOpKind::Fence { targets, .. } = &mut ir.ops[5].kind {
            *targets = vec![5, 2];
        }
        assert!(ir.verify().is_err());

        let mut ir = golden_i8_gemm();
        if let MatrixOpKind::Fence { targets, .. } = &mut ir.ops[5].kind {
            *targets = vec![2, 2];
        }
        assert!(ir.verify().is_err());

        let mut ir = golden_i8_gemm();
        if let MatrixOpKind::Fence { targets, .. } = &mut ir.ops[5].kind {
            targets.clear();
        }
        assert!(ir.verify().is_err());
    }
}
