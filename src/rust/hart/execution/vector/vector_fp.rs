// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Full-V floating-point execution (ADR 0035). Instruction legality mirrors the
//! frozen QEMU 11.1.3 oracle; element semantics live in `isa::vector_fp` and
//! execute in ascending lane order with deterministic flag accrual.

use super::*;
use isa::fp;
use isa::vector_fp::{self as vfp, SEW16, SEW32, SEW64};

#[inline]
fn nanbox_f32(bits: u32) -> u64 {
    0xffff_ffff_0000_0000 | u64::from(bits)
}

#[inline]
fn unbox_f32(raw: u64) -> u32 {
    if (raw >> 32) == 0xffff_ffff {
        raw as u32
    } else {
        0x7fc0_0000
    }
}

fn is_fp_fma(op: VectorOp) -> bool {
    matches!(
        op,
        VectorOp::Vfmacc
            | VectorOp::Vfnmacc
            | VectorOp::Vfmsac
            | VectorOp::Vfnmsac
            | VectorOp::Vfmadd
            | VectorOp::Vfnmadd
            | VectorOp::Vfmsub
            | VectorOp::Vfnmsub
    )
}

fn is_fp_widen_fma(op: VectorOp) -> bool {
    matches!(
        op,
        VectorOp::Vfwmacc | VectorOp::Vfwnmacc | VectorOp::Vfwmsac | VectorOp::Vfwnmsac
    )
}

fn is_fp_widen_binary(op: VectorOp) -> bool {
    matches!(
        op,
        VectorOp::Vfwadd
            | VectorOp::Vfwsub
            | VectorOp::VfwaddW
            | VectorOp::VfwsubW
            | VectorOp::Vfwmul
    )
}

fn is_fp_reduce(op: VectorOp) -> bool {
    matches!(
        op,
        VectorOp::Vfredusum | VectorOp::Vfredosum | VectorOp::Vfredmin | VectorOp::Vfredmax
    )
}

fn is_fp_wide_reduce(op: VectorOp) -> bool {
    matches!(op, VectorOp::Vfwredusum | VectorOp::Vfwredosum)
}

fn is_fp_compare(op: VectorOp) -> bool {
    matches!(
        op,
        VectorOp::Vmfeq
            | VectorOp::Vmfne
            | VectorOp::Vmflt
            | VectorOp::Vmfle
            | VectorOp::Vmfgt
            | VectorOp::Vmfge
    )
}

fn is_fp_single_convert(op: VectorOp) -> bool {
    matches!(
        op,
        VectorOp::VfcvtXuF
            | VectorOp::VfcvtXF
            | VectorOp::VfcvtFXu
            | VectorOp::VfcvtFX
            | VectorOp::VfcvtRtzXuF
            | VectorOp::VfcvtRtzXF
    )
}

fn is_fp_widen_convert(op: VectorOp) -> bool {
    matches!(
        op,
        VectorOp::VfwcvtXuF
            | VectorOp::VfwcvtXF
            | VectorOp::VfwcvtFXu
            | VectorOp::VfwcvtFX
            | VectorOp::VfwcvtFF
            | VectorOp::VfwcvtRtzXuF
            | VectorOp::VfwcvtRtzXF
    )
}

fn is_fp_narrow_convert(op: VectorOp) -> bool {
    matches!(
        op,
        VectorOp::VfncvtXuF
            | VectorOp::VfncvtXF
            | VectorOp::VfncvtFXu
            | VectorOp::VfncvtFX
            | VectorOp::VfncvtFF
            | VectorOp::VfncvtRodFF
            | VectorOp::VfncvtRtzXuF
            | VectorOp::VfncvtRtzXF
    )
}

fn is_fp_unary(op: VectorOp) -> bool {
    matches!(
        op,
        VectorOp::Vfsqrt | VectorOp::Vfrsqrt7 | VectorOp::Vfrec7 | VectorOp::Vfclass
    )
}

impl Hart {
    /// Vector FP instructions validate the dynamic `frm` field even when a fixed
    /// rounding mode is used (QEMU `gen_set_rm_chkfrm`).
    fn fp_frm(&self, xc: Xc) -> Result<u8, Exec> {
        let frm = ((self.state.fcsr >> 5) & 7) as u8;
        if frm > 4 { Err(xc.illegal()) } else { Ok(frm) }
    }

    /// OR per-element module flags into fflags. mstatus.FS becomes Dirty only when
    /// a flag bit not already set in fflags is raised (QEMU `riscv_cpu_check_fflags`).
    fn fp_accrue_vector(&mut self, module_flags: u8) {
        let mut f = 0u32;
        if module_flags & fp::NX != 0 {
            f |= 1 << 0;
        }
        if module_flags & fp::UF != 0 {
            f |= 1 << 1;
        }
        if module_flags & fp::OF != 0 {
            f |= 1 << 2;
        }
        if module_flags & fp::DZ != 0 {
            f |= 1 << 3;
        }
        if module_flags & fp::NV != 0 {
            f |= 1 << 4;
        }
        if f == 0 {
            return;
        }
        let old = self.state.fcsr & 0x1f;
        if f & !old != 0 {
            self.state.mark_fs_dirty();
        }
        self.state.fcsr = (self.state.fcsr & !0x1f) | (old | f);
    }

    /// Read an FP scalar source operand: unboxed to binary32 for SEW=32, raw for
    /// SEW=64 (QEMU `do_nanbox`).
    fn f_scalar(&self, r: u8, sew_log2: u8) -> u64 {
        let raw = self.state.read_f(Reg::F(r));
        if sew_log2 == SEW32 {
            u64::from(unbox_f32(raw))
        } else {
            raw
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn exec_fp_arith(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        let frm = self.fp_frm(xc)?;
        let rm = vfp::arch_rm(frm);
        if is_fp_reduce(op) {
            self.exec_fp_reduction(op, vt, vd, vs2, src, vm, rm, xc)
        } else if is_fp_wide_reduce(op) {
            self.exec_fp_wide_reduction(op, vt, vd, vs2, src, vm, rm, xc)
        } else if is_fp_widen_binary(op) {
            self.exec_fp_widen_binary(op, vt, vd, vs2, src, vm, rm, xc)
        } else if is_fp_widen_fma(op) {
            self.exec_fp_widen_fma(op, vt, vd, vs2, src, vm, rm, xc)
        } else if is_fp_single_convert(op) || is_fp_widen_convert(op) || is_fp_narrow_convert(op) {
            self.exec_fp_convert(op, vt, vd, vs2, vm, rm, xc)
        } else if is_fp_compare(op) {
            self.exec_fp_compare(op, vt, vd, vs2, src, vm, xc)
        } else if is_fp_unary(op) {
            self.exec_fp_unary(op, vt, vd, vs2, vm, rm, xc)
        } else if op == VectorOp::Vfmerge {
            self.exec_fp_merge(vt, vd, vs2, src, vm, xc)
        } else if op == VectorOp::Vfmv {
            self.exec_fp_broadcast(vt, vd, src, vm, xc)
        } else if matches!(op, VectorOp::Vfslide1up | VectorOp::Vfslide1down) {
            self.exec_fp_slide(op, vt, vd, vs2, src, vm, xc)
        } else {
            self.exec_fp_binary(op, vt, vd, vs2, src, vm, rm, xc)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_fp_binary(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        rm: u8,
        xc: Xc,
    ) -> Result<(), Exec> {
        let sew = vt.sew_log2;
        if sew != SEW32 && sew != SEW64 {
            return Err(xc.illegal());
        }
        let ok = match src {
            VecSrc::Vs(vs1) => check_sss(&vt, vd, vs1, vs2, vm),
            VecSrc::F(_) => check_ss(&vt, vd, vs2, vm),
            _ => false,
        };
        if !ok {
            return Err(xc.illegal());
        }
        let is_fma = is_fp_fma(op);
        if !is_fma
            && !matches!(
                op,
                VectorOp::Vfadd
                    | VectorOp::Vfsub
                    | VectorOp::Vfrsub
                    | VectorOp::Vfmul
                    | VectorOp::Vfdiv
                    | VectorOp::Vfrdiv
                    | VectorOp::Vfmin
                    | VectorOp::Vfmax
                    | VectorOp::Vfsgnj
                    | VectorOp::Vfsgnjn
                    | VectorOp::Vfsgnjx
            )
        {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        if vt.vstart >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        let mask = vt.mask();
        let log2 = u32::from(sew);
        let scalar = match src {
            VecSrc::F(r) => self.f_scalar(r, sew),
            _ => 0,
        };
        let src_reg = match src {
            VecSrc::Vs(r) => Some(r),
            _ => None,
        };
        let mut flags = 0u8;
        let mut i = vt.vstart;
        while i < vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                i += 1;
                continue;
            }
            let a = elem_read(&self.state, vs2, i, log2);
            let b = match src_reg {
                Some(r) => elem_read(&self.state, r, i, log2),
                None => scalar,
            };
            let r = if is_fma {
                let d = elem_read(&self.state, vd, i, log2);
                vfp::fma(op, sew, a, b, d, rm)
            } else {
                vfp::binary(op, sew, a, b, rm)
            }
            .ok_or_else(|| xc.illegal())?;
            flags |= r.flags;
            elem_write(&mut self.state, vd, i, log2, r.value & mask);
            i += 1;
        }
        self.state.vstart = 0;
        self.fp_accrue_vector(flags);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_fp_unary(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        vm: bool,
        rm: u8,
        xc: Xc,
    ) -> Result<(), Exec> {
        let sew = vt.sew_log2;
        if (sew != SEW32 && sew != SEW64) || !check_ss(&vt, vd, vs2, vm) {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        if vt.vstart >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        let mask = vt.mask();
        let log2 = u32::from(sew);
        let mut flags = 0u8;
        let mut i = vt.vstart;
        while i < vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                i += 1;
                continue;
            }
            let a = elem_read(&self.state, vs2, i, log2);
            let r = vfp::unary(op, sew, a, rm).ok_or_else(|| xc.illegal())?;
            flags |= r.flags;
            elem_write(&mut self.state, vd, i, log2, r.value & mask);
            i += 1;
        }
        self.state.vstart = 0;
        self.fp_accrue_vector(flags);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_fp_compare(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        let sew = vt.sew_log2;
        if sew != SEW32 && sew != SEW64 {
            return Err(xc.illegal());
        }
        let ok = match src {
            VecSrc::Vs(vs1) => check_mss(&vt, vd, vs1, vs2),
            VecSrc::F(_) => check_ms(&vt, vd, vs2),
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
        let log2 = u32::from(sew);
        let scalar = match src {
            VecSrc::F(r) => self.f_scalar(r, sew),
            _ => 0,
        };
        let src_reg = match src {
            VecSrc::Vs(r) => Some(r),
            _ => None,
        };
        let mut flags = 0u8;
        let mut i = vt.vstart;
        while i < vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                i += 1;
                continue;
            }
            let a = elem_read(&self.state, vs2, i, log2);
            let b = match src_reg {
                Some(r) => elem_read(&self.state, r, i, log2),
                None => scalar,
            };
            let r = vfp::compare(op, sew, a, b).ok_or_else(|| xc.illegal())?;
            flags |= r.flags;
            mask_set(&mut self.state, vd, i, r.value);
            i += 1;
        }
        self.state.vstart = 0;
        self.fp_accrue_vector(flags);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_fp_reduction(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        rm: u8,
        xc: Xc,
    ) -> Result<(), Exec> {
        let VecSrc::Vs(acc_reg) = src else {
            return Err(xc.illegal());
        };
        let sew = vt.sew_log2;
        if (sew != SEW32 && sew != SEW64)
            || vt.vstart != 0
            || !require_vm(vm, acc_reg)
            || !require_vm(vm, vs2)
            || !align_ok(vs2, vt.lmul)
        {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        let mask = vt.mask();
        let log2 = u32::from(sew);
        let mut acc = elem_read(&self.state, acc_reg, 0, log2);
        let mut flags = 0u8;
        for i in 0..vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                continue;
            }
            let v = elem_read(&self.state, vs2, i, log2);
            let r = vfp::reduce(op, sew, acc, v, rm).ok_or_else(|| xc.illegal())?;
            flags |= r.flags;
            acc = r.value & mask;
        }
        if vt.vl > 0 {
            elem_write(&mut self.state, vd, 0, log2, acc & mask);
        }
        self.state.vstart = 0;
        self.fp_accrue_vector(flags);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_fp_wide_reduction(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        rm: u8,
        xc: Xc,
    ) -> Result<(), Exec> {
        let VecSrc::Vs(acc_reg) = src else {
            return Err(xc.illegal());
        };
        let ok = vt.sew_log2 == SEW32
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
        let mut flags = 0u8;
        for i in 0..vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                continue;
            }
            let v = elem_read(&self.state, vs2, i, sew_log2);
            let r = vfp::widen_reduce(op, acc, v, rm).ok_or_else(|| xc.illegal())?;
            flags |= r.flags;
            acc = r.value & wmask;
        }
        if vt.vl > 0 {
            elem_write(&mut self.state, vd, 0, sew_log2 + 1, acc & wmask);
        }
        self.state.vstart = 0;
        self.fp_accrue_vector(flags);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_fp_widen_binary(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        rm: u8,
        xc: Xc,
    ) -> Result<(), Exec> {
        if vt.sew_log2 != SEW32 {
            return Err(xc.illegal());
        }
        let is_w = matches!(op, VectorOp::VfwaddW | VectorOp::VfwsubW);
        let ok = if is_w {
            match src {
                VecSrc::Vs(vs1) => check_dds(&vt, vd, vs1, vs2, vm),
                VecSrc::F(_) => check_dd(&vt, vd, vs2, vm),
                _ => false,
            }
        } else {
            match src {
                VecSrc::Vs(vs1) => check_dss(&vt, vd, vs1, vs2, vm),
                VecSrc::F(_) => check_ds(&vt, vd, vs2, vm),
                _ => false,
            }
        };
        if !ok {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        if vt.vstart >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        let log2 = u32::from(vt.sew_log2);
        let scalar = match src {
            VecSrc::F(r) => self.f_scalar(r, vt.sew_log2),
            _ => 0,
        };
        let src_reg = match src {
            VecSrc::Vs(r) => Some(r),
            _ => None,
        };
        let mut flags = 0u8;
        let mut i = vt.vstart;
        while i < vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                i += 1;
                continue;
            }
            let a = if is_w {
                elem_read(&self.state, vs2, i, log2 + 1)
            } else {
                elem_read(&self.state, vs2, i, log2)
            };
            let b = match src_reg {
                Some(r) => elem_read(&self.state, r, i, log2),
                None => scalar,
            };
            let r = vfp::widen_binary(op, a, b, rm).ok_or_else(|| xc.illegal())?;
            flags |= r.flags;
            elem_write(&mut self.state, vd, i, log2 + 1, r.value);
            i += 1;
        }
        self.state.vstart = 0;
        self.fp_accrue_vector(flags);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_fp_widen_fma(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        rm: u8,
        xc: Xc,
    ) -> Result<(), Exec> {
        if vt.sew_log2 != SEW32 {
            return Err(xc.illegal());
        }
        let dsize = group_regs(vt.lmul + 1);
        let ssize = group_regs(vt.lmul);
        let ok = match src {
            VecSrc::Vs(r) => {
                check_dss(&vt, vd, r, vs2, vm)
                    && !overlapped(i32::from(vd), dsize, i32::from(r), ssize)
                    && !overlapped(i32::from(vd), dsize, i32::from(vs2), ssize)
            }
            VecSrc::F(_) => {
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
        let log2 = u32::from(vt.sew_log2);
        let scalar = match src {
            VecSrc::F(r) => self.f_scalar(r, vt.sew_log2),
            _ => 0,
        };
        let src_reg = match src {
            VecSrc::Vs(r) => Some(r),
            _ => None,
        };
        let mut flags = 0u8;
        let mut i = vt.vstart;
        while i < vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                i += 1;
                continue;
            }
            let a = elem_read(&self.state, vs2, i, log2);
            let b = match src_reg {
                Some(r) => elem_read(&self.state, r, i, log2),
                None => scalar,
            };
            let d = elem_read(&self.state, vd, i, log2 + 1);
            let r = vfp::widen_fma(op, a, b, d, rm).ok_or_else(|| xc.illegal())?;
            flags |= r.flags;
            elem_write(&mut self.state, vd, i, log2 + 1, r.value);
            i += 1;
        }
        self.state.vstart = 0;
        self.fp_accrue_vector(flags);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_fp_convert(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        vm: bool,
        rm: u8,
        xc: Xc,
    ) -> Result<(), Exec> {
        let sew = vt.sew_log2;
        let single = is_fp_single_convert(op);
        let widen = is_fp_widen_convert(op);
        let narrow = is_fp_narrow_convert(op);
        let width_ok = if single {
            (sew == SEW32 || sew == SEW64) && check_ss(&vt, vd, vs2, vm)
        } else if widen {
            let op_ok = if matches!(op, VectorOp::VfwcvtFXu | VectorOp::VfwcvtFX) {
                sew == SEW16 || sew == SEW32
            } else {
                sew == SEW32
            };
            op_ok && check_ds(&vt, vd, vs2, vm)
        } else if narrow {
            let op_ok = if matches!(
                op,
                VectorOp::VfncvtXuF
                    | VectorOp::VfncvtXF
                    | VectorOp::VfncvtRtzXuF
                    | VectorOp::VfncvtRtzXF
            ) {
                sew == SEW16 || sew == SEW32
            } else {
                sew == SEW32
            };
            op_ok && check_sd(&vt, vd, vs2, vm)
        } else {
            false
        };
        if !width_ok {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        if vt.vstart >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        let log2 = u32::from(sew);
        let src_log2 = if narrow { log2 + 1 } else { log2 };
        let dst_log2 = if widen { log2 + 1 } else { log2 };
        let dst_mask = mask_for_bits(8 << dst_log2);
        let mut flags = 0u8;
        let mut i = vt.vstart;
        while i < vt.vl {
            if !vm && !mask_get(&self.state, 0, i) {
                i += 1;
                continue;
            }
            let a = elem_read(&self.state, vs2, i, src_log2);
            let r = vfp::convert(op, sew, a, rm).ok_or_else(|| xc.illegal())?;
            flags |= r.flags;
            elem_write(&mut self.state, vd, i, dst_log2, r.value & dst_mask);
            i += 1;
        }
        self.state.vstart = 0;
        self.fp_accrue_vector(flags);
        Ok(())
    }

    fn exec_fp_merge(
        &mut self,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        let VecSrc::F(fs1) = src else {
            return Err(xc.illegal());
        };
        let sew = vt.sew_log2;
        if (sew != SEW32 && sew != SEW64) || vm || vd == 0 || !check_ss(&vt, vd, vs2, false) {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        if vt.vstart >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        let mask = vt.mask();
        let log2 = u32::from(sew);
        let scalar = self.f_scalar(fs1, sew);
        let mut i = vt.vstart;
        while i < vt.vl {
            let v = if mask_get(&self.state, 0, i) {
                scalar
            } else {
                elem_read(&self.state, vs2, i, log2)
            };
            elem_write(&mut self.state, vd, i, log2, v & mask);
            i += 1;
        }
        self.state.vstart = 0;
        Ok(())
    }

    fn exec_fp_broadcast(
        &mut self,
        vt: VType,
        vd: u8,
        src: VecSrc,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        let VecSrc::F(fs1) = src else {
            return Err(xc.illegal());
        };
        let sew = vt.sew_log2;
        if (sew != SEW32 && sew != SEW64) || !vm || !align_ok(vd, vt.lmul) {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        if vt.vstart >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        let mask = vt.mask();
        let log2 = u32::from(sew);
        let scalar = self.f_scalar(fs1, sew) & mask;
        let mut i = vt.vstart;
        while i < vt.vl {
            elem_write(&mut self.state, vd, i, log2, scalar);
            i += 1;
        }
        self.state.vstart = 0;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_fp_slide(
        &mut self,
        op: VectorOp,
        vt: VType,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        vm: bool,
        xc: Xc,
    ) -> Result<(), Exec> {
        let VecSrc::F(fs1) = src else {
            return Err(xc.illegal());
        };
        let sew = vt.sew_log2;
        let is_over = op == VectorOp::Vfslide1up;
        if (sew != SEW32 && sew != SEW64) || !check_slide(&vt, vd, vs2, vm, is_over) {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        if vt.vstart >= vt.vl {
            self.state.vstart = 0;
            return Ok(());
        }
        let mask = vt.mask();
        let log2 = u32::from(sew);
        let scalar = self.f_scalar(fs1, sew) & mask;
        let mut i = vt.vstart;
        while i < vt.vl {
            if vm || mask_get(&self.state, 0, i) {
                let v = if op == VectorOp::Vfslide1up {
                    if i == 0 {
                        scalar
                    } else {
                        elem_read(&self.state, vs2, i - 1, log2)
                    }
                } else if i + 1 == vt.vl {
                    scalar
                } else {
                    elem_read(&self.state, vs2, i + 1, log2)
                };
                elem_write(&mut self.state, vd, i, log2, v & mask);
            }
            i += 1;
        }
        self.state.vstart = 0;
        Ok(())
    }

    pub(super) fn exec_to_f(&mut self, rd: u8, vs2: u8, xc: Xc) -> Result<(), Exec> {
        if is_vill(&self.state) {
            return Err(xc.illegal());
        }
        let _ = self.fp_frm(xc)?;
        let Some(vt) = VType::parse(&self.state) else {
            return Err(xc.illegal());
        };
        let sew = vt.sew_log2;
        if sew != SEW32 && sew != SEW64 {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        let raw = elem_read(&self.state, vs2, 0, u32::from(sew));
        let value = if sew == SEW32 {
            nanbox_f32(raw as u32)
        } else {
            raw
        };
        self.state.write_f(Reg::F(rd), value);
        self.state.vstart = 0;
        Ok(())
    }

    pub(super) fn exec_from_f(&mut self, vd: u8, rs1: u8, xc: Xc) -> Result<(), Exec> {
        if is_vill(&self.state) {
            return Err(xc.illegal());
        }
        let _ = self.fp_frm(xc)?;
        let Some(vt) = VType::parse(&self.state) else {
            return Err(xc.illegal());
        };
        let sew = vt.sew_log2;
        if sew != SEW32 && sew != SEW64 {
            return Err(xc.illegal());
        }
        self.state.mark_vs_dirty();
        if self.state.vstart < vt.vl {
            let value = self.f_scalar(rs1, sew) & vt.mask();
            elem_write(&mut self.state, vd, 0, u32::from(sew), value);
        }
        self.state.vstart = 0;
        Ok(())
    }
}
