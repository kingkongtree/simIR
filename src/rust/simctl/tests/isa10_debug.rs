// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! ISA-10 debug gates: the opt-in `debug` profile (Sdtrig + Sdext) must execute the
//! 8-trigger mcontrol6/icount subset with breakpoint exceptions and be invisible to the
//! base profile. The shared mcontrol6 execute/store guest is also run on QEMU 11.2.0 as
//! the oracle marker check.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

fn tmp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simir-isa10-debug-{tag}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn simctl(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_simir"))
        .args(args)
        .output()
        .expect("spawn simctl")
}

const ENTRY: u64 = 0x8000_0000;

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

fn and(rd: u32, rs1: u32, rs2: u32) -> u32 {
    (rs2 << 20) | (rs1 << 15) | (7 << 12) | (rd << 7) | 0x33
}

fn csrrw(rd: u32, csr: u32, rs1: u32) -> u32 {
    (csr << 20) | (rs1 << 15) | (1 << 12) | (rd << 7) | 0x73
}

fn csrrs(rd: u32, csr: u32, rs1: u32) -> u32 {
    (csr << 20) | (rs1 << 15) | (2 << 12) | (rd << 7) | 0x73
}

fn branch_opcode(funct3: u32, rs1: u32, rs2: u32, offset: i32) -> u32 {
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

fn auipc(rd: u32, imm20: u32) -> u32 {
    ((imm20 & 0xfffff) << 12) | (rd << 7) | 0x17
}

fn lw(rd: u32, rs1: u32, imm: i32) -> u32 {
    (((imm as u32) & 0xfff) << 20) | (rs1 << 15) | (2 << 12) | (rd << 7) | 0x03
}

fn sw(rs2: u32, rs1: u32, imm: i32) -> u32 {
    let imm = imm as u32;
    (((imm >> 5) & 0x7f) << 25) | (rs2 << 20) | (rs1 << 15) | (2 << 12) | ((imm & 0x1f) << 7) | 0x23
}

const NOP: u32 = 0x0000_0013;
const MRET: u32 = 0x3020_0073;

#[derive(Clone, Copy)]
enum Patch {
    LabelAddr {
        idx: usize,
        rd: u32,
        label: &'static str,
    },
    Branch {
        idx: usize,
        funct3: u32,
        rs1: u32,
        rs2: u32,
        label: &'static str,
    },
}

struct Asm {
    code: Vec<u32>,
    labels: HashMap<&'static str, usize>,
    patches: Vec<Patch>,
}

impl Asm {
    fn new() -> Self {
        Self {
            code: Vec::new(),
            labels: HashMap::new(),
            patches: Vec::new(),
        }
    }

    fn label(&mut self, name: &'static str) {
        assert!(
            self.labels.insert(name, self.code.len()).is_none(),
            "duplicate label {name}"
        );
    }

    fn label_addr(&mut self, rd: u32, label: &'static str) {
        let idx = self.code.len();
        self.code.push(auipc(rd, 0));
        self.code.push(addi(rd, rd, 0));
        self.patches.push(Patch::LabelAddr { idx, rd, label });
    }

    fn branch(&mut self, funct3: u32, rs1: u32, rs2: u32, label: &'static str) {
        let idx = self.code.len();
        self.code.push(0);
        self.patches.push(Patch::Branch {
            idx,
            funct3,
            rs1,
            rs2,
            label,
        });
    }

    fn bne(&mut self, rs1: u32, rs2: u32, label: &'static str) {
        self.branch(1, rs1, rs2, label);
    }

    fn beq(&mut self, rs1: u32, rs2: u32, label: &'static str) {
        self.branch(0, rs1, rs2, label);
    }

    fn li32_zeroext(&mut self, rd: u32, value: u32) {
        let hi = ((value as u64 + 0x800) >> 12) as u32 & 0xfffff;
        let mut lo = (value & 0xfff) as i32;
        if lo >= 2048 {
            lo -= 4096;
        }
        self.code.push(lui(rd, hi));
        if lo != 0 {
            self.code.push(addi(rd, rd, lo));
        }
        self.code.push(slli(rd, rd, 32));
        self.code.push(srli(rd, rd, 32));
    }

    fn li64(&mut self, rd: u32, value: u64, tmp: u32) {
        let hi = (value >> 32) as u32;
        let lo = value as u32;
        if hi == 0 {
            self.li32_zeroext(rd, lo);
            return;
        }
        self.li32_zeroext(rd, hi);
        self.code.push(slli(rd, rd, 32));
        if lo != 0 {
            self.li32_zeroext(tmp, lo);
            self.code.push(or(rd, rd, tmp));
        }
    }

    fn finish(mut self) -> Vec<u32> {
        for patch in self.patches {
            match patch {
                Patch::LabelAddr { idx, rd, label } => {
                    let target = *self.labels.get(label).unwrap();
                    let pc = ENTRY + (idx as u64) * 4;
                    let target_addr = ENTRY + (target as u64) * 4;
                    let delta = target_addr as i64 - pc as i64;
                    assert!(
                        (-2048..2048).contains(&delta),
                        "label {label} delta {delta} out of addi range"
                    );
                    self.code[idx] = auipc(rd, 0);
                    self.code[idx + 1] = addi(rd, rd, delta as i32);
                }
                Patch::Branch {
                    idx,
                    funct3,
                    rs1,
                    rs2,
                    label,
                } => {
                    let target = *self.labels.get(label).unwrap();
                    let offset = (target as i64 - idx as i64) * 4;
                    assert!(
                        (-4096..4096).contains(&offset),
                        "branch {label} offset out of range"
                    );
                    self.code[idx] = branch_opcode(funct3, rs1, rs2, offset as i32);
                }
            }
        }
        assert!(
            self.code.len() * 4 < 0x400,
            "guest must fit before data 0x400"
        );
        self.code
    }
}

const TDATA1: u32 = 0x7a1;
const TDATA2: u32 = 0x7a2;
const TSELECT: u32 = 0x7a0;
const MSTATUS: u32 = 0x300;
const MTVEC: u32 = 0x305;
const MCAUSE: u32 = 0x342;
const MEPC: u32 = 0x341;
const MTVAL: u32 = 0x343;

fn build_guest(include_hit_check: bool, include_icount: bool) -> Vec<u32> {
    let mut a = Asm::new();
    // x20=expected mepc, x21=resume mepc, x26=expected mtval, x27=hit mask.
    // x23=data address, x24=store value, x25=check scratch, x28/x29=li scratch.
    // x5/x6/x7 are trap/handler scratch.

    // Install M trap handler and enable MIE (action=0 M-mode trigger staleness gate).
    a.label_addr(6, "handler");
    a.code.push(csrrw(0, MTVEC, 6));
    a.code.push(addi(5, 0, 8));
    a.code.push(csrrs(0, MSTATUS, 5));
    a.code.push(csrrw(0, TSELECT, 0));

    // --- mcontrol6 execute trigger on target_exec ---
    a.code.push(addi(25, 0, 0));
    a.label_addr(26, "target_exec"); // expected mtval = pc
    a.label_addr(20, "target_exec"); // expected mepc
    a.code.push(addi(21, 20, 4)); // resume after target
    a.label_addr(6, "target_exec");
    a.code.push(csrrw(0, TDATA2, 6));
    a.li64(7, 0x6000_0000_0000_0044, 28); // type6 | m | exec
    a.code.push(csrrw(0, TDATA1, 7));
    a.li32_zeroext(27, 0x0040_0000); // hit0
    a.label("target_exec");
    a.code.push(addi(25, 25, 1)); // skipped by handler
    a.bne(25, 0, "fail");

    // --- mcontrol6 store trigger on data 0x80000400 ---
    a.code.push(csrrw(0, TDATA1, 0)); // disabled (type 15)
    a.li64(23, 0x8000_0400, 28);
    a.li32_zeroext(24, 0xa5a5);
    a.label_addr(20, "store_pc");
    a.code.push(addi(21, 20, 4)); // resume at the load check after the store
    a.code.push(csrrw(0, TDATA2, 23));
    a.li64(7, 0x6000_0000_0000_0042, 28); // type6 | m | store
    a.code.push(csrrw(0, TDATA1, 7));
    a.li32_zeroext(27, 0x0040_0000); // hit0
    a.code.push(addi(26, 23, 0)); // mtval = data address
    a.label("store_pc");
    a.code.push(sw(24, 23, 0)); // skipped by handler
    a.code.push(lw(25, 23, 0)); // memory must still read zero
    a.bne(25, 0, "fail");

    if include_icount {
        // --- icount trigger: count=1, pending fires before the next instruction ---
        a.code.push(csrrw(0, TDATA1, 0)); // disable mcontrol6
        a.label_addr(20, "icount_resume");
        a.code.push(addi(21, 20, 0)); // resume at the same next instruction
        a.code.push(addi(26, 0, 0)); // mtval = 0
        a.li32_zeroext(27, 0x0100_0000); // hit bit 24
        // The tdata1 write must directly precede the counted instruction: its own step
        // does not decrement (write suppression), the next retired nop sets pending.
        a.li64(7, 0x3000_0000_0000_0600, 28); // type3 | m | count=1
        a.code.push(csrrw(0, TDATA1, 7));
        a.label("icount_nop");
        a.code.push(NOP);
        a.label("icount_resume");
        a.code.push(NOP);
    }

    // PASS / FAIL finishers.
    a.label("pass");
    a.li32_zeroext(5, 0x5555);
    a.li32_zeroext(6, 0x10_0000);
    a.code.push(sw(5, 6, 0));
    a.code.push(0x0000_006f); // j .
    a.label("fail");
    a.li32_zeroext(5, 0x3333);
    a.li32_zeroext(6, 0x10_0000);
    a.code.push(sw(5, 6, 0));
    a.code.push(0x0000_006f); // j .

    // Trap handler: mcause=3, mepc=x20, mtval=x26, optional tdata1 hit mask x27,
    // skip to x21, mret.
    a.label("handler");
    a.code.push(csrrs(5, MCAUSE, 0));
    a.li32_zeroext(6, 3);
    a.bne(5, 6, "fail");
    a.code.push(csrrs(5, MEPC, 0));
    a.bne(5, 20, "fail");
    a.code.push(csrrs(5, MTVAL, 0));
    a.bne(5, 26, "fail");
    if include_hit_check {
        a.code.push(csrrs(5, TDATA1, 0));
        a.code.push(and(5, 5, 27));
        a.beq(5, 0, "fail");
    }
    a.code.push(csrrw(0, MEPC, 21));
    a.code.push(MRET);

    a.finish()
}

#[test]
fn debug_profile_executes_triggers_icount_and_hides_behind_profile() {
    let dir = tmp_dir("guest");
    let elf = dir.join("debug.elf");
    let code = build_guest(true, true);
    fs::write(&elf, tiny_elf(ENTRY, &code)).unwrap();
    let path = elf.to_str().unwrap();

    // Base profile rejects the Sdtrig/Sdext CSRs and traps.
    let base = simctl(&["run", path, "--max-steps", "256"]);
    let base_err = String::from_utf8_lossy(&base.stderr);
    assert!(
        base_err.contains("traps=") && !base_err.contains("traps=0)"),
        "base profile must trap on debug CSRs: {base_err}"
    );

    // Debug profile executes execute/mcontrol6 + store/mcontrol6 + icount triggers.
    let debug = simctl(&["run", path, "--profile", "debug", "--max-steps", "256"]);
    let debug_err = String::from_utf8_lossy(&debug.stderr);
    assert_eq!(
        debug.status.code(),
        Some(0),
        "debug guest failed: {debug_err}"
    );
    assert!(
        debug_err.contains("PASS") && debug_err.contains("traps=3)"),
        "debug guest must complete with three trigger traps: {debug_err}"
    );
    let config = simctl(&[
        "--print-config",
        "run",
        path,
        "--profile",
        "debug",
        "--max-steps",
        "128",
    ]);
    assert_eq!(config.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&config.stdout).contains("profile=debug"));

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn qemu_1113_trigger_marker_parity_on_shared_guest() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let qemu = std::env::var_os("SIM_QEMU")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            root.join("../fvp/vendor-rem/upstream-qemu/qemu-11.2.0/build/qemu-system-riscv64")
        });
    if !qemu.is_file() {
        eprintln!(
            "SKIP isa10_debug: QEMU 11.2.0 binary not found at {}",
            qemu.display()
        );
        return;
    }
    let dir = tmp_dir("qemu");
    let elf = dir.join("shared.elf");
    // Shared guest avoids simIR-only hit bits (QEMU forces hit=0) and icount (QEMU needs
    // -icount), covering mcontrol6 execute and store address matching common to both.
    let code = build_guest(false, false);
    fs::write(&elf, tiny_elf(ENTRY, &code)).unwrap();
    let path = elf.to_str().unwrap();

    let sim = simctl(&["run", path, "--profile", "debug", "--max-steps", "192"]);
    let sim_err = String::from_utf8_lossy(&sim.stderr);
    assert_eq!(
        sim.status.code(),
        Some(0),
        "simIR shared guest failed: {sim_err}"
    );
    assert!(
        sim_err.contains("PASS") && sim_err.contains("traps=2)"),
        "simIR shared guest markers: {sim_err}"
    );

    let qemu_out = Command::new(&qemu)
        .args([
            "-machine",
            "virt",
            "-cpu",
            "rv64,i=true,m=true,a=true,f=true,d=true,c=true,zba=true,zbb=true,zbs=true,zicsr=true,zifencei=true,sdtrig=true,num-triggers=8",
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
        .expect("spawn QEMU 11.2.0");
    let qemu_err = String::from_utf8_lossy(&qemu_out.stderr);
    assert_eq!(
        qemu_out.status.code(),
        Some(0),
        "QEMU 11.2.0 trigger guest must PASS (exit 0): {qemu_err}"
    );

    fs::remove_dir_all(&dir).unwrap();
}
