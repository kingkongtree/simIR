//! Core typed ISA value types. Presentation (mnemonics/assembly text) is a method here,
//! never the execution representation.

/// A 5-bit architectural register: integer (x0..x31) or floating-point (f0..f31).
///
/// The register file is part of the type so FP instructions and integer instructions cannot
/// be confused by the decoder, effects, formatter or encoder. x0 is hardwired zero; f0 is a
/// normal FP register.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Reg {
    X(u8),
    F(u8),
}

impl Reg {
    /// Integer register constructor (alias kept for older call sites).
    pub const fn new(index: u8) -> Option<Self> {
        Self::x(index)
    }

    pub const fn x(index: u8) -> Option<Self> {
        if index < 32 {
            Some(Self::X(index))
        } else {
            None
        }
    }

    pub const fn f(index: u8) -> Option<Self> {
        if index < 32 {
            Some(Self::F(index))
        } else {
            None
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::X(i) | Self::F(i) => i as usize,
        }
    }

    pub const fn bits(self) -> u32 {
        self.index() as u32
    }

    pub const fn is_f(self) -> bool {
        matches!(self, Self::F(_))
    }

    pub const fn x_index(self) -> Option<u8> {
        match self {
            Self::X(i) => Some(i),
            Self::F(_) => None,
        }
    }

    pub const fn f_index(self) -> Option<u8> {
        match self {
            Self::F(i) => Some(i),
            Self::X(_) => None,
        }
    }

    pub const ZERO: Self = Self::X(0);
    pub const RA: Self = Self::X(1);
    pub const SP: Self = Self::X(2);
}

/// A 12-bit CSR address (numeric address is truth; names are presentation).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CsrAddr(pub u16);

impl CsrAddr {
    pub const fn new(bits: u16) -> Option<Self> {
        if bits < 0x1000 {
            Some(Self(bits))
        } else {
            None
        }
    }

    pub const fn bits(self) -> u16 {
        self.0
    }
}

/// FENCE predecessor/successor sets and fm field (bits 31:28 fm, 27:24 pred, 23:20 succ).
///
/// The RISC-V ordering sets use bit 3 = I, bit 2 = O, bit 1 = R, bit 0 = W. All three fields
/// are retained from the encoded word so decode/encode preserve any fm/pred/succ combination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FenceSpec {
    pub fm: u8,
    pub pred: u8,
    pub succ: u8,
}

impl FenceSpec {
    /// Extract the raw fence fields from a FENCE instruction word.
    pub const fn from_word(word: u32) -> Self {
        Self {
            fm: ((word >> 28) & 0x0f) as u8,
            pred: ((word >> 24) & 0x0f) as u8,
            succ: ((word >> 20) & 0x0f) as u8,
        }
    }

    /// Construct fields from values in 0..=15.
    pub const fn new(fm: u8, pred: u8, succ: u8) -> Option<Self> {
        if fm < 16 && pred < 16 && succ < 16 {
            Some(Self { fm, pred, succ })
        } else {
            None
        }
    }

    /// Encode the fields into bits 31:20 of a FENCE instruction word.
    pub const fn bits(self) -> u32 {
        ((self.fm as u32) << 28) | ((self.pred as u32) << 24) | ((self.succ as u32) << 20)
    }
}

/// Decoded immediate, already sign-extended / shifted to its architectural value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Imm {
    /// I-type (12-bit signed), also used for ordinary I-form immediates.
    I(i64),
    /// S-type (12-bit signed).
    S(i64),
    /// B-type (13-bit signed PC-relative).
    B(i64),
    /// U-type (upper 20 bits shifted left by 12, sign-extended from 32 bits).
    U(i64),
    /// J-type (21-bit signed PC-relative).
    J(i64),
    /// Shift amount (already masked to 6 or 5 bits by the decoder).
    Shamt(u32),
    /// 5-bit unsigned zero-extended immediate used by CSR immediate forms.
    Zimm(u8),
    /// 3-bit floating-point rounding mode (0 RNE, 1 RTZ, 2 RDN, 3 RUP, 4 RMM, 7 dynamic).
    Rm(u8),
    /// FENCE fm/pred/succ fields.
    Fence(FenceSpec),
}

impl Imm {
    pub const fn as_i64(self) -> Option<i64> {
        match self {
            Imm::I(v) | Imm::S(v) | Imm::B(v) | Imm::U(v) | Imm::J(v) => Some(v),
            Imm::Shamt(v) => Some(v as i64),
            Imm::Zimm(v) => Some(v as i64),
            Imm::Rm(v) => Some(v as i64),
            Imm::Fence(_) => None,
        }
    }

    pub const fn fence(self) -> Option<FenceSpec> {
        match self {
            Imm::Fence(spec) => Some(spec),
            _ => None,
        }
    }

    pub const fn shamt(self) -> Option<u32> {
        match self {
            Imm::Shamt(v) => Some(v),
            _ => None,
        }
    }

    pub const fn zimm(self) -> Option<u8> {
        match self {
            Imm::Zimm(v) => Some(v),
            _ => None,
        }
    }

    pub const fn rm(self) -> Option<u8> {
        match self {
            Imm::Rm(v) => Some(v),
            _ => None,
        }
    }
}

/// Raw instruction bits as fetched. `len` is 4 for a 32-bit instruction and 2 for a
/// compressed (RVC) instruction; for 16-bit instructions `bits` holds the 16-bit parcel
/// zero-extended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RawInsn {
    pub bits: u32,
    pub len: u8,
}

impl RawInsn {
    pub const fn word(bits: u32) -> Self {
        Self { bits, len: 4 }
    }

    pub const fn half(bits: u16) -> Self {
        Self {
            bits: bits as u32,
            len: 2,
        }
    }
}

/// Semantic operation. One variant per architectural operation; pseudo-instructions
/// (li/mv/ret/...) are resolved by the decoder into these operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Op {
    Lui,
    Auipc,
    Jal,
    Jalr,
    Beq,
    Bne,
    Blt,
    Bge,
    Bltu,
    Bgeu,
    Lb,
    Lh,
    Lw,
    Ld,
    Lbu,
    Lhu,
    Lwu,
    Sb,
    Sh,
    Sw,
    Sd,
    Addi,
    Slti,
    Sltiu,
    Xori,
    Ori,
    Andi,
    Slli,
    Srli,
    Srai,
    Add,
    Sub,
    Sll,
    Slt,
    Sltu,
    Xor,
    Srl,
    Sra,
    Or,
    And,
    Addiw,
    Slliw,
    Srliw,
    Sraiw,
    Addw,
    Subw,
    Sllw,
    Srlw,
    Sraw,
    Fence,
    FenceI,
    Ecall,
    Ebreak,
    Mret,
    Sret,
    SfenceVma,
    HfenceVvma,
    HfenceGvma,
    Wfi,
    Csrrw,
    Csrrs,
    Csrrc,
    Csrrwi,
    Csrrsi,
    Csrrci,
    Mul,
    Mulh,
    Mulhsu,
    Mulhu,
    Div,
    Divu,
    Rem,
    Remu,
    Mulw,
    Divw,
    Divuw,
    Remw,
    Remuw,
    // A (atomics)
    LrW,
    LrD,
    ScW,
    ScD,
    AmoSwapW,
    AmoAddW,
    AmoXorW,
    AmoAndW,
    AmoOrW,
    AmoMinW,
    AmoMaxW,
    AmoMinuW,
    AmoMaxuW,
    AmoSwapD,
    AmoAddD,
    AmoXorD,
    AmoAndD,
    AmoOrD,
    AmoMinD,
    AmoMaxD,
    AmoMinuD,
    AmoMaxuD,
    // B: Zba / Zbb / Zbs
    Sh1Add,
    Sh2Add,
    Sh3Add,
    Sh1AddUw,
    Sh2AddUw,
    Sh3AddUw,
    AddUw,
    SlliUw,
    Andn,
    Orn,
    Xnor,
    Clz,
    Ctz,
    Cpop,
    Max,
    Maxu,
    Min,
    Minu,
    SextB,
    SextH,
    ZextH,
    Rol,
    Ror,
    Rori,
    OrcB,
    Rev8,
    Bclr,
    Bclri,
    Bext,
    Bexti,
    Binv,
    Binvi,
    Bset,
    Bseti,
    Rolw,
    Rorw,
    Roriw,
    Clzw,
    Ctzw,
    Cpopw,
    // F
    Flw,
    Fsw,
    FaddS,
    FsubS,
    FmulS,
    FdivS,
    FsqrtS,
    FsgnjS,
    FsgnjnS,
    FsgnjxS,
    FminS,
    FmaxS,
    FmaddS,
    FmsubS,
    FnmsubS,
    FnmaddS,
    FeqS,
    FltS,
    FleS,
    FclassS,
    FmvXW,
    FmvWX,
    FcvtWS,
    FcvtWuS,
    FcvtLS,
    FcvtLuS,
    FcvtSW,
    FcvtSWu,
    FcvtSL,
    FcvtSLu,
    // D
    Fld,
    Fsd,
    FaddD,
    FsubD,
    FmulD,
    FdivD,
    FsqrtD,
    FsgnjD,
    FsgnjnD,
    FsgnjxD,
    FminD,
    FmaxD,
    FmaddD,
    FmsubD,
    FnmsubD,
    FnmaddD,
    FeqD,
    FltD,
    FleD,
    FclassD,
    FmvXD,
    FmvDX,
    FcvtWD,
    FcvtWuD,
    FcvtLD,
    FcvtLuD,
    FcvtDW,
    FcvtDWu,
    FcvtDL,
    FcvtDLu,
    FcvtSD,
    FcvtDS,
}

impl Op {
    /// Canonical assembly mnemonic (presentation only).
    pub const fn mnemonic(self) -> &'static str {
        match self {
            Op::Lui => "lui",
            Op::Auipc => "auipc",
            Op::Jal => "jal",
            Op::Jalr => "jalr",
            Op::Beq => "beq",
            Op::Bne => "bne",
            Op::Blt => "blt",
            Op::Bge => "bge",
            Op::Bltu => "bltu",
            Op::Bgeu => "bgeu",
            Op::Lb => "lb",
            Op::Lh => "lh",
            Op::Lw => "lw",
            Op::Ld => "ld",
            Op::Lbu => "lbu",
            Op::Lhu => "lhu",
            Op::Lwu => "lwu",
            Op::Sb => "sb",
            Op::Sh => "sh",
            Op::Sw => "sw",
            Op::Sd => "sd",
            Op::Addi => "addi",
            Op::Slti => "slti",
            Op::Sltiu => "sltiu",
            Op::Xori => "xori",
            Op::Ori => "ori",
            Op::Andi => "andi",
            Op::Slli => "slli",
            Op::Srli => "srli",
            Op::Srai => "srai",
            Op::Add => "add",
            Op::Sub => "sub",
            Op::Sll => "sll",
            Op::Slt => "slt",
            Op::Sltu => "sltu",
            Op::Xor => "xor",
            Op::Srl => "srl",
            Op::Sra => "sra",
            Op::Or => "or",
            Op::And => "and",
            Op::Addiw => "addiw",
            Op::Slliw => "slliw",
            Op::Srliw => "srliw",
            Op::Sraiw => "sraiw",
            Op::Addw => "addw",
            Op::Subw => "subw",
            Op::Sllw => "sllw",
            Op::Srlw => "srlw",
            Op::Sraw => "sraw",
            Op::Fence => "fence",
            Op::FenceI => "fence.i",
            Op::Ecall => "ecall",
            Op::Ebreak => "ebreak",
            Op::Mret => "mret",
            Op::Sret => "sret",
            Op::SfenceVma => "sfence.vma",
            Op::HfenceVvma => "hfence.vvma",
            Op::HfenceGvma => "hfence.gvma",
            Op::Wfi => "wfi",
            Op::Csrrw => "csrrw",
            Op::Csrrs => "csrrs",
            Op::Csrrc => "csrrc",
            Op::Csrrwi => "csrrwi",
            Op::Csrrsi => "csrrsi",
            Op::Csrrci => "csrrci",
            Op::Mul => "mul",
            Op::Mulh => "mulh",
            Op::Mulhsu => "mulhsu",
            Op::Mulhu => "mulhu",
            Op::Div => "div",
            Op::Divu => "divu",
            Op::Rem => "rem",
            Op::Remu => "remu",
            Op::Mulw => "mulw",
            Op::Divw => "divw",
            Op::Divuw => "divuw",
            Op::Remw => "remw",
            Op::Remuw => "remuw",
            Op::LrW => "lr.w",
            Op::LrD => "lr.d",
            Op::ScW => "sc.w",
            Op::ScD => "sc.d",
            Op::AmoSwapW => "amoswap.w",
            Op::AmoAddW => "amoadd.w",
            Op::AmoXorW => "amoxor.w",
            Op::AmoAndW => "amoand.w",
            Op::AmoOrW => "amoor.w",
            Op::AmoMinW => "amomin.w",
            Op::AmoMaxW => "amomax.w",
            Op::AmoMinuW => "amominu.w",
            Op::AmoMaxuW => "amomaxu.w",
            Op::AmoSwapD => "amoswap.d",
            Op::AmoAddD => "amoadd.d",
            Op::AmoXorD => "amoxor.d",
            Op::AmoAndD => "amoand.d",
            Op::AmoOrD => "amoor.d",
            Op::AmoMinD => "amomin.d",
            Op::AmoMaxD => "amomax.d",
            Op::AmoMinuD => "amominu.d",
            Op::AmoMaxuD => "amomaxu.d",
            Op::Sh1Add => "sh1add",
            Op::Sh2Add => "sh2add",
            Op::Sh3Add => "sh3add",
            Op::Sh1AddUw => "sh1add.uw",
            Op::Sh2AddUw => "sh2add.uw",
            Op::Sh3AddUw => "sh3add.uw",
            Op::AddUw => "add.uw",
            Op::SlliUw => "slli.uw",
            Op::Andn => "andn",
            Op::Orn => "orn",
            Op::Xnor => "xnor",
            Op::Clz => "clz",
            Op::Ctz => "ctz",
            Op::Cpop => "cpop",
            Op::Max => "max",
            Op::Maxu => "maxu",
            Op::Min => "min",
            Op::Minu => "minu",
            Op::SextB => "sext.b",
            Op::SextH => "sext.h",
            Op::ZextH => "zext.h",
            Op::Rol => "rol",
            Op::Ror => "ror",
            Op::Rori => "rori",
            Op::OrcB => "orc.b",
            Op::Rev8 => "rev8",
            Op::Bclr => "bclr",
            Op::Bclri => "bclri",
            Op::Bext => "bext",
            Op::Bexti => "bexti",
            Op::Binv => "binv",
            Op::Binvi => "binvi",
            Op::Bset => "bset",
            Op::Bseti => "bseti",
            Op::Rolw => "rolw",
            Op::Rorw => "rorw",
            Op::Roriw => "roriw",
            Op::Clzw => "clzw",
            Op::Ctzw => "ctzw",
            Op::Cpopw => "cpopw",
            Op::Flw => "flw",
            Op::Fsw => "fsw",
            Op::FaddS => "fadd.s",
            Op::FsubS => "fsub.s",
            Op::FmulS => "fmul.s",
            Op::FdivS => "fdiv.s",
            Op::FsqrtS => "fsqrt.s",
            Op::FsgnjS => "fsgnj.s",
            Op::FsgnjnS => "fsgnjn.s",
            Op::FsgnjxS => "fsgnjx.s",
            Op::FminS => "fmin.s",
            Op::FmaxS => "fmax.s",
            Op::FmaddS => "fmadd.s",
            Op::FmsubS => "fmsub.s",
            Op::FnmsubS => "fnmsub.s",
            Op::FnmaddS => "fnmadd.s",
            Op::FeqS => "feq.s",
            Op::FltS => "flt.s",
            Op::FleS => "fle.s",
            Op::FclassS => "fclass.s",
            Op::FmvXW => "fmv.x.w",
            Op::FmvWX => "fmv.w.x",
            Op::FcvtWS => "fcvt.w.s",
            Op::FcvtWuS => "fcvt.wu.s",
            Op::FcvtLS => "fcvt.l.s",
            Op::FcvtLuS => "fcvt.lu.s",
            Op::FcvtSW => "fcvt.s.w",
            Op::FcvtSWu => "fcvt.s.wu",
            Op::FcvtSL => "fcvt.s.l",
            Op::FcvtSLu => "fcvt.s.lu",
            Op::Fld => "fld",
            Op::Fsd => "fsd",
            Op::FaddD => "fadd.d",
            Op::FsubD => "fsub.d",
            Op::FmulD => "fmul.d",
            Op::FdivD => "fdiv.d",
            Op::FsqrtD => "fsqrt.d",
            Op::FsgnjD => "fsgnj.d",
            Op::FsgnjnD => "fsgnjn.d",
            Op::FsgnjxD => "fsgnjx.d",
            Op::FminD => "fmin.d",
            Op::FmaxD => "fmax.d",
            Op::FmaddD => "fmadd.d",
            Op::FmsubD => "fmsub.d",
            Op::FnmsubD => "fnmsub.d",
            Op::FnmaddD => "fnmadd.d",
            Op::FeqD => "feq.d",
            Op::FltD => "flt.d",
            Op::FleD => "fle.d",
            Op::FclassD => "fclass.d",
            Op::FmvXD => "fmv.x.d",
            Op::FmvDX => "fmv.d.x",
            Op::FcvtWD => "fcvt.w.d",
            Op::FcvtWuD => "fcvt.wu.d",
            Op::FcvtLD => "fcvt.l.d",
            Op::FcvtLuD => "fcvt.lu.d",
            Op::FcvtDW => "fcvt.d.w",
            Op::FcvtDWu => "fcvt.d.wu",
            Op::FcvtDL => "fcvt.d.l",
            Op::FcvtDLu => "fcvt.d.lu",
            Op::FcvtSD => "fcvt.s.d",
            Op::FcvtDS => "fcvt.d.s",
        }
    }
}

/// Atomic memory-ordering annotations (aq = acquire, rl = release). The bits are preserved
/// in decode/encode and exposed to IR effects; on one hart each atomic operation executes in
/// program order (Load then Store for AMOs). Cross-hart ordering follows the deterministic
/// multi-hart scheduler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct AtomicOrdering {
    pub aq: bool,
    pub rl: bool,
}

/// A fully decoded instruction. Operands are typed and validated by the decoder; optional
/// fields are present exactly for the formats that use them (checked by decoder/encoder).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instruction {
    pub raw: RawInsn,
    pub op: Op,
    pub rd: Option<Reg>,
    pub rs1: Option<Reg>,
    pub rs2: Option<Reg>,
    /// Third source register, used only by fused multiply-add (F/D).
    pub rs3: Option<Reg>,
    pub imm: Option<Imm>,
    pub csr: Option<CsrAddr>,
}

impl Instruction {
    /// True for LR/SC/AMO operations, which carry aq/rl ordering bits in raw bits 26:25.
    pub const fn is_atomic(&self) -> bool {
        matches!(
            self.op,
            Op::LrW
                | Op::LrD
                | Op::ScW
                | Op::ScD
                | Op::AmoSwapW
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
        )
    }

    /// aq/rl annotations for atomic operations; None for non-atomics. The raw word is the
    /// source of truth so decode/IR/events can observe the ordering without changing the
    /// typed operand shape.
    pub const fn atomic_ordering(&self) -> Option<AtomicOrdering> {
        if self.is_atomic() {
            Some(AtomicOrdering {
                aq: (self.raw.bits & (1 << 26)) != 0,
                rl: (self.raw.bits & (1 << 25)) != 0,
            })
        } else {
            None
        }
    }

    pub const fn is_terminator(&self) -> bool {
        matches!(
            self.op,
            Op::Jal
                | Op::Jalr
                | Op::Beq
                | Op::Bne
                | Op::Blt
                | Op::Bge
                | Op::Bltu
                | Op::Bgeu
                | Op::Ecall
                | Op::Ebreak
                | Op::Mret
                | Op::Sret
                | Op::Wfi
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_range_is_validated() {
        assert!(Reg::new(0).is_some());
        assert!(Reg::new(31).is_some());
        assert!(Reg::new(32).is_none());
        assert_eq!(Reg::SP.index(), 2);
    }

    #[test]
    fn csr_range_is_validated() {
        assert!(CsrAddr::new(0x340).is_some());
        assert!(CsrAddr::new(0x0fff).is_some());
        assert!(CsrAddr::new(0x1000).is_none());
    }

    #[test]
    fn immediate_accessors() {
        assert_eq!(Imm::I(-1).as_i64(), Some(-1));
        assert_eq!(Imm::Shamt(5).shamt(), Some(5));
        assert_eq!(Imm::Zimm(7).zimm(), Some(7));
        assert_eq!(Imm::I(0).shamt(), None);
    }
}
