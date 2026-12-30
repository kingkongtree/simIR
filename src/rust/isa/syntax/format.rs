// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Human-readable rendering of a typed Instruction (canonical assembly-like text).
//!
//! This is presentation for debug output, docs and future IR/visualisation export; it is
//! not parsed anywhere and does not resolve pseudo-instructions or labels. The canonical
//! internal representation remains typed Instruction + raw bytes.

use crate::csr;
use crate::types::{CsrAddr, FenceSpec, Imm, Instruction, Op, Reg};

const REGS: [&str; 32] = [
    "zero", "ra", "sp", "gp", "tp", "t0", "t1", "t2", "s0", "s1", "a0", "a1", "a2", "a3", "a4",
    "a5", "a6", "a7", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9", "s10", "s11", "t3", "t4",
    "t5", "t6",
];

const FREG: [&str; 32] = [
    "ft0", "ft1", "ft2", "ft3", "ft4", "ft5", "ft6", "ft7", "fs0", "fs1", "fa0", "fa1", "fa2",
    "fa3", "fa4", "fa5", "fa6", "fa7", "fs2", "fs3", "fs4", "fs5", "fs6", "fs7", "fs8", "fs9",
    "fs10", "fs11", "ft8", "ft9", "ft10", "ft11",
];

pub(crate) fn reg_name(r: Reg) -> &'static str {
    match r {
        Reg::X(i) => REGS[i as usize],
        Reg::F(i) => FREG[i as usize],
    }
}

fn reg_idx(r: Option<Reg>) -> u32 {
    r.map(|reg| reg.bits()).unwrap_or(0)
}

fn mname(r: Option<Reg>) -> String {
    format!("m{}", reg_idx(r))
}

fn aname(r: Option<Reg>) -> String {
    format!("a{}", reg_idx(r))
}

fn rm_name(rm: u8) -> &'static str {
    match rm {
        0 => "rne",
        1 => "rtz",
        2 => "rdn",
        3 => "rup",
        4 => "rmm",
        7 => "dyn",
        _ => "rsvd",
    }
}

/// Render an optional explicit rounding mode; dynamic (7) is omitted.
fn rm_suffix(ins: &Instruction) -> String {
    match ins.imm {
        Some(Imm::Rm(rm)) if rm != 7 => format!(", {}", rm_name(rm)),
        _ => String::new(),
    }
}

fn csr_name(c: CsrAddr) -> String {
    match csr::lookup(c) {
        Some(spec) => spec.name.to_string(),
        None => format!("0x{:03x}", c.bits()),
    }
}

fn signed_hex(v: i64) -> String {
    if v < 0 {
        format!("-0x{:x}", v.unsigned_abs())
    } else {
        format!("0x{v:x}")
    }
}

fn imm_operand(imm: Option<Imm>) -> String {
    match imm {
        Some(Imm::I(v)) | Some(Imm::S(v)) => v.to_string(),
        Some(Imm::B(v)) | Some(Imm::J(v)) => signed_hex(v),
        Some(Imm::U(v)) => format!("0x{:x}", (v as u32) & 0xffff_f000),
        Some(Imm::Shamt(v)) => v.to_string(),
        Some(Imm::Zimm(v)) => v.to_string(),
        Some(Imm::Rm(v)) => rm_name(v).to_string(),
        Some(Imm::Fence(_)) => "?".to_string(),
        None => "?".to_string(),
    }
}

/// Render a FENCE predecessor/successor set as `iorw` letters (empty set renders as `0`).
fn fence_set(bits: u8) -> String {
    let mut text = String::new();
    for (mask, letter) in [(8, 'i'), (4, 'o'), (2, 'r'), (1, 'w')] {
        if bits & mask != 0 {
            text.push(letter);
        }
    }
    if text.is_empty() {
        text.push('0');
    }
    text
}

fn format_fence(spec: FenceSpec) -> String {
    if spec.fm == 8 && spec.pred == 3 && spec.succ == 3 {
        "fence.tso".to_string()
    } else if spec.fm == 0 && spec.pred == 1 && spec.succ == 0 {
        // Zihintpause: PAUSE is the FENCE w, 0 HINT encoding.
        "pause".to_string()
    } else if spec.fm == 0 && spec.pred == 0xf && spec.succ == 0xf {
        "fence".to_string()
    } else {
        format!("fence {}, {}", fence_set(spec.pred), fence_set(spec.succ))
    }
}

fn rd(ins: &Instruction) -> &'static str {
    reg_name(ins.rd.unwrap_or(Reg::ZERO))
}

fn rs1(ins: &Instruction) -> &'static str {
    reg_name(ins.rs1.unwrap_or(Reg::ZERO))
}

fn rs2(ins: &Instruction) -> &'static str {
    reg_name(ins.rs2.unwrap_or(Reg::ZERO))
}

fn mem(ins: &Instruction) -> String {
    format!("{}({})", imm_operand(ins.imm), rs1(ins))
}

fn three_op(ins: &Instruction, m: &str) -> String {
    format!("{m} {}, {}, {}", rd(ins), rs1(ins), rs2(ins))
}

fn imm_op(ins: &Instruction, m: &str) -> String {
    format!("{m} {}, {}, {}", rd(ins), rs1(ins), imm_operand(ins.imm))
}

/// Render a decoded instruction as canonical assembly-like text.
pub fn format_instruction(ins: &Instruction) -> String {
    if let Op::Vector(v) = ins.op {
        return crate::vector::format::format_vector(&v);
    }
    let suffix = match ins.atomic_ordering() {
        Some(order) => match (order.aq, order.rl) {
            (true, true) => ".aqrl",
            (true, false) => ".aq",
            (false, true) => ".rl",
            (false, false) => "",
        },
        None => "",
    };
    let m = format!("{}{suffix}", ins.op.mnemonic());
    match ins.op {
        Op::Lui | Op::Auipc => format!("{m} {}, {}", rd(ins), imm_operand(ins.imm)),
        Op::Jal => format!("{m} {}, {}", rd(ins), imm_operand(ins.imm)),
        Op::Jalr => format!("{m} {}, {}", rd(ins), mem(ins)),
        Op::Beq | Op::Bne | Op::Blt | Op::Bge | Op::Bltu | Op::Bgeu => {
            format!("{m} {}, {}, {}", rs1(ins), rs2(ins), imm_operand(ins.imm))
        }
        Op::Lb | Op::Lh | Op::Lw | Op::Ld | Op::Lbu | Op::Lhu | Op::Lwu | Op::Flw | Op::Fld => {
            format!("{m} {}, {}", rd(ins), mem(ins))
        }
        Op::PrefetchI | Op::PrefetchR | Op::PrefetchW => format!("{m} {}", mem(ins)),
        Op::Sb | Op::Sh | Op::Sw | Op::Sd | Op::Fsw | Op::Fsd => {
            format!("{m} {}, {}", rs2(ins), mem(ins))
        }
        Op::Addi
        | Op::Slti
        | Op::Sltiu
        | Op::Xori
        | Op::Ori
        | Op::Andi
        | Op::Addiw
        | Op::Bclri
        | Op::Bexti
        | Op::Binvi
        | Op::Bseti
        | Op::SlliUw => imm_op(ins, &m),
        Op::Slli
        | Op::Srli
        | Op::Srai
        | Op::Slliw
        | Op::Srliw
        | Op::Sraiw
        | Op::Rori
        | Op::Roriw => imm_op(ins, &m),
        Op::Add
        | Op::Sub
        | Op::Sll
        | Op::Slt
        | Op::Sltu
        | Op::Xor
        | Op::Srl
        | Op::Sra
        | Op::Or
        | Op::And
        | Op::Addw
        | Op::Subw
        | Op::Sllw
        | Op::Srlw
        | Op::Sraw
        | Op::Mul
        | Op::Mulh
        | Op::Mulhsu
        | Op::Mulhu
        | Op::Div
        | Op::Divu
        | Op::Rem
        | Op::Remu
        | Op::Mulw
        | Op::Divw
        | Op::Divuw
        | Op::Remw
        | Op::Remuw
        | Op::Sh1Add
        | Op::Sh2Add
        | Op::Sh3Add
        | Op::Sh1AddUw
        | Op::Sh2AddUw
        | Op::Sh3AddUw
        | Op::AddUw
        | Op::Andn
        | Op::Orn
        | Op::Xnor
        | Op::Max
        | Op::Maxu
        | Op::Min
        | Op::Minu
        | Op::Rol
        | Op::Ror
        | Op::Rolw
        | Op::Rorw
        | Op::Bclr
        | Op::Bext
        | Op::Binv
        | Op::Bset => three_op(ins, &m),
        Op::Clz
        | Op::Ctz
        | Op::Cpop
        | Op::SextB
        | Op::SextH
        | Op::ZextH
        | Op::OrcB
        | Op::Rev8
        | Op::Clzw
        | Op::Ctzw
        | Op::Cpopw => format!("{m} {}, {}", rd(ins), rs1(ins)),
        // Scalar cryptography: three-operand register forms.
        Op::Pack
        | Op::Packh
        | Op::Packw
        | Op::Clmul
        | Op::Clmulh
        | Op::Clmulr
        | Op::CzeroEqz
        | Op::CzeroNez
        | Op::Xperm4
        | Op::Xperm8
        | Op::Aes64Es
        | Op::Aes64Esm
        | Op::Aes64Ds
        | Op::Aes64Dsm
        | Op::Aes64Ks2 => three_op(ins, &m),
        // Scalar cryptography: unary transform forms.
        Op::Brev8
        | Op::Aes64Im
        | Op::Sha256Sum0
        | Op::Sha256Sum1
        | Op::Sha256Sig0
        | Op::Sha256Sig1
        | Op::Sha512Sum0
        | Op::Sha512Sum1
        | Op::Sha512Sig0
        | Op::Sha512Sig1
        | Op::Sm3P0
        | Op::Sm3P1 => format!("{m} {}, {}", rd(ins), rs1(ins)),
        Op::Aes64Ks1i => format!("{m} {}, {}, {}", rd(ins), rs1(ins), imm_operand(ins.imm)),
        Op::Ntl(n) => match n {
            2 => "ntl.p1".to_string(),
            3 => "ntl.pall".to_string(),
            4 => "ntl.s1".to_string(),
            5 => "ntl.all".to_string(),
            other => format!("ntl.{other}"),
        },
        Op::MopR(n) => format!("mop.r.{n} {}, {}", rd(ins), rs1(ins)),
        Op::MopRr(n) => format!("mop.rr.{n} {}, {}, {}", rd(ins), rs1(ins), rs2(ins)),
        Op::Sm4Ed | Op::Sm4Ks => {
            format!(
                "{m} {}, {}, {}, {}",
                rd(ins),
                rs1(ins),
                rs2(ins),
                imm_operand(ins.imm)
            )
        }
        Op::LrW | Op::LrD => format!("{m} {}, ({})", rd(ins), rs1(ins)),
        Op::ScW | Op::ScD => format!("{m} {}, {}, ({})", rd(ins), rs2(ins), rs1(ins)),
        Op::AmoSwapW
        | Op::AmoAddW
        | Op::AmoXorW
        | Op::AmoAndW
        | Op::AmoOrW
        | Op::AmoMinW
        | Op::AmoMaxW
        | Op::AmoMinuW
        | Op::AmoMaxuW
        | Op::AmoSwapD
        | Op::AmoAddD
        | Op::AmoXorD
        | Op::AmoAndD
        | Op::AmoOrD
        | Op::AmoMinD
        | Op::AmoMaxD
        | Op::AmoMinuD
        | Op::AmoMaxuD
        | Op::AmoCasW
        | Op::AmoCasD
        | Op::AmoCasQ => format!("{m} {}, {}, ({})", rd(ins), rs2(ins), rs1(ins)),
        Op::FaddS
        | Op::FsubS
        | Op::FmulS
        | Op::FdivS
        | Op::FaddD
        | Op::FsubD
        | Op::FmulD
        | Op::FdivD
        | Op::FsgnjS
        | Op::FsgnjnS
        | Op::FsgnjxS
        | Op::FminS
        | Op::FmaxS
        | Op::FsgnjD
        | Op::FsgnjnD
        | Op::FsgnjxD
        | Op::FminD
        | Op::FmaxD => format!(
            "{m} {}, {}, {}{}",
            rd(ins),
            rs1(ins),
            rs2(ins),
            rm_suffix(ins)
        ),
        Op::FsqrtS | Op::FsqrtD => {
            format!("{m} {}, {}{}", rd(ins), rs1(ins), rm_suffix(ins))
        }
        Op::FmaddS
        | Op::FmsubS
        | Op::FnmsubS
        | Op::FnmaddS
        | Op::FmaddD
        | Op::FmsubD
        | Op::FnmsubD
        | Op::FnmaddD => format!(
            "{m} {}, {}, {}, {}{}",
            rd(ins),
            rs1(ins),
            rs2(ins),
            reg_name(ins.rs3.unwrap_or(Reg::f(0).unwrap())),
            rm_suffix(ins)
        ),
        Op::FeqS | Op::FltS | Op::FleS | Op::FeqD | Op::FltD | Op::FleD => {
            format!("{m} {}, {}, {}", rd(ins), rs1(ins), rs2(ins))
        }
        Op::FclassS | Op::FclassD | Op::FmvXW | Op::FmvXD => {
            format!("{m} {}, {}", rd(ins), rs1(ins))
        }
        Op::FmvWX | Op::FmvDX => format!("{m} {}, {}", rd(ins), rs1(ins)),
        Op::FcvtWS
        | Op::FcvtWuS
        | Op::FcvtLS
        | Op::FcvtLuS
        | Op::FcvtWD
        | Op::FcvtWuD
        | Op::FcvtLD
        | Op::FcvtLuD
        | Op::FcvtSW
        | Op::FcvtSWu
        | Op::FcvtSL
        | Op::FcvtSLu
        | Op::FcvtDW
        | Op::FcvtDWu
        | Op::FcvtDL
        | Op::FcvtDLu
        | Op::FcvtSD
        | Op::FcvtDS => {
            format!("{m} {}, {}{}", rd(ins), rs1(ins), rm_suffix(ins))
        }
        Op::Fence => match ins.imm {
            Some(Imm::Fence(spec)) => format_fence(spec),
            _ => "fence".to_string(),
        },
        Op::FenceI
        | Op::Ecall
        | Op::Ebreak
        | Op::Mret
        | Op::Sret
        | Op::Wfi
        | Op::SfenceWInval
        | Op::SfenceInvalIr => m.to_string(),
        Op::SfenceVma | Op::SinvalVma | Op::HfenceVvma | Op::HfenceGvma => {
            format!("{m} {}, {}", rs1(ins), rs2(ins))
        }
        Op::CboClean | Op::CboFlush | Op::CboInval | Op::CboZero => {
            format!("{m} ({})", rs1(ins))
        }
        Op::Csrrw | Op::Csrrs | Op::Csrrc => {
            format!(
                "{m} {}, {}, {}",
                rd(ins),
                csr_name(ins.csr.unwrap_or(CsrAddr(0))),
                rs1(ins)
            )
        }
        Op::Csrrwi | Op::Csrrsi | Op::Csrrci => {
            format!(
                "{m} {}, {}, {}",
                rd(ins),
                csr_name(ins.csr.unwrap_or(CsrAddr(0))),
                imm_operand(ins.imm)
            )
        }
        Op::AmeAcquire => format!("{m} {}, {}", rd(ins), rs1(ins)),
        Op::AmeRelease => m,
        Op::Agettyp => format!("{m} {}, {}", rd(ins), aname(ins.rs1)),
        Op::Asettyp => format!("{m} {}, {}", aname(ins.rd), rs1(ins)),
        Op::Mgettyp => format!("{m} {}, {}", rd(ins), mname(ins.rs1)),
        Op::Msettyp => format!("{m} {}, {}", mname(ins.rd), rs1(ins)),
        Op::MzeroAcc => format!("{m} {}", aname(ins.rd)),
        Op::MzeroM => format!("{m} {}", mname(ins.rd)),
        Op::MmovMA => format!("{m} {}, {}", mname(ins.rd), aname(ins.rs1)),
        Op::MmovAM => format!("{m} {}, {}", aname(ins.rd), mname(ins.rs1)),
        Op::MmovMM => format!("{m} {}, {}", mname(ins.rd), mname(ins.rs1)),
        Op::Mmulacc2d | Op::MmulaccEw => format!(
            "{m} {}, {}, {}",
            aname(ins.rd),
            mname(ins.rs1),
            mname(ins.rs2)
        ),
        Op::MlsRm | Op::MlsCm | Op::Mls1r | Op::MssRm | Op::MssCm | Op::Mss1r => {
            format!("{m} {}, {}", mname(ins.rd), rs1(ins))
        }
        Op::Vector(_) => unreachable!("vector instructions format through the vector path"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::decode;

    fn text(word: u32) -> String {
        format_instruction(&decode(word).unwrap())
    }

    #[test]
    fn formats_common_instructions() {
        assert_eq!(text(0x0015_0513), "addi a0, a0, 1");
        assert_eq!(text(0x0010_02b7), "lui t0, 0x100000");
        assert_eq!(text(0x0062_a023), "sw t1, 0(t0)");
        assert_eq!(text(0xffdf_f0ef), "jal ra, -0x4");
        assert_eq!(text(0x00b5_0463), "beq a0, a1, 0x8");
        assert_eq!(text(0x0035_1513), "slli a0, a0, 3");
        assert_eq!(text(0x0215_8533), "mul a0, a1, ra");
    }

    #[test]
    fn formats_csr_system_and_m() {
        assert_eq!(text(0x3405_1073), "csrrw zero, mscratch, a0");
        assert_eq!(text(0x3400_5073), "csrrwi zero, mscratch, 0");
        assert_eq!(text(0x0000_0073), "ecall");
        assert_eq!(text(0x3020_0073), "mret");
        assert_eq!(text(0x02c5_8533), "mul a0, a1, a2");
    }

    #[test]
    fn formats_fence_and_atomic_ordering() {
        assert_eq!(text(0x0ff0_000f), "fence");
        assert_eq!(text(0x0330_000f), "fence rw, rw");
        assert_eq!(text(0x0210_000f), "fence r, w");
        assert_eq!(text(0x0120_000f), "fence w, r");
        assert_eq!(text(0x0300_000f), "fence rw, 0");
        assert_eq!(text(0x8330_000f), "fence.tso");
        assert_eq!(text(0x1405_a52f), "lr.w.aq a0, (a1)");
        assert_eq!(text(0x1ab6_352f), "sc.d.rl a0, a1, (a2)");
        assert_eq!(text(0x06b6_252f), "amoadd.w.aqrl a0, a1, (a2)");
    }

    #[test]
    fn formats_unprivileged_and_svinval_breadth() {
        assert_eq!(text(0x0ac5_a533), "clmulr a0, a1, a2");
        assert_eq!(text(0x0ec5_d533), "czero.eqz a0, a1, a2");
        assert_eq!(text(0x0ec5_f533), "czero.nez a0, a1, a2");
        assert_eq!(text(0x0100_000f), "pause");
        assert_eq!(text(0x0020_0033), "ntl.p1");
        assert_eq!(text(0x0030_0033), "ntl.pall");
        assert_eq!(text(0x0040_0033), "ntl.s1");
        assert_eq!(text(0x0050_0033), "ntl.all");
        assert_eq!(text(0x81c5_c573), "mop.r.0 a0, a1");
        assert_eq!(text(0x85d5_c573), "mop.r.5 a0, a1");
        assert_eq!(text(0xcdf5_c573), "mop.r.31 a0, a1");
        assert_eq!(text(0x82c5_c573), "mop.rr.0 a0, a1, a2");
        assert_eq!(text(0xc6c5_c573), "mop.rr.5 a0, a1, a2");
        assert_eq!(text(0x28b6_252f), "amocas.w a0, a1, (a2)");
        assert_eq!(text(0x28b6_352f), "amocas.d a0, a1, (a2)");
        assert_eq!(text(0x28c7_452f), "amocas.q a0, a2, (a4)");
        assert_eq!(text(0x2cb6_252f), "amocas.w.aq a0, a1, (a2)");
        assert_eq!(text(0x2ab6_352f), "amocas.d.rl a0, a1, (a2)");
        assert_eq!(text(0x16b5_0073), "sinval.vma a0, a1");
        assert_eq!(text(0x1800_0073), "sfence.w.inval");
        assert_eq!(text(0x1810_0073), "sfence.inval.ir");
    }

    #[test]
    fn formats_cmo_and_prefetch() {
        assert_eq!(text(0x0005_200f), "cbo.inval (a0)");
        assert_eq!(text(0x0015_200f), "cbo.clean (a0)");
        assert_eq!(text(0x0025_200f), "cbo.flush (a0)");
        assert_eq!(text(0x0045_200f), "cbo.zero (a0)");
        assert_eq!(text(0x0005_6013), "prefetch.i 0(a0)");
        assert_eq!(text(0x0215_6013), "prefetch.r 32(a0)");
        assert_eq!(text(0x0435_6013), "prefetch.w 64(a0)");
        assert_eq!(text(0xfe05_6013), "prefetch.i -32(a0)");
    }

    #[test]
    fn formats_scalar_crypto() {
        assert_eq!(text(0x08c5_c533), "pack a0, a1, a2");
        assert_eq!(text(0x08c5_c53b), "packw a0, a1, a2");
        assert_eq!(text(0x6875_d513), "brev8 a0, a1");
        assert_eq!(text(0x0ac5_9533), "clmul a0, a1, a2");
        assert_eq!(text(0x28c5_c533), "xperm8 a0, a1, a2");
        assert_eq!(text(0x32c5_8533), "aes64es a0, a1, a2");
        assert_eq!(text(0x3005_9513), "aes64im a0, a1");
        assert_eq!(text(0x3175_1513), "aes64ks1i a0, a0, 7");
        assert_eq!(text(0x7ec5_8533), "aes64ks2 a0, a1, a2");
        assert_eq!(text(0x1065_9513), "sha512sig0 a0, a1");
        assert_eq!(text(0x1095_9513), "sm3p1 a0, a1");
        assert_eq!(text(0x70c5_8533), "sm4ed a0, a1, a2, 1");
        assert_eq!(text(0xf4c5_8533), "sm4ks a0, a1, a2, 3");
    }
}
