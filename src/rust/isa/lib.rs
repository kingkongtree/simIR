// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed RISC-V ISA model: types, decoder/encoder, CSR metadata, profiles, text rendering.
//!
//! This crate is pure data and encoding logic: no state, memory, execution, I/O or
//! environment access. The decoder is the execution path; LLVM is an external build/test
//! oracle only. Raw instruction bytes stay attached to every decoded Instruction for
//! identity, trap tval and future binary IR/caches; semantics live in typed fields.
//!
//! First slice: RV64IM + Zicsr + Zifencei, M-mode system instructions, 32-bit encodings.
//! Later cycles add RVC, A, F/D, B and privileged/debug breadth.
#![forbid(unsafe_code)]

mod extensions;
mod metadata;
mod syntax;

pub use extensions::{fp, rvc, vector, vector_fp};
pub use metadata::csr;
pub(crate) use metadata::profile;
pub(crate) use syntax::{decode, encode, fields, format, types};

pub use csr::Privilege;
pub use decode::{DecodeError, decode};
pub use encode::{EncodeError, encode};
pub use format::format_instruction;
pub use profile::{Extension, ExtensionSet, Profile};
pub use rvc::decode_compressed;
pub use types::{
    AtomicOrdering, CsrAddr, FenceSpec, Imm, Instruction, MemKind, Op, RawInsn, Reg, VecSrc,
    VecWidth, VectorInsn, VectorOp,
};
