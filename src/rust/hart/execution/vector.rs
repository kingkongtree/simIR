// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Zve64x integer vector execution (ADR 0025: RVV 1.0 integer subset).
//!
//! Semantics mirror the frozen QEMU 11.1.3 oracle with VLEN=128, ELEN=64 and
//! `rvv_ta_all_1s=false` / `rvv_ma_all_1s=false`: tail and masked-off elements are
//! undisturbed, every legal vector instruction marks `mstatus.VS` Dirty, and memory
//! traps commit `vstart` to the faulting element index. Vector instructions commit as
//! ordinary typed instructions (`CommitEvent` plus per-element access events).

use isa::{Instruction, MemKind, Reg, VecSrc, VecWidth, VectorInsn, VectorOp};

mod vector_fp;

use super::exec::Exec;
use crate::bus::Bus;
use crate::hart::Hart;
use crate::observe::Observation;
use crate::state::{State, VLENB, vector_vlmax};
use crate::trap::{Trap, TrapCause};

/// `RV_VLEN_MAX` used by `vsetvli`/`vsetvl` when `rd != x0` and `rs1 == x0` (QEMU).
const RV_VLEN_MAX: u64 = 1024;

/// Instruction context for constructing precise illegal/trap results.
#[derive(Clone, Copy)]
struct Xc {
    pc: u64,
    bits: u64,
}

impl Xc {
    fn illegal(self) -> Exec {
        Exec::Trap(Trap::new(TrapCause::IllegalInstruction, self.bits, self.pc))
    }
}

/// Snapshot of the current legal `vtype` plus `vl`/`vstart`/`vxrm` state.
#[derive(Clone, Copy)]
struct VType {
    sew_log2: u8,
    lmul: i8,
    vl: u64,
    vlmax: u64,
    vstart: u64,
    vxrm: u8,
}

impl VType {
    fn parse(state: &State) -> Option<Self> {
        let raw = state.vtype;
        // Bit 63 is vill; bits 8..62 are reserved and must be zero for a legal vtype.
        if raw >> 8 != 0 {
            return None;
        }
        let vlmax = vector_vlmax(raw)?;
        let sew_log2 = ((raw >> 3) & 0x7) as u8;
        let lmul = (((raw & 0x7) as i8) << 5) >> 5;
        Some(Self {
            sew_log2,
            lmul,
            vl: state.vl,
            vlmax,
            vstart: state.vstart,
            vxrm: state.vxrm & 3,
        })
    }

    fn sew_bits(self) -> u32 {
        8 << self.sew_log2
    }

    fn sew_bytes(self) -> u32 {
        1 << self.sew_log2
    }

    fn mask(self) -> u64 {
        mask_for_bits(self.sew_bits())
    }

    fn wide_bits(self) -> u32 {
        self.sew_bits() * 2
    }

    fn wide_mask(self) -> u64 {
        mask_for_bits(self.wide_bits())
    }
}

fn is_vill(state: &State) -> bool {
    state.vtype & (1u64 << 63) != 0
}

fn mask_for_bits(bits: u32) -> u64 {
    if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    }
}

fn sext_bits(v: u64, bits: u32) -> i64 {
    if bits >= 64 {
        v as i64
    } else {
        let shift = 64 - bits;
        ((v << shift) as i64) >> shift
    }
}

fn low_bits(v: u64, n: u32) -> u64 {
    if n >= 64 { v } else { v & ((1u64 << n) - 1) }
}

fn signed_range(bits: u32) -> (i128, i128) {
    let edge = 1i128 << (bits - 1);
    (-edge, edge - 1)
}

/// Flat byte read across the 32-register vector register file.
fn byte_read(state: &State, base: u8, off: usize) -> u8 {
    let flat = usize::from(base) * VLENB + off;
    if flat < 32 * VLENB {
        state.v[flat / VLENB][flat % VLENB]
    } else {
        0
    }
}

/// Flat byte write across the 32-register vector register file.
fn byte_write(state: &mut State, base: u8, off: usize, value: u8) {
    let flat = usize::from(base) * VLENB + off;
    if flat < 32 * VLENB {
        state.v[flat / VLENB][flat % VLENB] = value;
    }
}

fn elem_read(state: &State, base: u8, idx: u64, log2: u32) -> u64 {
    let size = 1usize << log2;
    let off = (idx as usize) * size;
    let mut v = 0u64;
    for k in 0..size {
        v |= u64::from(byte_read(state, base, off + k)) << (8 * k);
    }
    v
}

fn elem_write(state: &mut State, base: u8, idx: u64, log2: u32, value: u64) {
    let size = 1usize << log2;
    let off = (idx as usize) * size;
    for k in 0..size {
        byte_write(state, base, off + k, ((value >> (8 * k)) & 0xff) as u8);
    }
}

fn mask_get(state: &State, reg: u8, idx: u64) -> bool {
    let i = idx as usize;
    if i >= VLENB * 8 {
        return false;
    }
    (state.v[usize::from(reg)][i / 8] >> (i % 8)) & 1 != 0
}

fn mask_set(state: &mut State, reg: u8, idx: u64, bit: bool) {
    let i = idx as usize;
    if i >= VLENB * 8 {
        return;
    }
    if bit {
        state.v[usize::from(reg)][i / 8] |= 1 << (i % 8);
    } else {
        state.v[usize::from(reg)][i / 8] &= !(1 << (i % 8));
    }
}

/// Descriptor `max_elems`: VLEN*2^desc_lmul / element size (QEMU `vext_max_elems`).
fn max_elems(desc_lmul: i32, log2_esz: u32) -> u64 {
    let scale = desc_lmul - log2_esz as i32;
    if scale < 0 {
        (VLENB as u64) >> (-scale as u32)
    } else {
        (VLENB as u64) << (scale as u32)
    }
}

fn group_regs(emul: i8) -> i32 {
    if emul <= 0 { 1 } else { 1 << emul }
}

fn group_size(emul: i32) -> i32 {
    if emul < 0 { 1 } else { 1 << emul }
}

fn align_ok(reg: u8, lmul: i8) -> bool {
    if lmul <= 0 {
        true
    } else {
        let m = (1u32 << (lmul as u32)) - 1;
        (u32::from(reg) & m) == 0
    }
}

fn require_vm(vm: bool, reg: u8) -> bool {
    vm || reg != 0
}

fn nf_ok(vd: u8, nf: u8, lmul: i8) -> bool {
    let size = i32::from(nf) << i32::from(lmul.max(0));
    size <= 8 && i32::from(vd) + size <= 32
}

fn overlapped(a: i32, a_size: i32, b: i32, b_size: i32) -> bool {
    let a_end = a + a_size;
    let b_end = b + b_size;
    a_end.max(b_end) - a.min(b) < a_size + b_size
}

fn require_noover(dst: u8, dl: i8, src: u8, sl: i8) -> bool {
    let dsize = group_regs(dl);
    let ssize = group_regs(sl);
    if dsize > ssize
        && dst < src
        && sl >= 0
        && overlapped(i32::from(dst), dsize, i32::from(src), ssize)
        && !overlapped(i32::from(dst), dsize, i32::from(src) + ssize, ssize)
    {
        return true;
    }
    !overlapped(i32::from(dst), dsize, i32::from(src), ssize)
}

/// `vext_check_input_eew`: v0-source rule plus mismatched-EEW overlap rule.
fn input_eew(vt: &VType, vs1: Option<(u8, u8)>, vs2: Option<(u8, u8)>, vm: bool) -> bool {
    if let Some((r, _)) = vs1
        && !require_vm(vm, r)
    {
        return false;
    }
    if let Some((r, _)) = vs2
        && !require_vm(vm, r)
    {
        return false;
    }
    if let (Some((r1, e1)), Some((r2, e2))) = (vs1, vs2)
        && e1 != e2
    {
        let emul1 = i32::from(e1) - i32::from(vt.sew_log2) + i32::from(vt.lmul);
        let emul2 = i32::from(e2) - i32::from(vt.sew_log2) + i32::from(vt.lmul);
        if overlapped(
            i32::from(r1),
            group_size(emul1),
            i32::from(r2),
            group_size(emul2),
        ) {
            return false;
        }
    }
    true
}

fn check_ss(vt: &VType, vd: u8, vs: u8, vm: bool) -> bool {
    require_vm(vm, vd) && align_ok(vd, vt.lmul) && align_ok(vs, vt.lmul) && require_vm(vm, vs)
}

fn check_sss(vt: &VType, vd: u8, vs1: u8, vs2: u8, vm: bool) -> bool {
    check_ss(vt, vd, vs2, vm) && require_vm(vm, vs1) && align_ok(vs1, vt.lmul)
}

fn check_ms(vt: &VType, vd: u8, vs: u8) -> bool {
    align_ok(vs, vt.lmul) && (vd == vs || require_noover(vd, 0, vs, vt.lmul))
}

fn check_mss(vt: &VType, vd: u8, vs1: u8, vs2: u8) -> bool {
    check_ms(vt, vd, vs2)
        && align_ok(vs1, vt.lmul)
        && (vd == vs1 || require_noover(vd, 0, vs1, vt.lmul))
}

fn wide_common(vt: &VType, vd: u8, vm: bool) -> bool {
    vt.lmul <= 2 && vt.sew_log2 < 3 && align_ok(vd, vt.lmul + 1) && require_vm(vm, vd)
}

fn check_ds(vt: &VType, vd: u8, vs: u8, vm: bool) -> bool {
    wide_common(vt, vd, vm)
        && require_vm(vm, vs)
        && align_ok(vs, vt.lmul)
        && require_noover(vd, vt.lmul + 1, vs, vt.lmul)
}

fn check_dd(vt: &VType, vd: u8, vs: u8, vm: bool) -> bool {
    wide_common(vt, vd, vm) && require_vm(vm, vs) && align_ok(vs, vt.lmul + 1)
}

fn check_dss(vt: &VType, vd: u8, vs1: u8, vs2: u8, vm: bool) -> bool {
    check_ds(vt, vd, vs2, vm)
        && require_vm(vm, vs1)
        && align_ok(vs1, vt.lmul)
        && require_noover(vd, vt.lmul + 1, vs1, vt.lmul)
}

fn check_dds(vt: &VType, vd: u8, vs1: u8, vs2: u8, vm: bool) -> bool {
    check_ds(vt, vd, vs1, vm)
        && input_eew(
            vt,
            Some((vs1, vt.sew_log2)),
            Some((vs2, vt.sew_log2 + 1)),
            vm,
        )
        && align_ok(vs2, vt.lmul + 1)
}

fn narrow_common(vt: &VType, vd: u8, vs: u8, vm: bool) -> bool {
    vt.lmul <= 2
        && vt.sew_log2 < 3
        && align_ok(vs, vt.lmul + 1)
        && align_ok(vd, vt.lmul)
        && require_vm(vm, vd)
}

fn check_sd(vt: &VType, vd: u8, vs: u8, vm: bool) -> bool {
    narrow_common(vt, vd, vs, vm)
        && require_vm(vm, vs)
        && (vd == vs || require_noover(vd, vt.lmul, vs, vt.lmul + 1))
}

fn check_sds(vt: &VType, vd: u8, vs1: u8, vs2: u8, vm: bool) -> bool {
    check_sd(vt, vd, vs2, vm)
        && input_eew(
            vt,
            Some((vs1, vt.sew_log2)),
            Some((vs2, vt.sew_log2 + 1)),
            vm,
        )
        && align_ok(vs1, vt.lmul)
}

fn check_slide(vt: &VType, vd: u8, vs2: u8, vm: bool, is_over: bool) -> bool {
    align_ok(vs2, vt.lmul)
        && align_ok(vd, vt.lmul)
        && require_vm(vm, vd)
        && require_vm(vm, vs2)
        && (!is_over || vd != vs2)
}

fn check_int_ext(vt: &VType, vd: u8, vs2: u8, div: u8, vm: bool) -> bool {
    let src_lmul = vt.lmul - div as i8;
    vt.sew_log2 >= div
        && vd != vs2
        && align_ok(vd, vt.lmul)
        && align_ok(vs2, src_lmul)
        && require_vm(vm, vd)
        && require_noover(vd, vt.lmul, vs2, src_lmul)
        && require_vm(vm, vs2)
}

/// QEMU `get_round`: fixed-point rounding increment for right shift `shift`.
fn get_round(vxrm: u8, v: u64, shift: u32) -> u64 {
    if shift == 0 || shift > 64 {
        return 0;
    }
    let d = if shift >= 64 { 0 } else { (v >> shift) & 1 };
    let d1 = (v >> (shift - 1)) & 1;
    let d1_bits = low_bits(v, shift);
    match vxrm & 3 {
        0 => d1,
        1 => {
            if shift > 1 {
                let d2_bits = low_bits(v, shift - 1);
                d1 & (u64::from(d2_bits != 0) | d)
            } else {
                d1 & d
            }
        }
        2 => 0,
        _ => u64::from(d == 0 && d1_bits != 0),
    }
}

fn avg_signed(vxrm: u8, a: u64, b: u64, bits: u32, add: bool) -> u64 {
    let mask = mask_for_bits(bits);
    if bits == 64 {
        let (res, over) = if add {
            let res = (a as i64).wrapping_add(b as i64);
            let over = (res ^ (a as i64)) & (res ^ (b as i64)) & i64::MIN;
            (res, over)
        } else {
            let res = (a as i64).wrapping_sub(b as i64);
            let over = (res ^ (a as i64)) & ((a as i64) ^ (b as i64)) & i64::MIN;
            (res, over)
        };
        let round = get_round(vxrm, res as u64, 1) as i64;
        ((res >> 1) ^ over).wrapping_add(round) as u64
    } else {
        let res = if add {
            sext_bits(a, bits).wrapping_add(sext_bits(b, bits))
        } else {
            sext_bits(a, bits).wrapping_sub(sext_bits(b, bits))
        };
        let round = get_round(vxrm, res as u64, 1) as i64;
        (res >> 1).wrapping_add(round) as u64 & mask
    }
}

fn avg_unsigned(vxrm: u8, a: u64, b: u64, bits: u32, add: bool) -> u64 {
    let mask = mask_for_bits(bits);
    if bits == 64 {
        let (res, over) = if add {
            let res = a.wrapping_add(b);
            (res, if res < a { 1u64 << 63 } else { 0 })
        } else {
            let res = a.wrapping_sub(b);
            (res, if res > a { 1u64 << 63 } else { 0 })
        };
        let round = get_round(vxrm, res, 1);
        ((res >> 1) | over).wrapping_add(round)
    } else if add {
        let res = (a & mask).wrapping_add(b & mask);
        let round = get_round(vxrm, res, 1);
        (res >> 1).wrapping_add(round) & mask
    } else {
        let res = (a & mask) as i64 - (b & mask) as i64;
        let round = get_round(vxrm, res as u64, 1) as i64;
        ((res >> 1).wrapping_add(round) as u64) & mask
    }
}

impl Hart {
    pub(crate) fn execute_vector(
        &mut self,
        v: &VectorInsn,
        ins: &Instruction,
        pc: u64,
        next: u64,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Exec {
        let xc = Xc {
            pc,
            bits: u64::from(ins.raw.bits),
        };
        let outcome = match *v {
            VectorInsn::Vsetvli { rd, rs1, vtypei } => {
                let avl = self.vset_avl(rd, rs1);
                self.exec_vset(rd, avl, u64::from(vtypei));
                Ok(())
            }
            VectorInsn::Vsetivli { rd, avl, vtypei } => {
                self.exec_vset(rd, u64::from(avl), u64::from(vtypei));
                Ok(())
            }
            VectorInsn::Vsetvl { rd, rs1, rs2 } => {
                let raw = self.state.read_x(Reg::X(rs2));
                let avl = self.vset_avl(rd, rs1);
                self.exec_vset(rd, avl, raw);
                Ok(())
            }
            VectorInsn::Arith {
                op,
                vd,
                vs2,
                src,
                vm,
            } => self.exec_arith(op, vd, vs2, src, vm, xc),
            VectorInsn::ToX { op, rd, vs2, vm } => self.exec_to_x(op, rd, vs2, vm, xc),
            VectorInsn::FromX { vd, rs1 } => self.exec_from_x(vd, rs1, xc),
            VectorInsn::ToF { rd, vs2 } => self.exec_to_f(rd, vs2, xc),
            VectorInsn::FromF { vd, rs1 } => self.exec_from_f(vd, rs1, xc),
            VectorInsn::MoveWhole { vd, vs2, nf } => self.exec_move_whole(vd, vs2, nf, xc),
            VectorInsn::WholeMem {
                is_store,
                vd,
                rs1,
                nf,
                width,
            } => self.exec_whole_mem(is_store, vd, rs1, nf, width, xc, bus, obs),
            VectorInsn::Mem {
                is_store,
                kind,
                width,
                nf,
                vd,
                rs1,
                rs2,
                vm,
            } => self.exec_mem(is_store, kind, width, nf, vd, rs1, rs2, vm, xc, bus, obs),
        };
        match outcome {
            Ok(()) => Exec::Next(next),
            Err(exec) => exec,
        }
    }

    fn vset_avl(&self, rd: u8, rs1: u8) -> u64 {
        if rd == 0 && rs1 == 0 {
            self.state.vl
        } else if rs1 == 0 {
            RV_VLEN_MAX
        } else {
            self.state.read_x(Reg::X(rs1))
        }
    }

    fn exec_vset(&mut self, rd: u8, avl: u64, raw: u64) {
        let vlmax = if raw >> 8 == 0 {
            vector_vlmax(raw)
        } else {
            None
        };
        let (vtype, vl) = match vlmax {
            Some(vlmax) => (raw, avl.min(vlmax)),
            None => (1u64 << 63, 0),
        };
        self.state.vtype = vtype;
        self.state.vl = vl;
        self.state.vstart = 0;
        if rd != 0 {
            self.state.write_x(Reg::X(rd), vl);
        }
        self.state.mark_vs_dirty();
    }

    fn exec_to_x(&mut self, op: VectorOp, rd: u8, vs2: u8, vm: bool, xc: Xc) -> Result<(), Exec> {
        if is_vill(&self.state) {
            return Err(xc.illegal());
        }
        match op {
            VectorOp::VmvX => {
                let Some(vt) = VType::parse(&self.state) else {
                    return Err(xc.illegal());
                };
                self.state.mark_vs_dirty();
                let raw = elem_read(&self.state, vs2, 0, u32::from(vt.sew_log2));
                let value = sext_bits(raw, vt.sew_bits()) as u64;
                if rd != 0 {
                    self.state.write_x(Reg::X(rd), value);
                }
                self.state.vstart = 0;
                Ok(())
            }
            VectorOp::Vcpop | VectorOp::Vfirst => {
                if self.state.vstart != 0 {
                    return Err(xc.illegal());
                }
                let Some(vt) = VType::parse(&self.state) else {
                    return Err(xc.illegal());
                };
                // QEMU trans_vcpop_m/vfirst_m do not call finalize_rvv_inst: these
                // instructions leave vector state untouched and do not dirty mstatus.VS.
                let mut count = 0u64;
                let mut first: Option<u64> = None;
                for i in 0..vt.vl {
                    if (vm || mask_get(&self.state, 0, i)) && mask_get(&self.state, vs2, i) {
                        if op == VectorOp::Vcpop {
                            count += 1;
                        } else {
                            first = Some(i);
                            break;
                        }
                    }
                }
                let value = match op {
                    VectorOp::Vcpop => count,
                    _ => first.unwrap_or(u64::MAX),
                };
                if rd != 0 {
                    self.state.write_x(Reg::X(rd), value);
                }
                self.state.vstart = 0;
                Ok(())
            }
            _ => Err(xc.illegal()),
        }
    }

    fn exec_from_x(&mut self, vd: u8, rs1: u8, xc: Xc) -> Result<(), Exec> {
        if is_vill(&self.state) {
            return Err(xc.illegal());
        }
        let Some(vt) = VType::parse(&self.state) else {
            return Err(xc.illegal());
        };
        self.state.mark_vs_dirty();
        if self.state.vstart < vt.vl {
            let value = self.state.read_x(Reg::X(rs1)) & vt.mask();
            elem_write(&mut self.state, vd, 0, u32::from(vt.sew_log2), value);
        }
        self.state.vstart = 0;
        Ok(())
    }

    fn exec_move_whole(&mut self, vd: u8, vs2: u8, nf: u8, xc: Xc) -> Result<(), Exec> {
        if is_vill(&self.state) || !vd.is_multiple_of(nf) || !vs2.is_multiple_of(nf) {
            return Err(xc.illegal());
        }
        let Some(vt) = VType::parse(&self.state) else {
            return Err(xc.illegal());
        };
        self.state.mark_vs_dirty();
        let maxsz = usize::from(nf) * VLENB;
        let startb = (self.state.vstart as usize).saturating_mul(vt.sew_bytes() as usize);
        if startb < maxsz {
            for off in startb..maxsz {
                let b = byte_read(&self.state, vs2, off);
                byte_write(&mut self.state, vd, off, b);
            }
        }
        self.state.vstart = 0;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_whole_mem(
        &mut self,
        is_store: bool,
        vd: u8,
        rs1: u8,
        nf: u8,
        width: VecWidth,
        xc: Xc,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Result<(), Exec> {
        if !vd.is_multiple_of(nf) {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        let esz = width.bytes();
        let max_elems = (VLENB as u32) / esz;
        let evl = u64::from(nf) * u64::from(max_elems);
        let base = self.state.read_x(Reg::X(rs1));
        let log2 = width.log2();
        let mut i = self.state.vstart;
        if i >= evl {
            self.state.vstart = 0;
            return Ok(());
        }
        while i < evl {
            let va = base.wrapping_add(i << log2);
            let off = i as usize * esz as usize;
            if is_store {
                let mut value = 0u64;
                for k in 0..esz as usize {
                    value |= u64::from(byte_read(&self.state, vd, off + k)) << (8 * k);
                }
                if let Err(trap) = self.write_data(va, esz, value, xc.pc, bus, obs) {
                    self.state.vstart = i;
                    return Err(Exec::Trap(trap));
                }
            } else {
                match self.read_data(va, esz, xc.pc, bus, obs) {
                    Ok(value) => {
                        for k in 0..esz as usize {
                            byte_write(
                                &mut self.state,
                                vd,
                                off + k,
                                ((value >> (8 * k)) & 0xff) as u8,
                            );
                        }
                    }
                    Err(trap) => {
                        self.state.vstart = i;
                        return Err(Exec::Trap(trap));
                    }
                }
            }
            i += 1;
        }
        self.state.vstart = 0;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_mem(
        &mut self,
        is_store: bool,
        kind: MemKind,
        width: VecWidth,
        nf: u8,
        vd: u8,
        rs1: u8,
        rs2: u8,
        vm: bool,
        xc: Xc,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Result<(), Exec> {
        if kind == MemKind::Mask {
            return self.exec_mem_mask(is_store, vd, rs1, xc, bus, obs);
        }
        let Some(vt) = VType::parse(&self.state) else {
            return Err(xc.illegal());
        };
        let log2 = width.log2();
        let eew_log2 = log2 as i8;
        let emul = eew_log2 - vt.sew_log2 as i8 + vt.lmul;
        let emul_ok = (-3..=3).contains(&emul);
        match kind {
            MemKind::IndexedUnordered | MemKind::IndexedOrdered => {
                let index_ok = emul_ok
                    && align_ok(rs2, emul)
                    && align_ok(vd, vt.lmul)
                    && nf_ok(vd, nf, vt.lmul);
                let overlap_ok = if is_store {
                    let vm_ok = require_vm(vm, vd) && require_vm(vm, rs2);
                    let eew_ok = eew_log2 == vt.sew_log2 as i8
                        || !overlapped(
                            i32::from(vd),
                            group_regs(vt.lmul),
                            i32::from(rs2),
                            group_size(i32::from(emul)),
                        );
                    vm_ok && eew_ok
                } else {
                    let mut ok = require_vm(vm, vd) && require_vm(vm, rs2);
                    for s in 0..i32::from(nf) {
                        let seg_vd = i32::from(vd) + group_regs(vt.lmul) * s;
                        let seg_u = seg_vd as u8;
                        if eew_log2 > vt.sew_log2 as i8 {
                            if seg_u != rs2 {
                                ok &= require_noover(seg_u, vt.lmul, rs2, emul);
                            }
                        } else if eew_log2 < vt.sew_log2 as i8 {
                            ok &= require_noover(seg_u, vt.lmul, rs2, emul);
                        }
                        if nf > 1 {
                            ok &= !overlapped(
                                seg_vd,
                                group_regs(vt.lmul),
                                i32::from(rs2),
                                group_size(i32::from(emul)),
                            );
                        }
                    }
                    ok
                };
                if !index_ok || !overlap_ok {
                    return Err(xc.illegal());
                }
                self.exec_mem_indexed(vt, is_store, width, nf, vd, rs1, rs2, vm, xc, bus, obs)
            }
            MemKind::FaultOnlyFirst => {
                let ok = emul_ok && align_ok(vd, emul) && nf_ok(vd, nf, emul) && require_vm(vm, vd);
                if !ok {
                    return Err(xc.illegal());
                }
                self.exec_ldff(&vt, width, vd, rs1, vm, xc, bus, obs)
            }
            _ => {
                let ok = emul_ok
                    && align_ok(vd, emul)
                    && nf_ok(vd, nf, emul)
                    && (is_store || require_vm(vm, vd));
                if !ok {
                    return Err(xc.illegal());
                }
                self.exec_mem_unit_strided(
                    vt, kind, emul, is_store, width, nf, vd, rs1, rs2, vm, xc, bus, obs,
                )
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_mem_mask(
        &mut self,
        is_store: bool,
        vd: u8,
        rs1: u8,
        xc: Xc,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Result<(), Exec> {
        if is_vill(&self.state) {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        let evl = (self.state.vl + 7) >> 3;
        let base = self.state.read_x(Reg::X(rs1));
        let mut i = self.state.vstart;
        if i >= evl {
            self.state.vstart = 0;
            return Ok(());
        }
        while i < evl {
            let va = base.wrapping_add(i);
            if is_store {
                let b = byte_read(&self.state, vd, i as usize);
                if let Err(trap) = self.write_data(va, 1, u64::from(b), xc.pc, bus, obs) {
                    self.state.vstart = i;
                    return Err(Exec::Trap(trap));
                }
            } else {
                match self.read_data(va, 1, xc.pc, bus, obs) {
                    Ok(v) => byte_write(&mut self.state, vd, i as usize, v as u8),
                    Err(trap) => {
                        self.state.vstart = i;
                        return Err(Exec::Trap(trap));
                    }
                }
            }
            i += 1;
        }
        self.state.vstart = 0;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_mem_unit_strided(
        &mut self,
        vt: VType,
        kind: MemKind,
        emul: i8,
        is_store: bool,
        width: VecWidth,
        nf: u8,
        vd: u8,
        rs1: u8,
        rs2: u8,
        vm: bool,
        xc: Xc,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Result<(), Exec> {
        self.state.mark_vs_dirty();
        let log2 = width.log2();
        let esz = width.bytes();
        let base = self.state.read_x(Reg::X(rs1));
        let stride = if kind == MemKind::Strided {
            self.state.read_x(Reg::X(rs2))
        } else {
            u64::from(nf) << log2
        };
        let me = max_elems(i32::from(emul.max(0)), log2);
        let mut i = self.state.vstart;
        if i >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        while i < vt.vl {
            for k in 0..nf {
                if !vm && !mask_get(&self.state, 0, i) {
                    continue;
                }
                let va = if kind == MemKind::Strided {
                    base.wrapping_add(stride.wrapping_mul(i))
                        .wrapping_add(u64::from(k) << log2)
                } else {
                    base.wrapping_add((i * u64::from(nf) + u64::from(k)) << log2)
                };
                let elem = i + u64::from(k) * me;
                if is_store {
                    let value = elem_read(&self.state, vd, elem, log2);
                    if let Err(trap) = self.write_data(va, esz, value, xc.pc, bus, obs) {
                        self.state.vstart = i;
                        return Err(Exec::Trap(trap));
                    }
                } else {
                    match self.read_data(va, esz, xc.pc, bus, obs) {
                        Ok(value) => elem_write(&mut self.state, vd, elem, log2, value),
                        Err(trap) => {
                            self.state.vstart = i;
                            return Err(Exec::Trap(trap));
                        }
                    }
                }
            }
            i += 1;
        }
        self.state.vstart = 0;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_mem_indexed(
        &mut self,
        vt: VType,
        is_store: bool,
        width: VecWidth,
        nf: u8,
        vd: u8,
        rs1: u8,
        rs2: u8,
        vm: bool,
        xc: Xc,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Result<(), Exec> {
        self.state.mark_vs_dirty();
        let index_log2 = width.log2();
        let sew_log2 = u32::from(vt.sew_log2);
        let esz = vt.sew_bytes();
        let base = self.state.read_x(Reg::X(rs1));
        let me = max_elems(i32::from(vt.lmul.max(0)), sew_log2);
        let mut i = self.state.vstart;
        if i >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        while i < vt.vl {
            for k in 0..nf {
                if !vm && !mask_get(&self.state, 0, i) {
                    continue;
                }
                let idx = elem_read(&self.state, rs2, i, index_log2);
                let va = base
                    .wrapping_add(idx)
                    .wrapping_add(u64::from(k) << sew_log2);
                let elem = i + u64::from(k) * me;
                if is_store {
                    let value = elem_read(&self.state, vd, elem, sew_log2);
                    if let Err(trap) = self.write_data(va, esz, value, xc.pc, bus, obs) {
                        self.state.vstart = i;
                        return Err(Exec::Trap(trap));
                    }
                } else {
                    match self.read_data(va, esz, xc.pc, bus, obs) {
                        Ok(value) => elem_write(&mut self.state, vd, elem, sew_log2, value),
                        Err(trap) => {
                            self.state.vstart = i;
                            return Err(Exec::Trap(trap));
                        }
                    }
                }
            }
            i += 1;
        }
        self.state.vstart = 0;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_ldff(
        &mut self,
        vt: &VType,
        width: VecWidth,
        vd: u8,
        rs1: u8,
        vm: bool,
        xc: Xc,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Result<(), Exec> {
        let log2 = width.log2();
        let esz = width.bytes();
        let base = self.state.read_x(Reg::X(rs1));
        let mut i = self.state.vstart;
        if i >= vt.vl {
            self.state.vstart = 0;
            self.state.mark_vs_dirty();
            return Ok(());
        }
        while i < vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                i += 1;
                continue;
            }
            let va = base.wrapping_add(i << log2);
            match self.read_data(va, esz, xc.pc, bus, obs) {
                Ok(value) => elem_write(&mut self.state, vd, i, log2, value),
                Err(trap) => {
                    if i == 0 {
                        // Frozen QEMU 11.1.3 oracle (S0 probe): a fault-only-first
                        // fault on element 0 traps with cause 5, vstart=0, and
                        // leaves vl=1 (clamped to the vlmax prefix that was probed).
                        self.state.vl = 1;
                        return Err(Exec::Trap(trap));
                    }
                    self.state.vl = i;
                    self.state.vstart = 0;
                    self.state.mark_vs_dirty();
                    return Ok(());
                }
            }
            i += 1;
        }
        self.state.vstart = 0;
        self.state.mark_vs_dirty();
        Ok(())
    }

    fn exec_arith(
        &mut self,
        op: VectorOp,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        let Some(vt) = VType::parse(&self.state) else {
            return Err(xc.illegal());
        };
        if op.is_fp() {
            return self.exec_fp_arith(op, vt, vd, vs2, src, vm, xc);
        }
        match op {
            VectorOp::Vredsum
            | VectorOp::Vredand
            | VectorOp::Vredor
            | VectorOp::Vredxor
            | VectorOp::Vredminu
            | VectorOp::Vredmin
            | VectorOp::Vredmaxu
            | VectorOp::Vredmax => self.exec_reduction(op, vt, vd, vs2, src, vm, xc),
            VectorOp::Vwredsumu | VectorOp::Vwredsum => {
                self.exec_wide_reduction(op, vt, vd, vs2, src, vm, xc)
            }
            VectorOp::Vrgather | VectorOp::Vrgatherei16 => {
                self.exec_rgather(op, vt, vd, vs2, src, vm, xc)
            }
            VectorOp::Vslideup
            | VectorOp::Vslidedown
            | VectorOp::Vslide1up
            | VectorOp::Vslide1down => self.exec_slide(op, vt, vd, vs2, src, vm, xc),
            VectorOp::Vmsbf | VectorOp::Vmsif | VectorOp::Vmsof => {
                self.exec_msetm(op, vt, vd, vs2, vm, xc)
            }
            VectorOp::Viota => self.exec_iota_vid(op, vt, vd, vs2, vm, xc),
            VectorOp::Vid => self.exec_iota_vid(op, vt, vd, vs2, vm, xc),
            VectorOp::Vcompress => self.exec_compress(vt, vd, vs2, src, xc),
            VectorOp::VzextVf2
            | VectorOp::VzextVf4
            | VectorOp::VzextVf8
            | VectorOp::VsextVf2
            | VectorOp::VsextVf4
            | VectorOp::VsextVf8 => self.exec_int_ext(op, vt, vd, vs2, vm, xc),
            VectorOp::Vmand
            | VectorOp::Vmnand
            | VectorOp::Vmandn
            | VectorOp::Vmor
            | VectorOp::Vmxor
            | VectorOp::Vmorn
            | VectorOp::Vmnor
            | VectorOp::Vmxnor => self.exec_mask_logic(op, vt, vd, vs2, src, xc),
            VectorOp::Vnsrl | VectorOp::Vnsra | VectorOp::Vnclipu | VectorOp::Vnclip => {
                self.exec_narrow(op, vt, vd, vs2, src, vm, xc)
            }
            VectorOp::Vwaddu
            | VectorOp::Vwadd
            | VectorOp::Vwsubu
            | VectorOp::Vwsub
            | VectorOp::VwadduW
            | VectorOp::VwaddW
            | VectorOp::VwsubuW
            | VectorOp::VwsubW => self.exec_widen_addsub(op, vt, vd, vs2, src, vm, xc),
            VectorOp::Vwmulu | VectorOp::Vwmulsu | VectorOp::Vwmul => {
                self.exec_widen_mul(op, vt, vd, vs2, src, vm, xc)
            }
            VectorOp::Vwmaccu | VectorOp::Vwmacc | VectorOp::Vwmaccsu | VectorOp::Vwmaccus => {
                self.exec_widen_macc(op, vt, vd, vs2, src, vm, xc)
            }
            VectorOp::Vmv
            | VectorOp::Vmerge
            | VectorOp::Vadc
            | VectorOp::Vsbc
            | VectorOp::Vmadc
            | VectorOp::Vmsbc => self.exec_carry_move(op, vt, vd, vs2, src, vm, xc),
            _ => self.exec_single(op, vt, vd, vs2, src, vm, xc),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_reduction(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        let VecSrc::Vs(acc_reg) = src else {
            return Err(xc.illegal());
        };
        if vt.vstart != 0
            || !require_vm(vm, acc_reg)
            || !require_vm(vm, vs2)
            || !align_ok(vs2, vt.lmul)
        {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        let mask = vt.mask();
        let sew_bits = vt.sew_bits();
        let log2 = u32::from(vt.sew_log2);
        let mut acc = elem_read(&self.state, acc_reg, 0, log2);
        for i in 0..vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                continue;
            }
            let v = elem_read(&self.state, vs2, i, log2);
            acc = match op {
                VectorOp::Vredsum => acc.wrapping_add(v),
                VectorOp::Vredand => acc & v,
                VectorOp::Vredor => acc | v,
                VectorOp::Vredxor => acc ^ v,
                VectorOp::Vredminu => acc.min(v),
                VectorOp::Vredmaxu => acc.max(v),
                VectorOp::Vredmin => {
                    (sext_bits(acc, sew_bits).min(sext_bits(v, sew_bits)) as u64) & mask
                }
                VectorOp::Vredmax => {
                    (sext_bits(acc, sew_bits).max(sext_bits(v, sew_bits)) as u64) & mask
                }
                _ => return Err(xc.illegal()),
            };
            acc &= mask;
        }
        if vt.vl > 0 {
            elem_write(&mut self.state, vd, 0, log2, acc & mask);
        }
        self.state.vstart = 0;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_wide_reduction(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        let VecSrc::Vs(acc_reg) = src else {
            return Err(xc.illegal());
        };
        let ok = vt.sew_log2 < 3
            && vt.vstart == 0
            && require_vm(vm, acc_reg)
            && require_vm(vm, vs2)
            && align_ok(vs2, vt.lmul)
            && !overlapped(i32::from(acc_reg), 1, i32::from(vs2), group_regs(vt.lmul));
        if !ok {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        let wmask = vt.wide_mask();
        let sew_log2 = u32::from(vt.sew_log2);
        let mut acc = elem_read(&self.state, acc_reg, 0, sew_log2 + 1);
        for i in 0..vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                continue;
            }
            let v = elem_read(&self.state, vs2, i, sew_log2);
            let ext = if op == VectorOp::Vwredsum {
                (sext_bits(v, vt.sew_bits()) as u64) & wmask
            } else {
                v & vt.mask()
            };
            acc = acc.wrapping_add(ext) & wmask;
        }
        if vt.vl > 0 {
            elem_write(&mut self.state, vd, 0, sew_log2 + 1, acc & wmask);
        }
        self.state.vstart = 0;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_widen_addsub(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        let is_w = matches!(
            op,
            VectorOp::VwadduW | VectorOp::VwaddW | VectorOp::VwsubuW | VectorOp::VwsubW
        );
        let ok = match (is_w, src) {
            (false, VecSrc::Vs(r)) => check_dss(&vt, vd, r, vs2, vm),
            (false, VecSrc::X(_)) => check_ds(&vt, vd, vs2, vm),
            (true, VecSrc::Vs(r)) => check_dds(&vt, vd, r, vs2, vm),
            (true, VecSrc::X(_)) => check_dd(&vt, vd, vs2, vm),
            _ => false,
        };
        if !ok {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        if vt.vstart >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        let sew_bits = vt.sew_bits();
        let wmask = vt.wide_mask();
        let mask = vt.mask();
        let signed = matches!(
            op,
            VectorOp::Vwadd | VectorOp::Vwsub | VectorOp::VwaddW | VectorOp::VwsubW
        );
        let subtract = matches!(
            op,
            VectorOp::Vwsubu | VectorOp::Vwsub | VectorOp::VwsubuW | VectorOp::VwsubW
        );
        let src_reg = match src {
            VecSrc::Vs(r) => Some(r),
            _ => None,
        };
        let scalar = match src {
            VecSrc::X(r) => self.state.read_x(Reg::X(r)) & mask,
            _ => 0,
        };
        let ext = |raw: u64| -> u64 {
            if signed {
                (sext_bits(raw, sew_bits) as u64) & wmask
            } else {
                raw & mask
            }
        };
        let sew_log2 = u32::from(vt.sew_log2);
        let mut i = vt.vstart;
        while i < vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                i += 1;
                continue;
            }
            let b_raw = match src_reg {
                Some(r) => elem_read(&self.state, r, i, sew_log2),
                None => scalar,
            };
            let a = if is_w {
                elem_read(&self.state, vs2, i, sew_log2 + 1) & wmask
            } else {
                ext(elem_read(&self.state, vs2, i, sew_log2))
            };
            let b = ext(b_raw);
            let out = if subtract {
                a.wrapping_sub(b)
            } else {
                a.wrapping_add(b)
            };
            elem_write(&mut self.state, vd, i, sew_log2 + 1, out & wmask);
            i += 1;
        }
        self.state.vstart = 0;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_widen_mul(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        let ok = match src {
            VecSrc::Vs(r) => check_dss(&vt, vd, r, vs2, vm),
            VecSrc::X(_) => check_ds(&vt, vd, vs2, vm),
            _ => false,
        };
        if !ok {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        if vt.vstart >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        let mask = vt.mask();
        let wmask = vt.wide_mask();
        let sew_bits = vt.sew_bits();
        let sew_log2 = u32::from(vt.sew_log2);
        let src_reg = match src {
            VecSrc::Vs(r) => Some(r),
            _ => None,
        };
        let scalar = match src {
            VecSrc::X(r) => self.state.read_x(Reg::X(r)) & mask,
            _ => 0,
        };
        let mut i = vt.vstart;
        while i < vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                i += 1;
                continue;
            }
            let a = elem_read(&self.state, vs2, i, sew_log2);
            let b = match src_reg {
                Some(r) => elem_read(&self.state, r, i, sew_log2),
                None => scalar,
            };
            let prod = match op {
                VectorOp::Vwmulu => (a & mask).wrapping_mul(b & mask),
                VectorOp::Vwmul => {
                    sext_bits(a, sew_bits).wrapping_mul(sext_bits(b, sew_bits)) as u64
                }
                VectorOp::Vwmulsu => sext_bits(a, sew_bits).wrapping_mul((b & mask) as i64) as u64,
                _ => return Err(xc.illegal()),
            };
            elem_write(&mut self.state, vd, i, sew_log2 + 1, prod & wmask);
            i += 1;
        }
        self.state.vstart = 0;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_widen_macc(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        let dsize = group_regs(vt.lmul + 1);
        let ssize = group_regs(vt.lmul);
        let ok = match (op, src) {
            (VectorOp::Vwmaccus, VecSrc::X(_)) => {
                check_ds(&vt, vd, vs2, vm)
                    && !overlapped(i32::from(vd), dsize, i32::from(vs2), ssize)
            }
            (_, VecSrc::Vs(r)) => {
                check_dss(&vt, vd, r, vs2, vm)
                    && !overlapped(i32::from(vd), dsize, i32::from(r), ssize)
                    && !overlapped(i32::from(vd), dsize, i32::from(vs2), ssize)
            }
            (_, VecSrc::X(_)) => {
                check_ds(&vt, vd, vs2, vm)
                    && !overlapped(i32::from(vd), dsize, i32::from(vs2), ssize)
            }
            _ => false,
        };
        if !ok {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        if vt.vstart >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        let mask = vt.mask();
        let wmask = vt.wide_mask();
        let sew_bits = vt.sew_bits();
        let sew_log2 = u32::from(vt.sew_log2);
        let src_reg = match src {
            VecSrc::Vs(r) => Some(r),
            _ => None,
        };
        let scalar = match src {
            VecSrc::X(r) => self.state.read_x(Reg::X(r)) & mask,
            _ => 0,
        };
        let mut i = vt.vstart;
        while i < vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                i += 1;
                continue;
            }
            let a = elem_read(&self.state, vs2, i, sew_log2);
            let b_raw = match src_reg {
                Some(r) => elem_read(&self.state, r, i, sew_log2),
                None => scalar,
            };
            let d = elem_read(&self.state, vd, i, sew_log2 + 1) & wmask;
            let prod = match op {
                VectorOp::Vwmaccu => (a & mask).wrapping_mul(b_raw & mask),
                VectorOp::Vwmacc => {
                    sext_bits(a, sew_bits).wrapping_mul(sext_bits(b_raw, sew_bits)) as u64
                }
                VectorOp::Vwmaccsu => {
                    sext_bits(b_raw & mask, sew_bits).wrapping_mul((a & mask) as i64) as u64
                }
                VectorOp::Vwmaccus => {
                    sext_bits(a, sew_bits).wrapping_mul((b_raw & mask) as i64) as u64
                }
                _ => return Err(xc.illegal()),
            };
            let out = d.wrapping_add(prod) & wmask;
            elem_write(&mut self.state, vd, i, sew_log2 + 1, out);
            i += 1;
        }
        self.state.vstart = 0;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_narrow(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        let ok = match src {
            VecSrc::Vs(r) => check_sds(&vt, vd, r, vs2, vm),
            VecSrc::X(_) | VecSrc::Imm(_) | VecSrc::F(_) => check_sd(&vt, vd, vs2, vm),
        };
        if !ok {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        if vt.vstart >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        let mask = vt.mask();
        let wmask = vt.wide_mask();
        let sew_bits = vt.sew_bits();
        let wide_bits = vt.wide_bits();
        let shift_mask = u64::from(wide_bits - 1);
        let sew_log2 = u32::from(vt.sew_log2);
        let vxrm = vt.vxrm;
        let src_reg = match src {
            VecSrc::Vs(r) => Some(r),
            _ => None,
        };
        let scalar = match src {
            VecSrc::X(r) => self.state.read_x(Reg::X(r)) & mask,
            VecSrc::Imm(v) => u64::from(v),
            VecSrc::Vs(_) | VecSrc::F(_) => 0,
        };
        let mut i = vt.vstart;
        while i < vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                i += 1;
                continue;
            }
            let wide = elem_read(&self.state, vs2, i, sew_log2 + 1) & wmask;
            let b = match src_reg {
                Some(r) => elem_read(&self.state, r, i, sew_log2),
                None => scalar,
            };
            let shift = (b & shift_mask) as u32;
            let out = match op {
                VectorOp::Vnsrl => (wide >> shift) & mask,
                VectorOp::Vnsra => ((sext_bits(wide, wide_bits) >> shift) as u64) & mask,
                VectorOp::Vnclipu => {
                    let round = get_round(vxrm, wide, shift);
                    let res = (wide >> shift).wrapping_add(round);
                    if res > mask {
                        self.state.vxsat = true;
                        mask
                    } else {
                        res
                    }
                }
                VectorOp::Vnclip => {
                    let sa = sext_bits(wide, wide_bits);
                    let round = get_round(vxrm, wide, shift) as i64;
                    let res = (sa >> shift).wrapping_add(round);
                    let (min, max) = signed_range(sew_bits);
                    if i128::from(res) > max {
                        self.state.vxsat = true;
                        max as u64 & mask
                    } else if i128::from(res) < min {
                        self.state.vxsat = true;
                        (min as u64) & mask
                    } else {
                        (res as u64) & mask
                    }
                }
                _ => return Err(xc.illegal()),
            };
            elem_write(&mut self.state, vd, i, sew_log2, out & mask);
            i += 1;
        }
        self.state.vstart = 0;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_rgather(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        let ok = match op {
            VectorOp::Vrgatherei16 => {
                let VecSrc::Vs(r) = src else {
                    return Err(xc.illegal());
                };
                let emul = 1 - i32::from(vt.sew_log2) + i32::from(vt.lmul);
                let eew_ok = input_eew(&vt, Some((r, 1)), Some((vs2, vt.sew_log2)), vm);
                let lmul_ok = (-3..=3).contains(&emul);
                lmul_ok
                    && eew_ok
                    && align_ok(vd, vt.lmul)
                    && align_ok(r, emul as i8)
                    && align_ok(vs2, vt.lmul)
                    && vd != vs2
                    && vd != r
                    && !overlapped(
                        i32::from(vd),
                        group_regs(vt.lmul),
                        i32::from(r),
                        group_size(emul),
                    )
                    && !overlapped(
                        i32::from(vd),
                        group_regs(vt.lmul),
                        i32::from(vs2),
                        group_regs(vt.lmul),
                    )
                    && require_vm(vm, vd)
            }
            VectorOp::Vrgather => match src {
                VecSrc::Vs(r) => {
                    input_eew(&vt, Some((r, vt.sew_log2)), Some((vs2, vt.sew_log2)), vm)
                        && align_ok(vd, vt.lmul)
                        && align_ok(r, vt.lmul)
                        && align_ok(vs2, vt.lmul)
                        && vd != vs2
                        && vd != r
                        && require_vm(vm, vd)
                }
                VecSrc::X(_) | VecSrc::Imm(_) | VecSrc::F(_) => {
                    input_eew(&vt, None, Some((vs2, vt.sew_log2)), vm)
                        && align_ok(vd, vt.lmul)
                        && align_ok(vs2, vt.lmul)
                        && vd != vs2
                        && require_vm(vm, vd)
                }
            },
            _ => false,
        };
        if !ok {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        if vt.vstart >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        let sew_log2 = u32::from(vt.sew_log2);
        let vlmax = vt.vlmax;
        let scalar = match src {
            VecSrc::X(r) => self.state.read_x(Reg::X(r)),
            VecSrc::Imm(v) => u64::from(v),
            VecSrc::Vs(_) | VecSrc::F(_) => 0,
        };
        let src_reg = match src {
            VecSrc::Vs(r) => Some(r),
            _ => None,
        };
        let mut i = vt.vstart;
        while i < vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                i += 1;
                continue;
            }
            let index = match src_reg {
                Some(r) if op == VectorOp::Vrgatherei16 => {
                    u64::from(elem_read(&self.state, r, i, 1) as u16)
                }
                Some(r) => elem_read(&self.state, r, i, sew_log2) & vt.mask(),
                None => scalar,
            };
            let val = if index >= vlmax {
                0
            } else {
                elem_read(&self.state, vs2, index, sew_log2)
            };
            elem_write(&mut self.state, vd, i, sew_log2, val);
            i += 1;
        }
        self.state.vstart = 0;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_slide(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        let is_over = matches!(op, VectorOp::Vslideup | VectorOp::Vslide1up);
        let src_ok = match op {
            VectorOp::Vslide1up | VectorOp::Vslide1down => matches!(src, VecSrc::X(_)),
            VectorOp::Vslideup | VectorOp::Vslidedown => {
                matches!(src, VecSrc::X(_) | VecSrc::Imm(_))
            }
            _ => false,
        };
        if !src_ok || !check_slide(&vt, vd, vs2, vm, is_over) {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        if vt.vstart >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        let mask = vt.mask();
        let sew_log2 = u32::from(vt.sew_log2);
        let vlmax = vt.vlmax;
        let vl = vt.vl;
        let scalar = match src {
            VecSrc::X(r) => self.state.read_x(Reg::X(r)),
            VecSrc::Imm(v) => u64::from(v),
            VecSrc::Vs(_) | VecSrc::F(_) => 0,
        };
        match op {
            VectorOp::Vslideup => {
                let start = vt.vstart.max(scalar);
                let mut i = start;
                while i < vl {
                    if vm || mask_get(&self.state, 0, i) {
                        let v = elem_read(&self.state, vs2, i - scalar, sew_log2);
                        elem_write(&mut self.state, vd, i, sew_log2, v);
                    }
                    i += 1;
                }
            }
            VectorOp::Vslidedown => {
                let i_min = vlmax.saturating_sub(scalar).min(vl);
                let i_max = i_min.max(vt.vstart);
                let mut i = vt.vstart;
                while i < i_max {
                    if vm || mask_get(&self.state, 0, i) {
                        let v = elem_read(&self.state, vs2, i + scalar, sew_log2);
                        elem_write(&mut self.state, vd, i, sew_log2, v);
                    }
                    i += 1;
                }
                while i < vl {
                    if vm || mask_get(&self.state, 0, i) {
                        elem_write(&mut self.state, vd, i, sew_log2, 0);
                    }
                    i += 1;
                }
            }
            VectorOp::Vslide1up => {
                let s = scalar & mask;
                let mut i = vt.vstart;
                while i < vl {
                    if vm || mask_get(&self.state, 0, i) {
                        let v = if i == 0 {
                            s
                        } else {
                            elem_read(&self.state, vs2, i - 1, sew_log2)
                        };
                        elem_write(&mut self.state, vd, i, sew_log2, v);
                    }
                    i += 1;
                }
            }
            VectorOp::Vslide1down => {
                let s = scalar & mask;
                let mut i = vt.vstart;
                while i < vl {
                    if vm || mask_get(&self.state, 0, i) {
                        let v = if i + 1 == vl {
                            s
                        } else {
                            elem_read(&self.state, vs2, i + 1, sew_log2)
                        };
                        elem_write(&mut self.state, vd, i, sew_log2, v);
                    }
                    i += 1;
                }
            }
            _ => return Err(xc.illegal()),
        }
        self.state.vstart = 0;
        Ok(())
    }

    fn exec_msetm(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        if vt.vstart != 0 || !require_vm(vm, vd) || vd == vs2 {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        let mut first = false;
        for i in 0..vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                continue;
            }
            if first {
                mask_set(&mut self.state, vd, i, false);
                continue;
            }
            if mask_get(&self.state, vs2, i) {
                first = true;
                mask_set(&mut self.state, vd, i, op != VectorOp::Vmsbf);
            } else {
                mask_set(&mut self.state, vd, i, op != VectorOp::Vmsof);
            }
        }
        self.state.vstart = 0;
        Ok(())
    }

    fn exec_iota_vid(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        let ok = match op {
            VectorOp::Viota => {
                !overlapped(i32::from(vd), group_regs(vt.lmul), i32::from(vs2), 1)
                    && require_vm(vm, vd)
                    && align_ok(vd, vt.lmul)
                    && vt.vstart == 0
            }
            VectorOp::Vid => align_ok(vd, vt.lmul) && require_vm(vm, vd),
            _ => false,
        };
        if !ok {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        if vt.vstart >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        let mask = vt.mask();
        let sew_log2 = u32::from(vt.sew_log2);
        match op {
            VectorOp::Viota => {
                let mut sum = 0u64;
                for i in 0..vt.vl {
                    if !vm && !mask_get(&self.state, 0, i) {
                        continue;
                    }
                    elem_write(&mut self.state, vd, i, sew_log2, sum & mask);
                    if mask_get(&self.state, vs2, i) {
                        sum += 1;
                    }
                }
            }
            VectorOp::Vid => {
                let mut i = vt.vstart;
                while i < vt.vl {
                    if vm || mask_get(&self.state, 0, i) {
                        elem_write(&mut self.state, vd, i, sew_log2, i & mask);
                    }
                    i += 1;
                }
            }
            _ => return Err(xc.illegal()),
        }
        self.state.vstart = 0;
        Ok(())
    }

    fn exec_compress(
        &mut self,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        xc: Xc,
    ) -> Result<(), Exec> {
        let VecSrc::Vs(mask_reg) = src else {
            return Err(xc.illegal());
        };
        let ok = align_ok(vd, vt.lmul)
            && align_ok(vs2, vt.lmul)
            && vd != vs2
            && !overlapped(i32::from(vd), group_regs(vt.lmul), i32::from(mask_reg), 1)
            && vt.vstart == 0;
        if !ok {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        let sew_log2 = u32::from(vt.sew_log2);
        let mut num = 0u64;
        for i in 0..vt.vl {
            if !mask_get(&self.state, mask_reg, i) {
                continue;
            }
            let v = elem_read(&self.state, vs2, i, sew_log2);
            elem_write(&mut self.state, vd, num, sew_log2, v);
            num += 1;
        }
        self.state.vstart = 0;
        Ok(())
    }

    fn exec_mask_logic(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        xc: Xc,
    ) -> Result<(), Exec> {
        let VecSrc::Vs(mask_reg) = src else {
            return Err(xc.illegal());
        };
        self.state.mark_vs_dirty();
        if vt.vstart >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        let mut i = vt.vstart;
        while i < vt.vl {
            let a = mask_get(&self.state, mask_reg, i);
            let b = mask_get(&self.state, vs2, i);
            let out = match op {
                VectorOp::Vmand => b & a,
                VectorOp::Vmnand => !(b & a),
                VectorOp::Vmandn => b & !a,
                VectorOp::Vmor => b | a,
                VectorOp::Vmxor => b ^ a,
                VectorOp::Vmorn => b | !a,
                VectorOp::Vmnor => !(b | a),
                VectorOp::Vmxnor => !(b ^ a),
                _ => return Err(xc.illegal()),
            };
            mask_set(&mut self.state, vd, i, out);
            i += 1;
        }
        self.state.vstart = 0;
        Ok(())
    }

    fn exec_int_ext(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        let (div, signed) = match op {
            VectorOp::VzextVf2 => (1u8, false),
            VectorOp::VzextVf4 => (2, false),
            VectorOp::VzextVf8 => (3, false),
            VectorOp::VsextVf2 => (1, true),
            VectorOp::VsextVf4 => (2, true),
            VectorOp::VsextVf8 => (3, true),
            _ => return Err(xc.illegal()),
        };
        if !check_int_ext(&vt, vd, vs2, div, vm) {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        if vt.vstart >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        let src_log2 = u32::from(vt.sew_log2 - div);
        let src_bits = 8u32 << src_log2;
        let mask = vt.mask();
        let mut i = vt.vstart;
        while i < vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                i += 1;
                continue;
            }
            let raw = elem_read(&self.state, vs2, i, src_log2);
            let out = if signed {
                (sext_bits(raw, src_bits) as u64) & mask
            } else {
                raw & mask_for_bits(src_bits)
            };
            elem_write(&mut self.state, vd, i, u32::from(vt.sew_log2), out & mask);
            i += 1;
        }
        self.state.vstart = 0;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_carry_move(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        let mask = vt.mask();
        let src_reg = match src {
            VecSrc::Vs(r) => Some(r),
            _ => None,
        };
        let ok = match op {
            VectorOp::Vmv => match src_reg {
                Some(r) => check_sss(&vt, vd, r, 0, true),
                None => check_ss(&vt, vd, 0, true),
            },
            VectorOp::Vmerge | VectorOp::Vadc | VectorOp::Vsbc => {
                vd != 0
                    && match src_reg {
                        Some(r) => check_sss(&vt, vd, r, vs2, false),
                        None => check_ss(&vt, vd, vs2, false),
                    }
            }
            VectorOp::Vmadc | VectorOp::Vmsbc => match src_reg {
                Some(r) => check_mss(&vt, vd, r, vs2),
                None => check_ms(&vt, vd, vs2),
            },
            _ => return Err(xc.illegal()),
        };
        if !ok {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        if vt.vstart >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        let scalar = match src {
            VecSrc::Vs(_) | VecSrc::F(_) => 0,
            VecSrc::X(r) => self.state.read_x(Reg::X(r)) & mask,
            VecSrc::Imm(v) => {
                let raw = u64::from(v) & 0x1f;
                (sext_bits(raw, 5) as u64) & mask
            }
        };
        let sew_log2 = u32::from(vt.sew_log2);
        let mut i = vt.vstart;
        while i < vt.vl {
            let b = match src_reg {
                Some(r) => elem_read(&self.state, r, i, sew_log2),
                None => scalar,
            };
            match op {
                VectorOp::Vmv => {
                    elem_write(&mut self.state, vd, i, sew_log2, b & mask);
                }
                VectorOp::Vmerge => {
                    let v = if mask_get(&self.state, 0, i) {
                        b
                    } else {
                        elem_read(&self.state, vs2, i, sew_log2)
                    };
                    elem_write(&mut self.state, vd, i, sew_log2, v & mask);
                }
                VectorOp::Vadc => {
                    let carry = u64::from(mask_get(&self.state, 0, i));
                    let a = elem_read(&self.state, vs2, i, sew_log2);
                    let out = a.wrapping_add(b).wrapping_add(carry) & mask;
                    elem_write(&mut self.state, vd, i, sew_log2, out);
                }
                VectorOp::Vsbc => {
                    let carry = u64::from(mask_get(&self.state, 0, i));
                    let a = elem_read(&self.state, vs2, i, sew_log2);
                    let out = a.wrapping_sub(b).wrapping_sub(carry) & mask;
                    elem_write(&mut self.state, vd, i, sew_log2, out);
                }
                VectorOp::Vmadc | VectorOp::Vmsbc => {
                    let a = elem_read(&self.state, vs2, i, sew_log2);
                    let carry = !vm && mask_get(&self.state, 0, i);
                    let bit = if op == VectorOp::Vmadc {
                        let sum = a.wrapping_add(b).wrapping_add(u64::from(carry)) & mask;
                        if carry { sum <= a } else { sum < a }
                    } else if carry {
                        a <= b
                    } else {
                        a < b
                    };
                    mask_set(&mut self.state, vd, i, bit);
                }
                _ => return Err(xc.illegal()),
            }
            i += 1;
        }
        self.state.vstart = 0;
        Ok(())
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn exec_single(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        let is_cmp = matches!(
            op,
            VectorOp::Vmseq
                | VectorOp::Vmsne
                | VectorOp::Vmsltu
                | VectorOp::Vmslt
                | VectorOp::Vmsleu
                | VectorOp::Vmsle
                | VectorOp::Vmsgtu
                | VectorOp::Vmsgt
        );
        let src_reg = match src {
            VecSrc::Vs(r) => Some(r),
            _ => None,
        };
        let ok = if is_cmp {
            match src_reg {
                Some(r) => check_mss(&vt, vd, r, vs2),
                None => check_ms(&vt, vd, vs2),
            }
        } else {
            let base = match src_reg {
                Some(r) => check_sss(&vt, vd, r, vs2, vm),
                None => check_ss(&vt, vd, vs2, vm),
            };
            let zve_ok = match op {
                VectorOp::Vmulh | VectorOp::Vmulhu | VectorOp::Vmulhsu | VectorOp::Vsmul => {
                    vt.sew_log2 < 3
                }
                _ => true,
            };
            base && zve_ok
        };
        if !ok {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        if vt.vstart >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        let mask = vt.mask();
        let sew_bits = vt.sew_bits();
        let sew_log2 = u32::from(vt.sew_log2);
        let vxrm = vt.vxrm;
        let imm_sx = matches!(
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
        );
        let scalar = match src {
            VecSrc::Vs(_) | VecSrc::F(_) => 0,
            VecSrc::X(r) => self.state.read_x(Reg::X(r)) & mask,
            VecSrc::Imm(v) => {
                let raw = u64::from(v) & 0x1f;
                if imm_sx {
                    (sext_bits(raw, 5) as u64) & mask
                } else {
                    raw & mask
                }
            }
        };
        // Bounded host-SIMD fast path (ACC-03): full unmasked SEW=32 LMUL=1 register groups
        // for vadd.vv, vmul.vv and vmacc.vv. Every other shape/mask keeps the scalar loop.
        if !self.simd.is_scalar()
            && vm
            && vt.vstart == 0
            && vt.vl == 4
            && vt.sew_log2 == 2
            && vt.lmul == 1
            && let Some(r) = src_reg
        {
            let simd_op = match op {
                VectorOp::Vadd => Some(hostsimd::VecOp::Add),
                VectorOp::Vmul => Some(hostsimd::VecOp::Mul),
                VectorOp::Vmacc => Some(hostsimd::VecOp::Madd),
                _ => None,
            };
            if let Some(simd_op) = simd_op {
                let mut out = [0u8; 16];
                let d: &[u8] = if simd_op == hostsimd::VecOp::Madd {
                    &self.state.v[usize::from(vd)]
                } else {
                    &self.state.v[usize::from(vs2)]
                };
                if hostsimd::vec_u32(
                    simd_op,
                    &self.state.v[usize::from(vs2)],
                    &self.state.v[usize::from(r)],
                    d,
                    &mut out,
                    self.simd,
                ) {
                    self.state.v[usize::from(vd)] = out;
                    self.state.vstart = 0;
                    return Ok(());
                }
            }
        }
        let mut i = vt.vstart;
        while i < vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                i += 1;
                continue;
            }
            let a = elem_read(&self.state, vs2, i, sew_log2);
            let b = match src_reg {
                Some(r) => elem_read(&self.state, r, i, sew_log2),
                None => scalar,
            };
            if is_cmp {
                let bit = match op {
                    VectorOp::Vmseq => a == b,
                    VectorOp::Vmsne => a != b,
                    VectorOp::Vmsltu => a < b,
                    VectorOp::Vmslt => sext_bits(a, sew_bits) < sext_bits(b, sew_bits),
                    VectorOp::Vmsleu => a <= b,
                    VectorOp::Vmsle => sext_bits(a, sew_bits) <= sext_bits(b, sew_bits),
                    VectorOp::Vmsgtu => a > b,
                    VectorOp::Vmsgt => sext_bits(a, sew_bits) > sext_bits(b, sew_bits),
                    _ => return Err(xc.illegal()),
                };
                mask_set(&mut self.state, vd, i, bit);
                i += 1;
                continue;
            }
            let out: u64 = match op {
                VectorOp::Vadd => a.wrapping_add(b),
                VectorOp::Vsub => a.wrapping_sub(b),
                VectorOp::Vrsub => b.wrapping_sub(a),
                VectorOp::Vminu => a.min(b),
                VectorOp::Vmin => {
                    (sext_bits(a, sew_bits).min(sext_bits(b, sew_bits)) as u64) & mask
                }
                VectorOp::Vmaxu => a.max(b),
                VectorOp::Vmax => {
                    (sext_bits(a, sew_bits).max(sext_bits(b, sew_bits)) as u64) & mask
                }
                VectorOp::Vand => a & b,
                VectorOp::Vor => a | b,
                VectorOp::Vxor => a ^ b,
                VectorOp::Vsll => a.wrapping_shl((b & u64::from(sew_bits - 1)) as u32),
                VectorOp::Vsrl => a >> ((b & u64::from(sew_bits - 1)) as u32),
                VectorOp::Vsra => {
                    (sext_bits(a, sew_bits) >> ((b & u64::from(sew_bits - 1)) as u32)) as u64
                }
                VectorOp::Vsaddu => {
                    let sum = u128::from(a) + u128::from(b);
                    if sum > u128::from(mask) {
                        self.state.vxsat = true;
                        mask
                    } else {
                        sum as u64
                    }
                }
                VectorOp::Vsadd => {
                    let sum =
                        i128::from(sext_bits(a, sew_bits)) + i128::from(sext_bits(b, sew_bits));
                    let (min, max) = signed_range(sew_bits);
                    if sum > max {
                        self.state.vxsat = true;
                        max as u64 & mask
                    } else if sum < min {
                        self.state.vxsat = true;
                        (min as u64) & mask
                    } else {
                        sum as u64 & mask
                    }
                }
                VectorOp::Vssubu => {
                    if a < b {
                        self.state.vxsat = true;
                        0
                    } else {
                        a - b
                    }
                }
                VectorOp::Vssub => {
                    let diff =
                        i128::from(sext_bits(a, sew_bits)) - i128::from(sext_bits(b, sew_bits));
                    let (min, max) = signed_range(sew_bits);
                    if diff > max {
                        self.state.vxsat = true;
                        max as u64 & mask
                    } else if diff < min {
                        self.state.vxsat = true;
                        (min as u64) & mask
                    } else {
                        diff as u64 & mask
                    }
                }
                VectorOp::Vaadd => avg_signed(vxrm, a, b, sew_bits, true),
                VectorOp::Vaaddu => avg_unsigned(vxrm, a, b, sew_bits, true),
                VectorOp::Vasub => avg_signed(vxrm, a, b, sew_bits, false),
                VectorOp::Vasubu => avg_unsigned(vxrm, a, b, sew_bits, false),
                VectorOp::Vsmul => {
                    let shift = sew_bits - 1;
                    let p = sext_bits(a, sew_bits).wrapping_mul(sext_bits(b, sew_bits));
                    let round = get_round(vxrm, p as u64, shift) as i64;
                    let res = (p >> shift).wrapping_add(round);
                    let (min, max) = signed_range(sew_bits);
                    if i128::from(res) > max {
                        self.state.vxsat = true;
                        max as u64 & mask
                    } else if i128::from(res) < min {
                        self.state.vxsat = true;
                        (min as u64) & mask
                    } else {
                        res as u64 & mask
                    }
                }
                VectorOp::Vssrl => {
                    let shift = (b & u64::from(sew_bits - 1)) as u32;
                    let round = get_round(vxrm, a, shift);
                    (a >> shift).wrapping_add(round) & mask
                }
                VectorOp::Vssra => {
                    let shift = (b & u64::from(sew_bits - 1)) as u32;
                    let round = get_round(vxrm, a, shift);
                    let sa = sext_bits(a, sew_bits);
                    ((sa >> shift).wrapping_add(round as i64) as u64) & mask
                }
                VectorOp::Vdivu => {
                    let r = a.checked_div(b).unwrap_or(mask);
                    r & mask
                }
                VectorOp::Vremu => {
                    if b == 0 {
                        a
                    } else {
                        a % b
                    }
                }
                VectorOp::Vdiv => {
                    let sa = sext_bits(a, sew_bits);
                    let sb = sext_bits(b, sew_bits);
                    let r = if sb == 0 {
                        -1i64
                    } else if sa == signed_min(sew_bits) && sb == -1 {
                        sa
                    } else {
                        sa / sb
                    };
                    (r as u64) & mask
                }
                VectorOp::Vrem => {
                    let sa = sext_bits(a, sew_bits);
                    let sb = sext_bits(b, sew_bits);
                    if sb == 0 {
                        a
                    } else if sa == signed_min(sew_bits) && sb == -1 {
                        0
                    } else {
                        ((sa % sb) as u64) & mask
                    }
                }
                VectorOp::Vmul => a.wrapping_mul(b) & mask,
                VectorOp::Vmulhu => (a.wrapping_mul(b) >> sew_bits) & mask,
                VectorOp::Vmulh => {
                    ((sext_bits(a, sew_bits).wrapping_mul(sext_bits(b, sew_bits)) >> sew_bits)
                        as u64)
                        & mask
                }
                VectorOp::Vmulhsu => {
                    ((sext_bits(a, sew_bits).wrapping_mul((b & mask) as i64) >> sew_bits) as u64)
                        & mask
                }
                VectorOp::Vmacc => {
                    let d = elem_read(&self.state, vd, i, sew_log2);
                    b.wrapping_mul(a).wrapping_add(d) & mask
                }
                VectorOp::Vnmsac => {
                    let d = elem_read(&self.state, vd, i, sew_log2);
                    0u64.wrapping_sub(b.wrapping_mul(a)).wrapping_add(d) & mask
                }
                VectorOp::Vmadd => {
                    let d = elem_read(&self.state, vd, i, sew_log2);
                    b.wrapping_mul(d).wrapping_add(a) & mask
                }
                VectorOp::Vnmsub => {
                    let d = elem_read(&self.state, vd, i, sew_log2);
                    0u64.wrapping_sub(b.wrapping_mul(d)).wrapping_add(a) & mask
                }
                _ => return Err(xc.illegal()),
            };
            elem_write(&mut self.state, vd, i, sew_log2, out & mask);
            i += 1;
        }
        self.state.vstart = 0;
        Ok(())
    }
}

fn signed_min(bits: u32) -> i64 {
    if bits >= 64 {
        i64::MIN
    } else {
        -(1i64 << (bits - 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StepOutcome;
    use crate::bus::BusError;
    use crate::csr::MSTATUS_VS;
    use ir::event::{AccessKind, Event, EventTrace, MemoryAttrs};
    use isa::{Profile, VectorInsn};

    const BASE: u64 = 0x8000_0000;
    const MEM_LEN: usize = 0x4000;
    const DATA: u64 = BASE + 0x1000;

    fn vec_profile() -> Profile {
        Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x()
    }

    struct TBus {
        mem: Vec<u8>,
    }

    impl TBus {
        fn new() -> Self {
            Self {
                mem: vec![0; MEM_LEN],
            }
        }

        fn load_bytes(&mut self, addr: u64, bytes: &[u8]) {
            let off = (addr - BASE) as usize;
            self.mem[off..off + bytes.len()].copy_from_slice(bytes);
        }

        fn bytes_at(&self, addr: u64, len: usize) -> Vec<u8> {
            let off = (addr - BASE) as usize;
            self.mem[off..off + len].to_vec()
        }
    }

    impl Bus for TBus {
        fn fetch_half(&mut self, pc: u64) -> Result<u16, BusError> {
            let off = pc.checked_sub(BASE).ok_or(BusError::Unmapped(pc))? as usize;
            let pair = self.mem.get(off..off + 2).ok_or(BusError::Unmapped(pc))?;
            Ok(u16::from_le_bytes([pair[0], pair[1]]))
        }

        fn read(&mut self, addr: u64, width: u32) -> Result<u64, BusError> {
            let off = addr.checked_sub(BASE).ok_or(BusError::Unmapped(addr))? as usize;
            let width = width as usize;
            if width > 8 {
                return Err(BusError::Unmapped(addr));
            }
            let bytes = self
                .mem
                .get(off..off + width)
                .ok_or(BusError::Unmapped(addr))?;
            let mut value = 0u64;
            for (k, b) in bytes.iter().enumerate() {
                value |= u64::from(*b) << (8 * k);
            }
            Ok(value)
        }

        fn write(&mut self, addr: u64, width: u32, value: u64) -> Result<(), BusError> {
            let off = addr.checked_sub(BASE).ok_or(BusError::Unmapped(addr))? as usize;
            let width = width as usize;
            let end = off.checked_add(width).ok_or(BusError::Unmapped(addr))?;
            let dst = self.mem.get_mut(off..end).ok_or(BusError::Unmapped(addr))?;
            for (k, b) in dst.iter_mut().enumerate() {
                *b = ((value >> (8 * k)) & 0xff) as u8;
            }
            Ok(())
        }

        fn memory_attrs(&self, _addr: u64) -> MemoryAttrs {
            MemoryAttrs::ram()
        }
    }

    fn new_hart() -> Hart {
        let mut h = Hart::new(BASE, vec_profile());
        // mstatus.VS = Initial so vector instructions are enabled.
        h.state.mstatus |= 0x200;
        h
    }

    fn enc(insn: &VectorInsn) -> u32 {
        isa::vector::encode_insn(insn).expect("encode vector insn")
    }

    fn vv(op: VectorOp, vd: u8, vs2: u8, vs1: u8) -> VectorInsn {
        VectorInsn::Arith {
            op,
            vd,
            vs2,
            src: VecSrc::Vs(vs1),
            vm: true,
        }
    }

    fn vx(op: VectorOp, vd: u8, vs2: u8, rs1: u8) -> VectorInsn {
        VectorInsn::Arith {
            op,
            vd,
            vs2,
            src: VecSrc::X(rs1),
            vm: true,
        }
    }

    fn vi(op: VectorOp, vd: u8, vs2: u8, imm: u8) -> VectorInsn {
        VectorInsn::Arith {
            op,
            vd,
            vs2,
            src: VecSrc::Imm(imm),
            vm: true,
        }
    }

    fn masked_vv(op: VectorOp, vd: u8, vs2: u8, vs1: u8) -> VectorInsn {
        VectorInsn::Arith {
            op,
            vd,
            vs2,
            src: VecSrc::Vs(vs1),
            vm: false,
        }
    }

    fn masked_vx(op: VectorOp, vd: u8, vs2: u8, rs1: u8) -> VectorInsn {
        VectorInsn::Arith {
            op,
            vd,
            vs2,
            src: VecSrc::X(rs1),
            vm: false,
        }
    }

    fn put_insn(bus: &mut TBus, pc: u64, insn: &VectorInsn) -> u32 {
        let word = enc(insn);
        bus.write(pc, 4, u64::from(word)).expect("map insn");
        word
    }

    fn step_vec(h: &mut Hart, bus: &mut TBus, insn: &VectorInsn) -> StepOutcome {
        let pc = h.state.pc;
        let _ = put_insn(bus, pc, insn);
        h.step(bus)
    }

    fn retire_vec(h: &mut Hart, bus: &mut TBus, insn: &VectorInsn) {
        assert_eq!(step_vec(h, bus, insn), StepOutcome::Retired);
    }

    fn trap_vec(h: &mut Hart, bus: &mut TBus, insn: &VectorInsn) {
        let pc = h.state.pc;
        let word = put_insn(bus, pc, insn);
        assert_eq!(h.step(bus), StepOutcome::Trapped);
        assert_eq!(h.state.mcause, 2, "illegal instruction");
        assert_eq!(h.state.mtval, u64::from(word));
        assert_eq!(h.state.mepc, pc);
    }

    fn vtype_bits(sew_log2: u8, lmul: i8) -> u64 {
        (u64::from(sew_log2) << 3) | u64::from((lmul as u8) & 7)
    }

    fn set_vtype(h: &mut Hart, sew_log2: u8, lmul: i8, vl: u64) {
        h.state.vtype = vtype_bits(sew_log2, lmul);
        h.state.vl = vl;
        h.state.vstart = 0;
    }

    fn elem(h: &Hart, reg: u8, idx: u64, sew_log2: u32) -> u64 {
        elem_read(&h.state, reg, idx, sew_log2)
    }

    fn put_elem(h: &mut Hart, reg: u8, idx: u64, sew_log2: u32, value: u64) {
        elem_write(&mut h.state, reg, idx, sew_log2, value);
    }

    fn put_mask(h: &mut Hart, reg: u8, bits: u32) {
        for i in 0..32 {
            mask_set(&mut h.state, reg, i, (bits >> i) & 1 != 0);
        }
    }

    fn mask_bits(h: &Hart, reg: u8, n: u32) -> u32 {
        let mut bits = 0u32;
        for i in 0..n {
            if mask_get(&h.state, reg, u64::from(i)) {
                bits |= 1 << i;
            }
        }
        bits
    }

    fn vs_dirty(h: &Hart) -> bool {
        h.state.mstatus & MSTATUS_VS == MSTATUS_VS
    }

    #[test]
    fn vsetvli_computes_vl_vlmax_and_dirty() {
        let mut bus = TBus::new();
        let mut h = new_hart();
        h.state.mstatus = (h.state.mstatus & !MSTATUS_VS) | 0x200; // Initial
        h.state.write_x(Reg::X(2), 3);
        let insn = VectorInsn::Vsetvli {
            rd: 1,
            rs1: 2,
            vtypei: vtype_bits(2, 0) as u16, // e32, m1 -> vlmax 4
        };
        retire_vec(&mut h, &mut bus, &insn);
        assert_eq!(h.state.vtype, vtype_bits(2, 0));
        assert_eq!(h.state.vl, 3);
        assert_eq!(h.state.read_x(Reg::X(1)), 3);
        assert_eq!(h.state.vstart, 0);
        assert!(vs_dirty(&h));

        // AVL larger than VLMAX clamps to VLMAX.
        h.state.write_x(Reg::X(2), 100);
        retire_vec(&mut h, &mut bus, &insn);
        assert_eq!(h.state.vl, 4);
        assert_eq!(h.state.read_x(Reg::X(1)), 4);
    }

    #[test]
    fn vset_avl_x0_rules_and_variants() {
        let mut bus = TBus::new();
        let mut h = new_hart();
        // Set vl=5 under e8/m1 (vlmax 16).
        h.state.write_x(Reg::X(2), 5);
        retire_vec(
            &mut h,
            &mut bus,
            &VectorInsn::Vsetvli {
                rd: 1,
                rs1: 2,
                vtypei: vtype_bits(0, 0) as u16,
            },
        );
        assert_eq!(h.state.vl, 5);

        // vsetvli x0, x0 keeps the previous vl (min with new vlmax).
        h.state.vl = 7;
        retire_vec(
            &mut h,
            &mut bus,
            &VectorInsn::Vsetvli {
                rd: 0,
                rs1: 0,
                vtypei: vtype_bits(0, 0) as u16,
            },
        );
        assert_eq!(h.state.vl, 7);

        // rd != x0, rs1 = x0 requests RV_VLEN_MAX (1024), clamped to vlmax.
        retire_vec(
            &mut h,
            &mut bus,
            &VectorInsn::Vsetvli {
                rd: 3,
                rs1: 0,
                vtypei: vtype_bits(0, 0) as u16,
            },
        );
        assert_eq!(h.state.vl, 16);
        assert_eq!(h.state.read_x(Reg::X(3)), 16);

        // vsetivli avl is uimm5; e16/m2 has vlmax 16.
        retire_vec(
            &mut h,
            &mut bus,
            &VectorInsn::Vsetivli {
                rd: 4,
                avl: 7,
                vtypei: vtype_bits(1, 1) as u16,
            },
        );
        assert_eq!(h.state.vtype, vtype_bits(1, 1));
        assert_eq!(h.state.vl, 7);
        assert_eq!(h.state.read_x(Reg::X(4)), 7);

        // vsetvl takes the raw vtype from x[rs2] and AVL from x[rs1].
        h.state.write_x(Reg::X(5), 9);
        h.state.write_x(Reg::X(6), vtype_bits(0, 0));
        retire_vec(
            &mut h,
            &mut bus,
            &VectorInsn::Vsetvl {
                rd: 7,
                rs1: 5,
                rs2: 6,
            },
        );
        assert_eq!(h.state.vtype, vtype_bits(0, 0));
        assert_eq!(h.state.vl, 9);
        assert_eq!(h.state.read_x(Reg::X(7)), 9);
        // Illegal vsetvl sets vill and returns 0.
        h.state.write_x(Reg::X(6), 0x20); // vsew=4 illegal
        retire_vec(
            &mut h,
            &mut bus,
            &VectorInsn::Vsetvl {
                rd: 7,
                rs1: 5,
                rs2: 6,
            },
        );
        assert_eq!(h.state.vtype, 1u64 << 63);
        assert_eq!(h.state.vl, 0);
        assert_eq!(h.state.read_x(Reg::X(7)), 0);
        assert!(vs_dirty(&h));
    }

    #[test]
    fn illegal_vset_resets_vill_vl_vstart_and_rd() {
        let mut bus = TBus::new();
        let mut h = new_hart();
        h.state.vstart = 5;
        h.state.write_x(Reg::X(1), 0xdead);
        let bad = [
            0x20u64,          // vsew=4
            0x04u64,          // vlmul=4 reserved
            0x100u64,         // bit 8 reserved (altfmt)
            1u64 << 63,       // vill bit set in vtype input
            vtype_bits(3, 5), // e64 with LMUL=1/8: ELEN>>3=8 < 64
        ];
        for raw in bad {
            h.state.write_x(Reg::X(2), raw);
            h.state.vl = 9;
            h.state.vstart = 5;
            h.state.write_x(Reg::X(1), 77);
            let insn = if raw <= 0x7ff {
                VectorInsn::Vsetvli {
                    rd: 1,
                    rs1: 2,
                    vtypei: raw as u16,
                }
            } else {
                h.state.write_x(Reg::X(6), raw);
                VectorInsn::Vsetvl {
                    rd: 1,
                    rs1: 2,
                    rs2: 6,
                }
            };
            retire_vec(&mut h, &mut bus, &insn);
            assert_eq!(h.state.vtype, 1u64 << 63, "raw={raw:#x}");
            assert_eq!(h.state.vl, 0);
            assert_eq!(h.state.vstart, 0);
            assert_eq!(h.state.read_x(Reg::X(1)), 0);
            assert_eq!(h.state.csr_read(isa::csr::VTYPE).unwrap(), 1u64 << 63);
            assert!(vs_dirty(&h));
        }
    }

    #[test]
    fn vector_requires_vs_enabled_and_profile() {
        let vset = VectorInsn::Vsetvli {
            rd: 1,
            rs1: 0,
            vtypei: vtype_bits(0, 0) as u16,
        };
        let word = enc(&vset);

        // VS is Off at reset: vsetvli and arithmetic both trap as illegal.
        let mut bus = TBus::new();
        let mut h = Hart::new(BASE, vec_profile());
        bus.write(BASE, 4, u64::from(word)).unwrap();
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.mcause, 2);
        assert_eq!(h.state.mtval, u64::from(word));
        assert!(h.state.csr_read(isa::csr::VLENB).is_err());

        let add = vv(VectorOp::Vadd, 1, 2, 3);
        let mut bus = TBus::new();
        let mut h = Hart::new(BASE, vec_profile());
        let w = put_insn(&mut bus, BASE, &add);
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.mcause, 2);
        assert_eq!(h.state.mtval, u64::from(w));

        // Profile without Zve64x rejects vector instructions even with VS enabled.
        let mut bus = TBus::new();
        let mut h = Hart::new(
            BASE,
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu(),
        );
        h.state.mstatus |= 0x200;
        let w = put_insn(&mut bus, BASE, &add);
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.mcause, 2);
        assert_eq!(h.state.mtval, u64::from(w));
    }

    #[test]
    fn host_simd_vector_ops_match_scalar_reference() {
        let mut state = 0x2468_ace0_1357_9bdfu64;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            state as u32
        };
        for op in [VectorOp::Vadd, VectorOp::Vmul, VectorOp::Vmacc] {
            for _ in 0..32 {
                let mut bus = TBus::new();
                let mut scalar = new_hart();
                let mut simd = new_hart();
                scalar.set_simd_kernels(false);
                simd.set_simd_kernels(true);
                set_vtype(&mut scalar, 2, 0, 4);
                set_vtype(&mut simd, 2, 0, 4);
                for i in 0..4u64 {
                    let a = u64::from(next());
                    let b = u64::from(next());
                    let d = u64::from(next());
                    for hart in [&mut scalar, &mut simd] {
                        put_elem(hart, 2, i, 2, a);
                        put_elem(hart, 3, i, 2, b);
                        put_elem(hart, 1, i, 2, d);
                    }
                }
                retire_vec(&mut scalar, &mut bus, &vv(op, 1, 2, 3));
                retire_vec(&mut simd, &mut bus, &vv(op, 1, 2, 3));
                assert_eq!(simd.state.v, scalar.state.v, "op {op:?}");
                assert_eq!(simd.state.vstart, scalar.state.vstart);
                assert_eq!(simd.state.vxsat, scalar.state.vxsat);
            }
        }
        // Masked and partial-vl shapes keep the scalar path and stay bit-identical too.
        for op in [VectorOp::Vadd, VectorOp::Vmul, VectorOp::Vmacc] {
            let mut bus = TBus::new();
            let mut scalar = new_hart();
            let mut simd = new_hart();
            scalar.set_simd_kernels(false);
            simd.set_simd_kernels(true);
            set_vtype(&mut scalar, 2, 0, 3);
            set_vtype(&mut simd, 2, 0, 3);
            for hart in [&mut scalar, &mut simd] {
                for i in 0..4u64 {
                    put_elem(hart, 2, i, 2, 0x1000_0000 + i);
                    put_elem(hart, 3, i, 2, 0x2000_0000 + i);
                    put_elem(hart, 1, i, 2, 0x3000_0000 + i);
                }
                put_mask(hart, 0, 0b1010);
            }
            retire_vec(&mut scalar, &mut bus, &masked_vv(op, 1, 2, 3));
            retire_vec(&mut simd, &mut bus, &masked_vv(op, 1, 2, 3));
            assert_eq!(simd.state.v, scalar.state.v, "masked op {op:?}");
        }
    }

    #[test]
    fn single_width_arithmetic_compare_and_masking() {
        let mut bus = TBus::new();
        let mut h = new_hart();
        set_vtype(&mut h, 2, 0, 4); // e32, m1, vlmax 4
        for i in 0..4u64 {
            put_elem(
                &mut h,
                2,
                i,
                2,
                [0xffff_fffe, 5, 0x8000_0000, 9][i as usize],
            );
            put_elem(&mut h, 3, i, 2, [1, 2, 3, 4][i as usize]);
            put_elem(&mut h, 1, i, 2, 0xdead_beef);
        }
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vadd, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 0xffff_ffff);
        assert_eq!(elem(&h, 1, 1, 2), 7);
        assert_eq!(elem(&h, 1, 2, 2), 0x8000_0003);
        assert_eq!(elem(&h, 1, 3, 2), 13);

        // Masked vadd leaves masked-off lanes undisturbed.
        put_mask(&mut h, 0, 0b1010);
        for i in 0..4u64 {
            put_elem(&mut h, 1, i, 2, 0x1111_1111);
        }
        retire_vec(&mut h, &mut bus, &masked_vv(VectorOp::Vadd, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 0x1111_1111);
        assert_eq!(elem(&h, 1, 1, 2), 7);
        assert_eq!(elem(&h, 1, 2, 2), 0x1111_1111);
        assert_eq!(elem(&h, 1, 3, 2), 13);

        // .vi immediates are sign-extended (IMM_SX) for vand/vor/vxor/vadd/vrsub.
        for i in 0..4u64 {
            put_elem(&mut h, 2, i, 2, 0x0000_00ff);
        }
        retire_vec(&mut h, &mut bus, &vi(VectorOp::Vand, 1, 2, 0x1f));
        assert_eq!(elem(&h, 1, 0, 2), 0xff);
        retire_vec(&mut h, &mut bus, &vi(VectorOp::Vadd, 1, 2, 0x1f));
        assert_eq!(elem(&h, 1, 0, 2), 0x0000_00fe); // 0xff + (-1)
        h.state.write_x(Reg::X(5), 10);
        retire_vec(&mut h, &mut bus, &vx(VectorOp::Vrsub, 1, 2, 5));
        assert_eq!(elem(&h, 1, 0, 2), u64::from(10u32.wrapping_sub(0xff)));

        // Restore original operand lanes for compares.
        for i in 0..4u64 {
            put_elem(
                &mut h,
                2,
                i,
                2,
                [0xffff_fffe, 5, 0x8000_0000, 9][i as usize],
            );
            put_elem(&mut h, 3, i, 2, [1, 2, 3, 4][i as usize]);
        }
        // Unsigned/signed compare results go to a mask register.
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vmslt, 7, 2, 3));
        // vs2 = -2,5,INT_MIN,9; vs1 = 1,2,3,4 (signed compare)
        assert_eq!(mask_bits(&h, 7, 4), 0b0101);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vmsltu, 7, 2, 3));
        assert_eq!(mask_bits(&h, 7, 4), 0b0000);
        retire_vec(&mut h, &mut bus, &vi(VectorOp::Vmsle, 7, 2, 0x05));
        // -2, 5, INT_MIN, 9 <= 5 signed -> lanes 0,1,2
        assert_eq!(mask_bits(&h, 7, 4), 0b0111);
        h.state.write_x(Reg::X(5), 5);
        retire_vec(&mut h, &mut bus, &vx(VectorOp::Vmsgt, 7, 2, 5));
        assert_eq!(mask_bits(&h, 7, 4), 0b1000);
    }

    #[test]
    fn saturating_and_fixed_point_semantics() {
        let mut bus = TBus::new();
        let mut h = new_hart();
        set_vtype(&mut h, 0, 0, 4); // e8, m1
        put_elem(&mut h, 2, 0, 0, 200);
        put_elem(&mut h, 2, 1, 0, 10);
        put_elem(&mut h, 3, 0, 0, 100);
        put_elem(&mut h, 3, 1, 0, 20);

        // Unsigned saturating add/sub set vxsat on overflow.
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vsaddu, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 0), 255);
        assert_eq!(elem(&h, 1, 1, 0), 30);
        assert!(h.state.vxsat);
        h.state.vxsat = false;
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vssubu, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 0), 100);
        assert_eq!(elem(&h, 1, 1, 0), 0);
        assert!(h.state.vxsat);

        // Signed saturating add at 8-bit boundaries.
        put_elem(&mut h, 2, 0, 0, 0x7f);
        put_elem(&mut h, 3, 0, 0, 1);
        h.state.vxsat = false;
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vsadd, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 0), 0x7f);
        assert!(h.state.vxsat);
        put_elem(&mut h, 2, 0, 0, 0x80); // -128
        put_elem(&mut h, 3, 0, 0, 0xff); // -1
        h.state.vxsat = false;
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vsadd, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 0), 0x80);
        assert!(h.state.vxsat);

        // Fixed-point rounding modes on vssrl/vssra.
        set_vtype(&mut h, 0, 0, 1); // e8, vl=1
        put_elem(&mut h, 2, 0, 0, 3);
        put_elem(&mut h, 3, 0, 0, 1);
        h.state.vxrm = 0; // RNU
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vssrl, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 0), 2);
        h.state.vxrm = 2; // RDN
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vssrl, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 0), 1);
        put_elem(&mut h, 2, 0, 0, 0xfe); // -2
        h.state.vxrm = 0; // RNU: (-2>>1) + 0 = -1
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vssra, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 0), 0xff);

        // Vsmul: (127*127)>>7 rounds to 126 (RDN/RNU) or 127 (ROD).
        put_elem(&mut h, 2, 0, 0, 127);
        put_elem(&mut h, 3, 0, 0, 127);
        h.state.vxrm = 2;
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vsmul, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 0), 126);
        h.state.vxrm = 3;
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vsmul, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 0), 127);
        // Saturation for -128 * -128 >> 7 = 128 -> 127.
        put_elem(&mut h, 2, 0, 0, 0x80);
        put_elem(&mut h, 3, 0, 0, 0x80);
        h.state.vxrm = 0;
        h.state.vxsat = false;
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vsmul, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 0), 127);
        assert!(h.state.vxsat);

        // vaadd/vaaddu/vasub/vasubu with RNU (default).
        set_vtype(&mut h, 2, 0, 1); // e32
        put_elem(&mut h, 2, 0, 2, 3);
        put_elem(&mut h, 3, 0, 2, 2);
        h.state.vxrm = 0;
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vaaddu, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 3);
        h.state.vxrm = 2;
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vaaddu, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 2);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vasubu, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 0);
        put_elem(&mut h, 2, 0, 2, 3);
        put_elem(&mut h, 3, 0, 2, 4);
        h.state.vxrm = 2; // (3-4)>>1 = -1
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vasub, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 0xffff_ffff);
    }

    #[test]
    fn div_rem_mul_high_and_multiply_accumulate() {
        let mut bus = TBus::new();
        let mut h = new_hart();
        set_vtype(&mut h, 2, 0, 4); // e32
        let a = [7u32, 7, 0x8000_0000, 9];
        let b = [0u32, 3, 0xffff_ffff, 2];
        for i in 0..4u64 {
            put_elem(&mut h, 2, i, 2, u64::from(a[i as usize]));
            put_elem(&mut h, 3, i, 2, u64::from(b[i as usize]));
        }
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vdivu, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 0xffff_ffff);
        assert_eq!(elem(&h, 1, 1, 2), 2);
        assert_eq!(elem(&h, 1, 2, 2), 0);
        assert_eq!(elem(&h, 1, 3, 2), 4);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vremu, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 7);
        assert_eq!(elem(&h, 1, 1, 2), 1);
        assert_eq!(elem(&h, 1, 2, 2), 0x8000_0000);
        assert_eq!(elem(&h, 1, 3, 2), 1);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vdiv, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 0xffff_ffff); // div by zero -> -1
        assert_eq!(elem(&h, 1, 1, 2), 2);
        assert_eq!(elem(&h, 1, 2, 2), 0x8000_0000); // INT_MIN / -1
        assert_eq!(elem(&h, 1, 3, 2), 4);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vrem, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 7);
        assert_eq!(elem(&h, 1, 1, 2), 1);
        assert_eq!(elem(&h, 1, 2, 2), 0);
        assert_eq!(elem(&h, 1, 3, 2), 1);

        // High multiply variants: -2 (0xffff_fffe) against -3 or 3.
        put_elem(&mut h, 2, 0, 2, 0xffff_fffe);
        put_elem(&mut h, 3, 0, 2, 3);
        put_elem(&mut h, 2, 1, 2, 0xffff_fffe);
        put_elem(&mut h, 3, 1, 2, 0xffff_fffd);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vmulh, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 0xffff_ffff); // (-2*3)>>32 = -1
        assert_eq!(elem(&h, 1, 1, 2), 0); // (-2*-3)=6>>32=0
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vmulhu, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 2); // 0xffff_fffe*3 = 0x2_ffff_fffa
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vmulhsu, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 0xffff_ffff);
        // SEW=64 makes vmulh family illegal under Zve64x.
        set_vtype(&mut h, 3, 0, 1);
        trap_vec(&mut h, &mut bus, &vv(VectorOp::Vmulh, 1, 2, 3));
        h.state.pc = BASE;

        // Multiply-accumulate operand roles (vmacc uses vs1*vs2 + vd).
        set_vtype(&mut h, 2, 0, 1);
        put_elem(&mut h, 1, 0, 2, 10);
        put_elem(&mut h, 2, 0, 2, 2);
        put_elem(&mut h, 3, 0, 2, 3);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vmacc, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 16);
        put_elem(&mut h, 1, 0, 2, 10);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vnmsac, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 4);
        put_elem(&mut h, 1, 0, 2, 10);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vmadd, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 32);
        put_elem(&mut h, 1, 0, 2, 10);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vnmsub, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 0xffff_ffe4); // 2 - 3*10
    }

    #[test]
    fn widening_add_mul_macc_and_widen_form() {
        let mut bus = TBus::new();
        let mut h = new_hart();
        set_vtype(&mut h, 2, 0, 2); // e32, m1 -> wide e64/m2
        put_elem(&mut h, 4, 0, 2, 0xffff_ffff);
        put_elem(&mut h, 4, 1, 2, 0xffff_fffe);
        put_elem(&mut h, 5, 0, 2, 2);
        put_elem(&mut h, 5, 1, 2, 3);
        // vd=2 must be aligned to m2.
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vwaddu, 2, 4, 5));
        assert_eq!(elem(&h, 2, 0, 3), 0x1_0000_0001);
        assert_eq!(elem(&h, 2, 1, 3), 0x1_0000_0001);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vwadd, 2, 4, 5));
        assert_eq!(elem(&h, 2, 0, 3), 1);
        assert_eq!(elem(&h, 2, 1, 3), 1); // -2 + 3
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vwsub, 2, 4, 5));
        assert_eq!(elem(&h, 2, 0, 3), 0xffff_ffff_ffff_fffd); // -1 - 2
        assert_eq!(elem(&h, 2, 1, 3), 0xffff_ffff_ffff_fffb); // -2 - 3

        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vwmul, 2, 4, 5));
        assert_eq!(elem(&h, 2, 0, 3), 0xffff_ffff_ffff_fffe); // -1 * 2
        assert_eq!(elem(&h, 2, 1, 3), 0xffff_ffff_ffff_fffa); // -2 * 3
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vwmulu, 2, 4, 5));
        assert_eq!(elem(&h, 2, 0, 3), 0x1_ffff_fffe);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vwmulsu, 2, 4, 5));
        assert_eq!(elem(&h, 2, 0, 3), 0xffff_ffff_ffff_fffe);

        // vwmacc: vd += vs1 * vs2; wide destination and operand overlap is illegal.
        put_elem(&mut h, 2, 0, 3, 100);
        put_elem(&mut h, 2, 1, 3, 0);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vwmacc, 2, 4, 5));
        assert_eq!(elem(&h, 2, 0, 3), 98); // 100 + (-1)*2
        assert_eq!(elem(&h, 2, 1, 3), 0xffff_ffff_ffff_fffa); // 0 + (-2)*3
        trap_vec(&mut h, &mut bus, &vv(VectorOp::Vwmacc, 2, 2, 5));
        h.state.pc = BASE;

        // vwadd.wv: vs2 is the wide source (reg 2), vs1 the narrow source (reg 5).
        put_elem(&mut h, 2, 0, 3, 0x1_0000_0000);
        put_elem(&mut h, 2, 1, 3, 0);
        put_elem(&mut h, 4, 0, 3, 0x1_0000_0002); // vd=4 m2 aligned
        put_elem(&mut h, 4, 1, 3, 0);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::VwaddW, 4, 2, 5));
        assert_eq!(elem(&h, 4, 0, 3), 0x1_0000_0002); // 2^32 + 2
        assert_eq!(elem(&h, 4, 1, 3), 3);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::VwsubuW, 4, 2, 5));
        assert_eq!(elem(&h, 4, 0, 3), 0x0_ffff_fffe);

        // Widening requires SEW < 64 and LMUL <= 2.
        set_vtype(&mut h, 3, 0, 1);
        trap_vec(&mut h, &mut bus, &vv(VectorOp::Vwaddu, 2, 4, 5));
        h.state.pc = BASE;
        set_vtype(&mut h, 2, 2, 1); // lmul=2 illegal for widening
        trap_vec(&mut h, &mut bus, &vv(VectorOp::Vwaddu, 4, 8, 9));
    }

    #[test]
    fn narrowing_shift_and_saturating_clip() {
        let mut bus = TBus::new();
        let mut h = new_hart();
        set_vtype(&mut h, 1, 0, 2); // e16, m1; wide source e32 at even register
        put_elem(&mut h, 2, 0, 2, 0x1234_5678);
        put_elem(&mut h, 2, 1, 2, 0x8000_f000);
        put_elem(&mut h, 3, 0, 1, 4);
        put_elem(&mut h, 3, 1, 1, 20);
        put_elem(&mut h, 5, 0, 1, 4);
        put_elem(&mut h, 5, 1, 1, 20);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vnsrl, 4, 2, 5));
        assert_eq!(elem(&h, 4, 0, 1), 0x4567);
        assert_eq!(elem(&h, 4, 1, 1), 0x0800);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vnsra, 4, 2, 5));
        assert_eq!(elem(&h, 4, 0, 1), 0x4567);
        assert_eq!(elem(&h, 4, 1, 1), 0xf800);

        // vnclipu saturates to 0xffff; vnclip saturates to signed bounds.
        put_elem(&mut h, 2, 0, 2, 0x0001_0001);
        put_elem(&mut h, 2, 1, 2, 0x0000_8000);
        put_elem(&mut h, 5, 0, 1, 0);
        put_elem(&mut h, 5, 1, 1, 0);
        h.state.vxsat = false;
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vnclipu, 4, 2, 5));
        assert_eq!(elem(&h, 4, 0, 1), 0xffff);
        assert_eq!(elem(&h, 4, 1, 1), 0x8000);
        assert!(h.state.vxsat);
        put_elem(&mut h, 2, 0, 2, 0x0000_8000); // +32768 -> signed max
        put_elem(&mut h, 2, 1, 2, 0xffff_8000); // -32768 fits
        h.state.vxsat = false;
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vnclip, 4, 2, 5));
        assert_eq!(elem(&h, 4, 0, 1), 0x7fff);
        assert_eq!(elem(&h, 4, 1, 1), 0x8000);
        assert!(h.state.vxsat);

        // Immediate shift is masked by wide_bits - 1; narrow requires SEW < 64.
        retire_vec(&mut h, &mut bus, &vi(VectorOp::Vnsrl, 4, 2, 0x10));
        assert_eq!(elem(&h, 4, 1, 1), 0xffff); // >>16 of 0xffff_8000 = 0xffff_ffff & 0xffff
        set_vtype(&mut h, 3, 0, 1);
        trap_vec(&mut h, &mut bus, &vi(VectorOp::Vnsrl, 4, 2, 0));
    }

    #[test]
    fn single_and_wide_reductions() {
        let mut bus = TBus::new();
        let mut h = new_hart();
        set_vtype(&mut h, 2, 0, 3); // e32, m1, vl=3
        put_elem(&mut h, 2, 0, 2, 1);
        put_elem(&mut h, 2, 1, 2, 2);
        put_elem(&mut h, 2, 2, 2, 3);
        put_elem(&mut h, 3, 0, 2, 10);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vredsum, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 16);
        put_elem(&mut h, 3, 0, 2, 10);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vredxor, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 10 ^ 1 ^ 2 ^ 3);
        put_elem(&mut h, 3, 0, 2, 0xff);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vredand, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 0);
        put_elem(&mut h, 3, 0, 2, 0);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vredor, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 3);

        // Signed min/max reductions.
        put_elem(&mut h, 2, 0, 2, 0xffff_ffff); // -1
        put_elem(&mut h, 2, 1, 2, 5);
        put_elem(&mut h, 2, 2, 2, 0xffff_fffe); // -2
        put_elem(&mut h, 3, 0, 2, 0);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vredmax, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 5);
        put_elem(&mut h, 3, 0, 2, 0);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vredmin, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 0xffff_fffe);
        put_elem(&mut h, 3, 0, 2, 0xffff_ffff);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vredminu, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 5);

        // Masked reduction only includes active elements.
        put_mask(&mut h, 0, 0b101);
        put_elem(&mut h, 2, 0, 2, 1);
        put_elem(&mut h, 2, 1, 2, 100);
        put_elem(&mut h, 2, 2, 2, 2);
        put_elem(&mut h, 3, 0, 2, 10);
        let red = VectorInsn::Arith {
            op: VectorOp::Vredsum,
            vd: 1,
            vs2: 2,
            src: VecSrc::Vs(3),
            vm: false,
        };
        retire_vec(&mut h, &mut bus, &red);
        assert_eq!(elem(&h, 1, 0, 2), 13);
        // Non-zero vstart is illegal for reductions.
        h.state.vstart = 1;
        trap_vec(&mut h, &mut bus, &red);
        h.state.pc = BASE;

        // Wide reduction sign/zero extends narrow elements into 2*SEW accumulator.
        set_vtype(&mut h, 1, 0, 3); // e16
        put_elem(&mut h, 2, 0, 1, 0xffff); // -1 signed / 65535 unsigned
        put_elem(&mut h, 2, 1, 1, 2);
        put_elem(&mut h, 2, 2, 1, 3);
        put_elem(&mut h, 4, 0, 2, 100); // 32-bit accumulator in vs1 reg 4
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vwredsum, 1, 2, 4));
        assert_eq!(elem(&h, 1, 0, 2), 104);
        put_elem(&mut h, 4, 0, 2, 100);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vwredsumu, 1, 2, 4));
        assert_eq!(elem(&h, 1, 0, 2), 100 + 65535 + 2 + 3);
        set_vtype(&mut h, 3, 0, 1);
        trap_vec(&mut h, &mut bus, &vv(VectorOp::Vwredsum, 1, 2, 4));
    }

    #[test]
    fn slide_variants_and_vstart() {
        let mut bus = TBus::new();
        let mut h = new_hart();
        set_vtype(&mut h, 2, 0, 4); // e32, m1, vl=4
        for i in 0..4u64 {
            put_elem(&mut h, 2, i, 2, (i + 1) * 10);
            put_elem(&mut h, 1, i, 2, 0xdead_0000 + i);
        }
        h.state.write_x(Reg::X(5), 1);
        retire_vec(&mut h, &mut bus, &vx(VectorOp::Vslideup, 1, 2, 5));
        assert_eq!(elem(&h, 1, 0, 2), 0xdead_0000); // below offset untouched
        assert_eq!(elem(&h, 1, 1, 2), 10);
        assert_eq!(elem(&h, 1, 2, 2), 20);
        assert_eq!(elem(&h, 1, 3, 2), 30);

        retire_vec(&mut h, &mut bus, &vx(VectorOp::Vslidedown, 1, 2, 5));
        assert_eq!(elem(&h, 1, 0, 2), 20);
        assert_eq!(elem(&h, 1, 1, 2), 30);
        assert_eq!(elem(&h, 1, 2, 2), 40);
        assert_eq!(elem(&h, 1, 3, 2), 0); // tail past vs2 zero-filled

        h.state.write_x(Reg::X(5), 7);
        retire_vec(&mut h, &mut bus, &vx(VectorOp::Vslide1up, 1, 2, 5));
        assert_eq!(elem(&h, 1, 0, 2), 7);
        assert_eq!(elem(&h, 1, 1, 2), 10);
        assert_eq!(elem(&h, 1, 2, 2), 20);
        assert_eq!(elem(&h, 1, 3, 2), 30);

        retire_vec(&mut h, &mut bus, &vx(VectorOp::Vslide1down, 1, 2, 5));
        assert_eq!(elem(&h, 1, 0, 2), 20);
        assert_eq!(elem(&h, 1, 1, 2), 30);
        assert_eq!(elem(&h, 1, 2, 2), 40);
        assert_eq!(elem(&h, 1, 3, 2), 7); // scalar inserted at vl-1

        // Slideup with vd==vs2 is illegal; masked-off lanes stay undisturbed.
        trap_vec(&mut h, &mut bus, &vx(VectorOp::Vslideup, 2, 2, 5));
        h.state.pc = BASE;
        h.state.write_x(Reg::X(5), 1);
        put_mask(&mut h, 0, 0b1010);
        for i in 0..4u64 {
            put_elem(&mut h, 1, i, 2, 0x1111_0000 + i);
        }
        retire_vec(&mut h, &mut bus, &masked_vx(VectorOp::Vslideup, 1, 2, 5));
        assert_eq!(elem(&h, 1, 0, 2), 0x1111_0000); // below offset
        assert_eq!(elem(&h, 1, 1, 2), 10);
        assert_eq!(elem(&h, 1, 2, 2), 0x1111_0002); // masked off
        assert_eq!(elem(&h, 1, 3, 2), 30);

        // vstart resumes at the given element for slideup and clears vstart.
        h.state.vstart = 2;
        retire_vec(&mut h, &mut bus, &vx(VectorOp::Vslideup, 1, 2, 5));
        assert_eq!(elem(&h, 1, 1, 2), 10);
        assert_eq!(elem(&h, 1, 2, 2), 20);
        assert_eq!(h.state.vstart, 0);
    }

    #[test]
    fn gather_and_compress() {
        let mut bus = TBus::new();
        let mut h = new_hart();
        set_vtype(&mut h, 2, 0, 4); // e32
        for i in 0..4u64 {
            put_elem(&mut h, 2, i, 2, (i + 1) * 10); // 10,20,30,40
        }
        put_elem(&mut h, 3, 0, 2, 3);
        put_elem(&mut h, 3, 1, 2, 0);
        put_elem(&mut h, 3, 2, 2, 4); // out of range -> 0
        put_elem(&mut h, 3, 3, 2, 1);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vrgather, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 40);
        assert_eq!(elem(&h, 1, 1, 2), 10);
        assert_eq!(elem(&h, 1, 2, 2), 0);
        assert_eq!(elem(&h, 1, 3, 2), 20);

        h.state.write_x(Reg::X(5), 1);
        retire_vec(&mut h, &mut bus, &vx(VectorOp::Vrgather, 1, 2, 5));
        for i in 0..4u64 {
            assert_eq!(elem(&h, 1, i, 2), 20);
        }
        retire_vec(&mut h, &mut bus, &vi(VectorOp::Vrgather, 1, 2, 2));
        for i in 0..4u64 {
            assert_eq!(elem(&h, 1, i, 2), 30);
        }

        // vrgatherei16 uses 16-bit indices; index reg must not overlap vd.
        for i in 0..4u64 {
            put_elem(&mut h, 4, i, 1, [2, 0, 3, 1][i as usize]);
        }
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vrgatherei16, 1, 2, 4));
        assert_eq!(elem(&h, 1, 0, 2), 30);
        assert_eq!(elem(&h, 1, 1, 2), 10);
        assert_eq!(elem(&h, 1, 2, 2), 40);
        assert_eq!(elem(&h, 1, 3, 2), 20);
        // vd overlap with vs1/vs2 is illegal for gather.
        trap_vec(&mut h, &mut bus, &vv(VectorOp::Vrgather, 2, 2, 3));
        h.state.pc = BASE;

        // vcompress packs masked data into the low elements; tail undisturbed.
        put_mask(&mut h, 3, 0b1010); // mask bits 1 and 3
        for i in 0..4u64 {
            put_elem(&mut h, 1, i, 2, 0xaaaa_0000 + i);
        }
        let comp = VectorInsn::Arith {
            op: VectorOp::Vcompress,
            vd: 1,
            vs2: 2,
            src: VecSrc::Vs(3),
            vm: true,
        };
        retire_vec(&mut h, &mut bus, &comp);
        assert_eq!(elem(&h, 1, 0, 2), 20);
        assert_eq!(elem(&h, 1, 1, 2), 40);
        assert_eq!(elem(&h, 1, 2, 2), 0xaaaa_0002);
        assert_eq!(elem(&h, 1, 3, 2), 0xaaaa_0003);
        // vcompress requires vstart == 0.
        h.state.vstart = 1;
        trap_vec(&mut h, &mut bus, &comp);
        h.state.pc = BASE;
        h.state.vstart = 0;
    }

    #[test]
    fn mask_ops_iota_vid_and_mask_logical() {
        let mut bus = TBus::new();
        let mut h = new_hart();
        set_vtype(&mut h, 2, 0, 4); // e32
        put_mask(&mut h, 2, 0b0100); // first set at lane 2

        let mset = |op: VectorOp| VectorInsn::Arith {
            op,
            vd: 1,
            vs2: 2,
            src: VecSrc::Vs(0),
            vm: true,
        };
        put_mask(&mut h, 1, 0xff);
        retire_vec(&mut h, &mut bus, &mset(VectorOp::Vmsbf));
        assert_eq!(mask_bits(&h, 1, 4), 0b0011);
        put_mask(&mut h, 1, 0xff);
        retire_vec(&mut h, &mut bus, &mset(VectorOp::Vmsif));
        assert_eq!(mask_bits(&h, 1, 4), 0b0111);
        put_mask(&mut h, 1, 0xff);
        retire_vec(&mut h, &mut bus, &mset(VectorOp::Vmsof));
        assert_eq!(mask_bits(&h, 1, 4), 0b0100);
        // vd == vs2 is illegal for mask-set instructions.
        let bad = VectorInsn::Arith {
            op: VectorOp::Vmsbf,
            vd: 2,
            vs2: 2,
            src: VecSrc::Vs(0),
            vm: true,
        };
        trap_vec(&mut h, &mut bus, &bad);
        h.state.pc = BASE;

        // viota counts mask bits below i into vd[i].
        put_mask(&mut h, 2, 0b1010);
        let iota = VectorInsn::Arith {
            op: VectorOp::Viota,
            vd: 1,
            vs2: 2,
            src: VecSrc::Vs(0),
            vm: true,
        };
        retire_vec(&mut h, &mut bus, &iota);
        assert_eq!(elem(&h, 1, 0, 2), 0);
        assert_eq!(elem(&h, 1, 1, 2), 0);
        assert_eq!(elem(&h, 1, 2, 2), 1);
        assert_eq!(elem(&h, 1, 3, 2), 1);

        // vid writes element indices; vid.v requires vs2 == 0.
        let vid = VectorInsn::Arith {
            op: VectorOp::Vid,
            vd: 1,
            vs2: 0,
            src: VecSrc::Vs(0),
            vm: true,
        };
        retire_vec(&mut h, &mut bus, &vid);
        for i in 0..4u64 {
            assert_eq!(elem(&h, 1, i, 2), i);
        }

        // Mask logical ops: vd = f(vs2, vs1_mask).
        put_mask(&mut h, 2, 0b1010);
        put_mask(&mut h, 3, 0b1100);
        let logic = |op: VectorOp| VectorInsn::Arith {
            op,
            vd: 1,
            vs2: 2,
            src: VecSrc::Vs(3),
            vm: true,
        };
        retire_vec(&mut h, &mut bus, &logic(VectorOp::Vmand));
        assert_eq!(mask_bits(&h, 1, 4), 0b1000);
        retire_vec(&mut h, &mut bus, &logic(VectorOp::Vmnand));
        assert_eq!(mask_bits(&h, 1, 4), 0b0111);
        retire_vec(&mut h, &mut bus, &logic(VectorOp::Vmandn));
        assert_eq!(mask_bits(&h, 1, 4), 0b0010);
        retire_vec(&mut h, &mut bus, &logic(VectorOp::Vmor));
        assert_eq!(mask_bits(&h, 1, 4), 0b1110);
        retire_vec(&mut h, &mut bus, &logic(VectorOp::Vmxor));
        assert_eq!(mask_bits(&h, 1, 4), 0b0110);
        retire_vec(&mut h, &mut bus, &logic(VectorOp::Vmorn));
        assert_eq!(mask_bits(&h, 1, 4), 0b1011);
        retire_vec(&mut h, &mut bus, &logic(VectorOp::Vmnor));
        assert_eq!(mask_bits(&h, 1, 4), 0b0001);
        retire_vec(&mut h, &mut bus, &logic(VectorOp::Vmxnor));
        assert_eq!(mask_bits(&h, 1, 4), 0b1001);
    }

    #[test]
    fn integer_extend_from_x_to_x_and_whole_moves() {
        let mut bus = TBus::new();
        let mut h = new_hart();
        set_vtype(&mut h, 2, 0, 2); // e32
        // vmv.s.x writes only element 0 and masks to SEW.
        put_elem(&mut h, 1, 0, 2, 0xdead_beef);
        put_elem(&mut h, 1, 1, 2, 0xdead_beef);
        h.state.write_x(Reg::X(5), 0xffff_ffff_1234_5678);
        retire_vec(&mut h, &mut bus, &VectorInsn::FromX { vd: 1, rs1: 5 });
        assert_eq!(elem(&h, 1, 0, 2), 0x1234_5678);
        assert_eq!(elem(&h, 1, 1, 2), 0xdead_beef);
        // vstart >= vl suppresses the write but still clears vstart.
        h.state.vstart = 2;
        h.state.write_x(Reg::X(5), 7);
        retire_vec(&mut h, &mut bus, &VectorInsn::FromX { vd: 1, rs1: 5 });
        assert_eq!(elem(&h, 1, 0, 2), 0x1234_5678);
        assert_eq!(h.state.vstart, 0);

        // vmv.x.s sign-extends element 0 to XLEN and marks VS dirty.
        h.state.mstatus = (h.state.mstatus & !MSTATUS_VS) | 0x200;
        put_elem(&mut h, 2, 0, 2, 0x8000_0001);
        retire_vec(
            &mut h,
            &mut bus,
            &VectorInsn::ToX {
                op: VectorOp::VmvX,
                rd: 5,
                vs2: 2,
                vm: true,
            },
        );
        assert_eq!(h.state.read_x(Reg::X(5)), 0xffff_ffff_8000_0001);
        assert!(vs_dirty(&h));

        // vcpop/vfirst read the mask and leave mstatus.VS untouched.
        h.state.mstatus = (h.state.mstatus & !MSTATUS_VS) | 0x200;
        set_vtype(&mut h, 2, 0, 4); // vl=4 so lanes 1 and 3 count
        put_mask(&mut h, 2, 0b1010);
        retire_vec(
            &mut h,
            &mut bus,
            &VectorInsn::ToX {
                op: VectorOp::Vcpop,
                rd: 5,
                vs2: 2,
                vm: true,
            },
        );
        assert_eq!(h.state.read_x(Reg::X(5)), 2);
        retire_vec(
            &mut h,
            &mut bus,
            &VectorInsn::ToX {
                op: VectorOp::Vfirst,
                rd: 5,
                vs2: 2,
                vm: true,
            },
        );
        assert_eq!(h.state.read_x(Reg::X(5)), 1);
        assert_eq!(h.state.mstatus & MSTATUS_VS, 0x200);
        put_mask(&mut h, 2, 0);
        retire_vec(
            &mut h,
            &mut bus,
            &VectorInsn::ToX {
                op: VectorOp::Vfirst,
                rd: 5,
                vs2: 2,
                vm: false,
            },
        );
        assert_eq!(h.state.read_x(Reg::X(5)), u64::MAX);
        // vstart != 0 illegal for vcpop/vfirst.
        h.state.vstart = 1;
        let pop = VectorInsn::ToX {
            op: VectorOp::Vcpop,
            rd: 5,
            vs2: 2,
            vm: true,
        };
        trap_vec(&mut h, &mut bus, &pop);
        h.state.pc = BASE;
        h.state.vstart = 0;

        // vmvext: vzext/vsext widen narrow elements.
        set_vtype(&mut h, 2, 0, 2); // e32
        put_elem(&mut h, 2, 0, 1, 0x8001);
        put_elem(&mut h, 2, 1, 1, 0xffff);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::VzextVf2, 4, 2, 0));
        assert_eq!(elem(&h, 4, 0, 2), 0x0000_8001);
        assert_eq!(elem(&h, 4, 1, 2), 0x0000_ffff);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::VsextVf2, 4, 2, 0));
        assert_eq!(elem(&h, 4, 0, 2), 0xffff_8001);
        assert_eq!(elem(&h, 4, 1, 2), 0xffff_ffff);
        put_elem(&mut h, 2, 0, 0, 0x80);
        put_elem(&mut h, 2, 1, 0, 0xff);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::VzextVf4, 4, 2, 0));
        // vector source uses src_log2=0, one byte per element.
        assert_eq!(elem(&h, 4, 0, 2), 0x80);
        assert_eq!(elem(&h, 4, 1, 2), 0xff);
        retire_vec(&mut h, &mut bus, &vv(VectorOp::VsextVf4, 4, 2, 0));
        assert_eq!(elem(&h, 4, 0, 2), 0xffff_ff80);
        assert_eq!(elem(&h, 4, 1, 2), 0xffff_ffff);
        // vd == vs2 is illegal for extend.
        trap_vec(&mut h, &mut bus, &vv(VectorOp::VzextVf2, 2, 2, 0));
        h.state.pc = BASE;

        // vmv<n>r.v copies whole register groups byte-wise.
        for b in 0..16u64 {
            put_elem(&mut h, 2, b, 0, 0x40 + b);
            put_elem(&mut h, 3, b, 0, 0x50 + b);
            put_elem(&mut h, 4, b, 0, 0);
            put_elem(&mut h, 5, b, 0, 0);
        }
        retire_vec(
            &mut h,
            &mut bus,
            &VectorInsn::MoveWhole {
                vd: 4,
                vs2: 2,
                nf: 1,
            },
        );
        for b in 0..16u64 {
            assert_eq!(elem(&h, 4, b, 0), 0x40 + b);
        }
        retire_vec(
            &mut h,
            &mut bus,
            &VectorInsn::MoveWhole {
                vd: 4,
                vs2: 2,
                nf: 2,
            },
        );
        // vd/vs2 alignment for nf=2: 2 is aligned, 4 is aligned.
        assert_eq!(elem(&h, 5, 0, 0), 0x50); // second half copied from reg 3
        trap_vec(
            &mut h,
            &mut bus,
            &VectorInsn::MoveWhole {
                vd: 4,
                vs2: 3,
                nf: 2,
            },
        );
        h.state.pc = BASE;
    }

    #[test]
    fn vmv_vmerge_carry_and_vstart_resume() {
        let mut bus = TBus::new();
        let mut h = new_hart();
        set_vtype(&mut h, 2, 0, 4); // e32
        for i in 0..4u64 {
            put_elem(&mut h, 2, i, 2, (i + 1) * 10);
            put_elem(&mut h, 3, i, 2, (i + 1) * 100);
        }
        // vmv.v.v
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vmv, 1, 0, 2));
        assert_eq!(elem(&h, 1, 3, 2), 40);
        // vmv.v.x
        h.state.write_x(Reg::X(5), 0xffff_ffff_ffff_0000);
        retire_vec(&mut h, &mut bus, &vx(VectorOp::Vmv, 1, 0, 5));
        assert_eq!(elem(&h, 1, 0, 2), 0xffff_0000);
        // vmv.v.i sign-extends the 5-bit immediate.
        retire_vec(&mut h, &mut bus, &vi(VectorOp::Vmv, 1, 0, 0x1f));
        assert_eq!(elem(&h, 1, 0, 2), 0xffff_ffff);

        // vmerge selects scalar where v0[i] is set, else vs2[i].
        put_mask(&mut h, 0, 0b1010);
        h.state.write_x(Reg::X(5), 99);
        let merge = VectorInsn::Arith {
            op: VectorOp::Vmerge,
            vd: 1,
            vs2: 2,
            src: VecSrc::X(5),
            vm: false,
        };
        retire_vec(&mut h, &mut bus, &merge);
        assert_eq!(elem(&h, 1, 0, 2), 10);
        assert_eq!(elem(&h, 1, 1, 2), 99);
        assert_eq!(elem(&h, 1, 2, 2), 30);
        assert_eq!(elem(&h, 1, 3, 2), 99);

        // vadc/vsbc use v0 as carry-in and write all lanes.
        put_mask(&mut h, 0, 0b0011);
        let adc = VectorInsn::Arith {
            op: VectorOp::Vadc,
            vd: 1,
            vs2: 2,
            src: VecSrc::Vs(3),
            vm: false,
        };
        retire_vec(&mut h, &mut bus, &adc);
        assert_eq!(elem(&h, 1, 0, 2), 111); // 10+100+1
        assert_eq!(elem(&h, 1, 1, 2), 221); // 20+200+1
        assert_eq!(elem(&h, 1, 2, 2), 330);
        assert_eq!(elem(&h, 1, 3, 2), 440);
        let sbc = VectorInsn::Arith {
            op: VectorOp::Vsbc,
            vd: 1,
            vs2: 2,
            src: VecSrc::Vs(3),
            vm: false,
        };
        retire_vec(&mut h, &mut bus, &sbc);
        assert_eq!(
            elem(&h, 1, 0, 2),
            u64::from(10u32.wrapping_sub(100).wrapping_sub(1))
        );

        // vmadc/vmsbc produce carry/borrow masks; vm=0 uses v0 carry-in.
        put_mask(&mut h, 0, 0b0001);
        let madc = VectorInsn::Arith {
            op: VectorOp::Vmadc,
            vd: 7,
            vs2: 2,
            src: VecSrc::Vs(3),
            vm: false,
        };
        retire_vec(&mut h, &mut bus, &madc);
        // lanes: 10+100+1 no carry, 20+200 no, 30+300 no, 40+400 no -> 0
        assert_eq!(mask_bits(&h, 7, 4), 0);
        put_elem(&mut h, 2, 3, 2, 0xffff_ffff);
        put_elem(&mut h, 3, 3, 2, 0);
        put_mask(&mut h, 0, 0);
        let madc2 = VectorInsn::Arith {
            op: VectorOp::Vmadc,
            vd: 7,
            vs2: 2,
            src: VecSrc::X(5),
            vm: true,
        };
        h.state.write_x(Reg::X(5), 1);
        retire_vec(&mut h, &mut bus, &madc2);
        assert_eq!(mask_bits(&h, 7, 4), 0b1000); // only lane3 overflows
        put_elem(&mut h, 2, 0, 2, 5);
        put_elem(&mut h, 2, 1, 2, 5);
        put_elem(&mut h, 2, 2, 2, 5);
        put_elem(&mut h, 2, 3, 2, 5);
        put_mask(&mut h, 0, 0b0100); // borrow-in on lane2
        let msbc = VectorInsn::Arith {
            op: VectorOp::Vmsbc,
            vd: 7,
            vs2: 2,
            src: VecSrc::X(5),
            vm: false,
        };
        h.state.write_x(Reg::X(5), 5);
        retire_vec(&mut h, &mut bus, &msbc);
        assert_eq!(mask_bits(&h, 7, 4), 0b0100); // 5-5-1 borrows only on lane2

        // vstart resumes element-wise for arithmetic and clears afterwards.
        set_vtype(&mut h, 2, 0, 4);
        put_elem(&mut h, 2, 0, 2, 1);
        put_elem(&mut h, 2, 1, 2, 2);
        put_elem(&mut h, 2, 2, 2, 3);
        put_elem(&mut h, 2, 3, 2, 4);
        put_elem(&mut h, 3, 0, 2, 10);
        put_elem(&mut h, 3, 1, 2, 10);
        put_elem(&mut h, 3, 2, 2, 10);
        put_elem(&mut h, 3, 3, 2, 10);
        for i in 0..4u64 {
            put_elem(&mut h, 1, i, 2, 0x5555_0000 + i);
        }
        h.state.vstart = 2;
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vadd, 1, 2, 3));
        assert_eq!(elem(&h, 1, 0, 2), 0x5555_0000);
        assert_eq!(elem(&h, 1, 1, 2), 0x5555_0001);
        assert_eq!(elem(&h, 1, 2, 2), 13);
        assert_eq!(elem(&h, 1, 3, 2), 14);
        assert_eq!(h.state.vstart, 0);
        h.state.vstart = 4;
        retire_vec(&mut h, &mut bus, &vv(VectorOp::Vadd, 1, 2, 3));
        assert_eq!(elem(&h, 1, 2, 2), 13); // early exit leaves dest unchanged
        assert_eq!(h.state.vstart, 0);
    }

    #[allow(clippy::too_many_arguments)]
    fn mem_insn(
        is_store: bool,
        kind: MemKind,
        width: VecWidth,
        nf: u8,
        vd: u8,
        rs1: u8,
        rs2: u8,
        vm: bool,
    ) -> VectorInsn {
        VectorInsn::Mem {
            is_store,
            kind,
            width,
            nf,
            vd,
            rs1,
            rs2,
            vm,
        }
    }

    fn put_bytes(bus: &mut TBus, addr: u64, bytes: &[u8]) {
        bus.load_bytes(addr, bytes);
    }

    #[test]
    fn unit_strided_and_segment_load_store() {
        let mut bus = TBus::new();
        let mut h = new_hart();
        set_vtype(&mut h, 2, 0, 3); // e32, m1, vl=3
        let src: Vec<u8> = [0x1122_3344u32, 0x5566_7788, 0x99aa_bbcc]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        put_bytes(&mut bus, DATA, &src);
        h.state.write_x(Reg::X(1), DATA);
        for i in 0..4u64 {
            put_elem(&mut h, 2, i, 2, 0xdead_0000 + i);
        }
        let load = mem_insn(false, MemKind::Unit, VecWidth::E32, 1, 2, 1, 0, true);
        retire_vec(&mut h, &mut bus, &load);
        assert_eq!(elem(&h, 2, 0, 2), 0x1122_3344);
        assert_eq!(elem(&h, 2, 1, 2), 0x5566_7788);
        assert_eq!(elem(&h, 2, 2, 2), 0x99aa_bbcc);
        assert_eq!(elem(&h, 2, 3, 2), 0xdead_0003); // tail undisturbed
        assert_eq!(h.state.vstart, 0);

        // Unit store.
        let out_addr = DATA + 0x40;
        h.state.write_x(Reg::X(2), out_addr);
        put_elem(&mut h, 3, 0, 2, 0xa1b2_c3d4);
        put_elem(&mut h, 3, 1, 2, 0);
        put_elem(&mut h, 3, 2, 2, 0xffff_ffff);
        let store = mem_insn(true, MemKind::Unit, VecWidth::E32, 1, 3, 2, 0, true);
        retire_vec(&mut h, &mut bus, &store);
        let stored = bus.bytes_at(out_addr, 16);
        assert_eq!(&stored[0..4], &0xa1b2_c3d4u32.to_le_bytes());
        assert_eq!(&stored[4..8], &0u32.to_le_bytes());
        assert_eq!(&stored[8..12], &0xffff_ffffu32.to_le_bytes());
        assert_eq!(&stored[12..16], &[0, 0, 0, 0]); // lane 3 not stored

        // Masked load: masked-off lanes keep their previous value and are not probed.
        put_mask(&mut h, 0, 0b101);
        for i in 0..3u64 {
            put_elem(&mut h, 4, i, 2, 0x7777_0000 + i);
        }
        let mload = mem_insn(false, MemKind::Unit, VecWidth::E32, 1, 4, 1, 0, false);
        retire_vec(&mut h, &mut bus, &mload);
        assert_eq!(elem(&h, 4, 0, 2), 0x1122_3344);
        assert_eq!(elem(&h, 4, 1, 2), 0x7777_0001);
        assert_eq!(elem(&h, 4, 2, 2), 0x99aa_bbcc);

        // Segment nf=2 load: interleaved memory into two registers.
        let seg_addr = DATA + 0x100;
        let seg: Vec<u8> = [
            0x0101_0101u32,
            0x0202_0202,
            0x0303_0303,
            0x0404_0404,
            0x0505_0505,
            0x0606_0606,
        ]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
        put_bytes(&mut bus, seg_addr, &seg);
        h.state.write_x(Reg::X(3), seg_addr);
        let seg_load = mem_insn(false, MemKind::Unit, VecWidth::E32, 2, 6, 3, 0, true);
        retire_vec(&mut h, &mut bus, &seg_load);
        assert_eq!(elem(&h, 6, 0, 2), 0x0101_0101);
        assert_eq!(elem(&h, 6, 1, 2), 0x0303_0303);
        assert_eq!(elem(&h, 6, 2, 2), 0x0505_0505);
        assert_eq!(elem(&h, 7, 0, 2), 0x0202_0202);
        assert_eq!(elem(&h, 7, 1, 2), 0x0404_0404);
        assert_eq!(elem(&h, 7, 2, 2), 0x0606_0606);
        // Store the segment back to another address and compare bytes.
        let seg_out = DATA + 0x140;
        h.state.write_x(Reg::X(2), seg_out);
        let seg_store = mem_insn(true, MemKind::Unit, VecWidth::E32, 2, 6, 2, 0, true);
        retire_vec(&mut h, &mut bus, &seg_store);
        assert_eq!(bus.bytes_at(seg_out, 24), seg);

        // Strided load and store with byte stride 8.
        let str_addr = DATA + 0x200;
        put_bytes(&mut bus, str_addr, &[0u8; 24]);
        put_bytes(&mut bus, str_addr, &0xaaaa_0001u32.to_le_bytes());
        put_bytes(&mut bus, str_addr + 8, &0xaaaa_0002u32.to_le_bytes());
        put_bytes(&mut bus, str_addr + 16, &0xaaaa_0003u32.to_le_bytes());
        h.state.write_x(Reg::X(4), str_addr);
        h.state.write_x(Reg::X(5), 8);
        let sload = mem_insn(false, MemKind::Strided, VecWidth::E32, 1, 2, 4, 5, true);
        retire_vec(&mut h, &mut bus, &sload);
        assert_eq!(elem(&h, 2, 0, 2), 0xaaaa_0001);
        assert_eq!(elem(&h, 2, 1, 2), 0xaaaa_0002);
        assert_eq!(elem(&h, 2, 2, 2), 0xaaaa_0003);
        let str_out = DATA + 0x240;
        put_bytes(&mut bus, str_out, &[0u8; 24]);
        h.state.write_x(Reg::X(2), str_out);
        put_elem(&mut h, 3, 0, 2, 0x10);
        put_elem(&mut h, 3, 1, 2, 0x20);
        put_elem(&mut h, 3, 2, 2, 0x30);
        let sstore = mem_insn(true, MemKind::Strided, VecWidth::E32, 1, 3, 2, 5, true);
        retire_vec(&mut h, &mut bus, &sstore);
        assert_eq!(bus.bytes_at(str_out, 4), 0x10u32.to_le_bytes());
        assert_eq!(bus.bytes_at(str_out + 8, 4), 0x20u32.to_le_bytes());
        assert_eq!(bus.bytes_at(str_out + 16, 4), 0x30u32.to_le_bytes());
        assert_eq!(bus.bytes_at(str_out + 4, 4), [0, 0, 0, 0]); // offset 4 untouched

        // EEW=32 under e8/m1 computes EMUL=2, so vd=2 is misaligned -> illegal.
        set_vtype(&mut h, 0, 0, 1);
        let bad = mem_insn(false, MemKind::Unit, VecWidth::E32, 1, 2, 1, 0, true);
        trap_vec(&mut h, &mut bus, &bad);
        h.state.pc = BASE;
    }

    #[test]
    fn indexed_mask_whole_and_fault_only_first_loads() {
        let mut bus = TBus::new();
        let mut h = new_hart();
        set_vtype(&mut h, 2, 0, 3); // e32, m1, vl=3
        let words = [0x100u32, 0x200, 0x300, 0x400];
        let mem: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        put_bytes(&mut bus, DATA, &mem);
        h.state.write_x(Reg::X(1), DATA);

        // vluxei32.v: index EEW=32, data EEW=SEW=32.
        put_elem(&mut h, 3, 0, 2, 12);
        put_elem(&mut h, 3, 1, 2, 0);
        put_elem(&mut h, 3, 2, 2, 8);
        let iload = mem_insn(
            false,
            MemKind::IndexedUnordered,
            VecWidth::E32,
            1,
            2,
            1,
            3,
            true,
        );
        retire_vec(&mut h, &mut bus, &iload);
        assert_eq!(elem(&h, 2, 0, 2), 0x400);
        assert_eq!(elem(&h, 2, 1, 2), 0x100);
        assert_eq!(elem(&h, 2, 2, 2), 0x300);

        // vsuxei32.v store.
        let out = DATA + 0x40;
        put_bytes(&mut bus, out, &[0u8; 16]);
        h.state.write_x(Reg::X(2), out);
        put_elem(&mut h, 4, 0, 2, 0x1111_1111);
        put_elem(&mut h, 4, 1, 2, 0x2222_2222);
        put_elem(&mut h, 4, 2, 2, 0x3333_3333);
        put_elem(&mut h, 3, 0, 2, 0);
        put_elem(&mut h, 3, 1, 2, 8);
        put_elem(&mut h, 3, 2, 2, 4);
        let istore = mem_insn(
            true,
            MemKind::IndexedOrdered,
            VecWidth::E32,
            1,
            4,
            2,
            3,
            true,
        );
        retire_vec(&mut h, &mut bus, &istore);
        assert_eq!(bus.bytes_at(out, 4), 0x1111_1111u32.to_le_bytes());
        assert_eq!(bus.bytes_at(out + 4, 4), 0x3333_3333u32.to_le_bytes());
        assert_eq!(bus.bytes_at(out + 8, 4), 0x2222_2222u32.to_le_bytes());

        // ei16 index form: 16-bit indices, 32-bit data elements.
        set_vtype(&mut h, 2, 0, 2);
        let base = DATA + 0x80;
        put_bytes(&mut bus, base, &0x0a0a_0a0au32.to_le_bytes());
        put_bytes(&mut bus, base + 8, &0x0b0b_0b0bu32.to_le_bytes());
        put_elem(&mut h, 5, 0, 1, 8);
        put_elem(&mut h, 5, 1, 1, 0);
        h.state.write_x(Reg::X(1), base);
        let iload16 = mem_insn(
            false,
            MemKind::IndexedUnordered,
            VecWidth::E16,
            1,
            6,
            1,
            5,
            false,
        );
        // Masked variant: lane 0 mask must be 1, use v0 = 0b01.
        put_mask(&mut h, 0, 0b01);
        retire_vec(&mut h, &mut bus, &iload16);
        assert_eq!(elem(&h, 6, 0, 2), 0x0b0b_0b0b);
        assert_eq!(elem(&h, 6, 1, 2), 0); // masked off, untouched

        // vlm/vsm move (vl+7)>>3 mask bytes.
        set_vtype(&mut h, 0, 0, 12); // e8, vl=12 -> evl=2
        let maddr = DATA + 0xc0;
        put_bytes(&mut bus, maddr, &[0xab, 0xcd]);
        h.state.write_x(Reg::X(1), maddr);
        let vlm = mem_insn(false, MemKind::Mask, VecWidth::E8, 1, 6, 1, 0, true);
        retire_vec(&mut h, &mut bus, &vlm);
        assert_eq!(elem(&h, 6, 0, 0), 0xab);
        assert_eq!(elem(&h, 6, 1, 0), 0xcd);
        let mout = DATA + 0xc4;
        h.state.write_x(Reg::X(2), mout);
        let vsm = mem_insn(true, MemKind::Mask, VecWidth::E8, 1, 6, 2, 0, true);
        retire_vec(&mut h, &mut bus, &vsm);
        assert_eq!(bus.bytes_at(mout, 2), [0xab, 0xcd]);

        // Whole-register load/store: vl/vtype are ignored for layout.
        set_vtype(&mut h, 2, 0, 1);
        let waddr = DATA + 0x100;
        let raw: Vec<u8> = (0..16u8).map(|b| 0x80 + b).collect();
        put_bytes(&mut bus, waddr, &raw);
        h.state.write_x(Reg::X(1), waddr);
        let wload = VectorInsn::WholeMem {
            is_store: false,
            vd: 7,
            rs1: 1,
            nf: 1,
            width: VecWidth::E32,
        };
        retire_vec(&mut h, &mut bus, &wload);
        for (b, expected) in raw.iter().enumerate() {
            assert_eq!(elem(&h, 7, b as u64, 0), u64::from(*expected));
        }
        let wout = DATA + 0x120;
        h.state.write_x(Reg::X(2), wout);
        let wstore = VectorInsn::WholeMem {
            is_store: true,
            vd: 7,
            rs1: 2,
            nf: 1,
            width: VecWidth::E8,
        };
        retire_vec(&mut h, &mut bus, &wstore);
        assert_eq!(bus.bytes_at(wout, 16), raw);

        // Fault-only-first load shrinks vl on a later-element fault.
        set_vtype(&mut h, 2, 0, 4);
        let edge = BASE + MEM_LEN as u64 - 8;
        put_bytes(&mut bus, edge, &0x1234_5678u32.to_le_bytes());
        put_bytes(&mut bus, edge + 4, &0x9abc_def0u32.to_le_bytes());
        h.state.write_x(Reg::X(1), edge);
        for i in 0..4u64 {
            put_elem(&mut h, 6, i, 2, 0x5555_0000 + i);
        }
        h.state.mstatus = (h.state.mstatus & !MSTATUS_VS) | 0x200;
        let ff = mem_insn(
            false,
            MemKind::FaultOnlyFirst,
            VecWidth::E32,
            1,
            6,
            1,
            0,
            true,
        );
        retire_vec(&mut h, &mut bus, &ff);
        assert_eq!(h.state.vl, 2);
        assert_eq!(h.state.vstart, 0);
        assert_eq!(elem(&h, 6, 0, 2), 0x1234_5678);
        assert_eq!(elem(&h, 6, 1, 2), 0x9abc_def0);
        assert_eq!(elem(&h, 6, 2, 2), 0x5555_0002);
        assert!(vs_dirty(&h));

        // FFI with a masked-off faulting element does not fault.
        set_vtype(&mut h, 2, 0, 2);
        let last = BASE + MEM_LEN as u64 - 4;
        put_bytes(&mut bus, last, &0x7777_8888u32.to_le_bytes());
        h.state.write_x(Reg::X(1), last);
        put_mask(&mut h, 0, 0b01);
        put_elem(&mut h, 6, 0, 2, 0);
        put_elem(&mut h, 6, 1, 2, 0xaaaa_aaaa);
        let ffm = mem_insn(
            false,
            MemKind::FaultOnlyFirst,
            VecWidth::E32,
            1,
            6,
            1,
            0,
            false,
        );
        retire_vec(&mut h, &mut bus, &ffm);
        assert_eq!(h.state.vl, 2);
        assert_eq!(elem(&h, 6, 0, 2), 0x7777_8888);
        assert_eq!(elem(&h, 6, 1, 2), 0xaaaa_aaaa);

        // FFI fault at element 0 traps with cause 5, vstart=0 and vl=1 (S0 oracle).
        set_vtype(&mut h, 2, 0, 4);
        h.state.mstatus = (h.state.mstatus & !MSTATUS_VS) | 0x200;
        h.state.write_x(Reg::X(1), BASE + MEM_LEN as u64);
        let pc = h.state.pc;
        let ff0 = mem_insn(
            false,
            MemKind::FaultOnlyFirst,
            VecWidth::E32,
            1,
            6,
            1,
            0,
            true,
        );
        let word = put_insn(&mut bus, pc, &ff0);
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.mcause, 5); // load access fault
        assert_eq!(h.state.mtval, BASE + MEM_LEN as u64);
        assert_eq!(h.state.mepc, pc);
        assert_eq!(h.state.vl, 1);
        assert_eq!(h.state.vstart, 0);
        assert_eq!(h.state.mstatus & MSTATUS_VS, 0x200);
        let _ = word;
        h.state.pc = BASE;

        // Unit load trap commits vstart to the faulting element index.
        set_vtype(&mut h, 2, 0, 3);
        h.state.write_x(Reg::X(1), last);
        put_elem(&mut h, 2, 0, 2, 0xcccc_cccc);
        put_elem(&mut h, 2, 1, 2, 0xdddd_dddd);
        let pc = h.state.pc;
        let load = mem_insn(false, MemKind::Unit, VecWidth::E32, 1, 2, 1, 0, true);
        let lw = put_insn(&mut bus, pc, &load);
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.mcause, 5);
        assert_eq!(h.state.mtval, BASE + MEM_LEN as u64);
        assert_eq!(h.state.mepc, pc);
        assert_eq!(h.state.vstart, 1);
        assert_eq!(elem(&h, 2, 0, 2), 0x7777_8888);
        assert_eq!(elem(&h, 2, 1, 2), 0xdddd_dddd);
        let _ = lw;
        h.state.pc = BASE;
        h.state.vstart = 0;

        // Store fault: lane 0 writes, lane 1 traps with StoreAccess cause 7.
        set_vtype(&mut h, 2, 0, 2);
        let sbase = BASE + MEM_LEN as u64 - 4;
        h.state.write_x(Reg::X(2), sbase);
        put_elem(&mut h, 3, 0, 2, 0x1357_2468);
        put_elem(&mut h, 3, 1, 2, 0x2468_1357);
        let store = mem_insn(true, MemKind::Unit, VecWidth::E32, 1, 3, 2, 0, true);
        let pc = h.state.pc;
        let sw = put_insn(&mut bus, pc, &store);
        assert_eq!(h.step(&mut bus), StepOutcome::Trapped);
        assert_eq!(h.state.mcause, 7);
        assert_eq!(h.state.mepc, pc);
        assert_eq!(h.state.vstart, 1);
        assert_eq!(h.state.mtval, BASE + MEM_LEN as u64);
        assert_eq!(bus.bytes_at(sbase, 4), 0x1357_2468u32.to_le_bytes());
        let _ = sw;
        h.state.pc = BASE;
        h.state.vstart = 0;
    }

    #[test]
    fn vector_steps_emit_typed_access_commit_and_trap_events() {
        let mut bus = TBus::new();
        let mut h = new_hart();
        set_vtype(&mut h, 2, 0, 2); // e32, m1, vl=2
        put_bytes(&mut bus, DATA, &0x0102_0304u32.to_le_bytes());
        put_bytes(&mut bus, DATA + 4, &0x0506_0708u32.to_le_bytes());
        h.state.write_x(Reg::X(1), DATA);

        let load = mem_insn(false, MemKind::Unit, VecWidth::E32, 1, 2, 1, 0, true);
        let word = put_insn(&mut bus, BASE, &load);
        let mut trace = EventTrace::new();
        assert_eq!(h.step_observed(&mut bus, &mut trace), StepOutcome::Retired);
        let events = trace.events();
        assert_eq!(events.len(), 4);
        match &events[0] {
            Event::Access(a) => {
                assert_eq!(a.seq, 0);
                assert_eq!(a.kind, AccessKind::Fetch);
                assert_eq!(a.pc, BASE);
                assert_eq!(a.width, 4);
            }
            other => panic!("expected fetch, got {other:?}"),
        }
        assert!(matches!(
            &events[1],
            Event::Access(a) if a.kind == AccessKind::Load && a.addr == DATA && a.value == Some(0x0102_0304) && a.width == 4
        ));
        assert!(matches!(
            &events[2],
            Event::Access(a) if a.kind == AccessKind::Load && a.addr == DATA + 4 && a.value == Some(0x0506_0708) && a.width == 4
        ));
        match &events[3] {
            Event::Commit(c) => {
                assert_eq!(c.seq, 0);
                assert_eq!(c.pc, BASE);
                assert_eq!(c.next_pc, BASE + 4);
                assert!(c.effects.mem_read && !c.effects.mem_write);
                assert_eq!(c.instruction.raw.bits, word);
                assert_eq!(c.rd_wdata, 0);
            }
            other => panic!("expected commit, got {other:?}"),
        }

        // Store emits one Store access per element before commit.
        let out = DATA + 0x40;
        h.state.write_x(Reg::X(2), out);
        put_elem(&mut h, 3, 0, 2, 0xaaaa_bbbb);
        put_elem(&mut h, 3, 1, 2, 0xcccc_dddd);
        let store = mem_insn(true, MemKind::Unit, VecWidth::E32, 1, 3, 2, 0, true);
        put_insn(&mut bus, BASE + 4, &store);
        let mut trace = EventTrace::new();
        assert_eq!(h.step_observed(&mut bus, &mut trace), StepOutcome::Retired);
        let events = trace.events();
        assert_eq!(events.len(), 4);
        assert!(matches!(
            &events[1],
            Event::Access(a) if a.kind == AccessKind::Store && a.addr == out && a.value == Some(0xaaaa_bbbb) && a.width == 4
        ));
        assert!(matches!(
            &events[2],
            Event::Access(a) if a.kind == AccessKind::Store && a.addr == out + 4 && a.value == Some(0xcccc_dddd)
        ));
        match &events[3] {
            Event::Commit(c) => {
                assert_eq!(c.pc, BASE + 4);
                assert!(c.effects.mem_write && !c.effects.mem_read);
            }
            other => panic!("expected commit, got {other:?}"),
        }

        // Vill makes the next vector instruction trap with a typed Trap event.
        h.state.vtype = 1u64 << 63;
        h.state.pc = BASE + 8;
        let add = vv(VectorOp::Vadd, 4, 2, 3);
        let w = put_insn(&mut bus, BASE + 8, &add);
        let mut trace = EventTrace::new();
        assert_eq!(h.step_observed(&mut bus, &mut trace), StepOutcome::Trapped);
        let events = trace.events();
        assert_eq!(events.len(), 2);
        assert!(matches!(
            &events[0],
            Event::Access(a) if a.kind == AccessKind::Fetch && a.pc == BASE + 8
        ));
        match &events[1] {
            Event::Trap(t) => {
                assert_eq!(t.seq, events[0].seq());
                assert_eq!(t.pc, BASE + 8);
                assert_eq!(t.cause, 2);
                assert_eq!(t.tval, u64::from(w));
                assert_eq!(t.epc, BASE + 8);
                assert_eq!(t.next_pc, 0);
            }
            other => panic!("expected trap, got {other:?}"),
        }
        let _ = word;
    }
}
