// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! PLAT-09 Linux enumeration gate: builds the `pcie` initramfs workload and boots it on
//! `virt-aia-pcie-1g` with the `aia` profile (SIM_LINUX_FW/SIM_LINUX_KERNEL assets),
//! comparing markers and BAR0 protocol output with the QEMU 11.1.3
//! `-M virt,aia=aplic-imsic -device pci-testdev,bus=pcie.0` oracle. Pinned simIR
//! steps/traps/pc are deterministic; cache lives under `evidence/log/workloads/<digest>`.
//!
//! Ignored by default (needs staged assets and QEMU):
//!   SIM_LINUX_FW, SIM_LINUX_KERNEL, optional SIM_QEMU.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const HVIRT_ORACLE_CPU: &str = "rv64,h=true,sstc=true,svadu=true,zicbom=false,zicboz=false,zicntr=true,\
zihpm=true,zicbop=false,zihintntl=false,zihintpause=false,zawrs=false,zfa=false,zbc=false,\
svvptc=false,sdtrig=false,zba=true,zbb=true,zbs=true,zicsr=true,zifencei=true,a=true,f=true,d=true,c=true,\
smaia=true,ssaia=true";

const STEPS: u64 = 175_563_884;
const TRAPS: u64 = 5_707;
const PC: u64 = 0xffff_ffff_805d_37fa;

const MARKERS: &[&str] = &[
    "PCIE_HOST 1b36:0008 class=0x060000",
    "PCIE_ENDPOINT 1b36:0005 class=0x00ff00",
    "PCIE_BAR0 base=0x40000000",
    "PCIE_BAR0_TEST mmio-no-eventfd count=1",
    "PCIE_LINUX_OK",
];

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("repo root")
}

fn asset_env(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_file())
}

fn fnv_file(path: &Path, digest: &mut u64) {
    let data = fs::read(path).unwrap_or_default();
    for byte in data {
        *digest ^= u64::from(byte);
        *digest = digest.wrapping_mul(0x100_0000_01b3);
    }
}

fn fnv_str(value: &str, digest: &mut u64) {
    for byte in value.as_bytes() {
        *digest ^= u64::from(*byte);
        *digest = digest.wrapping_mul(0x100_0000_01b3);
    }
}

fn boot_stats(stderr: &str) -> Option<(u64, u64, u64)> {
    let line = stderr
        .lines()
        .find(|line| line.contains("boot stop=Marker(\"PCIE_LINUX_OK\")"))?;
    let mut steps = None;
    let mut traps = None;
    let mut pc = None;
    for token in line.split_whitespace() {
        if let Some(value) = token.strip_prefix("steps=") {
            steps = value.parse().ok();
        } else if let Some(value) = token.strip_prefix("traps=") {
            traps = value.parse().ok();
        } else if let Some(value) = token.strip_prefix("pc=0x") {
            pc = u64::from_str_radix(value, 16).ok();
        }
    }
    Some((steps?, traps?, pc?))
}

#[test]
#[ignore = "needs SIM_LINUX_FW/SIM_LINUX_KERNEL assets, QEMU 11.1.3, and the pcie initrd"]
fn plat09_pcie_linux_gate_matches_qemu_pci_testdev() {
    let Some(fw) = asset_env("SIM_LINUX_FW") else {
        eprintln!("SKIP plat09_pcie_linux: SIM_LINUX_FW not set");
        return;
    };
    let Some(kernel) = asset_env("SIM_LINUX_KERNEL") else {
        eprintln!("SKIP plat09_pcie_linux: SIM_LINUX_KERNEL not set");
        return;
    };
    let root = repo_root();
    let qemu = asset_env("SIM_QEMU").unwrap_or_else(|| {
        root.join("../fvp/vendor-rem/upstream-qemu/qemu-11.1.3/build/qemu-system-riscv64")
    });
    let simctl = PathBuf::from(env!("CARGO_BIN_EXE_simir"));
    let source = root.join("tests/linux/workloads/pcie.c");
    let builder = root.join("tools/workloads/initrd.py");

    let mut digest = 0xcbf2_9ce4_8422_2325u64;
    for path in [&fw, &kernel, &source, &builder] {
        fnv_file(path, &mut digest);
    }
    fnv_str("plat09-pcie-linux-gate-v1", &mut digest);
    let cache_dir = root
        .join("evidence/log/workloads")
        .join(format!("{digest:016x}"));
    fs::create_dir_all(&cache_dir).expect("cache dir");
    let out_path = cache_dir.join("pcie.out");
    let err_path = cache_dir.join("pcie.err");
    let initrd_dir = cache_dir.join("initrd");
    let cpio = initrd_dir.join("pcie.cpio");

    let (stdout, stderr) = if out_path.is_file() && err_path.is_file() && cpio.is_file() {
        (
            fs::read_to_string(&out_path).unwrap_or_default(),
            fs::read_to_string(&err_path).unwrap_or_default(),
        )
    } else {
        let build = Command::new("python3")
            .arg(&builder)
            .args(["build", "--name", "pcie", "--out-dir"])
            .arg(&initrd_dir)
            .output()
            .expect("spawn initrd builder");
        assert!(
            build.status.success(),
            "initrd build failed: {}{}",
            String::from_utf8_lossy(&build.stdout),
            String::from_utf8_lossy(&build.stderr)
        );
        let output = Command::new(&simctl)
            .args([
                "boot",
                "linux",
                "--bios",
                fw.to_str().unwrap(),
                "--kernel",
                kernel.to_str().unwrap(),
                "--initrd",
                cpio.to_str().unwrap(),
                "--board",
                "virt-aia-pcie-1g",
                "--profile",
                "aia",
                "--append",
                "console=ttyS0 rdinit=/init",
                "--stop-marker",
                "PCIE_LINUX_OK",
                "--max-steps",
                "400000000",
                "--accuracy",
                "timing",
                "--speed",
                "semantic",
            ])
            .output()
            .expect("spawn simctl boot");
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        fs::write(&out_path, &stdout).expect("cache stdout");
        fs::write(&err_path, &stderr).expect("cache stderr");
        (stdout, stderr)
    };

    for marker in MARKERS {
        assert!(
            stdout.lines().any(|line| line == *marker),
            "simIR missing marker {marker:?}"
        );
    }
    let kernel_identity =
        "pci 0000:00:01.0: [1b36:0005] type 00 class 0x00ff00 conventional PCI endpoint";
    let kernel_bar = "pci 0000:00:01.0: BAR 0 [mem 0x40000000-0x40000fff]: assigned";
    assert!(
        stdout.contains(kernel_identity),
        "simIR kernel enumeration missing endpoint line"
    );
    assert!(
        stdout.contains(kernel_bar),
        "simIR kernel enumeration missing BAR0 assignment"
    );
    assert!(
        !stdout.contains("PCIE_FAIL") && !stdout.contains("PCIE_LINUX_FAILED"),
        "simIR pcie init reported a failure"
    );
    let (steps, traps, pc) = boot_stats(&stderr).expect("simIR boot stats");
    assert_eq!(
        (steps, traps, pc),
        (STEPS, TRAPS, PC),
        "pinned PCIe Linux boot stats changed"
    );

    let mut qemu_ok = false;
    if qemu.is_file() {
        let mut cmd = Command::new("timeout");
        cmd.arg("45")
            .arg(&qemu)
            .args(["-nographic", "-serial", "mon:stdio"])
            .args([
                "-M",
                "virt,aia=aplic-imsic",
                "-cpu",
                HVIRT_ORACLE_CPU,
                "-m",
                "1G",
                "-smp",
                "1",
            ])
            .args([
                "-bios",
                fw.to_str().unwrap(),
                "-kernel",
                kernel.to_str().unwrap(),
                "-initrd",
                cpio.to_str().unwrap(),
                "-append",
                "console=ttyS0 rdinit=/init",
                "-device",
                "pci-testdev,bus=pcie.0",
            ]);
        let output = cmd.output().expect("spawn QEMU 11.1.3");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        for marker in MARKERS {
            assert!(
                text.lines().any(|line| line == *marker),
                "QEMU oracle missing marker {marker:?}"
            );
        }
        assert!(
            text.contains(kernel_identity),
            "QEMU oracle kernel enumeration differs"
        );
        assert!(
            text.contains(kernel_bar),
            "QEMU oracle BAR0 assignment differs"
        );
        qemu_ok = true;
    } else {
        eprintln!("SKIP QEMU oracle: QEMU 11.1.3 not at {}", qemu.display());
    }
    println!(
        "PLAT09_PCIE_LINUX_GATE steps={steps} traps={traps} pc=0x{pc:x} qemu={}",
        if qemu_ok { "match" } else { "skip" }
    );
}
