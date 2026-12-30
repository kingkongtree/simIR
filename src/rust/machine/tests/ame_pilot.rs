// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! AME (Ztt) v0.6 opt-in pilot end-to-end test: official-encoding guest computes the
//! COV-14 `ame_gemm_epilogue_pilot` GEMM/epilogue and matches the pinned IREE/NEMU golden
//! bytes; checkpoint split/resume is byte-identical; profile gating and ownership fail
//! closed; frozen profiles do not decode AME instructions.

use hart::Bus;
use isa::Profile;
use machine::board::VIRT_RAM_BASE;
use machine::{BoardSpec, Machine, StepOutcome};

const X_T0: u32 = 5;
const X_T1: u32 = 6;
const X_T2: u32 = 7;
const X_S0: u32 = 8;
const X_S1: u32 = 9;
const X_A0: u32 = 10;
const X_A1: u32 = 11;
const X_A2: u32 = 12;
const X_S2: u32 = 18;
const X_S3: u32 = 19;
const X_S4: u32 = 20;

const A_ADDR: u64 = VIRT_RAM_BASE + 0x2000;
const B_ADDR: u64 = VIRT_RAM_BASE + 0x2100;
const BIAS_ADDR: u64 = VIRT_RAM_BASE + 0x2200;
const C_ADDR: u64 = VIRT_RAM_BASE + 0x3000;
const OUT_ADDR: u64 = VIRT_RAM_BASE + 0x4000;

const GOLDEN_HEX: &str = "5b5d5f616360626466686567696b6d6a6c5e616467606366696c65686b6e716a6c7063676b6064686c7065696d71756a696b6d5e605d5f616365626466686a67696c6f72645d606366696265686b6e67696d7175795d6165696d62666a6e726766686a6c6e6b5c5e60625f616365676466696c6f726b6e6063665f6265686b64666a6e72766b6f73666a5f63676b6f64636567696b686a6c6e5f5c5e606264616366696c6f686b6e71745c5f6265686163676b6f73686c7074786d6064686c6160626466686567696b6d6a6c5d5f615e606366696c65686b6e716a6d7062655e6064686c7065696d71756a6e7276695e5d5f616365626466686a67696b6d6f5b";

fn golden() -> Vec<u8> {
    GOLDEN_HEX
        .as_bytes()
        .chunks(2)
        .map(|pair| {
            u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap()
        })
        .collect()
}

fn r(f7: u32, rs2: u32, rs1: u32, f3: u32, rd: u32, op: u32) -> u32 {
    (f7 << 25) | (rs2 << 20) | (rs1 << 15) | (f3 << 12) | (rd << 7) | op
}

fn i(imm: i32, rs1: u32, f3: u32, rd: u32, op: u32) -> u32 {
    (((imm as u32) & 0xfff) << 20) | (rs1 << 15) | (f3 << 12) | (rd << 7) | op
}

fn s(imm: i32, rs2: u32, rs1: u32, f3: u32, op: u32) -> u32 {
    let imm = imm as u32;
    ((imm >> 5) & 0x7f) << 25
        | (rs2 << 20)
        | (rs1 << 15)
        | (f3 << 12)
        | ((imm & 0x1f) << 7)
        | op
}

fn b(offset: i32, rs2: u32, rs1: u32, f3: u32, op: u32) -> u32 {
    let imm = offset as u32;
    ((imm >> 12) & 1) << 31
        | ((imm >> 5) & 0x3f) << 25
        | (rs2 << 20)
        | (rs1 << 15)
        | (f3 << 12)
        | ((imm >> 1) & 0xf) << 8
        | ((imm >> 11) & 1) << 7
        | op
}

fn u(imm20: u32, rd: u32, op: u32) -> u32 {
    (imm20 << 12) | (rd << 7) | op
}

fn ame_r2(f7: u32, xf5: u32, rs1: u32, rd: u32) -> u32 {
    (f7 << 25) | (xf5 << 20) | (rs1 << 15) | (rd << 7) | 0x2b
}

fn ame_r1(sel: u32, rd: u32) -> u32 {
    (0x53 << 25) | (sel << 15) | (rd << 7) | 0x2b
}

fn ame_r3(f7: u32, rs2: u32, rs1: u32, rd: u32) -> u32 {
    (f7 << 25) | (rs2 << 20) | (rs1 << 15) | (rd << 7) | 0x2b
}

fn csrrs(rd: u32, csr: u32, rs1: u32) -> u32 {
    (csr << 20) | (rs1 << 15) | (2 << 12) | (rd << 7) | 0x73
}

fn li(rd: u32, value: u32) -> Vec<u32> {
    let lo = (value & 0xfff) as i32;
    let lo_signed = if lo >= 2048 { lo - 4096 } else { lo };
    let hi = (value.wrapping_sub(lo_signed as u32) >> 12) & 0xfffff;
    let mut out = vec![
        u(hi, rd, 0x37),
        i(32, rd, 1, rd, 0x13), // slli rd, rd, 32
        i(32, rd, 5, rd, 0x13), // srli rd, rd, 32 (zero-extend low 32 bits)
    ];
    if lo_signed != 0 {
        out.push(i(lo_signed, rd, 0, rd, 0x13));
    }
    out
}

fn pilot_guest(profile: Profile) -> Vec<u8> {
    let mut code: Vec<u32> = Vec::new();
    if profile.contains(isa::Extension::Ame) {
        code.push(u(0x2000, X_T0, 0x37)); // 0x0200_0000: MS=Initial (bit 25)
        code.push(csrrs(0, 0x300, X_T0));
    }
    code.push(ame_r2(0x52, 0x09, 0, 0)); // ame.acquire x0, x0
    code.extend(li(X_T0, 0x4000_0008)); // INT8 descriptor
    code.push(ame_r2(0x51, 0x03, X_T0, 0)); // msettyp m0, t0
    code.push(ame_r2(0x51, 0x03, X_T0, 1)); // msettyp m1, t0
    code.extend(li(X_T0, 0x4000_0020)); // INT32 descriptor
    code.push(ame_r2(0x51, 0x01, X_T0, 0)); // asettyp ad0, t0
    code.push(ame_r2(0x51, 0x03, X_T0, 4)); // msettyp m4, t0
    code.extend(li(X_S0, A_ADDR as u32)); // A = 0x8000_2000
    code.extend(li(X_S1, B_ADDR as u32)); // B = 0x8000_2100
    code.extend(li(X_S2, BIAS_ADDR as u32)); // BIAS = 0x8000_2200
    code.extend(li(X_S3, C_ADDR as u32)); // C = 0x8000_3000
    code.extend(li(X_S4, OUT_ADDR as u32)); // OUT = 0x8000_4000
    code.push(ame_r2(0x51, 0x18, X_S0, 0)); // mls.rm m0, s0
    code.push(ame_r2(0x51, 0x18, X_S1, 1)); // mls.rm m1, s1
    code.push(ame_r1(0, 0)); // mzero.2d.acc acc0
    code.push(ame_r3(0x4a, 1, 0, 0)); // mmulacc.2d acc0, m0, m1
    code.push(ame_r2(0x51, 0x1c, 0, 4)); // mmov.m.a m4, acc0
    code.push(ame_r2(0x51, 0x1b, X_S3, 4)); // mss.rm m4, s3
    code.push(0xa4a0_002b); // ame.release

    code.push(i(0, 0, 0, X_A2, 0x13)); // loop byte offset = 0
    code.push(i(1024, 0, 0, X_T2, 0x13)); // limit = 1024
    let loop_start = code.len();
    code.push(r(0, X_A2, X_S3, 0, X_T0, 0x33)); // add t0, s3, a2
    code.push(i(0, X_T0, 2, X_A0, 0x03)); // lw a0, 0(t0)
    code.push(r(0, X_A2, X_S2, 0, X_T1, 0x33)); // add t1, s2, a2
    code.push(i(0, X_T1, 2, X_A1, 0x03)); // lw a1, 0(t1)
    code.push(r(0, X_A1, X_A0, 0, X_A0, 0x33)); // add a0, a0, a1
    code.push(b(8, 0, X_A0, 5, 0x63)); // bge a0, x0, +8 (skip li)
    code.push(i(0, 0, 0, X_A0, 0x13)); // addi a0, x0, 0
    code.push(i(2, X_A2, 5, X_T1, 0x13)); // srli t1, a2, 2
    code.push(r(0, X_T1, X_S4, 0, X_T0, 0x33)); // add t0, s4, t1
    code.push(s(0, X_A0, X_T0, 0, 0x23)); // sb a0, 0(t0)
    code.push(i(4, X_A2, 0, X_A2, 0x13)); // addi a2, a2, 4
    let blt_pc = code.len();
    code.push(b(
        ((loop_start as i32) - (blt_pc as i32)) * 4,
        X_T2,
        X_A2,
        4,
        0x63,
    )); // blt a2, t2, loop

    code.push(u(0x100, X_T0, 0x37)); // test-exit 0x0010_0000
    code.push(u(0x5, X_T1, 0x37)); // FINISHER_PASS 0x5555
    code.push(i(0x555, X_T1, 0, X_T1, 0x13));
    code.push(s(0, X_T1, X_T0, 2, 0x23)); // sw t1, 0(t0)
    code.push(0x0000_006f); // jal x0, 0
    let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    tiny_elf(VIRT_RAM_BASE, &bytes)
}

fn tiny_elf(entry: u64, code: &[u8]) -> Vec<u8> {
    let phoff = 64u64;
    let phentsize = 56u16;
    let code_off = phoff + u64::from(phentsize);
    let mut b = vec![0u8; (code_off as usize) + code.len()];
    b[0..4].copy_from_slice(b"\x7fELF");
    b[4] = 2;
    b[5] = 1;
    b[6] = 1;
    b[16..18].copy_from_slice(&2u16.to_le_bytes());
    b[18..20].copy_from_slice(&243u16.to_le_bytes());
    b[20..24].copy_from_slice(&1u32.to_le_bytes());
    b[24..32].copy_from_slice(&entry.to_le_bytes());
    b[32..40].copy_from_slice(&phoff.to_le_bytes());
    b[52..54].copy_from_slice(&64u16.to_le_bytes());
    b[54..56].copy_from_slice(&phentsize.to_le_bytes());
    b[56..58].copy_from_slice(&1u16.to_le_bytes());
    let ph = phoff as usize;
    b[ph..ph + 4].copy_from_slice(&1u32.to_le_bytes());
    b[ph + 4..ph + 8].copy_from_slice(&5u32.to_le_bytes());
    b[ph + 8..ph + 16].copy_from_slice(&code_off.to_le_bytes());
    b[ph + 16..ph + 24].copy_from_slice(&entry.to_le_bytes());
    b[ph + 24..ph + 32].copy_from_slice(&entry.to_le_bytes());
    b[ph + 32..ph + 40].copy_from_slice(&(code.len() as u64).to_le_bytes());
    b[ph + 40..ph + 48].copy_from_slice(&(code.len() as u64).to_le_bytes());
    b[ph + 48..ph + 52].copy_from_slice(&0x1000u32.to_le_bytes());
    b[(code_off as usize)..].copy_from_slice(code);
    b
}

fn pilot_board() -> BoardSpec {
    let mut board = BoardSpec::virt();
    board.default_profile = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_ame();
    board
}

fn pilot_machine() -> Machine {
    let elf = pilot_guest(pilot_board().default_profile);
    let board = pilot_board();
    let mut machine = Machine::new(&elf, &board).expect("load AME pilot guest");
    let a: Vec<u8> = (0..256).map(|i| ((i % 3) + 1) as u8).collect();
    let b: Vec<u8> = (0..256).map(|i| ((i % 5) + 1) as u8).collect();
    let bias: Vec<u8> = (0..256u32)
        .flat_map(|i| (i % 17).to_le_bytes())
        .collect();
    machine.memory_mut().load_bytes(A_ADDR, &a).unwrap();
    machine.memory_mut().load_bytes(B_ADDR, &b).unwrap();
    machine.memory_mut().load_bytes(BIAS_ADDR, &bias).unwrap();
    machine
}

fn output_bytes(machine: &mut Machine) -> Vec<u8> {
    (0..256u64)
        .map(|offset| {
            machine
                .memory_mut()
                .read(OUT_ADDR + offset, 1)
                .unwrap() as u8
        })
        .collect()
}

#[test]
fn official_ame_guest_matches_iree_golden_with_checkpoint_split_resume() {
    let mut full = pilot_machine();
    let result = full.run(20_000);
    assert_eq!(result.exit, Some(0));
    assert_eq!(result.traps, 0);
    assert_eq!(output_bytes(&mut full), golden());

    // Split mid-kernel at a step inside the AME sequence, restore into a fresh machine,
    // and continue to the same final state and golden output.
    let mut early = pilot_machine();
    for _ in 0..34 {
        assert_eq!(early.step(), StepOutcome::Retired);
    }
    let snapshot = early.save_checkpoint().expect("save AME checkpoint");
    let mut restored = pilot_machine();
    restored.restore_checkpoint(&snapshot).expect("restore");
    let restored_result = restored.run(20_000);
    assert_eq!(restored_result.exit, Some(0));
    assert_eq!(restored_result.traps, 0);
    assert_eq!(output_bytes(&mut restored), golden());
    assert_eq!(restored.steps(), full.steps());
    assert_eq!(
        restored.save_checkpoint().unwrap(),
        full.save_checkpoint().unwrap()
    );
}

#[test]
fn ame_instructions_fail_closed_off_profile_or_unowned() {
    // Base profile: opcode 0x2b is illegal.
    let base = BoardSpec::virt();
    let elf = pilot_guest(base.default_profile);
    let mut machine = Machine::new(&elf, &base).expect("load base guest");
    assert_eq!(machine.step(), StepOutcome::Trapped);

    // AME profile with MS=Off: mzero.2d.acc is illegal.
    let ame = pilot_board();
    let code = [ame_r1(0, 0)];
    let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    let elf = tiny_elf(VIRT_RAM_BASE, &bytes);
    let mut machine = Machine::new(&elf, &ame).expect("load MS-off guest");
    assert_eq!(machine.step(), StepOutcome::Trapped);

    // MS enabled but backend not acquired: illegal; acquire makes it legal.
    let mut code = vec![u(0x2000, X_T0, 0x37), csrrs(0, 0x300, X_T0)];
    code.push(ame_r1(0, 0));
    let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    let elf = tiny_elf(VIRT_RAM_BASE, &bytes);
    let mut machine = Machine::new(&elf, &ame).expect("load unowned guest");
    let mut outcome = StepOutcome::Retired;
    for _ in 0..20 {
        outcome = machine.step();
        if outcome == StepOutcome::Trapped {
            break;
        }
    }
    assert_eq!(outcome, StepOutcome::Trapped);
}
