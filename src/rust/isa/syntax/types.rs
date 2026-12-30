// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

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

/// Vector element width encoding (funct3 for vector loads/stores, eew for operations).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VecWidth {
    E8,
    E16,
    E32,
    E64,
}

impl VecWidth {
    pub const fn bytes(self) -> u32 {
        match self {
            VecWidth::E8 => 1,
            VecWidth::E16 => 2,
            VecWidth::E32 => 4,
            VecWidth::E64 => 8,
        }
    }

    pub const fn log2(self) -> u32 {
        match self {
            VecWidth::E8 => 0,
            VecWidth::E16 => 1,
            VecWidth::E32 => 2,
            VecWidth::E64 => 3,
        }
    }

    /// Width suffix used in vector mnemonics (e.g. `vle32.v`).
    pub const fn suffix(self) -> &'static str {
        match self {
            VecWidth::E8 => "8",
            VecWidth::E16 => "16",
            VecWidth::E32 => "32",
            VecWidth::E64 => "64",
        }
    }

    /// Decode the load/store funct3 field (0/5/6/7); other values are reserved.
    pub const fn from_funct3(funct3: u32) -> Option<Self> {
        match funct3 {
            0 => Some(VecWidth::E8),
            5 => Some(VecWidth::E16),
            6 => Some(VecWidth::E32),
            7 => Some(VecWidth::E64),
            _ => None,
        }
    }

    pub const fn funct3(self) -> u32 {
        match self {
            VecWidth::E8 => 0,
            VecWidth::E16 => 5,
            VecWidth::E32 => 6,
            VecWidth::E64 => 7,
        }
    }
}

/// Vector scalar-source form encoded by the funct3 field of OP-V instructions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VecSrc {
    /// Vector register `vs1` (funct3 0, 1 or 2).
    Vs(u8),
    /// Integer register `rs1` (funct3 4 or 6).
    X(u8),
    /// Floating-point register `fs1` (funct3 5, OPFVF).
    F(u8),
    /// 5-bit unsigned immediate `uimm` (funct3 3).
    Imm(u8),
}

/// Vector load/store addressing kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemKind {
    /// Unit-stride (segment when `nf > 1`).
    Unit,
    /// Unit-stride fault-only-first load.
    FaultOnlyFirst,
    /// Mask load/store (`vlm`/`vsm`).
    Mask,
    /// Strided (segment when `nf > 1`).
    Strided,
    /// Unordered indexed.
    IndexedUnordered,
    /// Ordered indexed.
    IndexedOrdered,
}

/// One Zve64x integer vector operation (base mnemonic without source-form suffix).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VectorOp {
    Vadd,
    Vsub,
    Vrsub,
    Vminu,
    Vmin,
    Vmaxu,
    Vmax,
    Vand,
    Vor,
    Vxor,
    Vrgather,
    Vrgatherei16,
    Vslideup,
    Vslide1up,
    Vslidedown,
    Vslide1down,
    Vadc,
    Vmadc,
    Vsbc,
    Vmsbc,
    Vmv,
    Vmerge,
    Vmseq,
    Vmsne,
    Vmsltu,
    Vmslt,
    Vmsleu,
    Vmsle,
    Vmsgtu,
    Vmsgt,
    Vsaddu,
    Vsadd,
    Vssubu,
    Vssub,
    Vsll,
    Vsrl,
    Vsra,
    Vsmul,
    Vssrl,
    Vssra,
    Vnsrl,
    Vnsra,
    Vnclipu,
    Vnclip,
    Vwredsumu,
    Vwredsum,
    Vredsum,
    Vredand,
    Vredor,
    Vredxor,
    Vredminu,
    Vredmin,
    Vredmaxu,
    Vredmax,
    Vaaddu,
    Vaadd,
    Vasubu,
    Vasub,
    VzextVf2,
    VzextVf4,
    VzextVf8,
    VsextVf2,
    VsextVf4,
    VsextVf8,
    Vmsbf,
    Vmsif,
    Vmsof,
    Viota,
    Vid,
    Vcompress,
    Vmand,
    Vmnand,
    Vmandn,
    Vmor,
    Vmxor,
    Vmorn,
    Vmnor,
    Vmxnor,
    Vdivu,
    Vdiv,
    Vremu,
    Vrem,
    Vmulhu,
    Vmul,
    Vmulhsu,
    Vmulh,
    Vmadd,
    Vnmsub,
    Vmacc,
    Vnmsac,
    Vwmulu,
    Vwmulsu,
    Vwmul,
    Vwmaccu,
    Vwmacc,
    Vwmaccus,
    Vwmaccsu,
    Vwaddu,
    Vwadd,
    Vwsubu,
    Vwsub,
    VwadduW,
    VwaddW,
    VwsubuW,
    VwsubW,
    Vcpop,
    Vfirst,
    VmvX,
    // Full V floating-point operations (ADR 0035).
    Vfadd,
    Vfsub,
    Vfrsub,
    Vfwadd,
    Vfwsub,
    VfwaddW,
    VfwsubW,
    Vfmul,
    Vfdiv,
    Vfrdiv,
    Vfwmul,
    Vfmacc,
    Vfnmacc,
    Vfmsac,
    Vfnmsac,
    Vfmadd,
    Vfnmadd,
    Vfmsub,
    Vfnmsub,
    Vfwmacc,
    Vfwnmacc,
    Vfwmsac,
    Vfwnmsac,
    Vfsqrt,
    Vfrsqrt7,
    Vfrec7,
    Vfclass,
    Vfmin,
    Vfmax,
    Vfsgnj,
    Vfsgnjn,
    Vfsgnjx,
    Vfslide1up,
    Vfslide1down,
    Vmfeq,
    Vmfne,
    Vmflt,
    Vmfle,
    Vmfgt,
    Vmfge,
    Vfmerge,
    Vfmv,
    VfcvtXuF,
    VfcvtXF,
    VfcvtFXu,
    VfcvtFX,
    VfcvtRtzXuF,
    VfcvtRtzXF,
    VfwcvtXuF,
    VfwcvtXF,
    VfwcvtFXu,
    VfwcvtFX,
    VfwcvtFF,
    VfwcvtRtzXuF,
    VfwcvtRtzXF,
    VfncvtXuF,
    VfncvtXF,
    VfncvtFXu,
    VfncvtFX,
    VfncvtFF,
    VfncvtRodFF,
    VfncvtRtzXuF,
    VfncvtRtzXF,
    Vfredusum,
    Vfredosum,
    Vfredmin,
    Vfredmax,
    Vfwredusum,
    Vfwredosum,
    VfmvFS,
    VfmvSF,
}

impl VectorOp {
    /// Base mnemonic; source-form suffixes are added by the vector formatter.
    pub const fn mnemonic(self) -> &'static str {
        match self {
            VectorOp::Vadd => "vadd",
            VectorOp::Vsub => "vsub",
            VectorOp::Vrsub => "vrsub",
            VectorOp::Vminu => "vminu",
            VectorOp::Vmin => "vmin",
            VectorOp::Vmaxu => "vmaxu",
            VectorOp::Vmax => "vmax",
            VectorOp::Vand => "vand",
            VectorOp::Vor => "vor",
            VectorOp::Vxor => "vxor",
            VectorOp::Vrgather => "vrgather",
            VectorOp::Vrgatherei16 => "vrgatherei16",
            VectorOp::Vslideup => "vslideup",
            VectorOp::Vslide1up => "vslide1up",
            VectorOp::Vslidedown => "vslidedown",
            VectorOp::Vslide1down => "vslide1down",
            VectorOp::Vadc => "vadc",
            VectorOp::Vmadc => "vmadc",
            VectorOp::Vsbc => "vsbc",
            VectorOp::Vmsbc => "vmsbc",
            VectorOp::Vmv => "vmv",
            VectorOp::Vmerge => "vmerge",
            VectorOp::Vmseq => "vmseq",
            VectorOp::Vmsne => "vmsne",
            VectorOp::Vmsltu => "vmsltu",
            VectorOp::Vmslt => "vmslt",
            VectorOp::Vmsleu => "vmsleu",
            VectorOp::Vmsle => "vmsle",
            VectorOp::Vmsgtu => "vmsgtu",
            VectorOp::Vmsgt => "vmsgt",
            VectorOp::Vsaddu => "vsaddu",
            VectorOp::Vsadd => "vsadd",
            VectorOp::Vssubu => "vssubu",
            VectorOp::Vssub => "vssub",
            VectorOp::Vsll => "vsll",
            VectorOp::Vsrl => "vsrl",
            VectorOp::Vsra => "vsra",
            VectorOp::Vsmul => "vsmul",
            VectorOp::Vssrl => "vssrl",
            VectorOp::Vssra => "vssra",
            VectorOp::Vnsrl => "vnsrl",
            VectorOp::Vnsra => "vnsra",
            VectorOp::Vnclipu => "vnclipu",
            VectorOp::Vnclip => "vnclip",
            VectorOp::Vwredsumu => "vwredsumu",
            VectorOp::Vwredsum => "vwredsum",
            VectorOp::Vredsum => "vredsum",
            VectorOp::Vredand => "vredand",
            VectorOp::Vredor => "vredor",
            VectorOp::Vredxor => "vredxor",
            VectorOp::Vredminu => "vredminu",
            VectorOp::Vredmin => "vredmin",
            VectorOp::Vredmaxu => "vredmaxu",
            VectorOp::Vredmax => "vredmax",
            VectorOp::Vaaddu => "vaaddu",
            VectorOp::Vaadd => "vaadd",
            VectorOp::Vasubu => "vasubu",
            VectorOp::Vasub => "vasub",
            VectorOp::VzextVf2 => "vzext",
            VectorOp::VzextVf4 => "vzext",
            VectorOp::VzextVf8 => "vzext",
            VectorOp::VsextVf2 => "vsext",
            VectorOp::VsextVf4 => "vsext",
            VectorOp::VsextVf8 => "vsext",
            VectorOp::Vmsbf => "vmsbf",
            VectorOp::Vmsif => "vmsif",
            VectorOp::Vmsof => "vmsof",
            VectorOp::Viota => "viota",
            VectorOp::Vid => "vid",
            VectorOp::Vcompress => "vcompress",
            VectorOp::Vmand => "vmand",
            VectorOp::Vmnand => "vmnand",
            VectorOp::Vmandn => "vmandn",
            VectorOp::Vmor => "vmor",
            VectorOp::Vmxor => "vmxor",
            VectorOp::Vmorn => "vmorn",
            VectorOp::Vmnor => "vmnor",
            VectorOp::Vmxnor => "vmxnor",
            VectorOp::Vdivu => "vdivu",
            VectorOp::Vdiv => "vdiv",
            VectorOp::Vremu => "vremu",
            VectorOp::Vrem => "vrem",
            VectorOp::Vmulhu => "vmulhu",
            VectorOp::Vmul => "vmul",
            VectorOp::Vmulhsu => "vmulhsu",
            VectorOp::Vmulh => "vmulh",
            VectorOp::Vmadd => "vmadd",
            VectorOp::Vnmsub => "vnmsub",
            VectorOp::Vmacc => "vmacc",
            VectorOp::Vnmsac => "vnmsac",
            VectorOp::Vwmulu => "vwmulu",
            VectorOp::Vwmulsu => "vwmulsu",
            VectorOp::Vwmul => "vwmul",
            VectorOp::Vwmaccu => "vwmaccu",
            VectorOp::Vwmacc => "vwmacc",
            VectorOp::Vwmaccus => "vwmaccus",
            VectorOp::Vwmaccsu => "vwmaccsu",
            VectorOp::Vwaddu | VectorOp::VwadduW => "vwaddu",
            VectorOp::Vwadd | VectorOp::VwaddW => "vwadd",
            VectorOp::Vwsubu | VectorOp::VwsubuW => "vwsubu",
            VectorOp::Vwsub | VectorOp::VwsubW => "vwsub",
            VectorOp::Vcpop => "vcpop",
            VectorOp::Vfirst => "vfirst",
            VectorOp::VmvX => "vmv.x.s",
            VectorOp::Vfadd => "vfadd",
            VectorOp::Vfsub => "vfsub",
            VectorOp::Vfrsub => "vfrsub",
            VectorOp::Vfwadd | VectorOp::VfwaddW => "vfwadd",
            VectorOp::Vfwsub | VectorOp::VfwsubW => "vfwsub",
            VectorOp::Vfmul => "vfmul",
            VectorOp::Vfdiv => "vfdiv",
            VectorOp::Vfrdiv => "vfrdiv",
            VectorOp::Vfwmul => "vfwmul",
            VectorOp::Vfmacc => "vfmacc",
            VectorOp::Vfnmacc => "vfnmacc",
            VectorOp::Vfmsac => "vfmsac",
            VectorOp::Vfnmsac => "vfnmsac",
            VectorOp::Vfmadd => "vfmadd",
            VectorOp::Vfnmadd => "vfnmadd",
            VectorOp::Vfmsub => "vfmsub",
            VectorOp::Vfnmsub => "vfnmsub",
            VectorOp::Vfwmacc => "vfwmacc",
            VectorOp::Vfwnmacc => "vfwnmacc",
            VectorOp::Vfwmsac => "vfwmsac",
            VectorOp::Vfwnmsac => "vfwnmsac",
            VectorOp::Vfsqrt => "vfsqrt",
            VectorOp::Vfrsqrt7 => "vfrsqrt7",
            VectorOp::Vfrec7 => "vfrec7",
            VectorOp::Vfclass => "vfclass",
            VectorOp::Vfmin => "vfmin",
            VectorOp::Vfmax => "vfmax",
            VectorOp::Vfsgnj => "vfsgnj",
            VectorOp::Vfsgnjn => "vfsgnjn",
            VectorOp::Vfsgnjx => "vfsgnjx",
            VectorOp::Vfslide1up => "vfslide1up",
            VectorOp::Vfslide1down => "vfslide1down",
            VectorOp::Vmfeq => "vmfeq",
            VectorOp::Vmfne => "vmfne",
            VectorOp::Vmflt => "vmflt",
            VectorOp::Vmfle => "vmfle",
            VectorOp::Vmfgt => "vmfgt",
            VectorOp::Vmfge => "vmfge",
            VectorOp::Vfmerge => "vfmerge",
            VectorOp::Vfmv => "vfmv",
            VectorOp::VfcvtXuF => "vfcvt.xu.f",
            VectorOp::VfcvtXF => "vfcvt.x.f",
            VectorOp::VfcvtFXu => "vfcvt.f.xu",
            VectorOp::VfcvtFX => "vfcvt.f.x",
            VectorOp::VfcvtRtzXuF => "vfcvt.rtz.xu.f",
            VectorOp::VfcvtRtzXF => "vfcvt.rtz.x.f",
            VectorOp::VfwcvtXuF => "vfwcvt.xu.f",
            VectorOp::VfwcvtXF => "vfwcvt.x.f",
            VectorOp::VfwcvtFXu => "vfwcvt.f.xu",
            VectorOp::VfwcvtFX => "vfwcvt.f.x",
            VectorOp::VfwcvtFF => "vfwcvt.f.f",
            VectorOp::VfwcvtRtzXuF => "vfwcvt.rtz.xu.f",
            VectorOp::VfwcvtRtzXF => "vfwcvt.rtz.x.f",
            VectorOp::VfncvtXuF => "vfncvt.xu.f",
            VectorOp::VfncvtXF => "vfncvt.x.f",
            VectorOp::VfncvtFXu => "vfncvt.f.xu",
            VectorOp::VfncvtFX => "vfncvt.f.x",
            VectorOp::VfncvtFF => "vfncvt.f.f",
            VectorOp::VfncvtRodFF => "vfncvt.rod.f.f",
            VectorOp::VfncvtRtzXuF => "vfncvt.rtz.xu.f",
            VectorOp::VfncvtRtzXF => "vfncvt.rtz.x.f",
            VectorOp::Vfredusum => "vfredusum",
            VectorOp::Vfredosum => "vfredosum",
            VectorOp::Vfredmin => "vfredmin",
            VectorOp::Vfredmax => "vfredmax",
            VectorOp::Vfwredusum => "vfwredusum",
            VectorOp::Vfwredosum => "vfwredosum",
            VectorOp::VfmvFS => "vfmv.f.s",
            VectorOp::VfmvSF => "vfmv.s.f",
        }
    }

    /// True for full-V floating-point operations (gated by `Extension::V`).
    pub const fn is_fp(self) -> bool {
        matches!(
            self,
            VectorOp::Vfadd
                | VectorOp::Vfsub
                | VectorOp::Vfrsub
                | VectorOp::Vfwadd
                | VectorOp::Vfwsub
                | VectorOp::VfwaddW
                | VectorOp::VfwsubW
                | VectorOp::Vfmul
                | VectorOp::Vfdiv
                | VectorOp::Vfrdiv
                | VectorOp::Vfwmul
                | VectorOp::Vfmacc
                | VectorOp::Vfnmacc
                | VectorOp::Vfmsac
                | VectorOp::Vfnmsac
                | VectorOp::Vfmadd
                | VectorOp::Vfnmadd
                | VectorOp::Vfmsub
                | VectorOp::Vfnmsub
                | VectorOp::Vfwmacc
                | VectorOp::Vfwnmacc
                | VectorOp::Vfwmsac
                | VectorOp::Vfwnmsac
                | VectorOp::Vfsqrt
                | VectorOp::Vfrsqrt7
                | VectorOp::Vfrec7
                | VectorOp::Vfclass
                | VectorOp::Vfmin
                | VectorOp::Vfmax
                | VectorOp::Vfsgnj
                | VectorOp::Vfsgnjn
                | VectorOp::Vfsgnjx
                | VectorOp::Vfslide1up
                | VectorOp::Vfslide1down
                | VectorOp::Vmfeq
                | VectorOp::Vmfne
                | VectorOp::Vmflt
                | VectorOp::Vmfle
                | VectorOp::Vmfgt
                | VectorOp::Vmfge
                | VectorOp::Vfmerge
                | VectorOp::Vfmv
                | VectorOp::VfcvtXuF
                | VectorOp::VfcvtXF
                | VectorOp::VfcvtFXu
                | VectorOp::VfcvtFX
                | VectorOp::VfcvtRtzXuF
                | VectorOp::VfcvtRtzXF
                | VectorOp::VfwcvtXuF
                | VectorOp::VfwcvtXF
                | VectorOp::VfwcvtFXu
                | VectorOp::VfwcvtFX
                | VectorOp::VfwcvtFF
                | VectorOp::VfwcvtRtzXuF
                | VectorOp::VfwcvtRtzXF
                | VectorOp::VfncvtXuF
                | VectorOp::VfncvtXF
                | VectorOp::VfncvtFXu
                | VectorOp::VfncvtFX
                | VectorOp::VfncvtFF
                | VectorOp::VfncvtRodFF
                | VectorOp::VfncvtRtzXuF
                | VectorOp::VfncvtRtzXF
                | VectorOp::Vfredusum
                | VectorOp::Vfredosum
                | VectorOp::Vfredmin
                | VectorOp::Vfredmax
                | VectorOp::Vfwredusum
                | VectorOp::Vfwredosum
                | VectorOp::VfmvFS
                | VectorOp::VfmvSF
        )
    }
}

/// Decoded vector instruction payload carried by `Op::Vector`. All operands are validated
/// by the decoder; encoders re-check them. Vector register numbers are raw 0..=31.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VectorInsn {
    /// `vsetvli rd, rs1, vtypei`.
    Vsetvli { rd: u8, rs1: u8, vtypei: u16 },
    /// `vsetivli rd, avl, vtypei` (5-bit unsigned AVL).
    Vsetivli { rd: u8, avl: u8, vtypei: u16 },
    /// `vsetvl rd, rs1, rs2`.
    Vsetvl { rd: u8, rs1: u8, rs2: u8 },
    /// Vector ALU/compare/mask/permute/reduction instruction: `vd, vs2, src`.
    Arith {
        op: VectorOp,
        vd: u8,
        vs2: u8,
        src: VecSrc,
        /// True when the `vm` bit is 1 (unmasked); false means masked by `v0`.
        vm: bool,
    },
    /// Vector-to-scalar result: `vmv.x.s`/`vcpop.m`/`vfirst.m` writing `rd`.
    ToX {
        op: VectorOp,
        rd: u8,
        vs2: u8,
        vm: bool,
    },
    /// Scalar insertion `vmv.s.x vd, rs1`.
    FromX { vd: u8, rs1: u8 },
    /// Vector-to-scalar FP move `vfmv.f.s fd, vs2` writing `fd` (NaN-boxed for SEW=32).
    ToF { rd: u8, vs2: u8 },
    /// Scalar-to-vector FP insertion `vfmv.s.f vd, fs1`.
    FromF { vd: u8, rs1: u8 },
    /// Whole-register move `vmv<nf>r.v vd, vs2` with nf in {1,2,4,8}.
    MoveWhole { vd: u8, vs2: u8, nf: u8 },
    /// Whole-register load/store `vl<nf>re<w>.v`/`vs<nf>r.v` with nf in {1,2,4,8}.
    WholeMem {
        is_store: bool,
        vd: u8,
        rs1: u8,
        nf: u8,
        width: VecWidth,
    },
    /// Vector load/store. `vd` is the load destination or the store source vs3; `rs2` is
    /// the scalar stride register (Strided) or vector index register (Indexed*).
    Mem {
        is_store: bool,
        kind: MemKind,
        width: VecWidth,
        nf: u8,
        vd: u8,
        rs1: u8,
        rs2: u8,
        vm: bool,
    },
}

impl VectorInsn {
    /// True when the instruction is part of the full-V floating-point surface.
    pub const fn uses_vector_fp(self) -> bool {
        match self {
            VectorInsn::Arith { op, .. } => op.is_fp(),
            VectorInsn::ToF { .. } | VectorInsn::FromF { .. } => true,
            VectorInsn::Vsetvli { .. }
            | VectorInsn::Vsetivli { .. }
            | VectorInsn::Vsetvl { .. }
            | VectorInsn::ToX { .. }
            | VectorInsn::FromX { .. }
            | VectorInsn::MoveWhole { .. }
            | VectorInsn::WholeMem { .. }
            | VectorInsn::Mem { .. } => false,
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
    // Scalar cryptography: Zbkb (pack/packh/packw/brev8), Zbkc (clmul/clmulh),
    // Zbkx (xperm4/xperm8), Zknd/Zkne (aes64*), Zknh (sha256*/sha512*), Zksed
    // (sm4ed/sm4ks), Zksh (sm3p0/sm3p1).
    Pack,
    Packh,
    Packw,
    Brev8,
    Clmul,
    Clmulh,
    Xperm4,
    Xperm8,
    Aes64Es,
    Aes64Esm,
    Aes64Ds,
    Aes64Dsm,
    Aes64Im,
    Aes64Ks1i,
    Aes64Ks2,
    Sha256Sig0,
    Sha256Sig1,
    Sha256Sum0,
    Sha256Sum1,
    Sha512Sig0,
    Sha512Sig1,
    Sha512Sum0,
    Sha512Sum1,
    Sm4Ed,
    Sm4Ks,
    Sm3P0,
    Sm3P1,
    // Unprivileged breadth (ADR 0048): Zbc clmulr, Zicond czero.*, Zihintntl hints,
    // Zimop MOP.R.n/MOP.RR.n, Zacas amocas.*.
    Clmulr,
    CzeroEqz,
    CzeroNez,
    /// Zihintntl hint encoded as `add x0, x0, xN` (N = 2..=5 selects p1/pall/s1/all).
    Ntl(u8),
    MopR(u8),
    MopRr(u8),
    AmoCasW,
    AmoCasD,
    AmoCasQ,
    // Supervisor paging breadth (ADR 0048): Svinval invalidation instructions.
    SinvalVma,
    SfenceWInval,
    SfenceInvalIr,
    // Cache management (ADR 0049): Zicbom/Zicboz/Zicbop.
    CboClean,
    CboFlush,
    CboInval,
    CboZero,
    PrefetchI,
    PrefetchR,
    PrefetchW,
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
    // Zve64x integer vector instructions (payload carries all vector operands).
    Vector(VectorInsn),
    // AME (Ztt) v0.6 opt-in pilot subset (ADR 0069).
    AmeAcquire,
    AmeRelease,
    Agettyp,
    Asettyp,
    Mgettyp,
    Msettyp,
    MzeroAcc,
    MzeroM,
    MmovMA,
    MmovAM,
    MmovMM,
    Mmulacc2d,
    MmulaccEw,
    MlsRm,
    MlsCm,
    Mls1r,
    MssRm,
    MssCm,
    Mss1r,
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
            Op::Pack => "pack",
            Op::Packh => "packh",
            Op::Packw => "packw",
            Op::Brev8 => "brev8",
            Op::Clmul => "clmul",
            Op::Clmulh => "clmulh",
            Op::Xperm4 => "xperm4",
            Op::Xperm8 => "xperm8",
            Op::Aes64Es => "aes64es",
            Op::Aes64Esm => "aes64esm",
            Op::Aes64Ds => "aes64ds",
            Op::Aes64Dsm => "aes64dsm",
            Op::Aes64Im => "aes64im",
            Op::Aes64Ks1i => "aes64ks1i",
            Op::Aes64Ks2 => "aes64ks2",
            Op::Sha256Sig0 => "sha256sig0",
            Op::Sha256Sig1 => "sha256sig1",
            Op::Sha256Sum0 => "sha256sum0",
            Op::Sha256Sum1 => "sha256sum1",
            Op::Sha512Sig0 => "sha512sig0",
            Op::Sha512Sig1 => "sha512sig1",
            Op::Sha512Sum0 => "sha512sum0",
            Op::Sha512Sum1 => "sha512sum1",
            Op::Sm4Ed => "sm4ed",
            Op::Sm4Ks => "sm4ks",
            Op::Sm3P0 => "sm3p0",
            Op::Sm3P1 => "sm3p1",
            Op::Clmulr => "clmulr",
            Op::CzeroEqz => "czero.eqz",
            Op::CzeroNez => "czero.nez",
            Op::Ntl(_) => "ntl",
            Op::MopR(_) => "mop.r",
            Op::MopRr(_) => "mop.rr",
            Op::AmoCasW => "amocas.w",
            Op::AmoCasD => "amocas.d",
            Op::AmoCasQ => "amocas.q",
            Op::SinvalVma => "sinval.vma",
            Op::SfenceWInval => "sfence.w.inval",
            Op::SfenceInvalIr => "sfence.inval.ir",
            Op::CboClean => "cbo.clean",
            Op::CboFlush => "cbo.flush",
            Op::CboInval => "cbo.inval",
            Op::CboZero => "cbo.zero",
            Op::PrefetchI => "prefetch.i",
            Op::PrefetchR => "prefetch.r",
            Op::PrefetchW => "prefetch.w",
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
            Op::Vector(_) => "vector",
            Op::AmeAcquire => "ame.acquire",
            Op::AmeRelease => "ame.release",
            Op::Agettyp => "agettyp",
            Op::Asettyp => "asettyp",
            Op::Mgettyp => "mgettyp",
            Op::Msettyp => "msettyp",
            Op::MzeroAcc => "mzero.2d.acc",
            Op::MzeroM => "mzero.2d.m",
            Op::MmovMA => "mmov.m.a",
            Op::MmovAM => "mmov.a.m",
            Op::MmovMM => "mmov.m.m",
            Op::Mmulacc2d => "mmulacc.2d",
            Op::MmulaccEw => "mmulacc.ew",
            Op::MlsRm => "mls.rm",
            Op::MlsCm => "mls.cm",
            Op::Mls1r => "mls.1r",
            Op::MssRm => "mss.rm",
            Op::MssCm => "mss.cm",
            Op::Mss1r => "mss.1r",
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
                | Op::AmoCasW
                | Op::AmoCasD
                | Op::AmoCasQ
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
