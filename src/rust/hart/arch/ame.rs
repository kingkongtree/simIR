// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! AME (Ztt) v0.6 opt-in pilot state and semantics (ADR 0069).
//!
//! Pilot parameters: AME_NELEM=256 (N=16), AME_UNIT_DATATYPE_SIZE=8, 16 M/Md registers,
//! one Acc/Ad register. Supported datatypes are standard signed/unsigned 8-bit and 32-bit
//! integers; INT8 sources accumulate into INT32. Matrix layout is row-major element order
//! across a register group. The subset covers ownership (acquire/release), type
//! configuration, zeroing, register moves, `mmulacc.2d`, and row/column-major square
//! load/store plus whole-register transfers. FP8/TF32/FP16/BF16/FP32 and the rest of the
//! 138-instruction draft stay unsupported and are reported through `amestatus.UN` or an
//! illegal-instruction trap where the encoding is absent.

use isa::csr::{AMEFFLAGS, AMENLEN, AMEOWN, AMESTATUS, AMESTYPE, AMEUDSZ, AMEXSAT};
use isa::{CsrAddr, Extension};

use crate::csr::{MSTATUS_MS_MASK, MSTATUS_MS_SHIFT};
use crate::state::State;

pub(crate) const AME_NUM_M_REGS: usize = 16;
pub(crate) const AME_NUM_ACC_REGS: usize = 1;
pub(crate) const AME_NELEM: usize = 256;
pub(crate) const AME_N: usize = 16;
pub(crate) const AME_UNIT_DATATYPE_SIZE: u32 = 8;
pub(crate) const AME_MREG_BYTES: usize = AME_NELEM;
pub(crate) const AME_ACC_BYTES: usize = AME_NELEM * 4;

pub(crate) const AME_OWNED_BIT: u64 = 1;
pub(crate) const AME_STATUS_UN: u8 = 1;
pub(crate) const AME_FFLAGS_MASK: u8 = 0x1f;

/// True for the seven AME pilot CSRs.
pub(crate) fn is_ame_csr(addr: CsrAddr) -> bool {
    matches!(
        addr,
        AMESTATUS | AMESTYPE | AMEFFLAGS | AMEXSAT | AMENLEN | AMEUDSZ | AMEOWN
    )
}

/// Floating storage format accepted by the pilot subset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AmeFpFormat {
    Fp16,
    Bf16,
    Fp32,
}

/// Standard datatype descriptors accepted by the pilot: integer 8/32 and FP16/BF16/FP32.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AmeDtype {
    Int {
        bits: u32,
        signed: bool,
        saturating: bool,
    },
    Float {
        format: AmeFpFormat,
        rounding: u8,
    },
}

impl AmeDtype {
    pub(crate) fn bits(self) -> u32 {
        match self {
            AmeDtype::Int { bits, .. } => bits,
            AmeDtype::Float { format, .. } => match format {
                AmeFpFormat::Fp16 | AmeFpFormat::Bf16 => 16,
                AmeFpFormat::Fp32 => 32,
            },
        }
    }
}

/// Parse a standard integer or IEEE floating descriptor; custom/reserved and unsupported
/// sizes or FP formats return None (reported through amestatus.UN by the caller).
pub(crate) fn parse_dtype(desc: u32) -> Option<AmeDtype> {
    if desc & 0x8000_0000 != 0 {
        return None;
    }
    let size = desc & 0xff;
    if desc & 0x0000_0100 != 0 {
        // Floating descriptor: exp[29:26], round[25:22], inf[21], denorm[20],
        // reserved[19:9], class bit 8, size[7:0]. Standard IEEE requires inf+denorm=1.
        if desc & 0x4000_0000 != 0 || desc & 0x000f_fe00 != 0 {
            return None;
        }
        let exp = (desc >> 26) & 0xf;
        let rounding = (desc >> 22) & 0xf;
        let inf = (desc >> 21) & 1;
        let denorm = (desc >> 20) & 1;
        if inf != 1 || denorm != 1 || rounding > 4 {
            return None;
        }
        let format = match (size, exp) {
            (16, 5) => AmeFpFormat::Fp16,
            (16, 8) => AmeFpFormat::Bf16,
            (32, 8) => AmeFpFormat::Fp32,
            _ => return None,
        };
        return Some(AmeDtype::Float {
            format,
            rounding: rounding as u8,
        });
    }
    // Integer descriptor: reserved bits 26:9 zero, size 8 or 32 in the pilot.
    if desc & 0x07ff_fe00 != 0 {
        return None;
    }
    if !matches!(size, 8 | 32) {
        return None;
    }
    Some(AmeDtype::Int {
        bits: size,
        signed: desc & 0x4000_0000 != 0,
        saturating: desc & 0x2000_0000 != 0,
    })
}

pub(crate) fn group_size(dtype: &AmeDtype) -> usize {
    (dtype.bits() / AME_UNIT_DATATYPE_SIZE) as usize
}

pub(crate) fn elem_bytes(dtype: &AmeDtype) -> usize {
    (dtype.bits() / 8) as usize
}

pub(crate) fn f16_to_f32(bits: u16) -> u32 {
    let sign = u32::from(bits >> 15) << 31;
    let exp = u32::from((bits >> 10) & 0x1f);
    let frac = u32::from(bits & 0x3ff);
    if exp == 0 {
        if frac == 0 {
            return sign;
        }
        let mut e = -14i32;
        let mut f = frac;
        while f & 0x400 == 0 {
            f <<= 1;
            e -= 1;
        }
        let fexp = ((e + 127) as u32) << 23;
        return sign | fexp | ((f & 0x3ff) << 13);
    }
    if exp == 31 {
        return sign | 0x7f80_0000 | (frac << 13);
    }
    sign | (((exp as i32 - 15 + 127) as u32) << 23) | (frac << 13)
}

pub(crate) fn bf16_to_f32(bits: u16) -> u32 {
    u32::from(bits) << 16
}

pub(crate) fn ame_int_apply(total: i64, saturating: bool, sat: &mut bool) -> i32 {
    if !saturating {
        return total as i32;
    }
    if total > i64::from(i32::MAX) {
        *sat = true;
        i32::MAX
    } else if total < i64::from(i32::MIN) {
        *sat = true;
        i32::MIN
    } else {
        total as i32
    }
}

/// Serialized AME architectural state; appended to the hart checkpoint only for `ame`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AmeState {
    pub(crate) m: [[u8; AME_MREG_BYTES]; AME_NUM_M_REGS],
    pub(crate) acc: [u8; AME_ACC_BYTES],
    pub(crate) md: [u32; AME_NUM_M_REGS],
    pub(crate) ad: [u32; AME_NUM_ACC_REGS],
    pub(crate) owned: bool,
    pub(crate) amestype: u32,
    pub(crate) amefflags: u8,
    pub(crate) amexsat: bool,
    pub(crate) amestatus: u8,
}

impl AmeState {
    pub(crate) fn reset() -> Self {
        Self {
            m: [[0u8; AME_MREG_BYTES]; AME_NUM_M_REGS],
            acc: [0u8; AME_ACC_BYTES],
            md: [0; AME_NUM_M_REGS],
            ad: [0; AME_NUM_ACC_REGS],
            owned: false,
            amestype: 0,
            amefflags: 0,
            amexsat: false,
            amestatus: 0,
        }
    }
}

impl State {
    pub(crate) fn ame_ms(&self) -> u8 {
        ((self.mstatus >> MSTATUS_MS_SHIFT) & 0x3) as u8
    }

    pub(crate) fn ame_vs_ms(&self) -> u8 {
        ((self.vsstatus >> MSTATUS_MS_SHIFT) & 0x3) as u8
    }

    pub(crate) fn ame_ms_enabled(&self) -> bool {
        if !self.profile.contains(Extension::Ame) || self.ame_ms() == 0 {
            return false;
        }
        !self.profile.contains(Extension::H)
            || self.vsstatus & MSTATUS_MS_MASK == 0
            || self.ame_vs_ms() != 0
    }

    pub(crate) fn ame_set_ms_all(&mut self, value: u8) {
        if !self.profile.contains(Extension::Ame) {
            return;
        }
        let bits = ((value & 0x3) as u64) << MSTATUS_MS_SHIFT;
        self.mstatus = (self.mstatus & !MSTATUS_MS_MASK) | bits;
        if self.profile.contains(Extension::H) {
            self.vsstatus = (self.vsstatus & !MSTATUS_MS_MASK) | bits;
        }
    }

    pub(crate) fn ame_mark_dirty(&mut self) {
        if !self.profile.contains(Extension::Ame) {
            return;
        }
        let ms = self.ame_ms();
        if ms == 1 || ms == 2 {
            self.mstatus = (self.mstatus & !MSTATUS_MS_MASK) | (3u64 << MSTATUS_MS_SHIFT);
        }
        if self.profile.contains(Extension::H) {
            let vms = self.ame_vs_ms();
            if vms == 1 || vms == 2 {
                self.vsstatus = (self.vsstatus & !MSTATUS_MS_MASK) | (3u64 << MSTATUS_MS_SHIFT);
            }
        }
    }

    pub(crate) fn ame_owned(&self) -> bool {
        self.ame.owned
    }

    fn ame_unsupported(&mut self) {
        self.ame.amestatus |= AME_STATUS_UN;
        self.ame_mark_dirty();
    }

    /// Execute `ame.acquire`; the caller already checked MS enablement. Returns the value
    /// written to `rd` (SUCCESS in bit 0, STATUS in bits 7:1).
    pub(crate) fn ame_acquire(&mut self, descriptor: u64) -> u64 {
        let wait_mode = descriptor & 0x3;
        let timeout_class = (descriptor >> 2) & 0xf;
        let reserved = descriptor >> 6;
        let bad_desc = reserved != 0
            || !matches!(wait_mode, 0 | 1)
            || (wait_mode == 1 && !(timeout_class <= 3 || timeout_class == 0xf));
        if bad_desc {
            return 0x04 << 1;
        }
        if !self.ame.owned {
            self.ame = AmeState::reset();
            self.ame.owned = true;
            self.ame_set_ms_all(1);
        }
        AME_OWNED_BIT
    }

    /// Execute `ame.release`; the caller already checked MS enablement.
    pub(crate) fn ame_release(&mut self) {
        if self.ame.owned {
            self.ame = AmeState::reset();
            self.ame_set_ms_all(1);
        }
    }

    pub(crate) fn ame_csr_legality(&self, addr: CsrAddr, write: bool) -> bool {
        if !is_ame_csr(addr) {
            return true;
        }
        if !self.ame_ms_enabled() {
            return false;
        }
        if write {
            return self.ame.owned;
        }
        self.ame.owned || matches!(addr, AMENLEN | AMEUDSZ | AMEOWN)
    }

    pub(crate) fn ame_csr_read_value(&self, addr: CsrAddr) -> Option<u64> {
        Some(match addr {
            AMENLEN => AME_N as u64,
            AMEUDSZ => u64::from(AME_UNIT_DATATYPE_SIZE),
            AMESTYPE => u64::from(self.ame.amestype),
            AMEOWN => u64::from(self.ame.owned),
            AMEFFLAGS => u64::from(self.ame.amefflags & AME_FFLAGS_MASK),
            AMEXSAT => u64::from(self.ame.amexsat),
            AMESTATUS => u64::from(self.ame.amestatus & AME_STATUS_UN),
            _ => return None,
        })
    }

    pub(crate) fn ame_csr_write_value(&mut self, addr: CsrAddr, value: u64) -> bool {
        match addr {
            AMESTYPE => self.ame.amestype = value as u32,
            AMEFFLAGS => self.ame.amefflags = (value & u64::from(AME_FFLAGS_MASK)) as u8,
            AMEXSAT => self.ame.amexsat = value & 1 != 0,
            AMESTATUS => {
                let old = self.ame.amestatus & AME_STATUS_UN;
                let keep = if value & 1 != 0 { old } else { 0 };
                self.ame.amestatus = keep;
            }
            _ => return false,
        }
        self.ame_mark_dirty();
        true
    }

    fn check_m_index(index: u32) -> Result<usize, ()> {
        if (index as usize) < AME_NUM_M_REGS {
            Ok(index as usize)
        } else {
            Err(())
        }
    }

    fn check_acc_index(index: u32) -> Result<usize, ()> {
        if (index as usize) < AME_NUM_ACC_REGS {
            Ok(index as usize)
        } else {
            Err(())
        }
    }

    fn group_geometry(base: u32, dtype: &AmeDtype) -> Result<(usize, usize), ()> {
        let md = Self::check_m_index(base)?;
        let gs = group_size(dtype);
        if md % gs != 0 || md + gs > AME_NUM_M_REGS {
            return Err(());
        }
        Ok((md, gs))
    }

    pub(crate) fn ame_group_read(&self, base: usize, group_size: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(group_size * AME_MREG_BYTES);
        for reg in self.ame.m.iter().skip(base).take(group_size) {
            out.extend_from_slice(reg);
        }
        out
    }

    pub(crate) fn ame_group_write(&mut self, base: usize, group_size: usize, bytes: &[u8]) {
        for (slot, index) in (base..base + group_size).enumerate() {
            let chunk = &bytes[slot * AME_MREG_BYTES..(slot + 1) * AME_MREG_BYTES];
            self.ame.m[index].copy_from_slice(chunk);
        }
    }

    pub(crate) fn ame_msettyp(&mut self, md: u32, desc: u32) -> Result<(), ()> {
        let index = Self::check_m_index(md)?;
        let Some(dtype) = parse_dtype(desc) else {
            self.ame_unsupported();
            return Ok(());
        };
        let (base, gs) = Self::group_geometry(md, &dtype)?;
        debug_assert_eq!(base, index);
        self.ame.md[index] = desc;
        for reg in &mut self.ame.m[index..index + gs] {
            reg.fill(0);
        }
        self.ame_mark_dirty();
        Ok(())
    }

    pub(crate) fn ame_asettyp(&mut self, ad: u32, desc: u32) -> Result<(), ()> {
        let index = Self::check_acc_index(ad)?;
        if parse_dtype(desc).is_none() {
            self.ame_unsupported();
            return Ok(());
        }
        self.ame.ad[index] = desc;
        self.ame.acc.fill(0);
        self.ame_mark_dirty();
        Ok(())
    }

    pub(crate) fn ame_mgettyp(&self, ms: u32) -> Result<u64, ()> {
        let index = Self::check_m_index(ms)?;
        Ok(u64::from(self.ame.md[index]))
    }

    pub(crate) fn ame_agettyp(&self, ad: u32) -> Result<u64, ()> {
        let index = Self::check_acc_index(ad)?;
        Ok(u64::from(self.ame.ad[index]))
    }

    pub(crate) fn ame_mzero_m(&mut self, md: u32) -> Result<(), ()> {
        let index = Self::check_m_index(md)?;
        let Some(dtype) = parse_dtype(self.ame.md[index]) else {
            self.ame_unsupported();
            return Ok(());
        };
        let (base, gs) = Self::group_geometry(md, &dtype)?;
        for reg in &mut self.ame.m[base..base + gs] {
            reg.fill(0);
        }
        self.ame_mark_dirty();
        Ok(())
    }

    pub(crate) fn ame_mzero_acc(&mut self, acc: u32) -> Result<(), ()> {
        let index = Self::check_acc_index(acc)?;
        if parse_dtype(self.ame.ad[index]).is_none() {
            self.ame_unsupported();
            return Ok(());
        }
        self.ame.acc.fill(0);
        self.ame_mark_dirty();
        Ok(())
    }

    pub(crate) fn ame_mmov_mm(&mut self, md: u32, ms: u32) -> Result<(), ()> {
        let md_index = Self::check_m_index(md)?;
        let ms_index = Self::check_m_index(ms)?;
        let Some(desc) = parse_dtype(self.ame.md[ms_index]) else {
            self.ame_unsupported();
            return Ok(());
        };
        if self.ame.md[md_index] != self.ame.md[ms_index] {
            self.ame_unsupported();
            return Ok(());
        }
        let (md_base, gs) = Self::group_geometry(md, &desc)?;
        let (ms_base, ms_gs) = Self::group_geometry(ms, &desc)?;
        debug_assert_eq!(gs, ms_gs);
        let bytes = self.ame_group_read(ms_base, ms_gs);
        self.ame_group_write(md_base, gs, &bytes);
        self.ame_mark_dirty();
        Ok(())
    }

    pub(crate) fn ame_mmov_am(&mut self, acc: u32, ms: u32) -> Result<(), ()> {
        let acc_index = Self::check_acc_index(acc)?;
        let ms_index = Self::check_m_index(ms)?;
        let Some(mdesc) = parse_dtype(self.ame.md[ms_index]) else {
            self.ame_unsupported();
            return Ok(());
        };
        if self.ame.ad[acc_index] != self.ame.md[ms_index]
            || parse_dtype(self.ame.ad[acc_index]).is_none()
        {
            self.ame_unsupported();
            return Ok(());
        }
        let (ms_base, gs) = Self::group_geometry(ms, &mdesc)?;
        let bytes = self.ame_group_read(ms_base, gs);
        let len = bytes.len();
        self.ame.acc[..len].copy_from_slice(&bytes);
        self.ame_mark_dirty();
        Ok(())
    }

    pub(crate) fn ame_mmov_ma(&mut self, md: u32, acc: u32) -> Result<(), ()> {
        let md_index = Self::check_m_index(md)?;
        let acc_index = Self::check_acc_index(acc)?;
        let Some(mdesc) = parse_dtype(self.ame.md[md_index]) else {
            self.ame_unsupported();
            return Ok(());
        };
        if self.ame.ad[acc_index] != self.ame.md[md_index]
            || parse_dtype(self.ame.ad[acc_index]).is_none()
        {
            self.ame_unsupported();
            return Ok(());
        }
        let (md_base, gs) = Self::group_geometry(md, &mdesc)?;
        let len = gs * AME_MREG_BYTES;
        let bytes = self.ame.acc[..len].to_vec();
        self.ame_group_write(md_base, gs, &bytes);
        self.ame_mark_dirty();
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn ame_mmulacc2d(&mut self, acc: u32, ms1: u32, ms2: u32) -> Result<(), ()> {
        self.ame_mmulacc(acc, ms1, ms2, false, hostsimd::Backend::Scalar)
    }

    pub(crate) fn ame_mmulacc2d_simd(
        &mut self,
        acc: u32,
        ms1: u32,
        ms2: u32,
        simd: hostsimd::Backend,
    ) -> Result<(), ()> {
        self.ame_mmulacc(acc, ms1, ms2, false, simd)
    }

    pub(crate) fn ame_mmulacc_ew(&mut self, acc: u32, ms1: u32, ms2: u32) -> Result<(), ()> {
        self.ame_mmulacc(acc, ms1, ms2, true, hostsimd::Backend::Scalar)
    }

    fn ame_mmulacc(
        &mut self,
        acc: u32,
        ms1: u32,
        ms2: u32,
        elementwise: bool,
        simd: hostsimd::Backend,
    ) -> Result<(), ()> {
        enum Kind {
            Int { saturating: bool },
            Float { format: AmeFpFormat, rounding: u8 },
        }
        let acc_index = Self::check_acc_index(acc)?;
        let ms1_index = Self::check_m_index(ms1)?;
        let ms2_index = Self::check_m_index(ms2)?;
        let desc1 = self.ame.md[ms1_index];
        let desc2 = self.ame.md[ms2_index];
        let desc_a = self.ame.ad[acc_index];
        let (Some(d1), Some(d2), Some(da)) =
            (parse_dtype(desc1), parse_dtype(desc2), parse_dtype(desc_a))
        else {
            self.ame_unsupported();
            return Ok(());
        };
        if desc1 != desc2 {
            self.ame_unsupported();
            return Ok(());
        }
        debug_assert_eq!(d1, d2);
        let kind = match (d1, da) {
            (
                AmeDtype::Int {
                    bits: 8,
                    signed: true,
                    ..
                },
                AmeDtype::Int {
                    bits: 32,
                    signed: true,
                    saturating,
                },
            ) => Kind::Int { saturating },
            (
                AmeDtype::Float { format, .. },
                AmeDtype::Float {
                    format: AmeFpFormat::Fp32,
                    rounding,
                },
            ) => Kind::Float { format, rounding },
            _ => {
                self.ame_unsupported();
                return Ok(());
            }
        };
        let (a_base, a_gs) = Self::group_geometry(ms1, &d1)?;
        let (b_base, b_gs) = Self::group_geometry(ms2, &d2)?;
        let a = self.ame_group_read(a_base, a_gs);
        let b = self.ame_group_read(b_base, b_gs);
        match kind {
            Kind::Int { saturating } => {
                let mut c = [0i32; AME_NELEM];
                for (idx, slot) in c.iter_mut().enumerate() {
                    *slot = i32::from_le_bytes(
                        self.ame.acc[idx * 4..idx * 4 + 4]
                            .try_into()
                            .expect("4 bytes"),
                    );
                }
                let mut sat = false;
                if elementwise {
                    for idx in 0..AME_NELEM {
                        let av = i64::from(a[idx] as i8);
                        let bv = i64::from(b[idx] as i8);
                        let total = i64::from(c[idx]) + av * bv;
                        c[idx] = ame_int_apply(total, saturating, &mut sat);
                    }
                } else {
                    for i in 0..AME_N {
                        for j in 0..AME_N {
                            let idx = i * AME_N + j;
                            let mut total = i64::from(c[idx]);
                            for k in 0..AME_N {
                                let av = i64::from(a[i * AME_N + k] as i8);
                                let bv = i64::from(b[k * AME_N + j] as i8);
                                total += av * bv;
                            }
                            c[idx] = ame_int_apply(total, saturating, &mut sat);
                        }
                    }
                }
                if sat {
                    self.ame.amexsat = true;
                }
                for (idx, value) in c.iter().enumerate() {
                    self.ame.acc[idx * 4..idx * 4 + 4].copy_from_slice(&value.to_le_bytes());
                }
            }
            Kind::Float { format, rounding } => {
                // Derived L2 host-SIMD fast path: bounded FP32 RNE 16x16 tile FMA.
                // Disabled (scalar backend) or non-FMA hosts keep the canonical
                // soft-float loop below; value bits and sticky flags match it.
                if matches!(format, AmeFpFormat::Fp32)
                    && rounding == isa::fp::RM_RNE
                    && !elementwise
                    && !simd.is_scalar()
                {
                    let mut host_flags = 0u8;
                    if hostsimd::f32_mmulacc_16x16(&a, &b, &mut self.ame.acc, &mut host_flags, simd)
                    {
                        self.ame.amefflags |= host_flags & AME_FFLAGS_MASK;
                        self.ame_mark_dirty();
                        return Ok(());
                    }
                }
                let read_elem = |buf: &[u8], idx: usize| -> u32 {
                    match format {
                        AmeFpFormat::Fp32 => {
                            let off = idx * 4;
                            u32::from_le_bytes(buf[off..off + 4].try_into().unwrap())
                        }
                        AmeFpFormat::Bf16 => {
                            let off = idx * 2;
                            bf16_to_f32(u16::from_le_bytes(buf[off..off + 2].try_into().unwrap()))
                        }
                        AmeFpFormat::Fp16 => {
                            let off = idx * 2;
                            f16_to_f32(u16::from_le_bytes(buf[off..off + 2].try_into().unwrap()))
                        }
                    }
                };
                let mut c = [0u32; AME_NELEM];
                for (idx, slot) in c.iter_mut().enumerate() {
                    *slot = u32::from_le_bytes(
                        self.ame.acc[idx * 4..idx * 4 + 4]
                            .try_into()
                            .expect("4 bytes"),
                    );
                }
                let mut flags = 0u8;
                if elementwise {
                    for (idx, slot) in c.iter_mut().enumerate() {
                        let r = isa::fp::fma_f32(
                            read_elem(&a, idx),
                            read_elem(&b, idx),
                            *slot,
                            rounding,
                        );
                        flags |= r.flags;
                        *slot = r.value;
                    }
                } else {
                    for i in 0..AME_N {
                        for j in 0..AME_N {
                            let idx = i * AME_N + j;
                            let mut value = c[idx];
                            for k in 0..AME_N {
                                let r = isa::fp::fma_f32(
                                    read_elem(&a, i * AME_N + k),
                                    read_elem(&b, k * AME_N + j),
                                    value,
                                    rounding,
                                );
                                flags |= r.flags;
                                value = r.value;
                            }
                            c[idx] = value;
                        }
                    }
                }
                self.ame.amefflags |= flags & AME_FFLAGS_MASK;
                for (idx, value) in c.iter().enumerate() {
                    self.ame.acc[idx * 4..idx * 4 + 4].copy_from_slice(&value.to_le_bytes());
                }
            }
        }
        self.ame_mark_dirty();
        Ok(())
    }

    /// Validate a typed square base for memory ops (UN for unsupported dtype, Illegal for
    /// group alignment/span). Returns `(elem_bytes, group_size)` or `None` when unsupported.
    pub(crate) fn ame_mem_type(&mut self, md: u32) -> Result<Option<(usize, usize)>, ()> {
        let index = Self::check_m_index(md)?;
        let Some(dtype) = parse_dtype(self.ame.md[index]) else {
            self.ame_unsupported();
            return Ok(None);
        };
        let (_base, gs) = Self::group_geometry(md, &dtype)?;
        Ok(Some((elem_bytes(&dtype), gs)))
    }

    pub(crate) fn ame_whole_reg(&self, index: u32) -> Result<&[u8; AME_MREG_BYTES], ()> {
        let i = Self::check_m_index(index)?;
        Ok(&self.ame.m[i])
    }

    pub(crate) fn ame_whole_reg_write(&mut self, index: u32, bytes: &[u8]) -> Result<(), ()> {
        let i = Self::check_m_index(index)?;
        self.ame.m[i].copy_from_slice(bytes);
        self.ame_mark_dirty();
        Ok(())
    }

    pub(crate) fn ame_mem_read(&self, md: u32, gs: usize) -> Result<Vec<u8>, ()> {
        let index = Self::check_m_index(md)?;
        Ok(self.ame_group_read(index, gs))
    }

    pub(crate) fn ame_mem_write(&mut self, md: u32, gs: usize, bytes: &[u8]) -> Result<(), ()> {
        let index = Self::check_m_index(md)?;
        self.ame_group_write(index, gs, bytes);
        self.ame_mark_dirty();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{State, StateError};
    use isa::{CsrAddr, Profile};

    const INT8: u32 = 0x4000_0008;
    const INT32: u32 = 0x4000_0020;

    fn ame_profile() -> Profile {
        Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_ame()
    }

    fn owned_state() -> State {
        let mut state = State::new(0, ame_profile());
        state
            .csr_write(CsrAddr(isa::csr::MSTATUS.bits()), 1 << MSTATUS_MS_SHIFT)
            .expect("enable MS");
        state.ame_acquire(0);
        assert!(state.ame_owned());
        state
    }

    #[test]
    fn ownership_csr_rules_and_ms_transitions() {
        let mut state = State::new(0, ame_profile());
        assert!(!state.ame_ms_enabled());
        assert!(state.csr_read(CsrAddr(isa::csr::AMENLEN.bits())).is_err());
        state
            .csr_write(CsrAddr(isa::csr::MSTATUS.bits()), 1 << MSTATUS_MS_SHIFT)
            .unwrap();
        assert!(state.ame_ms_enabled());
        assert_eq!(
            state.csr_read(CsrAddr(isa::csr::AMENLEN.bits())).unwrap(),
            16
        );
        assert_eq!(
            state.csr_read(CsrAddr(isa::csr::AMEUDSZ.bits())).unwrap(),
            8
        );
        assert_eq!(state.csr_read(CsrAddr(isa::csr::AMEOWN.bits())).unwrap(), 0);
        // Capability/own CSRs are readable without ownership; writable context CSRs are not.
        assert!(state.csr_read(CsrAddr(isa::csr::AMESTYPE.bits())).is_err());
        assert!(
            state
                .csr_write(CsrAddr(isa::csr::AMESTYPE.bits()), u64::from(INT8))
                .is_err()
        );
        assert!(
            state
                .csr_write(CsrAddr(isa::csr::AMEOWN.bits()), 0)
                .is_err()
        );

        // Invalid descriptor returns BAD_DESC and leaves ownership/MS untouched.
        let bad = state.ame_acquire(0x40);
        assert_eq!(bad, 0x04 << 1);
        assert!(!state.ame_owned());
        assert_eq!(state.ame_acquire(0), 1);
        assert_eq!(state.ame_ms(), 1);
        assert_eq!(state.csr_read(CsrAddr(isa::csr::AMEOWN.bits())).unwrap(), 1);
        // Already owned: GRANTED without resetting state or MS.
        state.ame_msettyp(0, INT8).unwrap();
        assert_eq!(state.ame_ms(), 3);
        assert_eq!(state.ame_acquire(0), 1);
        assert_eq!(state.ame_mgettyp(0).unwrap(), u64::from(INT8));

        state
            .csr_write(CsrAddr(isa::csr::AMESTYPE.bits()), u64::from(INT8))
            .unwrap();
        assert_eq!(
            state.csr_read(CsrAddr(isa::csr::AMESTYPE.bits())).unwrap(),
            u64::from(INT8)
        );
        assert_eq!(
            state.csr_read(CsrAddr(isa::csr::MSTATUS.bits())).unwrap() & (1 << 63),
            1 << 63,
            "Dirty MS sets mstatus.SD"
        );
        assert_eq!(
            state.csr_read(CsrAddr(isa::csr::SSTATUS.bits())).unwrap()
                & (MSTATUS_MS_MASK | (1 << 63)),
            (3 << MSTATUS_MS_SHIFT) | (1 << 63)
        );
        // Setting MS to Off while owning the backend is illegal and changes nothing.
        assert!(
            state
                .csr_write(CsrAddr(isa::csr::MSTATUS.bits()), 0)
                .is_err()
        );
        assert!(state.ame_owned());

        state
            .csr_write(CsrAddr(isa::csr::AMESTATUS.bits()), 1)
            .unwrap();
        assert_eq!(state.ame_acquire(1), 1); // BOUNDED_WAIT SHORT is valid
        state.ame_release();
        assert!(!state.ame_owned());
        assert_eq!(state.ame_ms(), 1);
        assert_eq!(state.ame_mgettyp(0).unwrap(), 0);
        assert!(state.csr_read(CsrAddr(isa::csr::AMESTYPE.bits())).is_err());
        assert_eq!(state.ame_acquire(0), 1);
        assert_eq!(state.ame_mgettyp(0).unwrap(), 0);
    }

    #[test]
    fn datatype_registers_and_unsupported_status() {
        let mut state = owned_state();
        assert_eq!(state.ame_msettyp(0, INT8), Ok(()));
        assert_eq!(state.ame_mgettyp(0).unwrap(), u64::from(INT8));
        assert_eq!(state.ame_msettyp(2, INT32), Err(())); // group alignment
        assert_eq!(state.ame_msettyp(4, INT32), Ok(()));
        assert_eq!(state.ame_mgettyp(16), Err(()));
        assert_eq!(state.ame_asettyp(1, INT32), Err(())); // only acc0 exists
        assert_eq!(state.ame_asettyp(0, INT32), Ok(()));
        assert_eq!(state.ame_agettyp(0).unwrap(), u64::from(INT32));
        assert_eq!(state.ame_mgettyp(1).unwrap(), 0);

        // Unsupported FP16 descriptor: UN set, register unchanged.
        assert_eq!(state.ame_msettyp(1, 0x4000_0010), Ok(()));
        assert_eq!(state.ame_mgettyp(1).unwrap(), 0);
        assert_eq!(state.ame.amestatus & AME_STATUS_UN, AME_STATUS_UN);
        state
            .csr_write(CsrAddr(isa::csr::AMESTATUS.bits()), 0)
            .unwrap();
        assert_eq!(state.ame.amestatus & AME_STATUS_UN, 0);
        // Misaligned destination is illegal once a valid descriptor exists.
        state.ame.md[2] = INT32;
        assert_eq!(state.ame_mzero_m(2), Err(()));
    }

    #[test]
    fn mmulacc_mov_zero_and_group_layout() {
        let mut state = owned_state();
        state.ame_asettyp(0, INT32).unwrap();
        state.ame_msettyp(0, INT8).unwrap();
        state.ame_msettyp(1, INT8).unwrap();
        state.ame_msettyp(4, INT32).unwrap();
        let a = [1u8; AME_NELEM];
        let b = [2u8; AME_NELEM];
        state.ame_group_write(0, 1, &a);
        state.ame_group_write(1, 1, &b);
        state.ame_mzero_acc(0).unwrap();
        assert!(state.ame.acc.iter().all(|b| *b == 0));
        state.ame_mmulacc2d(0, 0, 1).unwrap();
        let value = i32::from_le_bytes(state.ame.acc[0..4].try_into().unwrap());
        assert_eq!(value, 32);
        let last = i32::from_le_bytes(
            state.ame.acc[(AME_NELEM - 1) * 4..AME_NELEM * 4]
                .try_into()
                .unwrap(),
        );
        assert_eq!(last, 32);

        state.ame_mmov_ma(4, 0).unwrap();
        let group = state.ame_group_read(4, 4);
        assert_eq!(group.len(), 1024);
        assert_eq!(i32::from_le_bytes(group[0..4].try_into().unwrap()), 32);
        assert_eq!(
            i32::from_le_bytes(group[1020..1024].try_into().unwrap()),
            32
        );
        state.ame_mzero_m(4).unwrap();
        assert!(state.ame_group_read(4, 4).iter().all(|b| *b == 0));

        state.ame_msettyp(8, INT32).unwrap();
        state.ame_mmov_mm(8, 4).unwrap();
        assert!(state.ame_group_read(8, 4).iter().all(|b| *b == 0));
        state.ame_mmov_am(0, 8).unwrap();
        assert!(state.ame.acc.iter().all(|b| *b == 0));
        // Mismatched datatypes set UN and leave destinations untouched.
        state.ame_msettyp(12, INT8).unwrap();
        state.ame_mmov_mm(12, 4).unwrap();
        assert_eq!(state.ame.amestatus & AME_STATUS_UN, AME_STATUS_UN);
        assert_eq!(state.ame_mgettyp(12).unwrap(), u64::from(INT8));
    }

    #[test]
    fn checkpoint_roundtrip_and_fail_closed_validation() {
        let mut state = owned_state();
        state.ame_asettyp(0, INT32).unwrap();
        state.ame_msettyp(0, INT8).unwrap();
        state.ame_msettyp(4, INT32).unwrap();
        state.ame_group_write(0, 1, &[7u8; AME_NELEM]);
        state.ame_mzero_acc(0).unwrap();
        state.ame_mmov_ma(4, 0).unwrap();
        state.ame.amestatus = AME_STATUS_UN;
        state.ame.amefflags = 0x05;
        state.ame.amexsat = true;

        let mut payload = Vec::new();
        state.encode_checkpoint(&mut payload);
        let base_profile = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        let mut base_payload = Vec::new();
        State::new(0, base_profile).encode_checkpoint(&mut base_payload);
        assert_eq!(payload.len(), base_payload.len() + 5196);

        let profile = ame_profile();
        let restored = State::decode_checkpoint(&payload, profile, 0).unwrap();
        assert_eq!(restored.ame, state.ame);
        assert_eq!(restored.mstatus, state.mstatus);
        assert_eq!(restored, state);

        let owned_offset = payload.len() - 8;
        let fflags_offset = payload.len() - 3;
        let xsat_offset = payload.len() - 2;
        let status_offset = payload.len() - 1;
        for (offset, value, name) in [
            (owned_offset, 2u8, "owned"),
            (fflags_offset, 0x20, "amefflags"),
            (xsat_offset, 2, "amexsat"),
            (status_offset, 2, "amestatus"),
        ] {
            let mut bad = payload.clone();
            bad[offset] = value;
            assert_eq!(
                State::decode_checkpoint(&bad, profile, 0),
                Err(StateError::InvalidAmeState(name))
            );
        }
        let mut truncated = payload.clone();
        truncated.pop();
        assert!(State::decode_checkpoint(&truncated, profile, 0).is_err());
        let mut extra = payload.clone();
        extra.push(0);
        assert_eq!(
            State::decode_checkpoint(&extra, profile, 0),
            Err(StateError::TrailingBytes)
        );
        assert!(State::decode_checkpoint(&payload, base_profile, 0).is_err());
        assert!(State::decode_checkpoint(&base_payload, profile, 0).is_err());
    }

    #[test]
    fn frozen_profile_rejects_ame_state_bits() {
        let mut base = State::new(0, Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs());
        base.mstatus |= MSTATUS_MS_MASK;
        let mut payload = Vec::new();
        base.encode_checkpoint(&mut payload);
        assert_eq!(
            State::decode_checkpoint(
                &payload,
                Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs(),
                0
            ),
            Err(StateError::ProfileMismatch)
        );
    }

    const F16: u32 = 0x1430_0110;
    const BF16: u32 = 0x2030_0110;
    const FP32: u32 = 0x2030_0120;

    #[test]
    fn fp_subset_and_elementwise_pilot() {
        // Integer elementwise: 3 * 4 per element.
        let mut state = owned_state();
        state.ame_asettyp(0, INT32).unwrap();
        state.ame_msettyp(0, INT8).unwrap();
        state.ame_msettyp(1, INT8).unwrap();
        state.ame_group_write(0, 1, &[3u8; AME_NELEM]);
        state.ame_group_write(1, 1, &[4u8; AME_NELEM]);
        state.ame_mzero_acc(0).unwrap();
        state.ame_mmulacc_ew(0, 0, 1).unwrap();
        assert_eq!(
            i32::from_le_bytes(state.ame.acc[0..4].try_into().unwrap()),
            12
        );
        assert_eq!(
            i32::from_le_bytes(
                state.ame.acc[(AME_NELEM - 1) * 4..AME_NELEM * 4]
                    .try_into()
                    .unwrap()
            ),
            12
        );

        // FP32: all ones, 16*16 inner product = 16.0.
        let mut fp = owned_state();
        fp.ame_asettyp(0, FP32).unwrap();
        fp.ame_msettyp(0, FP32).unwrap();
        fp.ame_msettyp(4, FP32).unwrap();
        let one32: Vec<u8> = (0..AME_NELEM)
            .flat_map(|_| 1.0f32.to_bits().to_le_bytes())
            .collect();
        fp.ame_group_write(0, 4, &one32);
        fp.ame_group_write(4, 4, &one32);
        fp.ame_mzero_acc(0).unwrap();
        fp.ame_mmulacc2d(0, 0, 4).unwrap();
        assert_eq!(
            f32::from_bits(u32::from_le_bytes(fp.ame.acc[0..4].try_into().unwrap())),
            16.0
        );
        // FP32 elementwise: 2.0 * 3.0 = 6.0 per element.
        let two32: Vec<u8> = (0..AME_NELEM)
            .flat_map(|_| 2.0f32.to_bits().to_le_bytes())
            .collect();
        let three32: Vec<u8> = (0..AME_NELEM)
            .flat_map(|_| 3.0f32.to_bits().to_le_bytes())
            .collect();
        fp.ame_group_write(0, 4, &two32);
        fp.ame_group_write(4, 4, &three32);
        fp.ame_mzero_acc(0).unwrap();
        fp.ame_mmulacc_ew(0, 0, 4).unwrap();
        assert_eq!(
            f32::from_bits(u32::from_le_bytes(fp.ame.acc[0..4].try_into().unwrap())),
            6.0
        );

        // BF16: all ones -> 16.0 in FP32 accumulator.
        let mut bf = owned_state();
        bf.ame_asettyp(0, FP32).unwrap();
        bf.ame_msettyp(0, BF16).unwrap();
        bf.ame_msettyp(2, BF16).unwrap();
        let one_bf16: Vec<u8> = (0..AME_NELEM)
            .flat_map(|_| 0x3f80u16.to_le_bytes())
            .collect();
        bf.ame_group_write(0, 2, &one_bf16);
        bf.ame_group_write(2, 2, &one_bf16);
        bf.ame_mzero_acc(0).unwrap();
        bf.ame_mmulacc2d(0, 0, 2).unwrap();
        assert_eq!(
            f32::from_bits(u32::from_le_bytes(bf.ame.acc[0..4].try_into().unwrap())),
            16.0
        );

        // FP16: all 1.5 -> 16 * 2.25 = 36.0 in FP32 accumulator.
        let mut f16 = owned_state();
        f16.ame_asettyp(0, FP32).unwrap();
        f16.ame_msettyp(0, F16).unwrap();
        f16.ame_msettyp(2, F16).unwrap();
        let one_f16: Vec<u8> = (0..AME_NELEM)
            .flat_map(|_| 0x3e00u16.to_le_bytes())
            .collect();
        f16.ame_group_write(0, 2, &one_f16);
        f16.ame_group_write(2, 2, &one_f16);
        f16.ame_mzero_acc(0).unwrap();
        f16.ame_mmulacc2d(0, 0, 2).unwrap();
        assert_eq!(
            f32::from_bits(u32::from_le_bytes(f16.ame.acc[0..4].try_into().unwrap())),
            36.0
        );
        assert_eq!(f16_to_f32(0x3c00), 1.0f32.to_bits());
        assert_eq!(f16_to_f32(0xbc00), (-1.0f32).to_bits());
        assert_eq!(bf16_to_f32(0x3f80), 1.0f32.to_bits());
        assert_eq!(
            parse_dtype(F16).unwrap(),
            AmeDtype::Float {
                format: AmeFpFormat::Fp16,
                rounding: 0
            }
        );
        assert_eq!(
            parse_dtype(BF16).unwrap(),
            AmeDtype::Float {
                format: AmeFpFormat::Bf16,
                rounding: 0
            }
        );
        assert_eq!(
            parse_dtype(FP32).unwrap(),
            AmeDtype::Float {
                format: AmeFpFormat::Fp32,
                rounding: 0
            }
        );
        // FP source with an integer accumulator is unsupported and sets UN.
        let mut bad = owned_state();
        bad.ame_asettyp(0, INT32).unwrap();
        bad.ame_msettyp(0, F16).unwrap();
        bad.ame_msettyp(2, F16).unwrap();
        bad.ame_mmulacc2d(0, 0, 2).unwrap();
        assert_eq!(bad.ame.amestatus & AME_STATUS_UN, AME_STATUS_UN);
    }

    #[test]
    fn fp32_mmulacc_host_simd_matches_scalar() {
        let one32 = |seed: f32| -> Vec<u8> {
            (0..AME_NELEM)
                .flat_map(|i| {
                    let v = ((i as f32 * 0.017 + seed) % 1.75) - 0.875;
                    v.to_bits().to_le_bytes()
                })
                .collect()
        };
        let mut base = owned_state();
        base.ame_asettyp(0, FP32).unwrap();
        base.ame_msettyp(0, FP32).unwrap();
        base.ame_msettyp(4, FP32).unwrap();
        base.ame_group_write(0, 4, &one32(0.125));
        base.ame_group_write(4, 4, &one32(0.375));
        base.ame_mzero_acc(0).unwrap();
        let mut scalar = base.clone();
        scalar.ame_mmulacc2d(0, 0, 4).unwrap();
        let backend = hostsimd::Backend::Avx2;
        if !backend.is_available() || !std::arch::is_x86_feature_detected!("fma") {
            return;
        }
        let mut fast = base;
        fast.ame_mmulacc2d_simd(0, 0, 4, backend).unwrap();
        assert_eq!(fast.ame.acc, scalar.ame.acc);
        assert_eq!(fast.ame.amefflags, scalar.ame.amefflags);
        assert_eq!(fast.mstatus, scalar.mstatus);
    }
}
