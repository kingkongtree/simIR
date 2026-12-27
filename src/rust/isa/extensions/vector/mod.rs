// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Zve64x integer vector instruction decode, encode and format (RVV 1.0 subset).
//!
//! Decode is table-driven and fails closed on reserved encodings (reserved `funct3`,
//! `vm` fixed-bit violations, unsupported vector floating point, reserved load/store
//! `mop`/`lumop`/`nf` combinations). All operands live in the typed `VectorInsn` payload;
//! `Instruction`'s scalar operand fields stay `None` for vector instructions.

pub mod format;
pub mod table;

use table::{
    ROWS, Row, VmRule, fp_fixed_vs1, nf_code, nf_from_code, op_from_fixed_vs1,
    op_from_fp_fixed_vs1, src_from_fields, src_kind_matches,
};

use crate::encode::EncodeError;
use crate::types::{MemKind, VecSrc, VecWidth, VectorInsn, VectorOp};

use self::format::format_vector;

/// Decode a vector instruction word (opcode 0x57 OP-V, 0x07/0x27 vector loads/stores).
pub fn decode_insn(word: u32) -> Result<VectorInsn, &'static str> {
    match word & 0x7f {
        0x57 => decode_opv(word),
        0x07 | 0x27 => decode_mem(word),
        _ => Err("not a vector instruction opcode"),
    }
}

fn decode_vset(word: u32) -> Result<VectorInsn, &'static str> {
    let rd = ((word >> 7) & 0x1f) as u8;
    let rs1 = ((word >> 15) & 0x1f) as u8;
    if word >> 31 == 0 {
        let vtypei = ((word >> 20) & 0x7ff) as u16;
        return Ok(VectorInsn::Vsetvli { rd, rs1, vtypei });
    }
    if (word >> 30) & 0x3 == 0x3 {
        let vtypei = ((word >> 20) & 0x3ff) as u16;
        return Ok(VectorInsn::Vsetivli {
            rd,
            avl: rs1,
            vtypei,
        });
    }
    if (word >> 25) & 0x7f == 0x40 {
        let rs2 = ((word >> 20) & 0x1f) as u8;
        return Ok(VectorInsn::Vsetvl { rd, rs1, rs2 });
    }
    Err("reserved vset encoding")
}

#[allow(clippy::too_many_lines)]
fn decode_opv(word: u32) -> Result<VectorInsn, &'static str> {
    let f3 = (word >> 12) & 0x7;
    if f3 == 7 {
        return decode_vset(word);
    }
    let f3u = f3 as u8;
    let vd = ((word >> 7) & 0x1f) as u8;
    let vs1 = ((word >> 15) & 0x1f) as u8;
    let vs2 = ((word >> 20) & 0x1f) as u8;
    let vm = ((word >> 25) & 1) != 0;
    let f6 = ((word >> 26) & 0x3f) as u8;
    let src = || src_from_fields(f3u, vs1).ok_or("reserved vector funct3");

    // vmv.v.* (vm=1, vs2=0) and vmerge.* (vm=0) share funct6 010111 with vcompress.vm.
    if f6 == 0x17 && f3u != 2 {
        let src = src()?;
        if f3u == 1 {
            return Err("reserved vector mask/move encoding");
        }
        if f3u == 5 {
            if vm {
                if vs2 != 0 {
                    return Err("vfmv.v.f requires vs2=0");
                }
                return Ok(VectorInsn::Arith {
                    op: VectorOp::Vfmv,
                    vd,
                    vs2: 0,
                    src,
                    vm: true,
                });
            }
            return Ok(VectorInsn::Arith {
                op: VectorOp::Vfmerge,
                vd,
                vs2,
                src,
                vm: false,
            });
        }
        if vm {
            if vs2 != 0 {
                return Err("vmv.v requires vs2=0");
            }
            return Ok(VectorInsn::Arith {
                op: VectorOp::Vmv,
                vd,
                vs2: 0,
                src,
                vm: true,
            });
        }
        return Ok(VectorInsn::Arith {
            op: VectorOp::Vmerge,
            vd,
            vs2,
            src,
            vm: false,
        });
    }
    if f6 == 0x10 {
        match f3u {
            1 => {
                if !vm || vs1 != 0 {
                    return Err("vfmv.f.s requires vm=1 and vs1=0");
                }
                return Ok(VectorInsn::ToF { rd: vd, vs2 });
            }
            5 => {
                if !vm || vs2 != 0 {
                    return Err("vfmv.s.f requires vm=1 and vs2=0");
                }
                return Ok(VectorInsn::FromF { vd, rs1: vs1 });
            }
            2 => {
                if vs1 == 0 && vm {
                    return Ok(VectorInsn::ToX {
                        op: VectorOp::VmvX,
                        rd: vd,
                        vs2,
                        vm: true,
                    });
                }
                if vs1 == 0x10 {
                    return Ok(VectorInsn::ToX {
                        op: VectorOp::Vcpop,
                        rd: vd,
                        vs2,
                        vm,
                    });
                }
                if vs1 == 0x11 {
                    return Ok(VectorInsn::ToX {
                        op: VectorOp::Vfirst,
                        rd: vd,
                        vs2,
                        vm,
                    });
                }
                return Err("reserved vcpop/vfirst/vmv.x.s encoding");
            }
            6 => {
                if !vm || vs2 != 0 {
                    return Err("vmv.s.x requires vm=1 and vs2=0");
                }
                return Ok(VectorInsn::FromX { vd, rs1: vs1 });
            }
            _ => {}
        }
    }
    if (f6 == 0x12 || f6 == 0x14) && f3u == 2 {
        let op = op_from_fixed_vs1(f6, vs1).ok_or("reserved vector extension/mask encoding")?;
        if op == VectorOp::Vid && vs2 != 0 {
            return Err("vid.v requires vs2=0");
        }
        return Ok(VectorInsn::Arith {
            op,
            vd,
            vs2,
            src: VecSrc::Vs(0),
            vm,
        });
    }
    if (f6 == 0x12 || f6 == 0x13) && f3u == 1 {
        let op = op_from_fp_fixed_vs1(f6, vs1).ok_or("reserved vector fp conversion encoding")?;
        return Ok(VectorInsn::Arith {
            op,
            vd,
            vs2,
            src: VecSrc::Vs(0),
            vm,
        });
    }
    if f6 == 0x27 && f3u == 3 {
        if !vm {
            return Err("vmv<n>r.v requires vm=1");
        }
        let nf = nf_from_code(vs1).ok_or("reserved vmv<n>r.v group count")?;
        return Ok(VectorInsn::MoveWhole { vd, vs2, nf });
    }
    let row = ROWS
        .iter()
        .find(|r| r.f6 == f6 && r.f3 == f3u)
        .ok_or("reserved vector encoding")?;
    let vm_ok = match row.vm {
        VmRule::Any => true,
        VmRule::Zero => !vm,
        VmRule::One => vm,
    };
    if !vm_ok {
        return Err("illegal vector vm bit");
    }
    Ok(VectorInsn::Arith {
        op: row.op,
        vd,
        vs2,
        src: src()?,
        vm,
    })
}

fn decode_mem(word: u32) -> Result<VectorInsn, &'static str> {
    let is_store = word & 0x7f == 0x27;
    let f3 = (word >> 12) & 0x7;
    let width = VecWidth::from_funct3(f3).ok_or("reserved vector load/store width")?;
    if (word >> 28) & 1 != 0 {
        return Err("reserved vector load/store mop bit 28");
    }
    let nf_code = ((word >> 29) & 0x7) as u8;
    let mop = (word >> 26) & 0x3;
    let vm = ((word >> 25) & 1) != 0;
    let u = ((word >> 20) & 0x1f) as u8;
    let rs1 = ((word >> 15) & 0x1f) as u8;
    let vd = ((word >> 7) & 0x1f) as u8;
    if mop == 0 {
        match u {
            0x08 => {
                if !vm {
                    return Err("whole-register load/store requires vm=1");
                }
                if is_store && width != VecWidth::E8 {
                    return Err("whole-register store requires e8 encoding");
                }
                let nf = nf_from_code(nf_code).ok_or("reserved whole-register group count")?;
                return Ok(VectorInsn::WholeMem {
                    is_store,
                    vd,
                    rs1,
                    nf,
                    width,
                });
            }
            0x0b => {
                if !vm || f3 != 0 || nf_code != 0 {
                    return Err("reserved vlm/vsm encoding");
                }
                return Ok(VectorInsn::Mem {
                    is_store,
                    kind: MemKind::Mask,
                    width: VecWidth::E8,
                    nf: 1,
                    vd,
                    rs1,
                    rs2: 0,
                    vm: true,
                });
            }
            0x10 => {
                if is_store || nf_code != 0 {
                    return Err("reserved fault-only-first encoding");
                }
                return Ok(VectorInsn::Mem {
                    is_store: false,
                    kind: MemKind::FaultOnlyFirst,
                    width,
                    nf: 1,
                    vd,
                    rs1,
                    rs2: 0,
                    vm,
                });
            }
            0 => {
                return Ok(VectorInsn::Mem {
                    is_store,
                    kind: MemKind::Unit,
                    width,
                    nf: nf_code + 1,
                    vd,
                    rs1,
                    rs2: 0,
                    vm,
                });
            }
            _ => return Err("reserved vector load/store lumop/sumop"),
        }
    }
    let kind = match mop {
        1 => MemKind::IndexedUnordered,
        2 => MemKind::Strided,
        _ => MemKind::IndexedOrdered,
    };
    Ok(VectorInsn::Mem {
        is_store,
        kind,
        width,
        nf: nf_code + 1,
        vd,
        rs1,
        rs2: u,
        vm,
    })
}

fn reg5(n: u8, what: &'static str) -> Result<u32, EncodeError> {
    if n < 32 {
        Ok(u32::from(n))
    } else {
        Err(EncodeError::BadOperand(what))
    }
}

fn src_f3(src: VecSrc) -> Result<(u32, u32), EncodeError> {
    match src {
        VecSrc::Vs(n) => Ok((reg5(n, "vs1")?, 0)),
        VecSrc::X(n) => Ok((reg5(n, "rs1")?, 4)),
        VecSrc::F(n) => Ok((reg5(n, "fs1")?, 5)),
        VecSrc::Imm(v) => {
            if v > 31 {
                Err(EncodeError::BadOperand("vector uimm (0..=31)"))
            } else {
                Ok((u32::from(v), 3))
            }
        }
    }
}

fn check_vm(rule: VmRule, vm: bool) -> Result<u32, EncodeError> {
    match rule {
        VmRule::Any => Ok(u32::from(vm)),
        VmRule::Zero => {
            if vm {
                Err(EncodeError::BadOperand("vector vm bit must be 0"))
            } else {
                Ok(0)
            }
        }
        VmRule::One => {
            if vm {
                Ok(1)
            } else {
                Err(EncodeError::BadOperand("vector vm bit must be 1"))
            }
        }
    }
}

fn encode_arith(op: VectorOp, vd: u8, vs2: u8, src: VecSrc, vm: bool) -> Result<u32, EncodeError> {
    let vd5 = reg5(vd, "vd")?;
    let vs2_5 = reg5(vs2, "vs2")?;
    let opcode = 0x57;
    if op == VectorOp::Vmv {
        if vs2 != 0 {
            return Err(EncodeError::BadOperand("vmv.v requires vs2=0"));
        }
        if !vm {
            return Err(EncodeError::BadOperand("vmv.v requires vm=1"));
        }
        let (vs1, f3) = src_f3(src)?;
        return Ok((0x17 << 26) | (1 << 25) | (vs1 << 15) | (f3 << 12) | (vd5 << 7) | opcode);
    }
    if op == VectorOp::Vmerge {
        if vm {
            return Err(EncodeError::BadOperand("vmerge requires vm=0"));
        }
        let (vs1, f3) = src_f3(src)?;
        return Ok((0x17 << 26) | (vs2_5 << 20) | (vs1 << 15) | (f3 << 12) | (vd5 << 7) | opcode);
    }
    if op == VectorOp::Vfmv {
        if vs2 != 0 {
            return Err(EncodeError::BadOperand("vfmv.v.f requires vs2=0"));
        }
        if !vm {
            return Err(EncodeError::BadOperand("vfmv.v.f requires vm=1"));
        }
        let fs1 = match src {
            VecSrc::F(n) => reg5(n, "fs1")?,
            _ => return Err(EncodeError::BadOperand("vfmv.v.f requires fs1")),
        };
        return Ok((0x17 << 26) | (1 << 25) | (fs1 << 15) | (5 << 12) | (vd5 << 7) | opcode);
    }
    if op == VectorOp::Vfmerge {
        if vm {
            return Err(EncodeError::BadOperand("vfmerge requires vm=0"));
        }
        let fs1 = match src {
            VecSrc::F(n) => reg5(n, "fs1")?,
            _ => return Err(EncodeError::BadOperand("vfmerge requires fs1")),
        };
        return Ok((0x17 << 26) | (vs2_5 << 20) | (fs1 << 15) | (5 << 12) | (vd5 << 7) | opcode);
    }
    if let Some((f6, selector)) = fp_fixed_vs1(op) {
        if src != VecSrc::Vs(0) {
            return Err(EncodeError::BadOperand("fixed-form vector fp source"));
        }
        let vm_bit = if vm { 1 } else { 0 };
        return Ok((u32::from(f6) << 26)
            | (vm_bit << 25)
            | (vs2_5 << 20)
            | (u32::from(selector) << 15)
            | (1 << 12)
            | (vd5 << 7)
            | opcode);
    }
    if let Some(selector) = table::fixed_vs1(op) {
        if src != VecSrc::Vs(0) {
            return Err(EncodeError::BadOperand("fixed-form vector source"));
        }
        if op == VectorOp::Vid && vs2 != 0 {
            return Err(EncodeError::BadOperand("vid.v requires vs2=0"));
        }
        let f6: u32 = if matches!(
            op,
            VectorOp::VzextVf2
                | VectorOp::VzextVf4
                | VectorOp::VzextVf8
                | VectorOp::VsextVf2
                | VectorOp::VsextVf4
                | VectorOp::VsextVf8
        ) {
            0x12
        } else {
            0x14
        };
        let vm_bit = if vm { 1 } else { 0 };
        return Ok((f6 << 26)
            | (vm_bit << 25)
            | (vs2_5 << 20)
            | (u32::from(selector) << 15)
            | (2 << 12)
            | (vd5 << 7)
            | opcode);
    }
    let row: &Row = ROWS
        .iter()
        .find(|r| r.op == op && src_kind_matches(r.f3, src))
        .ok_or(EncodeError::BadOperand("vector op/source form"))?;
    let vm_bit = check_vm(row.vm, vm)?;
    let (vs1, _) = src_f3(src)?;
    Ok((u32::from(row.f6) << 26)
        | (vm_bit << 25)
        | (vs2_5 << 20)
        | (vs1 << 15)
        | (u32::from(row.f3) << 12)
        | (vd5 << 7)
        | opcode)
}

#[allow(clippy::too_many_lines)]
pub fn encode_insn(insn: &VectorInsn) -> Result<u32, EncodeError> {
    match *insn {
        VectorInsn::Vsetvli { rd, rs1, vtypei } => {
            if vtypei > 0x7ff {
                return Err(EncodeError::BadOperand("vsetvli vtypei (11 bits)"));
            }
            let rd = reg5(rd, "rd")?;
            let rs1 = reg5(rs1, "rs1")?;
            Ok((u32::from(vtypei) << 20) | (rs1 << 15) | (7 << 12) | (rd << 7) | 0x57)
        }
        VectorInsn::Vsetivli { rd, avl, vtypei } => {
            if vtypei > 0x3ff {
                return Err(EncodeError::BadOperand("vsetivli vtypei (10 bits)"));
            }
            let rd = reg5(rd, "rd")?;
            let avl = reg5(avl, "avl")?;
            Ok((0b11 << 30)
                | (u32::from(vtypei) << 20)
                | (avl << 15)
                | (7 << 12)
                | (rd << 7)
                | 0x57)
        }
        VectorInsn::Vsetvl { rd, rs1, rs2 } => {
            let rd = reg5(rd, "rd")?;
            let rs1 = reg5(rs1, "rs1")?;
            let rs2 = reg5(rs2, "rs2")?;
            Ok((0x40 << 25) | (rs2 << 20) | (rs1 << 15) | (7 << 12) | (rd << 7) | 0x57)
        }
        VectorInsn::Arith {
            op,
            vd,
            vs2,
            src,
            vm,
        } => encode_arith(op, vd, vs2, src, vm),
        VectorInsn::ToX { op, rd, vs2, vm } => {
            let rd5 = reg5(rd, "rd")?;
            let vs2_5 = reg5(vs2, "vs2")?;
            let (selector, vm) = match op {
                VectorOp::VmvX => {
                    if !vm {
                        return Err(EncodeError::BadOperand("vmv.x.s requires vm=1"));
                    }
                    (0x00u32, true)
                }
                VectorOp::Vcpop => (0x10u32, vm),
                VectorOp::Vfirst => (0x11u32, vm),
                _ => return Err(EncodeError::BadOperand("vector-to-scalar op")),
            };
            Ok((0x10 << 26)
                | (u32::from(vm) << 25)
                | (vs2_5 << 20)
                | (selector << 15)
                | (2 << 12)
                | (rd5 << 7)
                | 0x57)
        }
        VectorInsn::FromX { vd, rs1 } => {
            let vd5 = reg5(vd, "vd")?;
            let rs1_5 = reg5(rs1, "rs1")?;
            Ok((0x10 << 26) | (1 << 25) | (rs1_5 << 15) | (6 << 12) | (vd5 << 7) | 0x57)
        }
        VectorInsn::ToF { rd, vs2 } => {
            let rd5 = reg5(rd, "fd")?;
            let vs2_5 = reg5(vs2, "vs2")?;
            Ok((0x10 << 26) | (1 << 25) | (vs2_5 << 20) | (1 << 12) | (rd5 << 7) | 0x57)
        }
        VectorInsn::FromF { vd, rs1 } => {
            let vd5 = reg5(vd, "vd")?;
            let rs1_5 = reg5(rs1, "fs1")?;
            Ok((0x10 << 26) | (1 << 25) | (rs1_5 << 15) | (5 << 12) | (vd5 << 7) | 0x57)
        }
        VectorInsn::MoveWhole { vd, vs2, nf } => {
            let vd5 = reg5(vd, "vd")?;
            let vs2_5 = reg5(vs2, "vs2")?;
            let code = nf_code(nf).ok_or(EncodeError::BadOperand("vmv<n>r.v nf"))?;
            Ok((0x27 << 26)
                | (1 << 25)
                | (vs2_5 << 20)
                | (u32::from(code) << 15)
                | (3 << 12)
                | (vd5 << 7)
                | 0x57)
        }
        VectorInsn::WholeMem {
            is_store,
            vd,
            rs1,
            nf,
            width,
        } => {
            let vd5 = reg5(vd, "vd")?;
            let rs1_5 = reg5(rs1, "rs1")?;
            let code = nf_code(nf).ok_or(EncodeError::BadOperand("whole-register nf"))?;
            if is_store && width != VecWidth::E8 {
                return Err(EncodeError::BadOperand("whole-register store width"));
            }
            let opcode = if is_store { 0x27 } else { 0x07 };
            Ok((u32::from(code) << 29)
                | (1 << 25)
                | (0x08 << 20)
                | (rs1_5 << 15)
                | (width.funct3() << 12)
                | (vd5 << 7)
                | opcode)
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
            if !(1..=8).contains(&nf) {
                return Err(EncodeError::BadOperand("vector memory nf (1..=8)"));
            }
            let vd5 = reg5(vd, "vd")?;
            let rs1_5 = reg5(rs1, "rs1")?;
            let code = u32::from(nf - 1);
            let (mop, u, f3, vm_bit) = match kind {
                MemKind::Unit => {
                    if rs2 != 0 {
                        return Err(EncodeError::BadOperand("unit-stride rs2"));
                    }
                    (0u32, 0u32, width.funct3(), u32::from(vm))
                }
                MemKind::FaultOnlyFirst => {
                    if is_store || nf != 1 || rs2 != 0 {
                        return Err(EncodeError::BadOperand("fault-only-first form"));
                    }
                    (0, 0x10, width.funct3(), u32::from(vm))
                }
                MemKind::Mask => {
                    if nf != 1 || width != VecWidth::E8 || !vm || rs2 != 0 {
                        return Err(EncodeError::BadOperand("vlm/vsm form"));
                    }
                    (0, 0x0b, 0, 1)
                }
                MemKind::Strided => {
                    let r2 = reg5(rs2, "rs2")?;
                    (2, r2, width.funct3(), u32::from(vm))
                }
                MemKind::IndexedUnordered => {
                    let v2 = reg5(rs2, "vs2")?;
                    (1, v2, width.funct3(), u32::from(vm))
                }
                MemKind::IndexedOrdered => {
                    let v2 = reg5(rs2, "vs2")?;
                    (3, v2, width.funct3(), u32::from(vm))
                }
            };
            let opcode = if is_store { 0x27 } else { 0x07 };
            Ok((code << 29)
                | (mop << 26)
                | (vm_bit << 25)
                | (u << 20)
                | (rs1_5 << 15)
                | (f3 << 12)
                | (vd5 << 7)
                | opcode)
        }
    }
}

/// Format a vector instruction payload.
pub fn format_vector_insn(insn: &VectorInsn) -> String {
    format_vector(insn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::decode;
    use crate::format::format_instruction;

    fn roundtrip(word: u32) -> VectorInsn {
        let ins = decode(word).unwrap_or_else(|e| panic!("decode 0x{word:08x}: {e}"));
        let v = match ins.op {
            crate::types::Op::Vector(v) => v,
            other => panic!("expected vector op, got {other:?}"),
        };
        let encoded = encode_insn(&v).unwrap_or_else(|e| panic!("encode 0x{word:08x}: {e}"));
        assert_eq!(encoded, word, "roundtrip 0x{word:08x}");
        v
    }

    #[test]
    fn llvm_mc_fixture_words_roundtrip() {
        let words = [
            0x4421_80d7u32, // vmadc.vvm v1, v2, v3, v0
            0x4c21_80d7,    // vmsbc.vvm v1, v2, v3, v0
            0x4021_80d7,    // vadc.vvm v1, v2, v3, v0
            0x5c21_80d7,    // vmerge.vvm v1, v2, v3, v0
            0x5e01_00d7,    // vmv.v.v v1, v2
            0x5e05_40d7,    // vmv.v.x v1, a0
            0x5e0f_b0d7,    // vmv.v.i v1, -1
            0x5e21_a0d7,    // vcompress.vm v1, v2, v3
            0x9e80_3257,    // vmv1r.v v4, v8
            0x9e80_b257,    // vmv2r.v v4, v8
            0x0d05_f557,    // vsetvli a0, a1, e32, m1, ta, ma
            0xc001_f557,    // vsetivli a0, 3, e8, m1
            0x80c5_f557,    // vsetvl a0, a1, a2
            0x0205_6087,    // vle32.v v1, (a0)
            0x0205_60a7,    // vse32.v v1, (a0)
            0x0305_6087,    // vle32ff.v v1, (a0)
            0x02b5_0087,    // vlm.v v1, (a0)
            0x0285_6087,    // vl1re32.v v1, (a0)
            0x2285_0127,    // vs2r.v v2, (a0)
            0x0ab5_6087,    // vlse32.v v1, (a0), a1
            0x0625_6087,    // vluxei32.v v1, (a0), v2
            0x0e25_6087,    // vloxei32.v v1, (a0), v2
            0x2205_6107,    // vlseg2e32.v v2, (a0)
            0x2205_6127,    // vsseg2e32.v v2, (a0)
        ];
        for w in words {
            roundtrip(w);
        }
    }

    #[test]
    fn formats_representative_vector_instructions() {
        let text = |w: u32| format_instruction(&decode(w).unwrap());
        assert_eq!(text(0x0d05_f557), "vsetvli a0, a1, 0xd0");
        assert_eq!(text(0xc001_f557), "vsetivli a0, 3, 0x0");
        assert_eq!(text(0x80c5_f557), "vsetvl a0, a1, a2");
        assert_eq!(text(0x5e01_00d7), "vmv.v.v v1, v2");
        assert_eq!(text(0x5c21_80d7), "vmerge.vvm v1, v2, v3, v0");
        assert_eq!(text(0x5e21_a0d7), "vcompress.vm v1, v2, v3");
        assert_eq!(text(0x9e80_3257), "vmv1r.v v4, v8");
        assert_eq!(text(0x0205_6087), "vle32.v v1, (a0)");
        assert_eq!(text(0x0ab5_6087), "vlse32.v v1, (a0), a1");
        assert_eq!(text(0x0625_6087), "vluxei32.v v1, (a0), v2");
        assert_eq!(text(0x2205_6107), "vlseg2e32.v v2, (a0)");
    }

    #[test]
    fn reserved_encodings_fail_closed() {
        let vadd = encode_insn(&VectorInsn::Arith {
            op: VectorOp::Vadd,
            vd: 1,
            vs2: 2,
            src: VecSrc::Vs(3),
            vm: true,
        })
        .unwrap();
        // OPFVV/OPFVF now decode (profile gating requires V), but reserved
        // conversion selectors and malformed FP move encodings must still fail closed.
        assert!(decode((vadd & !(7 << 12)) | (1 << 12)).is_ok());
        assert!(decode((vadd & !(7 << 12)) | (5 << 12)).is_ok());
        let conv =
            (0x12u32 << 26) | (1 << 25) | (2 << 20) | (0x04 << 15) | (1 << 12) | (1 << 7) | 0x57;
        assert!(decode(conv).is_err());
        let unary =
            (0x13u32 << 26) | (1 << 25) | (2 << 20) | (0x01 << 15) | (1 << 12) | (1 << 7) | 0x57;
        assert!(decode(unary).is_err());
        let tof = (0x10u32 << 26) | (1 << 25) | (2 << 20) | (1 << 12) | (1 << 7) | 0x57;
        assert!(decode(tof).is_ok());
        assert!(decode(tof & !(1 << 25)).is_err());
        assert!(decode(tof | (1 << 15)).is_err());
        let fromf = (0x10u32 << 26) | (1 << 25) | (10 << 15) | (5 << 12) | (1 << 7) | 0x57;
        assert!(decode(fromf).is_ok());
        assert!(decode(fromf & !(1 << 25)).is_err());
        assert!(decode(fromf | (2 << 20)).is_err());
        // vmv.v with vm=1 requires vs2=0.
        let vmv = encode_insn(&VectorInsn::Arith {
            op: VectorOp::Vmv,
            vd: 1,
            vs2: 0,
            src: VecSrc::Vs(2),
            vm: true,
        })
        .unwrap();
        assert!(decode(vmv | (2 << 20)).is_err());
        // Mask-logical vm must be 1.
        let vmand = encode_insn(&VectorInsn::Arith {
            op: VectorOp::Vmand,
            vd: 1,
            vs2: 2,
            src: VecSrc::Vs(3),
            vm: true,
        })
        .unwrap();
        assert!(decode(vmand & !(1 << 25)).is_err());
        // Reserved load/store width funct3, lumop, fault-only-first store.
        let vle = encode_insn(&VectorInsn::Mem {
            is_store: false,
            kind: MemKind::Unit,
            width: VecWidth::E32,
            nf: 1,
            vd: 1,
            rs1: 10,
            rs2: 0,
            vm: true,
        })
        .unwrap();
        assert!(decode((vle & !(7 << 12)) | (1 << 12)).is_err());
        assert!(decode(vle | (1 << 20)).is_err());
        let vse = vle | 0x20;
        assert!(decode(vse | (1 << 25)).is_ok());
        let ff = encode_insn(&VectorInsn::Mem {
            is_store: false,
            kind: MemKind::FaultOnlyFirst,
            width: VecWidth::E32,
            nf: 1,
            vd: 1,
            rs1: 10,
            rs2: 0,
            vm: true,
        })
        .unwrap();
        assert!(decode(ff | (1 << 25) | 0x20).is_err()); // store opcode
        // vmv.x.s requires vm=1.
        let vmvx = encode_insn(&VectorInsn::ToX {
            op: VectorOp::VmvX,
            rd: 1,
            vs2: 2,
            vm: true,
        })
        .unwrap();
        assert!(decode(vmvx & !(1 << 25)).is_err());
        // vmv.s.x requires vm=1 and vs2=0.
        let vmv_s = encode_insn(&VectorInsn::FromX { vd: 1, rs1: 10 }).unwrap();
        assert!(decode(vmv_s & !(1 << 25)).is_err());
        assert!(decode(vmv_s | (2 << 20)).is_err());
    }

    #[test]
    fn table_covers_every_generic_row_with_both_directions() {
        for row in ROWS {
            let vm = match row.vm {
                VmRule::Any => true,
                VmRule::Zero => false,
                VmRule::One => true,
            };
            let src = match row.f3 {
                0..=2 => VecSrc::Vs(3),
                4 | 6 => VecSrc::X(5),
                5 => VecSrc::F(4),
                _ => VecSrc::Imm(7),
            };
            let insn = VectorInsn::Arith {
                op: row.op,
                vd: 1,
                vs2: 2,
                src,
                vm,
            };
            let word = encode_insn(&insn).unwrap();
            assert_eq!(decode_insn(word).unwrap(), insn, "{row:?}");
        }
    }

    #[test]
    fn encode_rejects_bad_operands() {
        let bad = VectorInsn::Arith {
            op: VectorOp::Vadd,
            vd: 32,
            vs2: 2,
            src: VecSrc::Vs(3),
            vm: true,
        };
        assert!(encode_insn(&bad).is_err());
        let bad = VectorInsn::Arith {
            op: VectorOp::Vadc,
            vd: 1,
            vs2: 2,
            src: VecSrc::Vs(3),
            vm: true,
        };
        assert!(encode_insn(&bad).is_err());
        let bad = VectorInsn::Mem {
            is_store: false,
            kind: MemKind::FaultOnlyFirst,
            width: VecWidth::E32,
            nf: 2,
            vd: 1,
            rs1: 10,
            rs2: 0,
            vm: true,
        };
        assert!(encode_insn(&bad).is_err());
        let bad = VectorInsn::MoveWhole {
            vd: 1,
            vs2: 2,
            nf: 3,
        };
        assert!(encode_insn(&bad).is_err());
    }
}
