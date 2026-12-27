// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Trace golden gates (T-TRACE-GOLDEN): checkpoint split partition of events/RVFI
//! (modulo per-run seq/order counters), profile isolation (base vs sstc), and run/timing
//! event equivalence on a hermetic tiny guest. Uses inline ELF, no toolchain/QEMU.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn out_dir(name: &str) -> PathBuf {
    let dir = match std::env::var_os("CARGO_TARGET_TMPDIR") {
        Some(path) => PathBuf::from(path).join("trace_golden").join(name),
        None => std::env::temp_dir()
            .join("simir-trace-golden-tests")
            .join(name),
    };
    fs::create_dir_all(&dir).expect("create out dir");
    dir
}

fn simctl_bin() -> PathBuf {
    Path::new(env!("CARGO_BIN_EXE_simir")).to_path_buf()
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run(args: &[&str]) -> Run {
    let output = Command::new(simctl_bin())
        .args(args)
        .output()
        .expect("run simctl");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// Minimal RV64 ELF with one PT_LOAD at `entry`.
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
    b[48..52].copy_from_slice(&0x1000u32.to_le_bytes());
    b[code_off as usize..].copy_from_slice(&bytes);
    b
}

/// Straight-line guest: arithmetic chain then FINISHER_PASS write and spin.
fn golden_guest_elf() -> Vec<u8> {
    tiny_elf(
        0x8000_0000,
        &[
            0x0010_02b7, // lui t0, 0x100
            0x0410_0313, // addi t1, zero, 0x41
            0x0030_0393, // addi t2, zero, 3
            0x0073_0333, // add t1, t1, t2
            0x0013_0313, // addi t1, t1, 1
            0x4073_03b3, // sub t2, t1, t2
            0x0053_4313, // xori t1, t1, 5
            0x0013_0313, // addi t1, t1, 1
            0x0000_5337, // lui t1, 0x5
            0x5553_0313, // addi t1, t1, 0x555
            0x0062_a023, // sw t1, 0(t0) -> FINISHER_PASS
            0x0000_006f, // jal x0, 0
        ],
    )
}

/// Strip the render-only header comment and the per-run `seq=` counter from each event
/// line. The remaining text is the semantic event body used for partition comparison.
fn event_bodies(text: &str) -> Vec<String> {
    assert!(
        text.starts_with("; simIR event trace v1"),
        "event dump header missing: {}",
        text.lines().next().unwrap_or("")
    );
    text.lines()
        .filter(|line| !line.starts_with(';'))
        .map(|line| {
            let rest = line
                .strip_prefix("seq=")
                .expect("event line starts with seq=");
            let (_, body) = rest.split_once(' ').expect("seq counter followed by body");
            body.to_string()
        })
        .collect()
}

/// Strip the `rvfi_order=` counter from each RVFI record; all other fields must match.
fn rvfi_bodies(text: &str) -> Vec<String> {
    assert!(
        text.starts_with("; simIR rvfi-style trace v1"),
        "rvfi dump header missing"
    );
    text.lines()
        .filter(|line| line.starts_with("rvfi_valid=1 "))
        .map(|line| {
            let mut parts = line.splitn(3, ' ');
            let valid = parts.next().expect("valid field");
            let order = parts.next().expect("order field");
            assert!(order.starts_with("rvfi_order="), "bad rvfi record: {line}");
            format!("{valid} {}", parts.next().unwrap_or(""))
        })
        .collect()
}

#[test]
fn checkpoint_split_partitions_events_and_rvfi() {
    let out = out_dir("checkpoint_split");
    let elf = out.join("guest.elf");
    fs::write(&elf, golden_guest_elf()).expect("write elf");
    let elf_s = elf.to_str().unwrap();

    let base_events = out.join("base.events");
    let base_rvfi = out.join("base.rvfi");
    let base = run(&[
        "run",
        elf_s,
        "--max-steps",
        "100",
        "--events-out",
        base_events.to_str().unwrap(),
        "--rvfi-out",
        base_rvfi.to_str().unwrap(),
    ]);
    assert_eq!(base.code, 0, "baseline must PASS: {}", base.stderr);

    let ckpt = out.join("mid.ckpt");
    let first_events = out.join("first.events");
    let first_rvfi = out.join("first.rvfi");
    let first = run(&[
        "run",
        elf_s,
        "--max-steps",
        "100",
        "--checkpoint-at",
        "4",
        "--checkpoint-out",
        ckpt.to_str().unwrap(),
        "--events-out",
        first_events.to_str().unwrap(),
        "--rvfi-out",
        first_rvfi.to_str().unwrap(),
    ]);
    assert_eq!(
        first.code, 0,
        "checkpoint pause must exit 0: {}",
        first.stderr
    );
    assert!(
        first.stderr.contains("checkpoint saved at step 4"),
        "stderr: {}",
        first.stderr
    );

    let tail_events = out.join("tail.events");
    let tail_rvfi = out.join("tail.rvfi");
    let tail = run(&[
        "run",
        elf_s,
        "--max-steps",
        "100",
        "--checkpoint-in",
        ckpt.to_str().unwrap(),
        "--events-out",
        tail_events.to_str().unwrap(),
        "--rvfi-out",
        tail_rvfi.to_str().unwrap(),
    ]);
    assert_eq!(tail.code, 0, "resumed run must PASS: {}", tail.stderr);

    let base_events_text = fs::read_to_string(&base_events).expect("read base events");
    let first_events_text = fs::read_to_string(&first_events).expect("read first events");
    let tail_events_text = fs::read_to_string(&tail_events).expect("read tail events");
    let base_bodies = event_bodies(&base_events_text);
    let first_bodies = event_bodies(&first_events_text);
    let tail_bodies = event_bodies(&tail_events_text);
    assert_eq!(
        base_bodies.len(),
        23,
        "golden guest: 11 fetch + 11 commit + 1 store event:\n{base_events_text}"
    );
    assert_eq!(
        first_bodies.len(),
        8,
        "4 steps = 4 fetch + 4 commit events:\n{first_events_text}"
    );
    assert_eq!(
        first_bodies.len() + tail_bodies.len(),
        base_bodies.len(),
        "checkpoint split must conserve events"
    );
    let mut joined = first_bodies.clone();
    joined.extend(tail_bodies);
    assert_eq!(joined, base_bodies, "first+tail events must equal baseline");

    let base_rvfi_text = fs::read_to_string(&base_rvfi).expect("read base rvfi");
    let first_rvfi_text = fs::read_to_string(&first_rvfi).expect("read first rvfi");
    let tail_rvfi_text = fs::read_to_string(&tail_rvfi).expect("read tail rvfi");
    let base_records = rvfi_bodies(&base_rvfi_text);
    let first_records = rvfi_bodies(&first_rvfi_text);
    let tail_records = rvfi_bodies(&tail_rvfi_text);
    assert_eq!(base_records.len(), 11, "golden guest retires 11 steps");
    assert_eq!(first_records.len(), 4, "4 steps = 4 RVFI records");
    assert_eq!(first_records.len() + tail_records.len(), base_records.len());
    let mut joined_records = first_records;
    joined_records.extend(tail_records);
    assert_eq!(
        joined_records, base_records,
        "first+tail rvfi must equal baseline"
    );
}

#[test]
fn profile_choice_does_not_change_observations() {
    let out = out_dir("profile_isolation");
    let elf = out.join("guest.elf");
    fs::write(&elf, golden_guest_elf()).expect("write elf");
    let elf_s = elf.to_str().unwrap();

    let events_base = out.join("base.events");
    let rvfi_c5 = out.join("c5.rvfi");
    let events_x1 = out.join("x1.events");
    let rvfi_x1 = out.join("x1.rvfi");

    let c5 = run(&[
        "run",
        elf_s,
        "--profile",
        "base",
        "--max-steps",
        "100",
        "--events-out",
        events_base.to_str().unwrap(),
        "--rvfi-out",
        rvfi_c5.to_str().unwrap(),
    ]);
    assert_eq!(c5.code, 0, "c5 run must PASS: {}", c5.stderr);
    let x1 = run(&[
        "run",
        elf_s,
        "--profile",
        "sstc",
        "--max-steps",
        "100",
        "--events-out",
        events_x1.to_str().unwrap(),
        "--rvfi-out",
        rvfi_x1.to_str().unwrap(),
    ]);
    assert_eq!(x1.code, 0, "x1 run must PASS: {}", x1.stderr);

    assert_eq!(
        fs::read_to_string(&events_base).expect("c5 events"),
        fs::read_to_string(&events_x1).expect("x1 events"),
        "profile choice must not change the event stream"
    );
    assert_eq!(
        fs::read_to_string(&rvfi_c5).expect("c5 rvfi"),
        fs::read_to_string(&rvfi_x1).expect("x1 rvfi"),
        "profile choice must not change the RVFI stream"
    );
}

#[test]
fn timing_events_match_run_events() {
    let out = out_dir("timing_vs_run");
    let elf = out.join("guest.elf");
    fs::write(&elf, golden_guest_elf()).expect("write elf");
    let elf_s = elf.to_str().unwrap();

    let run_events = out.join("run.events");
    let timing_events = out.join("timing.events");
    let run_result = run(&[
        "run",
        elf_s,
        "--max-steps",
        "100",
        "--events-out",
        run_events.to_str().unwrap(),
    ]);
    assert_eq!(run_result.code, 0, "run must PASS: {}", run_result.stderr);
    let timing_result = run(&[
        "timing",
        elf_s,
        "--max-steps",
        "100",
        "--events-out",
        timing_events.to_str().unwrap(),
    ]);
    assert_eq!(
        timing_result.code, 0,
        "timing must PASS: {}",
        timing_result.stderr
    );
    assert!(
        timing_result.stdout.contains("timing: cycles="),
        "timing report must print: {}",
        timing_result.stdout
    );
    assert_eq!(
        fs::read_to_string(&run_events).expect("run events"),
        fs::read_to_string(&timing_events).expect("timing events"),
        "timing observation must match run event stream"
    );
}

#[test]
fn dump_log_filters_by_layer_category_and_step_range() {
    let out = out_dir("dump_log");
    let elf = out.join("guest.elf");
    fs::write(&elf, golden_guest_elf()).expect("write elf");
    let elf_s = elf.to_str().unwrap();
    let dump = out.join("dump.log");

    let result = run(&[
        "run",
        elf_s,
        "--max-steps",
        "100",
        "--dump",
        dump.to_str().unwrap(),
        "--dump-layer",
        "ir,event",
        "--dump-category",
        "decode,memory,commit",
        "--dump-from",
        "2",
        "--dump-to",
        "4",
    ]);
    assert_eq!(result.code, 0, "dump run must PASS: {}", result.stderr);
    let text = fs::read_to_string(&dump).expect("read dump");
    assert!(text.contains("layer=ir category=decode seq=2"), "{text}");
    assert!(text.contains("layer=event category=commit seq=4"), "{text}");
    assert!(
        text.contains("layer=event category=memory seq=2 fetch"),
        "{text}"
    );
    assert!(!text.contains("seq=0"), "{text}");
    assert!(!text.contains("seq=1"), "{text}");
    assert!(!text.contains("seq=5"), "{text}");
    assert!(!text.contains("layer=dialect"), "{text}");
    assert!(!text.contains("category=effects"), "{text}");

    // Timing keeps the full trace and streams the selected dialect layer.
    let timing_dump = out.join("timing.dump");
    let timing = run(&[
        "timing",
        elf_s,
        "--max-steps",
        "100",
        "--dump",
        timing_dump.to_str().unwrap(),
        "--dump-layer",
        "dialect",
        "--dump-category",
        "memory",
    ]);
    assert_eq!(timing.code, 0, "timing dump must PASS: {}", timing.stderr);
    assert!(
        timing.stdout.contains("timing: cycles="),
        "{}",
        timing.stdout
    );
    let text = fs::read_to_string(&timing_dump).expect("read timing dump");
    assert!(
        text.contains("layer=dialect dialect=platform-ir category=memory"),
        "{text}"
    );
    assert!(text.contains("kind=fetch"), "{text}");
    assert!(!text.contains("layer=event"), "{text}");

    // `--dump -` streams to stderr without changing guest output.
    let stderr_dump = run(&[
        "run",
        elf_s,
        "--max-steps",
        "100",
        "--dump",
        "-",
        "--dump-layer",
        "ir",
        "--dump-category",
        "decode",
    ]);
    assert_eq!(stderr_dump.code, 0, "{}", stderr_dump.stderr);
    assert!(
        stderr_dump
            .stderr
            .contains("layer=ir category=decode seq=0")
    );
}
