// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! PLAT-03 Zephyr RTOS workload gate: upstream Zephyr v4.4.3 `qemu_riscv64` images booted
//! through `simir run --stop-marker` and compared with the pinned QEMU 11.1.3 oracle.
//!
//! Assets are env-located (`SIM_ZEPHYR_ASSETS` directory built by
//! `scripts/build-zephyr-workloads.sh`): `hello.elf` (samples/hello_world marker gate),
//! `shell.elf` (samples/subsys/shell/shell_module shell/driver gate), and `smp-pi.elf`
//! (samples/arch/smp/pi on the 2-CPU `qemu_riscv64/qemu_virt_riscv64/smp` variant:
//! deterministic SMP with pinned steps/traps). Each image digest is pinned.
//!
//! Zephyr links `qemu_riscv64` RAM as 256 MiB with stacks at the top (`0x8fff_xxxx`), so
//! the gate uses the exact-size `virt-256m` preset (same device map as `virt`) against the
//! upstream QEMU `-bios none -m 256 -cpu rv64i,...` oracle invocation.
//!
//! Ignored by default (needs staged assets); env:
//!   SIM_ZEPHYR_ASSETS  directory with hello.elf, shell.elf, smp-pi.elf
//!   SIM_QEMU           optional QEMU system binary (default staged path when present)

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct ZephyrWorkload {
    name: &'static str,
    file: &'static str,
    /// Pinned SHA-256 of the canonical debug-stripped ELF.
    sha256: &'static str,
    board: &'static str,
    harts: u32,
    stop_marker: &'static str,
    /// Output substrings that must appear in both simIR and QEMU console streams.
    markers: &'static [&'static str],
    /// Pinned deterministic results (`--speed semantic --accuracy timing`).
    steps: u64,
    traps: u64,
    pc: &'static str,
    /// QEMU oracle `-smp` value and timeout seconds (`timeout` kills the idling image).
    qemu_smp: u32,
    qemu_timeout: u32,
}

const PI_240_DIGITS: &str = "314159265358979323846264338327950288419716939937510582097494459230781640628620899862803482534211706798214808651328230664709384460955058223172535940812848111745028410270193852110555964462294895493038196442881097566593344612847564823378678316";

const WORKLOADS: &[ZephyrWorkload] = &[
    ZephyrWorkload {
        name: "hello",
        file: "hello.elf",
        sha256: "48a330f1c38dc46538ef3f121f5635560f949452e290af999213ca4d959cedb3",
        board: "virt-256m",
        harts: 1,
        stop_marker: "Hello World! qemu_riscv64/qemu_virt_riscv64",
        markers: &[
            "*** Booting Zephyr OS build v4.4.3 ***",
            "Hello World! qemu_riscv64/qemu_virt_riscv64",
        ],
        steps: 19832,
        traps: 0,
        pc: "80000ed4",
        qemu_smp: 1,
        qemu_timeout: 4,
    },
    ZephyrWorkload {
        name: "shell",
        file: "shell.elf",
        sha256: "48f7e423f8999917496883ddc5fd151643bc7ec7b1070eb02d3b788975843c6b",
        board: "virt-256m",
        harts: 1,
        stop_marker: "uart:~$",
        markers: &["uart:~$"],
        steps: 99126,
        traps: 9,
        pc: "80009ce2",
        qemu_smp: 1,
        qemu_timeout: 4,
    },
    ZephyrWorkload {
        name: "smp-pi",
        file: "smp-pi.elf",
        sha256: "dc132d591a2153cfe434f21f5c0f443358f37fb26baca4c270362dda3d7b21a4",
        board: "virt-256m",
        harts: 2,
        stop_marker: "All 16 threads executed by 2 cores",
        markers: &[
            "*** Booting Zephyr OS build v4.4.3 ***",
            "Calculate first 240 digits of Pi independently by 16 threads.",
            "All 16 threads executed by 2 cores",
            PI_240_DIGITS,
        ],
        steps: 8_028_136,
        traps: 27,
        pc: "8000527e",
        qemu_smp: 2,
        qemu_timeout: 8,
    },
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("repo root")
}

fn sha256_file(path: &Path) -> String {
    let output = Command::new("sha256sum")
        .arg(path)
        .output()
        .expect("spawn sha256sum");
    assert!(
        output.status.success(),
        "sha256sum failed for {}",
        path.display()
    );
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .expect("sha256sum digest")
        .to_string()
}

fn parse_run_stop(stderr: &str) -> Option<(String, u64, u64, String)> {
    let line = stderr
        .lines()
        .rev()
        .find(|line| line.contains("simir: run stop="))?;
    let after = line.split("simir: run stop=").nth(1)?;
    let rest = after.strip_prefix("Marker(\"")?;
    let (marker, rest) = rest.split_once("\") steps=")?;
    let (steps, rest) = rest.split_once(" traps=")?;
    let (traps, rest) = rest.split_once(" pc=0x")?;
    let pc = rest.split_whitespace().next()?.to_string();
    Some((
        marker.to_string(),
        steps.parse().ok()?,
        traps.parse().ok()?,
        pc,
    ))
}

fn qemu_command(qemu: &Path, elf: &Path, w: &ZephyrWorkload) -> Command {
    // Zephyr qemu_riscv64 board.cmake CPU string (qemu_riscv64_defconfig sets RISCV_PMP).
    let cpu = "rv64i,i=on,m=on,a=on,f=on,d=on,c=on,zicsr=on,zifencei=on,pmp=on,u=on";
    let mut cmd = Command::new("timeout");
    cmd.arg(w.qemu_timeout.to_string())
        .arg(qemu)
        .args([
            "-machine",
            "virt",
            "-bios",
            "none",
            "-m",
            "256",
            "-cpu",
            cpu,
            "-smp",
            &w.qemu_smp.to_string(),
            "-nographic",
            "-serial",
            "mon:stdio",
            "-kernel",
        ])
        .arg(elf);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd
}

#[test]
#[ignore = "needs SIM_ZEPHYR_ASSETS (Zephyr v4.4.3 images) and QEMU"]
fn zephyr_workloads_boot_and_match_qemu() {
    let Some(assets) = std::env::var_os("SIM_ZEPHYR_ASSETS").map(PathBuf::from) else {
        eprintln!("SKIP workloads_zephyr: SIM_ZEPHYR_ASSETS not set");
        return;
    };
    let root = repo_root();
    let qemu = std::env::var_os("SIM_QEMU")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            root.join("../fvp/vendor-rem/upstream-qemu/qemu-11.1.3/build/qemu-system-riscv64")
        });
    let simctl = PathBuf::from(env!("CARGO_BIN_EXE_simir"));

    let mut failures: Vec<String> = Vec::new();
    for w in WORKLOADS {
        let elf = assets.join(w.file);
        let Ok(bytes) = fs::read(&elf) else {
            failures.push(format!("{}: missing asset {}", w.name, elf.display()));
            continue;
        };
        let _ = bytes;
        let digest = sha256_file(&elf);
        if digest != w.sha256 {
            failures.push(format!(
                "{}: image digest {digest} != pinned {}",
                w.name, w.sha256
            ));
        }

        let output = Command::new(&simctl)
            .arg("run")
            .arg(&elf)
            .args([
                "--board",
                w.board,
                "--harts",
                &w.harts.to_string(),
                "--max-steps",
                "50000000",
                "--speed",
                "semantic",
                "--accuracy",
                "timing",
                "--stop-marker",
                w.stop_marker,
            ])
            .output()
            .expect("spawn simctl run");
        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        if !output.status.success() {
            failures.push(format!(
                "{}: simctl run failed (exit {:?}): {stderr}",
                w.name,
                output.status.code()
            ));
            continue;
        }
        let Some((marker, steps, traps, pc)) = parse_run_stop(&stderr) else {
            failures.push(format!("{}: no simctl run stop line: {stderr}", w.name));
            continue;
        };
        if marker != w.stop_marker {
            failures.push(format!(
                "{}: stop marker {marker:?} != {:?}",
                w.name, w.stop_marker
            ));
        }
        if steps != w.steps {
            failures.push(format!("{}: steps {steps} != pinned {}", w.name, w.steps));
        }
        if traps != w.traps {
            failures.push(format!("{}: traps {traps} != pinned {}", w.name, w.traps));
        }
        if pc != w.pc {
            failures.push(format!("{}: pc 0x{pc} != pinned 0x{}", w.name, w.pc));
        }
        for required in w.markers {
            if !stdout.contains(required) {
                failures.push(format!(
                    "{}: simIR output missing marker {required:?}",
                    w.name
                ));
            }
        }

        // QEMU 11.1.3 oracle: same upstream board command; compare marker presence.
        let mut qemu_status = "skip";
        if qemu.is_file() {
            let mut cmd = qemu_command(&qemu, &elf, w);
            let output = cmd.output().expect("spawn qemu");
            let qtext = format!(
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            if w.markers.iter().all(|m| qtext.contains(m)) {
                qemu_status = "match";
            } else {
                failures.push(format!("{}: QEMU oracle missing markers", w.name));
            }
        }
        println!(
            "ZEPHYR_GATE workload={} steps={} traps={} pc=0x{} digest={} qemu={}",
            w.name, steps, traps, pc, digest, qemu_status
        );
    }
    assert!(
        failures.is_empty(),
        "zephyr workload gate failures:\n{}",
        failures.join("\n")
    );
}
