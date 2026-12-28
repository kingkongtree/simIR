// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Dedicated gates: Zicntr/Zihpm counter execution in M-mode under the `sstc` profile
//! (COV-05) and the `parallel-batch` acceleration leaf CLI exposure (COV-07).

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

fn tmp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "simir-counter-batch-gates-{tag}-{}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn simctl(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_simir"))
        .args(args)
        .output()
        .expect("spawn simctl")
}

fn csrr(rd: u32, csr: u32) -> u32 {
    (csr << 20) | (2 << 12) | (rd << 7) | 0x73
}

fn tiny_elf(entry: u64, code: &[u32]) -> Vec<u8> {
    let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
    let phoff = 64u64;
    let phentsize = 56u16;
    let code_off = phoff + u64::from(phentsize);
    let mut elf = vec![0u8; code_off as usize + bytes.len()];
    elf[0..4].copy_from_slice(b"\x7fELF");
    elf[4] = 2;
    elf[5] = 1;
    elf[6] = 1;
    elf[16..18].copy_from_slice(&2u16.to_le_bytes());
    elf[18..20].copy_from_slice(&243u16.to_le_bytes());
    elf[20..24].copy_from_slice(&1u32.to_le_bytes());
    elf[24..32].copy_from_slice(&entry.to_le_bytes());
    elf[32..40].copy_from_slice(&phoff.to_le_bytes());
    elf[52..54].copy_from_slice(&64u16.to_le_bytes());
    elf[54..56].copy_from_slice(&phentsize.to_le_bytes());
    elf[56..58].copy_from_slice(&1u16.to_le_bytes());
    let ph = phoff as usize;
    elf[ph..ph + 4].copy_from_slice(&1u32.to_le_bytes());
    elf[ph + 4..ph + 8].copy_from_slice(&5u32.to_le_bytes());
    elf[ph + 8..ph + 16].copy_from_slice(&code_off.to_le_bytes());
    elf[ph + 16..ph + 24].copy_from_slice(&entry.to_le_bytes());
    elf[ph + 24..ph + 32].copy_from_slice(&entry.to_le_bytes());
    elf[ph + 32..ph + 40].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
    elf[ph + 40..ph + 48].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
    elf[ph + 48..ph + 52].copy_from_slice(&0x1000u32.to_le_bytes());
    elf[code_off as usize..].copy_from_slice(&bytes);
    elf
}

#[test]
fn counter_gate_reads_zicntr_and_zihpm_only_under_sstc_profile() {
    let dir = tmp_dir("counters");
    let elf = dir.join("counters.elf");
    // Read cycle/time/instret/hpmcounter3 (Zicntr/Zihpm) and mcycle/minstret/mhpmcounter3
    // (M-mode counter views), combine them, then spin forever.
    let code = [
        csrr(5, 0xC00),  // cycle
        csrr(6, 0xC01),  // time
        csrr(7, 0xC02),  // instret
        csrr(28, 0xC03), // hpmcounter3 (Zihpm)
        csrr(29, 0xB00), // mcycle
        csrr(30, 0xB02), // minstret
        csrr(31, 0xB03), // mhpmcounter3
        0x0010_02b7,     // lui t0, 0x100 (test-exit page)
        0x0000_5337,     // lui t1, 0x5
        0x5553_0313,     // addi t1, t1, 0x555
        0x0062_a023,     // sw t1, 0(t0)  -> FINISHER_PASS
        0x0000_006f,     // j .
    ];
    fs::write(&elf, tiny_elf(0x8000_0000, &code)).unwrap();
    let path = elf.to_str().unwrap();

    // Frozen/base profile: Zicntr/Zihpm CSRs are not enabled, so reads trap.
    let base = simctl(&["run", path, "--max-steps", "64"]);
    assert_ne!(base.status.code(), Some(0));
    let base_err = String::from_utf8_lossy(&base.stderr);
    assert!(
        base_err.contains("traps=") && !base_err.contains("traps=0)"),
        "base profile must trap on counter CSRs: {base_err}"
    );

    // Dedicated gate: sstc profile enables Zicntr/Zihpm, so the reads complete without traps.
    let sstc = simctl(&["run", path, "--profile", "sstc", "--max-steps", "64"]);
    assert_eq!(sstc.status.code(), Some(0));
    let sstc_err = String::from_utf8_lossy(&sstc.stderr);
    assert!(
        sstc_err.contains("traps=0)") && sstc_err.contains("PASS"),
        "sstc profile must execute counter CSRs trap-free: {sstc_err}"
    );
    let config = simctl(&[
        "--print-config",
        "run",
        path,
        "--profile",
        "sstc",
        "--max-steps",
        "64",
    ]);
    assert_eq!(config.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&config.stdout).contains("profile=sstc"));

    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn parallel_batch_leaf_is_cli_exposed_and_timing_surface_rejects_it() {
    let dir = tmp_dir("parallel");
    let elf = dir.join("spin.elf");
    fs::write(
        &elf,
        tiny_elf(
            0x8000_0000,
            &[
                0x0010_02b7,
                0x0000_5337,
                0x5553_0313,
                0x0062_a023,
                0x0000_006f,
            ],
        ),
    )
    .unwrap();
    let path = elf.to_str().unwrap();

    let config = simctl(&[
        "--print-config",
        "run",
        path,
        "--accuracy",
        "state",
        "--speed",
        "relaxed",
        "--accel",
        "parallel-batch",
        "--max-steps",
        "64",
    ]);
    assert_eq!(
        config.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&config.stderr)
    );
    let text = String::from_utf8_lossy(&config.stdout);
    assert!(text.contains("speed=relaxed"), "{text}");
    assert!(text.contains("parallel-batch"), "{text}");

    let accepted = simctl(&[
        "run",
        path,
        "--accuracy",
        "state",
        "--speed",
        "relaxed",
        "--accel",
        "parallel-batch",
        "--max-steps",
        "64",
    ]);
    assert_eq!(accepted.status.code(), Some(0));

    let rejected = simctl(&[
        "run",
        path,
        "--accuracy",
        "timing",
        "--speed",
        "relaxed",
        "--accel",
        "parallel-batch",
        "--max-steps",
        "64",
    ]);
    assert_ne!(rejected.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("relaxed cadence is state-only"),
        "{}",
        String::from_utf8_lossy(&rejected.stderr)
    );

    fs::remove_dir_all(&dir).unwrap();
}
