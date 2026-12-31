// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Live single-hart ELF session runner for `simir mcp` (Batch D increment).
//!
//! The MCP server spawns an internal `simir mcp-worker` child process that owns the
//! non-Send `Machine` in its main thread. A stdin reader thread feeds JSON commands to the
//! child loop; the child runs chunked `run_block_budget` steps with the observation-off
//! fast path by default, and writes atomic manifest updates plus JSONL session log entries
//! and optional `events.jsonl` dump records (`TraceRecord` lines).

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use machine::{Machine, StepOutcome};
use trace_view::sink::RecordSink;
use trace_view::{ActionKind, ErrorCode, TraceError};

use crate::json::Json;
use crate::mcp::{self, Server, ToolOutcome, arg_u64, err};

const CHUNK_STEPS: u64 = 1024;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct LiveHandle {
    pub(crate) id: String,
    stdin: Mutex<ChildStdin>,
    child: Mutex<Child>,
    rx: Mutex<Receiver<String>>,
    next_id: AtomicU64,
    state: Mutex<String>,
}

impl std::fmt::Debug for LiveHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveHandle").field("id", &self.id).finish()
    }
}

impl Drop for LiveHandle {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub(crate) fn start(server: &Server, args: &Json) -> ToolOutcome {
    let Some(elf_rel) = args.get("elf").and_then(Json::as_str) else {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            "session_start requires elf",
            "pass a workspace-relative ELF path and optional flat config text",
        ));
    };
    let config_text = args.get("config").and_then(Json::as_str).unwrap_or("");
    let config = match crate::frontend::cli::parse_config(config_text) {
        Ok(config) => config,
        Err(error) => {
            return ToolOutcome::fail(err(
                ErrorCode::InvalidArgument,
                format!("config: {error}"),
                "call simir.config_validate and pass valid key=value text",
            ));
        }
    };
    if config.harts.is_some_and(|h| h != 1) {
        return ToolOutcome::fail(err(
            ErrorCode::Unavailable,
            "live MCP session supports single-hart ELF machines",
            "use harts=1 or the CLI for SMP/boot workloads",
        ));
    }
    if config.stop_marker.is_some() || config.append.is_some() {
        return ToolOutcome::fail(err(
            ErrorCode::Unavailable,
            "stop_marker/append options are not supported by the live MCP runner",
            "omit stop_marker/append in the session config",
        ));
    }
    let max_steps = config.max_steps.unwrap_or(1_000_000);
    let elf_path = match mcp::confined_path(&server.workspace, elf_rel) {
        Ok(path) => path,
        Err(error) => return ToolOutcome::fail(error),
    };
    let id = args
        .get("id")
        .and_then(Json::as_str)
        .unwrap_or("live")
        .to_string();
    if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            "invalid session id",
            "use a short kebab name",
        ));
    }
    let dir = server.workspace.join(".simir/sessions").join(&id);
    {
        let registry = server.live.lock().unwrap();
        if registry.contains_key(&id) || dir.exists() {
            return ToolOutcome::fail(err(
                ErrorCode::InvalidArgument,
                format!("session {id} already exists"),
                "pass a different id or reuse the existing session",
            ));
        }
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => {
            return ToolOutcome::fail(err(
                ErrorCode::Unavailable,
                format!("cannot resolve current executable: {error}"),
                "run the installed simir binary",
            ));
        }
    };
    let mut child = match Command::new(&exe)
        .args([
            "mcp-worker",
            "--dir",
            &dir.to_string_lossy(),
            "--id",
            &id,
            "--elf",
            &elf_path.to_string_lossy(),
            "--config-text",
            config_text,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            return ToolOutcome::fail(err(
                ErrorCode::Unavailable,
                format!("cannot spawn mcp-worker: {error}"),
                "check the simir binary and workspace permissions",
            ));
        }
    };
    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            let _ = child.kill();
            let _ = fs::remove_dir_all(&dir);
            return ToolOutcome::fail(err(
                ErrorCode::Internal,
                "mcp-worker stdout unavailable",
                "retry session_start",
            ));
        }
    };
    let stdin = match child.stdin.take() {
        Some(stdin) => stdin,
        None => {
            let _ = child.kill();
            let _ = fs::remove_dir_all(&dir);
            return ToolOutcome::fail(err(
                ErrorCode::Internal,
                "mcp-worker stdin unavailable",
                "retry session_start",
            ));
        }
    };
    let (line_tx, line_rx) = mpsc::channel::<String>();
    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            match line {
                Ok(line) => {
                    if line_tx.send(line).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    let ready = match line_rx.recv_timeout(CONTROL_TIMEOUT) {
        Ok(line) => Json::parse(line.trim()).unwrap_or(Json::Null),
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_dir_all(&dir);
            return ToolOutcome::fail(err(
                ErrorCode::Unavailable,
                "mcp-worker did not become ready",
                "check session directory permissions and ELF/config validity",
            ));
        }
    };
    if ready.get("ready").and_then(Json::as_bool) != Some(true) {
        let message = ready
            .get("message")
            .and_then(Json::as_str)
            .unwrap_or("worker initialization failed")
            .to_string();
        let _ = child.kill();
        let _ = child.wait();
        let _ = fs::remove_dir_all(&dir);
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            message,
            "check board/profile compatibility and ELF/config",
        ));
    }
    let state = ready
        .get("state")
        .and_then(Json::as_str)
        .unwrap_or("paused")
        .to_string();
    let steps = ready.get("steps").and_then(Json::as_u64).unwrap_or(0);
    let data = Json::object(vec![
        ("session", Json::String(id.clone())),
        ("state", Json::String(state.clone())),
        ("steps", Json::Number(steps.to_string())),
        ("max_steps", Json::Number(max_steps.to_string())),
        (
            "message",
            Json::String(format!(
                "started {state}; call session_control action=resume"
            )),
        ),
    ]);
    let handle = Arc::new(LiveHandle {
        id: id.clone(),
        stdin: Mutex::new(stdin),
        child: Mutex::new(child),
        rx: Mutex::new(line_rx),
        next_id: AtomicU64::new(1),
        state: Mutex::new(state),
    });
    server.live.lock().unwrap().insert(id.clone(), handle);
    ToolOutcome::ok(
        data.to_json(),
        format!("session {id} started paused (max_steps={max_steps})"),
    )
    .with_evidence(
        Json::Array(vec![crate::mcp::session::manifest_evidence(
            "manifest.json",
        )])
        .to_json(),
    )
}

pub(crate) fn run_worker(args: &[String]) -> std::process::ExitCode {
    let mut dir = None;
    let mut id = String::from("live");
    let mut elf = None;
    let mut config_text = String::new();
    let mut i = 0;
    while i < args.len() {
        let value = args.get(i + 1).cloned().unwrap_or_default();
        match args[i].as_str() {
            "--dir" => dir = Some(PathBuf::from(value)),
            "--id" => id = value,
            "--elf" => elf = Some(PathBuf::from(value)),
            "--config-text" => config_text = value,
            _ => {}
        }
        i += 2;
    }
    let (Some(dir), Some(elf)) = (dir, elf) else {
        eprintln!("mcp-worker: missing --dir or --elf");
        return std::process::ExitCode::from(2);
    };

    match run_worker_session(dir, id, elf, &config_text) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("mcp-worker: {error}");
            std::process::ExitCode::from(2)
        }
    }
}

struct Worker {
    machine: Machine,
    dir: PathBuf,
    id: String,
    config: String,
    profile: String,
    max_steps: u64,
    state: String,
    running: bool,
    exit: Option<u32>,
    steps: u64,
    traps: u64,
    pc: u64,
    artifacts: Vec<String>,
    log_seq: u64,
    dump_active: bool,
    events: Option<BufWriter<File>>,
}

impl Worker {
    fn log(&mut self, level: &str, source: &str, message: &str) {
        self.log_seq += 1;
        let line = format!(
            "{{\"seq\":{},\"level\":{},\"source\":{},\"message\":{}}}\n",
            self.log_seq,
            Json::String(level.into()).to_json(),
            Json::String(source.into()).to_json(),
            Json::String(message.into()).to_json()
        );
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("session.log.jsonl"))
        {
            let _ = file.write_all(line.as_bytes());
        }
    }

    fn write_manifest(&self) -> Result<(), String> {
        let progress = Json::object(vec![
            ("steps", Json::Number(self.steps.to_string())),
            ("traps", Json::Number(self.traps.to_string())),
            ("pc", Json::Number(self.pc.to_string())),
            (
                "exit",
                self.exit
                    .map_or(Json::Null, |c| Json::Number(c.to_string())),
            ),
        ]);
        let artifacts: Vec<Json> = self
            .artifacts
            .iter()
            .map(|a| Json::String(a.clone()))
            .collect();
        let manifest = Json::object(vec![
            ("schema", Json::String(mcp::SESSION_SCHEMA_ID.into())),
            ("id", Json::String(self.id.clone())),
            ("state", Json::String(self.state.clone())),
            ("profile", Json::String(self.profile.clone())),
            ("config", Json::parse(&self.config).unwrap_or(Json::Null)),
            ("progress", progress),
            ("artifacts", Json::Array(artifacts)),
        ]);
        let tmp = self.dir.join("manifest.json.tmp");
        fs::write(&tmp, manifest.to_json()).map_err(|e| e.to_string())?;
        fs::rename(&tmp, self.dir.join("manifest.json")).map_err(|e| e.to_string())
    }

    fn update_machine_status(&mut self, exit: Option<u32>) {
        self.steps = self.machine.steps();
        self.traps = self.machine.traps();
        self.pc = self.machine.state().pc();
        if exit.is_some() {
            self.exit = exit;
        }
    }

    fn step_loop(&mut self, count: u64) -> Option<u32> {
        let mut exit = None;
        let dump = self.events.is_some();
        for _ in 0..count {
            let outcome = if dump {
                let mut buf = Vec::new();
                {
                    let mut sink = RecordSink::new(|record| buf.push(record));
                    let outcome = self.machine.step_observed(&mut sink);
                    if let Some(writer) = self.events.as_mut() {
                        for record in &buf {
                            let _ = writeln!(writer, "{}", record.to_json());
                        }
                    }
                    outcome
                }
            } else {
                self.machine.step()
            };
            if let StepOutcome::Exited(code) = outcome {
                exit = Some(code);
                break;
            }
        }
        if let Some(writer) = self.events.as_mut() {
            let _ = writer.flush();
        }
        exit
    }

    fn reply(
        &self,
        id: u64,
        ok: bool,
        code: Option<&str>,
        message: &str,
        detail: Option<Json>,
    ) -> String {
        let mut items = vec![
            ("id", Json::Number(id.to_string())),
            ("ok", Json::Bool(ok)),
            ("state", Json::String(self.state.clone())),
            ("message", Json::String(message.into())),
        ];
        if let Some(code) = code {
            items.push(("code", Json::String(code.into())));
        }
        if let Some(detail) = detail {
            items.push(("detail", detail));
        }
        Json::object(items).to_json()
    }

    fn handle_line(&mut self, line: &str, out: &mut impl Write) {
        let Ok(request) = Json::parse(line) else {
            let _ = writeln!(
                out,
                "{}",
                self.reply(0, false, Some("invalid_argument"), "invalid JSON", None)
            );
            let _ = out.flush();
            return;
        };
        let id = request.get("id").and_then(Json::as_u64).unwrap_or(0);
        let cmd = request.get("cmd").and_then(Json::as_str).unwrap_or("");
        let response = match cmd {
            "pause" => {
                if self.running {
                    self.running = false;
                    self.log("info", "control", "paused");
                }
                self.state = "paused".into();
                let _ = self.write_manifest();
                self.reply(id, true, None, "paused", None)
            }
            "resume" => {
                if self.exit.is_some() {
                    self.reply(
                        id,
                        false,
                        Some("invalid_state"),
                        "session has already exited",
                        None,
                    )
                } else if self.running {
                    self.reply(id, true, None, "already running", None)
                } else {
                    self.running = true;
                    self.state = "running".into();
                    self.log("info", "control", "resumed");
                    let _ = self.write_manifest();
                    self.reply(id, true, None, "resumed", None)
                }
            }
            "step" => {
                if self.running {
                    self.reply(
                        id,
                        false,
                        Some("invalid_state"),
                        "session is running; pause first",
                        None,
                    )
                } else if self.exit.is_some() {
                    self.reply(
                        id,
                        false,
                        Some("invalid_state"),
                        "session has already exited",
                        None,
                    )
                } else {
                    let count = request
                        .get("steps")
                        .and_then(Json::as_u64)
                        .unwrap_or(1)
                        .clamp(1, 100_000);
                    let exit = self.step_loop(count);
                    self.update_machine_status(exit);
                    self.log("info", "control", &format!("stepped {count}"));
                    let _ = self.write_manifest();
                    self.reply(id, true, None, &format!("stepped {count}"), None)
                }
            }
            "checkpoint" => {
                if self.running {
                    self.reply(
                        id,
                        false,
                        Some("invalid_state"),
                        "session is running; pause first",
                        None,
                    )
                } else {
                    let name = request
                        .get("name")
                        .and_then(Json::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("checkpoint-{}", self.machine.steps()));
                    if name.is_empty()
                        || name.contains('/')
                        || name.contains('\\')
                        || name.contains("..")
                    {
                        self.reply(
                            id,
                            false,
                            Some("invalid_argument"),
                            "invalid checkpoint name",
                            None,
                        )
                    } else {
                        match self.machine.save_checkpoint() {
                            Ok(bytes) => {
                                let file = format!("{name}.ckpt");
                                let path = self.dir.join("artifacts").join(&file);
                                match fs::write(&path, &bytes) {
                                    Ok(()) => {
                                        self.artifacts.push(file.clone());
                                        self.log(
                                            "info",
                                            "checkpoint",
                                            &format!("saved {file} bytes={}", bytes.len()),
                                        );
                                        let _ = self.write_manifest();
                                        self.reply(
                                            id,
                                            true,
                                            None,
                                            &format!("checkpoint saved ({})", bytes.len()),
                                            Some(Json::object(vec![
                                                ("artifact", Json::String(file)),
                                                ("bytes", Json::Number(bytes.len().to_string())),
                                                (
                                                    "steps",
                                                    Json::Number(self.machine.steps().to_string()),
                                                ),
                                            ])),
                                        )
                                    }
                                    Err(error) => self.reply(
                                        id,
                                        false,
                                        Some("unavailable"),
                                        &format!("checkpoint write failed: {error}"),
                                        None,
                                    ),
                                }
                            }
                            Err(error) => self.reply(
                                id,
                                false,
                                Some("unavailable"),
                                &format!("checkpoint save failed: {error}"),
                                None,
                            ),
                        }
                    }
                }
            }
            "restore" => {
                if self.running {
                    self.reply(
                        id,
                        false,
                        Some("invalid_state"),
                        "session is running; pause first",
                        None,
                    )
                } else {
                    let name = request
                        .get("name")
                        .and_then(Json::as_str)
                        .unwrap_or("")
                        .to_string();
                    let file = if name.ends_with(".ckpt") {
                        name
                    } else {
                        format!("{name}.ckpt")
                    };
                    let path = self.dir.join("artifacts").join(&file);
                    match fs::read(&path) {
                        Ok(bytes) => match self.machine.restore_checkpoint(&bytes) {
                            Ok(()) => {
                                self.events = None;
                                self.dump_active = false;
                                self.exit = None;
                                self.update_machine_status(None);
                                self.state = "paused".into();
                                self.log("info", "checkpoint", &format!("restored {file}"));
                                let _ = self.write_manifest();
                                self.reply(id, true, None, &format!("restored {file}"), None)
                            }
                            Err(error) => self.reply(
                                id,
                                false,
                                Some("unavailable"),
                                &format!("restore failed: {error}"),
                                None,
                            ),
                        },
                        Err(error) => self.reply(
                            id,
                            false,
                            Some("invalid_argument"),
                            &format!("checkpoint file not found: {error}"),
                            None,
                        ),
                    }
                }
            }
            "dump_on" => match OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.dir.join("events.jsonl"))
            {
                Ok(file) => {
                    self.events = Some(BufWriter::new(file));
                    self.dump_active = true;
                    self.log("info", "dump", "event dump started");
                    let _ = self.write_manifest();
                    self.reply(id, true, None, "event dump started", None)
                }
                Err(error) => self.reply(
                    id,
                    false,
                    Some("unavailable"),
                    &format!("cannot open events.jsonl: {error}"),
                    None,
                ),
            },
            "dump_off" => {
                if let Some(mut writer) = self.events.take() {
                    let _ = writer.flush();
                }
                self.dump_active = false;
                self.log("info", "dump", "event dump stopped");
                let _ = self.write_manifest();
                self.reply(id, true, None, "event dump stopped", None)
            }
            other => self.reply(
                id,
                false,
                Some("invalid_argument"),
                &format!("unknown worker command {other}"),
                None,
            ),
        };
        let _ = writeln!(out, "{response}");
        let _ = out.flush();
    }
}

fn run_worker_session(
    dir: PathBuf,
    id: String,
    elf: PathBuf,
    config_text: &str,
) -> Result<(), String> {
    let config = crate::frontend::cli::parse_config(config_text).map_err(|e| e.to_string())?;
    if config.harts.is_some_and(|h| h != 1) {
        return Err("live MCP session supports single-hart ELF machines".into());
    }
    if config.stop_marker.is_some() || config.append.is_some() {
        return Err("stop_marker/append not supported in live MCP runner".into());
    }
    let board = match config.board {
        Some(board) => board,
        None => machine::BoardSpec::by_name("virt").ok_or("default virt board unavailable")?,
    };
    let profile = match config.profile {
        Some(profile_arg) => profile_arg.profile(),
        None => board.default_profile,
    };
    let profile_name = config
        .profile
        .map(|p| p.name())
        .unwrap_or("base")
        .to_string();
    let max_steps = config.max_steps.unwrap_or(1_000_000);
    let bytes = fs::read(&elf).map_err(|e| format!("cannot read ELF: {e}"))?;
    fs::create_dir_all(dir.join("artifacts")).map_err(|e| e.to_string())?;
    let machine = Machine::with_profile(&bytes, profile, &board)
        .map_err(|e| format!("cannot load ELF: {e}"))?;
    let config_json = Json::object(vec![
        ("board", Json::String(board.name.to_string())),
        ("profile", Json::String(profile_name.clone())),
        ("harts", Json::Number("1".into())),
        ("max_steps", Json::Number(max_steps.to_string())),
    ])
    .to_json();
    let pc = machine.state().pc();
    let mut worker = Worker {
        machine,
        dir,
        id,
        config: config_json,
        profile: profile_name,
        max_steps,
        state: "paused".into(),
        running: false,
        exit: None,
        steps: 0,
        traps: 0,
        pc,
        artifacts: Vec::new(),
        log_seq: 0,
        dump_active: false,
        events: None,
    };
    worker.log("info", "session", "started paused");
    worker.write_manifest()?;
    let mut out = std::io::stdout().lock();
    let ready = Json::object(vec![
        ("id", Json::Number("0".into())),
        ("ready", Json::Bool(true)),
        ("state", Json::String("paused".into())),
        ("steps", Json::Number("0".into())),
    ]);
    writeln!(out, "{}", ready.to_json()).map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())?;
    let (line_tx, line_rx) = mpsc::channel::<String>();
    thread::spawn(move || {
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            match line {
                Ok(line) => {
                    if line_tx.send(line).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    loop {
        if !worker.running {
            match line_rx.recv() {
                Ok(line) => worker.handle_line(&line, &mut out),
                Err(_) => break,
            }
        } else {
            while let Ok(line) = line_rx.try_recv() {
                worker.handle_line(&line, &mut out);
                if !worker.running {
                    break;
                }
            }
            if !worker.running {
                continue;
            }
            if worker.machine.steps() >= worker.max_steps {
                worker.running = false;
                worker.state = "paused".into();
                worker.log("warn", "control", "max_steps reached");
                let _ = worker.write_manifest();
                continue;
            }
            let budget = (worker.max_steps - worker.machine.steps()).min(CHUNK_STEPS);
            let exit = worker.step_loop(budget);
            worker.update_machine_status(exit);
            if let Some(code) = exit {
                worker.running = false;
                worker.state = "paused".into();
                worker.log("info", "session", &format!("guest exited code={code}"));
                let _ = worker.write_manifest();
            } else {
                let _ = worker.write_manifest();
            }
        }
    }
    Ok(())
}

fn parse_action(
    args: &Json,
    profile: trace_view::CapabilityProfile,
) -> Result<ActionKind, TraceError> {
    let Some(action) = args.get("action").and_then(Json::as_str) else {
        return Err(err(
            ErrorCode::InvalidArgument,
            "session_control requires action",
            "actions: pause, resume, step, checkpoint, restore_checkpoint, dump_start, dump_stop",
        ));
    };
    let Some(kind) = ActionKind::ALL.iter().copied().find(|a| a.name() == action) else {
        return Err(err(
            ErrorCode::InvalidArgument,
            format!("unknown action {action}"),
            "call simir.capabilities for allowed_actions",
        ));
    };
    if !profile.allows_action(kind) {
        return Err(err(
            ErrorCode::NotAllowed,
            format!("profile cannot issue action {action}"),
            "use the developer profile for GDB actions",
        ));
    }
    Ok(kind)
}

pub(crate) fn control(server: &Server, args: &Json) -> ToolOutcome {
    let kind = match parse_action(args, server.profile) {
        Ok(kind) => kind,
        Err(error) => return ToolOutcome::fail(error),
    };
    if matches!(kind, ActionKind::GdbAttach | ActionKind::GdbDetach) {
        return ToolOutcome::fail(err(
            ErrorCode::Unavailable,
            "GDB attach/detach is not supported by the live MCP runner",
            "use simir debug gdb on the ELF in a separate process",
        ));
    }
    let Some(session_id) = args.get("session").and_then(Json::as_str) else {
        return ToolOutcome::fail(err(
            ErrorCode::InvalidArgument,
            "session_control requires session",
            "pass the live session id from session_start",
        ));
    };
    let handle = match server.live.lock().unwrap().get(session_id).cloned() {
        Some(handle) => handle,
        None => {
            return ToolOutcome::fail(err(
                ErrorCode::InvalidState,
                format!("session {session_id} is not a live session"),
                "start a live session with simir.session_start; offline artifacts are read-only",
            ));
        }
    };
    let step_count = match arg_u64(args, "steps") {
        Ok(v) => v.unwrap_or(1),
        Err(e) => return ToolOutcome::fail(e),
    };
    let (cmd, extra) = match kind {
        ActionKind::Pause => ("pause".to_string(), None),
        ActionKind::Resume => ("resume".to_string(), None),
        ActionKind::Step => (
            "step".to_string(),
            Some(("steps".to_string(), Json::Number(step_count.to_string()))),
        ),
        ActionKind::Checkpoint => (
            "checkpoint".to_string(),
            args.get("name")
                .and_then(Json::as_str)
                .map(|n| ("name".to_string(), Json::String(n.into()))),
        ),
        ActionKind::RestoreCheckpoint => {
            let Some(name) = args.get("name").and_then(Json::as_str) else {
                return ToolOutcome::fail(err(
                    ErrorCode::InvalidArgument,
                    "restore_checkpoint requires name",
                    "pass a checkpoint artifact name from artifacts_list",
                ));
            };
            (
                "restore".to_string(),
                Some(("name".to_string(), Json::String(name.into()))),
            )
        }
        ActionKind::DumpStart => ("dump_on".to_string(), None),
        ActionKind::DumpStop => ("dump_off".to_string(), None),
        ActionKind::VerifyCheckpoint => {
            let mut verify_args =
                Json::Object(vec![("session".into(), Json::String(handle.id.clone()))]);
            if let Some(name) = args.get("name").cloned()
                && let Json::Object(items) = &mut verify_args
            {
                items.push(("name".into(), name));
            }
            return crate::mcp::session::checkpoint_verify(server, &verify_args);
        }
        ActionKind::GdbAttach | ActionKind::GdbDetach => {
            return ToolOutcome::fail(err(
                ErrorCode::Unavailable,
                "GDB attach/detach is not supported by the live MCP runner",
                "use simir debug gdb on the ELF in a separate process",
            ));
        }
    };
    let request_id = handle.next_id.fetch_add(1, Ordering::Relaxed);
    let mut items = vec![
        ("id".to_string(), Json::Number(request_id.to_string())),
        ("cmd".to_string(), Json::String(cmd.clone())),
    ];
    if let Some((key, value)) = extra {
        items.push((key, value));
    }
    let line = Json::Object(items).to_json();
    if let Ok(mut stdin) = handle.stdin.lock()
        && (writeln!(stdin, "{line}").is_err() || stdin.flush().is_err())
    {
        return ToolOutcome::fail(err(
            ErrorCode::Unavailable,
            "live session worker stdin closed",
            "inspect simir.session_status/session_log",
        ));
    }
    let deadline = Instant::now() + CONTROL_TIMEOUT;
    let rx = handle.rx.lock().unwrap();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return ToolOutcome::fail(err(
                ErrorCode::Unavailable,
                "live session worker did not reply",
                "inspect simir.session_status/session_log",
            ));
        }
        let line = match rx.recv_timeout(remaining) {
            Ok(line) => line,
            Err(_) => {
                return ToolOutcome::fail(err(
                    ErrorCode::Unavailable,
                    "live session worker did not reply",
                    "inspect simir.session_status/session_log",
                ));
            }
        };
        let Ok(response) = Json::parse(line.trim()) else {
            continue;
        };
        if response.get("id").and_then(Json::as_u64) != Some(request_id) {
            continue;
        }
        let ok = response.get("ok").and_then(Json::as_bool).unwrap_or(false);
        let state = response
            .get("state")
            .and_then(Json::as_str)
            .unwrap_or("paused")
            .to_string();
        *handle.state.lock().unwrap() = state.clone();
        if ok {
            let message = response
                .get("message")
                .and_then(Json::as_str)
                .unwrap_or("ok")
                .to_string();
            let mut data_items = vec![
                ("session", Json::String(handle.id.clone())),
                ("state", Json::String(state)),
                ("message", Json::String(message.clone())),
            ];
            if let Some(detail) = response.get("detail").cloned() {
                data_items.push(("detail", detail));
            }
            return ToolOutcome::ok(Json::object(data_items).to_json(), message).with_evidence(
                Json::Array(vec![crate::mcp::session::manifest_evidence(
                    "manifest.json",
                )])
                .to_json(),
            );
        }
        let message = response
            .get("message")
            .and_then(Json::as_str)
            .unwrap_or("control failed")
            .to_string();
        let code = match response.get("code").and_then(Json::as_str) {
            Some("invalid_argument") => ErrorCode::InvalidArgument,
            Some("unavailable") => ErrorCode::Unavailable,
            Some("not_allowed") => ErrorCode::NotAllowed,
            _ => ErrorCode::InvalidState,
        };
        return ToolOutcome::fail(err(
            code,
            message,
            "current state is available in simir.session_status; allowed actions in simir.capabilities",
        ));
    }
}

pub(crate) fn restore_tool(server: &Server, args: &Json) -> ToolOutcome {
    let mut items = vec![(
        "action".to_string(),
        Json::String("restore_checkpoint".into()),
    )];
    if let Json::Object(object_items) = args {
        for (key, value) in object_items.clone() {
            if key != "action" {
                items.push((key, value));
            }
        }
    }
    control(server, &Json::Object(items))
}
