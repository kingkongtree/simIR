// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! AME (Ztt) v0.6 opt-in pilot execution (ADR 0069).

use isa::{Instruction, Op, Reg};

use crate::Hart;
use crate::ame::AME_NELEM;
use crate::bus::Bus;
use crate::exec::Exec;
use crate::observe::Observation;
use crate::trap::{Trap, TrapCause};

fn reg_idx(r: Option<Reg>) -> u32 {
    r.map(|reg| reg.bits()).unwrap_or(0)
}

impl Hart {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_ame(
        &mut self,
        ins: &Instruction,
        pc: u64,
        next: u64,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Exec {
        let illegal = || {
            Exec::Trap(Trap::new(
                TrapCause::IllegalInstruction,
                u64::from(ins.raw.bits),
                pc,
            ))
        };
        if !self.state.ame_ms_enabled() {
            return illegal();
        }
        let is_management = matches!(ins.op, Op::AmeAcquire | Op::AmeRelease);
        if !is_management && !self.state.ame_owned() {
            return illegal();
        }
        let rd_idx = reg_idx(ins.rd);
        let rs1_idx = reg_idx(ins.rs1);
        let rs2_idx = reg_idx(ins.rs2);
        let rd = ins.rd.unwrap_or(Reg::ZERO);
        let rs1 = ins.rs1.unwrap_or(Reg::ZERO);
        let result: Result<Option<u64>, ()> = match ins.op {
            Op::AmeAcquire => {
                let descriptor = self.state.read_x(rs1);
                Ok(Some(self.state.ame_acquire(descriptor)))
            }
            Op::AmeRelease => {
                self.state.ame_release();
                Ok(None)
            }
            Op::Agettyp => self.state.ame_agettyp(rs1_idx).map(Some),
            Op::Mgettyp => self.state.ame_mgettyp(rs1_idx).map(Some),
            Op::Asettyp => {
                let value = self.state.read_x(rs1);
                self.state.ame_asettyp(rd_idx, value as u32).map(|_| None)
            }
            Op::Msettyp => {
                let value = self.state.read_x(rs1);
                self.state.ame_msettyp(rd_idx, value as u32).map(|_| None)
            }
            Op::MzeroAcc => self.state.ame_mzero_acc(rd_idx).map(|_| None),
            Op::MzeroM => self.state.ame_mzero_m(rd_idx).map(|_| None),
            Op::MmovMM => self.state.ame_mmov_mm(rd_idx, rs1_idx).map(|_| None),
            Op::MmovAM => self.state.ame_mmov_am(rd_idx, rs1_idx).map(|_| None),
            Op::MmovMA => self.state.ame_mmov_ma(rd_idx, rs1_idx).map(|_| None),
            Op::Mmulacc2d => self
                .state
                .ame_mmulacc2d_simd(rd_idx, rs1_idx, rs2_idx, self.simd)
                .map(|_| None),
            Op::MmulaccEw => self
                .state
                .ame_mmulacc_ew(rd_idx, rs1_idx, rs2_idx)
                .map(|_| None),
            Op::Mls1r => {
                let base = self.state.read_x(rs1);
                match self.ame_load_bytes(base, 1, 256, pc, bus, obs) {
                    Ok(bytes) => self.state.ame_whole_reg_write(rd_idx, &bytes).map(|_| None),
                    Err(trap) => return Exec::Trap(trap),
                }
            }
            Op::Mss1r => {
                let base = self.state.read_x(rs1);
                let bytes = match self.state.ame_whole_reg(rd_idx) {
                    Ok(bytes) => *bytes,
                    Err(()) => return illegal(),
                };
                match self.ame_store_bytes(base, 1, &bytes, pc, bus, obs) {
                    Ok(()) => Ok(None),
                    Err(trap) => return Exec::Trap(trap),
                }
            }
            Op::MlsRm | Op::MlsCm => {
                let base = self.state.read_x(rs1);
                let info = match self.state.ame_mem_type(rd_idx) {
                    Ok(info) => info,
                    Err(()) => return illegal(),
                };
                let Some((elem_bytes, gs)) = info else {
                    return Exec::Next(next);
                };
                let total = AME_NELEM * elem_bytes;
                let layout = match self.ame_load_bytes(base, elem_bytes, total, pc, bus, obs) {
                    Ok(bytes) => bytes,
                    Err(trap) => return Exec::Trap(trap),
                };
                let row_major = if matches!(ins.op, Op::MlsCm) {
                    self.ame_cm_to_rm(&layout, elem_bytes)
                } else {
                    layout
                };
                self.state
                    .ame_mem_write(rd_idx, gs, &row_major)
                    .map(|_| None)
            }
            Op::MssRm | Op::MssCm => {
                let base = self.state.read_x(rs1);
                let info = match self.state.ame_mem_type(rd_idx) {
                    Ok(info) => info,
                    Err(()) => return illegal(),
                };
                let Some((elem_bytes, gs)) = info else {
                    return Exec::Next(next);
                };
                let row_major = match self.state.ame_mem_read(rd_idx, gs) {
                    Ok(bytes) => bytes,
                    Err(()) => return illegal(),
                };
                let layout = if matches!(ins.op, Op::MssCm) {
                    self.ame_rm_to_cm(&row_major, elem_bytes)
                } else {
                    row_major
                };
                match self.ame_store_bytes(base, elem_bytes, &layout, pc, bus, obs) {
                    Ok(()) => Ok(None),
                    Err(trap) => return Exec::Trap(trap),
                }
            }
            _ => return illegal(),
        };
        match result {
            Ok(Some(value)) => {
                self.state.write_x(rd, value);
                Exec::Next(next)
            }
            Ok(None) => Exec::Next(next),
            Err(()) => illegal(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn ame_load_bytes(
        &mut self,
        base: u64,
        elem_bytes: usize,
        total_bytes: usize,
        pc: u64,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Result<Vec<u8>, Trap> {
        if !base.is_multiple_of(elem_bytes as u64) {
            return Err(Trap::new(TrapCause::LoadMisaligned, base, pc));
        }
        let mut bytes = vec![0u8; total_bytes];
        for (offset, slot) in bytes.iter_mut().enumerate() {
            let va = base.wrapping_add(offset as u64);
            let value = self.read_data(va, 1, pc, bus, obs)?;
            *slot = value as u8;
        }
        Ok(bytes)
    }

    fn ame_store_bytes(
        &mut self,
        base: u64,
        elem_bytes: usize,
        bytes: &[u8],
        pc: u64,
        bus: &mut impl Bus,
        obs: &mut Observation<'_>,
    ) -> Result<(), Trap> {
        if !base.is_multiple_of(elem_bytes as u64) {
            return Err(Trap::new(TrapCause::StoreMisaligned, base, pc));
        }
        for (offset, value) in bytes.iter().enumerate() {
            let va = base.wrapping_add(offset as u64);
            self.write_data(va, 1, u64::from(*value), pc, bus, obs)?;
        }
        Ok(())
    }

    fn ame_cm_to_rm(&self, cm: &[u8], elem_bytes: usize) -> Vec<u8> {
        let mut out = vec![0u8; cm.len()];
        for i in 0..16 {
            for j in 0..16 {
                let src = (j * 16 + i) * elem_bytes;
                let dst = (i * 16 + j) * elem_bytes;
                out[dst..dst + elem_bytes].copy_from_slice(&cm[src..src + elem_bytes]);
            }
        }
        out
    }

    fn ame_rm_to_cm(&self, rm: &[u8], elem_bytes: usize) -> Vec<u8> {
        let mut out = vec![0u8; rm.len()];
        for i in 0..16 {
            for j in 0..16 {
                let src = (i * 16 + j) * elem_bytes;
                let dst = (j * 16 + i) * elem_bytes;
                out[dst..dst + elem_bytes].copy_from_slice(&rm[src..src + elem_bytes]);
            }
        }
        out
    }
}
