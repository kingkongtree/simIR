// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Deterministic text rendering helpers for typed trace fields.
//!
//! These helpers are presentation only: their output is never parsed back into data.
//! They preserve the exact text formats previously owned by the CLI dump sink so the
//! existing `--dump` surface stays byte-compatible.

use ir::event::{AccessKind, DomainKind, DomainTag, MemoryAttrs};
use ir::{Effects, RegSet};
use isa::{CsrAddr, Privilege, RawInsn, Reg};

/// Canonical access-kind name.
pub fn access_kind_name(kind: AccessKind) -> &'static str {
    match kind {
        AccessKind::Fetch => "fetch",
        AccessKind::Load => "load",
        AccessKind::Store => "store",
    }
}

/// Canonical instruction-word hex text (16-bit compressed or 32-bit form).
pub fn insn_hex(raw: &RawInsn) -> String {
    if raw.len == 2 {
        format!("0x{:04x}", raw.bits)
    } else {
        format!("0x{:08x}", raw.bits)
    }
}

/// Canonical privilege letter used in domain fields.
pub fn privilege_name(privilege: Privilege) -> &'static str {
    match privilege {
        Privilege::User => "u",
        Privilege::Supervisor => "s",
        Privilege::Machine => "m",
    }
}

/// Canonical ` domain=...` field suffix for a typed domain tag.
pub fn domain_fields(domain: DomainTag) -> String {
    match domain.kind {
        DomainKind::Hart => match domain.privilege {
            Some(privilege) => format!(" domain=hart priv={}", privilege_name(privilege)),
            None => " domain=hart".to_string(),
        },
        DomainKind::Accelerator => format!(" domain=accel:{}", domain.dma_id.unwrap_or(0)),
    }
}

/// Canonical memory-attribute field text.
pub fn render_attrs(attrs: MemoryAttrs) -> String {
    format!(
        "cacheable={} shareable={} device={} secure={}",
        u8::from(attrs.cacheable),
        u8::from(attrs.shareable),
        u8::from(attrs.device),
        u8::from(attrs.secure)
    )
}

/// Canonical CSR address text (`-` when absent).
pub fn csr_text(csr: Option<CsrAddr>) -> String {
    match csr {
        Some(csr) => format!("0x{:03x}", csr.bits()),
        None => "-".to_string(),
    }
}

/// Canonical register-set text (`[x1,f2]`).
pub fn render_regs(set: RegSet) -> String {
    let regs: Vec<String> = set
        .iter()
        .map(|reg| match reg {
            Reg::X(i) => format!("x{i}"),
            Reg::F(i) => format!("f{i}"),
        })
        .collect();
    format!("[{}]", regs.join(","))
}

/// Canonical instruction-effects summary text.
pub fn render_effects(effects: &Effects) -> String {
    format!(
        "use={} def={} csr_read={} csr_write={} mem_read={} mem_write={} control={}",
        render_regs(effects.reg_reads),
        render_regs(effects.reg_writes),
        csr_text(effects.csr_read),
        csr_text(effects.csr_write),
        u8::from(effects.mem_read),
        u8::from(effects.mem_write),
        effects.control.name()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ir::effects;
    use isa::{Privilege, decode};

    #[test]
    fn instruction_and_domain_formatting_is_stable() {
        let c = decode(0x0010_0293).unwrap(); // addi t0, x0, 1
        assert_eq!(insn_hex(&c.raw), "0x00100293");
        assert_eq!(insn_hex(&RawInsn::half(0x0001)), "0x0001");
        assert_eq!(privilege_name(Privilege::Machine), "m");
        assert_eq!(privilege_name(Privilege::Supervisor), "s");
        assert_eq!(privilege_name(Privilege::User), "u");
        assert_eq!(
            domain_fields(DomainTag::hart(Privilege::Machine)),
            " domain=hart priv=m"
        );
        assert_eq!(domain_fields(DomainTag::accelerator(7)), " domain=accel:7");
        assert_eq!(access_kind_name(AccessKind::Fetch), "fetch");
        assert_eq!(access_kind_name(AccessKind::Load), "load");
        assert_eq!(access_kind_name(AccessKind::Store), "store");
        assert_eq!(
            render_attrs(MemoryAttrs::device()),
            "cacheable=0 shareable=0 device=1 secure=0"
        );
        assert_eq!(csr_text(None), "-");
        assert_eq!(csr_text(Some(isa::CsrAddr::new(0x300).unwrap())), "0x300");
    }

    #[test]
    fn effects_formatting_is_stable_and_ordered() {
        let c = decode(0x0010_0293).unwrap();
        let text = render_effects(&effects(&c));
        assert!(text.contains("use=[]"));
        assert!(text.contains("def=[x5]"));
        assert!(text.contains("csr_read=- csr_write=-"));
        assert!(text.contains("mem_read=0 mem_write=0"));
        assert!(text.contains("control=none"));
    }
}
