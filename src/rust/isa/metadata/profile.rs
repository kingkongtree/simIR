// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Extension sets and profiles.
//!
//! Decoding answers "what instruction is this?"; the profile answers "is it enabled in the
//! selected ISA profile?". Keeping these separate makes extension gating explicit and
//! testable (the old core leaked decode defaults into semantics).

use crate::types::{Instruction, Op};

/// A single extension in the first-cycle model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Extension {
    I,
    M,
    A,
    F,
    D,
    C,
    Zicsr,
    Zifencei,
    Zicntr,
    Zba,
    Zbb,
    Zbs,
    Sstc,
    Zihpm,
    Svadu,
    Smaia,
    Ssaia,
    H,
    /// Appended by the `rvv` profile (ADR 0025): Zve64x integer vector subset.
    Zve64x,
    /// Appended by the `rvv-fp` profile (ADR 0035): full V (VLEN=128, ELEN=64)
    /// floating point and vector ISA.
    V,
    /// Appended by the `crypto` profile (ADR 0047): scalar cryptography instruction
    /// extensions Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh.
    Zbkb,
    Zbkc,
    Zbkx,
    Zknd,
    Zkne,
    Zknh,
    Zksed,
    Zksh,
    /// Appended by the `unpriv` profile (ADR 0048): Zbc/Zicond/Zihintpause/Zihintntl/
    /// Zimop/Zacas unprivileged breadth.
    Zbc,
    Zicond,
    Zihintpause,
    Zihintntl,
    Zimop,
    Zacas,
    /// Appended by the `sv` profile (ADR 0048): Svpbmt/Svinval/Svade/Svvptc supervisor
    /// paging breadth.
    Svpbmt,
    Svinval,
    Svade,
    Svvptc,
    /// Appended by the `cmo` profile (ADR 0049): Zicbom/Zicboz/Zicbop cache management.
    Zicbom,
    Zicboz,
    Zicbop,
    /// Appended by the `debug` profile (ADR 0052): Sdtrig native trigger module.
    Sdtrig,
    /// Appended by the `debug` profile (ADR 0052): Sdext architectural debug mode/step.
    Sdext,
    /// Appended by the `ame` opt-in pilot profile (ADR 0069): AME (Ztt) v0.6 pilot subset.
    Ame,
}

impl Extension {
    pub const ALL: [Extension; 44] = [
        Extension::I,
        Extension::M,
        Extension::A,
        Extension::F,
        Extension::D,
        Extension::C,
        Extension::Zicsr,
        Extension::Zifencei,
        Extension::Zicntr,
        Extension::Zba,
        Extension::Zbb,
        Extension::Zbs,
        // Appended so every pre-existing profile keeps its bitmask (checkpoint identity).
        Extension::Sstc,
        Extension::Zihpm,
        // Appended by the `svadu` profile (ADR 0017); every earlier profile bitmask stays
        // unchanged.
        Extension::Svadu,
        // Appended by the `aia` profile (ADR 0019); every earlier profile bitmask stays
        // unchanged.
        Extension::Smaia,
        Extension::Ssaia,
        // Appended by the `hypervisor` profile (ADR 0020); every earlier profile bitmask stays
        // unchanged.
        Extension::H,
        // Appended by the `rvv` profile (ADR 0025); every earlier profile bitmask stays
        // unchanged.
        Extension::Zve64x,
        // Appended by the `rvv-fp` profile (ADR 0035); every earlier profile bitmask stays
        // unchanged.
        Extension::V,
        // Appended by the `crypto` profile (ADR 0047); every earlier profile bitmask stays
        // unchanged.
        Extension::Zbkb,
        Extension::Zbkc,
        Extension::Zbkx,
        Extension::Zknd,
        Extension::Zkne,
        Extension::Zknh,
        Extension::Zksed,
        Extension::Zksh,
        // Appended by the `unpriv` profile (ADR 0048); every earlier profile bitmask stays
        // unchanged.
        Extension::Zbc,
        Extension::Zicond,
        Extension::Zihintpause,
        Extension::Zihintntl,
        Extension::Zimop,
        Extension::Zacas,
        // Appended by the `sv` profile (ADR 0048); every earlier profile bitmask stays
        // unchanged.
        Extension::Svpbmt,
        Extension::Svinval,
        Extension::Svade,
        Extension::Svvptc,
        // Appended by the `cmo` profile (ADR 0049); every earlier profile bitmask stays
        // unchanged.
        Extension::Zicbom,
        Extension::Zicboz,
        Extension::Zicbop,
        // Appended by the `debug` profile (ADR 0052); every earlier profile bitmask stays
        // unchanged.
        Extension::Sdtrig,
        Extension::Sdext,
        // Appended by the `ame` opt-in pilot profile (ADR 0069); every earlier profile
        // bitmask stays unchanged.
        Extension::Ame,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Extension::I => "i",
            Extension::M => "m",
            Extension::A => "a",
            Extension::F => "f",
            Extension::D => "d",
            Extension::C => "c",
            Extension::Zicsr => "zicsr",
            Extension::Zifencei => "zifencei",
            Extension::Zicntr => "zicntr",
            Extension::Zba => "zba",
            Extension::Zbb => "zbb",
            Extension::Zbs => "zbs",
            Extension::Sstc => "sstc",
            Extension::Zihpm => "zihpm",
            Extension::Svadu => "svadu",
            Extension::Smaia => "smaia",
            Extension::Ssaia => "ssaia",
            Extension::H => "h",
            Extension::Zve64x => "zve64x",
            Extension::V => "v",
            Extension::Zbkb => "zbkb",
            Extension::Zbkc => "zbkc",
            Extension::Zbkx => "zbkx",
            Extension::Zknd => "zknd",
            Extension::Zkne => "zkne",
            Extension::Zknh => "zknh",
            Extension::Zksed => "zksed",
            Extension::Zksh => "zksh",
            Extension::Zbc => "zbc",
            Extension::Zicond => "zicond",
            Extension::Zihintpause => "zihintpause",
            Extension::Zihintntl => "zihintntl",
            Extension::Zimop => "zimop",
            Extension::Zacas => "zacas",
            Extension::Svpbmt => "svpbmt",
            Extension::Svinval => "svinval",
            Extension::Svade => "svade",
            Extension::Svvptc => "svvptc",
            Extension::Zicbom => "zicbom",
            Extension::Zicboz => "zicboz",
            Extension::Zicbop => "zicbop",
            Extension::Sdtrig => "sdtrig",
            Extension::Sdext => "sdext",
            Extension::Ame => "ame",
        }
    }

    const fn bit(self) -> u64 {
        1u64 << (self as u32)
    }
}

/// A set of enabled extensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExtensionSet {
    bits: u64,
}

impl ExtensionSet {
    pub const fn empty() -> Self {
        Self { bits: 0 }
    }

    pub const fn with(self, ext: Extension) -> Self {
        Self {
            bits: self.bits | ext.bit(),
        }
    }

    pub const fn contains(self, ext: Extension) -> bool {
        self.bits & ext.bit() != 0
    }

    pub const fn union(self, other: Self) -> Self {
        Self {
            bits: self.bits | other.bits,
        }
    }

    /// Stable bitmask of the implemented extensions (checkpoint/feature identity).
    ///
    /// Bits 0..32 are the frozen original mask; bits 32+ extend it append-only. Checkpoint
    /// serialization keeps the 4-byte form while the high word is zero so existing
    /// profiles and checkpoint identities are byte-for-byte unchanged (ADR 0048).
    pub const fn bits(self) -> u64 {
        self.bits
    }

    /// Rebuild a set from its stable bitmask; unknown bits fail closed.
    pub fn from_bits(bits: u64) -> Option<Self> {
        // Extension bits are contiguous from 0 (Extension::ALL order).
        let known = (1u64 << Extension::ALL.len()) - 1;
        (bits & !known == 0).then_some(Self { bits })
    }

    pub fn iter(self) -> impl Iterator<Item = Extension> {
        Extension::ALL
            .into_iter()
            .filter(move |e| self.contains(*e))
    }
}

/// An ISA profile (extension set + the things that follow from it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Profile {
    extensions: ExtensionSet,
}

impl Profile {
    /// Minimal profile: RV64IM + Zicsr + Zifencei.
    ///
    /// The M-mode counter set (cycle/time/instret, mcycle/minstret, mcountinhibit) exists
    /// but the Zicntr extension flag is off here, so misa does not advertise it (misa has no
    /// Zicntr bit). The `sstc` profile enables Zicntr and unprivileged counter gating.
    pub const fn rv64im_zicsr_zifencei() -> Self {
        Self {
            extensions: ExtensionSet::empty()
                .with(Extension::I)
                .with(Extension::M)
                .with(Extension::Zicsr)
                .with(Extension::Zifencei),
        }
    }

    /// Base board profile (`--profile base`): RV64IMAFDC + Zicsr/Zifencei + Zba/Zbb/Zbs.
    ///
    /// Zicntr is not advertised as a separate extension flag (the `sstc` profile turns it on).
    /// B is represented by its Zba/Zbb/Zbs subextensions so gating is exact; misa's B bit is
    /// derived only when all three are on.
    pub const fn rv64imafdc_zicsr_zifencei_zba_zbb_zbs() -> Self {
        Self {
            extensions: ExtensionSet::empty()
                .with(Extension::I)
                .with(Extension::M)
                .with(Extension::A)
                .with(Extension::F)
                .with(Extension::D)
                .with(Extension::C)
                .with(Extension::Zicsr)
                .with(Extension::Zifencei)
                .with(Extension::Zba)
                .with(Extension::Zbb)
                .with(Extension::Zbs),
        }
    }

    /// `sstc` oracle profile: the base breadth plus Zicntr, Sstc and Zihpm (ADR 0015).
    ///
    /// A separate profile so the base (`base`) bitmask, DTB output and Linux gate digests stay
    /// untouched. `Zicntr` (bit 8) is enabled here.
    pub const fn rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm() -> Self {
        Self {
            extensions: ExtensionSet::empty()
                .with(Extension::I)
                .with(Extension::M)
                .with(Extension::A)
                .with(Extension::F)
                .with(Extension::D)
                .with(Extension::C)
                .with(Extension::Zicsr)
                .with(Extension::Zifencei)
                .with(Extension::Zicntr)
                .with(Extension::Zba)
                .with(Extension::Zbb)
                .with(Extension::Zbs)
                .with(Extension::Sstc)
                .with(Extension::Zihpm),
        }
    }

    /// `svadu` oracle profile: `sstc` plus Svadu (hardware A/D update gated by `menvcfg.ADUE`).
    ///
    /// Appending Svadu keeps every earlier profile bitmask, DTB output and checkpoint
    /// identity unchanged (ADR 0017).
    pub const fn rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu() -> Self {
        Self {
            extensions: ExtensionSet::empty()
                .with(Extension::I)
                .with(Extension::M)
                .with(Extension::A)
                .with(Extension::F)
                .with(Extension::D)
                .with(Extension::C)
                .with(Extension::Zicsr)
                .with(Extension::Zifencei)
                .with(Extension::Zicntr)
                .with(Extension::Zba)
                .with(Extension::Zbb)
                .with(Extension::Zbs)
                .with(Extension::Sstc)
                .with(Extension::Zihpm)
                .with(Extension::Svadu),
        }
    }

    /// `aia` oracle profile: `svadu` plus Smaia/Ssaia (ADR 0019).
    ///
    /// Appending Smaia (bit 15) and Ssaia (bit 16) keeps every earlier profile bitmask,
    /// DTB output for existing boards and checkpoint identities unchanged.
    pub const fn rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia() -> Self
    {
        Self {
            extensions: ExtensionSet::empty()
                .with(Extension::I)
                .with(Extension::M)
                .with(Extension::A)
                .with(Extension::F)
                .with(Extension::D)
                .with(Extension::C)
                .with(Extension::Zicsr)
                .with(Extension::Zifencei)
                .with(Extension::Zicntr)
                .with(Extension::Zba)
                .with(Extension::Zbb)
                .with(Extension::Zbs)
                .with(Extension::Sstc)
                .with(Extension::Zihpm)
                .with(Extension::Svadu)
                .with(Extension::Smaia)
                .with(Extension::Ssaia),
        }
    }

    /// `hypervisor` oracle profile: `svadu` plus the hypervisor extension H (ADR 0020).
    ///
    /// Appending H (bit 17) keeps every earlier profile bitmask, DTB output for existing
    /// boards and checkpoint identities unchanged. The profile is the non-AIA QEMU 11.1.3
    /// `virt` oracle (`rv64,h=true` with the frozen off/on extension lists); the separate
    /// `hypervisor-aia` profile combines H with Smaia/Ssaia (ADR 0021).
    pub const fn rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_h() -> Self {
        Self {
            extensions: ExtensionSet::empty()
                .with(Extension::I)
                .with(Extension::M)
                .with(Extension::A)
                .with(Extension::F)
                .with(Extension::D)
                .with(Extension::C)
                .with(Extension::Zicsr)
                .with(Extension::Zifencei)
                .with(Extension::Zicntr)
                .with(Extension::Zba)
                .with(Extension::Zbb)
                .with(Extension::Zbs)
                .with(Extension::Sstc)
                .with(Extension::Zihpm)
                .with(Extension::Svadu)
                .with(Extension::H),
        }
    }

    /// `hypervisor-aia` oracle profile: `aia` plus the hypervisor extension H (ADR 0021).
    ///
    /// Combines H with Smaia/Ssaia so the AIA×H path (guest interrupt files via
    /// `hstatus.VGEIN`, `hvien`/`hviprio`/`hvictl`) is enabled; every earlier profile
    /// bitmask stays unchanged. This is the all-extensions set (0x3ffff).
    pub const fn rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia_h()
    -> Self {
        Self {
            extensions: ExtensionSet::empty()
                .with(Extension::I)
                .with(Extension::M)
                .with(Extension::A)
                .with(Extension::F)
                .with(Extension::D)
                .with(Extension::C)
                .with(Extension::Zicsr)
                .with(Extension::Zifencei)
                .with(Extension::Zicntr)
                .with(Extension::Zba)
                .with(Extension::Zbb)
                .with(Extension::Zbs)
                .with(Extension::Sstc)
                .with(Extension::Zihpm)
                .with(Extension::Svadu)
                .with(Extension::Smaia)
                .with(Extension::Ssaia)
                .with(Extension::H),
        }
    }

    /// `rvv` oracle profile: `svadu` plus the appended Zve64x integer vector extension
    /// (ADR 0025).
    ///
    /// Appending Zve64x (bit 18) keeps every earlier profile bitmask, DTB output for
    /// existing boards and checkpoint identities unchanged. Vector state adds an `rvv`
    /// checkpoint section for this profile only; no H/AIA in the first vector profile.
    pub const fn rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x() -> Self {
        Self {
            extensions: ExtensionSet::empty()
                .with(Extension::I)
                .with(Extension::M)
                .with(Extension::A)
                .with(Extension::F)
                .with(Extension::D)
                .with(Extension::C)
                .with(Extension::Zicsr)
                .with(Extension::Zifencei)
                .with(Extension::Zicntr)
                .with(Extension::Zba)
                .with(Extension::Zbb)
                .with(Extension::Zbs)
                .with(Extension::Sstc)
                .with(Extension::Zihpm)
                .with(Extension::Svadu)
                .with(Extension::Zve64x),
        }
    }

    /// `rvv-fp` oracle profile: `rvv` plus the appended full-V floating-point extension
    /// (ADR 0035). Full V at VLEN=128 / ELEN=64 subsumes Zve64d and requires both the
    /// Zve64x integer subset and V bits so every earlier `rvv` gate stays active while
    /// vector FP instructions require V. All prior profile bitmasks and checkpoint
    /// identities remain unchanged.
    pub const fn rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x_v() -> Self {
        Self {
            extensions: Self::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x(
            )
            .extensions
            .with(Extension::V),
        }
    }

    /// `crypto` oracle profile: the base breadth plus the scalar cryptography instruction
    /// extensions Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh (ADR 0047).
    ///
    /// Appending the eight extension bits keeps every earlier profile bitmask, DTB output
    /// for existing boards and checkpoint identities unchanged. The shared AES key-schedule
    /// instructions (aes64ks1i/aes64ks2) need either Zknd or Zkne; the profile enables both.
    pub const fn rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbkb_zbkc_zbkx_zknd_zkne_zknh_zksed_zksh()
    -> Self {
        Self {
            extensions: Self::rv64imafdc_zicsr_zifencei_zba_zbb_zbs()
                .extensions
                .with(Extension::Zbkb)
                .with(Extension::Zbkc)
                .with(Extension::Zbkx)
                .with(Extension::Zknd)
                .with(Extension::Zkne)
                .with(Extension::Zknh)
                .with(Extension::Zksed)
                .with(Extension::Zksh),
        }
    }

    /// `unpriv` oracle profile: the base breadth plus the appended Zbc/Zicond/Zihintpause/
    /// Zihintntl/Zimop/Zacas unprivileged breadth extensions (ADR 0048).
    pub const fn rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbc_zicond_zihintpause_zihintntl_zimop_zacas()
    -> Self {
        Self {
            extensions: Self::rv64imafdc_zicsr_zifencei_zba_zbb_zbs()
                .extensions
                .with(Extension::Zbc)
                .with(Extension::Zicond)
                .with(Extension::Zihintpause)
                .with(Extension::Zihintntl)
                .with(Extension::Zimop)
                .with(Extension::Zacas),
        }
    }

    /// `sv` oracle profile: the base breadth plus the appended Svpbmt/Svinval/Svade/Svvptc
    /// supervisor paging breadth extensions (ADR 0048).
    pub const fn rv64imafdc_zicsr_zifencei_zba_zbb_zbs_svpbmt_svinval_svade_svvptc() -> Self {
        Self {
            extensions: Self::rv64imafdc_zicsr_zifencei_zba_zbb_zbs()
                .extensions
                .with(Extension::Svpbmt)
                .with(Extension::Svinval)
                .with(Extension::Svade)
                .with(Extension::Svvptc),
        }
    }

    /// `cmo` oracle profile: the base breadth plus Zicbom/Zicboz/Zicbop (ADR 0049).
    ///
    /// Appending bits 38..40 keeps every earlier profile bitmask, DTB output for existing
    /// boards and checkpoint identities unchanged. Zicbom covers cbo.clean/cbo.flush/
    /// cbo.inval, Zicboz covers cbo.zero, and Zicbop covers the prefetch.i/r/w hints.
    pub const fn rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zicbom_zicboz_zicbop() -> Self {
        Self {
            extensions: Self::rv64imafdc_zicsr_zifencei_zba_zbb_zbs()
                .extensions
                .with(Extension::Zicbom)
                .with(Extension::Zicboz)
                .with(Extension::Zicbop),
        }
    }

    /// `debug` oracle profile: the base breadth plus Sdtrig and Sdext (ADR 0052).
    ///
    /// Appending bits 41..42 keeps every earlier profile bitmask, DTB output, frozen
    /// board, checkpoint identity and workload pin unchanged. The profile exposes the
    /// trigger module CSRs (8 triggers: mcontrol6, icount, itrigger, etrigger; privilege
    /// and mcontext/scontext filters; action=0) and the Sdext debug CSRs
    /// (`dcsr`/`dpc`/`dscratch0/1`) with `dcsr.step` single-step behind a Debug Module
    /// seam; GDB RSP remains a separate frontend.
    pub const fn rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sdtrig_sdext() -> Self {
        Self {
            extensions: Self::rv64imafdc_zicsr_zifencei_zba_zbb_zbs()
                .extensions
                .with(Extension::Sdtrig)
                .with(Extension::Sdext),
        }
    }

    /// `ame` opt-in pilot profile (ADR 0069): the base breadth plus the appended AME
    /// extension (bit 43). Appending the bit keeps every earlier profile bitmask, DTB
    /// output, frozen board, checkpoint identity and workload pin unchanged.
    pub const fn rv64imafdc_zicsr_zifencei_zba_zbb_zbs_ame() -> Self {
        Self {
            extensions: Self::rv64imafdc_zicsr_zifencei_zba_zbb_zbs()
                .extensions
                .with(Extension::Ame),
        }
    }

    /// Combined `rvv-fp-ame` profile for the matrix/transformer workload gates: the
    /// `rvv-fp` extension set (Zve64x + full V FP) plus the appended AME pilot bit.
    /// Existing profile bitmasks, DTB output, frozen boards and checkpoint identities
    /// stay unchanged; the union is only reachable through this explicit profile.
    pub const fn rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x_v_ame() -> Self
    {
        Self {
            extensions:
                Self::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x_v()
                    .extensions
                    .with(Extension::Ame),
        }
    }

    pub const fn extensions(self) -> ExtensionSet {
        self.extensions
    }

    /// Stable extension bitmask (see [`ExtensionSet::bits`]).
    pub const fn bits(self) -> u64 {
        self.extensions.bits()
    }

    /// Rebuild a profile from an extension bitmask; unknown bits fail closed.
    pub fn from_bits(bits: u64) -> Option<Self> {
        ExtensionSet::from_bits(bits).map(|extensions| Self { extensions })
    }

    pub const fn contains(self, ext: Extension) -> bool {
        self.extensions.contains(ext)
    }

    /// Extension required by an operation. System operations (ecall/ebreak/mret/sret/
    /// sfence.vma/wfi) are part of the base privileged model and report I; S/U privilege
    /// itself is always implemented (the profile gates ISA extensions, not privilege
    /// modes).
    pub const fn required_extension(op: Op) -> Extension {
        match op {
            Op::Mul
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
            | Op::Remuw => Extension::M,
            Op::Csrrw | Op::Csrrs | Op::Csrrc | Op::Csrrwi | Op::Csrrsi | Op::Csrrci => {
                Extension::Zicsr
            }
            Op::FenceI => Extension::Zifencei,
            // S-mode and trap-return system ops are part of the base privileged model.
            Op::Sret | Op::SfenceVma | Op::Mret | Op::Ecall | Op::Ebreak | Op::Wfi => Extension::I,
            // Hypervisor fence instructions belong to the H extension.
            Op::HfenceVvma | Op::HfenceGvma => Extension::H,
            // Zve64x integer vector instructions (ADR 0025); full-V vector
            // floating-point instructions require the appended V extension (ADR 0035).
            Op::Vector(v) => {
                if v.uses_vector_fp() {
                    Extension::V
                } else {
                    Extension::Zve64x
                }
            }
            // A (atomics)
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
            | Op::AmoMaxuD => Extension::A,
            // F (single precision; FLW/FSW included)
            Op::Flw
            | Op::Fsw
            | Op::FaddS
            | Op::FsubS
            | Op::FmulS
            | Op::FdivS
            | Op::FsqrtS
            | Op::FsgnjS
            | Op::FsgnjnS
            | Op::FsgnjxS
            | Op::FminS
            | Op::FmaxS
            | Op::FmaddS
            | Op::FmsubS
            | Op::FnmsubS
            | Op::FnmaddS
            | Op::FeqS
            | Op::FltS
            | Op::FleS
            | Op::FclassS
            | Op::FmvXW
            | Op::FmvWX
            | Op::FcvtWS
            | Op::FcvtWuS
            | Op::FcvtLS
            | Op::FcvtLuS
            | Op::FcvtSW
            | Op::FcvtSWu
            | Op::FcvtSL
            | Op::FcvtSLu => Extension::F,
            // D (double precision; includes fcvt between s and d)
            Op::Fld
            | Op::Fsd
            | Op::FaddD
            | Op::FsubD
            | Op::FmulD
            | Op::FdivD
            | Op::FsqrtD
            | Op::FsgnjD
            | Op::FminD
            | Op::FmaxD
            | Op::FmaddD
            | Op::FmsubD
            | Op::FnmsubD
            | Op::FnmaddD
            | Op::FeqD
            | Op::FltD
            | Op::FleD
            | Op::FclassD
            | Op::FmvXD
            | Op::FmvDX
            | Op::FcvtWD
            | Op::FcvtWuD
            | Op::FcvtLD
            | Op::FcvtLuD
            | Op::FcvtDW
            | Op::FcvtDWu
            | Op::FcvtDL
            | Op::FcvtDLu
            | Op::FcvtSD
            | Op::FcvtDS => Extension::D,
            // B: exact subextension ownership
            Op::Sh1Add
            | Op::Sh2Add
            | Op::Sh3Add
            | Op::Sh1AddUw
            | Op::Sh2AddUw
            | Op::Sh3AddUw
            | Op::AddUw
            | Op::SlliUw => Extension::Zba,
            Op::Andn
            | Op::Orn
            | Op::Xnor
            | Op::Clz
            | Op::Ctz
            | Op::Cpop
            | Op::Max
            | Op::Maxu
            | Op::Min
            | Op::Minu
            | Op::SextB
            | Op::SextH
            | Op::ZextH
            | Op::Rol
            | Op::Ror
            | Op::Rori
            | Op::OrcB
            | Op::Rev8
            | Op::Rolw
            | Op::Rorw
            | Op::Roriw
            | Op::Clzw
            | Op::Ctzw
            | Op::Cpopw => Extension::Zbb,
            Op::Bclr
            | Op::Bclri
            | Op::Bext
            | Op::Bexti
            | Op::Binv
            | Op::Binvi
            | Op::Bset
            | Op::Bseti => Extension::Zbs,
            // Scalar cryptography (ADR 0047): Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh.
            // Zbkb shares andn/orn/xnor/rol/ror/rori/rev8 with Zbb; those stay owned by Zbb.
            Op::Pack | Op::Packh | Op::Packw | Op::Brev8 => Extension::Zbkb,
            Op::Clmul | Op::Clmulh => Extension::Zbkc,
            Op::Xperm4 | Op::Xperm8 => Extension::Zbkx,
            // aes64ks1i/aes64ks2 belong to both Zknd and Zkne; Zknd is the canonical owner
            // here and `Profile::allows` accepts either extension.
            Op::Aes64Ds | Op::Aes64Dsm | Op::Aes64Im | Op::Aes64Ks1i | Op::Aes64Ks2 => {
                Extension::Zknd
            }
            Op::Aes64Es | Op::Aes64Esm => Extension::Zkne,
            Op::Sha256Sig0
            | Op::Sha256Sig1
            | Op::Sha256Sum0
            | Op::Sha256Sum1
            | Op::Sha512Sig0
            | Op::Sha512Sig1
            | Op::Sha512Sum0
            | Op::Sha512Sum1 => Extension::Zknh,
            Op::Sm4Ed | Op::Sm4Ks => Extension::Zksed,
            Op::Sm3P0 | Op::Sm3P1 => Extension::Zksh,
            // Unprivileged breadth (ADR 0048): Zbc/Zicond/Zihintntl/Zimop/Zacas.
            Op::Clmulr => Extension::Zbc,
            Op::CzeroEqz | Op::CzeroNez => Extension::Zicond,
            Op::Ntl(_) => Extension::Zihintntl,
            Op::MopR(_) | Op::MopRr(_) => Extension::Zimop,
            Op::AmoCasW | Op::AmoCasD | Op::AmoCasQ => Extension::Zacas,
            // Supervisor paging breadth (ADR 0048): Svinval instructions.
            Op::SinvalVma | Op::SfenceWInval | Op::SfenceInvalIr => Extension::Svinval,
            // Cache management (ADR 0049): CMO groups and prefetch hints.
            Op::CboClean | Op::CboFlush | Op::CboInval => Extension::Zicbom,
            Op::CboZero => Extension::Zicboz,
            Op::PrefetchI | Op::PrefetchR | Op::PrefetchW => Extension::Zicbop,
            // AME (Ztt) v0.6 opt-in pilot subset (ADR 0069).
            Op::AmeAcquire
            | Op::AmeRelease
            | Op::Agettyp
            | Op::Asettyp
            | Op::Mgettyp
            | Op::Msettyp
            | Op::MzeroAcc
            | Op::MzeroM
            | Op::MmovMA
            | Op::MmovAM
            | Op::MmovMM
            | Op::Mmulacc2d
            | Op::MmulaccEw
            | Op::MlsRm
            | Op::MlsCm
            | Op::Mls1r
            | Op::MssRm
            | Op::MssCm
            | Op::Mss1r => Extension::Ame,
            _ => Extension::I,
        }
    }

    pub const fn allows(self, ins: &Instruction) -> bool {
        self.allows_required(ins, Self::required_extension(ins.op))
    }

    /// [`Profile::allows`] with the operation's required extension already resolved, so the
    /// hot decode/execute path computes the large `required_extension` match only once.
    pub const fn allows_required(self, ins: &Instruction, required: Extension) -> bool {
        match ins.op {
            // The AES key-schedule helpers are defined for both Zknd and Zkne.
            Op::Aes64Ks1i | Op::Aes64Ks2 => {
                self.contains(Extension::Zknd) || self.contains(Extension::Zkne)
            }
            // Zbc shares clmul/clmulh with Zbkc; either extension allows them.
            Op::Clmul | Op::Clmulh => {
                self.contains(Extension::Zbkc) || self.contains(Extension::Zbc)
            }
            // NTL hints are encoded as add x0,x0,xN, a legal HINT/ADD in every profile;
            // Zihintntl only advertises the labelled hint encodings.
            Op::Ntl(_) => true,
            // Zicbop prefetch encodings alias ORI with rd=x0, a legal HINT/NOP in every
            // profile; Zicbop only names/decodes them as prefetch hints.
            Op::PrefetchI | Op::PrefetchR | Op::PrefetchW => true,
            _ => self.extensions.contains(required),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::VectorInsn;

    #[test]
    fn first_slice_profile_is_explicit() {
        let p = Profile::rv64im_zicsr_zifencei();
        assert!(p.contains(Extension::I));
        assert!(p.contains(Extension::M));
        assert!(p.contains(Extension::Zicsr));
        assert!(p.contains(Extension::Zifencei));
        assert!(!p.contains(Extension::A));
        assert!(!p.contains(Extension::F));
        assert!(!p.contains(Extension::C));
        assert!(!p.contains(Extension::Zba));
        assert!(!p.contains(Extension::Zbb));
        assert!(!p.contains(Extension::Zbs));
    }

    #[test]
    fn minimal_profile_is_explicit() {
        let p = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        for ext in [
            Extension::I,
            Extension::M,
            Extension::A,
            Extension::F,
            Extension::D,
            Extension::C,
            Extension::Zicsr,
            Extension::Zifencei,
            Extension::Zba,
            Extension::Zbb,
            Extension::Zbs,
        ] {
            assert!(p.contains(ext), "missing {ext:?}");
        }
        assert!(!p.contains(Extension::Zicntr));
        assert!(p.extensions().contains(Extension::C));
    }

    #[test]
    fn profile_bits_roundtrip_and_reject_unknown_bits() {
        for profile in [
            Profile::rv64im_zicsr_zifencei(),
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs(),
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm(),
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu(),
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia(),
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_h(),
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia_h(),
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x(),
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x_v(),
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x_v_ame(),
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbkb_zbkc_zbkx_zknd_zkne_zknh_zksed_zksh(
            ),
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbc_zicond_zihintpause_zihintntl_zimop_zacas(
            ),
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_svpbmt_svinval_svade_svvptc(),
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zicbom_zicboz_zicbop(),
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sdtrig_sdext(),
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_ame(),
        ] {
            assert_eq!(Profile::from_bits(profile.bits()), Some(profile));
        }
        let all = (1u64 << Extension::ALL.len()) - 1;
        assert!(Profile::from_bits(all).is_some());
        assert!(Profile::from_bits(all | (1 << 44)).is_none());
        assert!(ExtensionSet::from_bits(1 << 44).is_none());
        // 44 contiguous extension bits: cmo/debug/ame extend the frozen range
        // append-only; bit 44 is the first unknown bit.
        assert_eq!(all, 0xfff_ffff_ffff);
        assert!(Profile::from_bits(1 << 44).is_none());
        for bit in 0..44 {
            assert!(Profile::from_bits(1 << bit).is_some());
        }
    }

    #[test]
    fn frozen_profile_bits_are_unchanged_by_appended_extensions() {
        assert_eq!(Profile::rv64im_zicsr_zifencei().bits(), 0x0c3);
        assert_eq!(
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs().bits(),
            0x0eff
        );
        assert_eq!(
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm().bits(),
            0x3fff
        );
        assert_eq!(
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu().bits(),
            0x7fff
        );
        assert_eq!(
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia()
                .bits(),
            0x1ffff
        );
        assert_eq!(Extension::Sstc as u32, 12);
        assert_eq!(Extension::Zihpm as u32, 13);
        assert_eq!(Extension::Svadu as u32, 14);
        assert_eq!(Extension::Smaia as u32, 15);
        assert_eq!(Extension::Ssaia as u32, 16);
        assert_eq!(
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_h().bits(),
            0x27fff
        );
        assert_eq!(Extension::H as u32, 17);
        assert_eq!(
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia_h()
                .bits(),
            0x3ffff
        );
        assert_eq!(Extension::Zve64x as u32, 18);
        assert_eq!(
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x().bits(),
            0x47fff
        );
        assert_eq!(Extension::V as u32, 19);
        assert_eq!(
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x_v()
                .bits(),
            0xc7fff
        );
        assert_eq!(Extension::Zbkb as u32, 20);
        assert_eq!(Extension::Zksh as u32, 27);
        assert_eq!(
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbkb_zbkc_zbkx_zknd_zkne_zknh_zksed_zksh()
                .bits(),
            0x0ff0_0eff
        );
        assert_eq!(Extension::Zbc as u32, 28);
        assert_eq!(Extension::Zacas as u32, 33);
        assert_eq!(
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbc_zicond_zihintpause_zihintntl_zimop_zacas(
            )
            .bits(),
            0x3_f000_0eff
        );
        assert_eq!(Extension::Svpbmt as u32, 34);
        assert_eq!(Extension::Svvptc as u32, 37);
        assert_eq!(
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_svpbmt_svinval_svade_svvptc().bits(),
            0x3c_0000_0eff
        );
        assert_eq!(Extension::Zicbom as u32, 38);
        assert_eq!(Extension::Zicboz as u32, 39);
        assert_eq!(Extension::Zicbop as u32, 40);
        assert_eq!(
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zicbom_zicboz_zicbop().bits(),
            0x1c0_0000_0eff
        );
        assert_eq!(Extension::Sdtrig as u32, 41);
        assert_eq!(Extension::Sdext as u32, 42);
        assert_eq!(
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sdtrig_sdext().bits(),
            0x600_0000_0eff
        );
        assert_eq!(Extension::Ame as u32, 43);
        assert_eq!(
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_ame().bits(),
            0x800_0000_0eff
        );
        assert_eq!(
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x_v_ame()
                .bits(),
            0x800_000c_7fff
        );
    }

    #[test]
    fn rvv_fp_ame_profile_unions_vector_and_ame() {
        let p =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x_v_ame();
        let rvv_fp =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x_v();
        assert_eq!(p.bits(), rvv_fp.bits() | (1u64 << 43));
        assert!(p.contains(Extension::Zve64x));
        assert!(p.contains(Extension::V));
        assert!(p.contains(Extension::Ame));
        assert!(!rvv_fp.contains(Extension::Ame));
        assert!(!Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_ame().contains(Extension::V));
        assert_eq!(Profile::required_extension(Op::Mmulacc2d), Extension::Ame);
        assert_eq!(
            Profile::required_extension(Op::Vector(VectorInsn::ToF { rd: 0, vs2: 1 })),
            Extension::V
        );
        assert_eq!(
            Profile::required_extension(Op::Vector(VectorInsn::FromX { vd: 1, rs1: 0 })),
            Extension::Zve64x
        );
    }

    #[test]
    fn ame_profile_is_explicit_and_appended() {
        let p = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_ame();
        assert!(p.contains(Extension::Ame));
        let base = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        assert!(!base.contains(Extension::Ame));
        for op in [
            Op::AmeAcquire,
            Op::AmeRelease,
            Op::Agettyp,
            Op::Asettyp,
            Op::Mgettyp,
            Op::Msettyp,
            Op::MzeroAcc,
            Op::MzeroM,
            Op::MmovMA,
            Op::MmovAM,
            Op::MmovMM,
            Op::Mmulacc2d,
            Op::MmulaccEw,
            Op::MlsRm,
            Op::MlsCm,
            Op::Mls1r,
            Op::MssRm,
            Op::MssCm,
            Op::Mss1r,
        ] {
            assert_eq!(Profile::required_extension(op), Extension::Ame, "{op:?}");
        }
    }

    #[test]
    fn debug_profile_is_explicit() {
        let p = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sdtrig_sdext();
        assert!(p.contains(Extension::Sdtrig));
        assert!(p.contains(Extension::Sdext));
        let base = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        assert!(!base.contains(Extension::Sdtrig));
        assert!(!base.contains(Extension::Sdext));
    }

    #[test]
    fn crypto_profile_is_explicit() {
        let p =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbkb_zbkc_zbkx_zknd_zkne_zknh_zksed_zksh(
            );
        for ext in [
            Extension::Zbkb,
            Extension::Zbkc,
            Extension::Zbkx,
            Extension::Zknd,
            Extension::Zkne,
            Extension::Zknh,
            Extension::Zksed,
            Extension::Zksh,
        ] {
            assert!(p.contains(ext), "missing {ext:?}");
        }
        let base = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        assert!(!base.contains(Extension::Zbkb));
        assert!(!base.contains(Extension::Zknh));
        assert_eq!(Profile::required_extension(Op::Pack), Extension::Zbkb);
        assert_eq!(Profile::required_extension(Op::Clmul), Extension::Zbkc);
        assert_eq!(Profile::required_extension(Op::Xperm8), Extension::Zbkx);
        assert_eq!(Profile::required_extension(Op::Aes64Es), Extension::Zkne);
        assert_eq!(Profile::required_extension(Op::Aes64Ds), Extension::Zknd);
        assert_eq!(Profile::required_extension(Op::Sha256Sig0), Extension::Zknh);
        assert_eq!(Profile::required_extension(Op::Sm4Ed), Extension::Zksed);
        assert_eq!(Profile::required_extension(Op::Sm3P1), Extension::Zksh);
        let ks = Op::Aes64Ks1i;
        let instruction = |op: Op| Instruction {
            raw: crate::types::RawInsn::word(0),
            op,
            rd: Some(crate::types::Reg::ZERO),
            rs1: Some(crate::types::Reg::ZERO),
            rs2: Some(crate::types::Reg::ZERO),
            rs3: None,
            imm: None,
            csr: None,
        };
        assert!(p.allows(&instruction(ks)));
        assert!(!base.allows(&instruction(ks)));
        assert!(
            Profile::from_bits(1 << 23)
                .unwrap()
                .allows(&instruction(Op::Aes64Ks2))
        );
        assert!(
            Profile::from_bits(1 << 24)
                .unwrap()
                .allows(&instruction(Op::Aes64Ks2))
        );
    }

    #[test]
    fn rvv_fp_profile_is_explicit() {
        let p = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x_v();
        assert!(p.contains(Extension::V));
        assert!(p.contains(Extension::Zve64x));
        let rvv = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x();
        assert!(!rvv.contains(Extension::V));
        assert_eq!(
            Profile::required_extension(Op::Vector(VectorInsn::ToF { rd: 0, vs2: 1 })),
            Extension::V
        );
        assert_eq!(
            Profile::required_extension(Op::Vector(VectorInsn::FromF { vd: 1, rs1: 0 })),
            Extension::V
        );
        assert_eq!(
            Profile::required_extension(Op::Vector(VectorInsn::FromX { vd: 1, rs1: 0 })),
            Extension::Zve64x
        );
    }

    #[test]
    fn rvv_profile_is_explicit() {
        let p = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x();
        assert!(p.contains(Extension::Zve64x));
        assert!(p.contains(Extension::Svadu));
        assert!(p.contains(Extension::Sstc));
        assert!(p.contains(Extension::Zicntr));
        assert!(p.contains(Extension::Zihpm));
        assert!(!p.contains(Extension::Smaia));
        assert!(!p.contains(Extension::Ssaia));
        assert!(!p.contains(Extension::H));
        let svadu = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu();
        let frozen = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        assert!(!svadu.contains(Extension::Zve64x));
        assert!(!frozen.contains(Extension::Zve64x));
    }

    #[test]
    fn h_profile_is_explicit() {
        let p = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_h();
        assert!(p.contains(Extension::H));
        assert!(p.contains(Extension::Svadu));
        assert!(p.contains(Extension::Sstc));
        assert!(!p.contains(Extension::Smaia));
        let svadu = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu();
        assert!(!svadu.contains(Extension::H));
        assert_eq!(Profile::required_extension(Op::HfenceVvma), Extension::H);
        assert_eq!(Profile::required_extension(Op::HfenceGvma), Extension::H);
    }

    #[test]
    fn hypervisor_aia_profile_is_explicit() {
        let p =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia_h();
        for ext in [
            Extension::H,
            Extension::Smaia,
            Extension::Ssaia,
            Extension::Svadu,
            Extension::Sstc,
        ] {
            assert!(p.contains(ext), "missing {ext:?}");
        }
        let h = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_h();
        let aia =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia();
        assert!(!h.contains(Extension::Smaia));
        assert!(!h.contains(Extension::Ssaia));
        assert!(!aia.contains(Extension::H));
    }

    #[test]
    fn aia_profile_is_explicit() {
        let p =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia();
        assert!(p.contains(Extension::Smaia));
        assert!(p.contains(Extension::Ssaia));
        assert!(p.contains(Extension::Svadu));
        assert!(p.contains(Extension::Sstc));
        let svadu = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu();
        let frozen = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        assert!(!svadu.contains(Extension::Smaia));
        assert!(!svadu.contains(Extension::Ssaia));
        assert!(!frozen.contains(Extension::Smaia));
        assert!(!frozen.contains(Extension::Ssaia));
    }

    #[test]
    fn sstc_profile_is_explicit() {
        let p = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm();
        assert!(p.contains(Extension::Zicntr));
        assert!(p.contains(Extension::Sstc));
        assert!(p.contains(Extension::Zihpm));
        assert!(p.contains(Extension::Zicsr));
        let frozen = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        assert!(!frozen.contains(Extension::Zicntr));
        assert!(!frozen.contains(Extension::Sstc));
        assert!(!frozen.contains(Extension::Zihpm));
    }

    #[test]
    fn svadu_profile_is_explicit() {
        let p = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu();
        assert!(p.contains(Extension::Svadu));
        assert!(p.contains(Extension::Sstc));
        assert!(p.contains(Extension::Zicntr));
        assert!(p.contains(Extension::Zihpm));
        let sstc = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm();
        let frozen = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        assert!(!sstc.contains(Extension::Svadu));
        assert!(!frozen.contains(Extension::Svadu));
    }

    #[test]
    fn required_extension_is_per_op() {
        assert_eq!(Profile::required_extension(Op::Add), Extension::I);
        assert_eq!(Profile::required_extension(Op::Mul), Extension::M);
        assert_eq!(Profile::required_extension(Op::Csrrs), Extension::Zicsr);
        assert_eq!(Profile::required_extension(Op::FenceI), Extension::Zifencei);
        assert_eq!(Profile::required_extension(Op::Ecall), Extension::I);
        assert_eq!(Profile::required_extension(Op::AmoAddW), Extension::A);
        assert_eq!(Profile::required_extension(Op::FaddS), Extension::F);
        assert_eq!(Profile::required_extension(Op::FaddD), Extension::D);
        assert_eq!(Profile::required_extension(Op::Sh1Add), Extension::Zba);
        assert_eq!(Profile::required_extension(Op::Clz), Extension::Zbb);
        assert_eq!(Profile::required_extension(Op::Bclr), Extension::Zbs);
        assert_eq!(Profile::required_extension(Op::Clmulr), Extension::Zbc);
        assert_eq!(Profile::required_extension(Op::CzeroEqz), Extension::Zicond);
        assert_eq!(Profile::required_extension(Op::CzeroNez), Extension::Zicond);
        assert_eq!(
            Profile::required_extension(Op::Ntl(2)),
            Extension::Zihintntl
        );
        assert_eq!(Profile::required_extension(Op::MopR(0)), Extension::Zimop);
        assert_eq!(Profile::required_extension(Op::MopRr(0)), Extension::Zimop);
        assert_eq!(Profile::required_extension(Op::AmoCasW), Extension::Zacas);
        assert_eq!(Profile::required_extension(Op::AmoCasQ), Extension::Zacas);
        assert_eq!(
            Profile::required_extension(Op::SinvalVma),
            Extension::Svinval
        );
        assert_eq!(Profile::required_extension(Op::CboClean), Extension::Zicbom);
        assert_eq!(Profile::required_extension(Op::CboZero), Extension::Zicboz);
        assert_eq!(
            Profile::required_extension(Op::PrefetchR),
            Extension::Zicbop
        );
    }

    #[test]
    fn cmo_profile_is_explicit() {
        let cmo = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zicbom_zicboz_zicbop();
        for ext in [Extension::Zicbom, Extension::Zicboz, Extension::Zicbop] {
            assert!(cmo.contains(ext), "missing {ext:?}");
        }
        let base = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        assert!(!base.contains(Extension::Zicbom));
        assert!(!cmo.contains(Extension::Zacas));
        let instruction = |op: Op| Instruction {
            raw: crate::types::RawInsn::word(0),
            op,
            rd: Some(crate::types::Reg::ZERO),
            rs1: Some(crate::types::Reg::ZERO),
            rs2: Some(crate::types::Reg::ZERO),
            rs3: None,
            imm: None,
            csr: None,
        };
        for op in [Op::CboClean, Op::CboFlush, Op::CboInval, Op::CboZero] {
            assert!(cmo.allows(&instruction(op)), "cmo allows {op:?}");
            assert!(!base.allows(&instruction(op)), "base rejects {op:?}");
        }
        // Prefetch hints alias ORI with rd=x0 and stay legal in the frozen base profile.
        for op in [Op::PrefetchI, Op::PrefetchR, Op::PrefetchW] {
            assert!(cmo.allows(&instruction(op)), "cmo allows {op:?}");
            assert!(base.allows(&instruction(op)), "base allows {op:?}");
        }
    }

    #[test]
    fn unpriv_and_sv_profiles_are_explicit() {
        let unpriv =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbc_zicond_zihintpause_zihintntl_zimop_zacas(
            );
        for ext in [
            Extension::Zbc,
            Extension::Zicond,
            Extension::Zihintpause,
            Extension::Zihintntl,
            Extension::Zimop,
            Extension::Zacas,
        ] {
            assert!(unpriv.contains(ext), "missing {ext:?}");
        }
        assert!(!unpriv.contains(Extension::Svinval));
        assert!(!unpriv.contains(Extension::Svpbmt));

        let sv = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_svpbmt_svinval_svade_svvptc();
        for ext in [
            Extension::Svpbmt,
            Extension::Svinval,
            Extension::Svade,
            Extension::Svvptc,
        ] {
            assert!(sv.contains(ext), "missing {ext:?}");
        }
        assert!(!sv.contains(Extension::Zacas));
        assert!(!sv.contains(Extension::Zimop));

        let base = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        let crypto =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbkb_zbkc_zbkx_zknd_zkne_zknh_zksed_zksh(
            );
        let instruction = |op: Op| Instruction {
            raw: crate::types::RawInsn::word(0),
            op,
            rd: Some(crate::types::Reg::ZERO),
            rs1: Some(crate::types::Reg::ZERO),
            rs2: Some(crate::types::Reg::ZERO),
            rs3: None,
            imm: None,
            csr: None,
        };
        for op in [
            Op::Clmulr,
            Op::CzeroEqz,
            Op::CzeroNez,
            Op::MopR(0),
            Op::MopRr(3),
            Op::AmoCasW,
            Op::AmoCasD,
            Op::AmoCasQ,
        ] {
            assert!(unpriv.allows(&instruction(op)), "unpriv allows {op:?}");
            assert!(!base.allows(&instruction(op)), "base rejects {op:?}");
        }
        // Zbc and Zbkc share clmul/clmulh.
        assert!(unpriv.allows(&instruction(Op::Clmul)));
        assert!(crypto.allows(&instruction(Op::Clmul)));
        assert!(!base.allows(&instruction(Op::Clmul)));
        // NTL hint encodings are legal HINTs in every profile.
        assert!(base.allows(&instruction(Op::Ntl(2))));
        assert!(base.allows(&instruction(Op::Ntl(5))));
        for op in [Op::SinvalVma, Op::SfenceWInval, Op::SfenceInvalIr] {
            assert!(sv.allows(&instruction(op)), "sv allows {op:?}");
            assert!(!base.allows(&instruction(op)), "base rejects {op:?}");
            assert!(!unpriv.allows(&instruction(op)), "unpriv rejects {op:?}");
        }
    }
}
