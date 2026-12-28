// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! COV-12 opt-in full-config kernel + distro rootfs Linux gate.
//!
//! Boots the manifest `[distro]` entry on the pinned full-config Linux 7.3 Image and
//! pinned Debian trixie riscv64 rootfs (glibc 2.41, dash, busybox-static, zlib/zstd/lzma,
//! dynamically linked `distro_probe`), checks the serial markers/checksum and pinned
//! steps/traps, then compares markers and checksum against the frozen QEMU 11.1.3 oracle.
//! The default frozen lean workload gate and its pins are unchanged.
//!
//! Assets (environment-located, verified by SHA-256 before boot):
//!   SIM_LINUX_FW        OpenSBI v1.9 fw_dynamic.bin
//!   SIM_DISTRO_KERNEL   full-config Linux 7.3 Image built by scripts/build-distro-kernel.sh
//!   SIM_DISTRO_ROOTFS   Debian rootfs ext4 built by scripts/build-distro-rootfs.sh
//!   SIM_QEMU            optional QEMU 11.1.3 oracle path

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const FW_SHA256: &str = "7a5a26027cf4f05a2320cf709067030a522a6a9407dc5324097e25106692ea55";
const KERNEL_SHA256: &str = "12c61ae9de72fe92cc2edda90f3683d522e2cd36435c384676524bfe81cf47b2";
const ROOTFS_SHA256: &str = "edec23c3db09cd22cf154a3d38678837de8b9decbf6bf9897b610010f9433e8e";
const STEPS: u64 = 217_260_931;
const TRAPS: u64 = 117_317;
const CHECKSUM: &str = "DISTRO_PROBE checksum=0xce9b185aa5783583";
const APPEND: &str = "console=ttyS0 root=/dev/vda rw init=/init simir.workload=distro";
const STOP_MARKER: &str = "SIMIR_DISTRO_OK";
const MARKERS: &[&str] = &[
    "SIMIR_DISTRO_BEGIN debian 13.8 arch=riscv64",
    "SIMIR_DISTRO_SHELL 04639b0dedc4cbb66c007b923b7f7daa0988138b63a8faf8a13b3c8a7fc28c24",
    "DISTRO_GLIBC 2.41",
    "DISTRO_LIB zlib=1.3.1 hash=502a90a8f7e11db6",
    "DISTRO_LIB zstd=10507",
    "DISTRO_LIB lzma=50080012",
    "DISTRO_PROBE checksum=0xce9b185aa5783583",
    "SIMIR_DISTRO_OK",
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("repo root")
}

fn asset_env(name: &str) -> Option<PathBuf> {
    std::env::var(name).ok().map(PathBuf::from)
}

fn fnv_file(path: &Path, hash: &mut u64) {
    let bytes = fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    for byte in bytes {
        *hash ^= u64::from(byte);
        *hash = hash.wrapping_mul(0x100_0000_01b3);
    }
}

fn fnv_str(text: &str, hash: &mut u64) {
    for byte in text.bytes() {
        *hash ^= u64::from(byte);
        *hash = hash.wrapping_mul(0x100_0000_01b3);
    }
}

fn sha256_file(path: &Path) -> String {
    let output = Command::new("sha256sum")
        .arg(path)
        .output()
        .unwrap_or_else(|e| panic!("spawn sha256sum: {e}"));
    assert!(
        output.status.success(),
        "sha256sum failed for {}",
        path.display()
    );
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .expect("sha256 digest")
        .to_string()
}

fn parse_stop(stderr: &str) -> Option<(String, u64, u64, String)> {
    let line = stderr
        .lines()
        .rev()
        .find(|line| line.contains("simir: boot stop="))?;
    let after = line.split("simir: boot stop=").nth(1)?;
    let (stop, rest) = after.split_once(" steps=")?;
    let stop = stop
        .strip_prefix("Marker(\"")?
        .strip_suffix("\")")?
        .to_string();
    let (steps, rest) = rest.split_once(" traps=")?;
    let (traps, rest) = rest.split_once(" pc=0x")?;
    let pc = rest.split_whitespace().next()?.to_string();
    Some((stop, steps.parse().ok()?, traps.parse().ok()?, pc))
}

fn markers_ok(text: &str, markers: &[&str]) -> bool {
    markers
        .iter()
        .all(|marker| text.lines().any(|line| line.trim().starts_with(marker)))
}

fn checksum_line(text: &str) -> Option<String> {
    text.lines()
        .find(|line| line.contains("checksum=0x"))
        .map(|line| line.trim().to_string())
}

#[test]
#[ignore = "needs SIM_DISTRO_KERNEL/SIM_DISTRO_ROOTFS assets and QEMU"]
fn cov12_distro_boot_matches_qemu() {
    let Some(fw) = asset_env("SIM_LINUX_FW") else {
        eprintln!("SKIP cov12_distro: SIM_LINUX_FW not set");
        return;
    };
    let Some(kernel) = asset_env("SIM_DISTRO_KERNEL") else {
        eprintln!("SKIP cov12_distro: SIM_DISTRO_KERNEL not set");
        return;
    };
    let Some(rootfs) = asset_env("SIM_DISTRO_ROOTFS") else {
        eprintln!("SKIP cov12_distro: SIM_DISTRO_ROOTFS not set");
        return;
    };
    let root = repo_root();
    let manifest = root.join("tests/linux/workloads.manifest");
    let qemu = asset_env("SIM_QEMU").unwrap_or_else(|| {
        root.join("../fvp/vendor-rem/upstream-qemu/qemu-11.1.3/build/qemu-system-riscv64")
    });
    let simctl = PathBuf::from(env!("CARGO_BIN_EXE_simir"));

    assert_eq!(sha256_file(&fw), FW_SHA256, "OpenSBI fw_dynamic digest");
    assert_eq!(sha256_file(&kernel), KERNEL_SHA256, "distro kernel digest");
    assert_eq!(
        sha256_file(&rootfs),
        ROOTFS_SHA256,
        "distro rootfs ext4 digest"
    );

    let mut digest = 0xcbf2_9ce4_8422_2325u64;
    for path in [&fw, &kernel, &rootfs, &manifest] {
        fnv_file(path, &mut digest);
    }
    fnv_str("cov12-distro-gate-v1", &mut digest);
    let cache_dir = root
        .join("evidence/log/workloads")
        .join(format!("{digest:016x}"));
    fs::create_dir_all(&cache_dir).expect("cache dir");

    let out_path = cache_dir.join("distro.out");
    let err_path = cache_dir.join("distro.err");
    let (stdout, stderr) = if out_path.is_file() && err_path.is_file() {
        (
            fs::read_to_string(&out_path).unwrap_or_default(),
            fs::read_to_string(&err_path).unwrap_or_default(),
        )
    } else {
        let output = Command::new(&simctl)
            .args([
                "boot",
                "linux",
                "--bios",
                fw.to_str().unwrap(),
                "--kernel",
                kernel.to_str().unwrap(),
                "--workload",
                "distro",
                "--manifest",
                manifest.to_str().unwrap(),
                "--rootfs",
                rootfs.to_str().unwrap(),
                "--max-steps",
                "600000000",
                "--speed",
                "semantic",
                "--accuracy",
                "timing",
            ])
            .output()
            .expect("spawn simctl boot");
        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        if output.status.success() {
            fs::write(&out_path, &stdout).expect("cache stdout");
            fs::write(&err_path, &stderr).expect("cache stderr");
        }
        (stdout, stderr)
    };

    let Some((stop, steps, traps, pc)) = parse_stop(&stderr) else {
        panic!("no simctl boot stop line: {}", stderr.trim());
    };
    assert_eq!(stop, STOP_MARKER, "stop marker");
    assert!(markers_ok(&stdout, MARKERS), "missing serial markers");
    let simir_checksum = checksum_line(&stdout);
    assert_eq!(
        simir_checksum.as_deref(),
        Some(CHECKSUM),
        "simIR checksum line"
    );
    assert_eq!(steps, STEPS, "pinned steps");
    assert_eq!(traps, TRAPS, "pinned traps");

    assert!(
        qemu.is_file(),
        "QEMU oracle missing at {} (set SIM_QEMU)",
        qemu.display()
    );
    let base_cpu = "rv64,h=false,sstc=false,svadu=false,zicbom=false,zicboz=false,zicntr=false,\
zihpm=false,zicbop=false,zihintntl=false,zihintpause=false,zawrs=false,zfa=false,zbc=false,\
svvptc=false,sdtrig=false,zba=true,zbb=true,zbs=true,zicsr=true,zifencei=true,a=true,f=true,d=true,c=true";
    let mut qemu_cmd = Command::new("timeout");
    qemu_cmd
        .arg("25")
        .arg(&qemu)
        .args([
            "-nographic",
            "-serial",
            "mon:stdio",
            "-M",
            "virt",
            "-cpu",
            base_cpu,
            "-m",
            "128M",
            "-smp",
            "1",
            "-bios",
            fw.to_str().unwrap(),
            "-kernel",
            kernel.to_str().unwrap(),
            "-append",
            APPEND,
            "-drive",
            &format!("if=none,file={},format=raw,id=hd0", rootfs.display()),
            "-device",
            "virtio-blk-device,drive=hd0",
            "-snapshot",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = qemu_cmd.output().expect("spawn qemu");
    let qtext = String::from_utf8_lossy(&output.stdout).to_string();
    let qerr = String::from_utf8_lossy(&output.stderr).to_string();
    let qtext_all = format!("{qtext}\n{qerr}");
    assert!(
        markers_ok(&qtext_all, MARKERS),
        "QEMU oracle missing markers"
    );
    assert_eq!(
        checksum_line(&qtext_all),
        simir_checksum,
        "QEMU checksum != simIR checksum"
    );
    println!(
        "COV12_DISTRO_GATE steps={steps} traps={traps} pc=0x{pc} checksum={} qemu=match",
        simir_checksum.as_deref().unwrap_or("-")
    );
}
