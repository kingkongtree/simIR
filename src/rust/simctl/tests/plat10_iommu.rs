// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! PLAT-10 IOMMU gates: the opt-in `virt-aia-pcie-iommu` board exposes the QEMU-compatible
//! RISC-V IOMMU platform device (`/soc/iommu@3010000`) and an `iommu-testdev`-compatible
//! DMA endpoint at `00:02.0`. The shared guest below runs on simIR and on QEMU 11.1.3
//! `-M virt,aia=aplic-imsic,iommu-sys=on` with the narrowed capability globals
//! (`intremap=false`, `ats=false`, `g-stage=false`, `hpm-counters=0`) as the marker oracle.
//! A simIR-only guest checks the exact capability value and recorded subset exclusions.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

const ENTRY: u64 = 0x8000_0000;
const T0: u32 = 5;
const T1: u32 = 6;
const T2: u32 = 7;
const T3: u32 = 28;
const T4: u32 = 29;
const T5: u32 = 30;
const T6: u32 = 31;

const IOMMU: u32 = 0x0301_0000;
const DMA_ECAM: u32 = 0x3001_0000;
const DMA_BAR: u32 = 0x4000_2000;
const DDT: u32 = 0x8010_0000;
const ROOT_PT: u32 = 0x8010_1000;
const L1_PT: u32 = 0x8010_2000;
const L0_PT: u32 = 0x8010_3000;
const DMA_TARGET: u32 = 0x8010_4000;
const DMA_TARGET2: u32 = 0x8010_5000;
const CQ: u32 = 0x8010_6000;
const FQ: u32 = 0x8010_7000;
const PQ: u32 = 0x8010_8000;
const SCRATCH: u32 = 0x8010_9000;

const IOMMU_CAP: u32 = 0x000;
const IOMMU_FCTL: u32 = 0x008;
const IOMMU_DDTP: u32 = 0x010;
const IOMMU_CQB: u32 = 0x018;
const IOMMU_CQH: u32 = 0x020;
const IOMMU_CQT: u32 = 0x024;
const IOMMU_FQB: u32 = 0x028;
const IOMMU_FQH: u32 = 0x030;
const IOMMU_FQT: u32 = 0x034;
const IOMMU_PQB: u32 = 0x038;
const IOMMU_PQT: u32 = 0x044;
const IOMMU_CQCSR: u32 = 0x048;
const IOMMU_FQCSR: u32 = 0x04c;
const IOMMU_PQCSR: u32 = 0x050;
const IOMMU_IPSR: u32 = 0x054;
const IOMMU_TR_REQ_IOVA: u32 = 0x258;
const IOMMU_TR_REQ_CTL: u32 = 0x260;
const IOMMU_TR_RESPONSE: u32 = 0x268;
const IOMMU_ICVEC: u32 = 0x2f8;

const DMA_TRIGGERING: u32 = 0x00;
const DMA_GVA_LO: u32 = 0x04;
const DMA_GVA_HI: u32 = 0x08;
const DMA_LEN: u32 = 0x0c;
const DMA_RESULT: u32 = 0x10;
const DMA_DBELL: u32 = 0x14;
const DMA_ATTRS: u32 = 0x18;
const DMA_GPA_LO: u32 = 0x1c;
const DMA_GPA_HI: u32 = 0x20;

const RESULT_OK: u32 = 0;
const RESULT_BUSY: u32 = 0xffff_fffe;
const ERR_TX_FAIL: u32 = 0xdead_0002;
const ERR_MISMATCH: u32 = 0xdead_0004;
const ERR_NOT_ARMED: u32 = 0xdead_0005;

fn tmp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simir-plat10-iommu-{tag}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn simctl(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_simir"))
        .args(args)
        .output()
        .expect("spawn simctl")
}

fn repo_qemu() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("repo root");
    let staged = root.join("../fvp/vendor-rem/upstream-qemu/qemu-11.1.3/build/qemu-system-riscv64");
    std::env::var_os("SIM_QEMU")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .unwrap_or(staged)
}

fn tiny_elf(entry: u64, code: &[u32]) -> Vec<u8> {
    let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    let phoff = 64u64;
    let phentsize = 56u16;
    let code_off = phoff + u64::from(phentsize);
    let mut elf = vec![0u8; code_off as usize + bytes.len()];
    elf[0..4].copy_from_slice(b"\x7fELF");
    elf[4] = 2;
    elf[5] = 1;
    elf[6] = 1;
    elf[16..18].copy_from_slice(&2u16.to_le_bytes());
    elf[18..20].copy_from_slice(&243u16.to_le_bytes());
    elf[20..24].copy_from_slice(&1u32.to_le_bytes());
    elf[24..32].copy_from_slice(&entry.to_le_bytes());
    elf[32..40].copy_from_slice(&phoff.to_le_bytes());
    elf[52..54].copy_from_slice(&64u16.to_le_bytes());
    elf[54..56].copy_from_slice(&phentsize.to_le_bytes());
    elf[56..58].copy_from_slice(&1u16.to_le_bytes());
    let ph = phoff as usize;
    elf[ph..ph + 4].copy_from_slice(&1u32.to_le_bytes());
    elf[ph + 4..ph + 8].copy_from_slice(&5u32.to_le_bytes());
    elf[ph + 8..ph + 16].copy_from_slice(&code_off.to_le_bytes());
    elf[ph + 16..ph + 24].copy_from_slice(&entry.to_le_bytes());
    elf[ph + 24..ph + 32].copy_from_slice(&entry.to_le_bytes());
    elf[ph + 32..ph + 40].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
    elf[ph + 40..ph + 48].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
    elf[ph + 48..ph + 52].copy_from_slice(&0x1000u32.to_le_bytes());
    elf[code_off as usize..].copy_from_slice(&bytes);
    elf
}

fn lui(rd: u32, imm20: u32) -> u32 {
    ((imm20 & 0xfffff) << 12) | (rd << 7) | 0x37
}

fn addi(rd: u32, rs1: u32, imm: i32) -> u32 {
    (((imm as u32) & 0xfff) << 20) | (rs1 << 15) | (rd << 7) | 0x13
}

fn andi(rd: u32, rs1: u32, imm: i32) -> u32 {
    (((imm as u32) & 0xfff) << 20) | (rs1 << 15) | (7 << 12) | (rd << 7) | 0x13
}

fn slli(rd: u32, rs1: u32, shamt: u32) -> u32 {
    ((shamt & 0x3f) << 20) | (rs1 << 15) | (1 << 12) | (rd << 7) | 0x13
}

fn srli(rd: u32, rs1: u32, shamt: u32) -> u32 {
    ((shamt & 0x3f) << 20) | (rs1 << 15) | (5 << 12) | (rd << 7) | 0x13
}

fn or(rd: u32, rs1: u32, rs2: u32) -> u32 {
    (rs2 << 20) | (rs1 << 15) | (6 << 12) | (rd << 7) | 0x33
}

fn load_op(rd: u32, rs1: u32, imm: i32, funct3: u32) -> u32 {
    (((imm as u32) & 0xfff) << 20) | (rs1 << 15) | (funct3 << 12) | (rd << 7) | 0x03
}

fn lwu(rd: u32, rs1: u32, imm: i32) -> u32 {
    load_op(rd, rs1, imm, 6)
}

fn store_op(rs2: u32, rs1: u32, imm: i32, funct3: u32) -> u32 {
    let imm = imm as u32;
    (((imm >> 5) & 0x7f) << 25)
        | (rs2 << 20)
        | (rs1 << 15)
        | (funct3 << 12)
        | ((imm & 0x1f) << 7)
        | 0x23
}

fn sw(rs2: u32, rs1: u32, imm: i32) -> u32 {
    store_op(rs2, rs1, imm, 2)
}

fn sd(rs2: u32, rs1: u32, imm: i32) -> u32 {
    store_op(rs2, rs1, imm, 3)
}

fn b_type(rs1: u32, rs2: u32, offset: i32, funct3: u32) -> u32 {
    let u = offset as u32;
    let imm12 = (u >> 12) & 1;
    let imm11 = (u >> 11) & 1;
    let imm10_5 = (u >> 5) & 0x3f;
    let imm4_1 = (u >> 1) & 0xf;
    (imm12 << 31)
        | (imm10_5 << 25)
        | (rs2 << 20)
        | (rs1 << 15)
        | (funct3 << 12)
        | (imm4_1 << 8)
        | (imm11 << 7)
        | 0x63
}

fn j_type(rd: u32, offset: i32) -> u32 {
    let u = offset as u32;
    let imm20 = (u >> 20) & 1;
    let imm10_1 = (u >> 1) & 0x3ff;
    let imm11 = (u >> 11) & 1;
    let imm19_12 = (u >> 12) & 0xff;
    (imm20 << 31) | (imm10_1 << 21) | (imm11 << 20) | (imm19_12 << 12) | (rd << 7) | 0x6f
}

const BNE: u32 = 1;

struct Asm {
    code: Vec<u32>,
    labels: HashMap<&'static str, usize>,
    branches: Vec<(usize, u32, u32, u32, &'static str)>,
}

impl Asm {
    fn new() -> Self {
        Self {
            code: Vec::new(),
            labels: HashMap::new(),
            branches: Vec::new(),
        }
    }

    fn emit(&mut self, word: u32) {
        self.code.push(word);
    }

    fn label(&mut self, name: &'static str) {
        assert!(self.labels.insert(name, self.code.len()).is_none());
    }

    fn li(&mut self, rd: u32, value: u32) {
        let raw_low = (value & 0xfff) as i32;
        let low = if raw_low >= 0x800 {
            raw_low - 0x1000
        } else {
            raw_low
        };
        let high = (value.wrapping_sub(low as u32) >> 12) & 0xfffff;
        self.emit(lui(rd, high));
        if low != 0 {
            self.emit(addi(rd, rd, low));
        }
    }

    fn li_zext32(&mut self, rd: u32, value: u32) {
        self.li(rd, value);
        self.emit(slli(rd, rd, 32));
        self.emit(srli(rd, rd, 32));
    }

    fn addr(&mut self, rd: u32, value: u32) {
        self.li_zext32(rd, value);
    }

    fn branch(&mut self, funct3: u32, rs1: u32, rs2: u32, label: &'static str) {
        assert_eq!(funct3, BNE, "only != branches to fail are used");
        let idx = self.code.len();
        // Inverted BEQ skips the following JAL; JAL reaches the whole guest image.
        self.emit(b_type(rs1, rs2, 8, 0));
        self.emit(0);
        self.branches.push((idx, funct3, rs1, rs2, label));
    }

    fn expect_eq_small(&mut self, rd: u32, expected: u32) {
        self.li(T5, expected);
        self.branch(BNE, rd, T5, "fail");
    }

    fn expect_eq_word(&mut self, rd: u32, expected: u32) {
        self.li_zext32(T5, expected);
        self.branch(BNE, rd, T5, "fail");
    }

    fn finish(mut self, fail_label: &'static str) -> Vec<u32> {
        let _ = *self.labels.get(fail_label).expect("fail label");
        for (idx, _funct3, rs1, rs2, label) in self.branches {
            let label_idx = *self.labels.get(label).expect("branch label");
            let offset = (label_idx as i32 - (idx as i32 + 1)) * 4;
            assert!(
                (-1_048_576..=1_048_574).contains(&offset),
                "jal out of range"
            );
            self.code[idx] = b_type(rs1, rs2, 8, 0);
            self.code[idx + 1] = j_type(0, offset);
        }
        self.code
    }
}

fn finish_pass_fail(a: &mut Asm) {
    a.li(T6, 0x0010_0000);
    a.li(T5, 0x5555);
    a.emit(sw(T5, T6, 0));
    a.label("spin_pass");
    a.emit(0x0000_006f);
    a.label("fail");
    a.li(T6, 0x0010_0000);
    // High status word carries a nonzero QEMU guest-panic exit code (1).
    a.li(T5, 0x0001_3333);
    a.emit(sw(T5, T6, 0));
    a.label("spin_fail");
    a.emit(0x0000_006f);
}

impl Asm {
    /// Store a 32-bit constant at `[base + off]` via T5.
    fn store_u32(&mut self, base: u32, off: i32, value: u32) {
        self.li(T5, value);
        self.emit(sw(T5, base, off));
    }

    /// Store a 64-bit constant split into little-endian low/high 32-bit words.
    fn store_u64(&mut self, base: u32, off: i32, lo: u32, hi: u32) {
        self.store_u32(base, off, lo);
        self.store_u32(base, off + 4, hi);
    }

    fn expect_zero(&mut self, rd: u32) {
        self.li(T5, 0);
        self.branch(BNE, rd, T5, "fail");
    }
}

fn io_store64(a: &mut Asm, reg: u32, lo: u32, hi: u32) {
    a.li_zext32(T1, lo);
    if hi != 0 {
        a.li_zext32(T2, hi);
        a.emit(slli(T2, T2, 32));
        a.emit(or(T1, T1, T2));
    }
    a.emit(sd(T1, T0, reg as i32));
}

fn io_load32_expect(a: &mut Asm, reg: u32, expected: u32, exact: bool) {
    a.emit(lwu(T1, T0, reg as i32));
    if exact {
        a.expect_eq_word(T1, expected);
    } else {
        a.expect_eq_small(T1, expected);
    }
}

fn dma_reg_write(a: &mut Asm, off: u32, value: u32) {
    a.li(T1, value);
    a.emit(sw(T1, T4, off as i32));
}

fn dma_setup(a: &mut Asm, gva: u32, gpa: u32, len: u32) {
    a.addr(T1, gva);
    a.emit(sw(T1, T4, DMA_GVA_LO as i32));
    a.li(T1, 0);
    a.emit(sw(T1, T4, DMA_GVA_HI as i32));
    a.addr(T1, gpa);
    a.emit(sw(T1, T4, DMA_GPA_LO as i32));
    a.li(T1, 0);
    a.emit(sw(T1, T4, DMA_GPA_HI as i32));
    a.li(T1, len);
    a.emit(sw(T1, T4, DMA_LEN as i32));
}

fn dma_run(a: &mut Asm, expected: u32) {
    a.li(T1, 1);
    a.emit(sw(T1, T4, DMA_DBELL as i32));
    a.emit(lwu(T1, T4, DMA_RESULT as i32));
    a.expect_eq_word(T1, RESULT_BUSY);
    a.emit(lwu(T1, T4, DMA_TRIGGERING as i32));
    a.expect_zero(T1);
    a.emit(lwu(T1, T4, DMA_RESULT as i32));
    a.expect_eq_word(T1, expected);
}

/// Check the fault-queue record at slot `idx` (FQ + idx*32), assert the tail advanced to
/// `idx + 1`, and consume it by writing FQH. T3 holds the FQ base.
fn fq_check(a: &mut Asm, idx: u32, hdr_lo: u32, hdr_hi: u32, iotval_lo: u32, iotval2_lo: u32) {
    a.emit(lwu(T1, T0, IOMMU_FQT as i32));
    a.expect_eq_small(T1, idx + 1);
    a.emit(sw(T1, T0, IOMMU_FQH as i32));
    a.addr(T2, FQ + idx * 32);
    a.emit(lwu(T1, T2, 0));
    a.expect_eq_word(T1, hdr_lo);
    a.emit(lwu(T1, T2, 4));
    a.expect_eq_word(T1, hdr_hi);
    a.emit(lwu(T1, T2, 16));
    a.expect_eq_word(T1, iotval_lo);
    a.emit(lwu(T1, T2, 20));
    a.expect_zero(T1);
    a.emit(lwu(T1, T2, 24));
    a.expect_eq_word(T1, iotval2_lo);
    a.emit(lwu(T1, T2, 28));
    a.expect_zero(T1);
}

fn cq_push(a: &mut Asm, idx: u32, d0_lo: u32, d0_hi: u32, d1_lo: u32, d1_hi: u32) {
    // T3 holds the CQ base in command-queue tests.
    a.store_u64(T3, (idx * 16) as i32, d0_lo, d0_hi);
    a.store_u64(T3, (idx * 16 + 8) as i32, d1_lo, d1_hi);
}

/// Invalidate all S-stage IOT entries and cached device contexts with commands at CQ
/// slots `idx` and `idx + 1`, then advance CQT past both.
fn inval_all(a: &mut Asm, idx: u32) {
    a.addr(T3, CQ);
    cq_push(a, idx, 1, 0, 0, 0);
    cq_push(a, idx + 1, 3, 0, 0, 0);
    a.li(T1, idx + 2);
    a.emit(sw(T1, T0, IOMMU_CQT as i32));
    a.emit(lwu(T1, T0, IOMMU_CQH as i32));
    a.expect_eq_small(T1, idx + 2);
}

fn build_shared_guest() -> Vec<u8> {
    let mut a = Asm::new();
    a.addr(T0, IOMMU);
    // CAP subset: version 0x10, SV39, DBG, PASS=56 (low 6 bits of high word).
    a.emit(lwu(T1, T0, IOMMU_CAP as i32));
    a.emit(andi(T2, T1, 0xff));
    a.expect_eq_small(T2, 0x10);
    a.emit(srli(T2, T1, 9));
    a.emit(andi(T2, T2, 1));
    a.expect_eq_small(T2, 1);
    a.emit(srli(T2, T1, 31));
    a.expect_eq_small(T2, 1);
    a.emit(lwu(T1, T0, (IOMMU_CAP + 4) as i32));
    a.emit(andi(T2, T1, 0x3f));
    a.expect_eq_small(T2, 0x38);
    // FCTL: write WSI=1 and read it back (QEMU reset 0, simIR RO 1).
    a.li(T1, 2);
    a.emit(sw(T1, T0, IOMMU_FCTL as i32));
    a.emit(lwu(T1, T0, IOMMU_FCTL as i32));
    a.expect_eq_small(T1, 2);
    // Reset state: DDTP OFF/busy 0, queue CSRs zero, IPSR zero.
    a.emit(lwu(T1, T0, IOMMU_DDTP as i32));
    a.expect_zero(T1);
    for reg in [IOMMU_CQCSR, IOMMU_FQCSR, IOMMU_PQCSR, IOMMU_IPSR] {
        a.emit(lwu(T1, T0, reg as i32));
        a.expect_zero(T1);
    }
    // ICVEC: 0x3333 available nibbles (two writable bits per vector).
    a.li(T1, 0xffff);
    a.emit(sw(T1, T0, IOMMU_ICVEC as i32));
    a.emit(lwu(T1, T0, IOMMU_ICVEC as i32));
    a.expect_eq_word(T1, 0x3333);
    a.emit(lwu(T1, T0, (IOMMU_ICVEC + 4) as i32));
    a.expect_zero(T1);

    // Enable CQ, FQ, PQ: 16 entries each (LOG2SZ=3), bases at CQ/FQ/PQ.
    io_store64(&mut a, IOMMU_CQB, ((CQ >> 12) << 10) | 3, 0);
    a.li(T1, 0);
    a.emit(sw(T1, T0, IOMMU_CQT as i32));
    a.li(T1, 1);
    a.emit(sw(T1, T0, IOMMU_CQCSR as i32));
    io_load32_expect(&mut a, IOMMU_CQCSR, 0x10001, true);
    io_store64(&mut a, IOMMU_FQB, ((FQ >> 12) << 10) | 3, 0);
    a.li(T1, 0);
    a.emit(sw(T1, T0, IOMMU_FQT as i32));
    a.li(T1, 1);
    a.emit(sw(T1, T0, IOMMU_FQCSR as i32));
    io_load32_expect(&mut a, IOMMU_FQCSR, 0x10001, true);
    io_store64(&mut a, IOMMU_PQB, ((PQ >> 12) << 10) | 3, 0);
    a.li(T1, 0);
    a.emit(sw(T1, T0, IOMMU_PQT as i32));
    a.li(T1, 1);
    a.emit(sw(T1, T0, IOMMU_PQCSR as i32));
    io_load32_expect(&mut a, IOMMU_PQCSR, 0x10001, true);
    // Enable fault-queue interrupts so notify sets IPSR.FIP.
    a.li(T1, 3);
    a.emit(sw(T1, T0, IOMMU_FQCSR as i32));
    io_load32_expect(&mut a, IOMMU_FQCSR, 0x10003, true);

    // DMA endpoint 00:02.0 (QEMU iommu-testdev): identity, BAR sizing/assignment.
    a.addr(T3, DMA_ECAM);
    a.emit(lwu(T1, T3, 0x00));
    a.expect_eq_word(T1, 0x0005_1b36);
    a.emit(lwu(T1, T3, 0x08));
    a.expect_eq_word(T1, 0x00ff_0000);
    a.li(T1, 0xffff_ffff);
    a.emit(sw(T1, T3, 0x10));
    a.emit(lwu(T1, T3, 0x10));
    a.expect_eq_word(T1, 0xffff_f000);
    a.li(T1, DMA_BAR);
    a.emit(sw(T1, T3, 0x10));
    a.li(T1, 2);
    a.emit(sw(T1, T3, 0x04));
    a.addr(T4, DMA_BAR);
    a.emit(lwu(T1, T4, DMA_ATTRS as i32));
    a.expect_eq_small(T1, 2);
    a.emit(lwu(T1, T4, DMA_RESULT as i32));
    a.expect_eq_word(T1, 0xffff_ffff);
    // Triggering while unarmed reports NOT_ARMED.
    a.emit(lwu(T1, T4, DMA_TRIGGERING as i32));
    a.expect_zero(T1);
    a.emit(lwu(T1, T4, DMA_RESULT as i32));
    a.expect_eq_word(T1, ERR_NOT_ARMED);

    // DDTP OFF: DMA write faults with DMA_DISABLED (256) into FQ slot 0.
    dma_setup(&mut a, 0x1000_0000, 0, 4);
    dma_run(&mut a, ERR_TX_FAIL);
    a.addr(T3, FQ);
    fq_check(&mut a, 0, 256, 0x1000 | (3 << 2), 0x1000_0000, 0);
    // IPSR.FIP set by the fault notification; writing 2 clears it (no overflow/memfault).
    io_load32_expect(&mut a, IOMMU_IPSR, 2, false);
    a.li(T1, 2);
    a.emit(sw(T1, T0, IOMMU_IPSR as i32));
    io_load32_expect(&mut a, IOMMU_IPSR, 0, false);

    // DDTP transitions: OFF -> 1LVL with DDT page; 1LVL -> 3LVL is rejected.
    io_store64(&mut a, IOMMU_DDTP, ((DDT >> 12) << 10) | 2, 0);
    io_load32_expect(&mut a, IOMMU_DDTP, ((DDT >> 12) << 10) | 2, true);
    a.emit(lwu(T1, T0, (IOMMU_DDTP + 4) as i32));
    a.expect_zero(T1);
    io_store64(&mut a, IOMMU_DDTP, ((DDT >> 12) << 10) | 4, 0);
    io_load32_expect(&mut a, IOMMU_DDTP, ((DDT >> 12) << 10) | 2, true);

    // Device context at DDT + 0x10*32 = DDT + 0x200: TC.V=1, IOHGATP=BARE,
    // FSC=SV39 with root page ROOT_PT.
    a.addr(T3, DDT + 0x200);
    a.store_u64(T3, 0, 1, 0);
    a.store_u64(T3, 8, 0, 0);
    a.store_u64(T3, 16, 0, 0);
    a.store_u64(T3, 24, ROOT_PT >> 12, 8 << 28);

    // Sv39 tables: ROOT[0] -> L1; L1[0x80] -> L0; L0[0] -> DMA_TARGET RW;
    // L1[0x100] -> L0; L0[1] -> DMA_TARGET2 read-only; L1[0x180] stays zero.
    a.addr(T3, ROOT_PT);
    a.store_u64(T3, 0, ((L1_PT >> 12) << 10) | 1, 0);
    a.addr(T3, L1_PT + 0x400);
    a.store_u64(T3, 0, ((L0_PT >> 12) << 10) | 1, 0);
    a.addr(T3, L1_PT + 0x800);
    a.store_u64(T3, 0, ((L0_PT >> 12) << 10) | 1, 0);
    a.addr(T3, L0_PT);
    a.store_u64(T3, 0, ((DMA_TARGET >> 12) << 10) | 0xd7, 0);
    a.store_u64(T3, 8, ((DMA_TARGET2 >> 12) << 10) | 0xd3, 0);

    // Positive DMA: 8-byte pattern through the Sv39 mapping to DMA_TARGET.
    dma_setup(&mut a, 0x1000_0000, DMA_TARGET, 8);
    dma_run(&mut a, RESULT_OK);
    a.addr(T2, DMA_TARGET);
    a.emit(lwu(T1, T2, 0));
    a.expect_eq_word(T1, 0x1234_5678);
    a.emit(lwu(T1, T2, 4));
    a.expect_eq_word(T1, 0x1234_5678);
    a.emit(lwu(T1, T0, IOMMU_FQT as i32));
    a.expect_eq_small(T1, 1);
    // Mismatched physical GPA: translation succeeds, readback disagrees.
    dma_setup(&mut a, 0x1000_0004, DMA_TARGET + 0x100, 4);
    dma_run(&mut a, ERR_MISMATCH);
    a.emit(lwu(T1, T0, IOMMU_FQT as i32));
    a.expect_eq_small(T1, 1);

    // Unmapped IOVA (L1[0x180] invalid): WR_FAULT_S (15), TTYPE UADDR_WR (3).
    a.addr(T3, FQ);
    dma_setup(&mut a, 0x3000_0000, 0, 4);
    dma_run(&mut a, ERR_TX_FAIL);
    fq_check(&mut a, 1, 15, 0x1000 | (3 << 2), 0x3000_0000, 0x3000_0000);
    // Read-only leaf: write access fails with WR_FAULT_S.
    dma_setup(&mut a, 0x2000_1000, 0, 4);
    dma_run(&mut a, ERR_TX_FAIL);
    fq_check(&mut a, 2, 15, 0x1000 | (3 << 2), 0x2000_1000, 0x2000_1000);

    // Context TC.V = 0: DDT_INVALID (258). Spec software flushes the QEMU oracle caches
    // with IOTINVAL.VMA + IODIR.INVAL_DDT before reusing the device ID and IOVA.
    a.addr(T3, DDT + 0x200);
    a.store_u64(T3, 0, 0, 0);
    inval_all(&mut a, 0);
    a.addr(T3, FQ);
    dma_setup(&mut a, 0x1000_0000, 0, 4);
    dma_run(&mut a, ERR_TX_FAIL);
    fq_check(&mut a, 3, 258, 0x1000 | (3 << 2), 0x1000_0000, 0);
    // Reserved TC bit 12 set: DDT_MISCONFIGURED (259).
    a.addr(T3, DDT + 0x200);
    a.store_u64(T3, 0, 0x1001, 0);
    inval_all(&mut a, 2);
    a.addr(T3, FQ);
    dma_setup(&mut a, 0x1000_0000, 0, 4);
    dma_run(&mut a, ERR_TX_FAIL);
    fq_check(&mut a, 4, 259, 0x1000 | (3 << 2), 0x1000_0000, 0);
    a.addr(T3, DDT + 0x200);
    a.store_u64(T3, 0, 1, 0);
    inval_all(&mut a, 4);

    // Endpoint edge results: zero length is BAD_LEN; inconsistent attrs is BAD_ATTRS.
    dma_setup(&mut a, 0x1000_0000, 0, 0);
    dma_run(&mut a, 0xdead_0001);
    dma_setup(&mut a, 0x1000_0000, 0, 4);
    dma_reg_write(&mut a, DMA_ATTRS, 8);
    dma_run(&mut a, 0xdead_0006);
    dma_reg_write(&mut a, DMA_ATTRS, 2);

    // Translation-request debug: success (write and NW read) and fault paths.
    a.addr(T3, FQ);
    // (a) RW translation of 0x1000_0000 -> DMA_TARGET PPN << 10 = 0x20041000.
    a.addr(T1, 0x1000_0000);
    a.emit(sd(T1, T0, IOMMU_TR_REQ_IOVA as i32));
    a.li(T1, 0x10);
    a.emit(slli(T1, T1, 40));
    a.emit(addi(T1, T1, 1));
    a.emit(sd(T1, T0, IOMMU_TR_REQ_CTL as i32));
    a.emit(lwu(T1, T0, IOMMU_TR_RESPONSE as i32));
    a.expect_eq_word(T1, 0x2004_1000);
    a.emit(lwu(T1, T0, (IOMMU_TR_RESPONSE + 4) as i32));
    a.expect_zero(T1);
    a.emit(lwu(T1, T0, IOMMU_TR_REQ_CTL as i32));
    a.expect_zero(T1);
    a.emit(lwu(T1, T0, (IOMMU_TR_REQ_CTL + 4) as i32));
    a.expect_eq_small(T1, 0x1000);
    // (b) Read-only (NW) translation of 0x2000_1000 succeeds.
    a.addr(T1, 0x2000_1000);
    a.emit(sd(T1, T0, IOMMU_TR_REQ_IOVA as i32));
    a.li(T1, 0x10);
    a.emit(slli(T1, T1, 40));
    a.li(T2, 8);
    a.emit(or(T1, T1, T2));
    a.emit(addi(T1, T1, 1));
    a.emit(sd(T1, T0, IOMMU_TR_REQ_CTL as i32));
    a.emit(lwu(T1, T0, IOMMU_TR_RESPONSE as i32));
    a.expect_eq_word(T1, 0x2004_1400);
    a.emit(lwu(T1, T0, IOMMU_TR_REQ_CTL as i32));
    a.expect_eq_small(T1, 8);
    // (c) RW translation of the read-only mapping faults WR_FAULT_S (15).
    a.addr(T1, 0x2000_1000);
    a.emit(sd(T1, T0, IOMMU_TR_REQ_IOVA as i32));
    a.li(T1, 0x10);
    a.emit(slli(T1, T1, 40));
    a.emit(addi(T1, T1, 1));
    a.emit(sd(T1, T0, IOMMU_TR_REQ_CTL as i32));
    a.emit(lwu(T1, T0, IOMMU_TR_RESPONSE as i32));
    a.expect_eq_word(T1, 0x3c01);
    fq_check(&mut a, 5, 15, 0x1000 | (3 << 2), 0x2000_1000, 0x2000_1000);
    // (d) DID 0x100 is outside 1LVL: TTYPE_BLOCKED (260), TR response hardcodes
    // DMA_DISABLED << 10 (QEMU quirk), record TTYPE is UADDR_RD because RW has RO.
    a.addr(T3, FQ);
    a.addr(T1, 0x1000_0000);
    a.emit(sd(T1, T0, IOMMU_TR_REQ_IOVA as i32));
    a.li(T1, 0x100);
    a.emit(slli(T1, T1, 40));
    a.emit(addi(T1, T1, 1));
    a.emit(sd(T1, T0, IOMMU_TR_REQ_CTL as i32));
    a.emit(lwu(T1, T0, IOMMU_TR_RESPONSE as i32));
    a.expect_eq_word(T1, 0x0004_0001);
    fq_check(&mut a, 6, 260, 0x10008, 0x1000_0000, 0);
    // (e) Nonzero PID with PDTV=0 is blocked and reports PV/PID in the record.
    a.addr(T3, FQ);
    a.addr(T1, 0x1000_0000);
    a.emit(sd(T1, T0, IOMMU_TR_REQ_IOVA as i32));
    a.li(T1, 0x10);
    a.emit(slli(T1, T1, 40));
    a.li(T2, 0x1000);
    a.emit(or(T1, T1, T2));
    a.emit(addi(T1, T1, 1));
    a.emit(sd(T1, T0, IOMMU_TR_REQ_CTL as i32));
    a.emit(lwu(T1, T0, IOMMU_TR_RESPONSE as i32));
    a.expect_eq_word(T1, 0x0004_0001);
    a.emit(lwu(T1, T0, (IOMMU_TR_REQ_CTL + 4) as i32));
    a.expect_eq_small(T1, 0x1000);
    fq_check(&mut a, 7, 0x1104, 0x1009, 0x1000_0000, 0);

    // Reset the command queue head/tail before the dedicated command tests.
    a.li(T1, 0);
    a.emit(sw(T1, T0, IOMMU_CQCSR as i32));
    io_load32_expect(&mut a, IOMMU_CQCSR, 0, false);
    a.li(T1, 1);
    a.emit(sw(T1, T0, IOMMU_CQCSR as i32));
    io_load32_expect(&mut a, IOMMU_CQCSR, 0x10001, true);
    io_load32_expect(&mut a, IOMMU_CQH, 0, false);

    // Command queue: IOTINVAL.VMA, IOFENCE.C (AV write), IODIR.DDT, IODIR.PDT(DV=1),
    // then an illegal ATS command sets CMD_ILL without advancing the head.
    a.addr(T3, CQ);
    cq_push(&mut a, 0, 1, 0, 0, 0);
    a.li(T1, 1);
    a.emit(sw(T1, T0, IOMMU_CQT as i32));
    io_load32_expect(&mut a, IOMMU_CQH, 1, false);
    cq_push(&mut a, 1, 0x402, 0xdead_beef, SCRATCH >> 2, 0);
    a.li(T1, 2);
    a.emit(sw(T1, T0, IOMMU_CQT as i32));
    io_load32_expect(&mut a, IOMMU_CQH, 2, false);
    a.addr(T2, SCRATCH);
    a.emit(lwu(T1, T2, 0));
    a.expect_eq_word(T1, 0xdead_beef);
    cq_push(&mut a, 2, 3, 0, 0, 0);
    a.li(T1, 3);
    a.emit(sw(T1, T0, IOMMU_CQT as i32));
    io_load32_expect(&mut a, IOMMU_CQH, 3, false);
    cq_push(&mut a, 3, 0x83, 2, 0, 0);
    a.li(T1, 4);
    a.emit(sw(T1, T0, IOMMU_CQT as i32));
    io_load32_expect(&mut a, IOMMU_CQH, 4, false);
    cq_push(&mut a, 4, 4, 0, 0, 0);
    a.li(T1, 5);
    a.emit(sw(T1, T0, IOMMU_CQT as i32));
    io_load32_expect(&mut a, IOMMU_CQH, 4, false);
    io_load32_expect(&mut a, IOMMU_CQCSR, 0x10401, true);
    a.li(T1, 0);
    a.emit(sw(T1, T0, IOMMU_CQCSR as i32));
    io_load32_expect(&mut a, IOMMU_CQCSR, 0, false);
    a.li(T1, 1);
    a.emit(sw(T1, T0, IOMMU_CQCSR as i32));
    io_load32_expect(&mut a, IOMMU_CQCSR, 0x10001, true);
    io_load32_expect(&mut a, IOMMU_CQH, 0, false);
    io_load32_expect(&mut a, IOMMU_CQT, 0, false);

    // Fault-queue overflow: reconfigure FQ to 2 entries; two faults with the head held
    // at zero set FQOF, notify FIP, and keep FQT at 1.
    a.li(T1, 0);
    a.emit(sw(T1, T0, IOMMU_FQCSR as i32));
    io_load32_expect(&mut a, IOMMU_FQCSR, 0, false);
    io_store64(&mut a, IOMMU_FQB, (FQ >> 12) << 10, 0);
    a.li(T1, 3);
    a.emit(sw(T1, T0, IOMMU_FQCSR as i32));
    io_load32_expect(&mut a, IOMMU_FQCSR, 0x10003, true);
    dma_setup(&mut a, 0x3000_0000, 0, 4);
    dma_run(&mut a, ERR_TX_FAIL);
    a.emit(lwu(T1, T0, IOMMU_FQT as i32));
    a.expect_eq_small(T1, 1);
    a.addr(T2, FQ);
    a.emit(lwu(T1, T2, 0));
    a.expect_eq_word(T1, 15);
    a.emit(lwu(T1, T2, 4));
    a.expect_eq_word(T1, 0x100c);
    io_load32_expect(&mut a, IOMMU_IPSR, 2, false);
    dma_setup(&mut a, 0x3000_0000, 0, 4);
    dma_run(&mut a, ERR_TX_FAIL);
    a.emit(lwu(T1, T0, IOMMU_FQT as i32));
    a.expect_eq_small(T1, 1);
    io_load32_expect(&mut a, IOMMU_FQCSR, 0x10203, true);
    io_load32_expect(&mut a, IOMMU_IPSR, 2, false);
    // Writing 1 to IPSR.FIP clears the pending bit (W1C regardless of FQOF).
    a.li(T1, 2);
    a.emit(sw(T1, T0, IOMMU_IPSR as i32));
    io_load32_expect(&mut a, IOMMU_IPSR, 0, false);
    a.li(T1, 0x203);
    a.emit(sw(T1, T0, IOMMU_FQCSR as i32));
    io_load32_expect(&mut a, IOMMU_FQCSR, 0x10003, true);
    a.li(T1, 2);
    a.emit(sw(T1, T0, IOMMU_IPSR as i32));
    io_load32_expect(&mut a, IOMMU_IPSR, 0, false);

    // DDTP BARE bypasses translation (identity write), then returns to OFF.
    io_store64(&mut a, IOMMU_DDTP, 1, 0);
    io_load32_expect(&mut a, IOMMU_DDTP, 1, false);
    inval_all(&mut a, 0);
    dma_setup(&mut a, DMA_TARGET2, DMA_TARGET2, 4);
    dma_run(&mut a, RESULT_OK);
    a.addr(T2, DMA_TARGET2);
    a.emit(lwu(T1, T2, 0));
    a.expect_eq_word(T1, 0x1234_5678);
    io_store64(&mut a, IOMMU_DDTP, 0, 0);
    io_load32_expect(&mut a, IOMMU_DDTP, 0, false);

    finish_pass_fail(&mut a);
    tiny_elf(ENTRY, &a.finish("fail"))
}

fn build_simir_cap_guest() -> Vec<u8> {
    let mut a = Asm::new();
    a.addr(T0, IOMMU);
    // Exact subset CAP value (0x0000_0038_9000_0210): excluded bits are all zero.
    a.emit(lwu(T1, T0, IOMMU_CAP as i32));
    a.expect_eq_word(T1, 0x9000_0210);
    a.emit(lwu(T1, T0, (IOMMU_CAP + 4) as i32));
    a.expect_eq_word(T1, 0x38);
    // FCTL.WSI is read-only 1 for IGS=WSI: writes are ignored.
    a.li(T1, 0xffff_ffff);
    a.emit(sw(T1, T0, IOMMU_FCTL as i32));
    a.emit(lwu(T1, T0, IOMMU_FCTL as i32));
    a.expect_eq_small(T1, 2);
    a.li(T1, 0);
    a.emit(sw(T1, T0, IOMMU_FCTL as i32));
    a.emit(lwu(T1, T0, IOMMU_FCTL as i32));
    a.expect_eq_small(T1, 2);
    // HPM registers are RAZ/WI (no HPM capability).
    a.li(T1, 0xffff_ffff);
    a.emit(sw(T1, T0, 0x05c));
    a.emit(sw(T1, T0, 0x060));
    a.emit(lwu(T1, T0, 0x058));
    a.expect_zero(T1);
    a.emit(lwu(T1, T0, 0x05c));
    a.expect_zero(T1);
    a.emit(lwu(T1, T0, 0x060));
    a.expect_zero(T1);
    // MSI configuration table region is RAZ/WI (MSI generation excluded).
    a.li(T1, 0x1234_5678);
    a.emit(sw(T1, T0, 0x300));
    a.emit(lwu(T1, T0, 0x300));
    a.expect_zero(T1);
    // CQB.LOG2SZ is clamped to 12 (queue sizes above 2^13 entries are unsupported).
    io_store64(&mut a, IOMMU_CQB, ((CQ >> 12) << 10) | 31, 0);
    io_load32_expect(&mut a, IOMMU_CQB, ((CQ >> 12) << 10) | 12, true);
    // Unknown DDTP mode (5) from OFF is rejected and leaves DDTP unchanged.
    io_store64(&mut a, IOMMU_DDTP, 5, 0);
    io_load32_expect(&mut a, IOMMU_DDTP, 0, false);
    finish_pass_fail(&mut a);
    tiny_elf(ENTRY, &a.finish("fail"))
}

#[test]
fn iommu_shared_guest_matches_qemu_iommu_testdev() {
    let dir = tmp_dir("shared");
    let elf = dir.join("shared.elf");
    fs::write(&elf, build_shared_guest()).unwrap();
    let path = elf.to_str().unwrap();
    let simir = simctl(&[
        "run",
        path,
        "--board",
        "virt-aia-pcie-iommu",
        "--profile",
        "aia",
        "--max-steps",
        "200000",
    ]);
    let simir_err = String::from_utf8_lossy(&simir.stderr);
    assert!(
        simir.status.success() && simir_err.contains("PASS"),
        "simIR IOMMU guest must pass: {simir_err}"
    );
    let qemu = repo_qemu();
    if !qemu.is_file() {
        eprintln!("SKIP QEMU oracle: QEMU 11.1.3 not at {}", qemu.display());
        return;
    }
    let output = Command::new(&qemu)
        .args([
            "-machine",
            "virt,aia=aplic-imsic,iommu-sys=on",
            "-global",
            "riscv-iommu-device.intremap=false",
            "-global",
            "riscv-iommu-device.ats=false",
            "-global",
            "riscv-iommu-device.g-stage=false",
            "-global",
            "riscv-iommu-device.hpm-counters=0",
            "-device",
            "iommu-testdev,addr=2.0",
            "-device",
            "pci-testdev,addr=1.0",
            "-cpu",
            "rv64",
            "-m",
            "128M",
            "-bios",
            "none",
            "-kernel",
            path,
            "-display",
            "none",
            "-monitor",
            "none",
            "-serial",
            "none",
            "-no-reboot",
        ])
        .output()
        .expect("spawn QEMU 11.1.3");
    assert!(
        output.status.success(),
        "QEMU 11.1.3 iommu-testdev guest must pass: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn iommu_capability_subset_and_exclusions_only_on_opt_in_board() {
    let dir = tmp_dir("cap");
    let elf = dir.join("cap.elf");
    fs::write(&elf, build_simir_cap_guest()).unwrap();
    let path = elf.to_str().unwrap();
    let simir = simctl(&[
        "run",
        path,
        "--board",
        "virt-aia-pcie-iommu",
        "--profile",
        "aia",
        "--max-steps",
        "20000",
    ]);
    let simir_err = String::from_utf8_lossy(&simir.stderr);
    assert!(
        simir.status.success() && simir_err.contains("PASS"),
        "simIR IOMMU capability guest must pass: {simir_err}"
    );
    // Frozen boards without the IOMMU node trap on the first MMIO access.
    let pcie = simctl(&[
        "run",
        path,
        "--board",
        "virt-aia-pcie",
        "--profile",
        "aia",
        "--max-steps",
        "64",
    ]);
    assert_ne!(pcie.status.code(), Some(0));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn iommu_guest_resumes_from_mid_run_checkpoint() {
    let dir = tmp_dir("ckpt");
    let elf = dir.join("shared.elf");
    fs::write(&elf, build_shared_guest()).unwrap();
    let path = elf.to_str().unwrap();
    let ckpt = dir.join("mid.ckpt");
    let ckpt_str = ckpt.to_str().unwrap();
    let save = simctl(&[
        "run",
        path,
        "--board",
        "virt-aia-pcie-iommu",
        "--profile",
        "aia",
        "--max-steps",
        "1200",
        "--checkpoint-at",
        "600",
        "--checkpoint-out",
        ckpt_str,
    ]);
    assert!(
        save.status.success(),
        "checkpoint save must succeed: {}",
        String::from_utf8_lossy(&save.stderr)
    );
    let resume = simctl(&[
        "run",
        path,
        "--board",
        "virt-aia-pcie-iommu",
        "--profile",
        "aia",
        "--max-steps",
        "200000",
        "--checkpoint-in",
        ckpt_str,
    ]);
    let resume_err = String::from_utf8_lossy(&resume.stderr);
    assert!(
        resume.status.success() && resume_err.contains("PASS"),
        "resumed IOMMU guest must pass: {resume_err}"
    );
    fs::remove_dir_all(&dir).unwrap();
}
