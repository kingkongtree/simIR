// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! GDB Remote Serial Protocol server leaf (ADR 0012).
//!
//! Binds loopback TCP (127.0.0.1), accepts one client, and serves a debugger view over the
//! same `Machine`/`SmpMachine` seams as the CLI:
//!
//! - Registers: `g`/`G`, `p`/`P` cover x0..x31, pc, and the common implemented CSRs exposed
//!   in `target.xml` (`qXfer:features:read`). CSR access goes through the debugger CSR seam
//!   (privilege/FP/TVM bypass, read-only/WARL preserved).
//! - Memory: `m`/`M` (<= 1024 bytes) default to virtual addresses via the active hart's
//!   read-only page-table walk (no A/D write-back) and fall back to physical RAM + safe MMIO
//!   peeks; `monitor phys`/`monitor virt` switch. Writing only ever targets RAM.
//! - Execution: `s`/`S`, `c`/`C`, `vCont` subset (`c`/`C`/`s`/`S` with optional thread),
//!   Ctrl-C (`SIGINT`), exit (`Wxx`). Traps stop the whole machine with a mapped signal
//!   (`mcause` based); `monitor traps off` lets the guest handle them.
//! - SMP: all-stop; every stop names the triggering thread (`thread:<tid>`, tid = hart+1),
//!   `qC` reports the current thread, `qThreadExtraInfo` describes per-hart stop reasons
//!   and annotates `sym=<name>+0x<off>` / `loc=<file>:<line>` when symbols are loaded.
//! - Breakpoints: `Z0`/`z0` tracked by address (memory untouched).
//! - Symbols (ADR 0016): the target ELF's `.symtab`/`.dynsym` and optional `--symbols`
//!   layers feed `monitor sym <addr>`, `monitor syms [filter]`, `monitor break <name>`,
//!   and `monitor line <addr>`; minimal DWARF `.debug_line` gives addr -> file:line.
//!
//! No external crates, no runtime switches: the client supplies addresses and symbol
//! resolution stays in `elfsym` (zero-dependency ELF/DWARF byte parsing).

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

use hart::{AccessKind, CsrError, Hart, State, TrapInfo};
use isa::{CsrAddr, Reg};
use machine::{Machine, Memory, SmpMachine, StepOutcome};

use crate::debugger::elfsym::Symbols;
use crate::debugger::rsp;

/// Maximum bytes per `m`/`M` request; larger requests are answered `E14`.
pub(crate) const MAX_MEMORY_CHUNK: usize = 1024;
/// x0..x31 plus pc.
const ARCH_REGISTER_COUNT: usize = 33;
const PAGE_SIZE: u64 = 4096;
const HEX: &[u8; 16] = b"0123456789abcdef";

// GNU GDB signal numbers (include/gdb/signals.def).
const SIGINT: u8 = 2;
const SIGILL: u8 = 4;
const SIGTRAP: u8 = 5;
const SIGBUS: u8 = 7;
const SIGSEGV: u8 = 11;

/// Core register names matching gdb's riscv target description (ABI names so
/// `info registers a0` and `p $mepc`-style queries work with the XML below).
const CORE_REG_NAMES: [&str; 32] = [
    "zero", "ra", "sp", "gp", "tp", "t0", "t1", "t2", "s0", "s1", "a0", "a1", "a2", "a3", "a4",
    "a5", "a6", "a7", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9", "s10", "s11", "t3", "t4",
    "t5", "t6",
];

/// Common implemented CSRs exposed in `target.xml` (`org.gnu.gdb.riscv.csr`). Register
/// numbers start at 33 (right after pc); `p`/`P` route through the debugger CSR seam.
const CSR_REGS: &[(&str, u16)] = &[
    ("fflags", 0x001),
    ("frm", 0x002),
    ("fcsr", 0x003),
    ("sstatus", 0x100),
    ("sie", 0x104),
    ("stvec", 0x105),
    ("scounteren", 0x106),
    ("sscratch", 0x140),
    ("sepc", 0x141),
    ("scause", 0x142),
    ("stval", 0x143),
    ("sip", 0x144),
    ("satp", 0x180),
    ("mstatus", 0x300),
    ("misa", 0x301),
    ("medeleg", 0x302),
    ("mideleg", 0x303),
    ("mie", 0x304),
    ("mtvec", 0x305),
    ("mcounteren", 0x306),
    ("menvcfg", 0x30a),
    ("mcountinhibit", 0x320),
    ("mscratch", 0x340),
    ("mepc", 0x341),
    ("mcause", 0x342),
    ("mtval", 0x343),
    ("mip", 0x344),
    ("pmpcfg0", 0x3a0),
    ("pmpcfg2", 0x3a2),
    ("pmpaddr0", 0x3b0),
    ("pmpaddr1", 0x3b1),
    ("pmpaddr2", 0x3b2),
    ("pmpaddr3", 0x3b3),
    ("pmpaddr4", 0x3b4),
    ("pmpaddr5", 0x3b5),
    ("pmpaddr6", 0x3b6),
    ("pmpaddr7", 0x3b7),
    ("pmpaddr8", 0x3b8),
    ("pmpaddr9", 0x3b9),
    ("pmpaddr10", 0x3ba),
    ("pmpaddr11", 0x3bb),
    ("pmpaddr12", 0x3bc),
    ("pmpaddr13", 0x3bd),
    ("pmpaddr14", 0x3be),
    ("pmpaddr15", 0x3bf),
    ("mcycle", 0xb00),
    ("minstret", 0xb02),
    ("mvendorid", 0xf11),
    ("marchid", 0xf12),
    ("mimpid", 0xf13),
    ("mhartid", 0xf14),
];
const REGISTER_COUNT: usize = ARCH_REGISTER_COUNT + CSR_REGS.len();
const REGISTER_HEX_LEN: usize = REGISTER_COUNT * 16;

/// Connected target behind the RSP server.
pub(crate) enum Target {
    Single(Box<Machine>),
    Smp(Box<SmpMachine>),
}

impl Target {
    /// Restore a checkpoint into the connected target (same fail-closed rules as `run`).
    pub(crate) fn restore_checkpoint(
        &mut self,
        bytes: &[u8],
    ) -> Result<(), machine::CheckpointError> {
        match self {
            Target::Single(machine) => machine.restore_checkpoint(bytes),
            Target::Smp(machine) => machine.restore_checkpoint(bytes),
        }
    }

    /// Save the current (stopped) state as a checkpoint container; `debug --checkpoint-out`
    /// persists this when the session ends, so a breakpoint stop can be resumed later.
    pub(crate) fn save_checkpoint(&self) -> Result<Vec<u8>, machine::CheckpointError> {
        match self {
            Target::Single(machine) => machine.save_checkpoint(),
            Target::Smp(machine) => machine.save_checkpoint(),
        }
    }

    /// Cumulative steps, traps and boot/first-hart pc for checkpoint reporting.
    pub(crate) fn position(&self) -> (u64, u64, u64) {
        match self {
            Target::Single(machine) => (machine.steps(), machine.traps(), machine.state().pc()),
            Target::Smp(machine) => (
                machine.steps(),
                machine.traps(),
                machine.state(0).map(|state| state.pc()).unwrap_or(0),
            ),
        }
    }
}

/// Bind 127.0.0.1, accept one client and serve it until `D`, `k` or EOF.
///
/// The listening address is printed to stderr after a successful bind; with `--port 0` the
/// printed port is the OS-assigned one, which loopback tests and users parse. The target is
/// returned once the session ends so the CLI can persist `--checkpoint-out` at the last stop.
pub(crate) fn serve(target: Target, port: u16, symbols: Symbols) -> std::io::Result<Target> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let addr = listener.local_addr()?;
    eprintln!("simir: gdb server listening on {addr}");
    let (stream, _peer) = listener.accept()?;
    let mut session = Session::new(target, symbols);
    session.run(stream)?;
    Ok(session.target)
}

enum Flow {
    Continue,
    Stop,
}

enum Interrupt {
    None,
    CtrlC,
    Disconnected,
}

/// Per-hart stop reason (all-stop: one hart triggers, the others read `AllStop`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum StopReason {
    Stopped,
    Step,
    Breakpoint,
    Trap(TrapInfo),
    Interrupt,
    AllStop,
    Exited(u32),
}

struct Session {
    target: Target,
    /// Hart selected by `Hg`; general operations and fallback for step/continue use it.
    /// `None` means hart 0 for register access.
    selected: Option<u32>,
    /// Hart selected by `Hc` for step/continue; `None` defers to `selected`. Keeping it
    /// separate means `Hc-1` never drops an `Hg` selection.
    continue_selected: Option<u32>,
    /// Software breakpoint addresses. The stub never patches guest memory; a stop is
    /// reported (`T05thread:<tid>;swbreak:;`) when the next executed pc is one of these.
    breakpoints: BTreeSet<u64>,
    /// Breakpoints armed by `monitor break <name>` (a subset of `breakpoints`). GDB
    /// clients do not know about them, so stops report plain SIGTRAP instead of `swbreak`
    /// (a `swbreak` stop at an unknown pc is treated as spurious and auto-resumed).
    symbol_breakpoints: BTreeSet<u64>,
    /// Virtual-address memory mode (default true); `monitor phys` switches to physical.
    virtual_memory: bool,
    /// Stop on guest traps (default true); `monitor traps off` lets the guest handle them.
    trap_stops: bool,
    stops: Vec<StopReason>,
    /// Hart index of the most recent stop (used by `qC`/Ctrl-C when nothing is selected).
    last_tid: u32,
    /// Last stop reply payload (T/W packet), returned for `?`.
    last_stop: String,
    /// Layered ELF symbols for monitor queries and stop annotations.
    symbols: Symbols,
}

impl Session {
    fn new(target: Target, symbols: Symbols) -> Self {
        let harts = match &target {
            Target::Single(_) => 1,
            Target::Smp(machine) => machine.hart_count() as u32,
        };
        Session {
            target,
            selected: None,
            continue_selected: None,
            breakpoints: BTreeSet::new(),
            symbol_breakpoints: BTreeSet::new(),
            virtual_memory: true,
            trap_stops: true,
            stops: vec![StopReason::Stopped; harts as usize],
            last_tid: 0,
            last_stop: stop_reply(SIGTRAP, 0, false),
            symbols,
        }
    }

    fn run(&mut self, mut stream: TcpStream) -> std::io::Result<()> {
        let mut pending = Vec::new();
        loop {
            let Some(frame) = read_frame(&mut stream, &mut pending)? else {
                return Ok(());
            };
            let payload = match rsp::decode_packet(&frame) {
                Ok(payload) => payload,
                Err(_error) => {
                    stream.write_all(b"-")?;
                    stream.flush()?;
                    continue;
                }
            };
            // `k` is not acknowledged and expects no further communication (RSP).
            if payload.as_slice() == b"k" {
                return Ok(());
            }
            stream.write_all(b"+")?;
            match self.handle(&mut stream, &payload)? {
                Flow::Continue => stream.flush()?,
                Flow::Stop => {
                    stream.flush()?;
                    return Ok(());
                }
            }
        }
    }

    fn handle(&mut self, stream: &mut TcpStream, payload: &[u8]) -> std::io::Result<Flow> {
        // `X` carries raw binary bytes by design; it is not implemented, so answer the
        // unsupported/empty packet instead of rejecting it as malformed UTF-8 (`E01`).
        if payload.first() == Some(&b'X') {
            self.reply(stream, b"")?;
            return Ok(Flow::Continue);
        }
        let Ok(text) = std::str::from_utf8(payload) else {
            self.reply(stream, b"E01")?;
            return Ok(Flow::Continue);
        };
        let Some(&first) = text.as_bytes().first() else {
            self.reply(stream, b"")?;
            return Ok(Flow::Continue);
        };
        match first {
            b'?' => {
                let reply = self.last_stop.clone();
                self.reply(stream, reply.as_bytes())?;
            }
            b'D' => {
                self.reply(stream, b"OK")?;
                return Ok(Flow::Stop);
            }
            b'g' if text.len() == 1 => {
                let hart = self.active_hart();
                match self.read_registers(hart) {
                    Some(values) => self.reply(stream, &values)?,
                    None => self.reply(stream, b"E01")?,
                }
            }
            b'G' => {
                let hart = self.active_hart();
                let reply = match parse_register_values(&payload[1..]) {
                    Some(values) if self.write_registers(hart, &values) => b"OK".to_vec(),
                    _ => b"E01".to_vec(),
                };
                self.reply(stream, &reply)?;
            }
            b'p' => {
                let reply = self.read_register(&text[1..]);
                self.reply(stream, &reply)?;
            }
            b'P' => {
                let reply = self.write_register(&text[1..]);
                self.reply(stream, &reply)?;
            }
            b'm' => {
                let reply = self.read_memory(&text[1..]);
                self.reply(stream, &reply)?;
            }
            b'M' => {
                let reply = self.write_memory(&text[1..]);
                self.reply(stream, &reply)?;
            }
            b's' | b'S' => {
                let (tail, hart) = if first == b'S' {
                    match parse_signal_tail(&text[1..]) {
                        Ok(addr) => (
                            addr.map(|value| format!("{value:x}")).unwrap_or_default(),
                            self.continue_hart(),
                        ),
                        Err(()) => {
                            self.reply(stream, b"E01")?;
                            return Ok(Flow::Continue);
                        }
                    }
                } else {
                    (text[1..].to_string(), self.continue_hart())
                };
                let reply = self.single_step_for(hart, &tail);
                self.reply(stream, &reply)?;
            }
            b'c' | b'C' => {
                let parsed = if first == b'C' {
                    parse_signal_tail(&text[1..])
                } else {
                    parse_resume_addr(&text[1..])
                };
                let addr = match parsed {
                    Ok(addr) => addr,
                    Err(()) => {
                        self.reply(stream, b"E01")?;
                        return Ok(Flow::Continue);
                    }
                };
                let hart = self.continue_hart();
                if let Some(addr) = addr
                    && !self.set_pc(hart, addr)
                {
                    self.reply(stream, b"E01")?;
                } else {
                    match self.continue_target(stream, None)? {
                        Some(reply) => self.reply(stream, reply.as_bytes())?,
                        None => return Ok(Flow::Stop),
                    }
                }
            }
            b'v' => {
                if text == "vCont?" {
                    self.reply(stream, b"vCont;c;C;s;S")?;
                } else if let Some(plan) = parse_vcont(text, self.hart_count()) {
                    match plan.kind {
                        ResumeKind::Step => {
                            let hart = plan.hart.unwrap_or_else(|| self.continue_hart());
                            let reply = self.single_step_for(hart, "");
                            self.reply(stream, &reply)?;
                        }
                        ResumeKind::Continue => match self.continue_target(stream, plan.hart)? {
                            Some(reply) => self.reply(stream, reply.as_bytes())?,
                            None => return Ok(Flow::Stop),
                        },
                    }
                } else {
                    self.reply(stream, b"")?;
                }
            }
            b'Z' => {
                let reply = self.breakpoint_packet(text, true);
                self.reply(stream, &reply)?;
            }
            b'z' => {
                let reply = self.breakpoint_packet(text, false);
                self.reply(stream, &reply)?;
            }
            b'H' => {
                let reply = self.thread_packet(text);
                self.reply(stream, &reply)?;
            }
            b'T' => {
                let reply = self.thread_alive(text);
                self.reply(stream, &reply)?;
            }
            b'q' => {
                let reply = self.query_packet(text);
                self.reply(stream, &reply)?;
            }
            _ => self.reply(stream, b"")?,
        }
        Ok(Flow::Continue)
    }

    fn reply(&self, stream: &mut TcpStream, payload: &[u8]) -> std::io::Result<()> {
        let wire = rsp::encode_packet(payload)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        stream.write_all(&wire)
    }

    fn hart_count(&self) -> u32 {
        match &self.target {
            Target::Single(_) => 1,
            Target::Smp(machine) => machine.hart_count() as u32,
        }
    }

    fn active_hart(&self) -> u32 {
        self.selected.unwrap_or(0)
    }

    /// Hart used by step/continue commands (`Hc`, falling back to `Hg`).
    fn continue_hart(&self) -> u32 {
        self.continue_selected.or(self.selected).unwrap_or(0)
    }

    fn current_tid(&self) -> u32 {
        self.selected
            .or(self.continue_selected)
            .unwrap_or(self.last_tid)
            + 1
    }

    fn hart_mut(&mut self, hart: u32) -> Option<&mut Hart> {
        match &mut self.target {
            Target::Single(machine) if hart == 0 => Some(machine.hart_mut()),
            Target::Single(_) => None,
            Target::Smp(machine) => machine.hart_mut(hart),
        }
    }

    fn state(&self, hart: u32) -> Option<&State> {
        match &self.target {
            Target::Single(machine) if hart == 0 => Some(machine.state()),
            Target::Single(_) => None,
            Target::Smp(machine) => machine.state(hart),
        }
    }

    fn memory(&self) -> &Memory {
        match &self.target {
            Target::Single(machine) => machine.memory(),
            Target::Smp(machine) => machine.memory(),
        }
    }

    fn memory_mut(&mut self) -> &mut Memory {
        match &mut self.target {
            Target::Single(machine) => machine.memory_mut(),
            Target::Smp(machine) => machine.memory_mut(),
        }
    }

    fn read_registers(&self, hart: u32) -> Option<Vec<u8>> {
        let state = self.state(hart)?;
        let mut out = Vec::with_capacity(REGISTER_HEX_LEN);
        for index in 0..32u8 {
            let reg = Reg::new(index).expect("x0..x31 are valid registers");
            push_hex_le64(&mut out, state.read_x(reg));
        }
        push_hex_le64(&mut out, state.pc());
        for &(_, addr) in CSR_REGS {
            let value = state.debug_csr_read(CsrAddr(addr)).ok()?;
            push_hex_le64(&mut out, value);
        }
        Some(out)
    }

    fn write_registers(&mut self, hart: u32, values: &[u64]) -> bool {
        if values.len() != REGISTER_COUNT {
            return false;
        }
        let Some(state) = self.state(hart) else {
            return false;
        };
        // Validate CSR writes on a clone first so `G` stays all-or-nothing. Read-only
        // CSRs are echoed back unchanged by clients, which is tolerated as a no-op.
        let mut probe = state.clone();
        for (offset, &(_, addr)) in CSR_REGS.iter().enumerate() {
            let value = values[ARCH_REGISTER_COUNT + offset];
            match probe.debug_csr_write(CsrAddr(addr), value) {
                Ok(()) => {}
                Err(CsrError::ReadOnly(_))
                    if probe.debug_csr_read(CsrAddr(addr)).ok() == Some(value) => {}
                Err(_) => return false,
            }
        }
        let Some(hart_ref) = self.hart_mut(hart) else {
            return false;
        };
        for index in 1..32u8 {
            let reg = Reg::new(index).expect("x1..x31 are valid registers");
            hart_ref.write_register(reg, values[index as usize]);
        }
        hart_ref.set_pc(values[32]);
        for (offset, &(_, addr)) in CSR_REGS.iter().enumerate() {
            match hart_ref.debug_csr_write(CsrAddr(addr), values[ARCH_REGISTER_COUNT + offset]) {
                Ok(()) | Err(CsrError::ReadOnly(_)) => {}
                Err(_) => return false,
            }
        }
        true
    }

    fn read_register(&self, tail: &str) -> Vec<u8> {
        let Some(regno) = parse_hex_u64(tail) else {
            return b"E01".to_vec();
        };
        let hart = self.active_hart();
        let Some(state) = self.state(hart) else {
            return b"E01".to_vec();
        };
        let value = match regno {
            0..=31 => state.read_x(Reg::new(regno as u8).expect("x0..x31")),
            32 => state.pc(),
            n => {
                let Ok(index) = usize::try_from(n - ARCH_REGISTER_COUNT as u64) else {
                    return b"E01".to_vec();
                };
                let Some(&(_, addr)) = CSR_REGS.get(index) else {
                    return b"E01".to_vec();
                };
                match state.debug_csr_read(CsrAddr(addr)) {
                    Ok(value) => value,
                    Err(_) => return b"E01".to_vec(),
                }
            }
        };
        let mut out = Vec::with_capacity(16);
        push_hex_le64(&mut out, value);
        out
    }

    fn write_register(&mut self, tail: &str) -> Vec<u8> {
        let Some((regno_text, value_text)) = tail.split_once('=') else {
            return b"E01".to_vec();
        };
        let Some(regno) = parse_hex_u64(regno_text) else {
            return b"E01".to_vec();
        };
        let Some(value) = parse_hex_u64_le(value_text.as_bytes()) else {
            return b"E01".to_vec();
        };
        let hart = self.active_hart();
        let ok = match regno {
            0 => true,
            1..=31 => match self.hart_mut(hart) {
                Some(hart_ref) => {
                    let reg = Reg::new(regno as u8).expect("x1..x31 are valid registers");
                    hart_ref.write_register(reg, value);
                    true
                }
                None => false,
            },
            32 => self.set_pc(hart, value),
            n => {
                let Ok(index) = usize::try_from(n - ARCH_REGISTER_COUNT as u64) else {
                    return b"E01".to_vec();
                };
                let Some(&(_, addr)) = CSR_REGS.get(index) else {
                    return b"E01".to_vec();
                };
                match self.hart_mut(hart) {
                    Some(hart_ref) => hart_ref.debug_csr_write(CsrAddr(addr), value).is_ok(),
                    None => false,
                }
            }
        };
        if ok { b"OK".to_vec() } else { b"E01".to_vec() }
    }

    fn set_pc(&mut self, hart: u32, pc: u64) -> bool {
        match self.hart_mut(hart) {
            Some(hart_ref) => {
                hart_ref.set_pc(pc);
                true
            }
            None => false,
        }
    }

    fn read_memory(&mut self, tail: &str) -> Vec<u8> {
        let Some((addr_text, len_text)) = tail.split_once(',') else {
            return b"E01".to_vec();
        };
        let (Some(addr), Some(len)) = (parse_hex_u64(addr_text), parse_hex_u64(len_text)) else {
            return b"E01".to_vec();
        };
        let Ok(len) = usize::try_from(len) else {
            return b"E14".to_vec();
        };
        if len == 0 {
            return Vec::new();
        }
        if len > MAX_MEMORY_CHUNK {
            return b"E14".to_vec();
        }
        let mut buffer = vec![0u8; len];
        if self.virtual_memory {
            let Some(state) = self.state(self.active_hart()).cloned() else {
                return b"E14".to_vec();
            };
            let mut done = 0usize;
            while done < len {
                let Some(va) = addr.checked_add(done as u64) else {
                    return b"E14".to_vec();
                };
                // Translate in 4-byte-aligned pieces so a chunk never straddles a page
                // boundary or a 4-byte PMP entry (PMP uses partial-overlap rejection).
                let to_page = (PAGE_SIZE - (va & (PAGE_SIZE - 1))) as usize;
                let to_word = 4 - (va & 3) as usize;
                let chunk = (len - done).min(to_page).min(to_word);
                let Ok(pa) =
                    state.debug_translate(va, chunk as u64, AccessKind::Load, self.memory_mut())
                else {
                    return b"E14".to_vec();
                };
                if self
                    .memory()
                    .debug_read(pa, &mut buffer[done..done + chunk])
                    .is_err()
                {
                    return b"E14".to_vec();
                }
                done += chunk;
            }
        } else if self.memory().debug_read(addr, &mut buffer).is_err() {
            return b"E14".to_vec();
        }
        let mut out = Vec::with_capacity(len * 2);
        for byte in buffer {
            out.push(HEX[usize::from(byte >> 4)]);
            out.push(HEX[usize::from(byte & 0x0f)]);
        }
        out
    }

    fn write_memory(&mut self, tail: &str) -> Vec<u8> {
        let Some((head, data)) = tail.split_once(':') else {
            return b"E01".to_vec();
        };
        let Some((addr_text, len_text)) = head.split_once(',') else {
            return b"E01".to_vec();
        };
        let (Some(addr), Some(len)) = (parse_hex_u64(addr_text), parse_hex_u64(len_text)) else {
            return b"E01".to_vec();
        };
        let Ok(len) = usize::try_from(len) else {
            return b"E14".to_vec();
        };
        if len > MAX_MEMORY_CHUNK {
            return b"E14".to_vec();
        }
        let Some(bytes) = decode_hex(data) else {
            return b"E01".to_vec();
        };
        if bytes.len() != len {
            return b"E01".to_vec();
        }
        if self.virtual_memory {
            let Some(state) = self.state(self.active_hart()).cloned() else {
                return b"E14".to_vec();
            };
            // Translate and validate every 4-byte-aligned piece before mutating (all-or-nothing).
            let mut chunks = Vec::new();
            let mut done = 0usize;
            while done < len {
                let Some(va) = addr.checked_add(done as u64) else {
                    return b"E14".to_vec();
                };
                // Same 4-byte-aligned pieces as reads: PMP entries have 4-byte granularity.
                let to_page = (PAGE_SIZE - (va & (PAGE_SIZE - 1))) as usize;
                let to_word = 4 - (va & 3) as usize;
                let chunk = (len - done).min(to_page).min(to_word);
                let Ok(pa) =
                    state.debug_translate(va, chunk as u64, AccessKind::Store, self.memory_mut())
                else {
                    return b"E14".to_vec();
                };
                let mut probe = vec![0u8; chunk];
                if self.memory().ram_read(pa, &mut probe).is_err() {
                    return b"E14".to_vec();
                }
                chunks.push((pa, done, chunk));
                done += chunk;
            }
            for (pa, offset, chunk) in chunks {
                if self
                    .memory_mut()
                    .ram_write(pa, &bytes[offset..offset + chunk])
                    .is_err()
                {
                    return b"E14".to_vec();
                }
            }
        } else if self.memory_mut().ram_write(addr, &bytes).is_err() {
            return b"E14".to_vec();
        }
        b"OK".to_vec()
    }

    fn single_step_for(&mut self, hart: u32, tail: &str) -> Vec<u8> {
        if !tail.is_empty() {
            let Some(addr) = parse_hex_u64(tail) else {
                return b"E01".to_vec();
            };
            if !self.set_pc(hart, addr) {
                return b"E01".to_vec();
            }
        }
        let outcome = match &mut self.target {
            Target::Single(machine) => machine.step(),
            Target::Smp(machine) => match machine.step_hart(hart) {
                Some(outcome) => outcome,
                None => return b"E01".to_vec(),
            },
        };
        match outcome {
            StepOutcome::Exited(code) => self.exit_stop(code).into_bytes(),
            StepOutcome::Retired | StepOutcome::Halted => self
                .complete_stop(hart, StopReason::Step, SIGTRAP, false)
                .into_bytes(),
            StepOutcome::Trapped => {
                let info = self.state(hart).map(|state| state.trap_info());
                if self.trap_stops
                    && let Some(info) = info
                {
                    let sig = trap_signal(&info);
                    self.complete_stop(hart, StopReason::Trap(info), sig, false)
                        .into_bytes()
                } else {
                    self.complete_stop(hart, StopReason::Step, SIGTRAP, false)
                        .into_bytes()
                }
            }
        }
    }

    fn exit_stop(&mut self, code: u32) -> String {
        self.stops.fill(StopReason::Exited(code));
        let reply = format!("W{code:02x}");
        self.last_stop = reply.clone();
        reply
    }

    /// Publish an all-stop: `trigger` gets `reason`, every other hart reads `AllStop`, and
    /// the last-stop payload/thread are updated for `?` and `qC`.
    fn complete_stop(
        &mut self,
        trigger: u32,
        reason: StopReason,
        sig: u8,
        swbreak: bool,
    ) -> String {
        for (index, slot) in self.stops.iter_mut().enumerate() {
            *slot = if index as u32 == trigger {
                reason.clone()
            } else {
                StopReason::AllStop
            };
        }
        if trigger < self.hart_count() {
            self.last_tid = trigger;
        }
        let reply = stop_reply(sig, trigger, swbreak);
        self.last_stop = reply.clone();
        reply
    }

    /// Hart and pc that would next execute at a tracked breakpoint, if any.
    fn breakpoint_at_next(&self, harts: Option<u32>) -> Option<(u32, u64)> {
        match &self.target {
            Target::Single(machine) => {
                let pc = machine.state().pc();
                self.breakpoints.contains(&pc).then_some((0, pc))
            }
            Target::Smp(machine) => {
                let hart = harts.unwrap_or_else(|| machine.next_hart());
                machine
                    .state(hart)
                    .filter(|state| self.breakpoints.contains(&state.pc()))
                    .map(|state| (hart, state.pc()))
            }
        }
    }

    fn breakpoint_hit_after_step(&self, hart: u32) -> Option<(u32, u64)> {
        self.state(hart)
            .filter(|state| self.breakpoints.contains(&state.pc()))
            .map(|state| (hart, state.pc()))
    }

    fn continue_target(
        &mut self,
        stream: &mut TcpStream,
        harts: Option<u32>,
    ) -> std::io::Result<Option<String>> {
        stream.set_nonblocking(true)?;
        let result = self.run_continue(stream, harts);
        let restored = stream.set_nonblocking(false);
        result.and_then(|reply| restored.map(|()| reply))
    }

    fn run_continue(
        &mut self,
        stream: &mut TcpStream,
        harts: Option<u32>,
    ) -> std::io::Result<Option<String>> {
        let mut steps = 0u64;
        loop {
            if let Some((trigger, addr)) = self.breakpoint_at_next(harts) {
                let swbreak = !self.symbol_breakpoints.contains(&addr);
                let reply = self.complete_stop(trigger, StopReason::Breakpoint, SIGTRAP, swbreak);
                return Ok(Some(reply));
            }
            // Poll the socket for Ctrl-C without consulting a wall clock; every 256 steps
            // keeps long runs fast while staying responsive for interactive clients.
            if steps.is_multiple_of(256) {
                match Self::poll_interrupt(stream)? {
                    Interrupt::CtrlC => {
                        let trigger = self.active_hart();
                        let reply =
                            self.complete_stop(trigger, StopReason::Interrupt, SIGINT, false);
                        return Ok(Some(reply));
                    }
                    Interrupt::Disconnected => return Ok(None),
                    Interrupt::None => {}
                }
            }
            let dispatched = match &self.target {
                Target::Single(_) => 0,
                Target::Smp(machine) => harts.unwrap_or_else(|| machine.next_hart()),
            };
            let outcome = match &mut self.target {
                Target::Single(machine) => machine.step(),
                Target::Smp(machine) => match harts {
                    Some(hart) => match machine.step_hart(hart) {
                        Some(outcome) => outcome,
                        None => return Ok(Some("E01".to_string())),
                    },
                    None => machine.step(),
                },
            };
            match outcome {
                StepOutcome::Exited(code) => return Ok(Some(self.exit_stop(code))),
                StepOutcome::Trapped if self.trap_stops => {
                    if let Some(info) = self.state(dispatched).map(|state| state.trap_info()) {
                        let sig = trap_signal(&info);
                        let reply =
                            self.complete_stop(dispatched, StopReason::Trap(info), sig, false);
                        return Ok(Some(reply));
                    }
                }
                StepOutcome::Halted => {
                    let reply = self.complete_stop(dispatched, StopReason::Step, SIGTRAP, false);
                    return Ok(Some(reply));
                }
                StepOutcome::Retired | StepOutcome::Trapped => {}
            }
            if let Some((trigger, addr)) = self.breakpoint_hit_after_step(dispatched) {
                let swbreak = !self.symbol_breakpoints.contains(&addr);
                let reply = self.complete_stop(trigger, StopReason::Breakpoint, SIGTRAP, swbreak);
                return Ok(Some(reply));
            }
            steps += 1;
        }
    }

    fn poll_interrupt(stream: &mut TcpStream) -> std::io::Result<Interrupt> {
        let mut buffer = [0u8; 64];
        loop {
            match stream.read(&mut buffer) {
                Ok(0) => return Ok(Interrupt::Disconnected),
                Ok(n) => {
                    if buffer[..n].contains(&0x03) {
                        return Ok(Interrupt::CtrlC);
                    }
                    // Stray ack bytes while running are ignored.
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    return Ok(Interrupt::None);
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
    }

    fn breakpoint_packet(&mut self, text: &str, insert: bool) -> Vec<u8> {
        let bytes = text.as_bytes();
        let Some(&type_byte) = bytes.get(1) else {
            return b"E01".to_vec();
        };
        if !(b'0'..=b'4').contains(&type_byte) {
            return b"E01".to_vec();
        }
        let Some(rest) = text[2..].strip_prefix(',') else {
            return b"E01".to_vec();
        };
        let Some((addr_text, kind_text)) = rest.split_once(',') else {
            return b"E01".to_vec();
        };
        let Some(addr) = parse_hex_u64(addr_text) else {
            return b"E01".to_vec();
        };
        let Some(kind) = parse_hex_u64(kind_text) else {
            return b"E01".to_vec();
        };
        // Only software breakpoints with 2-byte (compressed) or 4-byte instructions are
        // supported; other types/kinds are answered with an empty packet (unsupported).
        if type_byte != b'0' || (kind != 2 && kind != 4) {
            return Vec::new();
        }
        if insert {
            self.breakpoints.insert(addr);
            self.symbol_breakpoints.remove(&addr);
        } else {
            self.breakpoints.remove(&addr);
            self.symbol_breakpoints.remove(&addr);
        }
        b"OK".to_vec()
    }

    fn thread_packet(&mut self, text: &str) -> Vec<u8> {
        let bytes = text.as_bytes();
        let Some(&op) = bytes.get(1) else {
            return b"E01".to_vec();
        };
        let harts = self.hart_count();
        let slot = match op {
            b'g' => &mut self.selected,
            b'c' => &mut self.continue_selected,
            _ => return b"E01".to_vec(),
        };
        let tail = &text[2..];
        if tail == "-1" || tail == "0" {
            *slot = None;
            return b"OK".to_vec();
        }
        let Some(tid) = parse_hex_u64(tail) else {
            return b"E01".to_vec();
        };
        if tid == 0 || tid > u64::from(harts) {
            return b"E01".to_vec();
        }
        *slot = Some((tid - 1) as u32);
        b"OK".to_vec()
    }

    fn thread_alive(&self, text: &str) -> Vec<u8> {
        let Some(tid) = parse_hex_u64(&text[1..]) else {
            return b"E01".to_vec();
        };
        if tid == 0 || tid > u64::from(self.hart_count()) {
            return b"E01".to_vec();
        }
        b"OK".to_vec()
    }

    fn monitor_command(&mut self, hex: &str) -> Vec<u8> {
        let Some(bytes) = decode_hex(hex) else {
            return b"E01".to_vec();
        };
        let Ok(text) = std::str::from_utf8(&bytes) else {
            return b"E01".to_vec();
        };
        match self.monitor_text(text.trim()) {
            // RSP `qRcmd` replies are hex-encoded console output; errors stay raw `E01`.
            Some(reply) => hex_text(&reply),
            None => b"E01".to_vec(),
        }
    }

    fn monitor_text(&mut self, text: &str) -> Option<String> {
        if let Some(rest) = text.strip_prefix("sym ") {
            let addr = parse_monitor_addr(rest.trim())?;
            return Some(match self.symbols.lookup_addr(addr) {
                Some(hit) => format!("sym: {}+0x{:x} (0x{:x})", hit.name, hit.offset, addr),
                None => "no symbol".to_string(),
            });
        }
        if text == "syms" || text.starts_with("syms ") {
            let filter = text.strip_prefix("syms").unwrap_or("").trim();
            let filter = (!filter.is_empty()).then_some(filter);
            const LIMIT: usize = 64;
            let (list, total) = self.symbols.list(filter, LIMIT);
            let mut out = format!("syms: {total} matching\n");
            for symbol in &list {
                out.push_str(&format!(
                    "{} +0x{:x} 0x{:x}\n",
                    symbol.name, symbol.addr, symbol.size
                ));
            }
            if total > list.len() {
                out.push_str(&format!("... showing {} of {total}\n", list.len()));
            }
            return Some(out);
        }
        if let Some(rest) = text.strip_prefix("break ") {
            let name = rest.trim();
            if name.is_empty() {
                return None;
            }
            return Some(match self.symbols.lookup_name(name) {
                Some(addr) => {
                    self.breakpoints.insert(addr);
                    self.symbol_breakpoints.insert(addr);
                    format!(
                        "break: {name} at {}",
                        crate::debugger::elfsym::format_addr(addr)
                    )
                }
                None => format!("no symbol: {name}"),
            });
        }
        if let Some(rest) = text.strip_prefix("line ") {
            let addr = parse_monitor_addr(rest.trim())?;
            return Some(match self.symbols.line_for(addr) {
                Some(hit) => format!("{}:{}", hit.file, hit.line),
                None => "no line".to_string(),
            });
        }
        match text {
            "phys" => {
                self.virtual_memory = false;
                Some("OK".to_string())
            }
            "virt" => {
                self.virtual_memory = true;
                Some("OK".to_string())
            }
            "traps on" | "trap on" => {
                self.trap_stops = true;
                Some("OK".to_string())
            }
            "traps off" | "trap off" => {
                self.trap_stops = false;
                Some("OK".to_string())
            }
            _ => None,
        }
    }

    fn extra_info(&self, tid: u32) -> Option<Vec<u8>> {
        let hart = tid.checked_sub(1)?;
        if tid == 0 || tid > self.hart_count() {
            return None;
        }
        let state = self.state(hart)?;
        let reason = match self.stops.get(hart as usize)? {
            StopReason::Stopped => "stopped".to_string(),
            StopReason::Step => "stopped: single-step".to_string(),
            StopReason::Breakpoint => "stopped: breakpoint".to_string(),
            StopReason::Trap(info) => format!(
                "stopped: trap cause=0x{:x} epc=0x{:x} tval=0x{:x} delegated={}",
                info.cause, info.epc, info.tval, info.delegated
            ),
            StopReason::Interrupt => "stopped: interrupt".to_string(),
            StopReason::AllStop => "stopped: all-stop".to_string(),
            StopReason::Exited(code) => format!("exited: code={code}"),
        };
        let pc = state.pc();
        let mut text = format!("hart {hart} mode={:?} pc=0x{:x} {reason}", state.mode(), pc);
        if let Some(hit) = self.symbols.lookup_addr(pc) {
            text.push_str(&format!(" sym={}+0x{:x}", hit.name, hit.offset));
        }
        if let Some(line) = self.symbols.line_for(pc) {
            text.push_str(&format!(" loc={}:{}", line.file, line.line));
        }
        Some(hex_text(&text))
    }

    fn query_packet(&mut self, text: &str) -> Vec<u8> {
        if let Some(hex) = text.strip_prefix("qRcmd,") {
            return self.monitor_command(hex);
        }
        if text.starts_with("qSupported") {
            // PacketSize is hexadecimal; 0x1000 payload bytes matches rsp::MAX_PACKET.
            return format!(
                "PacketSize={:x};swbreak+;hwbreak-;qXfer:features:read+;vContSupported+",
                rsp::MAX_PACKET
            )
            .into_bytes();
        }
        if text.starts_with("qAttached") {
            return b"1".to_vec();
        }
        if text == "qC" {
            return format!("QC{:x}", self.current_tid()).into_bytes();
        }
        if text == "qfThreadInfo" {
            let mut reply = String::from("m");
            for tid in 1..=self.hart_count() {
                if tid > 1 {
                    reply.push(',');
                }
                reply.push_str(&format!("{tid:x}"));
            }
            return reply.into_bytes();
        }
        if text == "qsThreadInfo" {
            return b"l".to_vec();
        }
        if let Some(tail) = text.strip_prefix("qThreadExtraInfo,") {
            let reply = parse_hex_u64(tail)
                .and_then(|tid| u32::try_from(tid).ok())
                .and_then(|tid| self.extra_info(tid));
            return reply.unwrap_or_else(|| b"E01".to_vec());
        }
        if let Some(tail) = text.strip_prefix("qXfer:features:read:target.xml:") {
            return read_xfer(&target_xml(), tail);
        }
        if text.starts_with("qXfer:") {
            return Vec::new();
        }
        Vec::new()
    }
}

/// Build the target description: core integer registers + pc + the supported CSR subset.
fn target_xml() -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\"?>\n<!DOCTYPE target SYSTEM \"gdb-target.dtd\">\n<target version=\"1.0\">\n<architecture>riscv:rv64</architecture>\n<feature name=\"org.gnu.gdb.riscv.cpu\">\n",
    );
    for (index, name) in CORE_REG_NAMES.iter().enumerate() {
        let save = if index == 0 { " save=\"ignore\"" } else { "" };
        xml.push_str(&format!(
            "<reg name=\"{name}\" bitsize=\"64\" type=\"int\" regnum=\"{index}\"{save}/>\n"
        ));
    }
    xml.push_str("<reg name=\"pc\" bitsize=\"64\" type=\"code_ptr\" regnum=\"32\"/>\n</feature>\n<feature name=\"org.gnu.gdb.riscv.csr\">\n");
    for (offset, &(name, _)) in CSR_REGS.iter().enumerate() {
        xml.push_str(&format!(
            "<reg name=\"{name}\" bitsize=\"64\" type=\"int\" regnum=\"{}\"/>\n",
            ARCH_REGISTER_COUNT + offset
        ));
    }
    xml.push_str("</feature>\n</target>\n");
    xml
}

/// `qXfer:features:read` reply: `l<chunk>` when the chunk reaches the end, `m<chunk>`
/// before that, `E00` for a malformed offset/length or out-of-range offset.
fn read_xfer(xml: &str, tail: &str) -> Vec<u8> {
    let Some((offset_text, len_text)) = tail.split_once(',') else {
        return b"E00".to_vec();
    };
    let (Some(offset), Some(len)) = (parse_hex_u64(offset_text), parse_hex_u64(len_text)) else {
        return b"E00".to_vec();
    };
    let (Ok(start), Ok(len)) = (usize::try_from(offset), usize::try_from(len)) else {
        return b"E00".to_vec();
    };
    let bytes = xml.as_bytes();
    if start > bytes.len() {
        return b"E00".to_vec();
    }
    if start == bytes.len() {
        return b"l".to_vec();
    }
    // The reply prefix shares the packet budget with the data, so a chunk is capped
    // below MAX_PACKET even when the client asks for more; the prefix tells it to retry.
    let max_chunk = rsp::MAX_PACKET - 1;
    let end = start
        .saturating_add(len)
        .min(bytes.len())
        .min(start.saturating_add(max_chunk));
    let mut out = Vec::with_capacity(1 + end - start);
    out.push(if end == bytes.len() { b'l' } else { b'm' });
    out.extend_from_slice(&bytes[start..end]);
    out
}

fn stop_reply(sig: u8, hart: u32, swbreak: bool) -> String {
    let tid = hart + 1;
    if swbreak {
        format!("T{sig:02x}thread:{tid:x};swbreak:;")
    } else {
        format!("T{sig:02x}thread:{tid:x};")
    }
}

/// Map trap state to a GDB signal number: interrupts -> SIGINT; ecall/breakpoint ->
/// SIGTRAP; illegal instruction -> SIGILL; page faults -> SIGSEGV; access/misaligned ->
/// SIGBUS; anything else -> SIGTRAP.
fn trap_signal(info: &TrapInfo) -> u8 {
    if info.cause >> 63 == 1 {
        return SIGINT;
    }
    match info.cause & 0xff {
        2 => SIGILL,
        3 | 8 | 9 | 11 => SIGTRAP,
        12 | 13 | 15 => SIGSEGV,
        0 | 1 | 4 | 5 | 6 | 7 => SIGBUS,
        _ => SIGTRAP,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResumeKind {
    Continue,
    Step,
}

struct ResumePlan {
    kind: ResumeKind,
    /// `None` means all harts (or the active hart for step/continue commands without one).
    hart: Option<u32>,
}

/// Parse a single-kind `vCont` action list (`c`/`C<sig>`/`s`/`S<sig>`, optional `:<tid>`).
/// Mixed step/continue lists or unsupported actions return `None` (empty reply).
fn parse_vcont(text: &str, hart_count: u32) -> Option<ResumePlan> {
    let rest = text.strip_prefix("vCont;")?;
    let mut plan: Option<ResumePlan> = None;
    for token in rest.split(';') {
        if token.is_empty() {
            continue;
        }
        let (action, tid_text) = match token.split_once(':') {
            Some((action, tid)) => (action, Some(tid)),
            None => (token, None),
        };
        let kind = match action.as_bytes() {
            b"c" => ResumeKind::Continue,
            b"s" => ResumeKind::Step,
            bytes if bytes.len() >= 2 && (bytes[0] == b'C' || bytes[0] == b'S') => {
                let sig = &action[1..];
                parse_hex_u64(sig)?;
                if bytes[0] == b'C' {
                    ResumeKind::Continue
                } else {
                    ResumeKind::Step
                }
            }
            _ => return None,
        };
        let hart = match tid_text {
            None | Some("-1") => None,
            Some(tid) => {
                let tid = parse_hex_u64(tid)?;
                if tid == 0 || tid > u64::from(hart_count) {
                    return None;
                }
                Some((tid - 1) as u32)
            }
        };
        match &mut plan {
            None => plan = Some(ResumePlan { kind, hart }),
            Some(existing) => {
                if existing.kind != kind {
                    return None;
                }
                if existing.hart.is_some() && hart.is_some() && existing.hart != hart {
                    return None;
                }
                if existing.hart.is_none() {
                    existing.hart = hart;
                }
            }
        }
    }
    plan
}

/// Extract one raw frame (`$...#xx`) from `pending` plus new socket bytes.
///
/// Returns `Ok(None)` on clean EOF or when the pending buffer grows past a bounded limit
/// (fail-closed disconnect). Bare `+`/`-`/0x03 bytes outside a frame are skipped.
fn read_frame(stream: &mut TcpStream, pending: &mut Vec<u8>) -> std::io::Result<Option<Vec<u8>>> {
    loop {
        if let Some(frame) = extract_frame(pending) {
            return Ok(Some(frame));
        }
        let mut buffer = [0u8; 256];
        let n = stream.read(&mut buffer)?;
        if n == 0 {
            return Ok(None);
        }
        pending.extend_from_slice(&buffer[..n]);
        if pending.len() > 4 * rsp::MAX_PACKET + 64 {
            return Ok(None);
        }
    }
}

fn extract_frame(pending: &mut Vec<u8>) -> Option<Vec<u8>> {
    let Some(start) = pending.iter().position(|&byte| byte == b'$') else {
        pending.clear();
        return None;
    };
    if start > 0 {
        pending.drain(..start);
    }
    let mut hash_pos = None;
    let mut scan = 1usize;
    while scan < pending.len() {
        match pending[scan] {
            b'}' => scan += 2,
            b'#' => {
                hash_pos = Some(scan);
                break;
            }
            _ => scan += 1,
        }
    }
    let hash_pos = hash_pos?;
    if pending.len() < hash_pos + 3 {
        return None;
    }
    let frame = pending[..hash_pos + 3].to_vec();
    pending.drain(..hash_pos + 3);
    Some(frame)
}

fn parse_resume_addr(tail: &str) -> Result<Option<u64>, ()> {
    if tail.is_empty() {
        return Ok(None);
    }
    parse_hex_u64(tail).map(Some).ok_or(())
}

/// Parse `C<sig>[;addr]` / `S<sig>[;addr]` tails. The signal number is validated but not
/// passed to the target (supported subset); the optional address is returned.
fn parse_signal_tail(tail: &str) -> Result<Option<u64>, ()> {
    let (sig, rest) = match tail.split_once(';') {
        Some((sig, rest)) => (sig, Some(rest)),
        None => (tail, None),
    };
    if parse_hex_u64(sig).is_none() {
        return Err(());
    }
    match rest {
        None => Ok(None),
        Some(addr) => parse_hex_u64(addr).map(Some).ok_or(()),
    }
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn parse_hex_u64(text: &str) -> Option<u64> {
    if text.is_empty() {
        return None;
    }
    let mut value = 0u64;
    for byte in text.bytes() {
        value = value
            .checked_mul(16)?
            .checked_add(u64::from(hex_nibble(byte)?))?;
    }
    Some(value)
}

/// Hex-encode console text for RSP `qRcmd` replies and `qThreadExtraInfo`.
fn hex_text(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 2);
    for byte in text.bytes() {
        out.push(HEX[usize::from(byte >> 4)]);
        out.push(HEX[usize::from(byte & 0x0f)]);
    }
    out
}

/// Monitor addresses accept an optional `0x` prefix on top of bare hex.
fn parse_monitor_addr(text: &str) -> Option<u64> {
    let trimmed = text.trim();
    let digits = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    parse_hex_u64(digits)
}

fn parse_hex_u64_le(bytes: &[u8]) -> Option<u64> {
    if bytes.len() != 16 {
        return None;
    }
    let mut value = 0u64;
    for (index, pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        value |= u64::from((hi << 4) | lo) << (8 * index);
    }
    Some(value)
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        out.push((hex_nibble(pair[0])? << 4) | hex_nibble(pair[1])?);
    }
    Some(out)
}

fn push_hex_le64(out: &mut Vec<u8>, value: u64) {
    for byte in value.to_le_bytes() {
        out.push(HEX[usize::from(byte >> 4)]);
        out.push(HEX[usize::from(byte & 0x0f)]);
    }
}

fn parse_register_values(bytes: &[u8]) -> Option<Vec<u64>> {
    if bytes.len() != REGISTER_HEX_LEN {
        return None;
    }
    let mut values = Vec::with_capacity(REGISTER_COUNT);
    for index in 0..REGISTER_COUNT {
        values.push(parse_hex_u64_le(&bytes[index * 16..(index + 1) * 16])?);
    }
    Some(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_helpers_are_strict() {
        assert_eq!(parse_hex_u64("0"), Some(0));
        assert_eq!(parse_hex_u64("80000000"), Some(0x8000_0000));
        assert_eq!(parse_hex_u64(""), None);
        assert_eq!(parse_hex_u64("0x10"), None);
        assert_eq!(parse_hex_u64("10000000000000000"), None); // overflow
        assert_eq!(decode_hex("0aFF"), Some(vec![0x0a, 0xff]));
        assert_eq!(decode_hex("abc"), None);
        assert_eq!(decode_hex("zz"), None);
        let mut encoded = Vec::new();
        push_hex_le64(&mut encoded, 0x0102_0304_0506_0708);
        assert_eq!(encoded, b"0807060504030201");
        assert_eq!(parse_hex_u64_le(&encoded), Some(0x0102_0304_0506_0708));
        assert_eq!(parse_hex_u64_le(b"0807"), None);
    }

    #[test]
    fn resume_addr_and_register_packets_are_validated() {
        assert_eq!(parse_resume_addr(""), Ok(None));
        assert_eq!(parse_resume_addr("80000000"), Ok(Some(0x8000_0000)));
        assert_eq!(parse_resume_addr("xyz"), Err(()));
        assert_eq!(parse_signal_tail("5"), Ok(None));
        assert_eq!(parse_signal_tail("5;80000000"), Ok(Some(0x8000_0000)));
        assert_eq!(parse_signal_tail("zz"), Err(()));
        let mut full = Vec::new();
        for value in 0..REGISTER_COUNT as u64 {
            push_hex_le64(&mut full, value);
        }
        assert_eq!(full.len(), REGISTER_HEX_LEN);
        let values = parse_register_values(&full).unwrap();
        assert_eq!(values[0], 0);
        assert_eq!(values[32], 32);
        assert_eq!(values[ARCH_REGISTER_COUNT], ARCH_REGISTER_COUNT as u64);
        assert!(parse_register_values(&full[1..]).is_none());
        assert!(parse_register_values(&[b'z'; REGISTER_HEX_LEN]).is_none());
    }

    #[test]
    fn trap_signals_and_vcont_parse_as_documented() {
        let trap = |cause: u64| TrapInfo {
            cause,
            epc: 0,
            tval: 0,
            delegated: false,
        };
        assert_eq!(trap_signal(&trap(2)), SIGILL);
        assert_eq!(trap_signal(&trap(3)), SIGTRAP);
        assert_eq!(trap_signal(&trap(9)), SIGTRAP);
        assert_eq!(trap_signal(&trap(13)), SIGSEGV);
        assert_eq!(trap_signal(&trap(7)), SIGBUS);
        assert_eq!(trap_signal(&trap((1 << 63) | 7)), SIGINT);

        let plan = parse_vcont("vCont;c", 2).unwrap();
        assert_eq!((plan.kind, plan.hart), (ResumeKind::Continue, None));
        let plan = parse_vcont("vCont;s:2", 2).unwrap();
        assert_eq!((plan.kind, plan.hart), (ResumeKind::Step, Some(1)));
        let plan = parse_vcont("vCont;C05:1", 2).unwrap();
        assert_eq!((plan.kind, plan.hart), (ResumeKind::Continue, Some(0)));
        assert!(parse_vcont("vCont;c:3", 2).is_none());
        assert!(parse_vcont("vCont;c;s", 2).is_none());
        assert!(parse_vcont("vCont;t", 2).is_none());
        // Trailing/empty action tokens are skipped ("vCont" alone stays unsupported).
        let plan = parse_vcont("vCont;c;", 2).unwrap();
        assert_eq!((plan.kind, plan.hart), (ResumeKind::Continue, None));
        assert!(parse_vcont("vCont;", 2).is_none());
    }

    #[test]
    fn target_xml_declares_core_and_csr_registers() {
        let xml = target_xml();
        assert!(xml.contains("<architecture>riscv:rv64</architecture>"));
        assert!(xml.contains("name=\"a0\""));
        assert!(xml.contains("name=\"pc\""));
        assert!(xml.contains("name=\"mstatus\""));
        assert!(xml.contains("name=\"mepc\""));
        assert_eq!(CSR_REGS.len(), REGISTER_COUNT - ARCH_REGISTER_COUNT);
        let reply = read_xfer(&xml, "0,10");
        assert!(reply.starts_with(b"m"));
        // A single reply never exceeds MAX_PACKET; clients chunk via `m`/`l` prefixes.
        let mut all = Vec::new();
        loop {
            let reply = read_xfer(&xml, &format!("{:x},1000", all.len()));
            let (prefix, chunk) = reply.split_first().expect("qXfer reply has a prefix byte");
            all.extend_from_slice(chunk);
            match prefix {
                b'm' => continue,
                b'l' => break,
                other => panic!("unexpected qXfer prefix {other}"),
            }
        }
        assert_eq!(all, xml.as_bytes());
        assert!(read_xfer(&xml, "zz").starts_with(b"E00"));
    }
}
