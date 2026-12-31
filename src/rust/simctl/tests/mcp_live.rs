// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Live MCP session golden test: start/step/checkpoint/restore/dump/log via the real
//! `simir mcp` stdio server and its internal `mcp-worker` child process.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::thread;
use std::time::Duration;

use simctl::json::Json;

fn tiny_elf(entry: u64, code: &[u32]) -> Vec<u8> {
    let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    let phoff = 64u64;
    let phentsize = 56u16;
    let code_off = phoff + u64::from(phentsize);
    let mut b = vec![0u8; (code_off as usize) + bytes.len()];
    b[0..4].copy_from_slice(b"\x7fELF");
    b[4] = 2;
    b[5] = 1;
    b[6] = 1;
    b[16..18].copy_from_slice(&2u16.to_le_bytes());
    b[18..20].copy_from_slice(&243u16.to_le_bytes());
    b[20..24].copy_from_slice(&1u32.to_le_bytes());
    b[24..32].copy_from_slice(&entry.to_le_bytes());
    b[32..40].copy_from_slice(&phoff.to_le_bytes());
    b[52..54].copy_from_slice(&64u16.to_le_bytes());
    b[54..56].copy_from_slice(&phentsize.to_le_bytes());
    b[56..58].copy_from_slice(&1u16.to_le_bytes());
    let ph = phoff as usize;
    b[ph..ph + 4].copy_from_slice(&1u32.to_le_bytes());
    b[ph + 4..ph + 8].copy_from_slice(&5u32.to_le_bytes());
    b[ph + 8..ph + 16].copy_from_slice(&code_off.to_le_bytes());
    b[ph + 16..ph + 24].copy_from_slice(&entry.to_le_bytes());
    b[ph + 24..ph + 32].copy_from_slice(&entry.to_le_bytes());
    b[ph + 32..ph + 40].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
    b[ph + 40..ph + 48].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
    b[ph + 48..ph + 52].copy_from_slice(&0x1000u32.to_le_bytes());
    b[(code_off as usize)..].copy_from_slice(&bytes);
    b
}

struct McpProcess {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: u64,
}

impl McpProcess {
    fn spawn(workspace: &std::path::Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_simir"))
            .args([
                "mcp",
                "--profile",
                "developer",
                "--workspace",
                workspace.to_str().unwrap(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdin,
            stdout,
            next: 1,
        }
    }

    fn request(&mut self, method: &str, params: Json) -> Json {
        let id = self.next;
        self.next += 1;
        let line = Json::object(vec![
            ("jsonrpc", Json::String("2.0".into())),
            ("id", Json::Number(id.to_string())),
            ("method", Json::String(method.into())),
            ("params", params),
        ])
        .to_json();
        writeln!(self.stdin, "{line}").unwrap();
        self.stdin.flush().unwrap();
        let mut response = String::new();
        self.stdout.read_line(&mut response).unwrap();
        Json::parse(response.trim()).unwrap()
    }

    fn tool(&mut self, name: &str, args: Json) -> Json {
        let response = self.request(
            "tools/call",
            Json::object(vec![
                ("name", Json::String(name.into())),
                ("arguments", args),
            ]),
        );
        response.get("result").cloned().unwrap()
    }
}

impl Drop for McpProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn envelope(proc: &mut McpProcess, name: &str, args: Json) -> Json {
    let result = proc.tool(name, args);
    result.get("structuredContent").cloned().unwrap()
}

fn assert_ok(env: &Json, context: &str) {
    assert_eq!(
        env.get("ok").and_then(Json::as_bool),
        Some(true),
        "{context} failed: {}",
        env.to_json()
    );
}

fn data<'a>(env: &'a Json, key: &str) -> &'a Json {
    env.get("data").unwrap().get(key).unwrap()
}

fn status_steps(proc: &mut McpProcess) -> u64 {
    let env = envelope(proc, "simir.session_status", Json::Object(Vec::new()));
    assert_ok(&env, "session_status");
    data(&env, "progress")
        .get("steps")
        .and_then(Json::as_u64)
        .unwrap()
}

fn control(proc: &mut McpProcess, action: &str, extra: Vec<(&str, Json)>) -> Json {
    let mut items = Vec::new();
    items.push(("session", Json::String("live".into())));
    items.push(("action", Json::String(action.into())));
    for (key, value) in extra {
        items.push((key, value));
    }
    envelope(proc, "simir.session_control", Json::object(items))
}

#[test]
fn live_session_control_checkpoint_restore_dump_and_log() {
    let dir = std::env::temp_dir().join(format!("simir-mcp-live-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let elf = tiny_elf(0x8000_0000, &[0x0010_0093, 0x0000_006f]);
    fs::write(dir.join("probe.elf"), elf).unwrap();
    let mut proc = McpProcess::spawn(&dir);

    let start = envelope(
        &mut proc,
        "simir.session_start",
        Json::object(vec![
            ("elf", Json::String("probe.elf".into())),
            ("id", Json::String("live".into())),
            (
                "config",
                Json::String("board=virt\nprofile=base\nmax_steps=5\n".into()),
            ),
        ]),
    );
    assert_ok(&start, "session_start");
    assert_eq!(data(&start, "state").as_str(), Some("paused"));
    assert_eq!(status_steps(&mut proc), 0);

    let dump = control(&mut proc, "dump_start", Vec::new());
    assert_ok(&dump, "dump_start");

    let step1 = control(&mut proc, "step", vec![("steps", Json::Number("1".into()))]);
    assert_ok(&step1, "step1");
    assert_eq!(status_steps(&mut proc), 1);
    let summary = envelope(
        &mut proc,
        "simir.trace_summary",
        Json::object(vec![("session", Json::String("live".into()))]),
    );
    assert_ok(&summary, "trace_summary");
    assert!(data(&summary, "records").as_u64().unwrap() > 0);

    let checkpoint = control(
        &mut proc,
        "checkpoint",
        vec![("name", Json::String("ckpt1".into()))],
    );
    assert_ok(&checkpoint, "checkpoint");
    assert_eq!(
        data(&checkpoint, "detail")
            .get("artifact")
            .and_then(Json::as_str),
        Some("ckpt1.ckpt")
    );
    let verify = envelope(
        &mut proc,
        "simir.checkpoint_verify",
        Json::object(vec![
            ("session", Json::String("live".into())),
            ("name", Json::String("ckpt1.ckpt".into())),
        ]),
    );
    assert_ok(&verify, "checkpoint_verify");
    assert_eq!(data(&verify, "verified").as_bool(), Some(true));

    let step2 = control(&mut proc, "step", vec![("steps", Json::Number("1".into()))]);
    assert_ok(&step2, "step2");
    assert_eq!(status_steps(&mut proc), 2);
    let restore = control(
        &mut proc,
        "restore_checkpoint",
        vec![("name", Json::String("ckpt1".into()))],
    );
    assert_ok(&restore, "restore");
    assert_eq!(status_steps(&mut proc), 1);

    let resume = control(&mut proc, "resume", Vec::new());
    assert_ok(&resume, "resume");
    let mut steps = 1;
    for _ in 0..100 {
        thread::sleep(Duration::from_millis(30));
        steps = status_steps(&mut proc);
        if steps >= 5 {
            break;
        }
    }
    assert_eq!(steps, 5, "resume should reach max_steps");
    let stop = control(&mut proc, "dump_stop", Vec::new());
    assert_ok(&stop, "dump_stop");

    let summary2 = envelope(
        &mut proc,
        "simir.trace_summary",
        Json::object(vec![("session", Json::String("live".into()))]),
    );
    assert_ok(&summary2, "trace_summary2");
    assert!(data(&summary2, "records").as_u64().unwrap() > 1);

    let log = envelope(
        &mut proc,
        "simir.session_log",
        Json::object(vec![
            ("session", Json::String("live".into())),
            ("limit", Json::Number("50".into())),
        ]),
    );
    assert_ok(&log, "session_log");
    let items = data(&log, "items").as_array().unwrap();
    assert!(items.len() >= 5);
    let messages: Vec<String> = items
        .iter()
        .filter_map(|item| {
            item.get("message")
                .and_then(Json::as_str)
                .map(str::to_string)
        })
        .collect();
    let sources: Vec<String> = items
        .iter()
        .filter_map(|item| {
            item.get("source")
                .and_then(Json::as_str)
                .map(str::to_string)
        })
        .collect();
    assert!(messages.iter().any(|m| m.contains("started")));
    assert!(messages.iter().any(|m| m.contains("stepped")));
    assert!(sources.iter().any(|s| s == "checkpoint"));
    assert!(messages.iter().any(|m| m.contains("restored")));
    assert!(messages.iter().any(|m| m.contains("max_steps")));

    let resource = proc.request(
        "resources/read",
        Json::object(vec![(
            "uri",
            Json::String("simir://session/live/trace/summary".into()),
        )]),
    );
    assert!(resource.get("result").is_some());
    let _ = fs::remove_dir_all(&dir);
}

fn run_to_max_steps(tag: &str, dump: bool) -> Json {
    let dir = std::env::temp_dir().join(format!("simir-mcp-equiv-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let elf = tiny_elf(0x8000_0000, &[0x0010_0093, 0x0000_006f]);
    fs::write(dir.join("probe.elf"), elf).unwrap();
    let mut proc = McpProcess::spawn(&dir);
    let start = envelope(
        &mut proc,
        "simir.session_start",
        Json::object(vec![
            ("elf", Json::String("probe.elf".into())),
            ("id", Json::String("live".into())),
            (
                "config",
                Json::String("board=virt\nprofile=base\nmax_steps=10\n".into()),
            ),
        ]),
    );
    assert_ok(&start, "equiv session_start");
    if dump {
        let d = control(&mut proc, "dump_start", Vec::new());
        assert_ok(&d, "equiv dump_start");
    }
    let resume = control(&mut proc, "resume", Vec::new());
    assert_ok(&resume, "equiv resume");
    let mut progress = Json::Null;
    for _ in 0..100 {
        thread::sleep(Duration::from_millis(20));
        let env = envelope(&mut proc, "simir.session_status", Json::Object(Vec::new()));
        assert_ok(&env, "equiv status");
        let data = env.get("data").unwrap();
        progress = data.get("progress").cloned().unwrap_or(Json::Null);
        if progress.get("steps").and_then(Json::as_u64).unwrap_or(0) >= 10 {
            break;
        }
    }
    assert_eq!(progress.get("steps").and_then(Json::as_u64), Some(10));
    if dump {
        let d = control(&mut proc, "dump_stop", Vec::new());
        assert_ok(&d, "equiv dump_stop");
    }
    drop(proc);
    let _ = fs::remove_dir_all(&dir);
    progress
}

#[test]
fn observer_off_and_dump_progress_are_equivalent() {
    let fast = run_to_max_steps("fast", false);
    let dumped = run_to_max_steps("dump", true);
    assert_eq!(
        fast.get("steps").and_then(Json::as_u64),
        dumped.get("steps").and_then(Json::as_u64)
    );
    assert_eq!(
        fast.get("traps").and_then(Json::as_u64),
        dumped.get("traps").and_then(Json::as_u64)
    );
    assert_eq!(
        fast.get("pc").and_then(Json::as_u64),
        dumped.get("pc").and_then(Json::as_u64)
    );
    assert_eq!(
        fast.get("exit").and_then(Json::as_u64),
        dumped.get("exit").and_then(Json::as_u64)
    );
}
