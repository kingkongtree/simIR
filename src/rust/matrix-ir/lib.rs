// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Neutral matrix IR dialect (ADR 0066).
//!
//! Small closed semantic middle layer between compiler lowering and the `ame-ztt-v06`,
//! `c950-mme-v06`, and `virt-accel-matrix` backend dialects. The schema borrows Linalg's
//! structured-op vocabulary without depending on MLIR/LLVM or parsing raw MLIR; it is
//! verified fail-closed and renders deterministic presentation text only. The offline
//! Linalg-subset canonical JSON importer lives in `linalg`.
#![forbid(unsafe_code)]

pub mod linalg;
pub mod schema;

pub use linalg::{LINALG_SUBSET_SCHEMA, import_linalg_subset};
pub use schema::{
    AccDType, DType, FenceScope, Layout, MAX_ACC_REGS, MAX_DIM, MAX_OPS, MAX_TILE_REGS, MatrixIr,
    MatrixOp, MatrixOpKind, MemSpace, MmaShape, Resource, Rounding, Shape, golden_i8_gemm,
};
