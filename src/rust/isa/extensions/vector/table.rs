// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Zve64x OP-V integer function table.
//!
//! One row per `(funct6, funct3)` encoding with the `vm` bit rule. The table is shared by
//! decode (lookup) and encode (reverse lookup); special encodings with fixed `vs1`/`vs2`
//! fields (moves, merges, extensions, mask prefix, viota/vid, whole-register copies) are
//! handled by the dedicated helpers below.

use crate::types::{VecSrc, VectorOp};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VmRule {
    /// `vm` bit is an operand (masked when 0, unmasked when 1).
    Any,
    /// `vm` bit is fixed to 0 (carry-in forms).
    Zero,
    /// `vm` bit is fixed to 1 (mask-logical and vcompress forms).
    One,
}

#[derive(Debug, Clone, Copy)]
pub struct Row {
    pub f6: u8,
    pub f3: u8,
    pub vm: VmRule,
    pub op: VectorOp,
}

macro_rules! rows {
    ($(($f6:expr, $f3:expr, $vm:expr, $op:expr)),* $(,)?) => {
        &[$(Row { f6: $f6, f3: $f3, vm: $vm, op: $op }),*]
    };
}

#[allow(clippy::too_many_lines)]
pub const ROWS: &[Row] = rows![
    // OPIVV (funct3 = 000)
    (0x00, 0, VmRule::Any, VectorOp::Vadd),
    (0x02, 0, VmRule::Any, VectorOp::Vsub),
    (0x04, 0, VmRule::Any, VectorOp::Vminu),
    (0x05, 0, VmRule::Any, VectorOp::Vmin),
    (0x06, 0, VmRule::Any, VectorOp::Vmaxu),
    (0x07, 0, VmRule::Any, VectorOp::Vmax),
    (0x09, 0, VmRule::Any, VectorOp::Vand),
    (0x0a, 0, VmRule::Any, VectorOp::Vor),
    (0x0b, 0, VmRule::Any, VectorOp::Vxor),
    (0x0c, 0, VmRule::Any, VectorOp::Vrgather),
    (0x0e, 0, VmRule::Any, VectorOp::Vrgatherei16),
    (0x10, 0, VmRule::Zero, VectorOp::Vadc),
    (0x11, 0, VmRule::Any, VectorOp::Vmadc),
    (0x12, 0, VmRule::Zero, VectorOp::Vsbc),
    (0x13, 0, VmRule::Any, VectorOp::Vmsbc),
    (0x18, 0, VmRule::Any, VectorOp::Vmseq),
    (0x19, 0, VmRule::Any, VectorOp::Vmsne),
    (0x1a, 0, VmRule::Any, VectorOp::Vmsltu),
    (0x1b, 0, VmRule::Any, VectorOp::Vmslt),
    (0x1c, 0, VmRule::Any, VectorOp::Vmsleu),
    (0x1d, 0, VmRule::Any, VectorOp::Vmsle),
    (0x20, 0, VmRule::Any, VectorOp::Vsaddu),
    (0x21, 0, VmRule::Any, VectorOp::Vsadd),
    (0x22, 0, VmRule::Any, VectorOp::Vssubu),
    (0x23, 0, VmRule::Any, VectorOp::Vssub),
    (0x25, 0, VmRule::Any, VectorOp::Vsll),
    (0x27, 0, VmRule::Any, VectorOp::Vsmul),
    (0x28, 0, VmRule::Any, VectorOp::Vsrl),
    (0x29, 0, VmRule::Any, VectorOp::Vsra),
    (0x2a, 0, VmRule::Any, VectorOp::Vssrl),
    (0x2b, 0, VmRule::Any, VectorOp::Vssra),
    (0x2c, 0, VmRule::Any, VectorOp::Vnsrl),
    (0x2d, 0, VmRule::Any, VectorOp::Vnsra),
    (0x2e, 0, VmRule::Any, VectorOp::Vnclipu),
    (0x2f, 0, VmRule::Any, VectorOp::Vnclip),
    (0x30, 0, VmRule::Any, VectorOp::Vwredsumu),
    (0x31, 0, VmRule::Any, VectorOp::Vwredsum),
    // OPIVX (funct3 = 100)
    (0x00, 4, VmRule::Any, VectorOp::Vadd),
    (0x02, 4, VmRule::Any, VectorOp::Vsub),
    (0x03, 4, VmRule::Any, VectorOp::Vrsub),
    (0x04, 4, VmRule::Any, VectorOp::Vminu),
    (0x05, 4, VmRule::Any, VectorOp::Vmin),
    (0x06, 4, VmRule::Any, VectorOp::Vmaxu),
    (0x07, 4, VmRule::Any, VectorOp::Vmax),
    (0x09, 4, VmRule::Any, VectorOp::Vand),
    (0x0a, 4, VmRule::Any, VectorOp::Vor),
    (0x0b, 4, VmRule::Any, VectorOp::Vxor),
    (0x0c, 4, VmRule::Any, VectorOp::Vrgather),
    (0x0e, 4, VmRule::Any, VectorOp::Vslideup),
    (0x0f, 4, VmRule::Any, VectorOp::Vslidedown),
    (0x10, 4, VmRule::Zero, VectorOp::Vadc),
    (0x11, 4, VmRule::Any, VectorOp::Vmadc),
    (0x12, 4, VmRule::Zero, VectorOp::Vsbc),
    (0x13, 4, VmRule::Any, VectorOp::Vmsbc),
    (0x18, 4, VmRule::Any, VectorOp::Vmseq),
    (0x19, 4, VmRule::Any, VectorOp::Vmsne),
    (0x1a, 4, VmRule::Any, VectorOp::Vmsltu),
    (0x1b, 4, VmRule::Any, VectorOp::Vmslt),
    (0x1c, 4, VmRule::Any, VectorOp::Vmsleu),
    (0x1d, 4, VmRule::Any, VectorOp::Vmsle),
    (0x1e, 4, VmRule::Any, VectorOp::Vmsgtu),
    (0x1f, 4, VmRule::Any, VectorOp::Vmsgt),
    (0x20, 4, VmRule::Any, VectorOp::Vsaddu),
    (0x21, 4, VmRule::Any, VectorOp::Vsadd),
    (0x22, 4, VmRule::Any, VectorOp::Vssubu),
    (0x23, 4, VmRule::Any, VectorOp::Vssub),
    (0x25, 4, VmRule::Any, VectorOp::Vsll),
    (0x27, 4, VmRule::Any, VectorOp::Vsmul),
    (0x28, 4, VmRule::Any, VectorOp::Vsrl),
    (0x29, 4, VmRule::Any, VectorOp::Vsra),
    (0x2a, 4, VmRule::Any, VectorOp::Vssrl),
    (0x2b, 4, VmRule::Any, VectorOp::Vssra),
    (0x2c, 4, VmRule::Any, VectorOp::Vnsrl),
    (0x2d, 4, VmRule::Any, VectorOp::Vnsra),
    (0x2e, 4, VmRule::Any, VectorOp::Vnclipu),
    (0x2f, 4, VmRule::Any, VectorOp::Vnclip),
    // OPIVI (funct3 = 011)
    (0x00, 3, VmRule::Any, VectorOp::Vadd),
    (0x03, 3, VmRule::Any, VectorOp::Vrsub),
    (0x09, 3, VmRule::Any, VectorOp::Vand),
    (0x0a, 3, VmRule::Any, VectorOp::Vor),
    (0x0b, 3, VmRule::Any, VectorOp::Vxor),
    (0x0c, 3, VmRule::Any, VectorOp::Vrgather),
    (0x0e, 3, VmRule::Any, VectorOp::Vslideup),
    (0x0f, 3, VmRule::Any, VectorOp::Vslidedown),
    (0x10, 3, VmRule::Zero, VectorOp::Vadc),
    (0x11, 3, VmRule::Any, VectorOp::Vmadc),
    (0x18, 3, VmRule::Any, VectorOp::Vmseq),
    (0x19, 3, VmRule::Any, VectorOp::Vmsne),
    (0x1c, 3, VmRule::Any, VectorOp::Vmsleu),
    (0x1d, 3, VmRule::Any, VectorOp::Vmsle),
    (0x1e, 3, VmRule::Any, VectorOp::Vmsgtu),
    (0x1f, 3, VmRule::Any, VectorOp::Vmsgt),
    (0x20, 3, VmRule::Any, VectorOp::Vsaddu),
    (0x21, 3, VmRule::Any, VectorOp::Vsadd),
    (0x25, 3, VmRule::Any, VectorOp::Vsll),
    (0x28, 3, VmRule::Any, VectorOp::Vsrl),
    (0x29, 3, VmRule::Any, VectorOp::Vsra),
    (0x2a, 3, VmRule::Any, VectorOp::Vssrl),
    (0x2b, 3, VmRule::Any, VectorOp::Vssra),
    (0x2c, 3, VmRule::Any, VectorOp::Vnsrl),
    (0x2d, 3, VmRule::Any, VectorOp::Vnsra),
    (0x2e, 3, VmRule::Any, VectorOp::Vnclipu),
    (0x2f, 3, VmRule::Any, VectorOp::Vnclip),
    // OPMVV (funct3 = 010)
    (0x00, 2, VmRule::Any, VectorOp::Vredsum),
    (0x01, 2, VmRule::Any, VectorOp::Vredand),
    (0x02, 2, VmRule::Any, VectorOp::Vredor),
    (0x03, 2, VmRule::Any, VectorOp::Vredxor),
    (0x04, 2, VmRule::Any, VectorOp::Vredminu),
    (0x05, 2, VmRule::Any, VectorOp::Vredmin),
    (0x06, 2, VmRule::Any, VectorOp::Vredmaxu),
    (0x07, 2, VmRule::Any, VectorOp::Vredmax),
    (0x08, 2, VmRule::Any, VectorOp::Vaaddu),
    (0x09, 2, VmRule::Any, VectorOp::Vaadd),
    (0x0a, 2, VmRule::Any, VectorOp::Vasubu),
    (0x0b, 2, VmRule::Any, VectorOp::Vasub),
    (0x17, 2, VmRule::One, VectorOp::Vcompress),
    (0x18, 2, VmRule::One, VectorOp::Vmandn),
    (0x19, 2, VmRule::One, VectorOp::Vmand),
    (0x1a, 2, VmRule::One, VectorOp::Vmor),
    (0x1b, 2, VmRule::One, VectorOp::Vmxor),
    (0x1c, 2, VmRule::One, VectorOp::Vmorn),
    (0x1d, 2, VmRule::One, VectorOp::Vmnand),
    (0x1e, 2, VmRule::One, VectorOp::Vmnor),
    (0x1f, 2, VmRule::One, VectorOp::Vmxnor),
    (0x20, 2, VmRule::Any, VectorOp::Vdivu),
    (0x21, 2, VmRule::Any, VectorOp::Vdiv),
    (0x22, 2, VmRule::Any, VectorOp::Vremu),
    (0x23, 2, VmRule::Any, VectorOp::Vrem),
    (0x24, 2, VmRule::Any, VectorOp::Vmulhu),
    (0x25, 2, VmRule::Any, VectorOp::Vmul),
    (0x26, 2, VmRule::Any, VectorOp::Vmulhsu),
    (0x27, 2, VmRule::Any, VectorOp::Vmulh),
    (0x29, 2, VmRule::Any, VectorOp::Vmadd),
    (0x2b, 2, VmRule::Any, VectorOp::Vnmsub),
    (0x2d, 2, VmRule::Any, VectorOp::Vmacc),
    (0x2f, 2, VmRule::Any, VectorOp::Vnmsac),
    (0x30, 2, VmRule::Any, VectorOp::Vwaddu),
    (0x31, 2, VmRule::Any, VectorOp::Vwadd),
    (0x32, 2, VmRule::Any, VectorOp::Vwsubu),
    (0x33, 2, VmRule::Any, VectorOp::Vwsub),
    (0x34, 2, VmRule::Any, VectorOp::VwadduW),
    (0x35, 2, VmRule::Any, VectorOp::VwaddW),
    (0x36, 2, VmRule::Any, VectorOp::VwsubuW),
    (0x37, 2, VmRule::Any, VectorOp::VwsubW),
    (0x38, 2, VmRule::Any, VectorOp::Vwmulu),
    (0x3a, 2, VmRule::Any, VectorOp::Vwmulsu),
    (0x3b, 2, VmRule::Any, VectorOp::Vwmul),
    (0x3c, 2, VmRule::Any, VectorOp::Vwmaccu),
    (0x3d, 2, VmRule::Any, VectorOp::Vwmacc),
    (0x3f, 2, VmRule::Any, VectorOp::Vwmaccsu),
    // OPMVX (funct3 = 110)
    (0x08, 6, VmRule::Any, VectorOp::Vaaddu),
    (0x09, 6, VmRule::Any, VectorOp::Vaadd),
    (0x0a, 6, VmRule::Any, VectorOp::Vasubu),
    (0x0b, 6, VmRule::Any, VectorOp::Vasub),
    (0x0e, 6, VmRule::Any, VectorOp::Vslide1up),
    (0x0f, 6, VmRule::Any, VectorOp::Vslide1down),
    (0x20, 6, VmRule::Any, VectorOp::Vdivu),
    (0x21, 6, VmRule::Any, VectorOp::Vdiv),
    (0x22, 6, VmRule::Any, VectorOp::Vremu),
    (0x23, 6, VmRule::Any, VectorOp::Vrem),
    (0x24, 6, VmRule::Any, VectorOp::Vmulhu),
    (0x25, 6, VmRule::Any, VectorOp::Vmul),
    (0x26, 6, VmRule::Any, VectorOp::Vmulhsu),
    (0x27, 6, VmRule::Any, VectorOp::Vmulh),
    (0x29, 6, VmRule::Any, VectorOp::Vmadd),
    (0x2b, 6, VmRule::Any, VectorOp::Vnmsub),
    (0x2d, 6, VmRule::Any, VectorOp::Vmacc),
    (0x2f, 6, VmRule::Any, VectorOp::Vnmsac),
    (0x30, 6, VmRule::Any, VectorOp::Vwaddu),
    (0x31, 6, VmRule::Any, VectorOp::Vwadd),
    (0x32, 6, VmRule::Any, VectorOp::Vwsubu),
    (0x33, 6, VmRule::Any, VectorOp::Vwsub),
    (0x34, 6, VmRule::Any, VectorOp::VwadduW),
    (0x35, 6, VmRule::Any, VectorOp::VwaddW),
    (0x36, 6, VmRule::Any, VectorOp::VwsubuW),
    (0x37, 6, VmRule::Any, VectorOp::VwsubW),
    (0x38, 6, VmRule::Any, VectorOp::Vwmulu),
    (0x3a, 6, VmRule::Any, VectorOp::Vwmulsu),
    (0x3b, 6, VmRule::Any, VectorOp::Vwmul),
    (0x3c, 6, VmRule::Any, VectorOp::Vwmaccu),
    (0x3d, 6, VmRule::Any, VectorOp::Vwmacc),
    (0x3e, 6, VmRule::Any, VectorOp::Vwmaccus),
    (0x3f, 6, VmRule::Any, VectorOp::Vwmaccsu),
    // OPFVV (funct3 = 001) single-width / widening / FMA / compare / reduction.
    (0x00, 1, VmRule::Any, VectorOp::Vfadd),
    (0x01, 1, VmRule::Any, VectorOp::Vfredusum),
    (0x02, 1, VmRule::Any, VectorOp::Vfsub),
    (0x03, 1, VmRule::Any, VectorOp::Vfredosum),
    (0x04, 1, VmRule::Any, VectorOp::Vfmin),
    (0x05, 1, VmRule::Any, VectorOp::Vfredmin),
    (0x06, 1, VmRule::Any, VectorOp::Vfmax),
    (0x07, 1, VmRule::Any, VectorOp::Vfredmax),
    (0x08, 1, VmRule::Any, VectorOp::Vfsgnj),
    (0x09, 1, VmRule::Any, VectorOp::Vfsgnjn),
    (0x0a, 1, VmRule::Any, VectorOp::Vfsgnjx),
    (0x18, 1, VmRule::Any, VectorOp::Vmfeq),
    (0x19, 1, VmRule::Any, VectorOp::Vmfle),
    (0x1b, 1, VmRule::Any, VectorOp::Vmflt),
    (0x1c, 1, VmRule::Any, VectorOp::Vmfne),
    (0x20, 1, VmRule::Any, VectorOp::Vfdiv),
    (0x24, 1, VmRule::Any, VectorOp::Vfmul),
    (0x28, 1, VmRule::Any, VectorOp::Vfmadd),
    (0x29, 1, VmRule::Any, VectorOp::Vfnmadd),
    (0x2a, 1, VmRule::Any, VectorOp::Vfmsub),
    (0x2b, 1, VmRule::Any, VectorOp::Vfnmsub),
    (0x2c, 1, VmRule::Any, VectorOp::Vfmacc),
    (0x2d, 1, VmRule::Any, VectorOp::Vfnmacc),
    (0x2e, 1, VmRule::Any, VectorOp::Vfmsac),
    (0x2f, 1, VmRule::Any, VectorOp::Vfnmsac),
    (0x30, 1, VmRule::Any, VectorOp::Vfwadd),
    (0x31, 1, VmRule::Any, VectorOp::Vfwredusum),
    (0x32, 1, VmRule::Any, VectorOp::Vfwsub),
    (0x33, 1, VmRule::Any, VectorOp::Vfwredosum),
    (0x34, 1, VmRule::Any, VectorOp::VfwaddW),
    (0x36, 1, VmRule::Any, VectorOp::VfwsubW),
    (0x38, 1, VmRule::Any, VectorOp::Vfwmul),
    (0x3c, 1, VmRule::Any, VectorOp::Vfwmacc),
    (0x3d, 1, VmRule::Any, VectorOp::Vfwnmacc),
    (0x3e, 1, VmRule::Any, VectorOp::Vfwmsac),
    (0x3f, 1, VmRule::Any, VectorOp::Vfwnmsac),
    // OPFVF (funct3 = 101) scalar FP source forms.
    (0x00, 5, VmRule::Any, VectorOp::Vfadd),
    (0x02, 5, VmRule::Any, VectorOp::Vfsub),
    (0x04, 5, VmRule::Any, VectorOp::Vfmin),
    (0x06, 5, VmRule::Any, VectorOp::Vfmax),
    (0x08, 5, VmRule::Any, VectorOp::Vfsgnj),
    (0x09, 5, VmRule::Any, VectorOp::Vfsgnjn),
    (0x0a, 5, VmRule::Any, VectorOp::Vfsgnjx),
    (0x0e, 5, VmRule::Any, VectorOp::Vfslide1up),
    (0x0f, 5, VmRule::Any, VectorOp::Vfslide1down),
    (0x18, 5, VmRule::Any, VectorOp::Vmfeq),
    (0x19, 5, VmRule::Any, VectorOp::Vmfle),
    (0x1b, 5, VmRule::Any, VectorOp::Vmflt),
    (0x1c, 5, VmRule::Any, VectorOp::Vmfne),
    (0x1d, 5, VmRule::Any, VectorOp::Vmfgt),
    (0x1f, 5, VmRule::Any, VectorOp::Vmfge),
    (0x20, 5, VmRule::Any, VectorOp::Vfdiv),
    (0x21, 5, VmRule::Any, VectorOp::Vfrdiv),
    (0x24, 5, VmRule::Any, VectorOp::Vfmul),
    (0x27, 5, VmRule::Any, VectorOp::Vfrsub),
    (0x28, 5, VmRule::Any, VectorOp::Vfmadd),
    (0x29, 5, VmRule::Any, VectorOp::Vfnmadd),
    (0x2a, 5, VmRule::Any, VectorOp::Vfmsub),
    (0x2b, 5, VmRule::Any, VectorOp::Vfnmsub),
    (0x2c, 5, VmRule::Any, VectorOp::Vfmacc),
    (0x2d, 5, VmRule::Any, VectorOp::Vfnmacc),
    (0x2e, 5, VmRule::Any, VectorOp::Vfmsac),
    (0x2f, 5, VmRule::Any, VectorOp::Vfnmsac),
    (0x30, 5, VmRule::Any, VectorOp::Vfwadd),
    (0x32, 5, VmRule::Any, VectorOp::Vfwsub),
    (0x34, 5, VmRule::Any, VectorOp::VfwaddW),
    (0x36, 5, VmRule::Any, VectorOp::VfwsubW),
    (0x38, 5, VmRule::Any, VectorOp::Vfwmul),
    (0x3c, 5, VmRule::Any, VectorOp::Vfwmacc),
    (0x3d, 5, VmRule::Any, VectorOp::Vfwnmacc),
    (0x3e, 5, VmRule::Any, VectorOp::Vfwmsac),
    (0x3f, 5, VmRule::Any, VectorOp::Vfwnmsac),
];

/// Source form implied by a funct3 encoding (0/1/2 vector, 4/6 integer scalar,
/// 5 FP scalar, 3 immediate).
pub fn src_kind_matches(f3: u8, src: VecSrc) -> bool {
    match src {
        VecSrc::Vs(_) => f3 == 0 || f3 == 1 || f3 == 2,
        VecSrc::X(_) => f3 == 4 || f3 == 6,
        VecSrc::F(_) => f3 == 5,
        VecSrc::Imm(_) => f3 == 3,
    }
}

pub fn src_from_fields(f3: u8, vs1: u8) -> Option<VecSrc> {
    match f3 {
        0..=2 => Some(VecSrc::Vs(vs1)),
        4 | 6 => Some(VecSrc::X(vs1)),
        5 => Some(VecSrc::F(vs1)),
        3 => Some(VecSrc::Imm(vs1)),
        _ => None,
    }
}

/// Fixed `vs1` selector for single-source extension and mask-prefix operations.
pub fn fixed_vs1(op: VectorOp) -> Option<u8> {
    match op {
        VectorOp::VzextVf2 => Some(0x06),
        VectorOp::VzextVf4 => Some(0x04),
        VectorOp::VzextVf8 => Some(0x02),
        VectorOp::VsextVf2 => Some(0x07),
        VectorOp::VsextVf4 => Some(0x05),
        VectorOp::VsextVf8 => Some(0x03),
        VectorOp::Vmsbf => Some(0x01),
        VectorOp::Vmsif => Some(0x03),
        VectorOp::Vmsof => Some(0x02),
        VectorOp::Viota => Some(0x10),
        VectorOp::Vid => Some(0x11),
        _ => None,
    }
}

/// Inverse of `fixed_vs1` for decode.
pub fn op_from_fixed_vs1(f6: u8, vs1: u8) -> Option<VectorOp> {
    match (f6, vs1) {
        (0x12, 0x06) => Some(VectorOp::VzextVf2),
        (0x12, 0x04) => Some(VectorOp::VzextVf4),
        (0x12, 0x02) => Some(VectorOp::VzextVf8),
        (0x12, 0x07) => Some(VectorOp::VsextVf2),
        (0x12, 0x05) => Some(VectorOp::VsextVf4),
        (0x12, 0x03) => Some(VectorOp::VsextVf8),
        (0x14, 0x01) => Some(VectorOp::Vmsbf),
        (0x14, 0x03) => Some(VectorOp::Vmsif),
        (0x14, 0x02) => Some(VectorOp::Vmsof),
        (0x14, 0x10) => Some(VectorOp::Viota),
        (0x14, 0x11) => Some(VectorOp::Vid),
        _ => None,
    }
}

/// Fixed `vs1` selector for full-V floating-point conversion and unary ops.
/// Returns `(funct6, selector)`; all use OPFVV (funct3=001) with the selector in
/// the `vs1` field and the vector source in `vs2`.
pub fn fp_fixed_vs1(op: VectorOp) -> Option<(u8, u8)> {
    match op {
        VectorOp::VfcvtXuF => Some((0x12, 0x00)),
        VectorOp::VfcvtXF => Some((0x12, 0x01)),
        VectorOp::VfcvtFXu => Some((0x12, 0x02)),
        VectorOp::VfcvtFX => Some((0x12, 0x03)),
        VectorOp::VfcvtRtzXuF => Some((0x12, 0x06)),
        VectorOp::VfcvtRtzXF => Some((0x12, 0x07)),
        VectorOp::VfwcvtXuF => Some((0x12, 0x08)),
        VectorOp::VfwcvtXF => Some((0x12, 0x09)),
        VectorOp::VfwcvtFXu => Some((0x12, 0x0a)),
        VectorOp::VfwcvtFX => Some((0x12, 0x0b)),
        VectorOp::VfwcvtFF => Some((0x12, 0x0c)),
        VectorOp::VfwcvtRtzXuF => Some((0x12, 0x0e)),
        VectorOp::VfwcvtRtzXF => Some((0x12, 0x0f)),
        VectorOp::VfncvtXuF => Some((0x12, 0x10)),
        VectorOp::VfncvtXF => Some((0x12, 0x11)),
        VectorOp::VfncvtFXu => Some((0x12, 0x12)),
        VectorOp::VfncvtFX => Some((0x12, 0x13)),
        VectorOp::VfncvtFF => Some((0x12, 0x14)),
        VectorOp::VfncvtRodFF => Some((0x12, 0x15)),
        VectorOp::VfncvtRtzXuF => Some((0x12, 0x16)),
        VectorOp::VfncvtRtzXF => Some((0x12, 0x17)),
        VectorOp::Vfsqrt => Some((0x13, 0x00)),
        VectorOp::Vfrsqrt7 => Some((0x13, 0x04)),
        VectorOp::Vfrec7 => Some((0x13, 0x05)),
        VectorOp::Vfclass => Some((0x13, 0x10)),
        _ => None,
    }
}

/// Inverse of `fp_fixed_vs1` for decode.
pub fn op_from_fp_fixed_vs1(f6: u8, vs1: u8) -> Option<VectorOp> {
    match (f6, vs1) {
        (0x12, 0x00) => Some(VectorOp::VfcvtXuF),
        (0x12, 0x01) => Some(VectorOp::VfcvtXF),
        (0x12, 0x02) => Some(VectorOp::VfcvtFXu),
        (0x12, 0x03) => Some(VectorOp::VfcvtFX),
        (0x12, 0x06) => Some(VectorOp::VfcvtRtzXuF),
        (0x12, 0x07) => Some(VectorOp::VfcvtRtzXF),
        (0x12, 0x08) => Some(VectorOp::VfwcvtXuF),
        (0x12, 0x09) => Some(VectorOp::VfwcvtXF),
        (0x12, 0x0a) => Some(VectorOp::VfwcvtFXu),
        (0x12, 0x0b) => Some(VectorOp::VfwcvtFX),
        (0x12, 0x0c) => Some(VectorOp::VfwcvtFF),
        (0x12, 0x0e) => Some(VectorOp::VfwcvtRtzXuF),
        (0x12, 0x0f) => Some(VectorOp::VfwcvtRtzXF),
        (0x12, 0x10) => Some(VectorOp::VfncvtXuF),
        (0x12, 0x11) => Some(VectorOp::VfncvtXF),
        (0x12, 0x12) => Some(VectorOp::VfncvtFXu),
        (0x12, 0x13) => Some(VectorOp::VfncvtFX),
        (0x12, 0x14) => Some(VectorOp::VfncvtFF),
        (0x12, 0x15) => Some(VectorOp::VfncvtRodFF),
        (0x12, 0x16) => Some(VectorOp::VfncvtRtzXuF),
        (0x12, 0x17) => Some(VectorOp::VfncvtRtzXF),
        (0x13, 0x00) => Some(VectorOp::Vfsqrt),
        (0x13, 0x04) => Some(VectorOp::Vfrsqrt7),
        (0x13, 0x05) => Some(VectorOp::Vfrec7),
        (0x13, 0x10) => Some(VectorOp::Vfclass),
        _ => None,
    }
}

/// Whole-register group count from the `nf`/`vs1` code bits `{0,1,3,7}`.
pub fn nf_from_code(code: u8) -> Option<u8> {
    match code {
        0 => Some(1),
        1 => Some(2),
        3 => Some(4),
        7 => Some(8),
        _ => None,
    }
}

pub fn nf_code(nf: u8) -> Option<u8> {
    match nf {
        1 => Some(0),
        2 => Some(1),
        4 => Some(3),
        8 => Some(7),
        _ => None,
    }
}

/// Mask-destination operations always produce a mask result (no tail undisturbed semantics
/// of data elements); used by execution and formatting helpers.
pub fn is_mask_dest(op: VectorOp) -> bool {
    matches!(
        op,
        VectorOp::Vmseq
            | VectorOp::Vmsne
            | VectorOp::Vmsltu
            | VectorOp::Vmslt
            | VectorOp::Vmsleu
            | VectorOp::Vmsle
            | VectorOp::Vmsgtu
            | VectorOp::Vmsgt
            | VectorOp::Vmadc
            | VectorOp::Vmsbc
            | VectorOp::Vmand
            | VectorOp::Vmnand
            | VectorOp::Vmandn
            | VectorOp::Vmor
            | VectorOp::Vmxor
            | VectorOp::Vmorn
            | VectorOp::Vmnor
            | VectorOp::Vmxnor
            | VectorOp::Vmsbf
            | VectorOp::Vmsif
            | VectorOp::Vmsof
            | VectorOp::Vmfeq
            | VectorOp::Vmfne
            | VectorOp::Vmflt
            | VectorOp::Vmfle
            | VectorOp::Vmfgt
            | VectorOp::Vmfge
    )
}
