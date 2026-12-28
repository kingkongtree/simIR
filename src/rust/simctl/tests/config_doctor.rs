// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Config (`--config FILE` flat `key=value`, `--print-config`) and `simir doctor`
//! integration. Config parse failures are fail-closed exit 2; doctor skips missing
//! optional tools but fails closed on configured-but-unusable paths.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn out_dir(name: &str) -> PathBuf {
    let dir = match std::env::var_os("CARGO_TARGET_TMPDIR") {
        Some(path) => PathBuf::from(path).join("config_doctor").join(name),
        None => std::env::temp_dir()
            .join("simir-config-doctor-tests")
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

fn run_with_env(args: &[&str], env: &[(&str, Option<&str>)]) -> Run {
    let mut command = Command::new(simctl_bin());
    command.args(args);
    for (key, value) in env {
        match value {
            Some(value) => {
                command.env(key, value);
            }
            None => {
                command.env_remove(key);
            }
        }
    }
    let output = command.output().expect("run simctl");
    Run {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn run(args: &[&str]) -> Run {
    run_with_env(args, &[])
}

const DOCTOR_ENV: &[(&str, Option<&str>)] = &[
    ("SIM_QEMU", None),
    ("SIM_CC", None),
    ("SIM_LLD", None),
    ("SIM_LLVM_MC", None),
    ("SIM_OBJDUMP", None),
];

const GOOD_CONFIG: &str = "\
# flat key=value config
board = virt-1g
profile = sstc
harts = 3
max_steps = 500
stop_marker = BOOT_DONE
append = console=ttyS0 earlycon
";

fn write_config(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, text).expect("write config");
    path
}

#[test]
fn config_file_sets_defaults_and_cli_overrides() {
    let out = out_dir("print_config");
    let cfg = write_config(&out, "good.conf", GOOD_CONFIG);
    let cfg_s = cfg.to_str().unwrap();

    let boot = run(&[
        "--config",
        cfg_s,
        "--print-config",
        "boot",
        "linux",
        "--bios",
        "bios.bin",
        "--kernel",
        "kernel.elf",
        "--initrd",
        "initrd.img",
    ]);
    assert_eq!(boot.code, 0, "stderr: {}", boot.stderr);
    assert_eq!(
        boot.stdout,
        "board=virt-1g\nprofile=sstc\nharts=3\nmax_steps=500\n\
         stop_marker=BOOT_DONE\nappend=console=ttyS0 earlycon\n\
         accuracy=timing\nspeed=reference\nleaves=none\nsurfaces=state\n"
    );

    // CLI flags override config values for the same key.
    let run_override = run(&[
        "--config",
        cfg_s,
        "--print-config",
        "run",
        "guest.elf",
        "--profile",
        "base",
        "--harts",
        "2",
        "--max-steps",
        "42",
    ]);
    assert_eq!(run_override.code, 0, "stderr: {}", run_override.stderr);
    assert_eq!(
        run_override.stdout,
        "board=virt-1g\nprofile=base\nharts=2\nmax_steps=42\n\
         accuracy=timing\nspeed=reference\nleaves=none\nsurfaces=state\n"
    );

    // Only keys applicable to the command are printed.
    let timing = run(&["--config", cfg_s, "--print-config", "timing", "guest.elf"]);
    assert_eq!(timing.code, 0, "stderr: {}", timing.stderr);
    assert_eq!(
        timing.stdout,
        "board=virt-1g\nprofile=sstc\nmax_steps=500\nqueue=off\n\
         accuracy=timing\nspeed=reference\nleaves=none\nsurfaces=timing\n"
    );

    let debug = run(&[
        "--config",
        cfg_s,
        "--print-config",
        "debug",
        "gdb",
        "guest.elf",
    ]);
    assert_eq!(debug.code, 0, "stderr: {}", debug.stderr);
    assert_eq!(
        debug.stdout,
        "board=virt-1g\nprofile=sstc\nharts=3\n\
         accuracy=timing\nspeed=reference\nleaves=none\nsurfaces=state\n"
    );

    // Without a subcommand, --print-config prints only the config-set entries.
    let bare = run(&["--config", cfg_s, "--print-config"]);
    assert_eq!(bare.code, 0, "stderr: {}", bare.stderr);
    assert_eq!(
        bare.stdout,
        "board=virt-1g\nprofile=sstc\nharts=3\nmax_steps=500\n\
         stop_marker=BOOT_DONE\nappend=console=ttyS0 earlycon\n"
    );

    // Boot defaults still win over omitted config keys.
    let partial = write_config(&out, "partial.conf", "max_steps = 7\n");
    let boot_defaults = run(&[
        "--config",
        partial.to_str().unwrap(),
        "--print-config",
        "boot",
        "smp",
        "--bios",
        "b",
        "--kernel",
        "k",
        "--initrd",
        "i",
    ]);
    assert_eq!(boot_defaults.code, 0, "stderr: {}", boot_defaults.stderr);
    assert!(
        boot_defaults
            .stdout
            .starts_with("board=virt-1g\nprofile=base\nharts=2\nmax_steps=7\n"),
        "got: {}",
        boot_defaults.stdout
    );
}

#[test]
fn config_errors_fail_closed() {
    let out = out_dir("config_errors");
    for (name, text, needle) in [
        (
            "unknown.conf",
            "board = virt\nbogus = 1\n",
            "line 2: unknown key 'bogus'",
        ),
        (
            "duplicate.conf",
            "profile = base\nprofile = sstc\n",
            "line 2: duplicate key 'profile'",
        ),
        ("noeq.conf", "board virt\n", "line 1: expected key=value"),
        (
            "badboard.conf",
            "board = nope\n",
            "line 1: board: unknown board 'nope'",
        ),
        (
            "empty.conf",
            "profile =\n",
            "line 1: empty value for 'profile'",
        ),
    ] {
        let cfg = write_config(&out, name, text);
        let result = run(&[
            "--config",
            cfg.to_str().unwrap(),
            "--print-config",
            "run",
            "guest.elf",
        ]);
        assert_eq!(result.code, 2, "{name}: {}", result.stderr);
        assert!(
            result.stderr.contains(needle),
            "{name}: expected {needle:?} in {}",
            result.stderr
        );
        assert!(result.stdout.is_empty(), "{name}: no partial output");
    }

    let missing = out.join("missing.conf");
    let result = run(&[
        "--config",
        missing.to_str().unwrap(),
        "--print-config",
        "run",
        "guest.elf",
    ]);
    assert_eq!(result.code, 2);
    assert!(
        result.stderr.contains("cannot read config"),
        "stderr: {}",
        result.stderr
    );

    // Global flags are only recognized before the subcommand; subcommand parsers reject them.
    let cfg = write_config(&out, "good.conf", GOOD_CONFIG);
    let misplaced = run(&["run", "guest.elf", "--config", cfg.to_str().unwrap()]);
    assert_eq!(misplaced.code, 2, "stderr: {}", misplaced.stderr);

    let missing_value = run(&["--config"]);
    assert_eq!(missing_value.code, 2);
    assert!(
        missing_value.stderr.contains("--config: missing <file>"),
        "stderr: {}",
        missing_value.stderr
    );
    for args in [
        vec![
            "--config",
            cfg.to_str().unwrap(),
            "--config",
            cfg.to_str().unwrap(),
        ],
        vec![
            "--config",
            cfg.to_str().unwrap(),
            "--print-config",
            "--print-config",
        ],
    ] {
        let duplicate = run(&args);
        assert_eq!(duplicate.code, 2, "{args:?}: {}", duplicate.stderr);
        assert!(
            duplicate.stderr.contains("may only be given once"),
            "{args:?}: {}",
            duplicate.stderr
        );
    }

    let misplaced_doctor = run(&["doctor", "--config", cfg.to_str().unwrap()]);
    assert_eq!(
        misplaced_doctor.code, 2,
        "stderr: {}",
        misplaced_doctor.stderr
    );

    for args in [
        vec!["--print-config", "doctor"],
        vec!["--print-config", "inspect", "dtb", "x"],
        vec!["--print-config", "--help"],
        vec!["--print-config", "ckpt", "read", "x"],
        vec!["--print-config", "boot", "--help"],
        vec!["--print-config", "run", "guest.elf", "--help"],
        vec!["--print-config", "run", "guest.elf", "--dtb", "board.dtb"],
        vec!["--print-config", "timing", "guest.elf", "--help"],
        vec!["--print-config", "debug", "gdb", "guest.elf", "--help"],
    ] {
        let rejected = run(&args);
        assert_eq!(rejected.code, 2, "{args:?}: {}", rejected.stderr);
        assert!(
            rejected.stderr.contains("--print-config"),
            "{args:?}: {}",
            rejected.stderr
        );
    }
}

#[test]
fn doctor_skips_unset_tools_and_ok_on_valid_config() {
    let out = out_dir("doctor_ok");
    let cfg = write_config(&out, "good.conf", GOOD_CONFIG);

    let clean = run_with_env(&["doctor"], DOCTOR_ENV);
    assert_eq!(
        clean.code, 0,
        "stdout: {}\nstderr: {}",
        clean.stdout, clean.stderr
    );
    assert!(
        clean
            .stdout
            .starts_with("simir doctor: 1 ok, 6 skip, 0 fail\n"),
        "stdout: {}",
        clean.stdout
    );
    assert!(
        clean.stdout.contains("[OK] build: simir "),
        "{}",
        clean.stdout
    );
    assert!(
        clean.stdout.contains("[SKIP] config: --config not given"),
        "{}",
        clean.stdout
    );
    assert!(
        clean.stdout.contains("[SKIP] tool qemu: SIM_QEMU unset"),
        "{}",
        clean.stdout
    );
    assert!(
        clean
            .stdout
            .contains("[SKIP] tool llvm-mc: SIM_LLVM_MC unset"),
        "{}",
        clean.stdout
    );
    assert!(clean.stderr.is_empty(), "stderr: {}", clean.stderr);

    let with_config = run_with_env(&["--config", cfg.to_str().unwrap(), "doctor"], DOCTOR_ENV);
    assert_eq!(with_config.code, 0, "stderr: {}", with_config.stderr);
    assert!(
        with_config
            .stdout
            .starts_with("simir doctor: 2 ok, 5 skip, 0 fail\n"),
        "stdout: {}",
        with_config.stdout
    );
    assert!(
        with_config
            .stdout
            .contains(&format!("[OK] config: {}", cfg.display())),
        "stdout: {}",
        with_config.stdout
    );
}

#[test]
fn doctor_fails_closed_on_unusable_tool_paths() {
    let out = out_dir("doctor_fail");
    let missing = out.join("no-such-qemu");
    let mut env = DOCTOR_ENV.to_vec();
    env.push(("SIM_QEMU", Some(missing.to_str().unwrap())));
    let failed = run_with_env(&["doctor"], &env);
    assert_eq!(failed.code, 2, "stdout: {}", failed.stdout);
    assert!(
        failed.stdout.contains("[FAIL] tool qemu:"),
        "stdout: {}",
        failed.stdout
    );
    assert!(
        failed.stdout.contains("1 fail"),
        "stdout: {}",
        failed.stdout
    );

    // An existing but non-executable file is also a FAIL, not a SKIP.
    let not_exec = out.join("not-executable");
    fs::write(&not_exec, "#!/bin/sh\n").expect("write file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&not_exec).expect("metadata").permissions();
        permissions.set_mode(0o644);
        fs::set_permissions(&not_exec, permissions).expect("chmod");
    }
    let mut env = DOCTOR_ENV.to_vec();
    env.push(("SIM_CC", Some(not_exec.to_str().unwrap())));
    let failed = run_with_env(&["doctor"], &env);
    assert_eq!(failed.code, 2, "stdout: {}", failed.stdout);
    assert!(
        failed.stdout.contains("[FAIL] tool clang:"),
        "stdout: {}",
        failed.stdout
    );

    // A valid executable path is OK and keeps exit 0.
    let simctl = simctl_bin();
    let mut env = DOCTOR_ENV.to_vec();
    env.push(("SIM_LLVM_MC", Some(simctl.to_str().unwrap())));
    let ok = run_with_env(&["doctor"], &env);
    assert_eq!(ok.code, 0, "stdout: {}\nstderr: {}", ok.stdout, ok.stderr);
    assert!(
        ok.stdout
            .contains(&format!("[OK] tool llvm-mc: {}", simctl.display())),
        "stdout: {}",
        ok.stdout
    );
    assert!(ok.stdout.contains("0 fail"), "stdout: {}", ok.stdout);

    let help = run(&["doctor", "--help"]);
    assert_eq!(help.code, 0);
    assert!(help.stdout.contains("simir doctor"), "{}", help.stdout);
}

#[test]
fn profiles_unpriv_and_sv_are_accepted_by_cli_and_config() {
    for name in ["unpriv", "sv", "cmo"] {
        let out = run(&["--print-config", "run", "guest.elf", "--profile", name]);
        assert_eq!(out.code, 0, "stderr: {}", out.stderr);
        assert!(
            out.stdout.contains(&format!("profile={name}\n")),
            "stdout: {}",
            out.stdout
        );
    }
    let out = out_dir("unpriv_sv");
    for name in ["unpriv", "sv", "cmo"] {
        let text = format!("profile = {name}\n");
        let cfg = write_config(&out, &format!("{name}.conf"), &text);
        let printed = run(&[
            "--config",
            cfg.to_str().unwrap(),
            "--print-config",
            "run",
            "guest.elf",
        ]);
        assert_eq!(printed.code, 0, "stderr: {}", printed.stderr);
        assert!(
            printed.stdout.contains(&format!("profile={name}\n")),
            "stdout: {}",
            printed.stdout
        );
    }
}
