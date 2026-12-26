//! CLI evidence for `inspect dtb` verify/discovery and `run` with an external DTB, cold
//! canonical-blk bindings and serial input. Hermetic: tiny inline ELF guests and generated
//! DTBs, no toolchain or QEMU required.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use machine::dtb::{DtbConfig, build_dtb};

fn tmp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simir-platform-cli-{tag}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn simctl(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_simctl"))
        .args(args)
        .output()
        .expect("spawn simctl")
}

/// Minimal RV64 ELF with one PT_LOAD at 0x8000_0000: write FINISHER_PASS (0x5555) to the
/// virt test-exit page (0x0010_0000), then spin.
fn exit_guest_elf() -> Vec<u8> {
    let code: [u32; 5] = [
        0x0010_02b7, // lui t0, 0x100
        0x0000_5337, // lui t1, 0x5
        0x5553_0313, // addi t1, t1, 0x555 -> t1 = 0x5555
        0x0062_a023, // sw t1, 0(t0)
        0x0000_006f, // jal x0, 0
    ];
    let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
    let entry = 0x8000_0000u64;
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

#[test]
fn inspect_dtb_summarizes_the_full_platform_and_fails_closed() {
    let dir = tmp_dir("inspect");
    let dtb = dir.join("full.dtb");
    fs::write(&dtb, build_dtb(&DtbConfig::virt_full())).unwrap();
    let out = simctl(&["inspect", "dtb", dtb.to_str().unwrap()]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("verify OK"), "{text}");
    assert!(text.contains("/fw-cfg@10100000"), "{text}");
    assert!(text.contains("/soc/virtio_mmio@10001000"), "{text}");
    assert!(text.contains("/soc/virtio_mmio@10008000"), "{text}");
    assert!(text.contains("plic source 8"), "{text}");
    assert!(text.contains("console: /soc/serial@10000000"), "{text}");

    let bad = dir.join("bad.dtb");
    fs::write(&bad, b"not a dtb").unwrap();
    let out = simctl(&["inspect", "dtb", bad.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2));
    let out = simctl(&["inspect", "dtb", dir.join("missing.dtb").to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn run_accepts_dtb_backends_and_serial_input() {
    let dir = tmp_dir("run");
    let elf = dir.join("guest.elf");
    fs::write(&elf, exit_guest_elf()).unwrap();
    let dtb = dir.join("full.dtb");
    fs::write(&dtb, build_dtb(&DtbConfig::virt_full())).unwrap();
    let image = dir.join("disk.img");
    fs::write(&image, vec![0xa5u8; 1024]).unwrap();
    let input = dir.join("input.txt");
    fs::write(&input, b"hi").unwrap();
    let binding = format!(
        "/soc/virtio_mmio@10001000=canonical-blk:{}",
        image.display()
    );

    // External DTB replaces the preset; the guest still exits through test-exit.
    let out = simctl(&[
        "run",
        elf.to_str().unwrap(),
        "--dtb",
        dtb.to_str().unwrap(),
        "--backend",
        &binding,
        "--serial-in",
        input.to_str().unwrap(),
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Preset full board with the same binding.
    let out = simctl(&[
        "run",
        elf.to_str().unwrap(),
        "--board",
        "virt-full",
        "--backend",
        &binding,
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Invalid image geometry fails closed at construction (exit 2).
    let bad_image = dir.join("bad.img");
    fs::write(&bad_image, vec![0u8; 513]).unwrap();
    let out = simctl(&[
        "run",
        elf.to_str().unwrap(),
        "--board",
        "virt-full",
        "--backend",
        &format!(
            "/soc/virtio_mmio@10001000=canonical-blk:{}",
            bad_image.display()
        ),
    ]);
    assert_eq!(out.status.code(), Some(2));

    // vhost-user-blk needs host support; typed rejection here.
    let out = simctl(&[
        "run",
        elf.to_str().unwrap(),
        "--board",
        "virt-full",
        "--backend",
        "/soc/virtio_mmio@10001000=vhost-user-blk:/tmp/missing.sock",
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("vhost-user"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Unmatched selector fails closed.
    let out = simctl(&[
        "run",
        elf.to_str().unwrap(),
        "--backend",
        &format!("/soc/missing=canonical-blk:{}", image.display()),
    ]);
    assert_eq!(out.status.code(), Some(2));

    // boot keeps rejecting --dtb (layout generates the DTB).
    let out = simctl(&[
        "boot",
        "linux",
        "--bios",
        "f",
        "--kernel",
        "k",
        "--initrd",
        "i",
        "--dtb",
        dtb.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(2));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn run_prints_captured_uart_output() {
    let dir = tmp_dir("uart");
    // Guest: echo one pushed RX byte to TX, then exit. UART at 0x1000_0000.
    // lui t0,0x10000 ; lbu a0,0(t0) ; sb a0,0(t0) ; lui t0,0x100 ;
    // lui t1,0x5 ; addi t1,t1,0x555 ; sw t1,0(t0) ; jal x0,0
    let code: [u32; 8] = [
        0x1000_02b7, // lui t0, 0x10000
        0x0002_c503, // lbu a0, 0(t0)
        0x00a2_8023, // sb a0, 0(t0)
        0x0010_02b7, // lui t0, 0x100
        0x0000_5337, // lui t1, 0x5
        0x5553_0313, // addi t1, t1, 0x555 -> t1 = 0x5555
        0x0062_a023, // sw t1, 0(t0)
        0x0000_006f, // jal x0, 0
    ];
    let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
    let mut elf = exit_guest_elf();
    // Replace the single PT_LOAD payload: same header layout, new code bytes.
    let code_off = 64 + 56;
    elf.truncate(code_off);
    elf.extend_from_slice(&bytes);
    let len = bytes.len() as u64;
    elf[code_off - 56 + 32..code_off - 56 + 40].copy_from_slice(&len.to_le_bytes());
    elf[code_off - 56 + 40..code_off - 56 + 48].copy_from_slice(&len.to_le_bytes());
    let elf_path = dir.join("echo.elf");
    fs::write(&elf_path, elf).unwrap();
    let input = dir.join("in.txt");
    fs::write(&input, b"Z").unwrap();
    let out = simctl(&[
        "run",
        elf_path.to_str().unwrap(),
        "--serial-in",
        input.to_str().unwrap(),
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "Z");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn two_axis_words_leaf_controls_and_relaxed_surface_rules() {
    let dir = tmp_dir("two-axis");
    let elf = dir.join("guest.elf");
    fs::write(&elf, exit_guest_elf()).unwrap();
    let elf_path = elf.to_str().unwrap();
    let trace = dir.join("trace.txt");
    let events = dir.join("events.txt");
    let ckpt = dir.join("state.ckpt");
    let trace_path = trace.to_str().unwrap();
    let events_path = events.to_str().unwrap();
    let ckpt_path = ckpt.to_str().unwrap();

    // Legacy alias and two-axis words both run the plain guest.
    for argv in [
        vec!["run", elf_path, "--perf-tier", "fast", "--max-steps", "100"],
        vec![
            "run",
            elf_path,
            "--perf-tier",
            "semantic",
            "--max-steps",
            "100",
        ],
        vec![
            "run",
            elf_path,
            "--accuracy",
            "state",
            "--speed",
            "relaxed",
            "--max-steps",
            "100",
        ],
        vec![
            "run",
            elf_path,
            "--accuracy",
            "timing",
            "--speed",
            "semantic",
            "--max-steps",
            "100",
        ],
        vec![
            "run",
            elf_path,
            "--accuracy",
            "events",
            "--max-steps",
            "100",
        ],
    ] {
        let out = simctl(&argv);
        assert_eq!(
            out.status.code(),
            Some(0),
            "{argv:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Relaxed rejects cadence-bound surfaces: timing model and trace export.
    for argv in [
        vec![
            "run",
            elf_path,
            "--perf-tier",
            "fast",
            "--rvfi-out",
            trace_path,
        ],
        vec![
            "run",
            elf_path,
            "--perf-tier",
            "fast",
            "--events-out",
            events_path,
        ],
        vec!["timing", elf_path, "--perf-tier", "fast"],
        vec![
            "run",
            elf_path,
            "--accuracy",
            "state",
            "--speed",
            "relaxed",
            "--rvfi-out",
            trace_path,
        ],
        vec!["timing", elf_path, "--accuracy", "events"],
    ] {
        let out = simctl(&argv);
        assert_eq!(out.status.code(), Some(2), "{argv:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("requires accuracy") || err.contains("incompatible"),
            "{argv:?}: {err}"
        );
    }
    assert!(!trace.exists());
    assert!(!events.exists());

    // Relaxed keeps checkpoint save/restore and debug gdb (N2 cadence-independence audit).
    let out = simctl(&[
        "run",
        elf_path,
        "--perf-tier",
        "fast",
        "--max-steps",
        "100",
        "--checkpoint-out",
        ckpt_path,
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(ckpt.is_file());
    let out = simctl(&[
        "run",
        elf_path,
        "--perf-tier",
        "fast",
        "--max-steps",
        "100",
        "--checkpoint-out",
        ckpt_path,
        "--checkpoint-at",
        "1",
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = simctl(&[
        "run",
        elf_path,
        "--perf-tier",
        "fast",
        "--max-steps",
        "100",
        "--checkpoint-in",
        ckpt_path,
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    for argv in [
        vec![
            "--print-config",
            "debug",
            "gdb",
            elf_path,
            "--speed",
            "relaxed",
        ],
        vec![
            "--print-config",
            "boot",
            "linux",
            "--bios",
            "f",
            "--kernel",
            "k",
            "--initrd",
            "i",
            "--speed",
            "relaxed",
        ],
    ] {
        let out = simctl(&argv);
        assert_eq!(
            out.status.code(),
            Some(0),
            "{argv:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("accuracy=state"), "{argv:?}: {text}");
        assert!(text.contains("speed=relaxed"), "{argv:?}: {text}");
    }

    // --accel-list prints the leaf registry.
    let out = simctl(&["--accel-list"]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    for leaf in [
        "ram-page-cache",
        "irq-cache",
        "effects-fusion",
        "direct-memory",
        "hostsimd",
        "wfi-idle-fast-forward",
        "parallel-batch",
        "dbt",
        "intra-machine-mt",
    ] {
        assert!(text.contains(leaf), "missing leaf {leaf}: {text}");
    }
    assert!(text.contains("available=no"));
    // Unavailable native leaves fail closed.
    let out = simctl(&["run", elf_path, "--accel", "dbt"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("spike-gated"));

    // Leaf-driven speed raise prints a notice; --no-accel removes a leaf.
    let out = simctl(&[
        "run",
        elf_path,
        "--accel",
        "ram-page-cache",
        "--max-steps",
        "100",
    ]);
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stderr).contains("raises speed reference -> semantic"));
    let out = simctl(&[
        "run",
        elf_path,
        "--speed",
        "semantic",
        "--no-accel",
        "ram-page-cache",
        "--no-accel",
        "irq-cache",
        "--max-steps",
        "100",
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // --print-config reports accuracy/speed/leaves/surfaces.
    let out = simctl(&[
        "--print-config",
        "run",
        elf_path,
        "--speed",
        "semantic",
        "--no-accel",
        "irq-cache",
        "--events-out",
        events_path,
    ]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("accuracy=timing"), "{text}");
    assert!(text.contains("speed=semantic"), "{text}");
    assert!(
        text.contains("leaves=ram-page-cache,effects-fusion,direct-memory,hostsimd"),
        "{text}"
    );
    assert!(text.contains("surfaces=events"), "{text}");
    fs::remove_dir_all(&dir).unwrap();
}
