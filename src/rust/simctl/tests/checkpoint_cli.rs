//! F-CKPT CLI evidence (ADR 0011): `run --checkpoint-in/out/at`, `ckpt read|verify`,
//! `--version` artifact/source, byte-identical continuation for single-hart and SMP runs,
//! and fail-closed exit codes. Hermetic: inline ELF guests, no toolchain or QEMU.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simir-ckpt-cli-{tag}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn simctl(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_simctl"))
        .args(args)
        .output()
        .expect("spawn simctl")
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
    b[ph + 48..ph + 52].copy_from_slice(&0x1000u32.to_le_bytes());
    b[(code_off as usize)..].copy_from_slice(&bytes);
    b
}

/// lui t0,0x100; lui t1,0x5; addi t1,t1,0x555; sw t1,0(t0); jal x0,0 -> test-exit PASS.
fn exit_guest_elf() -> Vec<u8> {
    tiny_elf(
        0x8000_0000,
        &[
            0x0010_02b7,
            0x0000_5337,
            0x5553_0313,
            0x0062_a023,
            0x0000_006f,
        ],
    )
}

/// jal x0,0: spins forever until the step budget stops it.
fn spin_guest_elf() -> Vec<u8> {
    tiny_elf(0x8000_0000, &[0x0000_006f])
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("utf-8 path")
}

fn copy_file(src: &Path, dst: &Path) {
    fs::copy(src, dst).unwrap();
}

#[test]
fn run_checkpoint_roundtrip_matches_uninterrupted_run() {
    let dir = tmp_dir("roundtrip");
    let elf = dir.join("exit.elf");
    fs::write(&elf, exit_guest_elf()).unwrap();
    let final_ckpt = dir.join("final.ckpt");
    let mid_ckpt = dir.join("mid.ckpt");
    let resumed_ckpt = dir.join("resumed.ckpt");

    // Uninterrupted run saves the final checkpoint when the guest exits.
    let out = simctl(&[
        "run",
        path_str(&elf),
        "--max-steps",
        "100",
        "--checkpoint-out",
        path_str(&final_ckpt),
    ]);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("guest PASS"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(final_ckpt.is_file());

    // Container inspection and verification.
    let out = simctl(&["ckpt", "verify", path_str(&final_ckpt)]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("verify OK"), "{text}");
    assert!(text.contains("8 sections"), "{text}");
    let out = simctl(&["ckpt", "read", path_str(&final_ckpt)]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("magic SIMIRCHK"), "{text}");
    assert!(
        text.contains("format: version=1 format_abi=1 state_abi=1 device_abi=1"),
        "{text}"
    );
    assert!(text.contains("section: board"), "{text}");
    assert!(text.contains("section: scheduler"), "{text}");
    assert!(text.contains("payload:"), "{text}");

    // Pause at step 2 (guest needs 4 steps to exit), then resume to exit.
    let out = simctl(&[
        "run",
        path_str(&elf),
        "--max-steps",
        "100",
        "--checkpoint-at",
        "2",
        "--checkpoint-out",
        path_str(&mid_ckpt),
    ]);
    assert_eq!(out.status.code(), Some(0));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("checkpoint saved at step 2"), "{err}");
    assert!(!err.contains("guest PASS"), "{err}");
    let out = simctl(&["ckpt", "verify", path_str(&mid_ckpt)]);
    assert_eq!(out.status.code(), Some(0));

    let out = simctl(&[
        "run",
        path_str(&elf),
        "--max-steps",
        "100",
        "--checkpoint-in",
        path_str(&mid_ckpt),
        "--checkpoint-out",
        path_str(&resumed_ckpt),
    ]);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("guest PASS"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        fs::read(&resumed_ckpt).unwrap(),
        fs::read(&final_ckpt).unwrap(),
        "resumed run must reach a byte-identical final checkpoint"
    );

    // Restoring a checkpoint already past --checkpoint-at pauses immediately (no extra step).
    let below_ckpt = dir.join("below.ckpt");
    let out = simctl(&[
        "run",
        path_str(&elf),
        "--max-steps",
        "100",
        "--checkpoint-in",
        path_str(&mid_ckpt),
        "--checkpoint-at",
        "1",
        "--checkpoint-out",
        path_str(&below_ckpt),
    ]);
    assert_eq!(out.status.code(), Some(0));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("checkpoint saved at step 2"), "{err}");
    assert!(!err.contains("guest PASS"), "{err}");
    assert_eq!(
        fs::read(&below_ckpt).unwrap(),
        fs::read(&mid_ckpt).unwrap(),
        "immediate pause saves the restored state unchanged"
    );

    // --checkpoint-at after the natural exit still reports the guest exit, not a pause.
    let late_ckpt = dir.join("late.ckpt");
    let out = simctl(&[
        "run",
        path_str(&elf),
        "--max-steps",
        "100",
        "--checkpoint-at",
        "20",
        "--checkpoint-out",
        path_str(&late_ckpt),
    ]);
    assert_eq!(out.status.code(), Some(0));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("guest PASS"), "{err}");
    assert_eq!(
        fs::read(&late_ckpt).unwrap(),
        fs::read(&final_ckpt).unwrap()
    );

    // --version now reports the build artifact and source digest.
    let out = simctl(&["--version"]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("profile="), "{text}");
    assert!(text.contains("artifact="), "{text}");
    assert!(text.contains("source="), "{text}");

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn checkpoint_cli_fails_closed_on_mismatch_tamper_and_bad_usage() {
    let dir = tmp_dir("failures");
    let exit_elf = dir.join("exit.elf");
    let spin_elf = dir.join("spin.elf");
    fs::write(&exit_elf, exit_guest_elf()).unwrap();
    fs::write(&spin_elf, spin_guest_elf()).unwrap();
    let mid_ckpt = dir.join("mid.ckpt");
    let out = simctl(&[
        "run",
        path_str(&exit_elf),
        "--max-steps",
        "100",
        "--checkpoint-at",
        "2",
        "--checkpoint-out",
        path_str(&mid_ckpt),
    ]);
    assert_eq!(out.status.code(), Some(0));

    // Tampered container: wrong payload checksum / truncated file.
    let mut tampered = fs::read(&mid_ckpt).unwrap();
    let last = tampered.len() - 1;
    tampered[last] ^= 0xff;
    let tampered_path = dir.join("tampered.ckpt");
    fs::write(&tampered_path, &tampered).unwrap();
    let out = simctl(&["ckpt", "verify", path_str(&tampered_path)]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("checksum"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = simctl(&["ckpt", "read", path_str(&tampered_path)]);
    assert_eq!(out.status.code(), Some(2));
    let truncated_path = dir.join("truncated.ckpt");
    fs::write(&truncated_path, &fs::read(&mid_ckpt).unwrap()[..64]).unwrap();
    let out = simctl(&["ckpt", "verify", path_str(&truncated_path)]);
    assert_eq!(out.status.code(), Some(2));

    // Board mismatch: same ELF on a different board fails closed before executing.
    let out = simctl(&[
        "run",
        path_str(&exit_elf),
        "--board",
        "bare",
        "--max-steps",
        "100",
        "--checkpoint-in",
        path_str(&mid_ckpt),
    ]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("cannot restore"), "{err}");
    assert!(err.contains("board does not match"), "{err}");

    // Image mismatch: different ELF bytes fail closed.
    let out = simctl(&[
        "run",
        path_str(&spin_elf),
        "--max-steps",
        "100",
        "--checkpoint-in",
        path_str(&mid_ckpt),
    ]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("cannot restore"), "{err}");
    assert!(err.contains("ELF image mismatch"), "{err}");

    // Missing input file fails closed with exit 2.
    let out = simctl(&[
        "run",
        path_str(&exit_elf),
        "--checkpoint-in",
        path_str(&dir.join("missing.ckpt")),
    ]);
    assert_eq!(out.status.code(), Some(2));

    // Budget stop without guest exit still saves a valid checkpoint; resuming treats
    // --max-steps as the cumulative total and --checkpoint-at as an absolute step.
    let spin_ckpt = dir.join("spin.ckpt");
    let out = simctl(&[
        "run",
        path_str(&spin_elf),
        "--max-steps",
        "5",
        "--checkpoint-out",
        path_str(&spin_ckpt),
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert!(spin_ckpt.is_file());
    let out = simctl(&["ckpt", "verify", path_str(&spin_ckpt)]);
    assert_eq!(out.status.code(), Some(0));
    let spin2_ckpt = dir.join("spin2.ckpt");
    let out = simctl(&[
        "run",
        path_str(&spin_elf),
        "--max-steps",
        "10",
        "--checkpoint-in",
        path_str(&spin_ckpt),
        "--checkpoint-at",
        "10",
        "--checkpoint-out",
        path_str(&spin2_ckpt),
    ]);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("checkpoint saved at step 10"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = simctl(&["ckpt", "verify", path_str(&spin2_ckpt)]);
    assert_eq!(out.status.code(), Some(0));

    // Usage errors and missing files are typed exit 2.
    let out = simctl(&["run", path_str(&exit_elf), "--checkpoint-at", "2"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("requires --checkpoint-out"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = simctl(&[
        "run",
        path_str(&exit_elf),
        "--max-steps",
        "5",
        "--checkpoint-at",
        "6",
        "--checkpoint-out",
        path_str(&dir.join("never.ckpt")),
    ]);
    assert_eq!(out.status.code(), Some(2));
    let out = simctl(&["ckpt", "read", path_str(&dir.join("missing.ckpt"))]);
    assert_eq!(out.status.code(), Some(2));
    let out = simctl(&["ckpt", "bogus", path_str(&mid_ckpt)]);
    assert_eq!(out.status.code(), Some(2));

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn smp_run_checkpoint_roundtrip_preserves_round_robin_state() {
    let dir = tmp_dir("smp");
    let elf = dir.join("exit.elf");
    fs::write(&elf, exit_guest_elf()).unwrap();
    let final_ckpt = dir.join("final.ckpt");
    let mid_ckpt = dir.join("mid.ckpt");
    let resumed_ckpt = dir.join("resumed.ckpt");

    let out = simctl(&[
        "run",
        path_str(&elf),
        "--harts",
        "2",
        "--max-steps",
        "50",
        "--checkpoint-out",
        path_str(&final_ckpt),
    ]);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("guest PASS"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Pause at dispatch 4 (mid-way through hart 0/1 round-robin) and resume.
    let out = simctl(&[
        "run",
        path_str(&elf),
        "--harts",
        "2",
        "--max-steps",
        "50",
        "--checkpoint-at",
        "4",
        "--checkpoint-out",
        path_str(&mid_ckpt),
    ]);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("checkpoint saved at step 4"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = simctl(&[
        "run",
        path_str(&elf),
        "--harts",
        "2",
        "--max-steps",
        "50",
        "--checkpoint-in",
        path_str(&mid_ckpt),
        "--checkpoint-out",
        path_str(&resumed_ckpt),
    ]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        fs::read(&resumed_ckpt).unwrap(),
        fs::read(&final_ckpt).unwrap(),
        "SMP resumed run must reach a byte-identical final checkpoint"
    );

    // A single-hart checkpoint cannot be restored into a two-hart machine.
    let single_mid = dir.join("single-mid.ckpt");
    let out = simctl(&[
        "run",
        path_str(&elf),
        "--max-steps",
        "50",
        "--checkpoint-at",
        "2",
        "--checkpoint-out",
        path_str(&single_mid),
    ]);
    assert_eq!(out.status.code(), Some(0));
    let out = simctl(&[
        "run",
        path_str(&elf),
        "--harts",
        "2",
        "--max-steps",
        "50",
        "--checkpoint-in",
        path_str(&single_mid),
    ]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("cannot restore"), "{err}");

    // Also exercise a copy so the helper is used and files stay independent.
    let copied = dir.join("copied.ckpt");
    copy_file(&final_ckpt, &copied);
    let out = simctl(&["ckpt", "verify", path_str(&copied)]);
    assert_eq!(out.status.code(), Some(0));

    fs::remove_dir_all(&dir).unwrap();
}
