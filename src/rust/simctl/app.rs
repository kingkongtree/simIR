// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! simir - CLI dispatch layer for the board slice (run/timing a guest ELF on a board,
//! version, help).
//!
//! Argument parsing and usage text live in `frontend/cli.rs`; this file only dispatches
//! and maps the machine outcome to process exit codes. No environment switches, no test
//! hooks in core.

use crate::debugger::gdb;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use fabric::{BackendBinding, BackendPlan, BackendSpec, RouteSelector, SharedBacking};
use ir::event::{EventSink, EventTrace};
use machine::board::BoardSpec;
use machine::boot::{BootImage, BootMachine, BootStop, LINUX_FORBIDDEN, prepare_boot};
use machine::{AccelLeaves, Machine, RunResult, SmpMachine, StepOutcome};
use timing::{CacheStats, TimingReport, simulate};

use crate::dump::{DumpArgs, DumpSink, TeeSink};
use crate::frontend::cli::{
    AccelArgs, BackendArg, BackendArgBinding, BootArgs, CkptArgs, CkptMode, Command, Config,
    DebugArgs, InspectArgs, PKG_VERSION, PROFILE_NAME, RunArgs, TimingArgs, accel_list_text,
    parse_config, parse_with_config, split_globals, usage,
};

fn print_accel_notices(accel: &AccelArgs) {
    for notice in &accel.notices {
        eprintln!("{notice}");
    }
}

fn read_elf(path: &PathBuf) -> Result<Vec<u8>, ExitCode> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(bytes),
        Err(error) => {
            eprintln!("simir: cannot read {}: {error}", path.display());
            Err(ExitCode::from(2))
        }
    }
}

fn load_machine(path: &PathBuf, board: &BoardSpec) -> Result<Machine, ExitCode> {
    let bytes = read_elf(path)?;
    match Machine::new(&bytes, board) {
        Ok(machine) => Ok(machine),
        Err(error) => {
            eprintln!("simir: cannot load {}: {error}", path.display());
            Err(ExitCode::from(2))
        }
    }
}

fn finish_guest(result: RunResult, max_steps: u64, pc: u64) -> ExitCode {
    match result.exit {
        Some(0) => {
            eprintln!(
                "simir: guest PASS (steps={} traps={})",
                result.steps, result.traps
            );
            ExitCode::SUCCESS
        }
        Some(code) => {
            eprintln!(
                "simir: guest FAIL code={code} (steps={} traps={})",
                result.steps, result.traps
            );
            ExitCode::from(1)
        }
        None => {
            eprintln!(
                "simir: guest did not exit within {max_steps} steps (pc=0x{pc:x} traps={})",
                result.traps
            );
            ExitCode::from(2)
        }
    }
}

/// Why a `run` step loop returned: guest exit, checkpoint pause, step budget, or a
/// console stop marker (used by non-Linux images such as Zephyr that never call the
/// finisher).
struct StepsOutcome {
    exit: Option<u32>,
    paused: bool,
    marker: Option<String>,
}

/// Scan bytes that arrived since the previous scan for `marker`, rescanning
/// `marker.len() - 1` bytes of overlap so a marker split across UART writes is still found.
fn scan_stop_marker(output: &[u8], scanned: &mut usize, marker: &str) -> Option<String> {
    let len = output.len();
    if len <= *scanned {
        return None;
    }
    let from = scanned.saturating_sub(marker.len().saturating_sub(1));
    let hit = output
        .get(from..)
        .is_some_and(|bytes| bytes.windows(marker.len()).any(|w| w == marker.as_bytes()));
    *scanned = len;
    hit.then(|| marker.to_string())
}

/// Stop a single-hart run at guest exit, `checkpoint_at`, a console stop marker or
/// `max_steps`.
///
/// A restored checkpoint whose cumulative steps already reached `checkpoint_at` pauses
/// immediately without dispatching another instruction.
fn run_steps_single(
    machine: &mut Machine,
    max_steps: u64,
    checkpoint_at: Option<u64>,
    stop_marker: Option<&str>,
) -> StepsOutcome {
    if stop_marker.is_none()
        && machine.accel_leaves().contains(AccelLeaves::WFI_IDLE)
        && checkpoint_at.is_none()
    {
        let result = machine.run(max_steps);
        return StepsOutcome {
            exit: result.exit,
            paused: false,
            marker: None,
        };
    }
    let mut scanned = machine.memory().uart_output_len();
    let use_block = checkpoint_at.is_none();
    loop {
        if checkpoint_at.is_some_and(|at| machine.steps() >= at) {
            return StepsOutcome {
                exit: None,
                paused: true,
                marker: None,
            };
        }
        if machine.steps() >= max_steps {
            return StepsOutcome {
                exit: None,
                paused: false,
                marker: None,
            };
        }
        let outcome = if use_block {
            machine.run_block_budget(max_steps - machine.steps())
        } else {
            machine.step()
        };
        if let Some(marker) = stop_marker
            && let Some(hit) =
                scan_stop_marker(machine.memory().uart_output(), &mut scanned, marker)
        {
            return StepsOutcome {
                exit: None,
                paused: false,
                marker: Some(hit),
            };
        }
        if let StepOutcome::Exited(code) = outcome {
            return StepsOutcome {
                exit: Some(code),
                paused: false,
                marker: None,
            };
        }
    }
}

/// Observed twin of `run_steps_single`: identical stop semantics, but every step emits
/// typed events into `sink`. Used only when the caller asks for trace export; the plain
/// `run_steps_single` path stays the default so observation cannot change guest results.
fn run_observed_steps_single(
    machine: &mut Machine,
    max_steps: u64,
    checkpoint_at: Option<u64>,
    stop_marker: Option<&str>,
    sink: &mut dyn EventSink,
) -> StepsOutcome {
    let mut scanned = machine.memory().uart_output_len();
    loop {
        if checkpoint_at.is_some_and(|at| machine.steps() >= at) {
            return StepsOutcome {
                exit: None,
                paused: true,
                marker: None,
            };
        }
        if machine.steps() >= max_steps {
            return StepsOutcome {
                exit: None,
                paused: false,
                marker: None,
            };
        }
        let outcome = machine.step_observed(sink);
        if let Some(marker) = stop_marker
            && let Some(hit) =
                scan_stop_marker(machine.memory().uart_output(), &mut scanned, marker)
        {
            return StepsOutcome {
                exit: None,
                paused: false,
                marker: Some(hit),
            };
        }
        if let StepOutcome::Exited(code) = outcome {
            return StepsOutcome {
                exit: Some(code),
                paused: false,
                marker: None,
            };
        }
    }
}

fn write_trace_file(path: &PathBuf, text: &str) -> Result<(), ExitCode> {
    match std::fs::write(path, text) {
        Ok(()) => Ok(()),
        Err(error) => {
            eprintln!("simir: cannot write trace {}: {error}", path.display());
            Err(ExitCode::from(2))
        }
    }
}

fn open_dump(dump: &Option<DumpArgs>) -> Result<Option<DumpSink>, ExitCode> {
    match dump {
        Some(args) => match DumpSink::open(&args.path, args.filter) {
            Ok(sink) => Ok(Some(sink)),
            Err(error) => {
                eprintln!("simir: {error}");
                Err(ExitCode::from(2))
            }
        },
        None => Ok(None),
    }
}

fn finish_dump(sink: Option<DumpSink>) -> Result<(), ExitCode> {
    if let Some(sink) = sink
        && let Err(error) = sink.finish()
    {
        eprintln!("simir: {error}");
        return Err(ExitCode::from(2));
    }
    Ok(())
}

/// Stop a multi-hart run at guest exit, `checkpoint_at`, a console stop marker or
/// `max_steps`.
fn run_steps_smp(
    machine: &mut SmpMachine,
    max_steps: u64,
    checkpoint_at: Option<u64>,
    stop_marker: Option<&str>,
) -> StepsOutcome {
    if stop_marker.is_none()
        && machine.accel_leaves().contains(AccelLeaves::WFI_IDLE)
        && checkpoint_at.is_none()
    {
        let result = machine.run(max_steps);
        return StepsOutcome {
            exit: result.exit,
            paused: false,
            marker: None,
        };
    }
    let mut scanned = machine.memory().uart_output_len();
    loop {
        if checkpoint_at.is_some_and(|at| machine.steps() >= at) {
            return StepsOutcome {
                exit: None,
                paused: true,
                marker: None,
            };
        }
        if machine.steps() >= max_steps {
            return StepsOutcome {
                exit: None,
                paused: false,
                marker: None,
            };
        }
        let outcome = machine.step();
        if let Some(marker) = stop_marker
            && let Some(hit) =
                scan_stop_marker(machine.memory().uart_output(), &mut scanned, marker)
        {
            return StepsOutcome {
                exit: None,
                paused: false,
                marker: Some(hit),
            };
        }
        if let StepOutcome::Exited(code) = outcome {
            return StepsOutcome {
                exit: Some(code),
                paused: false,
                marker: None,
            };
        }
    }
}

fn write_checkpoint_file(path: &PathBuf, bytes: &[u8]) -> Result<(), ExitCode> {
    match std::fs::write(path, bytes) {
        Ok(()) => Ok(()),
        Err(error) => {
            eprintln!("simir: cannot write {}: {error}", path.display());
            Err(ExitCode::from(2))
        }
    }
}

fn cmd_run(run: RunArgs) -> ExitCode {
    print_accel_notices(&run.accel);
    let bytes = match read_elf(&run.elf) {
        Ok(bytes) => bytes,
        Err(code) => return code,
    };
    let board = match &run.dtb {
        Some(path) => {
            let dtb = match std::fs::read(path) {
                Ok(dtb) => dtb,
                Err(error) => {
                    eprintln!("simir: cannot read {}: {error}", path.display());
                    return ExitCode::from(2);
                }
            };
            match machine::board_from_dtb(&dtb) {
                Ok(mut board) => {
                    // --profile is orthogonal to --dtb; the DTB does not select the ISA
                    // profile.
                    board.default_profile = run.board.default_profile;
                    board
                }
                Err(error) => {
                    eprintln!("simir: cannot parse {}: {error}", path.display());
                    return ExitCode::from(2);
                }
            }
        }
        None => run.board.clone(),
    };
    let plan = match backend_plan(&run.backends) {
        Ok(plan) => plan,
        Err(code) => return code,
    };
    let (hosts, backing) = match host_setup(&board, &plan) {
        Ok(setup) => setup,
        Err(code) => return code,
    };
    let serial = match &run.serial_in {
        Some(path) => match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                eprintln!("simir: cannot read {}: {error}", path.display());
                return ExitCode::from(2);
            }
        },
        None => Vec::new(),
    };
    let checkpoint_in = match &run.checkpoint_in {
        Some(path) => match std::fs::read(path) {
            Ok(bytes) => Some((path, bytes)),
            Err(error) => {
                eprintln!("simir: cannot read {}: {error}", path.display());
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    if board.harts != 1 && (run.rvfi_out.is_some() || run.events_out.is_some()) {
        eprintln!(
            "simir: --rvfi-out/--events-out require a single-hart run (got --harts {})",
            board.harts
        );
        return ExitCode::from(2);
    }
    if board.harts != 1 && run.dump.is_some() {
        eprintln!(
            "simir: --dump requires a single-hart run (got --harts {})",
            board.harts
        );
        return ExitCode::from(2);
    }
    let mut dump_sink = match open_dump(&run.dump) {
        Ok(sink) => sink,
        Err(code) => return code,
    };
    let loaded = if board.harts == 1 {
        Machine::with_hosts(&bytes, &board, &plan, hosts, backing).map(|mut machine| {
            machine.set_accel_leaves(run.accel.leaves);
            if let Some((path, checkpoint)) = &checkpoint_in
                && let Err(error) = machine.restore_checkpoint(checkpoint)
            {
                eprintln!("simir: cannot restore {}: {error}", path.display());
                return Err(ExitCode::from(2));
            }
            if !serial.is_empty() {
                machine.memory_mut().push_uart_input(&serial);
            }
            // Trace export and dump are optional observers on the same step path: with or
            // without --rvfi-out/--events-out/--dump, the guest exit code/steps/traps are
            // identical. The plain step path stays untouched when no observer is requested.
            let wants_trace = run.rvfi_out.is_some() || run.events_out.is_some();
            let mut trace = EventTrace::new();
            let stop_marker = run.stop_marker.as_deref();
            let steps_outcome = if wants_trace {
                let steps_outcome = if let Some(dump) = dump_sink.as_mut() {
                    let mut tee = TeeSink {
                        trace: &mut trace,
                        dump,
                    };
                    run_observed_steps_single(
                        &mut machine,
                        run.max_steps,
                        run.checkpoint_at,
                        stop_marker,
                        &mut tee,
                    )
                } else {
                    run_observed_steps_single(
                        &mut machine,
                        run.max_steps,
                        run.checkpoint_at,
                        stop_marker,
                        &mut trace,
                    )
                };
                // Render after the run; register values come from each commit event, not
                // from the final machine state.
                if let Some(path) = &run.events_out {
                    let text = crate::trace::render_events(&trace);
                    write_trace_file(path, &text)?;
                }
                if let Some(path) = &run.rvfi_out {
                    let text = crate::trace::render_rvfi(&trace);
                    write_trace_file(path, &text)?;
                }
                steps_outcome
            } else if let Some(dump) = dump_sink.as_mut() {
                run_observed_steps_single(
                    &mut machine,
                    run.max_steps,
                    run.checkpoint_at,
                    stop_marker,
                    dump,
                )
            } else {
                run_steps_single(&mut machine, run.max_steps, run.checkpoint_at, stop_marker)
            };
            let result = RunResult {
                exit: steps_outcome.exit,
                steps: machine.steps(),
                traps: machine.traps(),
            };
            if let Some(path) = &run.checkpoint_out {
                let saved = machine.save_checkpoint().map_err(|error| {
                    eprintln!("simir: cannot save checkpoint {}: {error}", path.display());
                    ExitCode::from(2)
                })?;
                write_checkpoint_file(path, &saved)?;
            }
            let pc = machine.state().pc();
            let output = machine.memory().uart_output().to_vec();
            Ok::<_, ExitCode>((
                result,
                pc,
                output,
                steps_outcome.paused,
                steps_outcome.marker,
            ))
        })
    } else {
        SmpMachine::with_hosts(&bytes, &board, &plan, hosts, backing).map(|mut machine| {
            machine.set_accel_leaves(run.accel.leaves);
            if let Some((path, checkpoint)) = &checkpoint_in
                && let Err(error) = machine.restore_checkpoint(checkpoint)
            {
                eprintln!("simir: cannot restore {}: {error}", path.display());
                return Err(ExitCode::from(2));
            }
            if !serial.is_empty() {
                machine.memory_mut().push_uart_input(&serial);
            }
            let stop_marker = run.stop_marker.as_deref();
            let steps_outcome =
                run_steps_smp(&mut machine, run.max_steps, run.checkpoint_at, stop_marker);
            let result = RunResult {
                exit: steps_outcome.exit,
                steps: machine.steps(),
                traps: machine.traps(),
            };
            if let Some(path) = &run.checkpoint_out {
                let saved = machine.save_checkpoint().map_err(|error| {
                    eprintln!("simir: cannot save checkpoint {}: {error}", path.display());
                    ExitCode::from(2)
                })?;
                write_checkpoint_file(path, &saved)?;
            }
            let pc = machine.state(0).map(|state| state.pc()).unwrap_or(0);
            let output = machine.memory().uart_output().to_vec();
            Ok::<_, ExitCode>((
                result,
                pc,
                output,
                steps_outcome.paused,
                steps_outcome.marker,
            ))
        })
    };
    if let Err(code) = finish_dump(dump_sink) {
        return code;
    }
    match loaded {
        Ok(Ok((result, pc, output, paused, marker))) => {
            if !output.is_empty() {
                print!("{}", String::from_utf8_lossy(&output));
            }
            if let Some(marker) = marker {
                eprintln!(
                    "simir: run stop=Marker({marker:?}) steps={} traps={} pc=0x{pc:x}",
                    result.steps, result.traps
                );
                return ExitCode::SUCCESS;
            }
            if paused {
                eprintln!(
                    "simir: checkpoint saved at step {} (pc=0x{:x} traps={})",
                    result.steps, pc, result.traps
                );
                return ExitCode::SUCCESS;
            }
            if result.exit.is_none()
                && let Some(marker) = run.stop_marker.as_deref()
            {
                eprintln!(
                    "simir: guest did not reach stop marker {marker:?} within {} steps (pc=0x{pc:x} traps={})",
                    run.max_steps, result.traps
                );
                return ExitCode::from(2);
            }
            finish_guest(result, run.max_steps, pc)
        }
        Ok(Err(code)) => code,
        Err(error) => {
            eprintln!("simir: cannot load {}: {error}", run.elf.display());
            ExitCode::from(2)
        }
    }
}

/// Lower typed `--backend` arguments into a cold BackendPlan. Image bytes are read here
/// (the CLI owns host I/O); validation stays in the construction path.
fn backend_plan(bindings: &[BackendArgBinding]) -> Result<BackendPlan, ExitCode> {
    let mut plan = BackendPlan::default();
    for binding in bindings {
        let selector = if binding.selector.starts_with('/') {
            RouteSelector::NodePath(binding.selector.clone())
        } else {
            RouteSelector::Alias(binding.selector.clone())
        };
        let spec = match &binding.spec {
            BackendArg::CanonicalBlk(path) => match std::fs::read(path) {
                Ok(image) => BackendSpec::CanonicalVirtioBlk { image },
                Err(error) => {
                    eprintln!("simir: cannot read {}: {error}", path.display());
                    return Err(ExitCode::from(2));
                }
            },
            BackendArg::VhostUserBlk(socket) => BackendSpec::VhostUser {
                socket: socket.clone(),
            },
        };
        plan.bindings.push(BackendBinding { selector, spec });
    }
    Ok(plan)
}

/// Real vhost-user binding (ADR 0008): connect each operator-provided socket, share the
/// board's single RAM region through one memfd and lower a cold HostPlan. All host I/O
/// (socket, fds, mmap) lives here in the CLI; the kernel only sees fabric contracts.
/// Without a VhostUser binding this returns the empty plan and the canonical path is
/// unchanged. Every failure is a typed exit 2 before any guest instruction runs.
fn host_setup(
    board: &BoardSpec,
    plan: &BackendPlan,
) -> Result<(machine::HostPlan, Option<Box<dyn SharedBacking>>), ExitCode> {
    if !plan.requires_shared_ram() {
        return Ok((machine::HostPlan::default(), None));
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        if board.ram.len() != 1 {
            eprintln!("simir: vhost-user needs a single contiguous RAM region");
            return Err(ExitCode::from(2));
        }
        let region = board.ram[0];
        let mem = match vhost::Memfd::new(region.size) {
            Ok(mem) => mem,
            Err(error) => {
                eprintln!("simir: vhost-user shared RAM failed: {error}");
                return Err(ExitCode::from(2));
            }
        };
        let mut hosts = machine::HostPlan::default();
        for binding in &plan.bindings {
            let BackendSpec::VhostUser { socket } = &binding.spec else {
                continue;
            };
            let mut master = match vhost::connect(&socket.to_string_lossy()) {
                Ok(master) => master,
                Err(error) => {
                    eprintln!(
                        "simir: vhost-user connect {} failed: {error}",
                        socket.display()
                    );
                    return Err(ExitCode::from(2));
                }
            };
            let fd = match mem.dup_fd() {
                Ok(fd) => fd,
                Err(error) => {
                    eprintln!("simir: vhost-user shared RAM failed: {error}");
                    return Err(ExitCode::from(2));
                }
            };
            if let Err(error) = master.set_mem_table(fd, region.base, mem.host_base(), region.size)
            {
                eprintln!("simir: vhost-user mem table failed: {error}");
                return Err(ExitCode::from(2));
            }
            hosts.bindings.push(machine::HostBinding {
                selector: binding.selector.clone(),
                backend: Box::new(master),
            });
        }
        Ok((hosts, Some(Box::new(mem))))
    }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    {
        let _ = (board, plan);
        eprintln!("simir: vhost-user requires an x86_64 Linux host (ADR 0008)");
        Err(ExitCode::from(2))
    }
}

fn cmd_inspect(inspect: InspectArgs) -> ExitCode {
    let bytes = match std::fs::read(&inspect.dtb) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("simir: cannot read {}: {error}", inspect.dtb.display());
            return ExitCode::from(2);
        }
    };
    let board = match machine::board_from_dtb(&bytes) {
        Ok(board) => board,
        Err(error) => {
            eprintln!("simir: dtb verify failed: {error}");
            return ExitCode::from(2);
        }
    };
    // Prove the cold lowering succeeds; never executes a guest instruction.
    if let Err(error) = machine::Memory::new(&board) {
        eprintln!("simir: dtb lowering failed: {error}");
        return ExitCode::from(2);
    }
    println!("dtb: {} bytes, verify OK", bytes.len());
    println!("harts: {} timebase: {} Hz", board.harts, board.timebase_hz);
    for region in &board.ram {
        println!("ram: 0x{:x}+0x{:x}", region.base, region.size);
    }
    match &board.console_path {
        Some(path) => println!("console: {path}"),
        None => println!("console: none"),
    }
    for (spec, path) in board.devices.iter().zip(&board.device_paths) {
        let (base, size) = spec.base_size();
        println!(
            "device: {path} kind={} window=0x{base:x}+0x{size:x} frontend=native",
            spec.kind()
        );
    }
    for wire in &board.irq_wires {
        println!(
            "irq: {}@0x{:x} -> plic source {}",
            wire.device.name(),
            wire.base,
            wire.source
        );
    }
    println!("backends: canonical local models; no host/passthrough routes");
    ExitCode::SUCCESS
}

fn print_cache(name: &str, stats: &CacheStats) {
    println!(
        "cache {name}: accesses={} hits={} misses={} evictions={} writebacks={}",
        stats.accesses, stats.hits, stats.misses, stats.evictions, stats.writebacks
    );
}

fn print_timing(report: &TimingReport) {
    println!(
        "timing: cycles={} instructions={} traps={} ipc={:.4} cpi={:.4}",
        report.cycles,
        report.instructions,
        report.traps,
        report.ipc(),
        report.cpi()
    );
    println!(
        "stalls: load_use={} operand_wait={} memory_busy={} fetch_latency_extra={} redirect_blocked={}",
        report.stalls.load_use,
        report.stalls.operand_wait,
        report.stalls.memory_busy,
        report.stalls.fetch_latency_extra,
        report.stalls.redirect_blocked
    );
    print_cache("l1i", &report.cache.l1i);
    print_cache("l1d", &report.cache.l1d);
    match &report.cache.l2 {
        Some(stats) => print_cache("l2", stats),
        None => println!("cache l2: disabled"),
    }
    match &report.cache.l3 {
        Some(stats) => print_cache("l3", stats),
        None => println!("cache l3: disabled"),
    }
    println!(
        "cache total: accesses={} latency_cycles={} average_latency={:.2}",
        report.cache.total_accesses,
        report.cache.total_latency_cycles,
        report.cache.average_latency().unwrap_or(0.0)
    );
    if let Some(model) = &report.cache_model {
        println!(
            "cache-model: mshr_wait_cycles={} prefetches_l1i={} prefetches_l1d={} prefetches_l2={} prefetches_l3={}",
            model.mshr_wait_cycles,
            model.prefetches_l1i,
            model.prefetches_l1d,
            model.prefetches_l2,
            model.prefetches_l3
        );
    }
    if let Some(tlb) = &report.tlb {
        println!(
            "tlb: accesses={} hits={} misses={} walks={} walk_cycles={}",
            tlb.accesses, tlb.hits, tlb.misses, tlb.walks, tlb.walk_cycles
        );
    }
    if let Some(contention) = &report.contention {
        println!(
            "contention: harts={} shared_ports={} shared_accesses={} contention_cycles={}",
            contention.harts,
            contention.shared_ports,
            contention.shared_accesses,
            contention.contention_cycles
        );
    }
    if let Some(hazards) = &report.hazards {
        println!(
            "hazards: store_buffer_full={} store_forwarded={} store_buffer_drained={} structural_hazard={}",
            hazards.store_buffer_full,
            hazards.store_forwarded,
            hazards.store_buffer_drained,
            hazards.structural_hazard
        );
    }
    if let Some(queue) = &report.queue {
        println!(
            "queue: cycles={} commands={} uops={} traps={} ipc={:.4} cpi={:.4}",
            queue.cycles,
            queue.commands,
            queue.uops,
            queue.traps,
            queue.ipc(),
            queue.cpi()
        );
        println!(
            "queue-stalls: fetch_latency_extra={} memory_busy={} command_queue_full={} rob_full={} uop_queue_full={} reservation_full={} issue_busy={} scoreboard_wait={} throughput_wait={} redirect_blocked={}",
            queue.stalls.fetch_latency_extra,
            queue.stalls.memory_busy,
            queue.stalls.command_queue_full,
            queue.stalls.rob_full,
            queue.stalls.uop_queue_full,
            queue.stalls.reservation_full,
            queue.stalls.issue_busy,
            queue.stalls.scoreboard_wait,
            queue.stalls.throughput_wait,
            queue.stalls.redirect_blocked
        );
        println!(
            "queue-occupancy: cq_peak={} uq_peak={} rs_peak={} rob_peak={}",
            queue.occupancy.command_queue_peak,
            queue.occupancy.uop_queue_peak,
            queue.occupancy.reservation_peak,
            queue.occupancy.rob_peak
        );
        println!(
            "queue-cache: accesses={} latency_cycles={} average_latency={:.2}",
            queue.cache.total_accesses,
            queue.cache.total_latency_cycles,
            queue.cache.average_latency().unwrap_or(0.0)
        );
        if let Some(model) = &queue.cache_model {
            println!(
                "queue-cache-model: mshr_wait_cycles={} prefetches_l1i={} prefetches_l1d={} prefetches_l2={} prefetches_l3={}",
                model.mshr_wait_cycles,
                model.prefetches_l1i,
                model.prefetches_l1d,
                model.prefetches_l2,
                model.prefetches_l3
            );
        }
        if let Some(tlb) = &queue.tlb {
            println!(
                "queue-tlb: accesses={} hits={} misses={} walks={} walk_cycles={}",
                tlb.accesses, tlb.hits, tlb.misses, tlb.walks, tlb.walk_cycles
            );
        }
        if let Some(contention) = &queue.contention {
            println!(
                "queue-contention: harts={} shared_ports={} shared_accesses={} contention_cycles={}",
                contention.harts,
                contention.shared_ports,
                contention.shared_accesses,
                contention.contention_cycles
            );
        }
    }
}

fn cmd_ckpt(ckpt: CkptArgs) -> ExitCode {
    let bytes = match std::fs::read(&ckpt.file) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("simir: cannot read {}: {error}", ckpt.file.display());
            return ExitCode::from(2);
        }
    };
    let info = match ckpt.mode {
        CkptMode::Read => machine::inspect_checkpoint(&bytes),
        CkptMode::Verify => machine::verify_checkpoint(&bytes),
    };
    let info = match info {
        Ok(info) => info,
        Err(error) => {
            eprintln!("simir: checkpoint {}: {error}", ckpt.file.display());
            return ExitCode::from(2);
        }
    };
    match ckpt.mode {
        CkptMode::Read => {
            println!("checkpoint: {} bytes, magic SIMIRCHK", bytes.len());
            println!(
                "format: version={} format_abi={} state_abi={} device_abi={}",
                info.format_version, info.format_abi, info.state_abi, info.device_abi
            );
            println!("artifact: {}", info.artifact_hex());
            println!("image: {}", info.image_sha256_hex());
            println!("payload: {} bytes", info.payload_len);
            for section in &info.sections {
                println!(
                    "section: {} codec={} len={}",
                    section.key, section.codec_version, section.len
                );
            }
        }
        CkptMode::Verify => {
            println!(
                "checkpoint: verify OK ({} bytes, {} sections, artifact {})",
                bytes.len(),
                info.sections.len(),
                info.artifact_hex()
            );
        }
    }
    ExitCode::SUCCESS
}

/// Load the target ELF's symbols (ignored when absent/unsymbolized) plus every explicit
/// `--symbols` layer; explicit layers fail closed with exit 2 (ADR 0016).
fn load_symbols(
    target: &PathBuf,
    extra: &[PathBuf],
) -> Result<crate::debugger::elfsym::Symbols, ExitCode> {
    let mut symbols = crate::debugger::elfsym::Symbols::new();
    if let Ok(bytes) = std::fs::read(target)
        && let Ok(table) = crate::debugger::elfsym::SymbolTable::parse(&bytes)
    {
        symbols.push(table);
    }
    for path in extra {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                eprintln!("simir: cannot read symbols {}: {error}", path.display());
                return Err(ExitCode::from(2));
            }
        };
        match crate::debugger::elfsym::SymbolTable::parse(&bytes) {
            Ok(table) => symbols.push(table),
            Err(error) => {
                eprintln!("simir: cannot parse symbols {}: {error}", path.display());
                return Err(ExitCode::from(2));
            }
        }
    }
    Ok(symbols)
}

fn cmd_debug(debug: DebugArgs) -> ExitCode {
    print_accel_notices(&debug.accel);
    let bytes = match read_elf(&debug.elf) {
        Ok(bytes) => bytes,
        Err(code) => return code,
    };
    let symbols = match load_symbols(&debug.elf, &debug.symbols) {
        Ok(symbols) => symbols,
        Err(code) => return code,
    };
    let loaded = if debug.board.harts == 1 {
        Machine::new(&bytes, &debug.board).map(|mut machine| {
            machine.set_accel_leaves(debug.accel.leaves);
            gdb::Target::Single(Box::new(machine))
        })
    } else {
        SmpMachine::new(&bytes, &debug.board).map(|mut machine| {
            machine.set_accel_leaves(debug.accel.leaves);
            gdb::Target::Smp(Box::new(machine))
        })
    };
    let mut target = match loaded {
        Ok(target) => target,
        Err(error) => {
            eprintln!("simir: cannot load {}: {error}", debug.elf.display());
            return ExitCode::from(2);
        }
    };
    if let Some(path) = &debug.checkpoint_in {
        let checkpoint = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                eprintln!("simir: cannot read {}: {error}", path.display());
                return ExitCode::from(2);
            }
        };
        if let Err(error) = target.restore_checkpoint(&checkpoint) {
            eprintln!("simir: cannot restore {}: {error}", path.display());
            return ExitCode::from(2);
        }
    }
    let target = match gdb::serve(target, debug.port, symbols) {
        Ok(target) => target,
        Err(error) => {
            eprintln!("simir: gdb server failed: {error}");
            return ExitCode::from(2);
        }
    };
    if let Some(path) = &debug.checkpoint_out {
        let saved = match target.save_checkpoint() {
            Ok(saved) => saved,
            Err(error) => {
                eprintln!("simir: cannot save checkpoint {}: {error}", path.display());
                return ExitCode::from(2);
            }
        };
        if let Err(code) = write_checkpoint_file(path, &saved) {
            return code;
        }
        let (steps, traps, pc) = target.position();
        eprintln!(
            "simir: gdb checkpoint saved: {} bytes at step {} (pc=0x{:x} traps={})",
            saved.len(),
            steps,
            pc,
            traps
        );
    }
    ExitCode::SUCCESS
}

fn cmd_timing(timing: TimingArgs) -> ExitCode {
    print_accel_notices(&timing.accel);
    let mut machine = match load_machine(&timing.elf, &timing.board) {
        Ok(machine) => machine,
        Err(code) => return code,
    };
    machine.set_accel_leaves(timing.accel.leaves);
    let mut dump_sink = match open_dump(&timing.dump) {
        Ok(sink) => sink,
        Err(code) => return code,
    };
    let mut trace = EventTrace::new();
    let result = if let Some(dump) = dump_sink.as_mut() {
        let mut tee = TeeSink {
            trace: &mut trace,
            dump,
        };
        machine.run_observed(timing.max_steps, &mut tee)
    } else {
        machine.run_observed(timing.max_steps, &mut trace)
    };
    if let Err(code) = finish_dump(dump_sink) {
        return code;
    }
    let report = match simulate(&trace, &timing.config) {
        Ok(report) => report,
        Err(error) => {
            eprintln!("simir: timing failed: {error}");
            return ExitCode::from(5);
        }
    };
    if let Some(path) = &timing.events_out {
        let text = crate::trace::render_events(&trace);
        if let Err(code) = write_trace_file(path, &text) {
            return code;
        }
    }
    print_timing(&report);
    finish_guest(result, timing.max_steps, machine.state().pc())
}

fn read_boot_asset(
    path: &std::path::Path,
    what: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, ExitCode> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(error) => {
            eprintln!("simir: cannot read {what} {}: {error}", path.display());
            return Err(ExitCode::from(2));
        }
    };
    if !meta.is_file() {
        eprintln!("simir: {what} {} is not a regular file", path.display());
        return Err(ExitCode::from(2));
    }
    if meta.len() > max_bytes {
        eprintln!(
            "simir: {what} {} is {} bytes, exceeds board RAM limit {max_bytes}",
            path.display(),
            meta.len()
        );
        return Err(ExitCode::from(2));
    }
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("simir: cannot read {what} {}: {error}", path.display());
            return Err(ExitCode::from(2));
        }
    };
    // Re-check after reading in case the file grew between metadata and read.
    if bytes.len() as u64 > max_bytes {
        eprintln!(
            "simir: {what} {} grew past board RAM limit {max_bytes}",
            path.display()
        );
        return Err(ExitCode::from(2));
    }
    Ok(bytes)
}

/// Minimal valid newc cpio archive containing only the TRAILER!!! entry (110 bytes).
fn empty_newc_archive() -> Vec<u8> {
    let mut out = Vec::with_capacity(110);
    let mut header = String::from("070701");
    for value in [0u32, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 11, 0] {
        header.push_str(&format!("{value:08x}"));
    }
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(b"TRAILER!!!\0");
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
    out
}

fn cmd_boot(boot: BootArgs) -> ExitCode {
    print_accel_notices(&boot.accel);
    let plan = match backend_plan(&boot.backends) {
        Ok(plan) => plan,
        Err(code) => return code,
    };
    if plan.requires_shared_ram() {
        eprintln!("simir: boot supports canonical-blk backends only (vhost-user needs run)");
        return ExitCode::from(2);
    }
    let ram_limit = boot
        .board
        .ram
        .iter()
        .fold(0u64, |acc, r| acc.saturating_add(r.size));
    let read = |path: &PathBuf, what: &str| read_boot_asset(path, what, ram_limit);
    let fw = match read(&boot.bios, "firmware") {
        Ok(v) => v,
        Err(code) => return code,
    };
    let kernel = match read(&boot.kernel, "kernel") {
        Ok(v) => v,
        Err(code) => return code,
    };
    let initrd = match &boot.initrd {
        Some(path) => match read(path, "initrd") {
            Ok(v) => v,
            Err(code) => return code,
        },
        // Disk-root workload (`initrd = none`): a valid empty newc archive keeps the boot
        // layout's non-empty initrd contract while Linux falls through to root=/dev/vda.
        None => empty_newc_archive(),
    };
    let (layout, dtb) = match prepare_boot(&boot.board, &fw, &kernel, &initrd, &boot.append) {
        Ok(v) => v,
        Err(error) => {
            eprintln!("simir: boot layout failed: {error}");
            return ExitCode::from(2);
        }
    };
    let image = BootImage {
        firmware: &fw,
        kernel: &kernel,
        initrd: &initrd,
        dtb: &dtb,
    };
    let mut machine = match BootMachine::with_backends(&boot.board, layout, &image, &plan) {
        Ok(m) => m,
        Err(error) => {
            eprintln!("simir: cannot prepare boot: {error}");
            return ExitCode::from(2);
        }
    };
    machine.set_accel_leaves(boot.accel.leaves);
    if let Some(path) = &boot.checkpoint_in {
        let started = Instant::now();
        let checkpoint = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                eprintln!("simir: cannot read {}: {error}", path.display());
                return ExitCode::from(2);
            }
        };
        if let Err(error) = machine.restore_checkpoint(&checkpoint) {
            eprintln!("simir: cannot restore {}: {error}", path.display());
            return ExitCode::from(2);
        }
        eprintln!(
            "simir: boot checkpoint restored: {} bytes in {} us",
            checkpoint.len(),
            started.elapsed().as_micros()
        );
    }
    let paused_now = boot.checkpoint_at.is_some_and(|at| machine.steps() >= at);
    let mut dump_sink = match open_dump(&boot.dump) {
        Ok(sink) => sink,
        Err(code) => return code,
    };
    let (output, steps, traps, pc, stop) = if paused_now {
        (
            String::new(),
            machine.steps(),
            machine.traps(),
            machine.pc(),
            BootStop::Checkpoint,
        )
    } else {
        let limit = boot
            .checkpoint_at
            .map_or(boot.max_steps, |at| at.min(boot.max_steps));
        let result = if let Some(dump) = dump_sink.as_mut() {
            machine.run_observed(limit, Some(&boot.stop_marker), LINUX_FORBIDDEN, dump)
        } else {
            machine.run(limit, Some(&boot.stop_marker), LINUX_FORBIDDEN)
        };
        let stop = if boot
            .checkpoint_at
            .is_some_and(|at| result.stop == BootStop::MaxSteps && result.steps >= at)
        {
            BootStop::Checkpoint
        } else {
            result.stop
        };
        (result.output, result.steps, result.traps, result.pc, stop)
    };
    if let Err(code) = finish_dump(dump_sink) {
        return code;
    }
    let paused = stop == BootStop::Checkpoint;
    print!("{output}");
    if let Some(path) = &boot.checkpoint_out {
        let started = Instant::now();
        let saved = match machine.save_checkpoint() {
            Ok(saved) => saved,
            Err(error) => {
                eprintln!("simir: cannot save checkpoint {}: {error}", path.display());
                return ExitCode::from(2);
            }
        };
        if let Err(code) = write_checkpoint_file(path, &saved) {
            return code;
        }
        eprintln!(
            "simir: boot checkpoint saved: {} bytes at step {} (pc=0x{:x} traps={}) in {} us",
            saved.len(),
            steps,
            pc,
            traps,
            started.elapsed().as_micros()
        );
    }
    eprintln!("simir: boot stop={stop:?} steps={steps} traps={traps} pc=0x{pc:x}");
    if paused {
        return ExitCode::SUCCESS;
    }
    match stop {
        BootStop::Marker(_) => ExitCode::SUCCESS,
        BootStop::Exit(0) => ExitCode::SUCCESS,
        BootStop::Checkpoint => ExitCode::SUCCESS,
        BootStop::Forbidden(_) | BootStop::Exit(_) => ExitCode::from(1),
        BootStop::MaxSteps => ExitCode::from(2),
    }
}

struct DoctorCheck {
    status: &'static str,
    name: &'static str,
    detail: String,
}

fn is_executable(path: &PathBuf) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// `simir doctor`: host/toolchain/config self-diagnostics. Missing optional tools are
/// SKIP; a configured-but-unusable tool or config is FAIL (exit 2). Read-only, no files
/// written.
fn cmd_doctor(config_path: Option<&PathBuf>) -> ExitCode {
    let mut checks = vec![DoctorCheck {
        status: "OK",
        name: "build",
        detail: format!(
            "simir {PKG_VERSION} profile={PROFILE_NAME} artifact={} source={}",
            machine::artifact_hex(),
            machine::SOURCE_DIGEST_HEX
        ),
    }];
    match config_path {
        Some(path) => checks.push(DoctorCheck {
            status: "OK",
            name: "config",
            detail: format!("{}", path.display()),
        }),
        None => checks.push(DoctorCheck {
            status: "SKIP",
            name: "config",
            detail: "--config not given".into(),
        }),
    }
    for (name, env_key) in [
        ("tool qemu", "SIM_QEMU"),
        ("tool clang", "SIM_CC"),
        ("tool ld.lld", "SIM_LLD"),
        ("tool llvm-mc", "SIM_LLVM_MC"),
        ("tool llvm-objdump", "SIM_OBJDUMP"),
    ] {
        match std::env::var_os(env_key) {
            None => checks.push(DoctorCheck {
                status: "SKIP",
                name,
                detail: format!("{env_key} unset"),
            }),
            Some(value) if value.is_empty() => checks.push(DoctorCheck {
                status: "SKIP",
                name,
                detail: format!("{env_key} empty"),
            }),
            Some(value) => {
                let path = PathBuf::from(&value);
                if is_executable(&path) {
                    checks.push(DoctorCheck {
                        status: "OK",
                        name,
                        detail: path.display().to_string(),
                    });
                } else {
                    checks.push(DoctorCheck {
                        status: "FAIL",
                        name,
                        detail: format!(
                            "{} not found or not executable ({env_key})",
                            path.display()
                        ),
                    });
                }
            }
        }
    }
    let ok = checks.iter().filter(|c| c.status == "OK").count();
    let skip = checks.iter().filter(|c| c.status == "SKIP").count();
    let fail = checks.iter().filter(|c| c.status == "FAIL").count();
    println!("simir doctor: {ok} ok, {skip} skip, {fail} fail");
    for check in &checks {
        println!("[{}] {}: {}", check.status, check.name, check.detail);
    }
    if fail == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}

/// Run the CLI with the process arguments (binary name omitted).
pub fn run() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    run_args(&raw)
}

/// Run the CLI with explicit arguments (binary name omitted).
pub fn run_args(raw: &[String]) -> ExitCode {
    if raw.first().map(String::as_str) == Some("mcp") {
        return crate::mcp::run(&raw[1..]);
    }
    if raw.first().map(String::as_str) == Some("mcp-worker") {
        return crate::mcp::live::run_worker(&raw[1..]);
    }
    let (globals, args) = match split_globals(raw) {
        Ok(split) => split,
        Err(error) => {
            eprintln!("simir: {error}");
            eprintln!("Try: simir --help");
            return ExitCode::from(2);
        }
    };
    let loaded_config: Option<(PathBuf, Config)> = match &globals.config {
        Some(path) => match std::fs::read_to_string(path) {
            Ok(text) => match parse_config(&text) {
                Ok(config) => Some((path.clone(), config)),
                Err(error) => {
                    eprintln!("simir: config {}: {error}", path.display());
                    return ExitCode::from(2);
                }
            },
            Err(error) => {
                eprintln!("simir: cannot read config {}: {error}", path.display());
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    if globals.accel_list {
        if !args.is_empty() || globals.print_config {
            eprintln!(
                "simir: --accel-list takes no command and cannot be combined with --print-config"
            );
            return ExitCode::from(2);
        }
        print!("{}", accel_list_text());
        return ExitCode::SUCCESS;
    }
    let config = loaded_config
        .as_ref()
        .map(|(_, config)| config.clone())
        .unwrap_or_default();
    match parse_with_config(&args, &config, globals.print_config) {
        Ok(Command::Help) => {
            print!("{}", usage());
            ExitCode::SUCCESS
        }
        Ok(Command::Version) => {
            println!(
                "simir {PKG_VERSION} profile={PROFILE_NAME} artifact={} source={}",
                machine::artifact_hex(),
                machine::SOURCE_DIGEST_HEX
            );
            ExitCode::SUCCESS
        }
        Ok(Command::PrintConfig(entries)) => {
            for (key, value) in entries {
                println!("{key}={value}");
            }
            ExitCode::SUCCESS
        }
        Ok(Command::Doctor) => cmd_doctor(loaded_config.as_ref().map(|(path, _)| path)),
        Ok(Command::Run(run)) => cmd_run(run),
        Ok(Command::Timing(timing)) => cmd_timing(*timing),
        Ok(Command::Boot(boot)) => cmd_boot(boot),
        Ok(Command::Inspect(inspect)) => cmd_inspect(inspect),
        Ok(Command::Ckpt(ckpt)) => cmd_ckpt(ckpt),
        Ok(Command::Debug(debug)) => cmd_debug(debug),
        Err(e) => {
            eprintln!("simir: {e}");
            eprintln!("Try: simir --help");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_asset_reader_rejects_non_files_and_oversized_assets() {
        let dir = std::env::temp_dir().join(format!("simir-boot-asset-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("asset.bin");
        std::fs::write(&file, b"abc").unwrap();
        assert_eq!(read_boot_asset(&file, "asset", 3).unwrap(), b"abc");
        assert_eq!(
            read_boot_asset(&file, "asset", 2).unwrap_err(),
            ExitCode::from(2)
        );
        assert_eq!(
            read_boot_asset(&dir, "asset", 100).unwrap_err(),
            ExitCode::from(2)
        );
        assert_eq!(
            read_boot_asset(&dir.join("missing.bin"), "asset", 100).unwrap_err(),
            ExitCode::from(2)
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
