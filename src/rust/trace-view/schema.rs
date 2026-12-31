// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed trace projection, selection, view, action, evidence, and capability contracts.
//!
//! The MCP server and GUI clients share these types so data collection, view rendering,
//! and allowed interactions stay constrained by one backend contract. Canonical JSON is
//! deterministic: fixed field order, compact separators, escaped strings, and sorted
//! parameter keys. JSON is a projection only; rendered text is never parsed back.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use ir::Effects;
use ir::event::{AccessKind, DomainKind, DomainTag, Event, MemoryAttrs};
use isa::{RawInsn, format_instruction};

use crate::filter::TraceFilter;
use crate::render;

/// Versioned contract namespace for trace-view payloads.
pub const SCHEMA_ID: &str = "simir.trace.view/0.1";
/// Default inline row budget for MCP/view queries.
pub const DEFAULT_PAGE_ROWS: usize = 256;
/// Maximum inline row budget for a single response; larger payloads use artifacts.
pub const MAX_PAGE_ROWS: usize = 4096;
/// Versioned schema for MCP tool result envelopes (schema sits once per envelope).
pub const TOOL_RESULT_SCHEMA_ID: &str = "simir.mcp.result/0.1";

/// Cursor/page request for bounded MCP and view queries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageSpec {
    pub limit: usize,
    pub cursor: Option<String>,
}

impl PageSpec {
    /// Clamp the requested limit into `1..=MAX_PAGE_ROWS`.
    pub fn bounded(limit: usize, cursor: Option<String>) -> Self {
        let limit = limit.clamp(1, MAX_PAGE_ROWS);
        Self { limit, cursor }
    }

    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"limit\":");
        let _ = write!(out, "{}", self.limit);
        out.push_str(",\"cursor\":");
        match &self.cursor {
            Some(cursor) => write_json_string(&mut out, cursor),
            None => out.push_str("null"),
        }
        out.push('}');
        out
    }
}

/// Response metadata carried by every list/query page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageInfo {
    pub returned: usize,
    pub next_cursor: Option<String>,
    pub truncated: bool,
    pub sampled: bool,
    pub total: Option<u64>,
}

impl PageInfo {
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"returned\":");
        let _ = write!(out, "{}", self.returned);
        out.push_str(",\"next_cursor\":");
        match &self.next_cursor {
            Some(cursor) => write_json_string(&mut out, cursor),
            None => out.push_str("null"),
        }
        out.push_str(",\"truncated\":");
        out.push_str(if self.truncated { "true" } else { "false" });
        out.push_str(",\"sampled\":");
        out.push_str(if self.sampled { "true" } else { "false" });
        out.push_str(",\"total\":");
        match self.total {
            Some(total) => {
                let _ = write!(out, "{total}");
            }
            None => out.push_str("null"),
        }
        out.push('}');
        out
    }
}

/// Stable error codes for model-friendly MCP/tool responses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    InvalidArgument,
    UnknownSession,
    NotAllowed,
    InvalidState,
    BudgetExceeded,
    Unavailable,
    StaleCursor,
    NoEvidence,
    VersionMismatch,
    Internal,
}

impl ErrorCode {
    pub const fn name(self) -> &'static str {
        match self {
            Self::InvalidArgument => "invalid_argument",
            Self::UnknownSession => "unknown_session",
            Self::NotAllowed => "not_allowed",
            Self::InvalidState => "invalid_state",
            Self::BudgetExceeded => "budget_exceeded",
            Self::Unavailable => "unavailable",
            Self::StaleCursor => "stale_cursor",
            Self::NoEvidence => "no_evidence",
            Self::VersionMismatch => "version_mismatch",
            Self::Internal => "internal",
        }
    }
}

/// Model-friendly error payload with a stable code and optional corrective hint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceError {
    pub code: ErrorCode,
    pub message: String,
    pub hint: Option<String>,
}

impl TraceError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hint: None,
        }
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"schema\":\"");
        out.push_str(SCHEMA_ID);
        out.push_str("\",\"code\":\"");
        out.push_str(self.code.name());
        out.push_str("\",\"message\":");
        write_json_string(&mut out, &self.message);
        out.push_str(",\"hint\":");
        match &self.hint {
            Some(hint) => write_json_string(&mut out, hint),
            None => out.push_str("null"),
        }
        out.push('}');
        out
    }
}

fn write_json_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", ch as u32);
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}

fn write_optional_u64(out: &mut String, value: Option<u64>) {
    match value {
        Some(value) => {
            let _ = write!(out, "{value}");
        }
        None => out.push_str("null"),
    }
}

fn write_string_array(out: &mut String, values: &[String]) {
    out.push('[');
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        write_json_string(out, value);
    }
    out.push(']');
}

fn write_u64_array(out: &mut String, values: &[u64]) {
    out.push('[');
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        let _ = write!(out, "{value}");
    }
    out.push(']');
}

fn write_domain(out: &mut String, domain: DomainTag) {
    out.push_str("{\"kind\":\"");
    out.push_str(match domain.kind {
        DomainKind::Hart => "hart",
        DomainKind::Accelerator => "accelerator",
    });
    out.push('"');
    if let Some(privilege) = domain.privilege {
        out.push_str(",\"privilege\":\"");
        out.push_str(render::privilege_name(privilege));
        out.push('"');
    }
    if let Some(asid) = domain.asid {
        let _ = write!(out, ",\"asid\":{asid}");
    }
    if let Some(vmid) = domain.vmid {
        let _ = write!(out, ",\"vmid\":{vmid}");
    }
    if let Some(dma_id) = domain.dma_id {
        let _ = write!(out, ",\"dma_id\":{dma_id}");
    }
    out.push('}');
}

fn write_optional_csr(out: &mut String, csr: Option<isa::CsrAddr>) {
    match csr {
        Some(_) => {
            out.push('"');
            out.push_str(&render::csr_text(csr));
            out.push('"');
        }
        None => out.push_str("null"),
    }
}

fn write_effects(out: &mut String, effects: &Effects) {
    out.push_str("{\"reads\":");
    write_json_string(out, &render::render_regs(effects.reg_reads));
    out.push_str(",\"writes\":");
    write_json_string(out, &render::render_regs(effects.reg_writes));
    out.push_str(",\"csr_read\":");
    write_optional_csr(out, effects.csr_read);
    out.push_str(",\"csr_write\":");
    write_optional_csr(out, effects.csr_write);
    out.push_str(",\"mem_read\":");
    out.push_str(if effects.mem_read { "true" } else { "false" });
    out.push_str(",\"mem_write\":");
    out.push_str(if effects.mem_write { "true" } else { "false" });
    out.push_str(",\"control\":\"");
    out.push_str(effects.control.name());
    out.push_str("\"}");
}

fn write_attrs(out: &mut String, attrs: MemoryAttrs) {
    out.push_str("{\"cacheable\":");
    out.push_str(if attrs.cacheable { "true" } else { "false" });
    out.push_str(",\"shareable\":");
    out.push_str(if attrs.shareable { "true" } else { "false" });
    out.push_str(",\"device\":");
    out.push_str(if attrs.device { "true" } else { "false" });
    out.push_str(",\"secure\":");
    out.push_str(if attrs.secure { "true" } else { "false" });
    out.push('}');
}

/// Source/destination register values captured by a commit record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordRegs {
    pub rs1: u64,
    pub rs2: u64,
    pub rs3: u64,
    pub rd: u64,
}

/// Typed payload of one trace record, projected from the closed `ir::event::Event` set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TraceRecordKind {
    Commit {
        next_pc: u64,
        insn: RawInsn,
        insn_text: String,
        effects: Effects,
        regs: RecordRegs,
    },
    Access {
        kind: AccessKind,
        addr: u64,
        width: u32,
        value: Option<u64>,
        attrs: MemoryAttrs,
    },
    Trap {
        cause: u64,
        tval: u64,
        epc: u64,
        next_pc: u64,
        insn: Option<RawInsn>,
    },
}

/// Typed projection of one observation event for views, MCP responses, and evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceRecord {
    pub seq: u64,
    pub pc: u64,
    pub domain: DomainTag,
    pub kind: TraceRecordKind,
}

impl TraceRecord {
    /// Project one typed observation event without changing execution state.
    pub fn from_event(event: &Event) -> Self {
        match event {
            Event::Access(access) => Self {
                seq: access.seq,
                pc: access.pc,
                domain: access.domain,
                kind: TraceRecordKind::Access {
                    kind: access.kind,
                    addr: access.addr,
                    width: access.width,
                    value: access.value,
                    attrs: access.attrs,
                },
            },
            Event::Commit(commit) => Self {
                seq: commit.seq,
                pc: commit.pc,
                domain: commit.domain,
                kind: TraceRecordKind::Commit {
                    next_pc: commit.next_pc,
                    insn: commit.instruction.raw,
                    insn_text: format_instruction(&commit.instruction),
                    effects: commit.effects,
                    regs: RecordRegs {
                        rs1: commit.rs1_rdata,
                        rs2: commit.rs2_rdata,
                        rs3: commit.rs3_rdata,
                        rd: commit.rd_wdata,
                    },
                },
            },
            Event::Trap(trap) => Self {
                seq: trap.seq,
                pc: trap.pc,
                domain: trap.domain,
                kind: TraceRecordKind::Trap {
                    cause: trap.cause,
                    tval: trap.tval,
                    epc: trap.epc,
                    next_pc: trap.next_pc,
                    insn: trap.insn,
                },
            },
        }
    }

    /// Deterministic compact JSON projection.
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"schema\":\"");
        out.push_str(SCHEMA_ID);
        out.push_str("\",\"seq\":");
        let _ = write!(out, "{}", self.seq);
        out.push_str(",\"pc\":");
        let _ = write!(out, "{}", self.pc);
        out.push_str(",\"domain\":");
        write_domain(&mut out, self.domain);
        match &self.kind {
            TraceRecordKind::Commit {
                next_pc,
                insn,
                insn_text,
                effects,
                regs,
            } => {
                out.push_str(",\"kind\":\"commit\",\"insn\":\"");
                out.push_str(&render::insn_hex(insn));
                out.push_str("\",\"insn_text\":");
                write_json_string(&mut out, insn_text);
                out.push_str(",\"next_pc\":");
                let _ = write!(out, "{next_pc}");
                out.push_str(",\"effects\":");
                write_effects(&mut out, effects);
                out.push_str(",\"regs\":{\"rs1\":");
                let _ = write!(out, "{}", regs.rs1);
                out.push_str(",\"rs2\":");
                let _ = write!(out, "{}", regs.rs2);
                out.push_str(",\"rs3\":");
                let _ = write!(out, "{}", regs.rs3);
                out.push_str(",\"rd\":");
                let _ = write!(out, "{}", regs.rd);
                out.push('}');
            }
            TraceRecordKind::Access {
                kind,
                addr,
                width,
                value,
                attrs,
            } => {
                out.push_str(",\"kind\":\"access\",\"access\":\"");
                out.push_str(render::access_kind_name(*kind));
                out.push_str("\",\"addr\":");
                let _ = write!(out, "{addr}");
                out.push_str(",\"width\":");
                let _ = write!(out, "{width}");
                out.push_str(",\"value\":");
                write_optional_u64(&mut out, *value);
                out.push_str(",\"attrs\":");
                write_attrs(&mut out, *attrs);
            }
            TraceRecordKind::Trap {
                cause,
                tval,
                epc,
                next_pc,
                insn,
            } => {
                out.push_str(",\"kind\":\"trap\",\"cause\":");
                let _ = write!(out, "{cause}");
                out.push_str(",\"tval\":");
                let _ = write!(out, "{tval}");
                out.push_str(",\"epc\":");
                let _ = write!(out, "{epc}");
                out.push_str(",\"next_pc\":");
                let _ = write!(out, "{next_pc}");
                out.push_str(",\"insn\":");
                match insn {
                    Some(insn) => {
                        out.push('"');
                        out.push_str(&render::insn_hex(insn));
                        out.push('"');
                    }
                    None => out.push_str("null"),
                }
            }
        }
        out.push('}');
        out
    }

    /// Compact row projection for MCP pages: omit the repeated envelope schema field.
    pub fn to_row_json(&self) -> String {
        let schema_field = format!("\"schema\":\"{SCHEMA_ID}\",");
        self.to_json().replacen(&schema_field, "", 1)
    }
}

/// Inclusive step-index (`seq`) range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SeqRange {
    pub from: Option<u64>,
    pub to: Option<u64>,
}

impl SeqRange {
    fn to_json(self) -> String {
        let mut out = String::from("{\"from\":");
        write_optional_u64(&mut out, self.from);
        out.push_str(",\"to\":");
        write_optional_u64(&mut out, self.to);
        out.push('}');
        out
    }
}

/// Evidence-oriented selection over a session: a structured filter, explicit pinned
/// events, optional tracks, and an explicit raw-evidence retention flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionSpec {
    pub seq: Option<SeqRange>,
    pub filter: TraceFilter,
    pub event_seqs: Vec<u64>,
    pub tracks: Vec<String>,
    pub label: Option<String>,
    pub raw_required: bool,
}

impl Default for SelectionSpec {
    fn default() -> Self {
        Self {
            seq: None,
            filter: TraceFilter::default(),
            event_seqs: Vec::new(),
            tracks: Vec::new(),
            label: None,
            raw_required: true,
        }
    }
}

impl SelectionSpec {
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"schema\":\"");
        out.push_str(SCHEMA_ID);
        out.push_str("\",\"seq\":");
        match &self.seq {
            Some(range) => out.push_str(&range.to_json()),
            None => out.push_str("null"),
        }
        out.push_str(",\"filter\":");
        out.push_str(&self.filter.to_json());
        out.push_str(",\"event_seqs\":");
        write_u64_array(&mut out, &self.event_seqs);
        out.push_str(",\"tracks\":");
        write_string_array(&mut out, &self.tracks);
        out.push_str(",\"label\":");
        match &self.label {
            Some(label) => write_json_string(&mut out, label),
            None => out.push_str("null"),
        }
        out.push_str(",\"raw_required\":");
        out.push_str(if self.raw_required { "true" } else { "false" });
        out.push('}');
        out
    }
}

/// Closed set of top-level view kinds shared by MCP view specs and GUI panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewKind {
    Status,
    Timeline,
    Events,
    CallStack,
    ThreadLanes,
    WaitCausal,
    StateTransitions,
    RelationshipGraph,
    Evidence,
}

impl ViewKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Timeline => "timeline",
            Self::Events => "events",
            Self::CallStack => "call_stack",
            Self::ThreadLanes => "thread_lanes",
            Self::WaitCausal => "wait_causal",
            Self::StateTransitions => "state_transitions",
            Self::RelationshipGraph => "relationship_graph",
            Self::Evidence => "evidence",
        }
    }
}

/// View request returned by the backend or opened by an MCP client in the GUI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewSpec {
    pub view: ViewKind,
    pub title: String,
    pub selection: SelectionSpec,
    pub params: BTreeMap<String, String>,
}

impl ViewSpec {
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"schema\":\"");
        out.push_str(SCHEMA_ID);
        out.push_str("\",\"view\":\"");
        out.push_str(self.view.name());
        out.push_str("\",\"title\":");
        write_json_string(&mut out, &self.title);
        out.push_str(",\"selection\":");
        out.push_str(&self.selection.to_json());
        out.push_str(",\"params\":{");
        for (index, (key, value)) in self.params.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            write_json_string(&mut out, key);
            out.push(':');
            write_json_string(&mut out, value);
        }
        out.push_str("}}");
        out
    }
}

/// Serializable viewport for a direct-manipulation workbench panel.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ViewportState {
    pub clock_domain: Option<String>,
    pub seq: Option<SeqRange>,
    pub lanes: Vec<String>,
    pub follow_live: bool,
}

impl ViewportState {
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"schema\":\"");
        out.push_str(SCHEMA_ID);
        out.push_str("\",\"clock_domain\":");
        match &self.clock_domain {
            Some(clock) => write_json_string(&mut out, clock),
            None => out.push_str("null"),
        }
        out.push_str(",\"seq\":");
        match &self.seq {
            Some(range) => out.push_str(&range.to_json()),
            None => out.push_str("null"),
        }
        out.push_str(",\"lanes\":");
        write_string_array(&mut out, &self.lanes);
        out.push_str(",\"follow_live\":");
        out.push_str(if self.follow_live { "true" } else { "false" });
        out.push('}');
        out
    }
}

/// Named spatial bookmark preserved across view switches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bookmark {
    pub id: String,
    pub label: String,
    pub seq: u64,
    pub lane: Option<String>,
}

impl Bookmark {
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"schema\":\"");
        out.push_str(SCHEMA_ID);
        out.push_str("\",\"id\":");
        write_json_string(&mut out, &self.id);
        out.push_str(",\"label\":");
        write_json_string(&mut out, &self.label);
        out.push_str(",\"seq\":");
        let _ = write!(&mut out, "{}", self.seq);
        out.push_str(",\"lane\":");
        match &self.lane {
            Some(lane) => write_json_string(&mut out, lane),
            None => out.push_str("null"),
        }
        out.push('}');
        out
    }
}

/// Optimistic/confirmed breakpoint state for direct drag editing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakpointStatus {
    Pending,
    Applied,
    Rejected,
}

impl BreakpointStatus {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Applied => "applied",
            Self::Rejected => "rejected",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreakpointSpec {
    pub id: String,
    pub addr: u64,
    pub status: BreakpointStatus,
}

impl BreakpointSpec {
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"schema\":\"");
        out.push_str(SCHEMA_ID);
        out.push_str("\",\"id\":");
        write_json_string(&mut out, &self.id);
        out.push_str(",\"addr\":");
        let _ = write!(&mut out, "{}", self.addr);
        out.push_str(",\"status\":");
        write_json_string(&mut out, self.status.name());
        out.push('}');
        out
    }
}

/// Client-owned serializable workbench state (viewport, selection, spatial memory,
/// raw-evidence visibility and optimistic breakpoints). Raw evidence stays visible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkbenchState {
    pub session: String,
    pub view: ViewSpec,
    pub viewport: ViewportState,
    pub selection: SelectionSpec,
    pub raw_visible: bool,
    pub pinned_lanes: Vec<String>,
    pub bookmarks: Vec<Bookmark>,
    pub breakpoints: Vec<BreakpointSpec>,
}

impl WorkbenchState {
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"schema\":\"");
        out.push_str(SCHEMA_ID);
        out.push_str("\",\"session\":");
        write_json_string(&mut out, &self.session);
        out.push_str(",\"view\":");
        out.push_str(&self.view.to_json());
        out.push_str(",\"viewport\":");
        out.push_str(&self.viewport.to_json());
        out.push_str(",\"selection\":");
        out.push_str(&self.selection.to_json());
        out.push_str(",\"raw_visible\":");
        out.push_str(if self.raw_visible { "true" } else { "false" });
        out.push_str(",\"pinned_lanes\":");
        write_string_array(&mut out, &self.pinned_lanes);
        out.push_str(",\"bookmarks\":[");
        for (i, bookmark) in self.bookmarks.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&bookmark.to_json());
        }
        out.push_str("],\"breakpoints\":[");
        for (i, breakpoint) in self.breakpoints.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&breakpoint.to_json());
        }
        out.push_str("]}");
        out
    }
}

/// Closed session lifecycle state used to validate control actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Idle,
    Running,
    Paused,
    Checkpointing,
    Dumping,
    GdbAttached,
    Error,
}

impl SessionState {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Checkpointing => "checkpointing",
            Self::Dumping => "dumping",
            Self::GdbAttached => "gdb_attached",
            Self::Error => "error",
        }
    }
}

/// Closed control action vocabulary shared by MCP and GUI command paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    Pause,
    Resume,
    Step,
    Checkpoint,
    DumpStart,
    DumpStop,
    GdbAttach,
    GdbDetach,
    RestoreCheckpoint,
    VerifyCheckpoint,
}

impl ActionKind {
    pub const ALL: &'static [Self] = &[
        Self::Pause,
        Self::Resume,
        Self::Step,
        Self::Checkpoint,
        Self::DumpStart,
        Self::DumpStop,
        Self::GdbAttach,
        Self::GdbDetach,
        Self::RestoreCheckpoint,
        Self::VerifyCheckpoint,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Pause => "pause",
            Self::Resume => "resume",
            Self::Step => "step",
            Self::Checkpoint => "checkpoint",
            Self::DumpStart => "dump_start",
            Self::DumpStop => "dump_stop",
            Self::GdbAttach => "gdb_attach",
            Self::GdbDetach => "gdb_detach",
            Self::RestoreCheckpoint => "restore_checkpoint",
            Self::VerifyCheckpoint => "verify_checkpoint",
        }
    }
}

/// State-machine guard for control actions; frontends must mirror this table rather than
/// inventing their own availability rules.
pub const fn action_allowed(action: ActionKind, state: SessionState) -> bool {
    match action {
        ActionKind::Pause => matches!(state, SessionState::Running),
        ActionKind::Resume => matches!(state, SessionState::Paused),
        ActionKind::Step => matches!(state, SessionState::Paused),
        ActionKind::Checkpoint => matches!(
            state,
            SessionState::Running | SessionState::Paused | SessionState::Checkpointing
        ),
        ActionKind::DumpStart => matches!(state, SessionState::Running | SessionState::Paused),
        ActionKind::DumpStop => matches!(state, SessionState::Dumping),
        ActionKind::GdbAttach => matches!(state, SessionState::Paused),
        ActionKind::GdbDetach => matches!(state, SessionState::GdbAttached),
        ActionKind::RestoreCheckpoint | ActionKind::VerifyCheckpoint => {
            matches!(state, SessionState::Paused | SessionState::Idle)
        }
    }
}

/// Advertised availability of one control action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionSpec {
    pub action: ActionKind,
    pub enabled: bool,
    pub requires_paused: bool,
    pub destructive: bool,
    pub reason: Option<String>,
}

impl ActionSpec {
    pub fn is_available_in(&self, state: SessionState) -> bool {
        self.enabled && action_allowed(self.action, state)
    }

    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"schema\":\"");
        out.push_str(SCHEMA_ID);
        out.push_str("\",\"action\":\"");
        out.push_str(self.action.name());
        out.push_str("\",\"enabled\":");
        out.push_str(if self.enabled { "true" } else { "false" });
        out.push_str(",\"requires_paused\":");
        out.push_str(if self.requires_paused {
            "true"
        } else {
            "false"
        });
        out.push_str(",\"destructive\":");
        out.push_str(if self.destructive { "true" } else { "false" });
        out.push_str(",\"reason\":");
        match &self.reason {
            Some(reason) => write_json_string(&mut out, reason),
            None => out.push_str("null"),
        }
        out.push('}');
        out
    }
}

/// Reference back to raw evidence: never replaced by a summary-only payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvidenceRef {
    Event {
        seq: u64,
    },
    Artifact {
        path: String,
        offset: Option<u64>,
        length: Option<u64>,
    },
    Checkpoint {
        path: String,
    },
    SessionLog {
        cursor: Option<String>,
    },
}

impl EvidenceRef {
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"schema\":\"");
        out.push_str(SCHEMA_ID);
        out.push_str("\",\"kind\":\"");
        match self {
            Self::Event { seq } => {
                out.push_str("event\",\"seq\":");
                let _ = write!(out, "{seq}");
            }
            Self::Artifact {
                path,
                offset,
                length,
            } => {
                out.push_str("artifact\",\"path\":");
                write_json_string(&mut out, path);
                out.push_str(",\"offset\":");
                write_optional_u64(&mut out, *offset);
                out.push_str(",\"length\":");
                write_optional_u64(&mut out, *length);
            }
            Self::Checkpoint { path } => {
                out.push_str("checkpoint\",\"path\":");
                write_json_string(&mut out, path);
            }
            Self::SessionLog { cursor } => {
                out.push_str("session_log\",\"cursor\":");
                match cursor {
                    Some(cursor) => write_json_string(&mut out, cursor),
                    None => out.push_str("null"),
                }
            }
        }
        out.push('}');
        out
    }
}

/// Closed capability IDs exposed through the shared backend/MCP surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    Capabilities,
    SessionStatus,
    SessionLog,
    SessionSummary,
    ConfigSchema,
    ConfigValidate,
    SessionStart,
    SessionControl,
    TraceSummary,
    EventsQuery,
    EventDetail,
    RenderView,
    ViewSpec,
    ArtifactsList,
    ArtifactRead,
    CheckpointVerify,
    CheckpointRestore,
    DialectSnapshot,
    RawQuery,
    GdbControl,
    KnowledgeSearch,
    KnowledgeGet,
    RecipesList,
    RecipeGet,
    ExplainError,
    RepoSearch,
    RepoRead,
    DesignContext,
    ChangeImpact,
    LowerInspect,
    TestMap,
    OracleInspect,
}

impl Capability {
    pub const ALL: &'static [Self] = &[
        Self::Capabilities,
        Self::SessionStatus,
        Self::SessionLog,
        Self::SessionSummary,
        Self::ConfigSchema,
        Self::ConfigValidate,
        Self::SessionStart,
        Self::SessionControl,
        Self::TraceSummary,
        Self::EventsQuery,
        Self::EventDetail,
        Self::RenderView,
        Self::ViewSpec,
        Self::ArtifactsList,
        Self::ArtifactRead,
        Self::CheckpointVerify,
        Self::CheckpointRestore,
        Self::DialectSnapshot,
        Self::RawQuery,
        Self::GdbControl,
        Self::KnowledgeSearch,
        Self::KnowledgeGet,
        Self::RecipesList,
        Self::RecipeGet,
        Self::ExplainError,
        Self::RepoSearch,
        Self::RepoRead,
        Self::DesignContext,
        Self::ChangeImpact,
        Self::LowerInspect,
        Self::TestMap,
        Self::OracleInspect,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Capabilities => "simir.capabilities",
            Self::SessionStatus => "simir.session_status",
            Self::SessionLog => "simir.session_log",
            Self::SessionSummary => "simir.session_summary",
            Self::ConfigSchema => "simir.config_schema",
            Self::ConfigValidate => "simir.config_validate",
            Self::SessionStart => "simir.session_start",
            Self::SessionControl => "simir.session_control",
            Self::TraceSummary => "simir.trace_summary",
            Self::EventsQuery => "simir.events_query",
            Self::EventDetail => "simir.event_detail",
            Self::RenderView => "simir.render_view",
            Self::ViewSpec => "simir.view_spec",
            Self::ArtifactsList => "simir.artifacts_list",
            Self::ArtifactRead => "simir.artifact_read",
            Self::CheckpointVerify => "simir.checkpoint_verify",
            Self::CheckpointRestore => "simir.checkpoint_restore",
            Self::DialectSnapshot => "simir.dialect_snapshot",
            Self::RawQuery => "simir.trace_raw_query",
            Self::GdbControl => "simir.gdb_control",
            Self::KnowledgeSearch => "simir.knowledge_search",
            Self::KnowledgeGet => "simir.knowledge_get",
            Self::RecipesList => "simir.recipes_list",
            Self::RecipeGet => "simir.recipe_get",
            Self::ExplainError => "simir.explain_error",
            Self::RepoSearch => "simir.repo_search",
            Self::RepoRead => "simir.repo_read",
            Self::DesignContext => "simir.design_context",
            Self::ChangeImpact => "simir.change_impact",
            Self::LowerInspect => "simir.lower_inspect",
            Self::TestMap => "simir.test_map",
            Self::OracleInspect => "simir.oracle_inspect",
        }
    }

    /// Whether this capability is restricted to the local maintainer role profile.
    pub const fn is_maintainer_only(self) -> bool {
        matches!(
            self,
            Self::RepoSearch
                | Self::RepoRead
                | Self::DesignContext
                | Self::ChangeImpact
                | Self::LowerInspect
                | Self::TestMap
                | Self::OracleInspect
        )
    }
}

/// Capability profiles: user < developer < maintainer (local open-source role boundary).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilityProfile {
    User,
    Developer,
    Maintainer,
}

impl CapabilityProfile {
    pub const fn name(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Developer => "developer",
            Self::Maintainer => "maintainer",
        }
    }

    /// Whether the profile may call the capability.
    pub fn allows(self, capability: Capability) -> bool {
        match self {
            Self::Maintainer => true,
            Self::Developer => !capability.is_maintainer_only(),
            Self::User => {
                !capability.is_maintainer_only()
                    && !matches!(capability, Capability::RawQuery | Capability::GdbControl)
            }
        }
    }

    /// Whether the profile may issue a control action under `session_control`.
    pub const fn allows_action(self, action: ActionKind) -> bool {
        match action {
            ActionKind::GdbAttach | ActionKind::GdbDetach => {
                matches!(self, Self::Developer | Self::Maintainer)
            }
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ir::event::{AccessEvent, DomainTag};
    use isa::Privilege;

    #[test]
    fn access_record_json_is_exact() {
        let event = Event::Access(AccessEvent {
            seq: 7,
            pc: 0x8000_0000,
            kind: AccessKind::Load,
            addr: 0x1000_0000,
            width: 4,
            value: Some(18),
            attrs: MemoryAttrs::device(),
            domain: DomainTag::hart(Privilege::Machine),
        });
        let record = TraceRecord::from_event(&event);
        assert_eq!(
            record.to_json(),
            "{\"schema\":\"simir.trace.view/0.1\",\"seq\":7,\"pc\":2147483648,\"domain\":{\"kind\":\"hart\",\"privilege\":\"m\"},\"kind\":\"access\",\"access\":\"load\",\"addr\":268435456,\"width\":4,\"value\":18,\"attrs\":{\"cacheable\":false,\"shareable\":false,\"device\":true,\"secure\":false}}"
        );
        assert_eq!(record.to_json(), record.to_json());
        let row = record.to_row_json();
        assert!(row.starts_with("{\"seq\":7"));
        assert!(!row.contains("\"schema\":"));
    }

    #[test]
    fn commit_and_trap_records_preserve_typed_fields() {
        let instruction = isa::decode(0x0010_0293).unwrap();
        let commit = ir::event::CommitEvent {
            seq: 1,
            pc: 0x8000_0004,
            effects: ir::effects(&instruction),
            instruction,
            next_pc: 0x8000_0008,
            domain: DomainTag::hart(Privilege::Supervisor),
            rs1_rdata: 0,
            rs2_rdata: 0,
            rs3_rdata: 0,
            rd_wdata: 1,
        };
        let record = TraceRecord::from_event(&Event::Commit(commit));
        let json = record.to_json();
        assert!(json.contains("\"kind\":\"commit\""));
        assert!(json.contains("\"insn\":\"0x00100293\""));
        assert!(json.contains("\"insn_text\":"));
        assert!(json.contains("\"regs\":{\"rs1\":0,\"rs2\":0,\"rs3\":0,\"rd\":1}"));
        assert!(json.contains("\"domain\":{\"kind\":\"hart\",\"privilege\":\"s\"}"));

        let trap = ir::event::TrapEvent {
            seq: 2,
            pc: 0x8000_0008,
            cause: 2,
            tval: 0xffff_ffff,
            epc: 0x8000_0008,
            next_pc: 0x8000_0100,
            insn: None,
            domain: DomainTag::accelerator(3),
        };
        let id = TraceRecord::from_event(&Event::Trap(trap));
        let json = id.to_json();
        assert!(json.contains("\"kind\":\"trap\""));
        assert!(json.contains("\"cause\":2"));
        assert!(json.contains("\"insn\":null"));
        assert!(json.contains("\"domain\":{\"kind\":\"accelerator\",\"dma_id\":3}"));
    }

    #[test]
    fn selection_and_view_spec_json_is_stable() {
        let selection = SelectionSpec {
            seq: Some(SeqRange {
                from: Some(10),
                to: Some(20),
            }),
            filter: TraceFilter {
                layers: crate::filter::LAYER_IR,
                categories: crate::filter::CAT_DECODE,
                from: Some(10),
                to: Some(20),
                sample: 1,
            },
            event_seqs: vec![11, 12],
            tracks: vec!["hart0".to_string()],
            label: Some("leaf \"x\"".to_string()),
            raw_required: true,
        };
        assert_eq!(
            selection.to_json(),
            "{\"schema\":\"simir.trace.view/0.1\",\"seq\":{\"from\":10,\"to\":20},\"filter\":{\"layers\":1,\"categories\":1,\"from\":10,\"to\":20,\"sample\":1},\"event_seqs\":[11,12],\"tracks\":[\"hart0\"],\"label\":\"leaf \\\"x\\\"\",\"raw_required\":true}"
        );

        let mut params = BTreeMap::new();
        params.insert("depth".to_string(), "128".to_string());
        params.insert("mode".to_string(), "raw".to_string());
        let view = ViewSpec {
            view: ViewKind::CallStack,
            title: "Stack".to_string(),
            selection: SelectionSpec::default(),
            params,
        };
        let json = view.to_json();
        assert!(json.contains("\"view\":\"call_stack\""));
        assert!(json.contains("\"params\":{\"depth\":\"128\",\"mode\":\"raw\"}"));
        assert!(view.selection.raw_required);
    }

    #[test]
    fn actions_are_state_gated_and_serialized() {
        let pause = ActionSpec {
            action: ActionKind::Pause,
            enabled: true,
            requires_paused: false,
            destructive: false,
            reason: None,
        };
        assert!(pause.is_available_in(SessionState::Running));
        assert!(!pause.is_available_in(SessionState::Paused));
        assert_eq!(
            pause.to_json(),
            "{\"schema\":\"simir.trace.view/0.1\",\"action\":\"pause\",\"enabled\":true,\"requires_paused\":false,\"destructive\":false,\"reason\":null}"
        );
        assert!(action_allowed(ActionKind::DumpStop, SessionState::Dumping));
        assert!(!action_allowed(ActionKind::GdbDetach, SessionState::Paused));
    }

    #[test]
    fn evidence_and_capability_profiles_are_stable() {
        assert_eq!(
            EvidenceRef::Event { seq: 4 }.to_json(),
            "{\"schema\":\"simir.trace.view/0.1\",\"kind\":\"event\",\"seq\":4}"
        );
        assert_eq!(
            EvidenceRef::SessionLog { cursor: None }.to_json(),
            "{\"schema\":\"simir.trace.view/0.1\",\"kind\":\"session_log\",\"cursor\":null}"
        );
        assert_eq!(CapabilityProfile::User.name(), "user");
        assert_eq!(CapabilityProfile::Developer.name(), "developer");
        assert!(CapabilityProfile::User.allows(Capability::SessionStatus));
        assert!(CapabilityProfile::User.allows(Capability::ViewSpec));
        assert!(CapabilityProfile::User.allows(Capability::KnowledgeSearch));
        assert!(CapabilityProfile::User.allows(Capability::ExplainError));
        assert!(Capability::KnowledgeSearch.name() == "simir.knowledge_search");
        assert!(!CapabilityProfile::User.allows(Capability::RawQuery));
        assert!(!CapabilityProfile::User.allows(Capability::GdbControl));
        assert!(CapabilityProfile::Developer.allows(Capability::RawQuery));
        assert!(CapabilityProfile::Developer.allows(Capability::GdbControl));
        assert_eq!(Capability::SessionStatus.name(), "simir.session_status");
        assert_eq!(DEFAULT_PAGE_ROWS, 256);
        assert_eq!(MAX_PAGE_ROWS, 4096);
        assert_eq!(TOOL_RESULT_SCHEMA_ID, "simir.mcp.result/0.1");
    }

    #[test]
    fn mcp_catalog_and_action_profiles_are_closed() {
        assert_eq!(Capability::ALL.len(), 32);
        assert_eq!(ActionKind::ALL.len(), 10);
        let mut names = std::collections::BTreeSet::new();
        for capability in Capability::ALL {
            assert!(names.insert(capability.name()));
            assert!(CapabilityProfile::Maintainer.allows(*capability));
            assert_eq!(
                CapabilityProfile::Developer.allows(*capability),
                !capability.is_maintainer_only()
            );
            if !CapabilityProfile::Developer.allows(*capability) {
                assert!(!CapabilityProfile::User.allows(*capability));
            }
        }
        assert_eq!(names.len(), 32);
        for action in ActionKind::ALL {
            assert!(CapabilityProfile::Maintainer.allows_action(*action));
            assert!(CapabilityProfile::Developer.allows_action(*action));
        }
        assert!(CapabilityProfile::Maintainer.allows_action(ActionKind::GdbAttach));
        assert!(CapabilityProfile::Maintainer.allows_action(ActionKind::GdbDetach));
        assert!(CapabilityProfile::User.allows_action(ActionKind::Pause));
        assert!(CapabilityProfile::User.allows_action(ActionKind::Checkpoint));
        assert!(CapabilityProfile::User.allows_action(ActionKind::RestoreCheckpoint));
        assert!(!CapabilityProfile::User.allows_action(ActionKind::GdbAttach));
        assert!(!CapabilityProfile::User.allows_action(ActionKind::GdbDetach));
    }

    #[test]
    fn page_and_error_contracts_are_model_friendly_and_stable() {
        let page = PageSpec::bounded(0, Some("c1".to_string()));
        assert_eq!(page.limit, 1);
        assert_eq!(page.to_json(), "{\"limit\":1,\"cursor\":\"c1\"}");
        assert_eq!(PageSpec::bounded(99_999, None).limit, MAX_PAGE_ROWS);
        let info = PageInfo {
            returned: 3,
            next_cursor: Some("c2".to_string()),
            truncated: true,
            sampled: false,
            total: Some(42),
        };
        assert_eq!(
            info.to_json(),
            "{\"returned\":3,\"next_cursor\":\"c2\",\"truncated\":true,\"sampled\":false,\"total\":42}"
        );
        let err = TraceError::new(ErrorCode::NotAllowed, "user cannot call raw query")
            .with_hint("use simir.events_query or switch to the developer profile");
        assert_eq!(
            err.to_json(),
            "{\"schema\":\"simir.trace.view/0.1\",\"code\":\"not_allowed\",\"message\":\"user cannot call raw query\",\"hint\":\"use simir.events_query or switch to the developer profile\"}"
        );
        assert_eq!(ErrorCode::StaleCursor.name(), "stale_cursor");
        assert_eq!(ErrorCode::NoEvidence.name(), "no_evidence");
        assert_eq!(ErrorCode::VersionMismatch.name(), "version_mismatch");
        assert_eq!(
            PageInfo {
                returned: 0,
                next_cursor: None,
                truncated: false,
                sampled: true,
                total: None,
            }
            .to_json(),
            "{\"returned\":0,\"next_cursor\":null,\"truncated\":false,\"sampled\":true,\"total\":null}"
        );
    }
    #[test]
    fn workbench_state_serializes_spatial_and_raw_visibility() {
        let view = ViewSpec {
            view: ViewKind::Timeline,
            title: "timeline view".into(),
            selection: SelectionSpec::default(),
            params: BTreeMap::new(),
        };
        let state = WorkbenchState {
            session: "demo".into(),
            view,
            viewport: ViewportState {
                clock_domain: Some("step".into()),
                seq: Some(SeqRange {
                    from: Some(10),
                    to: Some(20),
                }),
                lanes: vec!["lane-0".into()],
                follow_live: false,
            },
            selection: SelectionSpec::default(),
            raw_visible: true,
            pinned_lanes: vec!["lane-0".into()],
            bookmarks: vec![Bookmark {
                id: "b1".into(),
                label: "boot".into(),
                seq: 12,
                lane: Some("lane-0".into()),
            }],
            breakpoints: vec![BreakpointSpec {
                id: "bp1".into(),
                addr: 0x1000,
                status: BreakpointStatus::Pending,
            }],
        };
        let json = state.to_json();
        assert!(json.contains("\"raw_visible\":true"));
        assert!(json.contains("\"follow_live\":false"));
        assert!(json.contains("\"bookmarks\":[{\"schema\""));
        assert!(json.contains("\"status\":\"pending\""));
        assert!(json.contains("\"pinned_lanes\":[\"lane-0\"]"));
    }
}
