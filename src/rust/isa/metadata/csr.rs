//! CSR addresses and metadata for the implemented ISA/privilege slice.
//!
//! Numeric addresses are truth. Metadata drives privilege/read-only legality in the core;
//! unknown CSRs are illegal instructions (never a silent zero read).
//!
//! C4 adds S-mode CSRs, `medeleg`, `mcounteren`/`scounteren`, `satp`, and the 16-entry PMP
//! CSRs (pmpcfg0/pmpcfg2 + pmpaddr0..15 on RV64). `cycle`/`time`/`instret` are deliberately
//! absent: the frozen C4/C5 QEMU oracle has `zicntr=false`, so unprivileged counter reads
//! are illegal instructions; M-mode `mcycle`/`minstret` remain (as in QEMU).
//!
//! `mideleg`/`mie`/`mip`/`sip` interrupt delivery is C5-BOOT; `sie`/`sip` exist for the
//! S-mode CSR matrix but read as zero / ignore writes while `mideleg` is absent, matching
//! QEMU's read-only-zero behavior with `mideleg=0`.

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
pub const SSTATUS: CsrAddr = CsrAddr(0x100);
pub const SIE: CsrAddr = CsrAddr(0x104);
pub const STVEC: CsrAddr = CsrAddr(0x105);
pub const SCOUNTEREN: CsrAddr = CsrAddr(0x106);
pub const SSCRATCH: CsrAddr = CsrAddr(0x140);
pub const SEPC: CsrAddr = CsrAddr(0x141);
pub const SCAUSE: CsrAddr = CsrAddr(0x142);
pub const STVAL: CsrAddr = CsrAddr(0x143);
pub const SIP: CsrAddr = CsrAddr(0x144);
pub const SATP: CsrAddr = CsrAddr(0x180);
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
pub const PMPCFG0: CsrAddr = CsrAddr(0x3a0);
pub const PMPCFG2: CsrAddr = CsrAddr(0x3a2);
pub const PMPADDR0: CsrAddr = CsrAddr(0x3b0);
pub const MCYCLE: CsrAddr = CsrAddr(0xb00);
pub const MINSTRET: CsrAddr = CsrAddr(0xb02);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_finds_known_and_rejects_unknown() {
        assert_eq!(lookup(MSCRATCH).map(|s| s.name), Some("mscratch"));
        assert_eq!(lookup(SSTATUS).map(|s| s.name), Some("sstatus"));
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
        // Frozen C4/C5 oracle has zicntr=false; M-mode mcycle/minstret remain.
        assert!(lookup(CsrAddr(0xc00)).is_none());
        assert!(lookup(CsrAddr(0xc01)).is_none());
        assert!(lookup(CsrAddr(0xc02)).is_none());
        assert!(lookup(MCYCLE).is_some());
        assert!(lookup(MINSTRET).is_some());
        assert!(lookup(MCOUNTEREN).is_some());
        assert!(lookup(SCOUNTEREN).is_some());
    }
}
