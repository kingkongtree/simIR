// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Deterministic LLVM-IR-style textual rendering of the typed CFG (presentation only).
//!
//! Text is never parsed back; the typed IR/CFG is the source of truth. Output is stable for a
//! fixed CFG: block order, instruction order, effects and edge order are deterministic.

use std::fmt::Write as _;

use isa::format_instruction;

use crate::cfg::{Cfg, EdgeKind};
use crate::effects::{Control, Effects, RegSet};

pub(crate) fn render_cfg(cfg: &Cfg) -> String {
    let mut out = String::new();
    out.push_str("; simIR IR v1 (typed instruction-level IR; render only, never parsed)\n");
    for block in cfg.blocks() {
        let _ = writeln!(out, "block @{:#x}:", block.start_pc);
        for inst in &block.instructions {
            let _ = writeln!(
                out,
                "  {:#x}: {}  ; {}",
                inst.pc,
                format_instruction(&inst.instruction),
                render_effects(&inst.effects)
            );
        }
        for edge in &block.edges {
            let target = match edge.target {
                Some(pc) => format!("@{pc:#x}"),
                None => "*".to_string(),
            };
            let _ = writeln!(out, "  -> {} {target}", edge_name(edge.kind));
        }
    }
    out
}

fn edge_name(kind: EdgeKind) -> &'static str {
    match kind {
        EdgeKind::Fallthrough => "fallthrough",
        EdgeKind::Taken => "taken",
        EdgeKind::NotTaken => "not-taken",
        EdgeKind::Indirect => "indirect",
        EdgeKind::Trap => "trap",
        EdgeKind::Return => "return",
    }
}

fn render_regs(set: RegSet) -> String {
    let regs: Vec<String> = set
        .iter()
        .map(|reg| match reg {
            isa::Reg::X(i) => format!("x{i}"),
            isa::Reg::F(i) => format!("f{i}"),
        })
        .collect();
    format!("[{}]", regs.join(","))
}

fn render_effects(effects: &Effects) -> String {
    let mut parts = Vec::new();
    if !effects.reg_reads.is_empty() {
        parts.push(format!("use={}", render_regs(effects.reg_reads)));
    }
    if !effects.reg_writes.is_empty() {
        parts.push(format!("def={}", render_regs(effects.reg_writes)));
    }
    if let Some(csr) = effects.csr_read {
        parts.push(format!("csr_r=0x{:03x}", csr.bits()));
    }
    if let Some(csr) = effects.csr_write {
        parts.push(format!("csr_w=0x{:03x}", csr.bits()));
    }
    if effects.mem_read {
        parts.push("mem_r".to_string());
    }
    if effects.mem_write {
        parts.push("mem_w".to_string());
    }
    if effects.control != Control::None {
        parts.push(format!("control={}", effects.control.name()));
    }
    if parts.is_empty() {
        "effects=none".to_string()
    } else {
        parts.join(" ")
    }
}
