// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Minimal RISC-V IOMMU 1.0 host-bridge subset (ADR 0054).
//!
//! The model mirrors QEMU 11.1.3 `riscv-iommu-device` for the included subset: the
//! 4 KiB register file (CAP, FCTL, DDTP with OFF/BARE/1LVL/2LVL/3LVL and 32-byte base
//! device contexts, CQ/FQ/PQ queues, IPSR/ICVEC, and the translation-request debug
//! registers), Sv39 S-stage translation for untagged requests, QEMU-compatible command
//! and fault encodings, and wire-signaled interrupt pulses toward the APLIC. PASID/PDT,
//! ATS/PRI, MSI remapping/MRIF, HPM counters, G-stage/nested translation, NAPOT, PBMT,
//! and hardware A/D updates are excluded by the ADR. Table and queue accesses target
//! board RAM only and fail closed elsewhere.

use fabric::{FabricError, RamStore};

use crate::codec::{DeviceStateError, StateDecoder, put_u8, put_u32, put_u64};

/// QEMU virt `iommu-sys=on` base address (`VIRT_IOMMU_SYS`).
pub const IOMMU_VIRT_BASE: u64 = 0x0301_0000;
/// QEMU virt IOMMU register window size.
pub const IOMMU_VIRT_SIZE: u64 = 0x1000;
/// QEMU virt IOMMU wired interrupt base (APLIC_S sources 0x24..=0x27).
pub const IOMMU_VIRT_IRQ_BASE: u32 = 36;

const REG_BYTES: usize = 0x300;

const REG_CAP: usize = 0x000;
const REG_FCTL: usize = 0x008;
const REG_DDTP: usize = 0x010;
const REG_CQB: usize = 0x018;
const REG_CQH: usize = 0x020;
const REG_CQT: usize = 0x024;
const REG_FQB: usize = 0x028;
const REG_FQH: usize = 0x030;
const REG_FQT: usize = 0x034;
const REG_PQB: usize = 0x038;
const REG_PQH: usize = 0x040;
const REG_PQT: usize = 0x044;
const REG_CQCSR: usize = 0x048;
const REG_FQCSR: usize = 0x04c;
const REG_PQCSR: usize = 0x050;
const REG_IPSR: usize = 0x054;
const REG_TR_REQ_IOVA: usize = 0x258;
const REG_TR_REQ_CTL: usize = 0x260;
const REG_TR_RESPONSE: usize = 0x268;
const REG_ICVEC: usize = 0x2f8;

const CAP_VERSION: u64 = 0x10;
const CAP_SV39: u64 = 1 << 9;
const CAP_IGS_WSI: u64 = 1 << 28;
const CAP_DBG: u64 = 1 << 31;
const CAP_PAS: u64 = 56;

/// Capability value reported by this subset (the ADR fixes every excluded bit at zero).
pub const IOMMU_CAP_VALUE: u64 = CAP_VERSION | CAP_SV39 | CAP_IGS_WSI | CAP_DBG | (CAP_PAS << 32);

const FCTL_WSI: u32 = 1 << 1;

const DDTP_MODE_MASK: u64 = 0xf;
const DDTP_BUSY: u32 = 1 << 4;
const PPN_MASK: u64 = 0x003f_ffff_ffff_fc00;

const QUEUE_LOG2SZ_MASK: u64 = 0x1f;
const QUEUE_PPN_MASK: u64 = PPN_MASK;
const MAX_QUEUE_LOG2SZ: u32 = 12;
const MAX_QUEUE_MASK: u32 = (2u32 << MAX_QUEUE_LOG2SZ) - 1;

const QUEUE_ENABLE: u32 = 1 << 0;
const QUEUE_INTR_ENABLE: u32 = 1 << 1;
const QUEUE_MEM_FAULT: u32 = 1 << 8;
const QUEUE_OVERFLOW: u32 = 1 << 9;
const QUEUE_ACTIVE: u32 = 1 << 16;
const QUEUE_BUSY: u32 = 1 << 17;
const CQCSR_CMD_TO: u32 = 1 << 9;
const CQCSR_CMD_ILL: u32 = 1 << 10;
const CQCSR_FENCE_W_IP: u32 = 1 << 11;

const IPSR_CIP: u32 = 1 << 0;
const IPSR_FIP: u32 = 1 << 1;
const IPSR_PMIP: u32 = 1 << 2;
const IPSR_PIP: u32 = 1 << 3;

const INTR_CQ: usize = 0;
const INTR_FQ: usize = 1;

const ICVEC_AVAIL: u64 = 0x3333;

const TR_REQ_CTL_GO_BUSY: u64 = 1 << 0;
const TR_REQ_CTL_NW: u64 = 1 << 3;
const TR_RESPONSE_FAULT: u64 = 1 << 0;

/// QEMU `IOMMUAccessFlags` values used for translation requests.
pub const IOMMU_RO: u32 = 1;
pub const IOMMU_WO: u32 = 2;
pub const IOMMU_RW: u32 = 3;

const FQ_CAUSE_RD_FAULT: u32 = 5;
const FQ_CAUSE_WR_FAULT: u32 = 7;
const FQ_CAUSE_RD_FAULT_S: u32 = 13;
const FQ_CAUSE_WR_FAULT_S: u32 = 15;
const FQ_CAUSE_DMA_DISABLED: u32 = 256;
const FQ_CAUSE_DDT_LOAD_FAULT: u32 = 257;
const FQ_CAUSE_DDT_INVALID: u32 = 258;
const FQ_CAUSE_DDT_MISCONFIGURED: u32 = 259;
const FQ_CAUSE_TTYPE_BLOCKED: u32 = 260;
const FQ_CAUSE_INTERNAL_DP_ERROR: u32 = 272;
const FQ_CAUSE_MSI_WR_FAULT: u32 = 273;

const FQ_TTYPE_UADDR_RD: u32 = 2;
const FQ_TTYPE_UADDR_WR: u32 = 3;

const PTE_V: u64 = 0x1;
const PTE_R: u64 = 0x2;
const PTE_W: u64 = 0x4;
const PTE_X: u64 = 0x8;
const PTE_U: u64 = 0x10;
const PTE_A: u64 = 0x40;
const PTE_D: u64 = 0x80;
/// QEMU `PTE_RESERVED(false)` plus the excluded N (Svnapot) attribute bit.
const PTE_RESERVED: u64 = 0x9fc0_0000_0000_0000;

const DC_TC_V: u64 = 1 << 0;
const DC_TC_EN_ATS: u64 = 1 << 1;
const DC_TC_EN_PRI: u64 = 1 << 2;
const DC_TC_T2GPA: u64 = 1 << 3;
const DC_TC_DTF: u64 = 1 << 4;
const DC_TC_PDTV: u64 = 1 << 5;
const DC_TC_PRPR: u64 = 1 << 6;
const DC_TC_GADE: u64 = 1 << 7;
const DC_TC_SADE: u64 = 1 << 8;
const DC_TC_DPE: u64 = 1 << 9;
const DC_TC_SBE: u64 = 1 << 10;
const DC_TC_SXL: u64 = 1 << 11;
const DC_TC_RESERVED: u64 = 0xffff_ffff_00ff_f000;

const CMD_OPCODE_MASK: u64 = 0x7f;
const CMD_FUNC_SHIFT: u32 = 7;
const CMD_IOTINVAL: u64 = 1;
const CMD_IOFENCE: u64 = 2;
const CMD_IODIR: u64 = 3;
const CMD_ATS: u64 = 4;
const CMD_FUNC_IOTINVAL_GVMA: u64 = 1;
const CMD_FUNC_IODIR_PDT: u64 = 1;
const CMD_FUNC_ATS_PRGR: u64 = 1;
const CMD_IOFENCE_AV: u64 = 1 << 10;
const CMD_IOFENCE_RESERVED: u64 = 0x0000_0000_ffff_c000;
const CMD_IOTINVAL_PSCV: u64 = 1 << 32;
const CMD_IODIR_DV: u64 = 1 << 33;

const MAX_PENDING_PULSES: usize = 64;

/// Typed platform IOMMU geometry bound into the board identity and DTB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IommuSpec {
    pub base: u64,
    pub size: u64,
    pub irq_base: u32,
}

impl IommuSpec {
    /// QEMU 11.1.3 virt `iommu-sys=on` geometry: `0x0301_0000`/`0x1000`, APLIC_S 36..=39.
    pub const fn virt_default() -> Self {
        Self {
            base: IOMMU_VIRT_BASE,
            size: IOMMU_VIRT_SIZE,
            irq_base: IOMMU_VIRT_IRQ_BASE,
        }
    }
}

/// Result of a successful translation for one IOVA.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Translation {
    /// Translated address including the low offset bits of the IOVA.
    pub addr: u64,
    /// Page mask of the mapping (4 KiB page or aligned Sv39 superpage).
    pub addr_mask: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Queue {
    addr: u64,
    mask: u32,
}

impl Queue {
    fn valid(&self) -> bool {
        self.addr & 0xfff == 0
            && self.addr <= ((PPN_MASK >> 10) << 12)
            && self.mask >= 1
            && self.mask <= MAX_QUEUE_MASK
            && (self.mask + 1).is_power_of_two()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Context {
    devid: u32,
    pid: u32,
    tc: u64,
    fsc: u64,
}

enum Proc {
    Ddtp,
    CqTail,
    CqControl,
    FqControl,
    PqControl,
    Dbg,
}

/// Platform RISC-V IOMMU device state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IommuHost {
    spec: IommuSpec,
    regs: Vec<u8>,
    ro: Vec<u8>,
    wc: Vec<u8>,
    ddtp: u64,
    cq: Queue,
    fq: Queue,
    pq: Queue,
    pulses: Vec<u8>,
}

fn ld_le(bytes: &[u8], off: usize, width: usize) -> u64 {
    let mut value = 0u64;
    for (i, byte) in bytes[off..off + width].iter().enumerate() {
        value |= u64::from(*byte) << (8 * i);
    }
    value
}

fn st_le(bytes: &mut [u8], off: usize, width: usize, value: u64) {
    for (i, byte) in value.to_le_bytes().iter().take(width).enumerate() {
        bytes[off + i] = *byte;
    }
}

fn mask_for(width: usize) -> u64 {
    match width {
        8 => u64::MAX,
        4 => u64::from(u32::MAX),
        2 => 0xffff,
        _ => 0xff,
    }
}

impl IommuHost {
    fn initial_masks() -> (Vec<u8>, Vec<u8>) {
        let mut ro = vec![0xff; REG_BYTES];
        let mut wc = vec![0; REG_BYTES];
        let writable = PPN_MASK | DDTP_MODE_MASK;
        st_le(&mut ro, REG_DDTP, 8, !writable);
        for off in [REG_CQB, REG_FQB, REG_PQB] {
            st_le(&mut ro, off, 8, !(QUEUE_PPN_MASK | QUEUE_LOG2SZ_MASK));
        }
        st_le(&mut ro, REG_CQCSR, 4, u64::from(QUEUE_ACTIVE | QUEUE_BUSY));
        st_le(
            &mut wc,
            REG_CQCSR,
            4,
            u64::from(QUEUE_MEM_FAULT | CQCSR_CMD_TO | CQCSR_CMD_ILL),
        );
        st_le(&mut ro, REG_FQCSR, 4, u64::from(QUEUE_ACTIVE | QUEUE_BUSY));
        st_le(
            &mut wc,
            REG_FQCSR,
            4,
            u64::from(QUEUE_MEM_FAULT | QUEUE_OVERFLOW),
        );
        st_le(&mut ro, REG_PQCSR, 4, u64::from(QUEUE_ACTIVE | QUEUE_BUSY));
        st_le(
            &mut wc,
            REG_PQCSR,
            4,
            u64::from(QUEUE_MEM_FAULT | QUEUE_OVERFLOW),
        );
        st_le(&mut wc, REG_IPSR, 4, u64::from(u32::MAX));
        st_le(&mut ro, REG_TR_REQ_IOVA, 8, 0);
        st_le(&mut ro, REG_TR_REQ_CTL, 8, TR_REQ_CTL_GO_BUSY);
        st_le(&mut ro, REG_ICVEC, 8, 0);
        (ro, wc)
    }

    pub fn new(spec: IommuSpec) -> Self {
        let (ro, wc) = Self::initial_masks();
        let mut host = Self {
            spec,
            regs: vec![0; REG_BYTES],
            ro,
            wc,
            ddtp: 0,
            cq: Queue::default(),
            fq: Queue::default(),
            pq: Queue::default(),
            pulses: Vec::new(),
        };
        st_le(&mut host.regs, REG_CAP, 8, IOMMU_CAP_VALUE);
        st_le(&mut host.regs, REG_FCTL, 4, u64::from(FCTL_WSI));
        host
    }

    pub const fn spec(&self) -> IommuSpec {
        self.spec
    }

    /// True when `addr` lies in the IOMMU MMIO window.
    pub fn contains(&self, addr: u64) -> bool {
        addr >= self.spec.base
            && addr
                .checked_sub(self.spec.base)
                .is_some_and(|off| off < self.spec.size)
    }

    /// True when `[addr, end)` intersects the IOMMU MMIO window.
    pub fn overlaps(&self, addr: u64, end: u64) -> bool {
        if addr >= end {
            return false;
        }
        let win_end = self.spec.base.saturating_add(self.spec.size);
        addr < win_end && self.spec.base < end
    }

    /// Drain queued wired-interrupt pulses (vector numbers `0..=3`).
    pub fn take_irq_pulses(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.pulses)
    }

    fn bad(&self, addr: u64, width: u32, write: bool) -> FabricError {
        FabricError::BadAccess { addr, width, write }
    }

    fn offset(&self, addr: u64, width: u32, write: bool) -> Result<usize, FabricError> {
        let off = addr.checked_sub(self.spec.base);
        let aligned = addr.is_multiple_of(u64::from(width));
        if let Some(off) = off
            && matches!(width, 4 | 8)
            && aligned
            && off
                .checked_add(u64::from(width))
                .is_some_and(|end| end <= self.spec.size)
        {
            return Ok(off as usize);
        }
        Err(self.bad(addr, width, write))
    }

    fn load32(&self, off: usize) -> u32 {
        ld_le(&self.regs, off, 4) as u32
    }

    fn store32(&mut self, off: usize, value: u32) {
        st_le(&mut self.regs, off, 4, u64::from(value));
    }

    fn load64(&self, off: usize) -> u64 {
        ld_le(&self.regs, off, 8)
    }

    fn store64(&mut self, off: usize, value: u64) {
        st_le(&mut self.regs, off, 8, value);
    }

    fn mod32(&mut self, off: usize, set: u32, clr: u32) -> u32 {
        let old = self.load32(off);
        self.store32(off, (old & !clr) | set);
        old
    }

    fn mod64(&mut self, off: usize, set: u64, clr: u64) -> u64 {
        let old = self.load64(off);
        self.store64(off, (old & !clr) | set);
        old
    }

    /// QEMU `riscv_iommu_write_reg_val`: result of writing `data` over the accessed range.
    fn write_val(&self, off: usize, width: usize, data: u64) -> u64 {
        let mask = mask_for(width);
        let ro = ld_le(&self.ro, off, width);
        let wc = ld_le(&self.wc, off, width);
        let curr = ld_le(&self.regs, off, width);
        let data = data & mask;
        ((curr & ro) | (data & !ro)) & !(data & wc)
    }

    fn write_regs(&mut self, off: usize, width: usize, data: u64) {
        let value = self.write_val(off, width, data);
        st_le(&mut self.regs, off, width, value);
    }

    fn set_ro32(&mut self, off: usize, value: u32) {
        st_le(&mut self.ro, off, 4, u64::from(value));
    }

    fn clamp_queue_log2(&mut self, off: usize) {
        let mut base = self.load64(off);
        let log2 = ((base & QUEUE_LOG2SZ_MASK) as u32).min(MAX_QUEUE_LOG2SZ);
        base = (base & !QUEUE_LOG2SZ_MASK) | u64::from(log2);
        self.store64(off, base);
    }

    fn update_icvec(&mut self, data: u64) {
        let mut out = 0u64;
        for shift in [0u32, 4, 8, 12] {
            let requested = (data >> shift) & 0xf;
            let available = (ICVEC_AVAIL >> shift) & 0xf;
            out |= requested.min(available) << shift;
        }
        self.store64(REG_ICVEC, out);
    }

    fn icvec_vector(&self, vec_type: usize) -> u8 {
        let icvec = self.load64(REG_ICVEC) as u32;
        let shift = match vec_type {
            INTR_CQ => 0,
            INTR_FQ => 4,
            _ => 8,
        };
        ((icvec >> shift) & 0xf) as u8
    }

    fn notify(&mut self, vec_type: usize) {
        let bit = 1u32 << vec_type;
        let old = self.mod32(REG_IPSR, bit, 0);
        if old & bit == 0 && self.pulses.len() < MAX_PENDING_PULSES {
            let vector = self.icvec_vector(vec_type);
            self.pulses.push(vector);
        }
    }

    fn update_ipsr(&mut self, data: u32) {
        let mut set = 0u32;
        let mut clr = 0u32;
        let cqcsr = self.load32(REG_CQCSR);
        if data & IPSR_CIP != 0 {
            if cqcsr & QUEUE_INTR_ENABLE != 0
                && cqcsr & (CQCSR_FENCE_W_IP | CQCSR_CMD_ILL | CQCSR_CMD_TO | QUEUE_MEM_FAULT) != 0
            {
                set |= IPSR_CIP;
            } else {
                clr |= IPSR_CIP;
            }
        } else {
            clr |= IPSR_CIP;
        }
        let fqcsr = self.load32(REG_FQCSR);
        if data & IPSR_FIP != 0 {
            if fqcsr & QUEUE_INTR_ENABLE != 0 && fqcsr & (QUEUE_OVERFLOW | QUEUE_MEM_FAULT) != 0 {
                set |= IPSR_FIP;
            } else {
                clr |= IPSR_FIP;
            }
        } else {
            clr |= IPSR_FIP;
        }
        if data & IPSR_PMIP == 0 {
            clr |= IPSR_PMIP;
        }
        let pqcsr = self.load32(REG_PQCSR);
        if data & IPSR_PIP != 0 {
            if pqcsr & QUEUE_INTR_ENABLE != 0 && pqcsr & (QUEUE_OVERFLOW | QUEUE_MEM_FAULT) != 0 {
                set |= IPSR_PIP;
            } else {
                clr |= IPSR_PIP;
            }
        } else {
            clr |= IPSR_PIP;
        }
        self.mod32(REG_IPSR, set, clr);
    }

    /// Bus read in the IOMMU MMIO window.
    pub fn read(&mut self, addr: u64, width: u32) -> Result<u64, FabricError> {
        let off = self.offset(addr, width, false)?;
        if off >= REG_BYTES {
            // MSI configuration table region is absent (RAZ) in the WSI-only subset.
            return Ok(0);
        }
        if off + width as usize > REG_BYTES {
            return Err(self.bad(addr, width, false));
        }
        Ok(ld_le(&self.regs, off, width as usize))
    }

    /// Bus write in the IOMMU MMIO window. Command-queue processing and debug translation
    /// read/write board RAM through `ram`.
    pub fn write(
        &mut self,
        addr: u64,
        width: u32,
        value: u64,
        ram: &mut RamStore,
    ) -> Result<(), FabricError> {
        let off = self.offset(addr, width, true)?;
        let w = width as usize;
        if off >= REG_BYTES {
            return Ok(());
        }
        if off + w > REG_BYTES {
            return Err(self.bad(addr, width, true));
        }
        let regb = off & !3;
        let mut busy = 0u32;
        let mut busy_reg = 0usize;
        let mut proc = None;
        match regb {
            REG_DDTP | 0x014 => {
                proc = Some(Proc::Ddtp);
                busy_reg = REG_DDTP;
                busy = DDTP_BUSY;
            }
            REG_CQT => proc = Some(Proc::CqTail),
            REG_CQCSR => {
                proc = Some(Proc::CqControl);
                busy_reg = REG_CQCSR;
                busy = QUEUE_BUSY;
            }
            REG_FQCSR => {
                proc = Some(Proc::FqControl);
                busy_reg = REG_FQCSR;
                busy = QUEUE_BUSY;
            }
            REG_PQCSR => {
                proc = Some(Proc::PqControl);
                busy_reg = REG_PQCSR;
                busy = QUEUE_BUSY;
            }
            0x2f8 | 0x2fc => {
                let val = self.write_val(off, w, value);
                self.update_icvec(val);
                return Ok(());
            }
            REG_IPSR => {
                let val = self.write_val(off, w, value);
                self.update_ipsr(val as u32);
                return Ok(());
            }
            REG_TR_REQ_CTL => {
                proc = Some(Proc::Dbg);
                busy_reg = REG_TR_REQ_CTL;
                busy = TR_REQ_CTL_GO_BUSY as u32;
            }
            _ => {}
        }
        self.write_regs(off, w, value);
        if off < REG_CQB + 8 && off + w > REG_CQB {
            self.clamp_queue_log2(REG_CQB);
        }
        if off < REG_FQB + 8 && off + w > REG_FQB {
            self.clamp_queue_log2(REG_FQB);
        }
        if off < REG_PQB + 8 && off + w > REG_PQB {
            self.clamp_queue_log2(REG_PQB);
        }
        if busy != 0 {
            let current = self.load32(busy_reg) | busy;
            self.store32(busy_reg, current);
        }
        match proc {
            Some(Proc::Ddtp) => self.process_ddtp(),
            Some(Proc::CqTail) => self.process_cq_tail(ram),
            Some(Proc::CqControl) => self.process_cq_control(ram),
            Some(Proc::FqControl) => self.process_fq_control(),
            Some(Proc::PqControl) => self.process_pq_control(),
            Some(Proc::Dbg) => self.process_dbg(ram),
            None => {}
        }
        Ok(())
    }

    fn process_ddtp(&mut self) {
        let old = self.ddtp;
        let raw = self.load64(REG_DDTP);
        let new_mode = (raw & DDTP_MODE_MASK) as u32;
        let old_mode = (old & DDTP_MODE_MASK) as u32;
        let ok =
            new_mode == old_mode || new_mode <= 1 || ((2..=4).contains(&new_mode) && old_mode <= 1);
        let new_ddtp = if ok {
            (raw & PPN_MASK) | u64::from(new_mode)
        } else {
            old
        };
        self.ddtp = new_ddtp;
        self.store64(REG_DDTP, new_ddtp);
    }

    fn queue_from_base(&self, off: usize) -> Queue {
        let base = self.load64(off);
        let log2 = ((base & QUEUE_LOG2SZ_MASK) as u32).min(MAX_QUEUE_LOG2SZ);
        let mask = ((2u64 << log2) - 1) as u32;
        let addr = ((base & QUEUE_PPN_MASK) >> 10) << 12;
        Queue { addr, mask }
    }

    fn process_cq_control(&mut self, ram: &mut RamStore) {
        let ctrl = self.load32(REG_CQCSR);
        let enable = ctrl & QUEUE_ENABLE != 0;
        let active = ctrl & QUEUE_ACTIVE != 0;
        let (set, clr) = if enable && !active {
            self.cq = self.queue_from_base(REG_CQB);
            self.set_ro32(REG_CQT, !self.cq.mask);
            self.store32(REG_CQH, 0);
            self.store32(REG_CQT, 0);
            (
                QUEUE_ACTIVE,
                QUEUE_BUSY | QUEUE_MEM_FAULT | CQCSR_CMD_ILL | CQCSR_CMD_TO | CQCSR_FENCE_W_IP,
            )
        } else if !enable && active {
            self.set_ro32(REG_CQT, u32::MAX);
            self.cq = Queue::default();
            (0, QUEUE_BUSY | QUEUE_ACTIVE)
        } else {
            (0, QUEUE_BUSY)
        };
        self.mod32(REG_CQCSR, set, clr);
        let now = self.load32(REG_CQCSR);
        if now & QUEUE_ACTIVE != 0 && now & (CQCSR_CMD_ILL | QUEUE_MEM_FAULT) == 0 {
            self.process_cq_tail(ram);
        }
    }

    fn process_fq_control(&mut self) {
        let ctrl = self.load32(REG_FQCSR);
        let enable = ctrl & QUEUE_ENABLE != 0;
        let active = ctrl & QUEUE_ACTIVE != 0;
        let (set, clr) = if enable && !active {
            self.fq = self.queue_from_base(REG_FQB);
            self.set_ro32(REG_FQH, !self.fq.mask);
            self.store32(REG_FQH, 0);
            self.store32(REG_FQT, 0);
            (QUEUE_ACTIVE, QUEUE_BUSY | QUEUE_MEM_FAULT | QUEUE_OVERFLOW)
        } else if !enable && active {
            self.set_ro32(REG_FQH, u32::MAX);
            self.fq = Queue::default();
            (0, QUEUE_BUSY | QUEUE_ACTIVE)
        } else {
            (0, QUEUE_BUSY)
        };
        self.mod32(REG_FQCSR, set, clr);
    }

    fn process_pq_control(&mut self) {
        let ctrl = self.load32(REG_PQCSR);
        let enable = ctrl & QUEUE_ENABLE != 0;
        let active = ctrl & QUEUE_ACTIVE != 0;
        let (set, clr) = if enable && !active {
            self.pq = self.queue_from_base(REG_PQB);
            self.set_ro32(REG_PQH, !self.pq.mask);
            self.store32(REG_PQH, 0);
            self.store32(REG_PQT, 0);
            (QUEUE_ACTIVE, QUEUE_BUSY | QUEUE_MEM_FAULT | QUEUE_OVERFLOW)
        } else if !enable && active {
            self.set_ro32(REG_PQH, u32::MAX);
            self.pq = Queue::default();
            (0, QUEUE_BUSY | QUEUE_ACTIVE)
        } else {
            (0, QUEUE_BUSY)
        };
        self.mod32(REG_PQCSR, set, clr);
    }

    fn process_cq_tail(&mut self, ram: &mut RamStore) {
        let ctrl = self.load32(REG_CQCSR);
        let mut head = self.load32(REG_CQH) & self.cq.mask;
        loop {
            let tail = self.load32(REG_CQT) & self.cq.mask;
            let ctrl_now = self.load32(REG_CQCSR);
            if ctrl_now & QUEUE_ACTIVE == 0 || ctrl_now & (CQCSR_CMD_ILL | QUEUE_MEM_FAULT) != 0 {
                return;
            }
            if tail == head {
                return;
            }
            let mut raw = [0u8; 16];
            let addr = self.cq.addr + u64::from(head) * 16;
            if ram.read(addr, &mut raw).is_err() {
                self.mod32(REG_CQCSR, QUEUE_MEM_FAULT, 0);
                self.cq_fault_notify(ctrl);
                return;
            }
            let dword0 = ld_le(&raw, 0, 8);
            let dword1 = ld_le(&raw, 8, 8);
            let opcode = dword0 & CMD_OPCODE_MASK;
            let func = (dword0 >> CMD_FUNC_SHIFT) & 0x7;
            let mut illegal = false;
            match opcode {
                CMD_IOFENCE if func == 0 => {
                    if dword0 & CMD_IOFENCE_RESERVED != 0 {
                        illegal = true;
                    } else if dword0 & CMD_IOFENCE_AV != 0 {
                        let addr = dword1 << 2;
                        let data = (dword0 >> 32) as u32;
                        if ram.load(addr, &data.to_le_bytes()).is_err() {
                            self.mod32(REG_CQCSR, QUEUE_MEM_FAULT, 0);
                            self.cq_fault_notify(ctrl);
                            return;
                        }
                    }
                }
                CMD_IOTINVAL if func == 0 => {}
                CMD_IOTINVAL if func == CMD_FUNC_IOTINVAL_GVMA => {
                    if dword0 & CMD_IOTINVAL_PSCV != 0 {
                        illegal = true;
                    }
                }
                CMD_IODIR if func == 0 => {}
                CMD_IODIR if func == CMD_FUNC_IODIR_PDT => {
                    if dword0 & CMD_IODIR_DV == 0 {
                        illegal = true;
                    }
                }
                CMD_ATS if func == 0 || func == CMD_FUNC_ATS_PRGR => illegal = true,
                _ => illegal = true,
            }
            if illegal {
                self.mod32(REG_CQCSR, CQCSR_CMD_ILL, 0);
                self.cq_fault_notify(ctrl);
                return;
            }
            head = (head + 1) & self.cq.mask;
            self.store32(REG_CQH, head);
        }
    }

    fn cq_fault_notify(&mut self, ctrl: u32) {
        if ctrl & QUEUE_INTR_ENABLE != 0 {
            self.notify(INTR_CQ);
        }
    }

    fn process_dbg(&mut self, ram: &mut RamStore) {
        let ctrl = self.load64(REG_TR_REQ_CTL);
        if ctrl & TR_REQ_CTL_GO_BUSY == 0 {
            return;
        }
        let iova = self.load64(REG_TR_REQ_IOVA);
        let devid = ((ctrl >> 40) & 0x00ff_ffff) as u32;
        let pid = ((ctrl >> 12) & 0x000f_ffff) as u32;
        let perm = if ctrl & TR_REQ_CTL_NW != 0 {
            IOMMU_RO
        } else {
            IOMMU_RW
        };
        let response = match self.ctx(devid, pid, perm, iova, ram) {
            Err(_) => TR_RESPONSE_FAULT | (u64::from(FQ_CAUSE_DMA_DISABLED) << 10),
            Ok(ctx) => match self.translate_one(&ctx, perm, iova, ram) {
                Ok(t) => {
                    let page = t.addr & !t.addr_mask;
                    (page >> 12) << 10
                }
                Err(cause) => TR_RESPONSE_FAULT | (u64::from(cause) << 10),
            },
        };
        self.store64(REG_TR_RESPONSE, response);
        self.mod64(REG_TR_REQ_CTL, 0, TR_REQ_CTL_GO_BUSY);
    }

    // ----- context fetch and translation -----

    fn report_fault(
        &mut self,
        ctx: &Context,
        ttype: u32,
        cause: u32,
        iotval: u64,
        iotval2: u64,
        ram: &mut RamStore,
    ) {
        if ctx.tc & DC_TC_DTF != 0 {
            match cause {
                FQ_CAUSE_DMA_DISABLED
                | FQ_CAUSE_DDT_LOAD_FAULT
                | FQ_CAUSE_DDT_INVALID
                | FQ_CAUSE_DDT_MISCONFIGURED
                | FQ_CAUSE_INTERNAL_DP_ERROR
                | FQ_CAUSE_MSI_WR_FAULT => {}
                _ => return,
            }
        }
        let pv = u64::from(ctx.pid != 0);
        let hdr = u64::from(cause & 0xfff)
            | (u64::from(ctx.pid & 0x000f_ffff) << 12)
            | (pv << 32)
            | (u64::from(ttype & 0x3f) << 34)
            | (u64::from(ctx.devid & 0x00ff_ffff) << 40);
        let mut record = [0u8; 32];
        st_le(&mut record, 0, 8, hdr);
        st_le(&mut record, 16, 8, iotval);
        st_le(&mut record, 24, 8, iotval2);
        self.push_fault(&record, ram);
    }

    fn push_fault(&mut self, record: &[u8; 32], ram: &mut RamStore) {
        let ctrl = self.load32(REG_FQCSR);
        if ctrl & QUEUE_ACTIVE == 0 || ctrl & (QUEUE_OVERFLOW | QUEUE_MEM_FAULT) != 0 {
            return;
        }
        let head = self.load32(REG_FQH) & self.fq.mask;
        let tail = self.load32(REG_FQT) & self.fq.mask;
        let next = (tail + 1) & self.fq.mask;
        if head == next {
            self.mod32(REG_FQCSR, QUEUE_OVERFLOW, 0);
        } else {
            let addr = self.fq.addr + u64::from(tail) * 32;
            if ram.load(addr, record).is_err() {
                self.mod32(REG_FQCSR, QUEUE_MEM_FAULT, 0);
            } else {
                self.store32(REG_FQT, next);
            }
        }
        if ctrl & QUEUE_INTR_ENABLE != 0 {
            self.notify(INTR_FQ);
        }
    }

    fn ctx_fault(
        &mut self,
        ctx: &Context,
        perm: u32,
        cause: u32,
        iova: u64,
        ram: &mut RamStore,
    ) -> Result<Context, u32> {
        let ttype = if perm & IOMMU_RO != 0 {
            FQ_TTYPE_UADDR_RD
        } else {
            FQ_TTYPE_UADDR_WR
        };
        self.report_fault(ctx, ttype, cause, iova, 0, ram);
        Err(cause)
    }

    fn ctx(
        &mut self,
        devid: u32,
        pid: u32,
        perm: u32,
        iova: u64,
        ram: &mut RamStore,
    ) -> Result<Context, u32> {
        let mut ctx = Context {
            devid,
            pid,
            tc: 0,
            fsc: 0,
        };
        let mode = (self.ddtp & DDTP_MODE_MASK) as u32;
        match mode {
            0 => return self.ctx_fault(&ctx, perm, FQ_CAUSE_DMA_DISABLED, iova, ram),
            1 => {
                ctx.tc = DC_TC_V;
                return Ok(ctx);
            }
            2..=4 => {}
            _ => return self.ctx_fault(&ctx, perm, FQ_CAUSE_DDT_MISCONFIGURED, iova, ram),
        }
        let depth = mode - 2;
        let devid_limit = 1u64 << (depth * 9 + 6 + u32::from(depth != 2));
        if u64::from(devid) >= devid_limit {
            return self.ctx_fault(&ctx, perm, FQ_CAUSE_TTYPE_BLOCKED, iova, ram);
        }
        let mut addr = ((self.ddtp & PPN_MASK) >> 10) << 12;
        for level in (0..depth).rev() {
            let split = level * 9 + 6 + 1;
            let index = (u64::from(devid >> split) << 3) & 0xfff;
            addr = (addr & !0xfff) | index;
            let mut raw = [0u8; 8];
            if ram.read(addr, &mut raw).is_err() {
                return self.ctx_fault(&ctx, perm, FQ_CAUSE_DDT_LOAD_FAULT, iova, ram);
            }
            let entry = ld_le(&raw, 0, 8);
            if entry & 1 == 0 {
                return self.ctx_fault(&ctx, perm, FQ_CAUSE_DDT_INVALID, iova, ram);
            }
            if entry & !(PPN_MASK | 1) != 0 {
                return self.ctx_fault(&ctx, perm, FQ_CAUSE_DDT_MISCONFIGURED, iova, ram);
            }
            addr = ((entry & PPN_MASK) >> 10) << 12;
        }
        addr |= (u64::from(devid) * 32) & 0xfff;
        let mut raw = [0u8; 32];
        if ram.read(addr, &mut raw).is_err() {
            return self.ctx_fault(&ctx, perm, FQ_CAUSE_DDT_LOAD_FAULT, iova, ram);
        }
        ctx.tc = ld_le(&raw, 0, 8);
        let iohgatp = ld_le(&raw, 8, 8);
        ctx.fsc = ld_le(&raw, 24, 8);
        if ctx.tc & DC_TC_V == 0 {
            return self.ctx_fault(&ctx, perm, FQ_CAUSE_DDT_INVALID, iova, ram);
        }
        if ctx.tc & DC_TC_RESERVED != 0 {
            return self.ctx_fault(&ctx, perm, FQ_CAUSE_DDT_MISCONFIGURED, iova, ram);
        }
        let excluded_tc = DC_TC_EN_ATS
            | DC_TC_EN_PRI
            | DC_TC_T2GPA
            | DC_TC_PDTV
            | DC_TC_PRPR
            | DC_TC_GADE
            | DC_TC_SADE
            | DC_TC_DPE
            | DC_TC_SBE
            | DC_TC_SXL;
        if ctx.tc & excluded_tc != 0 {
            return self.ctx_fault(&ctx, perm, FQ_CAUSE_DDT_MISCONFIGURED, iova, ram);
        }
        if (iohgatp >> 60) & 0xf != 0 {
            return self.ctx_fault(&ctx, perm, FQ_CAUSE_DDT_MISCONFIGURED, iova, ram);
        }
        let fsc_mode = (ctx.fsc >> 60) & 0xf;
        if fsc_mode > 10 {
            return self.ctx_fault(&ctx, perm, FQ_CAUSE_DDT_INVALID, iova, ram);
        }
        if fsc_mode != 0 && fsc_mode != 8 {
            return self.ctx_fault(&ctx, perm, FQ_CAUSE_DDT_MISCONFIGURED, iova, ram);
        }
        if pid != 0 {
            return self.ctx_fault(&ctx, perm, FQ_CAUSE_TTYPE_BLOCKED, iova, ram);
        }
        Ok(ctx)
    }

    /// Translate one request for `devid` at `iova` with `perm` (`IOMMU_RO`/`WO`/`RW`).
    /// Fault records are reported to the active fault queue; the error value is the fault
    /// cause code.
    pub fn translate(
        &mut self,
        devid: u32,
        iova: u64,
        perm: u32,
        ram: &mut RamStore,
    ) -> Result<Translation, u32> {
        let ctx = self.ctx(devid, 0, perm, iova, ram)?;
        self.translate_one(&ctx, perm, iova, ram)
    }

    fn translate_one(
        &mut self,
        ctx: &Context,
        perm: u32,
        iova: u64,
        ram: &mut RamStore,
    ) -> Result<Translation, u32> {
        let fsc_mode = (ctx.fsc >> 60) & 0xf;
        if fsc_mode == 0 {
            return Ok(Translation {
                addr: iova,
                addr_mask: 0xfff,
            });
        }
        let req_cause = if perm & IOMMU_WO != 0 {
            FQ_CAUSE_WR_FAULT_S
        } else {
            FQ_CAUSE_RD_FAULT_S
        };
        let pte_cause = if perm & IOMMU_WO != 0 {
            FQ_CAUSE_WR_FAULT
        } else {
            FQ_CAUSE_RD_FAULT
        };
        let ttype = if (perm & IOMMU_RW) == IOMMU_RW || perm & IOMMU_WO != 0 {
            FQ_TTYPE_UADDR_WR
        } else {
            FQ_TTYPE_UADDR_RD
        };
        let masked_msbs = (iova >> 38) & 0x03ff_ffff;
        if masked_msbs != 0 && masked_msbs != 0x03ff_ffff {
            self.report_fault(ctx, ttype, req_cause, iova, 0, ram);
            return Err(req_cause);
        }
        let mut base = ((ctx.fsc & ((1u64 << 44) - 1)) << 12) & !0xfff;
        for step in 0..3u32 {
            let va_skip = 12 + 9 * (2 - step);
            let idx = (iova >> va_skip) & 0x1ff;
            let pte_addr = base + idx * 8;
            let mut raw = [0u8; 8];
            if ram.read(pte_addr, &mut raw).is_err() {
                self.report_fault(ctx, ttype, pte_cause, iova, 0, ram);
                return Err(pte_cause);
            }
            let pte = ld_le(&raw, 0, 8);
            let rwx = pte & (PTE_R | PTE_W | PTE_X);
            let valid = pte & PTE_V != 0
                && pte & PTE_RESERVED == 0
                && !(rwx != 0 && rwx == PTE_W)
                && !(rwx != 0 && rwx == (PTE_W | PTE_X));
            if !valid {
                break;
            }
            if rwx == 0 {
                if step == 2 {
                    break;
                }
                base = (pte >> 10) << 12;
                continue;
            }
            let ppn = pte >> 10;
            if step > 0 && ppn & ((1u64 << (va_skip - 12)) - 1) != 0 {
                break;
            }
            if pte & PTE_U == 0 {
                break;
            }
            if perm & IOMMU_RO != 0 && pte & PTE_R == 0 {
                break;
            }
            if perm & IOMMU_WO != 0 && pte & PTE_W == 0 {
                break;
            }
            if pte & PTE_A == 0 {
                break;
            }
            if perm & IOMMU_WO != 0 && pte & PTE_D == 0 {
                break;
            }
            let offset_mask = (1u64 << va_skip) - 1;
            return Ok(Translation {
                addr: (ppn << 12) | (iova & offset_mask),
                addr_mask: offset_mask,
            });
        }
        self.report_fault(ctx, ttype, req_cause, iova, iova, ram);
        Err(req_cause)
    }

    // ----- canonical device state -----

    pub fn encode_state(&self, out: &mut Vec<u8>) -> Result<(), DeviceStateError> {
        put_u8(out, 1);
        out.extend_from_slice(&self.regs);
        put_u64(out, self.ddtp);
        put_u64(out, self.cq.addr);
        put_u32(out, self.cq.mask);
        put_u64(out, self.fq.addr);
        put_u32(out, self.fq.mask);
        put_u64(out, self.pq.addr);
        put_u32(out, self.pq.mask);
        let pending = u32::try_from(self.pulses.len())
            .map_err(|_| DeviceStateError::Invalid("iommu.pulses"))?;
        put_u32(out, pending);
        out.extend_from_slice(&self.pulses);
        Ok(())
    }

    pub fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceStateError> {
        let mut decoder = StateDecoder::new(bytes);
        if decoder.u8()? != 1 {
            return Err(DeviceStateError::Invalid("iommu.state.tag"));
        }
        let regs = decoder.bytes(REG_BYTES)?.to_vec();
        let ddtp = decoder.u64()?;
        let cq = Queue {
            addr: decoder.u64()?,
            mask: decoder.u32()?,
        };
        let fq = Queue {
            addr: decoder.u64()?,
            mask: decoder.u32()?,
        };
        let pq = Queue {
            addr: decoder.u64()?,
            mask: decoder.u32()?,
        };
        let pending = decoder.u32()? as usize;
        if pending > MAX_PENDING_PULSES {
            return Err(DeviceStateError::Invalid("iommu.pulses"));
        }
        let pulses = decoder.bytes(pending)?.to_vec();
        decoder.finish()?;
        if pulses.iter().any(|&vector| vector > 3) {
            return Err(DeviceStateError::Invalid("iommu.pulse_vector"));
        }
        if ld_le(&regs, REG_CAP, 8) != IOMMU_CAP_VALUE
            || ld_le(&regs, REG_FCTL, 4) != u64::from(FCTL_WSI)
            || ld_le(&regs, REG_DDTP, 8) != ddtp
            || ddtp & !(PPN_MASK | DDTP_MODE_MASK) != 0
            || (ddtp & DDTP_MODE_MASK) > 4
        {
            return Err(DeviceStateError::Invalid("iommu.registers"));
        }
        for off in [REG_CQCSR, REG_FQCSR, REG_PQCSR] {
            if ld_le(&regs, off, 4) & u64::from(QUEUE_BUSY) != 0 {
                return Err(DeviceStateError::Invalid("iommu.queue_busy"));
            }
        }
        for (queue, base_off, csr_off) in [
            (cq, REG_CQB, REG_CQCSR),
            (fq, REG_FQB, REG_FQCSR),
            (pq, REG_PQB, REG_PQCSR),
        ] {
            let base = ld_le(&regs, base_off, 8);
            if (base & QUEUE_LOG2SZ_MASK) as u32 > MAX_QUEUE_LOG2SZ
                || base & !(QUEUE_PPN_MASK | QUEUE_LOG2SZ_MASK) != 0
            {
                return Err(DeviceStateError::Invalid("iommu.queue_base"));
            }
            let active = ld_le(&regs, csr_off, 4) & u64::from(QUEUE_ACTIVE) != 0;
            if active && !queue.valid() {
                return Err(DeviceStateError::Invalid("iommu.queue_state"));
            }
            if !active && (queue.addr != 0 || queue.mask != 0) {
                return Err(DeviceStateError::Invalid("iommu.queue_inactive"));
            }
        }
        // Rebuild the runtime read-only/write-clear masks from the initial constants plus
        // each queue's active owner-side register (CQT / FQH / PQH).
        let (mut ro, wc) = Self::initial_masks();
        for (csr_off, owner_off, queue) in [
            (REG_CQCSR, REG_CQT, cq),
            (REG_FQCSR, REG_FQH, fq),
            (REG_PQCSR, REG_PQH, pq),
        ] {
            let active = ld_le(&regs, csr_off, 4) & u64::from(QUEUE_ACTIVE) != 0;
            let mask = if active {
                u64::from(!queue.mask)
            } else {
                u64::from(u32::MAX)
            };
            st_le(&mut ro, owner_off, 4, mask);
        }
        self.regs = regs;
        self.ro = ro;
        self.wc = wc;
        self.ddtp = ddtp;
        self.cq = cq;
        self.fq = fq;
        self.pq = pq;
        self.pulses = pulses;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fabric::{RamRegion, RamStore};

    const RAM_BASE: u64 = 0x8000_0000;
    const RAM_SIZE: u64 = 0x10_0000;
    const DDT: u64 = 0x8000_1000;
    const ROOT: u64 = 0x8000_2000;
    const L1: u64 = 0x8000_3000;
    const L0: u64 = 0x8000_4000;
    const TARGET: u64 = 0x8000_5000;
    const FQ: u64 = 0x8000_6000;
    const CQ: u64 = 0x8000_7000;
    const PQ: u64 = 0x8000_8000;
    const DEVID: u32 = 0x10;
    const DC: u64 = DDT + 0x200;

    fn ram() -> RamStore {
        RamStore::sparse(vec![RamRegion::new(RAM_BASE, RAM_SIZE)])
    }

    fn host() -> IommuHost {
        IommuHost::new(IommuSpec::virt_default())
    }

    fn base() -> u64 {
        IommuSpec::virt_default().base
    }

    fn wr(host: &mut IommuHost, ram: &mut RamStore, off: usize, width: u32, value: u64) {
        host.write(base() + off as u64, width, value, ram).unwrap();
    }

    fn rd(host: &mut IommuHost, off: usize, width: u32) -> u64 {
        host.read(base() + off as u64, width).unwrap()
    }

    fn w32(host: &mut IommuHost, ram: &mut RamStore, off: usize, value: u32) {
        wr(host, ram, off, 4, u64::from(value));
    }

    fn w64(host: &mut IommuHost, ram: &mut RamStore, off: usize, value: u64) {
        wr(host, ram, off, 8, value);
    }

    fn wr_ram_u64(ram: &mut RamStore, addr: u64, value: u64) {
        ram.load(addr, &value.to_le_bytes()).unwrap();
    }

    fn rd_ram_u64(ram: &mut RamStore, addr: u64) -> u64 {
        let mut bytes = [0u8; 8];
        ram.read(addr, &mut bytes).unwrap();
        u64::from_le_bytes(bytes)
    }

    fn consume_fq(host: &mut IommuHost, ram: &mut RamStore) {
        let tail = rd(host, REG_FQT, 4) as u32;
        w32(host, ram, REG_FQH, tail);
    }

    fn setup_fqueues(host: &mut IommuHost, ram: &mut RamStore, base_addr: u64, log2: u32) {
        w64(
            host,
            ram,
            REG_FQB,
            ((base_addr >> 12) << 10) | u64::from(log2),
        );
        w32(host, ram, REG_FQT, 0);
        w32(host, ram, REG_FQCSR, QUEUE_ENABLE | QUEUE_INTR_ENABLE);
    }

    fn setup_ddt_1lvl(host: &mut IommuHost, ram: &mut RamStore) {
        w32(host, ram, REG_FQCSR, 0);
        setup_fqueues(host, ram, FQ, 3);
        w64(host, ram, REG_DDTP, ((DDT >> 12) << 10) | 2);
    }

    fn write_dc(ram: &mut RamStore, addr: u64, tc: u64, iohgatp: u64, fsc: u64) {
        let mut bytes = [0u8; 32];
        bytes[0..8].copy_from_slice(&tc.to_le_bytes());
        bytes[8..16].copy_from_slice(&iohgatp.to_le_bytes());
        bytes[24..32].copy_from_slice(&fsc.to_le_bytes());
        ram.load(addr, &bytes).unwrap();
    }

    fn setup_sv39(ram: &mut RamStore, tc: u64, fsc: u64) {
        write_dc(ram, DC, tc, 0, fsc);
        wr_ram_u64(ram, ROOT, ((L1 >> 12) << 10) | 1);
        wr_ram_u64(ram, L1 + 0x400, ((L0 >> 12) << 10) | 1);
        wr_ram_u64(ram, L0, ((TARGET >> 12) << 10) | 0xd7);
    }

    fn fault_record(ram: &mut RamStore, slot: u32) -> (u64, u64, u64) {
        let addr = FQ + u64::from(slot) * 32;
        (
            rd_ram_u64(ram, addr),
            rd_ram_u64(ram, addr + 16),
            rd_ram_u64(ram, addr + 24),
        )
    }

    #[test]
    fn capability_register_masks_and_raz_regions() {
        let mut h = host();
        let mut r = ram();
        // Exact subset CAP: version 1.0, SV39, IGS=WSI, DBG, PAS=56, all exclusions zero.
        assert_eq!(IOMMU_CAP_VALUE, 0x0000_0038_9000_0210);
        assert_eq!(rd(&mut h, REG_CAP, 8), IOMMU_CAP_VALUE);
        assert_eq!(rd(&mut h, REG_FCTL, 4), 2);
        // FCTL.WSI is read-only 1 (IGS = WSI only).
        w32(&mut h, &mut r, REG_FCTL, 0xffff_ffff);
        assert_eq!(rd(&mut h, REG_FCTL, 4), 2);
        // Reset state: DDTP OFF, queues inactive, IPSR clear.
        for off in [REG_DDTP, REG_CQCSR, REG_FQCSR, REG_PQCSR, REG_IPSR] {
            assert_eq!(rd(&mut h, off, 4), 0, "reg {off:#x}");
        }
        // ICVEC nibbles clamp to 3.
        w32(&mut h, &mut r, REG_ICVEC, 0x1234);
        assert_eq!(rd(&mut h, REG_ICVEC, 4), 0x1233);
        w32(&mut h, &mut r, REG_ICVEC, 0xffff);
        assert_eq!(rd(&mut h, REG_ICVEC, 4), 0x3333);
        assert_eq!(rd(&mut h, REG_ICVEC, 8), 0x3333);
        // HPM and MSI configuration regions are RAZ/WI.
        w32(&mut h, &mut r, 0x05c, 0xffff_ffff);
        w32(&mut h, &mut r, 0x300, 0xffff_ffff);
        assert_eq!(rd(&mut h, 0x058, 8), 0);
        assert_eq!(rd(&mut h, 0x05c, 4), 0);
        assert_eq!(rd(&mut h, 0x300, 8), 0);
        // Access rules: widths 4/8, aligned, in-window; the 0x2f8 8-byte ICVEC access
        // ends exactly at 0x300 while 0x2fc/8 crosses into the RAZ region.
        assert!(h.read(base() + 2, 4).is_err());
        assert!(h.read(base(), 2).is_err());
        assert!(h.write(base() + 0x2fc, 8, 0, &mut r).is_err());
        assert!(h.read(base() + 0x1000, 4).is_err());
        assert_eq!(rd(&mut h, 0x2f8, 8), 0x3333);
    }

    #[test]
    fn ddtp_transition_rules_and_multilevel_walks() {
        let mut h = host();
        let mut r = ram();
        setup_fqueues(&mut h, &mut r, FQ, 3);
        let ddtp: u64 = (DDT >> 12) << 10;
        // OFF -> 1LVL -> cannot jump to 3LVL; OFF/BARE/same-mode transitions succeed.
        w64(&mut h, &mut r, REG_DDTP, ddtp | 2);
        assert_eq!(rd(&mut h, REG_DDTP, 8), ddtp | 2);
        w64(&mut h, &mut r, REG_DDTP, ddtp | 4);
        assert_eq!(rd(&mut h, REG_DDTP, 8), ddtp | 2);
        w64(&mut h, &mut r, REG_DDTP, ddtp | 1);
        assert_eq!(rd(&mut h, REG_DDTP, 8), ddtp | 1);
        w64(&mut h, &mut r, REG_DDTP, ddtp | 4);
        assert_eq!(rd(&mut h, REG_DDTP, 8), ddtp | 4);
        w64(&mut h, &mut r, REG_DDTP, ddtp);
        assert_eq!(rd(&mut h, REG_DDTP, 8), ddtp);
        // 3LVL walk: [23:16] -> [15:7] -> device context at [6:0] * 32.
        let did = 0x12345u32;
        let mut d0 = 0x8000_5000u64;
        wr_ram_u64(
            &mut r,
            DDT + u64::from(did >> 16) * 8,
            ((d0 >> 12) << 10) | 1,
        );
        let top = d0;
        d0 = 0x8000_6000;
        wr_ram_u64(
            &mut r,
            top + u64::from((did >> 7) & 0x1ff) * 8,
            ((d0 >> 12) << 10) | 1,
        );
        let leaf = d0 + u64::from(did & 0x7f) * 32;
        write_dc(&mut r, leaf, 1, 0, 0);
        w64(&mut h, &mut r, REG_DDTP, ((DDT >> 12) << 10) | 4);
        let t = h.translate(did, 0x4000_1234, IOMMU_WO, &mut r).unwrap();
        assert_eq!(t.addr, 0x4000_1234);
        // 2LVL walk: [15:7] -> device context.
        w64(&mut h, &mut r, REG_DDTP, 0);
        let did2 = 0x1234u32;
        let page2 = 0x8000_7000;
        wr_ram_u64(
            &mut r,
            DDT + u64::from(did2 >> 7) * 8,
            ((page2 >> 12) << 10) | 1,
        );
        write_dc(&mut r, page2 + u64::from(did2 & 0x7f) * 32, 1, 0, 0);
        w64(&mut h, &mut r, REG_DDTP, ((DDT >> 12) << 10) | 3);
        assert_eq!(
            h.translate(did2, 0x2000_2000, IOMMU_WO, &mut r)
                .unwrap()
                .addr,
            0x2000_2000
        );
        // Device-ID width check for 1LVL and invalid DDTE/load faults.
        w64(&mut h, &mut r, REG_DDTP, 0);
        w64(&mut h, &mut r, REG_DDTP, ((DDT >> 12) << 10) | 2);
        consume_fq(&mut h, &mut r);
        let _ = h.translate(0x100, 0x1000, IOMMU_WO, &mut r).unwrap_err();
        let (hdr, iotval, iotval2) = fault_record(&mut r, 0);
        assert_eq!((hdr & 0xfff) as u32, FQ_CAUSE_TTYPE_BLOCKED);
        assert_eq!(iotval, 0x1000);
        assert_eq!(iotval2, 0);
        // Invalid leaf DDTE.
        consume_fq(&mut h, &mut r);
        let _ = h.translate(DEVID, 0x2000, IOMMU_WO, &mut r).unwrap_err();
        let (hdr, _, _) = fault_record(&mut r, 1);
        assert_eq!((hdr & 0xfff) as u32, FQ_CAUSE_DDT_INVALID);
        // Reserved DDTE bit set in a 2LVL directory entry -> misconfigured.
        w64(&mut h, &mut r, REG_DDTP, 0);
        wr_ram_u64(&mut r, DDT, (1 << 9) | 1);
        w64(&mut h, &mut r, REG_DDTP, ((DDT >> 12) << 10) | 3);
        consume_fq(&mut h, &mut r);
        let _ = h.translate(DEVID, 0x3000, IOMMU_WO, &mut r).unwrap_err();
        let (hdr, _, _) = fault_record(&mut r, 2);
        assert_eq!((hdr & 0xfff) as u32, FQ_CAUSE_DDT_MISCONFIGURED);
        // DDT page outside RAM -> load fault.
        w64(&mut h, &mut r, REG_DDTP, 0);
        w64(&mut h, &mut r, REG_DDTP, (0x9000_0000 >> 12 << 10) | 2);
        consume_fq(&mut h, &mut r);
        let _ = h.translate(DEVID, 0x4000, IOMMU_WO, &mut r).unwrap_err();
        let (hdr, _, _) = fault_record(&mut r, 3);
        assert_eq!((hdr & 0xfff) as u32, FQ_CAUSE_DDT_LOAD_FAULT);
    }

    #[test]
    fn sv39_translation_permissions_superpages_and_faults() {
        let mut h = host();
        let mut r = ram();
        setup_ddt_1lvl(&mut h, &mut r);
        let root_ppn = ROOT >> 12;
        setup_sv39(&mut r, 1, (8 << 60) | root_ppn);
        // 4 KiB write/read success incl. unaligned offset.
        let write = h.translate(DEVID, 0x1000_0234, IOMMU_WO, &mut r).unwrap();
        assert_eq!(write.addr, TARGET + 0x234);
        assert_eq!(write.addr_mask, 0xfff);
        assert_eq!(
            h.translate(DEVID, 0x1000_0234, IOMMU_RW, &mut r)
                .unwrap()
                .addr,
            TARGET + 0x234
        );
        // Missing leaf (L1[0x100] zero).
        assert_eq!(
            h.translate(DEVID, 0x2000_0000, IOMMU_WO, &mut r),
            Err(FQ_CAUSE_WR_FAULT_S)
        );
        assert_eq!(
            h.translate(DEVID, 0x2000_0000, IOMMU_RO, &mut r),
            Err(FQ_CAUSE_RD_FAULT_S)
        );
        // Non-canonical Sv39 VA (bit 39 set, bit 38 clear): iotval2 = 0.
        assert_eq!(
            h.translate(DEVID, 0x0000_0080_0000_0000, IOMMU_WO, &mut r),
            Err(FQ_CAUSE_WR_FAULT_S)
        );
        // Leaf permission/attribute failures all yield WR_FAULT_S/RD_FAULT_S.
        for (flags, perm, expected) in [
            (0xd7 & !PTE_U, IOMMU_WO, Err(FQ_CAUSE_WR_FAULT_S)),
            (0xd7 & !PTE_A, IOMMU_WO, Err(FQ_CAUSE_WR_FAULT_S)),
            (0xd7 & !PTE_D, IOMMU_WO, Err(FQ_CAUSE_WR_FAULT_S)),
            (0xd3, IOMMU_WO, Err(FQ_CAUSE_WR_FAULT_S)),
            (0x47, IOMMU_RO, Err(FQ_CAUSE_RD_FAULT_S)), // W-only without R
            (0x4f, IOMMU_RO, Err(FQ_CAUSE_RD_FAULT_S)), // W+X without R
            ((0xd7) | PTE_RESERVED, IOMMU_WO, Err(FQ_CAUSE_WR_FAULT_S)),
            (0xd7 | (1 << 63), IOMMU_WO, Err(FQ_CAUSE_WR_FAULT_S)), // Svnapot N
        ] {
            wr_ram_u64(&mut r, L0, ((TARGET >> 12) << 10) | flags);
            assert_eq!(h.translate(DEVID, 0x1000_0000, perm, &mut r), expected);
        }
        // Read succeeds on a read-only leaf (D=1, W=0).
        wr_ram_u64(&mut r, L0, ((TARGET >> 12) << 10) | 0xd3);
        assert!(h.translate(DEVID, 0x1000_0000, IOMMU_RO, &mut r).is_ok());
        // Aligned 2 MiB superpage at L1[0] for vpn2=1 (0x4000_0000 -> 0x8000_0000) and
        // a misaligned superpage PPN that must fault.
        wr_ram_u64(&mut r, ROOT + 8, ((L1 >> 12) << 10) | 1);
        let sp_ppn = 0x8000_0000u64 >> 12;
        wr_ram_u64(&mut r, L1, (sp_ppn << 10) | 0xd7);
        let sp = h.translate(DEVID, 0x4000_1234, IOMMU_WO, &mut r).unwrap();
        assert_eq!(sp.addr, 0x8000_1234);
        assert_eq!(sp.addr_mask, 0x1f_ffff);
        wr_ram_u64(&mut r, L1, ((sp_ppn | 1) << 10) | 0xd7);
        assert_eq!(
            h.translate(DEVID, 0x4000_1234, IOMMU_WO, &mut r),
            Err(FQ_CAUSE_WR_FAULT_S)
        );
        // Root page outside RAM: page-table fetch fault (WR_FAULT 7 / RD_FAULT 5), iotval2 0.
        write_dc(&mut r, DC, 1, 0, (8 << 60) | 0x90000);
        consume_fq(&mut h, &mut r);
        assert_eq!(
            h.translate(DEVID, 0x1000_0000, IOMMU_WO, &mut r),
            Err(FQ_CAUSE_WR_FAULT)
        );
        let slot = (rd(&mut h, REG_FQT, 4) as u32 - 1) & 15;
        let (hdr, iotval, iotval2) = fault_record(&mut r, slot);
        assert_eq!((hdr & 0xfff) as u32, FQ_CAUSE_WR_FAULT);
        assert_eq!(iotval, 0x1000_0000);
        assert_eq!(iotval2, 0);
        assert_eq!(
            h.translate(DEVID, 0x1000_0000, IOMMU_RO, &mut r),
            Err(FQ_CAUSE_RD_FAULT)
        );
        // A failed leaf walk records iotval2 = iova.
        write_dc(&mut r, DC, 1, 0, (8 << 60) | root_ppn);
        consume_fq(&mut h, &mut r);
        assert_eq!(
            h.translate(DEVID, 0x2000_0000, IOMMU_WO, &mut r),
            Err(FQ_CAUSE_WR_FAULT_S)
        );
        let slot = (rd(&mut h, REG_FQT, 4) as u32 - 1) & 15;
        let (hdr, iotval, iotval2) = fault_record(&mut r, slot);
        assert_eq!((hdr & 0xfff) as u32, FQ_CAUSE_WR_FAULT_S);
        assert_eq!(iotval, 0x2000_0000);
        assert_eq!(iotval2, 0x2000_0000);
    }

    #[test]
    fn context_validation_exclusions_and_dtf_filtering() {
        let mut h = host();
        let mut r = ram();
        setup_ddt_1lvl(&mut h, &mut r);
        let root_ppn = ROOT >> 12;
        setup_sv39(&mut r, 1, (8 << 60) | root_ppn);
        let mut cases = vec![(0u64, 0u64, 0u64, FQ_CAUSE_DDT_INVALID)];
        for tc in [
            DC_TC_V | DC_TC_EN_ATS,
            DC_TC_V | DC_TC_EN_PRI,
            DC_TC_V | DC_TC_T2GPA,
            DC_TC_V | DC_TC_PDTV,
            DC_TC_V | DC_TC_PRPR,
            DC_TC_V | DC_TC_GADE,
            DC_TC_V | DC_TC_SADE,
            DC_TC_V | DC_TC_DPE,
            DC_TC_V | DC_TC_SBE,
            DC_TC_V | DC_TC_SXL,
            DC_TC_V | (1 << 12),
        ] {
            cases.push((tc, 0, (8 << 60) | root_ppn, FQ_CAUSE_DDT_MISCONFIGURED));
        }
        cases.push((1, 8 << 60, 0, FQ_CAUSE_DDT_MISCONFIGURED)); // non-BARE IOHGATP
        cases.push((1, 0, (9 << 60) | root_ppn, FQ_CAUSE_DDT_MISCONFIGURED)); // SV48 excluded
        cases.push((1, 0, (10 << 60) | root_ppn, FQ_CAUSE_DDT_MISCONFIGURED)); // SV57 excluded
        cases.push((1, 0, (11 << 60) | root_ppn, FQ_CAUSE_DDT_INVALID)); // invalid ATP mode
        for (idx, (tc, iohgatp, fsc, expected)) in cases.into_iter().enumerate() {
            write_dc(&mut r, DC, tc, iohgatp, fsc);
            consume_fq(&mut h, &mut r);
            let got = h
                .translate(DEVID, 0x1000_0000, IOMMU_WO, &mut r)
                .unwrap_err();
            assert_eq!(got, expected, "case {idx}");
            let slot = (rd(&mut h, REG_FQT, 4) as u32 - 1) & 15;
            let (hdr, iotval, iotval2) = fault_record(&mut r, slot);
            assert_eq!((hdr & 0xfff) as u32, expected, "case {idx} record");
            assert_eq!(
                (hdr >> 34 & 0x3f) as u32,
                FQ_TTYPE_UADDR_WR,
                "case {idx} ttype"
            );
            assert_eq!(hdr >> 40, u64::from(DEVID), "case {idx} did");
            assert_eq!(iotval, 0x1000_0000);
            assert_eq!(iotval2, 0);
        }
        // DTF suppresses translation faults but keeps context-fetch causes.
        write_dc(&mut r, DC, 1 | DC_TC_DTF, 0, (8 << 60) | root_ppn);
        consume_fq(&mut h, &mut r);
        let fqt_before = rd(&mut h, REG_FQT, 4);
        assert_eq!(
            h.translate(DEVID, 0x2000_0000, IOMMU_WO, &mut r),
            Err(FQ_CAUSE_WR_FAULT_S)
        );
        assert_eq!(rd(&mut h, REG_FQT, 4), fqt_before);
        write_dc(&mut r, DC, DC_TC_DTF, 0, 0);
        consume_fq(&mut h, &mut r);
        assert_eq!(
            h.translate(DEVID, 0x1000_0000, IOMMU_WO, &mut r),
            Err(FQ_CAUSE_DDT_INVALID)
        );
        assert_eq!(rd(&mut h, REG_FQT, 4), fqt_before + 1);
        // DDTP BARE translates identity for any requester.
        write_dc(&mut r, DC, 1, 0, 0);
        w64(&mut h, &mut r, REG_DDTP, 1);
        let bare = h.translate(DEVID, 0x1234_5678, IOMMU_WO, &mut r).unwrap();
        assert_eq!(bare.addr, 0x1234_5678);
    }

    #[test]
    fn translation_request_debug_and_blocked_pid() {
        let mut h = host();
        let mut r = ram();
        setup_ddt_1lvl(&mut h, &mut r);
        setup_sv39(&mut r, 1, (8 << 60) | (ROOT >> 12));
        // RW success: response = PPN << 10, GO_BUSY clears, other CTL bits stay.
        w64(&mut h, &mut r, REG_TR_REQ_IOVA, 0x1000_0000);
        w64(
            &mut h,
            &mut r,
            REG_TR_REQ_CTL,
            (u64::from(DEVID) << 40) | TR_REQ_CTL_GO_BUSY,
        );
        assert_eq!(rd(&mut h, REG_TR_RESPONSE, 8), (TARGET >> 12) << 10);
        assert_eq!(rd(&mut h, REG_TR_REQ_CTL, 8), u64::from(DEVID) << 40);
        // NW read on read-only leaf succeeds.
        wr_ram_u64(&mut r, L0, ((TARGET >> 12) << 10) | 0xd3);
        w64(&mut h, &mut r, REG_TR_REQ_IOVA, 0x1000_0000);
        w64(
            &mut h,
            &mut r,
            REG_TR_REQ_CTL,
            (u64::from(DEVID) << 40) | TR_REQ_CTL_NW | TR_REQ_CTL_GO_BUSY,
        );
        assert_eq!(rd(&mut h, REG_TR_RESPONSE, 8), (TARGET >> 12) << 10);
        assert_eq!(
            rd(&mut h, REG_TR_REQ_CTL, 8),
            (u64::from(DEVID) << 40) | TR_REQ_CTL_NW
        );
        // RW fault on read-only leaf reports actual cause in TR_RESPONSE.
        w64(&mut h, &mut r, REG_TR_REQ_IOVA, 0x1000_0000);
        w64(
            &mut h,
            &mut r,
            REG_TR_REQ_CTL,
            (u64::from(DEVID) << 40) | TR_REQ_CTL_GO_BUSY,
        );
        assert_eq!(
            rd(&mut h, REG_TR_RESPONSE, 8),
            TR_RESPONSE_FAULT | (u64::from(FQ_CAUSE_WR_FAULT_S) << 10)
        );
        let slot = (rd(&mut h, REG_FQT, 4) as u32 - 1) & 15;
        assert_eq!(
            (fault_record(&mut r, slot).0 & 0xfff) as u32,
            FQ_CAUSE_WR_FAULT_S
        );
        consume_fq(&mut h, &mut r);
        // Context fetch failure: QEMU hardcodes DMA_DISABLED<<10 in TR_RESPONSE while
        // the FQ record carries the real cause/TTYPE (blocked DID, RD because RW has RO).
        w64(
            &mut h,
            &mut r,
            REG_TR_REQ_CTL,
            (0x100u64 << 40) | TR_REQ_CTL_GO_BUSY,
        );
        assert_eq!(
            rd(&mut h, REG_TR_RESPONSE, 8),
            TR_RESPONSE_FAULT | (u64::from(FQ_CAUSE_DMA_DISABLED) << 10)
        );
        let slot = (rd(&mut h, REG_FQT, 4) as u32 - 1) & 15;
        let (hdr, _, iotval2) = fault_record(&mut r, slot);
        assert_eq!((hdr & 0xfff) as u32, FQ_CAUSE_TTYPE_BLOCKED);
        assert_eq!((hdr >> 34 & 0x3f) as u32, FQ_TTYPE_UADDR_RD);
        assert_eq!(hdr >> 40, 0x100);
        assert_eq!(iotval2, 0);
        // PID with PDTV=0: blocked; PV/PID fields populated in the fault record.
        consume_fq(&mut h, &mut r);
        w64(&mut h, &mut r, REG_TR_REQ_IOVA, 0x1000_0000);
        w64(
            &mut h,
            &mut r,
            REG_TR_REQ_CTL,
            (u64::from(DEVID) << 40) | (1 << 12) | TR_REQ_CTL_GO_BUSY,
        );
        assert_eq!(
            rd(&mut h, REG_TR_RESPONSE, 8),
            TR_RESPONSE_FAULT | (u64::from(FQ_CAUSE_DMA_DISABLED) << 10)
        );
        let slot = ((rd(&mut h, REG_FQT, 4) as u32) - 1) & 15;
        let (hdr, _, _) = fault_record(&mut r, slot);
        assert_eq!((hdr & 0xfff) as u32, FQ_CAUSE_TTYPE_BLOCKED);
        assert_eq!((hdr >> 12) & 0xfffff, 1);
        assert_eq!((hdr >> 32) & 1, 1);
        // DDTP OFF: context fetch fails and TR_RESPONSE uses DMA_DISABLED.
        w64(&mut h, &mut r, REG_DDTP, 0);
        w64(
            &mut h,
            &mut r,
            REG_TR_REQ_CTL,
            (u64::from(DEVID) << 40) | TR_REQ_CTL_GO_BUSY,
        );
        assert_eq!(
            rd(&mut h, REG_TR_RESPONSE, 8),
            TR_RESPONSE_FAULT | (u64::from(FQ_CAUSE_DMA_DISABLED) << 10)
        );
    }

    #[test]
    fn queues_masks_overflow_memfault_commands_and_ipsr() {
        let mut h = host();
        let mut r = ram();
        // CQ enable latches LOG2SZ (clamped to 12), owner register CQT becomes writable.
        w64(&mut h, &mut r, REG_CQB, ((CQ >> 12) << 10) | 31);
        assert_eq!(rd(&mut h, REG_CQB, 8) & 0x1f, 12);
        w64(&mut h, &mut r, REG_CQB, ((CQ >> 12) << 10) | 3);
        w32(&mut h, &mut r, REG_CQT, 9); // ignored before enable (register read-only)
        assert_eq!(rd(&mut h, REG_CQT, 4), 0);
        w32(&mut h, &mut r, REG_CQCSR, QUEUE_ENABLE | QUEUE_INTR_ENABLE);
        assert_eq!(rd(&mut h, REG_CQCSR, 4), 0x10003);
        // Hardware-owned CQH ignores guest writes; CQT accepts and processes commands.
        w32(&mut h, &mut r, REG_CQH, 5);
        assert_eq!(rd(&mut h, REG_CQH, 4), 0);
        let mut cmd = [0u8; 16];
        cmd[0] = 1; // IOTINVAL.VMA
        r.load(CQ, &cmd).unwrap();
        w32(&mut h, &mut r, REG_CQT, 1);
        assert_eq!(rd(&mut h, REG_CQH, 4), 1);
        // IOFENCE.C AV=1 writes the DATA word to dword1 << 2.
        let fence = 2u64 | CMD_IOFENCE_AV | (0xdead_beefu64 << 32);
        cmd = [0u8; 16];
        cmd[0..8].copy_from_slice(&fence.to_le_bytes());
        cmd[8..16].copy_from_slice(&((PQ >> 2).to_le_bytes()));
        r.load(CQ + 16, &cmd).unwrap();
        w32(&mut h, &mut r, REG_CQT, 2);
        assert_eq!(rd(&mut h, REG_CQH, 4), 2);
        let mut word = [0u8; 4];
        r.read(PQ, &mut word).unwrap();
        assert_eq!(u32::from_le_bytes(word), 0xdead_beef);
        // Illegal command sets CMD_ILL, notifies IPSR.CIP with CIE, and holds CQH.
        cmd = [0u8; 16];
        cmd[0] = 4; // ATS opcode rejected
        r.load(CQ + 32, &cmd).unwrap();
        w32(&mut h, &mut r, REG_CQT, 3);
        assert_eq!(rd(&mut h, REG_CQH, 4), 2);
        assert_eq!(
            rd(&mut h, REG_CQCSR, 4) & u64::from(CQCSR_CMD_ILL),
            u64::from(CQCSR_CMD_ILL)
        );
        assert_eq!(
            rd(&mut h, REG_IPSR, 4) & u64::from(IPSR_CIP),
            u64::from(IPSR_CIP)
        );
        // Writes to IPSR.CIP clear the pending bit; clearing CMD_ILL reprocesses the head.
        w32(&mut h, &mut r, REG_IPSR, IPSR_CIP);
        assert_eq!(rd(&mut h, REG_IPSR, 4) & u64::from(IPSR_CIP), 0);
        w32(
            &mut h,
            &mut r,
            REG_CQCSR,
            QUEUE_ENABLE | QUEUE_INTR_ENABLE | CQCSR_CMD_ILL,
        );
        assert_eq!(
            rd(&mut h, REG_CQCSR, 4) & u64::from(CQCSR_CMD_ILL),
            u64::from(CQCSR_CMD_ILL)
        );
        // Disable and re-enable resets CQH/CQT.
        w32(&mut h, &mut r, REG_CQCSR, 0);
        assert_eq!(rd(&mut h, REG_CQCSR, 4), 0);
        w32(&mut h, &mut r, REG_CQCSR, QUEUE_ENABLE);
        assert_eq!(rd(&mut h, REG_CQH, 4), 0);
        assert_eq!(rd(&mut h, REG_CQT, 4), 0);
        // FQ overflow with 2-entry queue and FQMF when the record write is outside RAM.
        setup_fqueues(&mut h, &mut r, FQ, 0);
        w64(&mut h, &mut r, REG_DDTP, 0); // OFF -> DMA_DISABLED faults
        let _ = h.translate(DEVID, 0x1000, IOMMU_WO, &mut r);
        assert_eq!(rd(&mut h, REG_FQT, 4), 1);
        let _ = h.translate(DEVID, 0x2000, IOMMU_WO, &mut r);
        assert_eq!(rd(&mut h, REG_FQT, 4), 1);
        assert_eq!(
            rd(&mut h, REG_FQCSR, 4) & u64::from(QUEUE_OVERFLOW),
            u64::from(QUEUE_OVERFLOW)
        );
        w32(&mut h, &mut r, REG_FQCSR, 0);
        setup_fqueues(&mut h, &mut r, 0x9000_0000, 0);
        let _ = h.translate(DEVID, 0x3000, IOMMU_WO, &mut r);
        assert_eq!(
            rd(&mut h, REG_FQCSR, 4) & u64::from(QUEUE_MEM_FAULT),
            u64::from(QUEUE_MEM_FAULT)
        );
        assert_eq!(rd(&mut h, REG_FQT, 4), 0);
        // PQ control enables and resets like QEMU, but never produces records.
        w64(&mut h, &mut r, REG_PQB, ((PQ >> 12) << 10) | 2);
        w32(&mut h, &mut r, REG_PQT, 0);
        w32(&mut h, &mut r, REG_PQCSR, QUEUE_ENABLE);
        assert_eq!(rd(&mut h, REG_PQCSR, 4), 0x10001);
        w32(&mut h, &mut r, REG_PQH, 2);
        assert_eq!(rd(&mut h, REG_PQH, 4), 2);
        assert_eq!(rd(&mut h, REG_PQT, 4), 0);
        w32(&mut h, &mut r, REG_ICVEC, 0x3214);
        assert_eq!(rd(&mut h, REG_ICVEC, 4), 0x3213);
    }

    #[test]
    fn irq_pulses_follow_icvec_and_clear_when_pending() {
        let mut h = host();
        let mut r = ram();
        setup_fqueues(&mut h, &mut r, FQ, 3);
        w32(&mut h, &mut r, REG_ICVEC, 0x1234); // clamped to 0x1233
        w64(&mut h, &mut r, REG_DDTP, 0);
        let _ = h.translate(DEVID, 0x1000, IOMMU_WO, &mut r);
        assert_eq!(h.take_irq_pulses(), vec![3]); // FIV nibble = 3
        assert_eq!(rd(&mut h, REG_IPSR, 4), 2);
        let _ = h.translate(DEVID, 0x2000, IOMMU_WO, &mut r);
        assert!(h.take_irq_pulses().is_empty()); // pending bit already set
        w32(&mut h, &mut r, REG_FQCSR, 0);
        // Disable FQ before notifications so pulses are not generated twice.
        w64(&mut h, &mut r, REG_DDTP, 0);
        let _ = h.translate(DEVID, 0x3000, IOMMU_WO, &mut r);
        assert!(h.take_irq_pulses().is_empty());
    }

    #[test]
    fn state_roundtrip_and_fail_closed_tamper() {
        let mut h = host();
        let mut r = ram();
        setup_fqueues(&mut h, &mut r, FQ, 3);
        w64(&mut h, &mut r, REG_CQB, ((CQ >> 12) << 10) | 3);
        w32(&mut h, &mut r, REG_CQCSR, QUEUE_ENABLE | QUEUE_INTR_ENABLE);
        w64(&mut h, &mut r, REG_PQB, ((PQ >> 12) << 10) | 2);
        w32(&mut h, &mut r, REG_PQCSR, QUEUE_ENABLE);
        // Leave a pending pulse queued.
        let mut cmd = [0u8; 16];
        cmd[0] = 4;
        r.load(CQ, &cmd).unwrap();
        w32(&mut h, &mut r, REG_CQT, 1);
        let fqt = rd(&mut h, REG_FQT, 4) as u32;
        assert_eq!(rd(&mut h, REG_IPSR, 4), u64::from(IPSR_CIP));
        let mut bytes = Vec::new();
        h.encode_state(&mut bytes).unwrap();
        let mut restored = host();
        restored.restore_state(&bytes).unwrap();
        assert_eq!(restored, h);
        assert_eq!(restored.take_irq_pulses(), h.pulses);
        // Queue owner masks are rebuilt: CQT and FQH stay writable after restore.
        restored
            .write(base() + REG_CQT as u64, 4, u64::from(fqt), &mut r)
            .unwrap();
        assert_eq!(rd(&mut restored, REG_CQT, 4) as u32, fqt);
        restored
            .write(base() + REG_FQH as u64, 4, 0, &mut r)
            .unwrap();
        // Tamper checks.
        let mut bad = bytes.clone();
        bad[0] = 2;
        assert!(host().restore_state(&bad).is_err());
        let mut bad = bytes.clone();
        bad[1] ^= 1; // CAP byte
        assert!(host().restore_state(&bad).is_err());
        let mut bad = bytes.clone();
        bad.push(0);
        assert!(host().restore_state(&bad).is_err());
        let mut bad = bytes.clone();
        let cut = bad.len() - 6;
        bad.truncate(cut);
        assert!(host().restore_state(&bad).is_err());
        // DDTP mismatch with register bytes: tag..regs start at 1, DDTP at 1+0x10.
        let mut bad = bytes.clone();
        let ddtp_at = 1 + REG_DDTP;
        bad[ddtp_at] ^= 0xf;
        assert!(host().restore_state(&bad).is_err());
        // Busy bit cannot survive in a restored queue CSR.
        let mut bad = bytes.clone();
        let csr_at = 1 + REG_FQCSR + 2;
        bad[csr_at] |= 0x02; // bit 17 = busy
        assert!(host().restore_state(&bad).is_err());
    }
}
