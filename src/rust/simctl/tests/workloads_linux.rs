// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! WORK-01 W1–W2 Linux workload gate: unified base (OpenSBI v1.9 + clang/LLD Linux 7.3
//! Image + ext4 base rootfs via virtio-blk root=/dev/vda) booted through
//! `simir boot --workload NAME`, compared against the QEMU oracle for markers and
//! workload checksums, with deterministic steps/traps/checksums pinned per workload.
//!
//! Ignored by default (needs staged assets); env:
//!   SIM_LINUX_FW       OpenSBI fw_dynamic.bin
//!   SIM_LINUX_KERNEL   clang/LLD-built Linux 7.3 Image (lean base config)
//!   SIM_WORKLOAD_ROOTFS ext4 base rootfs built by scripts/build-workload-rootfs.sh
//!   SIM_QEMU           optional QEMU system binary (default staged path when present)
//! Cached under evidence/log/workloads/<digest>/ keyed by asset content digests.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// QEMU 11.1.3 `h-virt` oracle CPU used by the KVM host gates.
const HVIRT_ORACLE_CPU: &str = "rv64,h=true,sstc=true,svadu=true,zicbom=false,zicboz=false,zicntr=true,\
zihpm=true,zicbop=false,zihintntl=false,zihintpause=false,zawrs=false,zfa=false,zbc=false,\
svvptc=false,sdtrig=false,zba=true,zbb=true,zbs=true,zicsr=true,zifencei=true,a=true,f=true,d=true,c=true,\
smaia=true,ssaia=true";

struct Workload {
    name: &'static str,
    append: &'static str,
    stop_marker: &'static str,
    markers: &'static [&'static str],
    kvm: bool,
    /// Pinned deterministic results (reference/semantic cadence; bit-exact leaves).
    steps: u64,
    traps: u64,
    checksum: &'static str,
    /// Guest CPU count for the QEMU oracle (`-smp`); simIR side uses the manifest `harts`.
    smp: u32,
}

const WORKLOADS: &[Workload] = &[
    Workload {
        name: "base",
        append: "console=ttyS0 root=/dev/vda rw init=/init simir.workload=base",
        stop_marker: "SIMIR_BOOT_OK",
        markers: &["SIMIR_BOOT_OK"],
        kvm: false,
        steps: 185464406,
        traps: 98611,
        checksum: "",
        smp: 1,
    },
    Workload {
        name: "llama2-int8",
        append: "console=ttyS0 root=/dev/vda rw init=/init simir.workload=llama2-int8",
        stop_marker: "SIMIR_BOOT_OK",
        markers: &[
            "SIMIR_WORKLOAD_BEGIN llama2-int8",
            "SIMIR_WORKLOAD_DONE llama2-int8",
            "SIMIR_BOOT_OK",
        ],
        kvm: false,
        steps: 193772174,
        traps: 100026,
        checksum: "0f05a352f0a7d9a1",
        smp: 1,
    },
    Workload {
        name: "isp-conv",
        append: "console=ttyS0 root=/dev/vda rw init=/init simir.workload=isp-conv",
        stop_marker: "SIMIR_BOOT_OK",
        markers: &[
            "SIMIR_WORKLOAD_BEGIN isp-conv",
            "SIMIR_WORKLOAD_DONE isp-conv",
            "SIMIR_BOOT_OK",
        ],
        kvm: false,
        steps: 212511858,
        traps: 106137,
        checksum: "e57ec28a8a9c30ff",
        smp: 1,
    },
    Workload {
        name: "crypto",
        append: "console=ttyS0 root=/dev/vda rw init=/init simir.workload=crypto",
        stop_marker: "SIMIR_BOOT_OK",
        markers: &[
            "SIMIR_WORKLOAD_BEGIN crypto",
            "SIMIR_WORKLOAD_DONE crypto",
            "SIMIR_BOOT_OK",
        ],
        kvm: false,
        steps: 212653920,
        traps: 105897,
        checksum: "7180a0650a6d83a0",
        smp: 1,
    },
    Workload {
        name: "llm-ops",
        append: "console=ttyS0 root=/dev/vda rw init=/init simir.workload=llm-ops",
        stop_marker: "SIMIR_BOOT_OK",
        markers: &[
            "SIMIR_WORKLOAD_BEGIN llm-ops",
            "SIMIR_WORKLOAD_DONE llm-ops",
            "SIMIR_BOOT_OK",
        ],
        kvm: false,
        steps: 226736326,
        traps: 109991,
        checksum: "99553b53b99c5f1a",
        smp: 1,
    },
    Workload {
        name: "stack",
        append: "console=ttyS0 root=/dev/vda rw init=/init simir.workload=stack",
        stop_marker: "SIMIR_BOOT_OK",
        markers: &[
            "SIMIR_WORKLOAD_BEGIN stack",
            "SIMIR_WORKLOAD_DONE stack",
            "SIMIR_BOOT_OK",
        ],
        kvm: false,
        steps: 185279921,
        traps: 97359,
        checksum: "f3342c6e178c02c6",
        smp: 1,
    },
    Workload {
        name: "kvm-guest",
        append: "console=ttyS0 root=/dev/vda rw init=/init simir.workload=kvm-guest",
        stop_marker: "SIMIR_KVM_HOST_DONE",
        markers: &["SIMIR_KVM_GUEST_ENTRY_OK", "SIMIR_KVM_HOST_DONE"],
        kvm: true,
        steps: 176068146,
        traps: 5869,
        checksum: "",
        smp: 1,
    },
    Workload {
        name: "kvm-smp",
        append: "console=ttyS0 root=/dev/vda rw init=/init simir.workload=kvm-smp",
        stop_marker: "SIMIR_KVM_HOST_DONE",
        markers: &["SIMIR_KVM_GUEST_ENTRY_OK", "SIMIR_KVM_HOST_DONE"],
        kvm: true,
        steps: 361478762,
        traps: 12079,
        checksum: "",
        // The host is SMP (manifest harts=2); the QEMU oracle keeps -smp 1 so the
        // TCG oracle stays within the 25 s timeout (markers/checksum are the same).
        smp: 1,
    },
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("repo root")
}

fn fnv_file(path: &Path, hash: &mut u64) {
    let bytes = fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    for byte in bytes {
        *hash ^= u64::from(byte);
        *hash = hash.wrapping_mul(0x100_0000_01b3);
    }
}

fn asset_env(name: &str) -> Option<PathBuf> {
    std::env::var(name).ok().map(PathBuf::from)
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

fn checksum_line(text: &str) -> Option<String> {
    text.lines()
        .find(|line| line.contains("checksum=0x"))
        .map(|line| line.trim().to_string())
}

fn markers_ok(text: &str, markers: &[&str]) -> bool {
    markers
        .iter()
        .all(|marker| text.lines().any(|line| line.trim().starts_with(marker)))
}

fn qemu_command(qemu: &Path, fw: &Path, kernel: &Path, rootfs: &Path, w: &Workload) -> Command {
    let base_cpu = "rv64,h=false,sstc=false,svadu=false,zicbom=false,zicboz=false,zicntr=false,\
zihpm=false,zicbop=false,zihintntl=false,zihintpause=false,zawrs=false,zfa=false,zbc=false,\
svvptc=false,sdtrig=false,zba=true,zbb=true,zbs=true,zicsr=true,zifencei=true,a=true,f=true,d=true,c=true";
    let mut cmd = Command::new("timeout");
    cmd.arg("25")
        .arg(qemu)
        .args(["-nographic", "-serial", "mon:stdio"]);
    if w.kvm {
        cmd.args([
            "-M",
            "virt,aia=aplic-imsic,aia-guests=1",
            "-cpu",
            HVIRT_ORACLE_CPU,
            "-m",
            "1G",
        ]);
    } else {
        cmd.args(["-M", "virt", "-cpu", base_cpu, "-m", "128M"]);
    }
    cmd.args([
        "-smp",
        &w.smp.to_string(),
        "-bios",
        fw.to_str().unwrap(),
        "-kernel",
        kernel.to_str().unwrap(),
        "-append",
        w.append,
        "-drive",
        &format!("if=none,file={},format=raw,id=hd0", rootfs.display()),
        "-device",
        "virtio-blk-device,drive=hd0",
        // Snapshot keeps the shared rootfs image clean so repeated boots neither replay
        // the ext4 journal nor change the asset digest.
        "-snapshot",
    ]);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd
}

#[test]
#[ignore = "needs SIM_LINUX_FW/SIM_LINUX_KERNEL/SIM_WORKLOAD_ROOTFS assets and QEMU"]
fn workloads_boot_on_unified_base_and_match_qemu() {
    let Some(fw) = asset_env("SIM_LINUX_FW") else {
        eprintln!("SKIP workloads_linux: SIM_LINUX_FW not set");
        return;
    };
    let Some(kernel) = asset_env("SIM_LINUX_KERNEL") else {
        eprintln!("SKIP workloads_linux: SIM_LINUX_KERNEL not set");
        return;
    };
    let Some(rootfs) = asset_env("SIM_WORKLOAD_ROOTFS") else {
        eprintln!("SKIP workloads_linux: SIM_WORKLOAD_ROOTFS not set");
        return;
    };
    let root = repo_root();
    let manifest = root.join("tests/linux/workloads.manifest");
    let qemu = asset_env("SIM_QEMU").unwrap_or_else(|| {
        root.join("../fvp/vendor-rem/upstream-qemu/qemu-11.1.3/build/qemu-system-riscv64")
    });
    let simctl = PathBuf::from(env!("CARGO_BIN_EXE_simir"));

    let mut digest = 0xcbf2_9ce4_8422_2325u64;
    for path in [&fw, &kernel, &rootfs, &manifest] {
        fnv_file(path, &mut digest);
    }
    for byte in b"workloads-linux-gate-v1" {
        digest ^= u64::from(*byte);
        digest = digest.wrapping_mul(0x100_0000_01b3);
    }
    let cache_dir = root
        .join("evidence/log/workloads")
        .join(format!("{digest:016x}"));
    fs::create_dir_all(&cache_dir).expect("cache dir");

    let mut failures: Vec<String> = Vec::new();
    for w in WORKLOADS {
        let out_path = cache_dir.join(format!("{}.out", w.name));
        let err_path = cache_dir.join(format!("{}.err", w.name));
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
                    w.name,
                    "--manifest",
                    manifest.to_str().unwrap(),
                    "--rootfs",
                    rootfs.to_str().unwrap(),
                    "--max-steps",
                    "400000000",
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
            failures.push(format!(
                "{}: no simctl boot stop line: {}",
                w.name,
                stderr.trim()
            ));
            continue;
        };
        if stop != w.stop_marker {
            failures.push(format!(
                "{}: stop marker {stop} != {}",
                w.name, w.stop_marker
            ));
        }
        if !markers_ok(&stdout, w.markers) {
            failures.push(format!("{}: missing serial markers", w.name));
        }
        let simir_checksum = checksum_line(&stdout);
        if w.steps != 0 && steps != w.steps {
            failures.push(format!("{}: steps {steps} != pinned {}", w.name, w.steps));
        }
        if w.traps != 0 && traps != w.traps {
            failures.push(format!("{}: traps {traps} != pinned {}", w.name, w.traps));
        }
        if !w.checksum.is_empty() {
            match &simir_checksum {
                Some(line) if line.ends_with(w.checksum) => {}
                other => failures.push(format!(
                    "{}: checksum {other:?} != pinned {}",
                    w.name, w.checksum
                )),
            }
        }

        // QEMU oracle comparison (markers + checksum line).
        let mut qemu_ok = false;
        if qemu.is_file() {
            let mut cmd = qemu_command(&qemu, &fw, &kernel, &rootfs, w);
            let output = cmd.output().expect("spawn qemu");
            let qtext = String::from_utf8_lossy(&output.stdout).to_string();
            let qerr = String::from_utf8_lossy(&output.stderr).to_string();
            let qtext_all = format!("{qtext}\n{qerr}");
            if !markers_ok(&qtext_all, w.markers) {
                failures.push(format!("{}: QEMU oracle missing markers", w.name));
            } else if checksum_line(&qtext_all) != simir_checksum {
                failures.push(format!(
                    "{}: QEMU checksum {:?} != simIR {:?}",
                    w.name,
                    checksum_line(&qtext_all),
                    simir_checksum
                ));
            } else {
                qemu_ok = true;
            }
        }
        println!(
            "WORKLOAD_GATE workload={} steps={} traps={} pc=0x{} checksum={} qemu={}",
            w.name,
            steps,
            traps,
            pc,
            simir_checksum.as_deref().unwrap_or("-"),
            if qemu_ok { "match" } else { "skip" }
        );
    }
    assert!(
        failures.is_empty(),
        "workload gate failures:\n{}",
        failures.join("\n")
    );
}

fn qemu_kvm_geilen7_command(
    qemu: &Path,
    fw: &Path,
    kernel: &Path,
    rootfs: &Path,
    w: &Workload,
) -> Command {
    let mut cmd = Command::new("timeout");
    cmd.arg("50")
        .arg(qemu)
        .args(["-nographic", "-serial", "mon:stdio"])
        .args([
            "-M",
            "virt,aia=aplic-imsic,aia-guests=7",
            "-cpu",
            HVIRT_ORACLE_CPU,
            "-m",
            "1G",
        ])
        .args([
            "-smp",
            &w.smp.to_string(),
            "-bios",
            fw.to_str().unwrap(),
            "-kernel",
            kernel.to_str().unwrap(),
            "-append",
            w.append,
            "-drive",
            &format!("if=none,file={},format=raw,id=hd0", rootfs.display()),
            "-device",
            "virtio-blk-device,drive=hd0",
            "-snapshot",
        ]);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd
}

#[test]
#[ignore = "needs SIM_LINUX_FW/SIM_LINUX_KERNEL/SIM_WORKLOAD_ROOTFS assets and QEMU"]
fn geilen7_kvm_guest_boot_matches_qemu() {
    let Some(fw) = asset_env("SIM_LINUX_FW") else {
        eprintln!("SKIP geilen7_kvm_guest_boot: SIM_LINUX_FW not set");
        return;
    };
    let Some(kernel) = asset_env("SIM_LINUX_KERNEL") else {
        eprintln!("SKIP geilen7_kvm_guest_boot: SIM_LINUX_KERNEL not set");
        return;
    };
    let Some(rootfs) = asset_env("SIM_WORKLOAD_ROOTFS") else {
        eprintln!("SKIP geilen7_kvm_guest_boot: SIM_WORKLOAD_ROOTFS not set");
        return;
    };
    let root = repo_root();
    let manifest = root.join("tests/linux/workloads.manifest");
    let qemu = asset_env("SIM_QEMU").unwrap_or_else(|| {
        root.join("../fvp/vendor-rem/upstream-qemu/qemu-11.1.3/build/qemu-system-riscv64")
    });
    let simctl = PathBuf::from(env!("CARGO_BIN_EXE_simir"));
    let w = WORKLOADS
        .iter()
        .find(|w| w.name == "kvm-guest")
        .expect("kvm-guest workload");
    let linux_markers = [
        "kvm [1]: AIA available with 7 guest external interrupts",
        "guest-index-bits: 3",
    ];

    let mut digest = 0xcbf2_9ce4_8422_2325u64;
    for path in [&fw, &kernel, &rootfs, &manifest] {
        fnv_file(path, &mut digest);
    }
    for byte in b"geilen7-gate-v1" {
        digest ^= u64::from(*byte);
        digest = digest.wrapping_mul(0x100_0000_01b3);
    }
    let cache_dir = root
        .join("evidence/log/workloads/geilen7")
        .join(format!("{digest:016x}"));
    fs::create_dir_all(&cache_dir).expect("cache dir");
    let out_path = cache_dir.join("kvm-guest.out");
    let err_path = cache_dir.join("kvm-guest.err");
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
                "kvm-guest",
                "--manifest",
                manifest.to_str().unwrap(),
                "--rootfs",
                rootfs.to_str().unwrap(),
                "--board",
                "virt-hypervisor-aia-geilen7-1g",
                "--profile",
                "hypervisor-aia",
                "--max-steps",
                "400000000",
                "--speed",
                "semantic",
                "--accuracy",
                "timing",
            ])
            .stdin(Stdio::null())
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
    let (stop, steps, traps, pc) = parse_stop(&stderr)
        .unwrap_or_else(|| panic!("no simctl boot stop line: {}", stderr.trim()));
    assert_eq!(stop, w.stop_marker);
    assert_eq!((steps, traps), (177290479, 5972));
    assert!(markers_ok(&stdout, w.markers), "missing plain markers");
    for marker in linux_markers {
        assert!(stdout.contains(marker), "simIR missing {marker:?}");
    }
    let simir_checksum = checksum_line(&stdout);
    assert!(simir_checksum.is_none(), "kvm-guest has no checksum line");

    let mut qemu_ok = false;
    if qemu.is_file() {
        let output = qemu_kvm_geilen7_command(&qemu, &fw, &kernel, &rootfs, w)
            .output()
            .expect("spawn qemu");
        let qtext = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(markers_ok(&qtext, w.markers), "QEMU missing plain markers");
        for marker in linux_markers {
            assert!(qtext.contains(marker), "QEMU missing {marker:?}");
        }
        assert_eq!(
            checksum_line(&qtext),
            simir_checksum,
            "QEMU checksum line differs"
        );
        qemu_ok = true;
    }
    println!(
        "GEILEN7_GATE board=virt-hypervisor-aia-geilen7-1g steps={steps} traps={traps} pc=0x{pc} qemu={}",
        if qemu_ok { "match" } else { "skip" }
    );
}

struct InitrdWorkload {
    name: &'static str,
    append: &'static str,
    stop_marker: &'static str,
    markers: &'static [&'static str],
    vector: bool,
    simt: bool,
    crypto: bool,
    /// Boots the H/AIA KVM host init with a VS guest OS runtime (HOST-01).
    kvm: bool,
    /// Steps before the pinned stop where the checkpoint/resume equivalence run pauses;
    /// 0 disables the checkpoint check for this entry.
    checkpoint_tail: u64,
    smp: u32,
    steps: u64,
    traps: u64,
    checksum: &'static str,
}

const INITRD_WORKLOADS: &[InitrdWorkload] = &[
    InitrdWorkload {
        name: "simd",
        append: "console=ttyS0 rdinit=/init simir.workload=simd",
        stop_marker: "SIMIR_BOOT_OK",
        markers: &[
            "SIMIR_WORKLOAD_BEGIN simd",
            "LINUX_SIMD_OK",
            "SIMIR_WORKLOAD_DONE simd",
            "SIMIR_BOOT_OK",
        ],
        vector: true,
        simt: false,
        crypto: false,
        kvm: false,
        checkpoint_tail: 0,
        smp: 1,
        steps: 129978434,
        traps: 5463,
        checksum: "58e40c46c2b1a7ad",
    },
    InitrdWorkload {
        name: "smp",
        append: "console=ttyS0 rdinit=/init simir.workload=smp",
        stop_marker: "SIMIR_BOOT_OK",
        markers: &[
            "SIMIR_WORKLOAD_BEGIN smp",
            "LINUX_SMP_OK",
            "SIMIR_WORKLOAD_DONE smp",
            "SIMIR_BOOT_OK",
        ],
        vector: false,
        simt: false,
        crypto: false,
        kvm: false,
        checkpoint_tail: 0,
        smp: 2,
        steps: 373035597,
        traps: 175991,
        checksum: "efc2e98f9a8e71e9",
    },
    InitrdWorkload {
        name: "simt",
        append: "console=ttyS0 rdinit=/init simir.workload=simt",
        stop_marker: "SIMIR_BOOT_OK",
        markers: &[
            "SIMIR_WORKLOAD_BEGIN simt",
            "LINUX_SIMD_OK",
            "SIMIR_WORKLOAD_DONE simt",
            "SIMIR_BOOT_OK",
        ],
        vector: true,
        simt: true,
        crypto: false,
        kvm: false,
        checkpoint_tail: 0,
        smp: 1,
        steps: 152425031,
        traps: 5489,
        checksum: "8b074d42bb9d49d9",
    },
    InitrdWorkload {
        name: "crypto-zk",
        append: "console=ttyS0 rdinit=/init simir.workload=crypto-zk",
        stop_marker: "SIMIR_BOOT_OK",
        markers: &[
            "SIMIR_WORKLOAD_BEGIN crypto-zk",
            "LINUX_CRYPTO_OK",
            "SIMIR_WORKLOAD_DONE crypto-zk",
            "SIMIR_BOOT_OK",
        ],
        vector: false,
        simt: false,
        crypto: true,
        kvm: false,
        checkpoint_tail: 0,
        smp: 1,
        steps: 175514413,
        traps: 93715,
        checksum: "23f359187d8849af",
    },
    InitrdWorkload {
        name: "cmo",
        append: "console=ttyS0 rdinit=/init simir.workload=cmo",
        stop_marker: "SIMIR_BOOT_OK",
        markers: &[
            "SIMIR_WORKLOAD_BEGIN cmo",
            "LINUX_CMO_OK",
            "SIMIR_WORKLOAD_DONE cmo checksum=0x",
            "SIMIR_BOOT_OK",
        ],
        vector: false,
        simt: false,
        crypto: false,
        kvm: false,
        checkpoint_tail: 0,
        smp: 1,
        steps: 175339194,
        traps: 93384,
        checksum: "5d71c9b6cdb11f65",
    },
    InitrdWorkload {
        name: "realdata",
        append: "console=ttyS0 rdinit=/init simir.workload=realdata",
        stop_marker: "SIMIR_BOOT_OK",
        markers: &[
            "SIMIR_WORKLOAD_BEGIN realdata",
            "REALDATA_INPUT bytes=151191",
            "LINUX_REALDATA_OK",
            "SIMIR_WORKLOAD_DONE realdata",
            "SIMIR_BOOT_OK",
        ],
        vector: false,
        simt: false,
        crypto: false,
        kvm: false,
        checkpoint_tail: 0,
        smp: 1,
        steps: 175713234,
        traps: 94293,
        checksum: "5114d974e525314d",
    },
    InitrdWorkload {
        name: "kvm-rtos",
        append: "console=ttyS0 rdinit=/init",
        stop_marker: "SIMIR_KVM_HOST_DONE",
        markers: &[
            "SIMIR_KVM_GUEST_ENTRY_OK",
            "SIMIR_KVM_GUEST_SBI_OK spec=0x0000000003000000 impl=0x0000000000000003 probe=0x000000000000001f",
            "SIMIR_KVM_GUEST_TICKS timer=0x0000000000000004 ipi=0x0000000000000001 rfence=0x0000000000000000",
            "SIMIR_KVM_GUEST_RTOS_OK",
            "SIMIR_KVM_HOST_DONE",
        ],
        vector: false,
        simt: false,
        crypto: false,
        kvm: true,
        checkpoint_tail: 2400000,
        smp: 1,
        steps: 178222679,
        traps: 6926,
        checksum: "8777e048f1c53625",
    },
    InitrdWorkload {
        name: "kvm-rtos-smp",
        append: "console=ttyS0 rdinit=/init",
        stop_marker: "SIMIR_KVM_HOST_DONE",
        markers: &[
            "SIMIR_KVM_GUEST_ENTRY_OK",
            "SIMIR_KVM_GUEST_SBI_OK spec=0x0000000003000000 impl=0x0000000000000003 probe=0x000000000000001f",
            "SIMIR_KVM_GUEST_TICKS timer=0x0000000000000004 ipi=0x0000000000000001 rfence=0x0000000000000000",
            "SIMIR_KVM_GUEST_RTOS_OK",
            "SIMIR_KVM_HOST_DONE",
        ],
        vector: false,
        simt: false,
        crypto: false,
        kvm: true,
        checkpoint_tail: 4600000,
        smp: 1,
        steps: 364785579,
        traps: 12948,
        checksum: "8777e048f1c53625",
    },
];

fn qemu_initrd_command(
    qemu: &Path,
    fw: &Path,
    kernel: &Path,
    initrd: &Path,
    w: &InitrdWorkload,
) -> Command {
    let base_cpu = "rv64,h=false,sstc=false,svadu=false,zicbom=false,zicboz=false,zicntr=false,\
zihpm=false,zicbop=false,zihintntl=false,zihintpause=false,zawrs=false,zfa=false,zbc=false,\
svvptc=false,sdtrig=false,zba=true,zbb=true,zbs=true,zicsr=true,zifencei=true,a=true,f=true,d=true,c=true";
    let append = if w.simt {
        format!("{} simir.qemu_oracle=1", w.append)
    } else {
        w.append.to_string()
    };
    let mut cmd = Command::new("timeout");
    cmd.arg("50")
        .arg(qemu)
        .args(["-nographic", "-serial", "mon:stdio"]);
    if w.kvm {
        cmd.args([
            "-M",
            "virt,aia=aplic-imsic,aia-guests=1",
            "-cpu",
            HVIRT_ORACLE_CPU,
            "-m",
            "1G",
        ]);
    } else {
        let mut cpu = if w.name == "cmo" {
            base_cpu
                .replace("zicbom=false", "zicbom=true")
                .replace("zicboz=false", "zicboz=true")
                .replace("zicbop=false", "zicbop=true")
        } else {
            base_cpu.to_string()
        };
        if w.vector {
            cpu.push_str(",v=true,vlen=128,elen=64");
        }
        if w.crypto {
            cpu.push_str(
                ",zbkb=true,zbkc=true,zbkx=true,zknd=true,zkne=true,zknh=true,zksed=true,zksh=true",
            );
        }
        cmd.args(["-M", "virt", "-cpu", &cpu, "-m"])
            .arg(if w.simt { "1G" } else { "128M" });
    }
    cmd.args(["-smp", &w.smp.to_string()])
        .args([
            "-bios",
            fw.to_str().unwrap(),
            "-kernel",
            kernel.to_str().unwrap(),
        ])
        .args(["-initrd", initrd.to_str().unwrap()])
        .args(["-append", &append]);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd
}

fn build_initrd(root: &Path, name: &str, out_dir: &Path) -> PathBuf {
    let tool = root.join("tools/workloads/initrd.py");
    let output = Command::new("python3")
        .arg(&tool)
        .args(["build", "--name", name, "--out-dir"])
        .arg(out_dir)
        .arg("--root")
        .arg(root)
        .output()
        .expect("spawn initrd builder");
    assert!(
        output.status.success(),
        "initrd build failed for {name}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    out_dir.join(format!("{name}.cpio"))
}

#[test]
#[ignore = "needs SIM_LINUX_FW/SIM_LINUX_KERNEL assets and QEMU"]
fn workloads_r2_initrd_boot_and_match_qemu() {
    let Some(fw) = asset_env("SIM_LINUX_FW") else {
        eprintln!("SKIP workloads_r2_initrd: SIM_LINUX_FW not set");
        return;
    };
    let Some(kernel) = asset_env("SIM_LINUX_KERNEL") else {
        eprintln!("SKIP workloads_r2_initrd: SIM_LINUX_KERNEL not set");
        return;
    };
    if asset_env("SIM_REALDATA_DATASET").is_none() {
        eprintln!("SKIP workloads_r2_initrd: SIM_REALDATA_DATASET not set");
        return;
    }
    let root = repo_root();
    let manifest = root.join("tests/linux/workloads.manifest");
    let qemu = asset_env("SIM_QEMU").unwrap_or_else(|| {
        root.join("../fvp/vendor-rem/upstream-qemu/qemu-11.1.3/build/qemu-system-riscv64")
    });
    let simctl = PathBuf::from(env!("CARGO_BIN_EXE_simir"));
    let initrd_dir = root.join("evidence/log/workloads/initrd");
    fs::create_dir_all(&initrd_dir).expect("initrd dir");
    let mut built: Vec<(String, PathBuf)> = Vec::new();
    let mut initrds: Vec<PathBuf> = Vec::new();
    for w in INITRD_WORKLOADS {
        let build_name = if w.name == "kvm-rtos-smp" {
            "kvm-rtos"
        } else {
            w.name
        };
        let cpio = match built.iter().find(|(name, _)| name == build_name) {
            Some((_, path)) => path.clone(),
            None => {
                let path = build_initrd(&root, build_name, &initrd_dir);
                built.push((build_name.to_string(), path.clone()));
                path
            }
        };
        initrds.push(cpio);
    }

    let mut digest = 0xcbf2_9ce4_8422_2325u64;
    for path in [&fw, &kernel, &manifest] {
        fnv_file(path, &mut digest);
    }
    for path in &initrds {
        fnv_file(path, &mut digest);
    }
    for byte in b"workloads-r2-initrd-gate-v1" {
        digest ^= u64::from(*byte);
        digest = digest.wrapping_mul(0x100_0000_01b3);
    }
    let cache_dir = root
        .join("evidence/log/workloads")
        .join(format!("{digest:016x}"));
    fs::create_dir_all(&cache_dir).expect("cache dir");
    let only: Vec<String> = std::env::var("SIM_WORKLOAD_ONLY")
        .ok()
        .map(|value| {
            value
                .split(',')
                .map(|part| part.trim().to_string())
                .filter(|part| !part.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let mut failures: Vec<String> = Vec::new();
    for (index, w) in INITRD_WORKLOADS.iter().enumerate() {
        if !only.is_empty() && !only.iter().any(|name| name == w.name) {
            continue;
        }
        let cpio = &initrds[index];
        let out_path = cache_dir.join(format!("{}.out", w.name));
        let err_path = cache_dir.join(format!("{}.err", w.name));
        let norm_ckpt = cache_dir.join(format!("{}.norm.ckpt", w.name));
        let base_args: Vec<String> = vec![
            "boot".into(),
            "linux".into(),
            "--bios".into(),
            fw.display().to_string(),
            "--kernel".into(),
            kernel.display().to_string(),
            "--workload".into(),
            w.name.to_string(),
            "--manifest".into(),
            manifest.display().to_string(),
            "--initrd".into(),
            cpio.display().to_string(),
            "--max-steps".into(),
            "400000000".into(),
            "--speed".into(),
            "semantic".into(),
            "--accuracy".into(),
            "timing".into(),
        ];
        let cached = out_path.is_file() && err_path.is_file() && (!w.kvm || norm_ckpt.is_file());
        let (stdout, stderr) = if cached {
            (
                fs::read_to_string(&out_path).unwrap_or_default(),
                fs::read_to_string(&err_path).unwrap_or_default(),
            )
        } else {
            let mut args = base_args.clone();
            if w.kvm {
                args.push("--checkpoint-out".into());
                args.push(norm_ckpt.display().to_string());
            }
            let output = Command::new(&simctl)
                .args(&args)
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
            failures.push(format!(
                "{}: no simctl boot stop line: {}",
                w.name,
                stderr.trim()
            ));
            continue;
        };
        if stop != w.stop_marker {
            failures.push(format!(
                "{}: stop marker {stop} != {}",
                w.name, w.stop_marker
            ));
        }
        if !markers_ok(&stdout, w.markers) {
            failures.push(format!("{}: missing serial markers", w.name));
        }
        if w.simt && !stdout.contains("LINUX_SIMT_OK 0xf64dc49795f803a6") {
            failures.push(format!("{}: missing golden SIMT checksum marker", w.name));
        }
        let simir_checksum = checksum_line(&stdout);
        if w.steps != 0 && steps != w.steps {
            failures.push(format!("{}: steps {steps} != pinned {}", w.name, w.steps));
        }
        if w.traps != 0 && traps != w.traps {
            failures.push(format!("{}: traps {traps} != pinned {}", w.name, w.traps));
        }
        if !w.checksum.is_empty() {
            match &simir_checksum {
                Some(line) if line.ends_with(w.checksum) => {}
                other => failures.push(format!(
                    "{}: checksum {other:?} != pinned {}",
                    w.name, w.checksum
                )),
            }
        }
        let mut qemu_ok = false;
        if qemu.is_file() {
            let mut cmd = qemu_initrd_command(&qemu, &fw, &kernel, cpio, w);
            let output = cmd.output().expect("spawn qemu");
            let qtext = String::from_utf8_lossy(&output.stdout).to_string();
            let qerr = String::from_utf8_lossy(&output.stderr).to_string();
            let qtext_all = format!("{qtext}\n{qerr}");
            if !markers_ok(&qtext_all, w.markers) {
                failures.push(format!("{}: QEMU oracle missing markers", w.name));
            } else if checksum_line(&qtext_all) != simir_checksum {
                failures.push(format!(
                    "{}: QEMU checksum {:?} != simIR {:?}",
                    w.name,
                    checksum_line(&qtext_all),
                    simir_checksum
                ));
            } else {
                qemu_ok = true;
            }
        }
        if w.simt && !simir_checksum.as_deref().unwrap_or("").contains("simt") {
            failures.push(format!("{}: missing simt checksum line", w.name));
        }
        if w.kvm && w.checkpoint_tail != 0 {
            let at = w.steps.saturating_sub(w.checkpoint_tail);
            if at == 0 {
                failures.push(format!("{}: checkpoint tail exceeds pinned steps", w.name));
            } else {
                let mid = cache_dir.join(format!("{}.mid-{at}.ckpt", w.name));
                let res_ckpt = cache_dir.join(format!("{}.res-{at}.ckpt", w.name));
                let pre_out = cache_dir.join(format!("{}.pre-{at}.out", w.name));
                let pre_err = cache_dir.join(format!("{}.pre-{at}.err", w.name));
                let res_out = cache_dir.join(format!("{}.res-{at}.out", w.name));
                let res_err = cache_dir.join(format!("{}.res-{at}.err", w.name));
                let have = mid.is_file()
                    && res_ckpt.is_file()
                    && pre_out.is_file()
                    && pre_err.is_file()
                    && res_out.is_file()
                    && res_err.is_file();
                if !have {
                    let mut pre_args = base_args.clone();
                    pre_args.push("--checkpoint-at".into());
                    pre_args.push(at.to_string());
                    pre_args.push("--checkpoint-out".into());
                    pre_args.push(mid.display().to_string());
                    let pre = Command::new(&simctl)
                        .args(&pre_args)
                        .output()
                        .expect("spawn paused boot");
                    let pre_stdout = String::from_utf8_lossy(&pre.stdout).to_string();
                    let pre_stderr = String::from_utf8_lossy(&pre.stderr).to_string();
                    if !pre.status.success() {
                        failures.push(format!(
                            "{}: paused checkpoint run failed: {}",
                            w.name,
                            pre_stderr.trim()
                        ));
                        continue;
                    }
                    fs::write(&pre_out, &pre_stdout).expect("cache pre stdout");
                    fs::write(&pre_err, &pre_stderr).expect("cache pre stderr");
                    let mut res_args = base_args.clone();
                    res_args.push("--checkpoint-in".into());
                    res_args.push(mid.display().to_string());
                    res_args.push("--checkpoint-out".into());
                    res_args.push(res_ckpt.display().to_string());
                    let res = Command::new(&simctl)
                        .args(&res_args)
                        .output()
                        .expect("spawn resumed boot");
                    let res_stdout = String::from_utf8_lossy(&res.stdout).to_string();
                    let res_stderr = String::from_utf8_lossy(&res.stderr).to_string();
                    if !res.status.success() {
                        failures.push(format!(
                            "{}: resumed checkpoint run failed: {}",
                            w.name,
                            res_stderr.trim()
                        ));
                        continue;
                    }
                    fs::write(&res_out, &res_stdout).expect("cache res stdout");
                    fs::write(&res_err, &res_stderr).expect("cache res stderr");
                }
                let pre_stdout = fs::read_to_string(&pre_out).unwrap_or_default();
                let pre_stderr = fs::read_to_string(&pre_err).unwrap_or_default();
                let res_stdout = fs::read_to_string(&res_out).unwrap_or_default();
                let res_stderr = fs::read_to_string(&res_err).unwrap_or_default();
                if !pre_stderr.contains("boot checkpoint saved:")
                    || !res_stderr.contains("boot checkpoint restored:")
                {
                    failures.push(format!("{}: checkpoint save/restore line missing", w.name));
                }
                if !pre_stdout.contains("SIMIR_KVM_GUEST_SBI_OK")
                    || pre_stdout.contains("SIMIR_KVM_GUEST_TICKS")
                    || pre_stdout.contains("SIMIR_KVM_GUEST_RTOS_OK")
                {
                    failures.push(format!(
                        "{}: checkpoint at step {at} did not land inside the VS timer loop",
                        w.name
                    ));
                }
                if !res_stdout.contains("SIMIR_KVM_GUEST_TICKS")
                    || !res_stdout.contains("SIMIR_KVM_GUEST_RTOS_OK")
                {
                    failures.push(format!(
                        "{}: resumed output missing guest summary/completion markers",
                        w.name
                    ));
                }
                if format!("{pre_stdout}{res_stdout}") != stdout {
                    failures.push(format!(
                        "{}: paused+resumed stdout differs from uninterrupted run",
                        w.name
                    ));
                }
                match parse_stop(&res_stderr) {
                    Some((stop, steps, traps, _))
                        if stop == w.stop_marker && steps == w.steps && traps == w.traps => {}
                    other => failures.push(format!(
                        "{}: resumed stop {other:?} != pinned marker/steps/traps",
                        w.name
                    )),
                }
                match (fs::read(&res_ckpt), fs::read(&norm_ckpt)) {
                    (Ok(a), Ok(b)) if a == b && !a.is_empty() => {
                        println!(
                            "WORKLOAD_CHECKPOINT workload={} at={} bytes={} match",
                            w.name,
                            at,
                            a.len()
                        );
                    }
                    (Ok(a), Ok(b)) => failures.push(format!(
                        "{}: resumed final checkpoint ({} B) differs from uninterrupted ({} B)",
                        w.name,
                        a.len(),
                        b.len()
                    )),
                    (Err(e), _) | (_, Err(e)) => {
                        failures.push(format!("{}: cannot read final checkpoint: {e}", w.name))
                    }
                }
            }
        }
        println!(
            "WORKLOAD_GATE workload={} steps={} traps={} pc=0x{} checksum={} qemu={}",
            w.name,
            steps,
            traps,
            pc,
            simir_checksum.as_deref().unwrap_or("-"),
            if qemu_ok { "match" } else { "skip" }
        );
    }
    assert!(
        failures.is_empty(),
        "R2 initrd workload gate failures:\n{}",
        failures.join("\n")
    );
}
