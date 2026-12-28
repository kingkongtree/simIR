// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! PLAT-09 PCIe gates: the opt-in `virt-aia-pcie` board exposes the QEMU GPEX ECAM
//! host complex and a minimal pci-testdev-compatible endpoint with simIR MSI/MSI-X
//! capabilities. The shared enumeration guest runs on QEMU 11.2.0 with `-device
//! pci-testdev,bus=pcie.0` as the marker oracle; the MSI/MSI-X guest runs on simIR only
//! (QEMU 11.2.0 has no GPEX endpoint with a matching simple MSI/MSI-X surface, recorded
//! exclusion in the ADR 0053 closure record).

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

const ENTRY: u64 = 0x8000_0000;
const X0: u32 = 0;
const T0: u32 = 5;
const T1: u32 = 6;
const T2: u32 = 7;
const T3: u32 = 28;
const T4: u32 = 29;
const T5: u32 = 30;
const T6: u32 = 31;

fn tmp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simir-plat09-pcie-{tag}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn simctl(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_simir"))
        .args(args)
        .output()
        .expect("spawn simctl")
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

fn lbu(rd: u32, rs1: u32, imm: i32) -> u32 {
    load_op(rd, rs1, imm, 4)
}

fn lhu(rd: u32, rs1: u32, imm: i32) -> u32 {
    load_op(rd, rs1, imm, 5)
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

fn sb(rs2: u32, rs1: u32, imm: i32) -> u32 {
    store_op(rs2, rs1, imm, 0)
}

fn sw(rs2: u32, rs1: u32, imm: i32) -> u32 {
    store_op(rs2, rs1, imm, 2)
}

fn sd(rs2: u32, rs1: u32, imm: i32) -> u32 {
    store_op(rs2, rs1, imm, 3)
}

fn csrrw(rd: u32, csr: u32, rs1: u32) -> u32 {
    (csr << 20) | (rs1 << 15) | (1 << 12) | (rd << 7) | 0x73
}

fn csrrs(rd: u32, csr: u32, rs1: u32) -> u32 {
    (csr << 20) | (rs1 << 15) | (2 << 12) | (rd << 7) | 0x73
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

    fn lbu(&mut self, rd: u32, rs1: u32, imm: i32) {
        self.emit(lbu(rd, rs1, imm));
    }

    fn lhu(&mut self, rd: u32, rs1: u32, imm: i32) {
        self.emit(lhu(rd, rs1, imm));
    }

    fn lwu(&mut self, rd: u32, rs1: u32, imm: i32) {
        self.emit(lwu(rd, rs1, imm));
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

    fn branch(&mut self, funct3: u32, rs1: u32, rs2: u32, label: &'static str) {
        let idx = self.code.len();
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
        let target = *self.labels.get(fail_label).expect("fail label");
        for (idx, funct3, rs1, rs2, label) in self.branches {
            let label_idx = *self.labels.get(label).expect("branch label");
            let offset = (label_idx as i32 - idx as i32) * 4;
            assert!((-4096..=4094).contains(&offset), "branch out of range");
            self.code[idx] = b_type(rs1, rs2, offset, funct3);
        }
        let _ = target;
        self.code
    }
}

fn finish_pass_fail(a: &mut Asm) {
    // Pass: write 0x5555 to sifive_test and spin.
    a.li(T6, 0x0010_0000);
    a.li(T5, 0x5555);
    a.emit(sw(T5, T6, 0));
    a.label("spin_pass");
    a.emit(0x0000_006f);
    a.label("fail");
    a.li(T6, 0x0010_0000);
    a.li(T5, 0x3333);
    a.emit(sw(T5, T6, 0));
    a.label("spin_fail");
    a.emit(0x0000_006f);
}

fn build_enum_guest() -> Vec<u8> {
    let mut a = Asm::new();
    // Root complex at 00:00.0 (QEMU gpex-root 1b36:0008) and endpoint at 00:01.0.
    a.li(T0, 0x3000_0000);
    a.lwu(T3, T0, 0x00);
    a.expect_eq_word(T3, 0x0008_1b36);
    a.lwu(T3, T0, 0x08);
    a.expect_eq_word(T3, 0x0600_0000);
    a.lwu(T3, T0, 0x2c);
    a.expect_eq_word(T3, 0x1100_1af4);
    a.lbu(T3, T0, 0x0e);
    a.expect_eq_small(T3, 0);
    // Endpoint pci-testdev identity/config header fields match QEMU (caps differ beyond
    // 0x34 by design; the shared oracle check stops at offset 0x2c/header type).
    a.li(T4, 0x3000_8000);
    a.lwu(T3, T4, 0x00);
    a.expect_eq_word(T3, 0x0005_1b36);
    a.lwu(T3, T4, 0x08);
    a.expect_eq_word(T3, 0x00ff_0000);
    a.lwu(T3, T4, 0x2c);
    a.expect_eq_word(T3, 0x1100_1af4);
    a.lbu(T3, T4, 0x0e);
    a.expect_eq_small(T3, 0);
    // Absent function and bus return all ones.
    a.li(T6, 0x3001_0000);
    a.lwu(T3, T6, 0x00);
    a.expect_eq_word(T3, 0xffff_ffff);
    a.li(T6, 0x3010_0000);
    a.lwu(T3, T6, 0x00);
    a.expect_eq_word(T3, 0xffff_ffff);
    // BAR0/BAR1 sizing and assignment (BAR2 is simIR-only; QEMU pci-testdev has none).
    a.li(T5, 0xffff_ffff);
    a.emit(sw(T5, T4, 0x10));
    a.lwu(T3, T4, 0x10);
    a.expect_eq_word(T3, 0xffff_f000);
    a.li(T5, 0xffff_ffff);
    a.emit(sw(T5, T4, 0x14));
    a.lwu(T3, T4, 0x14);
    a.expect_eq_word(T3, 0xffff_ff01);
    a.li(T5, 0x4000_0000);
    a.emit(sw(T5, T4, 0x10));
    a.li(T5, 0x100);
    a.emit(sw(T5, T4, 0x14));
    a.lwu(T3, T4, 0x10);
    a.expect_eq_word(T3, 0x4000_0000);
    a.lwu(T3, T4, 0x14);
    a.expect_eq_word(T3, 0x101);
    // Command register starts clear; BAR0 does not decode before memory enable.
    a.li(T1, 0x4000_0000);
    a.lhu(T3, T4, 0x04);
    a.expect_eq_small(T3, 0);
    a.lwu(T3, T1, 0);
    a.expect_eq_word(T3, 0xffff_ffff);
    a.li(T5, 0x3);
    a.emit(sw(T5, T4, 0x04));
    a.lhu(T3, T4, 0x04);
    a.expect_eq_small(T3, 3);
    a.lwu(T3, T1, 0);
    a.expect_eq_word(T3, 0);
    // Unassigned GPEX MMIO reads all ones.
    a.li(T6, 0x4000_2000);
    a.lwu(T3, T6, 0);
    a.expect_eq_word(T3, 0xffff_ffff);
    // BAR0 mmio-no-eventfd test (0): header and count increment on matching byte write.
    a.li(T6, 0x4000_0800);
    a.li(T5, 0);
    a.emit(sb(T5, T1, 0));
    a.lbu(T3, T1, 0);
    a.expect_eq_small(T3, 0);
    a.lbu(T3, T1, 1);
    a.expect_eq_small(T3, 1);
    a.lwu(T3, T1, 4);
    a.expect_eq_small(T3, 0x800);
    a.lbu(T3, T1, 8);
    a.expect_eq_small(T3, 0xfa);
    a.li(T5, 0xfa);
    a.emit(sb(T5, T6, 0));
    a.lwu(T3, T1, 0x0c);
    a.expect_eq_small(T3, 1);
    // PIO BAR1 at CPU 0x0300_0100: portio-no-eventfd test (3) at offset 131.
    a.li(T2, 0x0300_0100);
    a.li(T5, 0);
    a.emit(sb(T5, T2, 0));
    a.lbu(T3, T2, 0);
    a.expect_eq_small(T3, 3);
    a.lwu(T3, T2, 4);
    a.expect_eq_small(T3, 131);
    a.lbu(T3, T2, 8);
    a.expect_eq_small(T3, 0xfa);
    a.li(T6, 0x0300_0183);
    a.li(T5, 0xfa);
    a.emit(sb(T5, T6, 0));
    a.lwu(T3, T2, 0x0c);
    a.expect_eq_small(T3, 1);
    a.li(T6, 0x0300_0020);
    a.lwu(T3, T6, 0);
    a.expect_eq_word(T3, 0xffff_ffff);

    finish_pass_fail(&mut a);
    tiny_elf(ENTRY, &a.finish("fail"))
}

fn build_msi_guest() -> Vec<u8> {
    let mut a = Asm::new();
    // Enable M-level IMSIC EI 33/34: miselect=0x70 eidelivery=1, then EIE0 bits.
    a.li(T1, 0x70);
    a.emit(csrrw(X0, 0x350, T1));
    a.li(T1, 1);
    a.emit(csrrw(X0, 0x351, T1));
    a.li(T1, 0xc0);
    a.emit(csrrw(X0, 0x350, T1));
    a.li(T1, 1);
    a.emit(slli(T1, T1, 33));
    a.li(T2, 1);
    a.emit(slli(T2, T2, 34));
    a.emit(or(T1, T1, T2));
    a.emit(csrrw(X0, 0x351, T1));

    // Endpoint dev 1: BAR2 sizing/assignment, memory decode enable.
    a.li(T0, 0x3000_8000);
    a.li(T1, 0xffff_ffff);
    a.emit(sw(T1, T0, 0x18));
    a.lwu(T2, T0, 0x18);
    a.expect_eq_word(T2, 0xffff_f000);
    a.li(T1, 0x4000_1000);
    a.emit(sw(T1, T0, 0x18));
    a.li(T1, 2);
    a.emit(sw(T1, T0, 0x04));

    // MSI capability: address M IMSIC, data 33, enable, doorbell 0.
    a.li(T1, 0x2400_0000);
    a.emit(sw(T1, T0, 0x44));
    a.li(T1, 33);
    a.emit(sw(T1, T0, 0x48));
    a.lwu(T1, T0, 0x40);
    a.li(T2, 1);
    a.emit(slli(T2, T2, 16));
    a.emit(or(T1, T1, T2));
    a.emit(sw(T1, T0, 0x40));
    a.li(T6, 0x4000_1f00);
    a.li(T1, 0);
    a.emit(sw(T1, T6, 0));
    // EIP0 has bit 33; mtopei returns (33 << 16) | 33 and claims it.
    a.li(T1, 0x80);
    a.emit(csrrw(X0, 0x350, T1));
    a.emit(csrrs(T1, 0x351, X0));
    a.li(T2, 1);
    a.emit(slli(T2, T2, 33));
    a.branch(BNE, T1, T2, "fail");
    a.emit(csrrw(T1, 0x35c, X0));
    a.expect_eq_small(T1, 0x0021_0021);

    // MSI-X vector 1 -> M IMSIC EI 34, initially masked so PBA bit 1 stays pending.
    a.li(T1, 0x4000_1000);
    a.li(T2, 0x2400_0000);
    a.emit(sd(T2, T1, 16));
    a.li(T2, 34);
    a.emit(sw(T2, T1, 24));
    a.li(T2, 1);
    a.emit(sw(T2, T1, 28));
    a.li(T2, 0x8003_0000);
    a.emit(sw(T2, T0, 0x50));
    a.li(T1, 2);
    a.emit(sw(T1, T6, 0));
    a.li(T1, 0x80);
    a.emit(csrrw(X0, 0x350, T1));
    a.emit(csrrs(T1, 0x351, X0));
    a.expect_eq_small(T1, 0);
    a.li(T3, 0x4000_1800);
    a.lwu(T1, T3, 0);
    a.expect_eq_small(T1, 2);
    // Unmask vector 1: PBA clears and EI 34 becomes pending.
    a.li(T1, 0x4000_1000);
    a.emit(sw(X0, T1, 28));
    a.lwu(T1, T3, 0);
    a.expect_eq_small(T1, 0);
    a.emit(csrrs(T1, 0x351, X0));
    a.li(T2, 1);
    a.emit(slli(T2, T2, 34));
    a.branch(BNE, T1, T2, "fail");
    a.emit(csrrw(T1, 0x35c, X0));
    a.expect_eq_small(T1, 0x0022_0022);
    // Function mask suppresses delivery; clearing it flushes the pending vector.
    a.li(T2, 0xc003_0000);
    a.emit(sw(T2, T0, 0x50));
    a.li(T1, 2);
    a.emit(sw(T1, T6, 0));
    a.li(T1, 0x80);
    a.emit(csrrw(X0, 0x350, T1));
    a.emit(csrrs(T1, 0x351, X0));
    a.expect_eq_small(T1, 0);
    a.lwu(T1, T3, 0);
    a.expect_eq_small(T1, 2);
    a.li(T2, 0x8003_0000);
    a.emit(sw(T2, T0, 0x50));
    a.emit(csrrs(T1, 0x351, X0));
    a.li(T2, 1);
    a.emit(slli(T2, T2, 34));
    a.branch(BNE, T1, T2, "fail");
    a.emit(csrrw(T1, 0x35c, X0));
    a.expect_eq_small(T1, 0x0022_0022);
    // Disabling MSI-X drops the doorbell without pending delivery.
    a.li(T2, 0x0003_0000);
    a.emit(sw(T2, T0, 0x50));
    a.li(T1, 2);
    a.emit(sw(T1, T6, 0));
    a.emit(csrrs(T1, 0x351, X0));
    a.expect_eq_small(T1, 0);

    finish_pass_fail(&mut a);
    tiny_elf(ENTRY, &a.finish("fail"))
}

#[test]
fn pcie_enumeration_and_bar_protocol_match_qemu_pci_testdev() {
    let dir = tmp_dir("enum");
    let elf = dir.join("enum.elf");
    fs::write(&elf, build_enum_guest()).unwrap();
    let path = elf.to_str().unwrap();
    let simir = simctl(&[
        "run",
        path,
        "--board",
        "virt-aia-pcie",
        "--profile",
        "aia",
        "--max-steps",
        "20000",
    ]);
    let simir_err = String::from_utf8_lossy(&simir.stderr);
    assert!(
        simir.status.success() && simir_err.contains("PASS"),
        "simIR PCIe enumeration guest must pass: {simir_err}"
    );
    // The same guest on QEMU 11.2.0 with `-device pci-testdev` is the oracle.
    let qemu = repo_qemu();
    if !qemu.is_file() {
        eprintln!("SKIP QEMU oracle: QEMU 11.2.0 not at {}", qemu.display());
        return;
    }
    let output = Command::new(&qemu)
        .args([
            "-machine",
            "virt",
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
            "-device",
            "pci-testdev,bus=pcie.0",
        ])
        .output()
        .expect("spawn QEMU 11.2.0");
    assert!(
        output.status.success(),
        "QEMU 11.2.0 pci-testdev guest must pass: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn pcie_msi_msix_guest_delivers_to_m_imsic_only_on_opt_in_board() {
    let dir = tmp_dir("msi");
    let elf = dir.join("msi.elf");
    fs::write(&elf, build_msi_guest()).unwrap();
    let path = elf.to_str().unwrap();
    let simir = simctl(&[
        "run",
        path,
        "--board",
        "virt-aia-pcie",
        "--profile",
        "aia",
        "--max-steps",
        "20000",
    ]);
    let simir_err = String::from_utf8_lossy(&simir.stderr);
    assert!(
        simir.status.success() && simir_err.contains("PASS"),
        "simIR PCIe MSI/MSI-X guest must pass: {simir_err}"
    );
    // The frozen virt-aia board has no PCIe windows: the same guest traps early.
    let plain = simctl(&[
        "run",
        path,
        "--board",
        "virt-aia",
        "--profile",
        "aia",
        "--max-steps",
        "64",
    ]);
    assert_ne!(plain.status.code(), Some(0));
    // An emulated checkpoint mid-guest restores the endpoint state deterministically.
    let ckpt = dir.join("mid.ckpt");
    let ckpt_str = ckpt.to_str().unwrap();
    let save = simctl(&[
        "run",
        path,
        "--board",
        "virt-aia-pcie",
        "--profile",
        "aia",
        "--max-steps",
        "64",
        "--checkpoint-at",
        "32",
        "--checkpoint-out",
        ckpt_str,
    ]);
    assert!(save.status.success(), "checkpoint save must succeed");
    let resume = simctl(&[
        "run",
        path,
        "--board",
        "virt-aia-pcie",
        "--profile",
        "aia",
        "--max-steps",
        "20000",
        "--checkpoint-in",
        ckpt_str,
    ]);
    let resume_err = String::from_utf8_lossy(&resume.stderr);
    assert!(
        resume.status.success() && resume_err.contains("PASS"),
        "resumed PCIe guest must pass: {resume_err}"
    );
    fs::remove_dir_all(&dir).unwrap();
}

fn repo_qemu() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("repo root");
    let staged = root.join("../fvp/vendor-rem/upstream-qemu/qemu-11.2.0/build/qemu-system-riscv64");
    std::env::var_os("SIM_QEMU")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .unwrap_or(staged)
}
