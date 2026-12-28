// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! T-MC-XCHECK: LLVM MC assemble/decode cross-check (Tier-1 binary, env-gated).
//! For every curated instruction: llvm-mc assemble -> simIR decode -> simIR encode == bytes
//! (32-bit) and simIR format -> llvm-mc reassemble == original bytes. Compressed cases
//! round-trip through the canonical expanded form (llvm-mc re-compresses when +c is on).
//! Skipped (passes) when SIM_LLVM_MC is unset or not executable.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use isa::{Imm, Instruction, Op, RawInsn};

const MATTR_32: &str = "+m,+a,+f,+d,+zba,+zbb,+zbs,+zicsr,+zifencei,+h";
const MATTR_RVC: &str = "+m,+a,+f,+d,+c,+zba,+zbb,+zbs,+zicsr,+zifencei,+h";
const MATTR_VEC: &str = "+m,+a,+f,+d,+c,+zba,+zbb,+zbs,+zicsr,+zifencei,+zve64x";
const MATTR_CRYPTO: &str = "+m,+a,+f,+d,+zba,+zbb,+zbs,+zicsr,+zifencei,+h,+zbkb,+zbkc,+zbkx,+zknd,+zkne,+zknh,+zksed,+zksh";
const MATTR_UNPRIV: &str = "+m,+a,+f,+d,+zba,+zbb,+zbs,+zicsr,+zifencei,+h,+zbc,+zicond,+zihintpause,+zihintntl,+zimop,+zacas";
const MATTR_SV: &str =
    "+m,+a,+f,+d,+zba,+zbb,+zbs,+zicsr,+zifencei,+h,+svpbmt,+svinval,+svade,+svvptc";
const MATTR_CMO: &str = "+m,+a,+f,+d,+zba,+zbb,+zbs,+zicsr,+zifencei,+h,+zicbom,+zicboz,+zicbop";

const CORPUS_UNPRIV: &[&str] = &[
    "clmulr a0, a1, a2",
    "czero.eqz a0, a1, a2",
    "czero.nez a0, a1, a2",
    "pause",
    "ntl.p1",
    "ntl.pall",
    "ntl.s1",
    "ntl.all",
    "mop.r.0 a0, a1",
    "mop.r.5 a0, a1",
    "mop.r.31 a0, a1",
    "mop.rr.0 a0, a1, a2",
    "mop.rr.5 a0, a1, a2",
    "mop.rr.7 a0, a1, a2",
    "amocas.w a0, a1, (a2)",
    "amocas.d a0, a1, (a2)",
    "amocas.q a0, a2, (a4)",
    "amocas.w.aq a0, a1, (a2)",
    "amocas.d.rl a0, a1, (a2)",
];

const CORPUS_SV: &[&str] = &[
    "sinval.vma a0, a1",
    "sinval.vma zero, zero",
    "sfence.w.inval",
    "sfence.inval.ir",
];

const CORPUS_CMO: &[&str] = &[
    "cbo.inval (a0)",
    "cbo.clean (a1)",
    "cbo.flush (a2)",
    "cbo.zero (a3)",
    "prefetch.i 0(a0)",
    "prefetch.i 32(a0)",
    "prefetch.i -32(a1)",
    "prefetch.r 64(a2)",
    "prefetch.w 2016(a3)",
];

const CORPUS_CRYPTO: &[&str] = &[
    "pack a0, a1, a2",
    "packh a0, a1, a2",
    "packw a0, a1, a2",
    "brev8 a0, a1",
    "clmul a0, a1, a2",
    "clmulh a0, a1, a2",
    "xperm4 a0, a1, a2",
    "xperm8 a0, a1, a2",
    "aes64es a0, a1, a2",
    "aes64esm a0, a1, a2",
    "aes64ds a0, a1, a2",
    "aes64dsm a0, a1, a2",
    "aes64im a0, a1",
    "aes64ks1i a0, a1, 7",
    "aes64ks1i a0, a1, 10",
    "aes64ks2 a0, a1, a2",
    "sha256sum0 a0, a1",
    "sha256sum1 a0, a1",
    "sha256sig0 a0, a1",
    "sha256sig1 a0, a1",
    "sha512sum0 a0, a1",
    "sha512sum1 a0, a1",
    "sha512sig0 a0, a1",
    "sha512sig1 a0, a1",
    "sm3p0 a0, a1",
    "sm3p1 a0, a1",
    "sm4ed a0, a1, a2, 0",
    "sm4ed a0, a1, a2, 1",
    "sm4ed a0, a1, a2, 2",
    "sm4ed a0, a1, a2, 3",
    "sm4ks a0, a1, a2, 0",
    "sm4ks a0, a1, a2, 1",
    "sm4ks a0, a1, a2, 2",
    "sm4ks a0, a1, a2, 3",
];

const CORPUS_VEC: &[&str] = &[
    "vsetvli a0, a1, e32, m1, ta, ma",
    "vsetivli a0, 3, e8, m1",
    "vsetvl a0, a1, a2",
    "vadd.vv v1, v2, v3",
    "vsub.vx v1, v2, a0",
    "vrsub.vi v1, v2, -1",
    "vmslt.vv v1, v2, v3",
    "vsaddu.vv v1, v2, v3",
    "vsmul.vx v1, v2, a0",
    "vssrl.vi v1, v2, 3",
    "vdiv.vv v1, v2, v3",
    "vmacc.vv v1, v2, v3",
    "vwaddu.vv v1, v2, v3",
    "vwaddu.wv v1, v2, v3",
    "vwmacc.vv v1, v2, v3",
    "vwmaccus.vx v1, a0, v2",
    "vnsrl.wv v1, v2, v3",
    "vnclip.wi v1, v2, 3",
    "vredsum.vs v1, v2, v3",
    "vwredsum.vs v1, v2, v3",
    "vslideup.vx v1, v2, a0",
    "vslidedown.vi v1, v2, 2",
    "vrgather.vv v1, v2, v3",
    "vrgatherei16.vv v1, v2, v3",
    "vcompress.vm v1, v2, v3",
    "vmsbf.m v1, v2",
    "viota.m v1, v2",
    "vid.v v1",
    "vmand.mm v1, v2, v3",
    "vzext.vf2 v1, v2",
    "vsext.vf4 v1, v2",
    "vmseq.vv v1, v2, v3",
    "vadc.vvm v1, v2, v3, v0",
    "vmadc.vvm v1, v2, v3, v0",
    "vmerge.vim v1, v2, -1, v0",
    "vmv.v.i v1, -1",
    "vmv.s.x v1, a0",
    "vmv.x.s a0, v2",
    "vcpop.m a0, v2",
    "vfirst.m a0, v2",
    "vmv1r.v v4, v8",
    "vmv2r.v v4, v8",
    "vle32.v v1, (a0)",
    "vse32.v v1, (a0)",
    "vle32ff.v v1, (a0)",
    "vlm.v v1, (a0)",
    "vsm.v v1, (a0)",
    "vl1re32.v v1, (a0)",
    "vs2r.v v2, (a0)",
    "vlse32.v v1, (a0), a1",
    "vssseg2e32.v v2, (a0), a1",
    "vluxei32.v v1, (a0), v2",
    "vloxei8.v v1, (a0), v2",
    "vsuxei16.v v1, (a0), v2",
    "vlseg2e32.v v2, (a0)",
    "vsseg2e32.v v2, (a0)",
];

const CORPUS_32: &[&str] = &[
    "lui a0, 0x12345",
    "auipc a1, 0x1",
    "jal ra, 16",
    "jalr ra, 0(a0)",
    "beq a0, a1, 8",
    "bne a0, a1, -8",
    "blt a0, a1, 8",
    "bge a0, a1, 8",
    "bltu a0, a1, 8",
    "bgeu a0, a1, 8",
    "lb a0, 16(a1)",
    "lh a0, 16(a1)",
    "lw a0, 16(a1)",
    "ld a0, 16(a1)",
    "lbu a0, 16(a1)",
    "lhu a0, 16(a1)",
    "lwu a0, 16(a1)",
    "sb a0, 16(a1)",
    "sh a0, 16(a1)",
    "sw a0, 16(a1)",
    "sd a0, 16(a1)",
    "addi a0, a1, 7",
    "slti a0, a1, -7",
    "sltiu a0, a1, 7",
    "xori a0, a1, 7",
    "ori a0, a1, 7",
    "andi a0, a1, 7",
    "slli a0, a1, 3",
    "srli a0, a1, 3",
    "srai a0, a1, 3",
    "add a0, a1, a2",
    "sub a0, a1, a2",
    "sll a0, a1, a2",
    "slt a0, a1, a2",
    "sltu a0, a1, a2",
    "xor a0, a1, a2",
    "srl a0, a1, a2",
    "sra a0, a1, a2",
    "or a0, a1, a2",
    "and a0, a1, a2",
    "addiw a0, a1, -7",
    "slliw a0, a1, 3",
    "srliw a0, a1, 3",
    "sraiw a0, a1, 3",
    "addw a0, a1, a2",
    "subw a0, a1, a2",
    "sllw a0, a1, a2",
    "srlw a0, a1, a2",
    "sraw a0, a1, a2",
    "fence",
    "fence rw, rw",
    "fence r, w",
    "fence w, r",
    "fence rw, 0",
    "fence.tso",
    "fence.i",
    "ecall",
    "ebreak",
    "mret",
    "sret",
    "wfi",
    "sfence.vma a0, a1",
    "hfence.vvma a0, a1",
    "hfence.gvma a0, a1",
    "csrrw a0, mstatus, a1",
    "csrrs a0, mstatus, a1",
    "csrrc a0, mstatus, a1",
    "csrrwi a0, mstatus, 5",
    "csrrsi a0, mstatus, 5",
    "csrrci a0, mstatus, 5",
    "mul a0, a1, a2",
    "mulh a0, a1, a2",
    "mulhsu a0, a1, a2",
    "mulhu a0, a1, a2",
    "div a0, a1, a2",
    "divu a0, a1, a2",
    "rem a0, a1, a2",
    "remu a0, a1, a2",
    "mulw a0, a1, a2",
    "divw a0, a1, a2",
    "divuw a0, a1, a2",
    "remw a0, a1, a2",
    "remuw a0, a1, a2",
    "lr.w a0, (a1)",
    "lr.d a0, (a1)",
    "sc.w a0, a1, (a2)",
    "sc.d a0, a1, (a2)",
    "lr.w.aq a0, (a1)",
    "lr.d.rl a0, (a1)",
    "sc.w.rl a0, a1, (a2)",
    "sc.d.aqrl a0, a1, (a2)",
    "amoswap.w a0, a1, (a2)",
    "amoadd.w a0, a1, (a2)",
    "amoxor.w a0, a1, (a2)",
    "amoand.w a0, a1, (a2)",
    "amoor.w a0, a1, (a2)",
    "amomin.w a0, a1, (a2)",
    "amomax.w a0, a1, (a2)",
    "amominu.w a0, a1, (a2)",
    "amomaxu.w a0, a1, (a2)",
    "amoadd.w.aq a0, a1, (a2)",
    "amoxor.w.rl a0, a1, (a2)",
    "amoadd.w.aqrl a0, a1, (a2)",
    "amoswap.d a0, a1, (a2)",
    "amoadd.d a0, a1, (a2)",
    "amoxor.d a0, a1, (a2)",
    "amoand.d a0, a1, (a2)",
    "amoor.d a0, a1, (a2)",
    "amomin.d a0, a1, (a2)",
    "amomax.d a0, a1, (a2)",
    "amominu.d a0, a1, (a2)",
    "amomaxu.d a0, a1, (a2)",
    "amoswap.d.aq a0, a1, (a2)",
    "amoor.d.rl a0, a1, (a2)",
    "amomaxu.d.aqrl a0, a1, (a2)",
    "sh1add a0, a1, a2",
    "sh2add a0, a1, a2",
    "sh3add a0, a1, a2",
    "sh1add.uw a0, a1, a2",
    "sh2add.uw a0, a1, a2",
    "sh3add.uw a0, a1, a2",
    "add.uw a0, a1, a2",
    "slli.uw a0, a1, 5",
    "andn a0, a1, a2",
    "orn a0, a1, a2",
    "xnor a0, a1, a2",
    "clz a0, a1",
    "ctz a0, a1",
    "cpop a0, a1",
    "max a0, a1, a2",
    "maxu a0, a1, a2",
    "min a0, a1, a2",
    "minu a0, a1, a2",
    "sext.b a0, a1",
    "sext.h a0, a1",
    "zext.h a0, a1",
    "rol a0, a1, a2",
    "ror a0, a1, a2",
    "rori a0, a1, 5",
    "orc.b a0, a1",
    "rev8 a0, a1",
    "bclr a0, a1, a2",
    "bclri a0, a1, 5",
    "bext a0, a1, a2",
    "bexti a0, a1, 5",
    "binv a0, a1, a2",
    "binvi a0, a1, 5",
    "bset a0, a1, a2",
    "bseti a0, a1, 5",
    "rolw a0, a1, a2",
    "rorw a0, a1, a2",
    "roriw a0, a1, 5",
    "clzw a0, a1",
    "ctzw a0, a1",
    "cpopw a0, a1",
    "flw fa0, 16(a1)",
    "fsw fa0, 16(a1)",
    "fadd.s fa0, fa1, fa2",
    "fsub.s fa0, fa1, fa2",
    "fmul.s fa0, fa1, fa2",
    "fdiv.s fa0, fa1, fa2",
    "fsqrt.s fa0, fa1",
    "fsgnj.s fa0, fa1, fa2",
    "fsgnjn.s fa0, fa1, fa2",
    "fsgnjx.s fa0, fa1, fa2",
    "fmin.s fa0, fa1, fa2",
    "fmax.s fa0, fa1, fa2",
    "fmadd.s fa0, fa1, fa2, fa3",
    "fmsub.s fa0, fa1, fa2, fa3",
    "fnmsub.s fa0, fa1, fa2, fa3",
    "fnmadd.s fa0, fa1, fa2, fa3",
    "feq.s a0, fa1, fa2",
    "flt.s a0, fa1, fa2",
    "fle.s a0, fa1, fa2",
    "fclass.s a0, fa1",
    "fmv.x.w a0, fa1",
    "fmv.w.x fa0, a1",
    "fcvt.w.s a0, fa1",
    "fcvt.wu.s a0, fa1",
    "fcvt.l.s a0, fa1",
    "fcvt.lu.s a0, fa1",
    "fcvt.s.w fa0, a1",
    "fcvt.s.wu fa0, a1",
    "fcvt.s.l fa0, a1",
    "fcvt.s.lu fa0, a1",
    "fadd.s fa0, fa1, fa2, rtz",
    "fld fa0, 16(a1)",
    "fsd fa0, 16(a1)",
    "fadd.d fa0, fa1, fa2",
    "fsub.d fa0, fa1, fa2",
    "fmul.d fa0, fa1, fa2",
    "fdiv.d fa0, fa1, fa2",
    "fsqrt.d fa0, fa1",
    "fsgnj.d fa0, fa1, fa2",
    "fsgnjn.d fa0, fa1, fa2",
    "fsgnjx.d fa0, fa1, fa2",
    "fmin.d fa0, fa1, fa2",
    "fmax.d fa0, fa1, fa2",
    "fmadd.d fa0, fa1, fa2, fa3",
    "fmsub.d fa0, fa1, fa2, fa3",
    "fnmsub.d fa0, fa1, fa2, fa3",
    "fnmadd.d fa0, fa1, fa2, fa3",
    "feq.d a0, fa1, fa2",
    "flt.d a0, fa1, fa2",
    "fle.d a0, fa1, fa2",
    "fclass.d a0, fa1",
    "fmv.x.d a0, fa1",
    "fmv.d.x fa0, a1",
    "fcvt.w.d a0, fa1",
    "fcvt.wu.d a0, fa1",
    "fcvt.l.d a0, fa1",
    "fcvt.lu.d a0, fa1",
    "fcvt.d.w fa0, a1",
    "fcvt.d.wu fa0, a1",
    "fcvt.d.l fa0, a1",
    "fcvt.d.lu fa0, a1",
    "fcvt.s.d fa0, fa1",
    "fcvt.d.s fa0, fa1",
];

const CORPUS_RVC: &[&str] = &[
    "c.addi a0, 1",
    "c.addi sp, -16",
    "c.addi4spn a0, sp, 16",
    "c.addi16sp sp, 32",
    "c.li a0, 5",
    "c.lui a0, 0x10",
    "c.srli a0, 3",
    "c.srai a0, 3",
    "c.andi a0, 5",
    "c.sub a0, a1",
    "c.xor a0, a1",
    "c.or a0, a1",
    "c.and a0, a1",
    "c.subw a0, a1",
    "c.addw a0, a1",
    "c.j 8",
    "c.beqz a0, 8",
    "c.bnez a0, 8",
    "c.slli a0, 3",
    "c.fld fa0, 8(a1)",
    "c.lw a0, 4(a1)",
    "c.ld a0, 8(a1)",
    "c.fsd fa0, 8(a1)",
    "c.sw a0, 4(a1)",
    "c.sd a0, 8(a1)",
    "c.jr ra",
    "c.jalr a0",
    "c.mv a0, a1",
    "c.add a0, a1",
    "c.ebreak",
    "c.nop",
    "c.addiw a0, 3",
    "c.fldsp fa0, 8(sp)",
    "c.lwsp a0, 8(sp)",
    "c.ldsp a0, 8(sp)",
    "c.fsdsp fa0, 8(sp)",
    "c.swsp a0, 8(sp)",
    "c.sdsp a0, 8(sp)",
];

const ILLEGAL_WORDS: &[u32] = &[0x0000_0000, 0xffff_ffff, 0x0000_000b];

fn out_dir(name: &str) -> PathBuf {
    let dir = match std::env::var_os("CARGO_TARGET_TMPDIR") {
        Some(path) => PathBuf::from(path).join("mc_xcheck").join(name),
        None => std::env::temp_dir()
            .join("simir-mc-xcheck-tests")
            .join(name),
    };
    fs::create_dir_all(&dir).expect("create out dir");
    dir
}

fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn mc_path() -> Option<String> {
    let value = std::env::var("SIM_LLVM_MC").ok()?;
    if value.is_empty() || !is_executable(Path::new(&value)) {
        return None;
    }
    Some(value)
}

struct Encoded {
    text: String,
    mnemonic: String,
    bytes: Vec<u8>,
}

/// Assemble one instruction per line with `llvm-mc -show-encoding` and parse the encodings.
fn assemble(mc: &str, mattr: &str, lines: &[String], file: &Path) -> Vec<Encoded> {
    let mut source = String::new();
    for line in lines {
        source.push_str(line);
        source.push('\n');
    }
    fs::write(file, source).expect("write asm file");
    let output = Command::new(mc)
        .args([
            "-triple=riscv64",
            &format!("-mattr={mattr}"),
            "-show-encoding",
            "-M",
            "no-aliases",
        ])
        .arg(file)
        .output()
        .expect("run llvm-mc");
    assert!(
        output.status.success(),
        "llvm-mc failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut encoded = Vec::new();
    for line in stdout.lines() {
        let Some((asm, encoding)) = line.split_once("# encoding: [") else {
            continue;
        };
        let hex = encoding.split(']').next().expect("encoding close bracket");
        let bytes: Vec<u8> = hex
            .split(',')
            .map(|part| {
                u8::from_str_radix(part.trim().trim_start_matches("0x"), 16)
                    .unwrap_or_else(|_| panic!("bad encoding byte {part:?} in line {line:?}"))
            })
            .collect();
        let text = asm.trim().to_string();
        let mnemonic = text
            .split_whitespace()
            .next()
            .expect("mnemonic in canonical asm")
            .to_string();
        encoded.push(Encoded {
            text,
            mnemonic,
            bytes,
        });
    }
    assert_eq!(
        encoded.len(),
        lines.len(),
        "expected one encoding per input line; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    encoded
}

/// Render simIR canonical assembly for llvm-mc: U-type immediates are printed as shifted
/// 32-bit values (`lui a0, 0x12345000`) while llvm-mc expects the unshifted 20-bit field.
fn sim_text_for_llvm(ins: &Instruction) -> String {
    let text = isa::format_instruction(ins);
    if matches!(ins.op, Op::Lui | Op::Auipc)
        && let Some(Imm::U(value)) = ins.imm
    {
        let imm20 = ((value as u32) >> 12) & 0x000f_ffff;
        let (mnemonic, rest) = text.split_once(' ').expect("U-type has operands");
        let (rd, _) = rest.split_once(',').expect("U-type has two operands");
        return format!("{mnemonic} {}, 0x{imm20:x}", rd.trim());
    }
    text
}

fn check_32bit_case(case: &str, index: usize, original: &Encoded) -> String {
    assert_eq!(
        original.bytes.len(),
        4,
        "32-bit case {index} {case:?} assembled to {} bytes",
        original.bytes.len()
    );
    let word = u32::from_le_bytes(original.bytes.as_slice().try_into().unwrap());
    let ins = isa::decode(word)
        .unwrap_or_else(|error| panic!("simIR decode failed for {case:?} ({word:#010x}): {error}"));
    assert_eq!(ins.raw, RawInsn::word(word), "raw bits for {case:?}");
    let sim_text = sim_text_for_llvm(&ins);
    let sim_mnemonic = sim_text
        .split_whitespace()
        .next()
        .expect("formatted instruction has mnemonic");
    // Zihintpause is the FENCE w,0 encoding and Zihintntl hints are add x0,x0,xN encodings;
    // llvm's -M no-aliases prints the base mnemonics while simIR renders the hint names.
    let mnemonic_matches = sim_mnemonic == original.mnemonic
        || (sim_mnemonic == "pause" && original.mnemonic == "fence")
        || (sim_mnemonic.starts_with("ntl.") && original.mnemonic == "add");
    assert!(
        mnemonic_matches,
        "mnemonic mismatch for {case:?} (llvm canonical: {:?})",
        original.text
    );
    let encoded = isa::encode(&ins)
        .unwrap_or_else(|error| panic!("simIR encode failed for {case:?}: {error:?}"));
    assert_eq!(
        encoded, word,
        "simIR re-encode mismatch for {case:?} (llvm canonical: {:?})",
        original.text
    );
    sim_text
}

fn check_rvc_case(case: &str, index: usize, original: &Encoded) -> String {
    assert_eq!(
        original.bytes.len(),
        2,
        "RVC case {index} {case:?} assembled to {} bytes",
        original.bytes.len()
    );
    let half = u16::from_le_bytes(original.bytes.as_slice().try_into().unwrap());
    let ins = isa::decode_compressed(half).unwrap_or_else(|error| {
        panic!("simIR decode_compressed failed for {case:?} ({half:#06x}): {error}")
    });
    assert_eq!(ins.raw, RawInsn::half(half), "raw bits for {case:?}");
    sim_text_for_llvm(&ins)
}

fn assert_roundtrip(
    cases: &[&str],
    originals: &[Encoded],
    reassembled: &[Encoded],
    sim_texts: &[String],
) {
    assert_eq!(reassembled.len(), originals.len());
    for (index, (case, original)) in cases.iter().zip(originals.iter()).enumerate() {
        assert_eq!(
            reassembled[index].bytes, original.bytes,
            "llvm-mc reassembly mismatch for {case:?}: simIR text {:?} (llvm canonical: {:?})",
            sim_texts[index], original.text
        );
    }
}

#[test]
fn llvm_mc_assembles_simir_decodes_and_reassembles_identically() {
    let Some(mc) = mc_path() else {
        println!("mc_xcheck: SKIP (SIM_LLVM_MC unset or not executable)");
        return;
    };
    let out = out_dir("roundtrip");
    let lines32: Vec<String> = CORPUS_32.iter().map(|line| line.to_string()).collect();
    let encoded32 = assemble(&mc, MATTR_32, &lines32, &out.join("corpus32.s"));
    let sim_texts32: Vec<String> = CORPUS_32
        .iter()
        .zip(encoded32.iter())
        .enumerate()
        .map(|(index, (case, original))| check_32bit_case(case, index, original))
        .collect();
    let reassembled32 = assemble(&mc, MATTR_32, &sim_texts32, &out.join("sim32.s"));
    assert_roundtrip(CORPUS_32, &encoded32, &reassembled32, &sim_texts32);

    let lines16: Vec<String> = CORPUS_RVC.iter().map(|line| line.to_string()).collect();
    let encoded16 = assemble(&mc, MATTR_RVC, &lines16, &out.join("corpus16.s"));
    let sim_texts16: Vec<String> = CORPUS_RVC
        .iter()
        .zip(encoded16.iter())
        .enumerate()
        .map(|(index, (case, original))| check_rvc_case(case, index, original))
        .collect();
    let reassembled16 = assemble(&mc, MATTR_RVC, &sim_texts16, &out.join("sim16.s"));
    assert_roundtrip(CORPUS_RVC, &encoded16, &reassembled16, &sim_texts16);

    let linesvec: Vec<String> = CORPUS_VEC.iter().map(|line| line.to_string()).collect();
    let encodedvec = assemble(&mc, MATTR_VEC, &linesvec, &out.join("corpusvec.s"));
    let sim_textsvec: Vec<String> = CORPUS_VEC
        .iter()
        .zip(encodedvec.iter())
        .enumerate()
        .map(|(index, (case, original))| check_32bit_case(case, index, original))
        .collect();
    let reassembledvec = assemble(&mc, MATTR_VEC, &sim_textsvec, &out.join("simvec.s"));
    assert_roundtrip(CORPUS_VEC, &encodedvec, &reassembledvec, &sim_textsvec);

    let linescrypto: Vec<String> = CORPUS_CRYPTO.iter().map(|line| line.to_string()).collect();
    let encodedcrypto = assemble(&mc, MATTR_CRYPTO, &linescrypto, &out.join("corpuscrypto.s"));
    let sim_textscrypto: Vec<String> = CORPUS_CRYPTO
        .iter()
        .zip(encodedcrypto.iter())
        .enumerate()
        .map(|(index, (case, original))| check_32bit_case(case, index, original))
        .collect();
    let reassembledcrypto = assemble(
        &mc,
        MATTR_CRYPTO,
        &sim_textscrypto,
        &out.join("simcrypto.s"),
    );
    assert_roundtrip(
        CORPUS_CRYPTO,
        &encodedcrypto,
        &reassembledcrypto,
        &sim_textscrypto,
    );

    let linesunpriv: Vec<String> = CORPUS_UNPRIV.iter().map(|line| line.to_string()).collect();
    let encodedunpriv = assemble(&mc, MATTR_UNPRIV, &linesunpriv, &out.join("corpusunpriv.s"));
    let sim_textsunpriv: Vec<String> = CORPUS_UNPRIV
        .iter()
        .zip(encodedunpriv.iter())
        .enumerate()
        .map(|(index, (case, original))| check_32bit_case(case, index, original))
        .collect();
    let reassembledunpriv = assemble(
        &mc,
        MATTR_UNPRIV,
        &sim_textsunpriv,
        &out.join("simunpriv.s"),
    );
    assert_roundtrip(
        CORPUS_UNPRIV,
        &encodedunpriv,
        &reassembledunpriv,
        &sim_textsunpriv,
    );

    let linessv: Vec<String> = CORPUS_SV.iter().map(|line| line.to_string()).collect();
    let encodedsv = assemble(&mc, MATTR_SV, &linessv, &out.join("corpussv.s"));
    let sim_textssv: Vec<String> = CORPUS_SV
        .iter()
        .zip(encodedsv.iter())
        .enumerate()
        .map(|(index, (case, original))| check_32bit_case(case, index, original))
        .collect();
    let reassembledsv = assemble(&mc, MATTR_SV, &sim_textssv, &out.join("simsv.s"));
    assert_roundtrip(CORPUS_SV, &encodedsv, &reassembledsv, &sim_textssv);

    let linescmo: Vec<String> = CORPUS_CMO.iter().map(|line| line.to_string()).collect();
    let encodedcmo = assemble(&mc, MATTR_CMO, &linescmo, &out.join("corpuscmo.s"));
    let sim_textscmo: Vec<String> = CORPUS_CMO
        .iter()
        .zip(encodedcmo.iter())
        .enumerate()
        .map(|(index, (case, original))| check_32bit_case(case, index, original))
        .collect();
    let reassembledcmo = assemble(&mc, MATTR_CMO, &sim_textscmo, &out.join("simcmo.s"));
    assert_roundtrip(CORPUS_CMO, &encodedcmo, &reassembledcmo, &sim_textscmo);
}

#[test]
fn fence_fields_and_atomic_ordering_are_modeled() {
    // FENCE fm/pred/succ are retained as typed Imm::Fence fields and atomics carry the
    // aq/rl bits; encode preserves both and the formatter renders the ordering suffix.
    let fence = isa::decode(0x8330_000f).expect("decode fence.tso");
    assert_eq!(fence.op, Op::Fence);
    assert_eq!(
        fence.imm,
        Some(Imm::Fence(isa::FenceSpec {
            fm: 8,
            pred: 3,
            succ: 3
        }))
    );
    assert_eq!(isa::format_instruction(&fence), "fence.tso");
    assert_eq!(isa::encode(&fence).unwrap(), 0x8330_000f);

    let rw_rw = isa::decode(0x0330_000f).expect("decode fence rw, rw");
    assert_eq!(isa::format_instruction(&rw_rw), "fence rw, rw");
    assert_eq!(isa::encode(&rw_rw).unwrap(), 0x0330_000f);

    let amo = isa::decode(0x06b6_252f).expect("decode amoadd.w.aqrl");
    assert_eq!(amo.op, Op::AmoAddW);
    assert_eq!(isa::format_instruction(&amo), "amoadd.w.aqrl a0, a1, (a2)");
    assert_eq!(isa::encode(&amo).unwrap(), 0x06b6_252f);
}

#[test]
fn llvm_mc_and_simir_agree_on_illegal_encodings() {
    let Some(mc) = mc_path() else {
        println!("mc_xcheck: SKIP (SIM_LLVM_MC unset or not executable)");
        return;
    };
    let out = out_dir("illegal");
    let mut bytes_file = String::new();
    for word in ILLEGAL_WORDS {
        let rejected = if word & 0x3 == 0x3 {
            isa::decode(*word).is_err()
        } else {
            isa::decode_compressed(*word as u16).is_err()
        };
        assert!(rejected, "simIR accepted illegal encoding {word:#010x}");
        bytes_file.push_str(&format!(
            "0x{:02x} 0x{:02x} 0x{:02x} 0x{:02x}\n",
            word & 0xff,
            (word >> 8) & 0xff,
            (word >> 16) & 0xff,
            (word >> 24) & 0xff
        ));
    }
    let file = out.join("illegal.bin");
    fs::write(&file, bytes_file).expect("write illegal bytes");
    let output = Command::new(&mc)
        .args([
            "-disassemble",
            "-triple=riscv64",
            &format!("-mattr={MATTR_RVC}"),
            "-M",
            "no-aliases",
        ])
        .arg(&file)
        .output()
        .expect("run llvm-mc -disassemble");
    assert!(output.status.success(), "llvm-mc -disassemble failed");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stdout.contains("c.unimp"),
        "llvm-mc should report c.unimp for zero word: {stdout:?} {stderr:?}"
    );
    assert!(
        stderr.contains("invalid instruction encoding"),
        "llvm-mc should warn on illegal words: {stderr:?}"
    );
}
