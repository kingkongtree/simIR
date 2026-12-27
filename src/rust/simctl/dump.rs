// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Optional IR/dialect/event dump log (filterable by layer, category and step range).
//!
//! The dump is an observation-only [`EventSink`]: it is attached only when `--dump FILE`
//! is given, so the plain `run`/`timing` paths keep their existing fast path with zero
//! dump overhead. Output is streaming text (one record per line); it is presentation only
//! and never parsed back.
//!
//! Layers:
//! - `ir`: decoded instruction-level IR from commits (text, effects, CSR, control, memory).
//! - `dialect`: platform/device dialect transactions from accesses and traps
//!   (`platform-ir` for RAM/traps, `device-ir` for MMIO).
//! - `event`: canonical typed event lines (commit/access/trap).
//!
//! Categories select which records are emitted; time filters match the event `seq`
//! (0-based step index) inclusively.

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use ir::event::{
    AccessKind, CommitEvent, DomainKind, DomainTag, Event, EventSink, MemoryAttrs, TrapEvent,
};
use ir::{Control, Effects};
use isa::{Privilege, RawInsn, Reg, format_instruction};

pub(crate) const LAYER_IR: u8 = 1 << 0;
pub(crate) const LAYER_DIALECT: u8 = 1 << 1;
pub(crate) const LAYER_EVENT: u8 = 1 << 2;
pub(crate) const ALL_LAYERS: u8 = LAYER_IR | LAYER_DIALECT | LAYER_EVENT;

pub(crate) const CAT_DECODE: u16 = 1 << 0;
pub(crate) const CAT_EFFECTS: u16 = 1 << 1;
pub(crate) const CAT_MEMORY: u16 = 1 << 2;
pub(crate) const CAT_CSR: u16 = 1 << 3;
pub(crate) const CAT_CONTROL: u16 = 1 << 4;
pub(crate) const CAT_DEVICE: u16 = 1 << 5;
pub(crate) const CAT_TRAP: u16 = 1 << 6;
pub(crate) const CAT_COMMIT: u16 = 1 << 7;
pub(crate) const ALL_CATEGORIES: u16 = CAT_DECODE
    | CAT_EFFECTS
    | CAT_MEMORY
    | CAT_CSR
    | CAT_CONTROL
    | CAT_DEVICE
    | CAT_TRAP
    | CAT_COMMIT;

/// Resolved dump filter and destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DumpArgs {
    pub path: PathBuf,
    pub filter: DumpFilter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DumpFilter {
    pub layers: u8,
    pub categories: u16,
    pub from: Option<u64>,
    pub to: Option<u64>,
    /// Emit only every Nth event sequence (`1` = every event; sampling keeps evidence logs small).
    pub sample: u64,
}

impl Default for DumpFilter {
    fn default() -> Self {
        Self {
            layers: ALL_LAYERS,
            categories: ALL_CATEGORIES,
            from: None,
            to: None,
            sample: 1,
        }
    }
}

impl DumpFilter {
    pub fn layer_enabled(&self, layer: u8) -> bool {
        self.layers & layer != 0
    }

    pub fn category_enabled(&self, category: u16) -> bool {
        self.categories & category != 0
    }

    pub fn in_range(&self, seq: u64) -> bool {
        let in_steps =
            self.from.is_none_or(|from| seq >= from) && self.to.is_none_or(|to| seq <= to);
        in_steps && (self.sample <= 1 || seq.is_multiple_of(self.sample))
    }
}

pub(crate) fn parse_layers(value: &str) -> Result<u8, String> {
    let mut mask = 0u8;
    for token in value.split(',') {
        match token.trim() {
            "all" => mask |= ALL_LAYERS,
            "ir" => mask |= LAYER_IR,
            "dialect" => mask |= LAYER_DIALECT,
            "event" => mask |= LAYER_EVENT,
            "" => return Err("--dump-layer: empty layer name".into()),
            other => {
                return Err(format!(
                    "--dump-layer: expected ir,dialect,event or all, got '{other}'"
                ));
            }
        }
    }
    Ok(mask)
}

pub(crate) fn parse_categories(value: &str) -> Result<u16, String> {
    let mut mask = 0u16;
    for token in value.split(',') {
        match token.trim() {
            "all" => mask |= ALL_CATEGORIES,
            "decode" => mask |= CAT_DECODE,
            "effects" => mask |= CAT_EFFECTS,
            "memory" => mask |= CAT_MEMORY,
            "csr" => mask |= CAT_CSR,
            "control" => mask |= CAT_CONTROL,
            "device" => mask |= CAT_DEVICE,
            "trap" => mask |= CAT_TRAP,
            "commit" => mask |= CAT_COMMIT,
            "" => return Err("--dump-category: empty category name".into()),
            other => {
                return Err(format!(
                    "--dump-category: expected decode,effects,memory,csr,control,device,trap,commit or all, got '{other}'"
                ));
            }
        }
    }
    Ok(mask)
}

/// Streaming dump sink. Writes each selected record immediately to a buffered writer.
pub(crate) struct DumpSink {
    out: BufWriter<Box<dyn Write>>,
    filter: DumpFilter,
    error: Option<String>,
}

impl DumpSink {
    pub fn open(path: &Path, filter: DumpFilter) -> Result<Self, String> {
        let writer: Box<dyn Write> = if path.as_os_str() == "-" {
            Box::new(io::stderr())
        } else {
            Box::new(
                File::create(path)
                    .map_err(|error| format!("cannot create dump {}: {error}", path.display()))?,
            )
        };
        Ok(Self {
            out: BufWriter::new(writer),
            filter,
            error: None,
        })
    }

    pub fn finish(mut self) -> Result<(), String> {
        let flush = self.out.flush().map_err(|error| error.to_string());
        match (self.error.take(), flush) {
            (Some(error), _) => Err(error),
            (None, Err(error)) => Err(format!("cannot flush dump: {error}")),
            (None, Ok(())) => Ok(()),
        }
    }

    fn line(&mut self, record: std::fmt::Arguments<'_>) {
        if self.error.is_some() {
            return;
        }
        if let Err(error) = writeln!(self.out, "{record}") {
            self.error = Some(format!("cannot write dump: {error}"));
        }
    }

    fn emit_commit_ir(&mut self, commit: &CommitEvent) {
        let filter = self.filter;
        if !filter.in_range(commit.seq) {
            return;
        }
        if filter.category_enabled(CAT_DECODE) {
            self.line(format_args!(
                "layer=ir category=decode seq={} pc=0x{:x} insn={} text={:?}{}",
                commit.seq,
                commit.pc,
                insn_hex(&commit.instruction.raw),
                format_instruction(&commit.instruction),
                domain_fields(commit.domain)
            ));
        }
        if filter.category_enabled(CAT_EFFECTS) {
            self.line(format_args!(
                "layer=ir category=effects seq={} pc=0x{:x} {} next=0x{:x}{}",
                commit.seq,
                commit.pc,
                render_effects(&commit.effects),
                commit.next_pc,
                domain_fields(commit.domain)
            ));
        }
        if filter.category_enabled(CAT_CSR)
            && (commit.effects.csr_read.is_some() || commit.effects.csr_write.is_some())
        {
            self.line(format_args!(
                "layer=ir category=csr seq={} pc=0x{:x} csr_read={} csr_write={}{}",
                commit.seq,
                commit.pc,
                csr_text(commit.effects.csr_read),
                csr_text(commit.effects.csr_write),
                domain_fields(commit.domain)
            ));
        }
        if filter.category_enabled(CAT_CONTROL) && commit.effects.control != Control::None {
            self.line(format_args!(
                "layer=ir category=control seq={} pc=0x{:x} control={} next=0x{:x}{}",
                commit.seq,
                commit.pc,
                commit.effects.control.name(),
                commit.next_pc,
                domain_fields(commit.domain)
            ));
        }
        if filter.category_enabled(CAT_MEMORY) && commit.effects.has_memory() {
            self.line(format_args!(
                "layer=ir category=memory seq={} pc=0x{:x} mem_read={} mem_write={}{}",
                commit.seq,
                commit.pc,
                u8::from(commit.effects.mem_read),
                u8::from(commit.effects.mem_write),
                domain_fields(commit.domain)
            ));
        }
    }

    fn emit_access_dialect(&mut self, event: &ir::event::AccessEvent) {
        if !self.filter.in_range(event.seq) {
            return;
        }
        let kind = access_kind_name(event.kind);
        let value = event
            .value
            .map(|value| format!(" value=0x{value:x}"))
            .unwrap_or_default();
        let attrs = render_attrs(event.attrs);
        if event.attrs.device {
            if self.filter.category_enabled(CAT_DEVICE) {
                self.line(format_args!(
                    "layer=dialect dialect=device-ir category=device seq={} kind={kind} pc=0x{:x} addr=0x{:x} width={}{} attrs={attrs}{}",
                    event.seq,
                    event.pc,
                    event.addr,
                    event.width,
                    value,
                    domain_fields(event.domain)
                ));
            }
        } else if self.filter.category_enabled(CAT_MEMORY) {
            self.line(format_args!(
                "layer=dialect dialect=platform-ir category=memory seq={} kind={kind} pc=0x{:x} addr=0x{:x} width={}{} attrs={attrs}{}",
                event.seq,
                event.pc,
                event.addr,
                event.width,
                value,
                domain_fields(event.domain)
            ));
        }
    }

    fn emit_trap_dialect(&mut self, trap: &TrapEvent) {
        if !self.filter.in_range(trap.seq) || !self.filter.category_enabled(CAT_TRAP) {
            return;
        }
        let insn = trap
            .insn
            .map(|raw| insn_hex(&raw))
            .unwrap_or_else(|| "-".to_string());
        self.line(format_args!(
            "layer=dialect dialect=platform-ir category=trap seq={} pc=0x{:x} cause=0x{:x} tval=0x{:x} epc=0x{:x} next=0x{:x} insn={insn}{}",
            trap.seq,
            trap.pc,
            trap.cause,
            trap.tval,
            trap.epc,
            trap.next_pc,
            domain_fields(trap.domain)
        ));
    }

    fn emit_access_event(&mut self, event: &ir::event::AccessEvent) {
        if !self.filter.in_range(event.seq) {
            return;
        }
        let category = if event.attrs.device {
            if !self.filter.category_enabled(CAT_DEVICE) {
                return;
            }
            "device"
        } else {
            if !self.filter.category_enabled(CAT_MEMORY) {
                return;
            }
            "memory"
        };
        let kind = access_kind_name(event.kind);
        let value = event
            .value
            .map(|value| format!(" value=0x{value:x}"))
            .unwrap_or_default();
        self.line(format_args!(
            "layer=event category={category} seq={} {kind} pc=0x{:x} addr=0x{:x} width={}{}{}",
            event.seq,
            event.pc,
            event.addr,
            event.width,
            value,
            domain_fields(event.domain)
        ));
    }

    fn emit_commit_event(&mut self, commit: &CommitEvent) {
        if !self.filter.in_range(commit.seq) || !self.filter.category_enabled(CAT_COMMIT) {
            return;
        }
        self.line(format_args!(
            "layer=event category=commit seq={} pc=0x{:x} next=0x{:x} insn={}{}",
            commit.seq,
            commit.pc,
            commit.next_pc,
            insn_hex(&commit.instruction.raw),
            domain_fields(commit.domain)
        ));
    }

    fn emit_trap_event(&mut self, trap: &TrapEvent) {
        if !self.filter.in_range(trap.seq) || !self.filter.category_enabled(CAT_TRAP) {
            return;
        }
        self.line(format_args!(
            "layer=event category=trap seq={} pc=0x{:x} cause=0x{:x} tval=0x{:x} epc=0x{:x} next=0x{:x}{}",
            trap.seq,
            trap.pc,
            trap.cause,
            trap.tval,
            trap.epc,
            trap.next_pc,
            domain_fields(trap.domain)
        ));
    }
}

impl EventSink for DumpSink {
    fn on_event(&mut self, event: Event) {
        if self.error.is_some() {
            return;
        }
        match &event {
            Event::Commit(commit) => {
                if self.filter.layer_enabled(LAYER_IR) {
                    self.emit_commit_ir(commit);
                }
                if self.filter.layer_enabled(LAYER_EVENT) {
                    self.emit_commit_event(commit);
                }
            }
            Event::Access(access) => {
                if self.filter.layer_enabled(LAYER_DIALECT) {
                    self.emit_access_dialect(access);
                }
                if self.filter.layer_enabled(LAYER_EVENT) {
                    self.emit_access_event(access);
                }
            }
            Event::Trap(trap) => {
                if self.filter.layer_enabled(LAYER_DIALECT) {
                    self.emit_trap_dialect(trap);
                }
                if self.filter.layer_enabled(LAYER_EVENT) {
                    self.emit_trap_event(trap);
                }
            }
        }
    }
}

/// Tee sink used by `timing`: the timing model needs the full trace while `--dump`
/// streams the selected subset to the dump log.
pub(crate) struct TeeSink<'a> {
    pub trace: &'a mut ir::event::EventTrace,
    pub dump: &'a mut DumpSink,
}

impl EventSink for TeeSink<'_> {
    fn on_event(&mut self, event: Event) {
        self.dump.on_event(event.clone());
        self.trace.on_event(event);
    }
}

fn access_kind_name(kind: AccessKind) -> &'static str {
    match kind {
        AccessKind::Fetch => "fetch",
        AccessKind::Load => "load",
        AccessKind::Store => "store",
    }
}

fn insn_hex(raw: &RawInsn) -> String {
    if raw.len == 2 {
        format!("0x{:04x}", raw.bits)
    } else {
        format!("0x{:08x}", raw.bits)
    }
}

fn privilege_name(privilege: Privilege) -> &'static str {
    match privilege {
        Privilege::User => "u",
        Privilege::Supervisor => "s",
        Privilege::Machine => "m",
    }
}

fn domain_fields(domain: DomainTag) -> String {
    match domain.kind {
        DomainKind::Hart => match domain.privilege {
            Some(privilege) => format!(" domain=hart priv={}", privilege_name(privilege)),
            None => " domain=hart".to_string(),
        },
        DomainKind::Accelerator => format!(" domain=accel:{}", domain.dma_id.unwrap_or(0)),
    }
}

fn render_attrs(attrs: MemoryAttrs) -> String {
    format!(
        "cacheable={} shareable={} device={} secure={}",
        u8::from(attrs.cacheable),
        u8::from(attrs.shareable),
        u8::from(attrs.device),
        u8::from(attrs.secure)
    )
}

fn csr_text(csr: Option<isa::CsrAddr>) -> String {
    match csr {
        Some(csr) => format!("0x{:03x}", csr.bits()),
        None => "-".to_string(),
    }
}

fn render_regs(set: ir::RegSet) -> String {
    let regs: Vec<String> = set
        .iter()
        .map(|reg| match reg {
            Reg::X(i) => format!("x{i}"),
            Reg::F(i) => format!("f{i}"),
        })
        .collect();
    format!("[{}]", regs.join(","))
}

fn render_effects(effects: &Effects) -> String {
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
    use ir::event::{AccessEvent, MemoryAttrs};
    use isa::decode;

    fn commit(seq: u64, word: u32) -> CommitEvent {
        let instruction = decode(word).unwrap();
        CommitEvent {
            seq,
            pc: 0x8000_0000 + seq * 4,
            effects: effects(&instruction),
            instruction,
            next_pc: 0x8000_0004 + seq * 4,
            domain: DomainTag::hart(Privilege::Machine),
            rs1_rdata: 0,
            rs2_rdata: 0,
            rs3_rdata: 0,
            rd_wdata: 0,
        }
    }

    fn render_to_file(filter: DumpFilter, events: Vec<Event>) -> String {
        let dir = std::env::temp_dir().join(format!(
            "simir-dump-test-{}-{}",
            std::process::id(),
            filter.categories
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{:x}-{:x}.log", filter.layers, filter.categories));
        let mut sink = DumpSink::open(&path, filter).unwrap();
        for event in events {
            sink.on_event(event);
        }
        sink.finish().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        text
    }

    #[test]
    fn layers_and_categories_filter_records() {
        let addi = commit(0, 0x0010_0293); // addi t0, x0, 1
        let branch = commit(1, 0x0080_006f); // jal x0, 8
        let access = Event::Access(AccessEvent {
            seq: 2,
            pc: 0x8000_0008,
            kind: AccessKind::Load,
            addr: 0x1000_0000,
            width: 4,
            value: Some(0x12),
            attrs: MemoryAttrs::device(),
            domain: DomainTag::hart(Privilege::Machine),
        });
        let events = vec![Event::Commit(addi), Event::Commit(branch), access];

        let ir_decode = render_to_file(
            DumpFilter {
                layers: LAYER_IR,
                categories: CAT_DECODE,
                ..DumpFilter::default()
            },
            events.clone(),
        );
        assert!(ir_decode.contains("layer=ir category=decode seq=0"));
        assert!(!ir_decode.contains("layer=ir category=effects"));
        assert!(!ir_decode.contains("layer=dialect"));
        assert!(!ir_decode.contains("layer=event"));

        let device = render_to_file(
            DumpFilter {
                layers: LAYER_DIALECT,
                categories: CAT_DEVICE,
                ..DumpFilter::default()
            },
            events.clone(),
        );
        assert!(device.contains("layer=dialect dialect=device-ir category=device seq=2"));
        assert!(!device.contains("platform-ir"));

        let control = render_to_file(
            DumpFilter {
                layers: LAYER_IR,
                categories: CAT_CONTROL,
                ..DumpFilter::default()
            },
            events.clone(),
        );
        assert!(!control.contains("seq=0"));
        assert!(control.contains("layer=ir category=control seq=1"));
        assert!(control.contains("control=jump"));

        let sampled = render_to_file(
            DumpFilter {
                layers: LAYER_IR | LAYER_DIALECT,
                categories: CAT_DECODE | CAT_DEVICE,
                sample: 2,
                ..DumpFilter::default()
            },
            events.clone(),
        );
        assert!(sampled.contains("category=decode seq=0"));
        assert!(!sampled.contains("seq=1"));
        assert!(sampled.contains("category=device seq=2"));

        let ranged = render_to_file(
            DumpFilter {
                from: Some(1),
                to: Some(1),
                ..DumpFilter::default()
            },
            events,
        );
        assert!(!ranged.contains("seq=0"));
        assert!(ranged.contains("seq=1"));
        assert!(!ranged.contains("seq=2"));
    }

    #[test]
    fn parses_layers_categories_and_rejects_unknown() {
        assert_eq!(parse_layers("ir,event").unwrap(), LAYER_IR | LAYER_EVENT);
        assert_eq!(parse_layers("all").unwrap(), ALL_LAYERS);
        assert!(parse_layers("bogus").is_err());
        assert!(parse_layers("ir,").is_err());
        assert_eq!(
            parse_categories("decode,control,device").unwrap(),
            CAT_DECODE | CAT_CONTROL | CAT_DEVICE
        );
        assert_eq!(parse_categories("all").unwrap(), ALL_CATEGORIES);
        assert!(parse_categories("bogus").is_err());
        assert!(parse_categories("").is_err());
    }
}
