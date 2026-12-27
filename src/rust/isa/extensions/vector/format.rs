// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Canonical assembly-like formatting for Zve64x vector instructions.

use crate::format::reg_name;
use crate::types::{MemKind, Reg, VecSrc, VectorInsn, VectorOp};

fn xreg(n: u8) -> &'static str {
    reg_name(Reg::X(n))
}

fn src_text(op: VectorOp, src: VecSrc) -> String {
    match src {
        VecSrc::Vs(n) => format!("v{n}"),
        VecSrc::X(n) => xreg(n).to_string(),
        VecSrc::F(n) => reg_name(Reg::F(n)).to_string(),
        VecSrc::Imm(v) => {
            if imm_is_signed(op) && v & 0x10 != 0 {
                (i16::from(v) - 32).to_string()
            } else {
                v.to_string()
            }
        }
    }
}

/// `.vi`/`.vim`/`.v.i` immediates sign-extended by the instruction semantics (QEMU
/// `IMM_SX`); other vector immediates are zero-extended unsigned 5-bit values.
fn imm_is_signed(op: VectorOp) -> bool {
    matches!(
        op,
        VectorOp::Vadd
            | VectorOp::Vrsub
            | VectorOp::Vand
            | VectorOp::Vor
            | VectorOp::Vxor
            | VectorOp::Vsaddu
            | VectorOp::Vsadd
            | VectorOp::Vmseq
            | VectorOp::Vmsne
            | VectorOp::Vmsleu
            | VectorOp::Vmsle
            | VectorOp::Vmsgtu
            | VectorOp::Vmsgt
            | VectorOp::Vadc
            | VectorOp::Vsbc
            | VectorOp::Vmadc
            | VectorOp::Vmsbc
            | VectorOp::Vmerge
            | VectorOp::Vmv
    )
}

fn form_suffix(op: VectorOp, src: VecSrc) -> &'static str {
    match op {
        VectorOp::VzextVf2 | VectorOp::VsextVf2 => "vf2",
        VectorOp::VzextVf4 | VectorOp::VsextVf4 => "vf4",
        VectorOp::VzextVf8 | VectorOp::VsextVf8 => "vf8",
        VectorOp::Vmsbf | VectorOp::Vmsif | VectorOp::Vmsof | VectorOp::Viota => "m",
        VectorOp::Vcompress => "vm",
        VectorOp::Vid => "v",
        VectorOp::Vfredusum
        | VectorOp::Vfredosum
        | VectorOp::Vfredmin
        | VectorOp::Vfredmax
        | VectorOp::Vfwredusum
        | VectorOp::Vfwredosum => "vs",
        VectorOp::Vredsum
        | VectorOp::Vredand
        | VectorOp::Vredor
        | VectorOp::Vredxor
        | VectorOp::Vredminu
        | VectorOp::Vredmin
        | VectorOp::Vredmaxu
        | VectorOp::Vredmax
        | VectorOp::Vwredsumu
        | VectorOp::Vwredsum => "vs",
        VectorOp::Vmand
        | VectorOp::Vmnand
        | VectorOp::Vmandn
        | VectorOp::Vmor
        | VectorOp::Vmxor
        | VectorOp::Vmorn
        | VectorOp::Vmnor
        | VectorOp::Vmxnor => "mm",
        VectorOp::Vnsrl | VectorOp::Vnsra | VectorOp::Vnclipu | VectorOp::Vnclip => match src {
            VecSrc::Vs(_) => "wv",
            VecSrc::X(_) => "wx",
            VecSrc::Imm(_) => "wi",
            VecSrc::F(_) => "wf",
        },
        VectorOp::VwadduW | VectorOp::VwaddW | VectorOp::VwsubuW | VectorOp::VwsubW => match src {
            VecSrc::Vs(_) => "wv",
            VecSrc::X(_) => "wx",
            VecSrc::Imm(_) => "wi",
            VecSrc::F(_) => "wf",
        },
        VectorOp::VfwaddW | VectorOp::VfwsubW => match src {
            VecSrc::Vs(_) => "wv",
            VecSrc::F(_) => "wf",
            _ => "wv",
        },
        VectorOp::Vmv => match src {
            VecSrc::Vs(_) => "v.v",
            VecSrc::X(_) => "v.x",
            VecSrc::Imm(_) => "v.i",
            VecSrc::F(_) => "v.f",
        },
        VectorOp::Vfmv => "v.f",
        VectorOp::Vfmerge => "vfm",
        VectorOp::Vmerge | VectorOp::Vadc | VectorOp::Vsbc | VectorOp::Vmadc | VectorOp::Vmsbc => {
            match src {
                VecSrc::Vs(_) => "vvm",
                VecSrc::X(_) => "vxm",
                VecSrc::Imm(_) => "vim",
                VecSrc::F(_) => "vfm",
            }
        }
        VectorOp::Vfsqrt
        | VectorOp::Vfrsqrt7
        | VectorOp::Vfrec7
        | VectorOp::Vfclass
        | VectorOp::VfcvtXuF
        | VectorOp::VfcvtXF
        | VectorOp::VfcvtFXu
        | VectorOp::VfcvtFX
        | VectorOp::VfcvtRtzXuF
        | VectorOp::VfcvtRtzXF
        | VectorOp::VfwcvtXuF
        | VectorOp::VfwcvtXF
        | VectorOp::VfwcvtFXu
        | VectorOp::VfwcvtFX
        | VectorOp::VfwcvtFF
        | VectorOp::VfwcvtRtzXuF
        | VectorOp::VfwcvtRtzXF => "v",
        VectorOp::VfncvtXuF
        | VectorOp::VfncvtXF
        | VectorOp::VfncvtFXu
        | VectorOp::VfncvtFX
        | VectorOp::VfncvtFF
        | VectorOp::VfncvtRodFF
        | VectorOp::VfncvtRtzXuF
        | VectorOp::VfncvtRtzXF => "w",
        VectorOp::Vfrsub | VectorOp::Vfrdiv | VectorOp::Vfslide1up | VectorOp::Vfslide1down => "vf",
        VectorOp::Vfadd
        | VectorOp::Vfsub
        | VectorOp::Vfwadd
        | VectorOp::Vfwsub
        | VectorOp::Vfmul
        | VectorOp::Vfdiv
        | VectorOp::Vfwmul
        | VectorOp::Vfmacc
        | VectorOp::Vfnmacc
        | VectorOp::Vfmsac
        | VectorOp::Vfnmsac
        | VectorOp::Vfmadd
        | VectorOp::Vfnmadd
        | VectorOp::Vfmsub
        | VectorOp::Vfnmsub
        | VectorOp::Vfwmacc
        | VectorOp::Vfwnmacc
        | VectorOp::Vfwmsac
        | VectorOp::Vfwnmsac
        | VectorOp::Vfmin
        | VectorOp::Vfmax
        | VectorOp::Vfsgnj
        | VectorOp::Vfsgnjn
        | VectorOp::Vfsgnjx
        | VectorOp::Vmfeq
        | VectorOp::Vmfne
        | VectorOp::Vmflt
        | VectorOp::Vmfle
        | VectorOp::Vmfgt
        | VectorOp::Vmfge => match src {
            VecSrc::F(_) => "vf",
            _ => "vv",
        },
        _ => match src {
            VecSrc::Vs(_) => "vv",
            VecSrc::X(_) => "vx",
            VecSrc::Imm(_) => "vi",
            VecSrc::F(_) => "vf",
        },
    }
}

fn is_scalar_middle_acc(op: VectorOp) -> bool {
    matches!(
        op,
        VectorOp::Vmadd
            | VectorOp::Vnmsub
            | VectorOp::Vmacc
            | VectorOp::Vnmsac
            | VectorOp::Vwmaccu
            | VectorOp::Vwmacc
            | VectorOp::Vwmaccus
            | VectorOp::Vwmaccsu
            | VectorOp::Vfmacc
            | VectorOp::Vfnmacc
            | VectorOp::Vfmsac
            | VectorOp::Vfnmsac
            | VectorOp::Vfmadd
            | VectorOp::Vfnmadd
            | VectorOp::Vfmsub
            | VectorOp::Vfnmsub
            | VectorOp::Vfwmacc
            | VectorOp::Vfwnmacc
            | VectorOp::Vfwmsac
            | VectorOp::Vfwnmsac
    )
}

fn is_single_source(op: VectorOp) -> bool {
    matches!(
        op,
        VectorOp::Vmsbf
            | VectorOp::Vmsif
            | VectorOp::Vmsof
            | VectorOp::Viota
            | VectorOp::VzextVf2
            | VectorOp::VzextVf4
            | VectorOp::VzextVf8
            | VectorOp::VsextVf2
            | VectorOp::VsextVf4
            | VectorOp::VsextVf8
            | VectorOp::Vfsqrt
            | VectorOp::Vfrsqrt7
            | VectorOp::Vfrec7
            | VectorOp::Vfclass
            | VectorOp::VfcvtXuF
            | VectorOp::VfcvtXF
            | VectorOp::VfcvtFXu
            | VectorOp::VfcvtFX
            | VectorOp::VfcvtRtzXuF
            | VectorOp::VfcvtRtzXF
            | VectorOp::VfwcvtXuF
            | VectorOp::VfwcvtXF
            | VectorOp::VfwcvtFXu
            | VectorOp::VfwcvtFX
            | VectorOp::VfwcvtFF
            | VectorOp::VfwcvtRtzXuF
            | VectorOp::VfwcvtRtzXF
            | VectorOp::VfncvtXuF
            | VectorOp::VfncvtXF
            | VectorOp::VfncvtFXu
            | VectorOp::VfncvtFX
            | VectorOp::VfncvtFF
            | VectorOp::VfncvtRodFF
            | VectorOp::VfncvtRtzXuF
            | VectorOp::VfncvtRtzXF
    )
}

fn is_carry_form(op: VectorOp) -> bool {
    matches!(
        op,
        VectorOp::Vadc
            | VectorOp::Vsbc
            | VectorOp::Vmadc
            | VectorOp::Vmsbc
            | VectorOp::Vmerge
            | VectorOp::Vfmerge
    )
}

fn format_arith(op: VectorOp, vd: u8, vs2: u8, src: VecSrc, vm: bool) -> String {
    let m = format!("{}.{}", op.mnemonic(), form_suffix(op, src));
    let operands = if is_single_source(op) {
        format!("v{vd}, v{vs2}")
    } else if op == VectorOp::Vid {
        format!("v{vd}")
    } else if op == VectorOp::Vmv || op == VectorOp::Vfmv {
        format!("v{vd}, {}", src_text(op, src))
    } else if is_scalar_middle_acc(op) {
        // Multiply-accumulate assembly order is `vd, vs1/x[rs1], vs2` (QEMU
        // `is_scalar_middle_acc` / LLVM encode rs1 in bits 19:15).
        format!("v{vd}, {}, v{vs2}", src_text(op, src))
    } else {
        format!("v{vd}, v{vs2}, {}", src_text(op, src))
    };
    if is_carry_form(op) {
        format!("{m} {operands}, v0")
    } else if !vm {
        format!("{m} {operands}, v0.t")
    } else {
        format!("{m} {operands}")
    }
}

fn mem_mnemonic(is_store: bool, kind: MemKind, width: &str, nf: u8) -> String {
    let seg = if nf == 1 {
        String::new()
    } else {
        format!("seg{nf}")
    };
    match kind {
        MemKind::Unit => {
            if is_store {
                format!("vs{seg}e{width}.v")
            } else {
                format!("vl{seg}e{width}.v")
            }
        }
        MemKind::FaultOnlyFirst => format!("vle{width}ff.v"),
        MemKind::Mask => {
            if is_store {
                "vsm.v".to_string()
            } else {
                "vlm.v".to_string()
            }
        }
        MemKind::Strided => {
            let op = if is_store { "vss" } else { "vls" };
            format!("{op}{seg}e{width}.v")
        }
        MemKind::IndexedUnordered => {
            let op = if is_store { "vsux" } else { "vlux" };
            format!("{op}{seg}ei{width}.v")
        }
        MemKind::IndexedOrdered => {
            let op = if is_store { "vsox" } else { "vlox" };
            format!("{op}{seg}ei{width}.v")
        }
    }
}

/// Render a decoded vector instruction as canonical assembly-like text.
pub fn format_vector(insn: &VectorInsn) -> String {
    match *insn {
        VectorInsn::Vsetvli { rd, rs1, vtypei } => {
            format!("vsetvli {}, {}, 0x{vtypei:x}", xreg(rd), xreg(rs1))
        }
        VectorInsn::Vsetivli { rd, avl, vtypei } => {
            format!("vsetivli {}, {avl}, 0x{vtypei:x}", xreg(rd))
        }
        VectorInsn::Vsetvl { rd, rs1, rs2 } => {
            format!("vsetvl {}, {}, {}", xreg(rd), xreg(rs1), xreg(rs2))
        }
        VectorInsn::Arith {
            op,
            vd,
            vs2,
            src,
            vm,
        } => format_arith(op, vd, vs2, src, vm),
        VectorInsn::ToX { op, rd, vs2, vm } => {
            let tail = if vm { "" } else { ", v0.t" };
            match op {
                VectorOp::VmvX => format!("vmv.x.s {}, v{vs2}", xreg(rd)),
                VectorOp::Vcpop => format!("vcpop.m {}, v{vs2}{tail}", xreg(rd)),
                _ => format!("vfirst.m {}, v{vs2}{tail}", xreg(rd)),
            }
        }
        VectorInsn::FromX { vd, rs1 } => format!("vmv.s.x v{vd}, {}", xreg(rs1)),
        VectorInsn::ToF { rd, vs2 } => {
            format!("vfmv.f.s {}, v{vs2}", reg_name(Reg::F(rd)))
        }
        VectorInsn::FromF { vd, rs1 } => {
            format!("vfmv.s.f v{vd}, {}", reg_name(Reg::F(rs1)))
        }
        VectorInsn::MoveWhole { vd, vs2, nf } => {
            format!("vmv{nf}r.v v{vd}, v{vs2}")
        }
        VectorInsn::WholeMem {
            is_store,
            vd,
            rs1,
            nf,
            width,
        } => {
            let head = if is_store {
                format!("vs{nf}r.v")
            } else {
                format!("vl{nf}re{}.v", width.suffix())
            };
            format!("{head} v{vd}, ({})", xreg(rs1))
        }
        VectorInsn::Mem {
            is_store,
            kind,
            width,
            nf,
            vd,
            rs1,
            rs2,
            vm,
        } => {
            let w = width.suffix();
            let m = mem_mnemonic(is_store, kind, w, nf);
            let mut ops = format!("v{vd}, ({})", xreg(rs1));
            match kind {
                MemKind::Strided => ops.push_str(&format!(", {}", xreg(rs2))),
                MemKind::IndexedUnordered | MemKind::IndexedOrdered => {
                    ops.push_str(&format!(", v{rs2}"));
                }
                _ => {}
            }
            if !vm && kind != MemKind::Mask {
                ops.push_str(", v0.t");
            }
            format!("{m} {ops}")
        }
    }
}
