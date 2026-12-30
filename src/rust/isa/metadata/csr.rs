// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! CSR addresses and metadata for the implemented ISA/privilege slice.
//!
//! Numeric addresses are truth. Metadata drives privilege/read-only legality in the core;
//! unknown CSRs are illegal instructions (never a silent zero read).
//!
//! The table covers S-mode CSRs, `medeleg`, `mcounteren`/`scounteren`/`senvcfg`, `satp`, and the
//! 16-entry PMP CSRs (pmpcfg0/pmpcfg2 + pmpaddr0..15 on RV64). `cycle`/`time`/`instret` are
//! absent from the base profile: the frozen base QEMU oracle has `zicntr=false`, so
//! unprivileged counter reads are illegal instructions; M-mode `mcycle`/`minstret` remain
//! (as in QEMU).
//!
//! `mideleg`/`mie`/`mip`/`sip` exist for interrupt delivery; `sie`/`sip` read as zero and
//! ignore writes while `mideleg` is absent, matching QEMU's read-only-zero behavior with
//! `mideleg=0`.

use crate::Extension;
use crate::Profile;
use crate::types::CsrAddr;

/// Privilege modes in increasing order (U=0, S=1, M=3 per the RISC-V encoding).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Privilege {
    User = 0,
    Supervisor = 1,
    Machine = 3,
}

impl Privilege {
    pub const fn from_bits(bits: u8) -> Option<Self> {
        match bits {
            0 => Some(Self::User),
            1 => Some(Self::Supervisor),
            3 => Some(Self::Machine),
            _ => None,
        }
    }

    pub const fn bits(self) -> u8 {
        self as u8
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::User => "U",
            Self::Supervisor => "S",
            Self::Machine => "M",
        }
    }
}

/// Metadata for one implemented CSR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CsrSpec {
    pub addr: u16,
    pub name: &'static str,
    pub min_priv: Privilege,
    pub read_only: bool,
}

impl CsrSpec {
    pub const fn addr(self) -> CsrAddr {
        CsrAddr(self.addr)
    }
}

pub const FFLAGS: CsrAddr = CsrAddr(0x001);
pub const FRM: CsrAddr = CsrAddr(0x002);
pub const FCSR: CsrAddr = CsrAddr(0x003);
pub const VSTART: CsrAddr = CsrAddr(0x008);
pub const VXSAT: CsrAddr = CsrAddr(0x009);
pub const VXRM: CsrAddr = CsrAddr(0x00a);
pub const VCSR: CsrAddr = CsrAddr(0x00f);
pub const AMESTATUS: CsrAddr = CsrAddr(0x800);
pub const AMESTYPE: CsrAddr = CsrAddr(0x810);
pub const AMEFFLAGS: CsrAddr = CsrAddr(0x811);
pub const AMEXSAT: CsrAddr = CsrAddr(0x812);
pub const AMENLEN: CsrAddr = CsrAddr(0xcc0);
pub const AMEUDSZ: CsrAddr = CsrAddr(0xcc1);
pub const AMEOWN: CsrAddr = CsrAddr(0xcc3);
pub const VL: CsrAddr = CsrAddr(0xc20);
pub const VTYPE: CsrAddr = CsrAddr(0xc21);
pub const VLENB: CsrAddr = CsrAddr(0xc22);
pub const SSTATUS: CsrAddr = CsrAddr(0x100);
pub const SIE: CsrAddr = CsrAddr(0x104);
pub const STVEC: CsrAddr = CsrAddr(0x105);
pub const SCOUNTEREN: CsrAddr = CsrAddr(0x106);
pub const SENVCFG: CsrAddr = CsrAddr(0x10a);
pub const STIMECMP: CsrAddr = CsrAddr(0x14d);
pub const SSCRATCH: CsrAddr = CsrAddr(0x140);
pub const SEPC: CsrAddr = CsrAddr(0x141);
pub const SCAUSE: CsrAddr = CsrAddr(0x142);
pub const STVAL: CsrAddr = CsrAddr(0x143);
pub const SIP: CsrAddr = CsrAddr(0x144);
pub const SISELECT: CsrAddr = CsrAddr(0x150);
pub const SIREG: CsrAddr = CsrAddr(0x151);
pub const STOPEI: CsrAddr = CsrAddr(0x15c);
pub const SATP: CsrAddr = CsrAddr(0x180);
pub const VSSTATUS: CsrAddr = CsrAddr(0x200);
pub const VSIE: CsrAddr = CsrAddr(0x204);
pub const VSTVEC: CsrAddr = CsrAddr(0x205);
pub const VSSCRATCH: CsrAddr = CsrAddr(0x240);
pub const VSEPC: CsrAddr = CsrAddr(0x241);
pub const VSCAUSE: CsrAddr = CsrAddr(0x242);
pub const VSTVAL: CsrAddr = CsrAddr(0x243);
pub const VSIP: CsrAddr = CsrAddr(0x244);
pub const VSTIMECMP: CsrAddr = CsrAddr(0x24d);
pub const VSISELECT: CsrAddr = CsrAddr(0x250);
pub const VSIREG: CsrAddr = CsrAddr(0x251);
pub const VSTOPEI: CsrAddr = CsrAddr(0x25c);
pub const VSATP: CsrAddr = CsrAddr(0x280);
pub const MSTATUS: CsrAddr = CsrAddr(0x300);
pub const MISA: CsrAddr = CsrAddr(0x301);
pub const MEDELEG: CsrAddr = CsrAddr(0x302);
pub const MIDELEG: CsrAddr = CsrAddr(0x303);
pub const MIE: CsrAddr = CsrAddr(0x304);
pub const MTVEC: CsrAddr = CsrAddr(0x305);
pub const MCOUNTEREN: CsrAddr = CsrAddr(0x306);
pub const MENVCFG: CsrAddr = CsrAddr(0x30a);
pub const MCOUNTINHIBIT: CsrAddr = CsrAddr(0x320);
pub const MSCRATCH: CsrAddr = CsrAddr(0x340);
pub const MEPC: CsrAddr = CsrAddr(0x341);
pub const MCAUSE: CsrAddr = CsrAddr(0x342);
pub const MTVAL: CsrAddr = CsrAddr(0x343);
pub const MIP: CsrAddr = CsrAddr(0x344);
pub const MTINST: CsrAddr = CsrAddr(0x34a);
pub const MTVAL2: CsrAddr = CsrAddr(0x34b);
pub const MISELECT: CsrAddr = CsrAddr(0x350);
pub const MIREG: CsrAddr = CsrAddr(0x351);
pub const MTOPEI: CsrAddr = CsrAddr(0x35c);
pub const SCONTEXT: CsrAddr = CsrAddr(0x5a8);
pub const TSELECT: CsrAddr = CsrAddr(0x7a0);
pub const TDATA1: CsrAddr = CsrAddr(0x7a1);
pub const TDATA2: CsrAddr = CsrAddr(0x7a2);
pub const TDATA3: CsrAddr = CsrAddr(0x7a3);
pub const TINFO: CsrAddr = CsrAddr(0x7a4);
pub const MSCONTEXT: CsrAddr = CsrAddr(0x7aa);
pub const MCONTEXT: CsrAddr = CsrAddr(0x7a8);
pub const DCSR: CsrAddr = CsrAddr(0x7b0);
pub const DPC: CsrAddr = CsrAddr(0x7b1);
pub const DSCRATCH0: CsrAddr = CsrAddr(0x7b2);
pub const DSCRATCH1: CsrAddr = CsrAddr(0x7b3);
pub const HSTATUS: CsrAddr = CsrAddr(0x600);
pub const HEDELEG: CsrAddr = CsrAddr(0x602);
pub const HIDELEG: CsrAddr = CsrAddr(0x603);
pub const HIE: CsrAddr = CsrAddr(0x604);
pub const HTIMEDELTA: CsrAddr = CsrAddr(0x605);
pub const HCOUNTEREN: CsrAddr = CsrAddr(0x606);
pub const HGEIE: CsrAddr = CsrAddr(0x607);
pub const HVIEN: CsrAddr = CsrAddr(0x608);
pub const HVICTL: CsrAddr = CsrAddr(0x609);
pub const HENVCFG: CsrAddr = CsrAddr(0x60a);
pub const HTVAL: CsrAddr = CsrAddr(0x643);
pub const HIP: CsrAddr = CsrAddr(0x644);
pub const HVIP: CsrAddr = CsrAddr(0x645);
pub const HVIPRIO1: CsrAddr = CsrAddr(0x646);
pub const HVIPRIO2: CsrAddr = CsrAddr(0x647);
pub const HTINST: CsrAddr = CsrAddr(0x64a);
pub const HGATP: CsrAddr = CsrAddr(0x680);
pub const PMPCFG0: CsrAddr = CsrAddr(0x3a0);
pub const PMPCFG2: CsrAddr = CsrAddr(0x3a2);
pub const PMPADDR0: CsrAddr = CsrAddr(0x3b0);
pub const MCYCLE: CsrAddr = CsrAddr(0xb00);
pub const MINSTRET: CsrAddr = CsrAddr(0xb02);
pub const MHPMCOUNTER3: CsrAddr = CsrAddr(0xb03);
pub const MHPMEVENT3: CsrAddr = CsrAddr(0x323);
pub const CYCLE: CsrAddr = CsrAddr(0xc00);
pub const TIME: CsrAddr = CsrAddr(0xc01);
pub const INSTRET: CsrAddr = CsrAddr(0xc02);
pub const HPMCOUNTER3: CsrAddr = CsrAddr(0xc03);
pub const HGEIP: CsrAddr = CsrAddr(0xe12);
pub const STOPI: CsrAddr = CsrAddr(0xdb0);
pub const VSTOPI: CsrAddr = CsrAddr(0xeb0);
pub const MTOPI: CsrAddr = CsrAddr(0xfb0);
pub const MHARTID: CsrAddr = CsrAddr(0xf14);
pub const MVENDORID: CsrAddr = CsrAddr(0xf11);
pub const MARCHID: CsrAddr = CsrAddr(0xf12);
pub const MIMPID: CsrAddr = CsrAddr(0xf13);

/// PMP address CSR for entry 0..16.
pub const fn pmpaddr(index: u16) -> CsrAddr {
    CsrAddr(0x3b0 + index)
}

/// Implemented CSRs, sorted by address. PMP address CSRs are appended by `lookup`.
pub const CSRS: &[CsrSpec] = &[
    CsrSpec {
        addr: 0x001,
        name: "fflags",
        min_priv: Privilege::User,
        read_only: false,
    },
    CsrSpec {
        addr: 0x002,
        name: "frm",
        min_priv: Privilege::User,
        read_only: false,
    },
    CsrSpec {
        addr: 0x003,
        name: "fcsr",
        min_priv: Privilege::User,
        read_only: false,
    },
    CsrSpec {
        addr: 0x100,
        name: "sstatus",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x104,
        name: "sie",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x105,
        name: "stvec",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x106,
        name: "scounteren",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x10a,
        name: "senvcfg",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x140,
        name: "sscratch",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x141,
        name: "sepc",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x142,
        name: "scause",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x143,
        name: "stval",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x144,
        name: "sip",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x180,
        name: "satp",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x300,
        name: "mstatus",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x301,
        name: "misa",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x302,
        name: "medeleg",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x303,
        name: "mideleg",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x304,
        name: "mie",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x305,
        name: "mtvec",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x306,
        name: "mcounteren",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x30a,
        name: "menvcfg",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x320,
        name: "mcountinhibit",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x340,
        name: "mscratch",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x341,
        name: "mepc",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x342,
        name: "mcause",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x343,
        name: "mtval",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x344,
        name: "mip",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x3a0,
        name: "pmpcfg0",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x3a2,
        name: "pmpcfg2",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0xb00,
        name: "mcycle",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0xb02,
        name: "minstret",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0xf11,
        name: "mvendorid",
        min_priv: Privilege::Machine,
        read_only: true,
    },
    CsrSpec {
        addr: 0xf12,
        name: "marchid",
        min_priv: Privilege::Machine,
        read_only: true,
    },
    CsrSpec {
        addr: 0xf13,
        name: "mimpid",
        min_priv: Privilege::Machine,
        read_only: true,
    },
    CsrSpec {
        addr: 0xf14,
        name: "mhartid",
        min_priv: Privilege::Machine,
        read_only: true,
    },
];

const PMPADDR_NAMES: [&str; 16] = [
    "pmpaddr0",
    "pmpaddr1",
    "pmpaddr2",
    "pmpaddr3",
    "pmpaddr4",
    "pmpaddr5",
    "pmpaddr6",
    "pmpaddr7",
    "pmpaddr8",
    "pmpaddr9",
    "pmpaddr10",
    "pmpaddr11",
    "pmpaddr12",
    "pmpaddr13",
    "pmpaddr14",
    "pmpaddr15",
];

const PMPADDR_SPECS: [CsrSpec; 16] = [
    CsrSpec {
        addr: 0x3b0,
        name: PMPADDR_NAMES[0],
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x3b1,
        name: PMPADDR_NAMES[1],
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x3b2,
        name: PMPADDR_NAMES[2],
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x3b3,
        name: PMPADDR_NAMES[3],
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x3b4,
        name: PMPADDR_NAMES[4],
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x3b5,
        name: PMPADDR_NAMES[5],
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x3b6,
        name: PMPADDR_NAMES[6],
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x3b7,
        name: PMPADDR_NAMES[7],
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x3b8,
        name: PMPADDR_NAMES[8],
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x3b9,
        name: PMPADDR_NAMES[9],
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x3ba,
        name: PMPADDR_NAMES[10],
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x3bb,
        name: PMPADDR_NAMES[11],
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x3bc,
        name: PMPADDR_NAMES[12],
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x3bd,
        name: PMPADDR_NAMES[13],
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x3be,
        name: PMPADDR_NAMES[14],
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x3bf,
        name: PMPADDR_NAMES[15],
        min_priv: Privilege::Machine,
        read_only: false,
    },
];

pub fn lookup(addr: CsrAddr) -> Option<&'static CsrSpec> {
    if let Some(spec) = CSRS.iter().find(|s| s.addr == addr.bits()) {
        return Some(spec);
    }
    let bits = addr.bits();
    if (0x3b0..=0x3bf).contains(&bits) {
        return Some(&PMPADDR_SPECS[(bits - 0x3b0) as usize]);
    }
    None
}

const ZICNTR_NAMES: [&str; 3] = ["cycle", "time", "instret"];

const fn build_specs<const N: usize>(
    base: u16,
    names: [&'static str; N],
    min_priv: Privilege,
    read_only: bool,
) -> [CsrSpec; N] {
    let mut out = [CsrSpec {
        addr: base,
        name: "",
        min_priv,
        read_only,
    }; N];
    let mut i = 0;
    while i < N {
        out[i] = CsrSpec {
            addr: base + i as u16,
            name: names[i],
            min_priv,
            read_only,
        };
        i += 1;
    }
    out
}

static ZICNTR_SPECS: [CsrSpec; 3] = build_specs(0xc00, ZICNTR_NAMES, Privilege::User, true);

const HPMCOUNTER_NAMES: [&str; 16] = [
    "hpmcounter3",
    "hpmcounter4",
    "hpmcounter5",
    "hpmcounter6",
    "hpmcounter7",
    "hpmcounter8",
    "hpmcounter9",
    "hpmcounter10",
    "hpmcounter11",
    "hpmcounter12",
    "hpmcounter13",
    "hpmcounter14",
    "hpmcounter15",
    "hpmcounter16",
    "hpmcounter17",
    "hpmcounter18",
];
const MHPMCOUNTER_NAMES: [&str; 16] = [
    "mhpmcounter3",
    "mhpmcounter4",
    "mhpmcounter5",
    "mhpmcounter6",
    "mhpmcounter7",
    "mhpmcounter8",
    "mhpmcounter9",
    "mhpmcounter10",
    "mhpmcounter11",
    "mhpmcounter12",
    "mhpmcounter13",
    "mhpmcounter14",
    "mhpmcounter15",
    "mhpmcounter16",
    "mhpmcounter17",
    "mhpmcounter18",
];
const MHPMEVENT_NAMES: [&str; 29] = [
    "mhpmevent3",
    "mhpmevent4",
    "mhpmevent5",
    "mhpmevent6",
    "mhpmevent7",
    "mhpmevent8",
    "mhpmevent9",
    "mhpmevent10",
    "mhpmevent11",
    "mhpmevent12",
    "mhpmevent13",
    "mhpmevent14",
    "mhpmevent15",
    "mhpmevent16",
    "mhpmevent17",
    "mhpmevent18",
    "mhpmevent19",
    "mhpmevent20",
    "mhpmevent21",
    "mhpmevent22",
    "mhpmevent23",
    "mhpmevent24",
    "mhpmevent25",
    "mhpmevent26",
    "mhpmevent27",
    "mhpmevent28",
    "mhpmevent29",
    "mhpmevent30",
    "mhpmevent31",
];

static HPMCOUNTER_SPECS: [CsrSpec; 16] =
    build_specs(0xc03, HPMCOUNTER_NAMES, Privilege::User, true);
static MHPMCOUNTER_SPECS: [CsrSpec; 16] =
    build_specs(0xb03, MHPMCOUNTER_NAMES, Privilege::Machine, false);
static MHPMEVENT_SPECS: [CsrSpec; 29] =
    build_specs(0x323, MHPMEVENT_NAMES, Privilege::Machine, false);
static STIMECMP_SPEC: CsrSpec = CsrSpec {
    addr: 0x14d,
    name: "stimecmp",
    min_priv: Privilege::Supervisor,
    read_only: false,
};

static SISELECT_SPEC: CsrSpec = CsrSpec {
    addr: 0x150,
    name: "siselect",
    min_priv: Privilege::Supervisor,
    read_only: false,
};
static SIREG_SPEC: CsrSpec = CsrSpec {
    addr: 0x151,
    name: "sireg",
    min_priv: Privilege::Supervisor,
    read_only: false,
};
static STOPEI_SPEC: CsrSpec = CsrSpec {
    addr: 0x15c,
    name: "stopei",
    min_priv: Privilege::Supervisor,
    read_only: false,
};
static MISELECT_SPEC: CsrSpec = CsrSpec {
    addr: 0x350,
    name: "miselect",
    min_priv: Privilege::Machine,
    read_only: false,
};
static MIREG_SPEC: CsrSpec = CsrSpec {
    addr: 0x351,
    name: "mireg",
    min_priv: Privilege::Machine,
    read_only: false,
};
static MTOPEI_SPEC: CsrSpec = CsrSpec {
    addr: 0x35c,
    name: "mtopei",
    min_priv: Privilege::Machine,
    read_only: false,
};
// MTOPI (0xfb0) and STOPI (0xdb0) encode bits[11:10]=3, so QEMU `riscv_csrrw_check` treats
// them as read-only (writes raise an illegal instruction); their csr_ops entries only read.
static STOPI_SPEC: CsrSpec = CsrSpec {
    addr: 0xdb0,
    name: "stopi",
    min_priv: Privilege::Supervisor,
    read_only: true,
};
static MTOPI_SPEC: CsrSpec = CsrSpec {
    addr: 0xfb0,
    name: "mtopi",
    min_priv: Privilege::Machine,
    read_only: true,
};
// Debug Spec v1.0 Sdtrig/Sdext subset (ADR 0052): 8 triggers with tselect/tdata1-3/
// tinfo; mcontext/scontext/mscontext context filters; dcsr/dpc/dscratch0-1. The
// frozen table stays closed; only the appended Sdtrig/Sdext bits expose these CSRs.
static SCONTEXT_SPEC: CsrSpec = CsrSpec {
    addr: 0x5a8,
    name: "scontext",
    min_priv: Privilege::Supervisor,
    read_only: false,
};
static TSELECT_SPEC: CsrSpec = CsrSpec {
    addr: 0x7a0,
    name: "tselect",
    min_priv: Privilege::Machine,
    read_only: false,
};
static TDATA1_SPEC: CsrSpec = CsrSpec {
    addr: 0x7a1,
    name: "tdata1",
    min_priv: Privilege::Machine,
    read_only: false,
};
static TDATA2_SPEC: CsrSpec = CsrSpec {
    addr: 0x7a2,
    name: "tdata2",
    min_priv: Privilege::Machine,
    read_only: false,
};
static TDATA3_SPEC: CsrSpec = CsrSpec {
    addr: 0x7a3,
    name: "tdata3",
    min_priv: Privilege::Machine,
    read_only: false,
};
static TINFO_SPEC: CsrSpec = CsrSpec {
    addr: 0x7a4,
    name: "tinfo",
    min_priv: Privilege::Machine,
    read_only: false,
};
static MCONTEXT_SPEC: CsrSpec = CsrSpec {
    addr: 0x7a8,
    name: "mcontext",
    min_priv: Privilege::Machine,
    read_only: false,
};
static MSCONTEXT_SPEC: CsrSpec = CsrSpec {
    addr: 0x7aa,
    name: "mscontext",
    min_priv: Privilege::Supervisor,
    read_only: false,
};
static DCSR_SPEC: CsrSpec = CsrSpec {
    addr: 0x7b0,
    name: "dcsr",
    min_priv: Privilege::Machine,
    read_only: false,
};
static DPC_SPEC: CsrSpec = CsrSpec {
    addr: 0x7b1,
    name: "dpc",
    min_priv: Privilege::Machine,
    read_only: false,
};
static DSCRATCH0_SPEC: CsrSpec = CsrSpec {
    addr: 0x7b2,
    name: "dscratch0",
    min_priv: Privilege::Machine,
    read_only: false,
};
static DSCRATCH1_SPEC: CsrSpec = CsrSpec {
    addr: 0x7b3,
    name: "dscratch1",
    min_priv: Privilege::Machine,
    read_only: false,
};
// AIA x H CSRs (ADR 0021). QEMU gates hvien/hvictl/hviprio1-2/vstopei/vstopi on
// `aia_hmode` (Ssaia + H) and vsiselect/vsireg on `csrind_or_aia_hmode` (Smaia or
// Ssaia + H). VSTOPI (0xeb0) has bits[11:10]=3, so QEMU treats it as read-only.
static VSISELECT_SPEC: CsrSpec = CsrSpec {
    addr: 0x250,
    name: "vsiselect",
    min_priv: Privilege::Supervisor,
    read_only: false,
};
static VSIREG_SPEC: CsrSpec = CsrSpec {
    addr: 0x251,
    name: "vsireg",
    min_priv: Privilege::Supervisor,
    read_only: false,
};
static VSTOPEI_SPEC: CsrSpec = CsrSpec {
    addr: 0x25c,
    name: "vstopei",
    min_priv: Privilege::Supervisor,
    read_only: false,
};
static HVIEN_SPEC: CsrSpec = CsrSpec {
    addr: 0x608,
    name: "hvien",
    min_priv: Privilege::Supervisor,
    read_only: false,
};
static HVICTL_SPEC: CsrSpec = CsrSpec {
    addr: 0x609,
    name: "hvictl",
    min_priv: Privilege::Supervisor,
    read_only: false,
};
static HVIPRIO1_SPEC: CsrSpec = CsrSpec {
    addr: 0x646,
    name: "hviprio1",
    min_priv: Privilege::Supervisor,
    read_only: false,
};
static HVIPRIO2_SPEC: CsrSpec = CsrSpec {
    addr: 0x647,
    name: "hviprio2",
    min_priv: Privilege::Supervisor,
    read_only: false,
};
static VSTOPI_SPEC: CsrSpec = CsrSpec {
    addr: 0xeb0,
    name: "vstopi",
    min_priv: Privilege::Supervisor,
    read_only: true,
};

/// Hypervisor-extension CSRs (ADR 0020). VS/HS CSRs are Supervisor-level; the M-mode
/// trap-information CSRs (mtval2/mtinst) are Machine-level. The effective-privilege check
/// (H mode raises S to HS) lives in the core.
static H_SPECS: &[CsrSpec] = &[
    CsrSpec {
        addr: 0x200,
        name: "vsstatus",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x204,
        name: "vsie",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x205,
        name: "vstvec",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x240,
        name: "vsscratch",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x241,
        name: "vsepc",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x242,
        name: "vscause",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x243,
        name: "vstval",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x244,
        name: "vsip",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x24d,
        name: "vstimecmp",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x280,
        name: "vsatp",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x600,
        name: "hstatus",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x602,
        name: "hedeleg",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x603,
        name: "hideleg",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x604,
        name: "hie",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x605,
        name: "htimedelta",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x606,
        name: "hcounteren",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x607,
        name: "hgeie",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x60a,
        name: "henvcfg",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x643,
        name: "htval",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x644,
        name: "hip",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x645,
        name: "hvip",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x64a,
        name: "htinst",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0x680,
        name: "hgatp",
        min_priv: Privilege::Supervisor,
        read_only: false,
    },
    CsrSpec {
        addr: 0xe12,
        name: "hgeip",
        min_priv: Privilege::Supervisor,
        read_only: true,
    },
    // M-mode hypervisor trap-information CSRs (QEMU dbltrp_hmode/hmode: H only).
    CsrSpec {
        addr: 0x34a,
        name: "mtinst",
        min_priv: Privilege::Machine,
        read_only: false,
    },
    CsrSpec {
        addr: 0x34b,
        name: "mtval2",
        min_priv: Privilege::Machine,
        read_only: false,
    },
];

// Vector CSRs (ADR 0025): user-level; vl/vtype/vlenb are read-only. Read/write legality
// also requires mstatus.VS != Off, which is enforced in the hart CSR layer.
static VSTART_SPEC: CsrSpec = CsrSpec {
    addr: 0x008,
    name: "vstart",
    min_priv: Privilege::User,
    read_only: false,
};
static VXSAT_SPEC: CsrSpec = CsrSpec {
    addr: 0x009,
    name: "vxsat",
    min_priv: Privilege::User,
    read_only: false,
};
static VXRM_SPEC: CsrSpec = CsrSpec {
    addr: 0x00a,
    name: "vxrm",
    min_priv: Privilege::User,
    read_only: false,
};
static VCSR_SPEC: CsrSpec = CsrSpec {
    addr: 0x00f,
    name: "vcsr",
    min_priv: Privilege::User,
    read_only: false,
};
static VL_SPEC: CsrSpec = CsrSpec {
    addr: 0xc20,
    name: "vl",
    min_priv: Privilege::User,
    read_only: true,
};
static VTYPE_SPEC: CsrSpec = CsrSpec {
    addr: 0xc21,
    name: "vtype",
    min_priv: Privilege::User,
    read_only: true,
};
static VLENB_SPEC: CsrSpec = CsrSpec {
    addr: 0xc22,
    name: "vlenb",
    min_priv: Privilege::User,
    read_only: true,
};

/// Profile-aware CSR lookup (ADR 0015). The frozen table (`lookup`) is the base profile
/// view; extensions add their CSRs only when enabled by `profile`:
///
/// - `Zicntr`: `cycle`/`time`/`instret` (0xc00..0xc02).
/// - `Zihpm`: `hpmcounter3..18` (0xc03..0xc12), `mhpmcounter3..18` (0xb03..0xb12) and
///   `mhpmevent3..31` (0x323..0x33f). Counter indices 19..31 stay unimplemented
///   (`pmu_avail_ctrs` covers counters 3..18), matching the QEMU 11.1.3 `ctr`/`mctr`
///   predicates; `mhpmevent19..31` remain plain storage CSRs as probed from QEMU.
/// - `Sstc`: `stimecmp` (0x14d).
/// - `Smaia`: `miselect`/`mireg`/`mtopei` (0x350/0x351/0x35c) and `mtopi` (0xfb0).
/// - `Ssaia`: `siselect`/`sireg`/`stopei` (0x150/0x151/0x15c) and `stopi` (0xdb0).
/// - `Zve64x`: `vstart`/`vxsat`/`vxrm`/`vcsr` (0x008/0x009/0x00a/0x00f) and read-only
///   `vl`/`vtype`/`vlenb` (0xc20/0xc21/0xc22).
/// - `H` + `Ssaia`: `hvien`/`hvictl`/`hviprio1`/`hviprio2`/`vstopei`/`vstopi`
///   (0x608/0x609/0x646/0x647/0x25c/0xeb0); `H` + (`Smaia` or `Ssaia`):
///   `vsiselect`/`vsireg` (0x250/0x251). The `hypervisor` profile has no AIA, so these are absent
///   there (ADR 0021).
// AME (Ztt) v0.6 opt-in pilot CSRs (ADR 0069): provisional user-custom addresses as
// pinned by QEMU `ame-0.6` (0x800/0x810-0x812/0xcc0-0xcc3). Metadata read-only flags
// follow the spec field semantics (amenlen/ameudsz/ameown read-only; the rest writable).
static AMESTATUS_SPEC: CsrSpec = CsrSpec {
    addr: 0x800,
    name: "amestatus",
    min_priv: Privilege::User,
    read_only: false,
};
static AMESTYPE_SPEC: CsrSpec = CsrSpec {
    addr: 0x810,
    name: "amestype",
    min_priv: Privilege::User,
    read_only: false,
};
static AMEFFLAGS_SPEC: CsrSpec = CsrSpec {
    addr: 0x811,
    name: "amefflags",
    min_priv: Privilege::User,
    read_only: false,
};
static AMEXSAT_SPEC: CsrSpec = CsrSpec {
    addr: 0x812,
    name: "amexsat",
    min_priv: Privilege::User,
    read_only: false,
};
static AMENLEN_SPEC: CsrSpec = CsrSpec {
    addr: 0xcc0,
    name: "amenlen",
    min_priv: Privilege::User,
    read_only: true,
};
static AMEUDSZ_SPEC: CsrSpec = CsrSpec {
    addr: 0xcc1,
    name: "ameudsz",
    min_priv: Privilege::User,
    read_only: true,
};
static AMEOWN_SPEC: CsrSpec = CsrSpec {
    addr: 0xcc3,
    name: "ameown",
    min_priv: Privilege::User,
    read_only: true,
};

pub fn lookup_profile(addr: CsrAddr, profile: Profile) -> Option<&'static CsrSpec> {
    if let Some(spec) = lookup(addr) {
        return Some(spec);
    }
    let bits = addr.bits();
    if profile.contains(Extension::Zve64x) {
        match bits {
            0x008 => return Some(&VSTART_SPEC),
            0x009 => return Some(&VXSAT_SPEC),
            0x00a => return Some(&VXRM_SPEC),
            0x00f => return Some(&VCSR_SPEC),
            0xc20 => return Some(&VL_SPEC),
            0xc21 => return Some(&VTYPE_SPEC),
            0xc22 => return Some(&VLENB_SPEC),
            _ => {}
        }
    }
    if profile.contains(Extension::Zicntr) && (0xc00..=0xc02).contains(&bits) {
        return Some(&ZICNTR_SPECS[(bits - 0xc00) as usize]);
    }
    if profile.contains(Extension::Zihpm) {
        if (0xc03..=0xc12).contains(&bits) {
            return Some(&HPMCOUNTER_SPECS[(bits - 0xc03) as usize]);
        }
        if (0xb03..=0xb12).contains(&bits) {
            return Some(&MHPMCOUNTER_SPECS[(bits - 0xb03) as usize]);
        }
        if (0x323..=0x33f).contains(&bits) {
            return Some(&MHPMEVENT_SPECS[(bits - 0x323) as usize]);
        }
    }
    if profile.contains(Extension::Sstc) && bits == STIMECMP.bits() {
        return Some(&STIMECMP_SPEC);
    }
    if profile.contains(Extension::Smaia) {
        match bits {
            0x350 => return Some(&MISELECT_SPEC),
            0x351 => return Some(&MIREG_SPEC),
            0x35c => return Some(&MTOPEI_SPEC),
            0xfb0 => return Some(&MTOPI_SPEC),
            _ => {}
        }
    }
    if profile.contains(Extension::Ssaia) {
        match bits {
            0x150 => return Some(&SISELECT_SPEC),
            0x151 => return Some(&SIREG_SPEC),
            0x15c => return Some(&STOPEI_SPEC),
            0xdb0 => return Some(&STOPI_SPEC),
            _ => {}
        }
    }
    if profile.contains(Extension::H) && profile.contains(Extension::Ssaia) {
        match bits {
            0x608 => return Some(&HVIEN_SPEC),
            0x609 => return Some(&HVICTL_SPEC),
            0x646 => return Some(&HVIPRIO1_SPEC),
            0x647 => return Some(&HVIPRIO2_SPEC),
            0x25c => return Some(&VSTOPEI_SPEC),
            0xeb0 => return Some(&VSTOPI_SPEC),
            _ => {}
        }
    }
    if profile.contains(Extension::H)
        && (profile.contains(Extension::Smaia) || profile.contains(Extension::Ssaia))
    {
        match bits {
            0x250 => return Some(&VSISELECT_SPEC),
            0x251 => return Some(&VSIREG_SPEC),
            _ => {}
        }
    }
    if profile.contains(Extension::Sdtrig) {
        match bits {
            0x5a8 => return Some(&SCONTEXT_SPEC),
            0x7a0 => return Some(&TSELECT_SPEC),
            0x7a1 => return Some(&TDATA1_SPEC),
            0x7a2 => return Some(&TDATA2_SPEC),
            0x7a3 => return Some(&TDATA3_SPEC),
            0x7a4 => return Some(&TINFO_SPEC),
            0x7a8 => return Some(&MCONTEXT_SPEC),
            0x7aa => return Some(&MSCONTEXT_SPEC),
            _ => {}
        }
    }
    if profile.contains(Extension::Sdext) {
        match bits {
            0x7b0 => return Some(&DCSR_SPEC),
            0x7b1 => return Some(&DPC_SPEC),
            0x7b2 => return Some(&DSCRATCH0_SPEC),
            0x7b3 => return Some(&DSCRATCH1_SPEC),
            _ => {}
        }
    }
    if profile.contains(Extension::Ame) {
        match bits {
            0x800 => return Some(&AMESTATUS_SPEC),
            0x810 => return Some(&AMESTYPE_SPEC),
            0x811 => return Some(&AMEFFLAGS_SPEC),
            0x812 => return Some(&AMEXSAT_SPEC),
            0xcc0 => return Some(&AMENLEN_SPEC),
            0xcc1 => return Some(&AMEUDSZ_SPEC),
            0xcc3 => return Some(&AMEOWN_SPEC),
            _ => {}
        }
    }
    if profile.contains(Extension::H) {
        if bits == VSTIMECMP.bits() {
            // vstimecmp exists only with the Sstc predicate (it is an Sstc CSR).
            return profile
                .contains(Extension::Sstc)
                .then(|| H_SPECS.iter().find(|s| s.addr == bits))
                .flatten();
        }
        return H_SPECS.iter().find(|s| s.addr == bits);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ame_csrs_are_gated_by_ame_profile() {
        let ame = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_ame();
        let base = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        for bits in [0x800u16, 0x810, 0x811, 0x812, 0xcc0, 0xcc1, 0xcc3] {
            let addr = CsrAddr(bits);
            assert!(lookup(addr).is_none(), "frozen view stays closed: {addr:?}");
            assert!(lookup_profile(addr, base).is_none());
            assert!(lookup_profile(addr, ame).is_some());
        }
        let names = [
            (0x800, "amestatus", false),
            (0x810, "amestype", false),
            (0x811, "amefflags", false),
            (0x812, "amexsat", false),
            (0xcc0, "amenlen", true),
            (0xcc1, "ameudsz", true),
            (0xcc3, "ameown", true),
        ];
        for (bits, name, read_only) in names {
            let spec = lookup_profile(CsrAddr(bits), ame).unwrap();
            assert_eq!(spec.name, name);
            assert_eq!(spec.min_priv, Privilege::User);
            assert_eq!(spec.read_only, read_only);
        }
    }

    #[test]
    fn vector_csrs_are_gated_by_zve64x() {
        let rvv = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x();
        let svadu = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu();
        let addrs = [0x008u16, 0x009, 0x00a, 0x00f, 0xc20, 0xc21, 0xc22];
        for bits in addrs {
            let addr = CsrAddr(bits);
            assert!(
                lookup(addr).is_none(),
                "frozen view must stay closed: {addr:?}"
            );
            assert!(lookup_profile(addr, svadu).is_none());
            assert!(lookup_profile(addr, rvv).is_some());
        }
        let names = [
            (0x008, "vstart"),
            (0x009, "vxsat"),
            (0x00a, "vxrm"),
            (0x00f, "vcsr"),
            (0xc20, "vl"),
            (0xc21, "vtype"),
            (0xc22, "vlenb"),
        ];
        for (bits, name) in names {
            let spec = lookup_profile(CsrAddr(bits), rvv).unwrap();
            assert_eq!(spec.name, name);
            assert_eq!(spec.min_priv, Privilege::User);
            assert_eq!(spec.read_only, matches!(bits, 0xc20..=0xc22));
        }
    }

    #[test]
    fn lookup_finds_known_and_rejects_unknown() {
        assert_eq!(lookup(MSCRATCH).map(|s| s.name), Some("mscratch"));
        assert_eq!(lookup(SSTATUS).map(|s| s.name), Some("sstatus"));
        assert_eq!(lookup(SENVCFG).map(|s| s.name), Some("senvcfg"));
        assert_eq!(lookup(SENVCFG).unwrap().min_priv, Privilege::Supervisor);
        assert!(!lookup(SENVCFG).unwrap().read_only);
        assert_eq!(lookup(PMPADDR0).map(|s| s.name), Some("pmpaddr0"));
        assert_eq!(lookup(pmpaddr(15)).map(|s| s.name), Some("pmpaddr15"));
        assert_eq!(lookup(SATP).map(|s| s.name), Some("satp"));
        assert_eq!(lookup(CsrAddr(0x7ff)), None);
        assert_eq!(lookup(CsrAddr(0x680)), None);
    }

    #[test]
    fn readonly_metadata_is_explicit() {
        assert!(lookup(MHARTID).unwrap().read_only);
        assert!(!lookup(MSCRATCH).unwrap().read_only);
        assert_eq!(lookup(MSTATUS).unwrap().min_priv, Privilege::Machine);
        assert_eq!(lookup(SSTATUS).unwrap().min_priv, Privilege::Supervisor);
        assert_eq!(lookup(SATP).unwrap().min_priv, Privilege::Supervisor);
        assert_eq!(lookup(PMPADDR0).unwrap().min_priv, Privilege::Machine);
    }

    #[test]
    fn zicntr_off_means_unprivileged_counters_are_not_implemented() {
        // The frozen base oracle has zicntr=false; M-mode mcycle/minstret remain.
        assert!(lookup(CsrAddr(0xc00)).is_none());
        assert!(lookup(CsrAddr(0xc01)).is_none());
        assert!(lookup(CsrAddr(0xc02)).is_none());
        assert!(lookup(MCYCLE).is_some());
        assert!(lookup(MINSTRET).is_some());
        assert!(lookup(MCOUNTEREN).is_some());
        assert!(lookup(SCOUNTEREN).is_some());
    }

    #[test]
    fn profile_lookup_adds_sstc_csrs_only_for_sstc() {
        let frozen = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        let sstc = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm();
        // Frozen view is unchanged even through lookup_profile.
        for addr in [
            CYCLE,
            TIME,
            INSTRET,
            STIMECMP,
            HPMCOUNTER3,
            MHPMCOUNTER3,
            MHPMEVENT3,
        ] {
            assert!(lookup_profile(addr, frozen).is_none(), "{addr:?}");
            assert_eq!(lookup(addr), None);
        }
        assert_eq!(lookup_profile(CYCLE, sstc).map(|s| s.name), Some("cycle"));
        assert_eq!(lookup_profile(TIME, sstc).map(|s| s.name), Some("time"));
        assert_eq!(
            lookup_profile(INSTRET, sstc).map(|s| s.name),
            Some("instret")
        );
        assert!(lookup_profile(CYCLE, sstc).unwrap().read_only);
        assert_eq!(
            lookup_profile(TIME, sstc).unwrap().min_priv,
            Privilege::User
        );
        assert_eq!(
            lookup_profile(STIMECMP, sstc).map(|s| s.name),
            Some("stimecmp")
        );
        assert_eq!(
            lookup_profile(HPMCOUNTER3, sstc).map(|s| s.name),
            Some("hpmcounter3")
        );
        assert_eq!(
            lookup_profile(CsrAddr(0xc12), sstc).map(|s| s.name),
            Some("hpmcounter18")
        );
        assert!(lookup_profile(CsrAddr(0xc13), sstc).is_none());
        assert_eq!(
            lookup_profile(MHPMCOUNTER3, sstc).map(|s| s.name),
            Some("mhpmcounter3")
        );
        assert_eq!(
            lookup_profile(CsrAddr(0xb12), sstc).map(|s| s.name),
            Some("mhpmcounter18")
        );
        assert!(lookup_profile(CsrAddr(0xb13), sstc).is_none());
        assert_eq!(
            lookup_profile(MHPMEVENT3, sstc).map(|s| s.name),
            Some("mhpmevent3")
        );
        assert_eq!(
            lookup_profile(CsrAddr(0x33f), sstc).map(|s| s.name),
            Some("mhpmevent31")
        );
        assert!(lookup_profile(CsrAddr(0x340), sstc).map(|s| s.name) == Some("mscratch"));
        assert_eq!(lookup(MSCRATCH).map(|s| s.name), Some("mscratch"));
    }

    #[test]
    fn aia_csrs_exist_only_with_smaia_ssaia() {
        let aia =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia();
        let svadu = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu();
        for addr in [
            MISELECT, MIREG, MTOPEI, MTOPI, SISELECT, SIREG, STOPEI, STOPI,
        ] {
            assert!(
                lookup(addr).is_none(),
                "frozen lookup must stay closed: {addr:?}"
            );
            assert!(
                lookup_profile(addr, svadu).is_none(),
                "svadu must not gain: {addr:?}"
            );
            assert!(
                lookup_profile(addr, aia).is_some(),
                "aia must expose: {addr:?}"
            );
        }
        assert_eq!(lookup_profile(MISELECT, aia).unwrap().name, "miselect");
        assert_eq!(lookup_profile(MIREG, aia).unwrap().name, "mireg");
        assert_eq!(lookup_profile(MTOPEI, aia).unwrap().name, "mtopei");
        assert_eq!(lookup_profile(MTOPI, aia).unwrap().name, "mtopi");
        assert_eq!(lookup_profile(SISELECT, aia).unwrap().name, "siselect");
        assert_eq!(lookup_profile(SIREG, aia).unwrap().name, "sireg");
        assert_eq!(lookup_profile(STOPEI, aia).unwrap().name, "stopei");
        assert_eq!(lookup_profile(STOPI, aia).unwrap().name, "stopi");
        assert_eq!(
            lookup_profile(MISELECT, aia).unwrap().min_priv,
            Privilege::Machine
        );
        assert_eq!(
            lookup_profile(SISELECT, aia).unwrap().min_priv,
            Privilege::Supervisor
        );
        // Bits[11:10]=3 is QEMU's read-only encoding for the topi CSRs; the *ei peers
        // encode bits[11:10]=0 and stay writable.
        assert!(lookup_profile(MTOPI, aia).unwrap().read_only);
        assert!(lookup_profile(STOPI, aia).unwrap().read_only);
        assert!(!lookup_profile(MTOPEI, aia).unwrap().read_only);
        assert!(!lookup_profile(STOPEI, aia).unwrap().read_only);
    }

    #[test]
    fn h_csrs_exist_only_with_h() {
        let h = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_h();
        let aia =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia();
        let svadu = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu();
        let h_addrs = [
            VSSTATUS, VSIE, VSTVEC, VSSCRATCH, VSEPC, VSCAUSE, VSTVAL, VSIP, VSTIMECMP, VSATP,
            HSTATUS, HEDELEG, HIDELEG, HIE, HTIMEDELTA, HCOUNTEREN, HGEIE, HENVCFG, HTVAL, HIP,
            HVIP, HTINST, HGATP, HGEIP, MTVAL2, MTINST,
        ];
        for addr in h_addrs {
            assert!(
                lookup(addr).is_none(),
                "frozen lookup must stay closed: {addr:?}"
            );
            assert!(
                lookup_profile(addr, svadu).is_none(),
                "svadu must not gain: {addr:?}"
            );
            assert!(
                lookup_profile(addr, aia).is_none(),
                "aia must not gain: {addr:?}"
            );
            assert!(lookup_profile(addr, h).is_some(), "h must expose: {addr:?}");
        }
        assert_eq!(lookup_profile(HSTATUS, h).unwrap().name, "hstatus");
        assert_eq!(lookup_profile(HGATP, h).unwrap().name, "hgatp");
        assert_eq!(lookup_profile(VSSTATUS, h).unwrap().name, "vsstatus");
        assert_eq!(lookup_profile(VSTIMECMP, h).unwrap().name, "vstimecmp");
        assert_eq!(lookup_profile(HGEIP, h).unwrap().name, "hgeip");
        assert!(lookup_profile(HGEIP, h).unwrap().read_only);
        assert_eq!(
            lookup_profile(HGATP, h).unwrap().min_priv,
            Privilege::Supervisor
        );
        assert_eq!(
            lookup_profile(VSSTATUS, h).unwrap().min_priv,
            Privilege::Supervisor
        );
        assert_eq!(lookup_profile(HTVAL, h).unwrap().name, "htval");
        assert_eq!(lookup_profile(HTINST, h).unwrap().name, "htinst");
        assert_eq!(lookup_profile(MTVAL2, h).unwrap().name, "mtval2");
        assert_eq!(lookup_profile(MTINST, h).unwrap().name, "mtinst");
    }

    #[test]
    fn hypervisor_aia_csrs_require_h_and_aia() {
        let h = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_h();
        let aia =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia();
        let hypervisor_aia =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia_h();
        let ssaia_addrs = [HVIEN, HVICTL, HVIPRIO1, HVIPRIO2, VSTOPEI, VSTOPI];
        for addr in ssaia_addrs {
            assert!(lookup(addr).is_none(), "frozen lookup closed: {addr:?}");
            assert!(lookup_profile(addr, aia).is_none(), "aia no H: {addr:?}");
            assert!(lookup_profile(addr, h).is_none(), "h no AIA: {addr:?}");
            assert!(
                lookup_profile(addr, hypervisor_aia).is_some(),
                "hypervisor-aia exposes: {addr:?}"
            );
        }
        for addr in [VSISELECT, VSIREG] {
            assert!(lookup_profile(addr, aia).is_none());
            assert!(lookup_profile(addr, h).is_none());
            assert!(lookup_profile(addr, hypervisor_aia).is_some());
        }
        assert_eq!(lookup_profile(HVIEN, hypervisor_aia).unwrap().name, "hvien");
        assert_eq!(
            lookup_profile(HVICTL, hypervisor_aia).unwrap().name,
            "hvictl"
        );
        assert_eq!(
            lookup_profile(HVIPRIO1, hypervisor_aia).unwrap().name,
            "hviprio1"
        );
        assert_eq!(
            lookup_profile(HVIPRIO2, hypervisor_aia).unwrap().name,
            "hviprio2"
        );
        assert_eq!(
            lookup_profile(VSISELECT, hypervisor_aia).unwrap().name,
            "vsiselect"
        );
        assert_eq!(
            lookup_profile(VSIREG, hypervisor_aia).unwrap().name,
            "vsireg"
        );
        assert_eq!(
            lookup_profile(VSTOPEI, hypervisor_aia).unwrap().name,
            "vstopei"
        );
        assert_eq!(
            lookup_profile(VSTOPI, hypervisor_aia).unwrap().name,
            "vstopi"
        );
        assert!(lookup_profile(VSTOPI, hypervisor_aia).unwrap().read_only);
        assert!(!lookup_profile(VSTOPEI, hypervisor_aia).unwrap().read_only);
        assert_eq!(
            lookup_profile(HVIEN, hypervisor_aia).unwrap().min_priv,
            Privilege::Supervisor
        );
        // H + Smaia only exposes vsiselect/vsireg (csrind_or_aia_hmode). Bit 15 is Smaia,
        // bit 17 is H in `Extension::ALL` order.
        let h_smaia = Profile::from_bits((1 << 17) | (1 << 15)).unwrap();
        assert!(lookup_profile(VSISELECT, h_smaia).is_some());
        assert!(lookup_profile(VSIREG, h_smaia).is_some());
        assert!(lookup_profile(HVIEN, h_smaia).is_none());
        assert!(lookup_profile(VSTOPI, h_smaia).is_none());
    }
}
