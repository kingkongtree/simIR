//! Typed CLI parser. All argument handling is centralized here and unit-tested; main.rs only
//! dispatches. Later cycles add boot/inspect/debug groups without changing this shape.

use std::path::PathBuf;

use machine::board::BoardSpec;
use machine::boot::{LINUX_BOOTARGS, RUN_INIT_MARKER};
use timing::{BranchResolution, CacheConfig, MemoryHierarchyConfig, PipelineConfig, TimingConfig};

pub(crate) const PKG_VERSION: &str = env!("CARGO_PKG_VERSION");
pub(crate) const PROFILE_NAME: &str = "rv64imafdc_zicsr_zifencei_zba_zbb_zbs";

/// Typed `--profile c5|x1|x2|aia|h|h-virt`: c5 is the frozen profile, x1 adds
/// Sstc/Zicntr/Zihpm (ADR 0015), x2 adds Svadu/ADUE (ADR 0017), aia adds Smaia/Ssaia
/// on top of x2 (ADR 0019), h adds the hypervisor extension H on top of x2 (ADR 0020,
/// non-AIA qemu-virt), h-virt adds H on top of aia (ADR 0021, qemu-virt-h-virt).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProfileArg {
    C5,
    X1,
    X2,
    Aia,
    H,
    HVirt,
}

fn parse_profile(value: &str) -> Result<ProfileArg, String> {
    match value {
        "c5" => Ok(ProfileArg::C5),
        "x1" => Ok(ProfileArg::X1),
        "x2" => Ok(ProfileArg::X2),
        "aia" => Ok(ProfileArg::Aia),
        "h" => Ok(ProfileArg::H),
        "h-virt" => Ok(ProfileArg::HVirt),
        other => Err(format!(
            "--profile: expected c5, x1, x2, aia, h or h-virt, got '{other}'"
        )),
    }
}

impl ProfileArg {
    fn profile(self) -> isa::Profile {
        match self {
            ProfileArg::C5 => isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs(),
            ProfileArg::X1 => {
                isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm()
            }
            ProfileArg::X2 => {
                isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu()
            }
            ProfileArg::Aia => machine::board::qemu_virt_aia_profile(),
            ProfileArg::H => {
                isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_h()
            }
            ProfileArg::HVirt => machine::board::qemu_virt_h_virt_profile(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Run(RunArgs),
    Timing(TimingArgs),
    Boot(BootArgs),
    Inspect(InspectArgs),
    Ckpt(CkptArgs),
    Debug(DebugArgs),
    Version,
    Help,
}

/// Linux boot command: external firmware/kernel/initrd, generated DTB.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct BootArgs {
    pub bios: PathBuf,
    pub kernel: PathBuf,
    pub initrd: PathBuf,
    pub append: String,
    pub board: BoardSpec,
    pub max_steps: u64,
    pub stop_marker: String,
    /// Restore this checkpoint before executing the first instruction.
    pub checkpoint_in: Option<PathBuf>,
    /// Save a checkpoint when the boot stops (marker, exit or --checkpoint-at).
    pub checkpoint_out: Option<PathBuf>,
    /// Pause and save a checkpoint once cumulative steps reach this count.
    pub checkpoint_at: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RunArgs {
    pub elf: PathBuf,
    pub max_steps: u64,
    pub board: BoardSpec,
    /// External DTB replacing the board preset (mutually exclusive with --board/--harts).
    pub dtb: Option<PathBuf>,
    pub backends: Vec<BackendArgBinding>,
    pub serial_in: Option<PathBuf>,
    /// Restore this checkpoint before executing the first instruction.
    pub checkpoint_in: Option<PathBuf>,
    /// Save a checkpoint when the run stops (guest exit, --checkpoint-at or budget).
    pub checkpoint_out: Option<PathBuf>,
    /// Pause and save a checkpoint once cumulative steps reach this count.
    pub checkpoint_at: Option<u64>,
    /// Render the RVFI-compatible retired-instruction trace to this file after the run.
    pub rvfi_out: Option<PathBuf>,
    /// Render the readable event trace to this file after the run.
    pub events_out: Option<PathBuf>,
}

/// `inspect dtb <file>`: verify + discovery summary, never executes a guest.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct InspectArgs {
    pub dtb: PathBuf,
}

/// `ckpt read|verify <file>`: summarize or verify a checkpoint container (no execution).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CkptMode {
    Read,
    Verify,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CkptArgs {
    pub mode: CkptMode,
    pub file: PathBuf,
}

/// `debug gdb <elf>`: minimal RSP server bound to 127.0.0.1 (port 0 = ephemeral).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DebugArgs {
    pub elf: PathBuf,
    pub board: BoardSpec,
    pub port: u16,
    /// Extra ELF files whose symbols are layered over the target ELF (repeatable).
    pub symbols: Vec<PathBuf>,
    /// Restore this checkpoint after loading the ELF and board, before serving.
    pub checkpoint_in: Option<PathBuf>,
    /// Save an ELF or boot checkpoint when the debug session ends.
    pub checkpoint_out: Option<PathBuf>,
}

/// Typed `--backend <selector>=<spec>` argument; file bytes are read by main.rs cold.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BackendArg {
    CanonicalBlk(PathBuf),
    VhostUserBlk(PathBuf),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct BackendArgBinding {
    pub selector: String,
    pub spec: BackendArg,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct TimingArgs {
    pub elf: PathBuf,
    pub max_steps: u64,
    pub board: BoardSpec,
    pub config: TimingConfig,
    /// Render the readable event trace to this file after the run.
    pub events_out: Option<PathBuf>,
}

pub(crate) fn parse(args: &[String]) -> Result<Command, String> {
    let Some(first) = args.first() else {
        return Ok(Command::Help);
    };
    match first.as_str() {
        "-h" | "--help" | "help" => Ok(Command::Help),
        "-V" | "--version" => Ok(Command::Version),
        "run" => parse_run(&args[1..]),
        "timing" => parse_timing(&args[1..]),
        "boot" => parse_boot(&args[1..]),
        "inspect" => parse_inspect(&args[1..]),
        "ckpt" => parse_ckpt(&args[1..]),
        "debug" => parse_debug(&args[1..]),
        other => Err(format!("unknown command: {other} (try --help)")),
    }
}

fn next_value(args: &[String], i: &mut usize, option: &str) -> Result<String, String> {
    let Some(value) = args.get(*i + 1) else {
        return Err(format!("{option} needs a value"));
    };
    *i += 2;
    Ok(value.clone())
}

fn parse_u64(value: &str, option: &str) -> Result<u64, String> {
    value
        .parse::<u64>()
        .map_err(|_| format!("{option}: bad number: {value}"))
}

fn parse_u32(value: &str, option: &str) -> Result<u32, String> {
    value
        .parse::<u32>()
        .map_err(|_| format!("{option}: bad number: {value}"))
}

fn parse_board(value: &str) -> Result<BoardSpec, String> {
    BoardSpec::by_name(value).ok_or_else(|| {
        format!(
            "--board: unknown board '{value}' (expected: {})",
            BoardSpec::names().join(", ")
        )
    })
}

fn parse_harts(value: &str) -> Result<u32, String> {
    let harts = parse_u32(value, "--harts")?;
    if !(1..=machine::MAX_HARTS).contains(&harts) {
        return Err(format!(
            "--harts: must be in 1..={} (got {harts})",
            machine::MAX_HARTS
        ));
    }
    Ok(harts)
}

fn parse_backend(value: &str) -> Result<BackendArgBinding, String> {
    let Some((selector, spec)) = value.split_once('=') else {
        return Err(format!(
            "--backend: expected <selector>=<spec>, got '{value}'"
        ));
    };
    if selector.is_empty() || (selector.starts_with('/') && selector.len() < 2) {
        return Err(format!("--backend: invalid selector '{selector}'"));
    }
    if !selector.starts_with('/') && selector.contains('/') {
        return Err(format!(
            "--backend: selector '{selector}' must be a node path (/...) or an alias"
        ));
    }
    let Some((kind, path)) = spec.split_once(':') else {
        return Err(format!(
            "--backend: expected canonical-blk:<file> or vhost-user-blk:<socket>, got '{spec}'"
        ));
    };
    if path.is_empty() {
        return Err(format!("--backend: {kind} needs a non-empty path"));
    }
    let spec = match kind {
        "canonical-blk" => BackendArg::CanonicalBlk(PathBuf::from(path)),
        "vhost-user-blk" => BackendArg::VhostUserBlk(PathBuf::from(path)),
        other => return Err(format!("--backend: unknown backend spec '{other}'")),
    };
    Ok(BackendArgBinding {
        selector: selector.to_string(),
        spec,
    })
}

fn parse_inspect(args: &[String]) -> Result<Command, String> {
    match args {
        [mode, ..] if mode == "-h" || mode == "--help" => Ok(Command::Help),
        [what, file] if what == "dtb" => Ok(Command::Inspect(InspectArgs {
            dtb: PathBuf::from(file),
        })),
        [what, ..] if what == "dtb" => Err("inspect dtb: expected exactly one <file>".into()),
        [] => Err("inspect: missing subcommand (expected: dtb <file>)".into()),
        [other, ..] => Err(format!(
            "inspect: unknown subcommand '{other}' (expected: dtb)"
        )),
    }
}

fn parse_ckpt(args: &[String]) -> Result<Command, String> {
    match args {
        [mode, ..] if mode == "-h" || mode == "--help" => Ok(Command::Help),
        [mode, file] if mode == "read" => Ok(Command::Ckpt(CkptArgs {
            mode: CkptMode::Read,
            file: PathBuf::from(file),
        })),
        [mode, file] if mode == "verify" => Ok(Command::Ckpt(CkptArgs {
            mode: CkptMode::Verify,
            file: PathBuf::from(file),
        })),
        [mode, ..] if mode == "read" || mode == "verify" => {
            Err(format!("ckpt {mode}: expected exactly one <file>"))
        }
        [] => Err("ckpt: missing subcommand (expected: read|verify <file>)".into()),
        [other, ..] => Err(format!(
            "ckpt: unknown subcommand '{other}' (expected: read, verify)"
        )),
    }
}

fn parse_debug(args: &[String]) -> Result<Command, String> {
    let Some(mode) = args.first() else {
        return Err("debug: missing mode (expected: gdb <elf>)".into());
    };
    match mode.as_str() {
        "-h" | "--help" => return Ok(Command::Help),
        "gdb" => {}
        other => {
            return Err(format!("debug: unknown mode '{other}' (expected: gdb)"));
        }
    }
    let mut elf: Option<PathBuf> = None;
    let mut board = BoardSpec::qemu_virt();
    let mut board_set = false;
    let mut harts: Option<u32> = None;
    let mut port: u16 = 1234;
    let mut profile = ProfileArg::C5;
    let mut symbols: Vec<PathBuf> = Vec::new();
    let mut checkpoint_in: Option<PathBuf> = None;
    let mut checkpoint_out: Option<PathBuf> = None;
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        if a == "-h" || a == "--help" {
            return Ok(Command::Help);
        }
        match a.as_str() {
            "--board" => {
                board = parse_board(&next_value(args, &mut i, "--board")?)?;
                board_set = true;
            }
            "--harts" => harts = Some(parse_harts(&next_value(args, &mut i, "--harts")?)?),
            "--profile" => profile = parse_profile(&next_value(args, &mut i, "--profile")?)?,
            "--symbols" => {
                symbols.push(PathBuf::from(next_value(args, &mut i, "--symbols")?));
            }
            "--port" => {
                let value = next_value(args, &mut i, "--port")?;
                port = value
                    .parse::<u16>()
                    .map_err(|_| format!("--port: bad port: {value}"))?;
            }
            "--checkpoint-in" => {
                let value = next_value(args, &mut i, "--checkpoint-in")?;
                if checkpoint_in.is_some() {
                    return Err("--checkpoint-in may only be given once".into());
                }
                checkpoint_in = Some(PathBuf::from(value));
            }
            "--checkpoint-out" => {
                let value = next_value(args, &mut i, "--checkpoint-out")?;
                if checkpoint_out.is_some() {
                    return Err("--checkpoint-out may only be given once".into());
                }
                checkpoint_out = Some(PathBuf::from(value));
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option for debug: {other}"));
            }
            other => {
                if elf.is_some() {
                    return Err(format!("unexpected extra argument: {other}"));
                }
                elf = Some(PathBuf::from(other));
                i += 1;
            }
        }
    }
    let elf = elf.ok_or_else(|| "debug gdb: missing <elf>".to_string())?;
    if !board_set {
        match profile {
            ProfileArg::Aia => board = BoardSpec::qemu_virt_aia(),
            ProfileArg::HVirt => board = BoardSpec::qemu_virt_h_virt(),
            _ => {}
        }
    }
    if let Some(harts) = harts {
        board = board.with_harts(harts);
    }
    board.default_profile = profile.profile();
    board.validate().map_err(|error| error.to_string())?;
    Ok(Command::Debug(DebugArgs {
        elf,
        board,
        port,
        symbols,
        checkpoint_in,
        checkpoint_out,
    }))
}

fn parse_run(args: &[String]) -> Result<Command, String> {
    let mut elf: Option<PathBuf> = None;
    let mut max_steps = 1_000_000u64;
    let mut board = BoardSpec::qemu_virt();
    let mut board_set = false;
    let mut harts: Option<u32> = None;
    let mut dtb: Option<PathBuf> = None;
    let mut backends: Vec<BackendArgBinding> = Vec::new();
    let mut serial_in: Option<PathBuf> = None;
    let mut checkpoint_in: Option<PathBuf> = None;
    let mut checkpoint_out: Option<PathBuf> = None;
    let mut checkpoint_at: Option<u64> = None;
    let mut profile = ProfileArg::C5;
    let mut rvfi_out: Option<PathBuf> = None;
    let mut events_out: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "-h" || a == "--help" {
            return Ok(Command::Help);
        }
        if a == "--profile" {
            let value = next_value(args, &mut i, "--profile")?;
            profile = parse_profile(&value)?;
            continue;
        }
        if a == "--max-steps" {
            let value = next_value(args, &mut i, "--max-steps")?;
            max_steps = parse_u64(&value, "--max-steps")?;
            if max_steps == 0 {
                return Err("--max-steps must be > 0".into());
            }
            continue;
        }
        if a == "--board" {
            let value = next_value(args, &mut i, "--board")?;
            board = parse_board(&value)?;
            board_set = true;
            continue;
        }
        if a == "--harts" {
            let value = next_value(args, &mut i, "--harts")?;
            harts = Some(parse_harts(&value)?);
            continue;
        }
        if a == "--dtb" {
            let value = next_value(args, &mut i, "--dtb")?;
            if dtb.is_some() {
                return Err("--dtb may only be given once".into());
            }
            dtb = Some(PathBuf::from(value));
            continue;
        }
        if a == "--backend" {
            let value = next_value(args, &mut i, "--backend")?;
            backends.push(parse_backend(&value)?);
            continue;
        }
        if a == "--serial-in" {
            let value = next_value(args, &mut i, "--serial-in")?;
            if serial_in.is_some() {
                return Err("--serial-in may only be given once".into());
            }
            serial_in = Some(PathBuf::from(value));
            continue;
        }
        if a == "--checkpoint-in" {
            let value = next_value(args, &mut i, "--checkpoint-in")?;
            if checkpoint_in.is_some() {
                return Err("--checkpoint-in may only be given once".into());
            }
            checkpoint_in = Some(PathBuf::from(value));
            continue;
        }
        if a == "--checkpoint-out" {
            let value = next_value(args, &mut i, "--checkpoint-out")?;
            if checkpoint_out.is_some() {
                return Err("--checkpoint-out may only be given once".into());
            }
            checkpoint_out = Some(PathBuf::from(value));
            continue;
        }
        if a == "--checkpoint-at" {
            let value = next_value(args, &mut i, "--checkpoint-at")?;
            if checkpoint_at.is_some() {
                return Err("--checkpoint-at may only be given once".into());
            }
            let at = parse_u64(&value, "--checkpoint-at")?;
            if at == 0 {
                return Err("--checkpoint-at must be > 0".into());
            }
            checkpoint_at = Some(at);
            continue;
        }
        if a == "--rvfi-out" {
            let value = next_value(args, &mut i, "--rvfi-out")?;
            if rvfi_out.is_some() {
                return Err("--rvfi-out may only be given once".into());
            }
            rvfi_out = Some(PathBuf::from(value));
            continue;
        }
        if a == "--events-out" {
            let value = next_value(args, &mut i, "--events-out")?;
            if events_out.is_some() {
                return Err("--events-out may only be given once".into());
            }
            events_out = Some(PathBuf::from(value));
            continue;
        }
        if a.starts_with('-') {
            return Err(format!("unknown option for run: {a}"));
        }
        if elf.is_some() {
            return Err(format!("unexpected extra argument: {a}"));
        }
        elf = Some(PathBuf::from(a));
        i += 1;
    }
    let elf = elf.ok_or_else(|| "run: missing <elf>".to_string())?;
    if dtb.is_some() && (board_set || harts.is_some()) {
        return Err("--dtb cannot be combined with --board or --harts".into());
    }
    if !board_set {
        match profile {
            ProfileArg::Aia => board = BoardSpec::qemu_virt_aia(),
            ProfileArg::HVirt => board = BoardSpec::qemu_virt_h_virt(),
            _ => {}
        }
    }
    if let Some(harts) = harts {
        board = board.with_harts(harts);
    }
    board.default_profile = profile.profile();
    board.validate().map_err(|error| error.to_string())?;
    if let Some(at) = checkpoint_at {
        if at > max_steps {
            return Err(format!(
                "--checkpoint-at {at} exceeds --max-steps {max_steps}"
            ));
        }
        if checkpoint_out.is_none() {
            return Err("--checkpoint-at requires --checkpoint-out".into());
        }
    }
    Ok(Command::Run(RunArgs {
        elf,
        max_steps,
        board,
        dtb,
        backends,
        serial_in,
        checkpoint_in,
        checkpoint_out,
        checkpoint_at,
        rvfi_out,
        events_out,
    }))
}

fn cache_from_kib(
    kib: u64,
    ways: u32,
    line_bytes: u32,
    latency_cycles: u32,
    name: &str,
) -> Result<CacheConfig, String> {
    if line_bytes < 4 || !line_bytes.is_power_of_two() {
        return Err(format!(
            "--line-bytes: must be a power of two and >= 4 (got {line_bytes})"
        ));
    }
    let bytes = kib
        .checked_mul(1024)
        .ok_or_else(|| format!("--{name}-kib: too large"))?;
    let bytes_per_set = u64::from(line_bytes) * u64::from(ways);
    if bytes == 0 || bytes % bytes_per_set != 0 {
        return Err(format!(
            "--{name}-kib: {kib} KiB must be a positive multiple of line_bytes*ways ({bytes_per_set} bytes)"
        ));
    }
    let sets =
        u32::try_from(bytes / bytes_per_set).map_err(|_| format!("--{name}-kib: too many sets"))?;
    if latency_cycles == 0 {
        return Err(format!("--{name}-latency: must be > 0"));
    }
    Ok(CacheConfig::new(sets, ways, line_bytes, latency_cycles))
}

fn parse_timing(args: &[String]) -> Result<Command, String> {
    let mut elf: Option<PathBuf> = None;
    let mut max_steps = 1_000_000u64;
    let mut forwarding = true;
    let mut branch_resolution = BranchResolution::Ex;
    let mut board = BoardSpec::qemu_virt();
    let mut board_set = false;
    let mut line_bytes = 64u32;
    let mut l1i_kib = 32u64;
    let mut l1d_kib = 32u64;
    let mut l2_kib = 256u64;
    let mut l3_kib = 2048u64;
    let mut l1_latency = 1u32;
    let mut l2_latency = 8u32;
    let mut l3_latency = 20u32;
    let mut memory_latency = 100u32;
    let mut profile = ProfileArg::C5;
    let mut events_out: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "--no-forwarding" => {
                forwarding = false;
                i += 1;
            }
            "--branch-resolve" => {
                let value = next_value(args, &mut i, "--branch-resolve")?;
                branch_resolution = match value.as_str() {
                    "id" => BranchResolution::Id,
                    "ex" => BranchResolution::Ex,
                    other => {
                        return Err(format!("--branch-resolve: expected id or ex, got {other}"));
                    }
                };
            }
            "--board" => {
                let value = next_value(args, &mut i, "--board")?;
                board = parse_board(&value)?;
                board_set = true;
            }
            "--profile" => {
                let value = next_value(args, &mut i, "--profile")?;
                profile = parse_profile(&value)?;
            }
            "--max-steps" => {
                let value = next_value(args, &mut i, "--max-steps")?;
                max_steps = parse_u64(&value, "--max-steps")?;
                if max_steps == 0 {
                    return Err("--max-steps must be > 0".into());
                }
            }
            "--line-bytes" => {
                let value = next_value(args, &mut i, "--line-bytes")?;
                line_bytes = parse_u32(&value, "--line-bytes")?;
            }
            "--l1i-kib" => {
                let value = next_value(args, &mut i, "--l1i-kib")?;
                l1i_kib = parse_u64(&value, "--l1i-kib")?;
            }
            "--l1d-kib" => {
                let value = next_value(args, &mut i, "--l1d-kib")?;
                l1d_kib = parse_u64(&value, "--l1d-kib")?;
            }
            "--l2-kib" => {
                let value = next_value(args, &mut i, "--l2-kib")?;
                l2_kib = parse_u64(&value, "--l2-kib")?;
            }
            "--l3-kib" => {
                let value = next_value(args, &mut i, "--l3-kib")?;
                l3_kib = parse_u64(&value, "--l3-kib")?;
            }
            "--l1-latency" => {
                let value = next_value(args, &mut i, "--l1-latency")?;
                l1_latency = parse_u32(&value, "--l1-latency")?;
            }
            "--l2-latency" => {
                let value = next_value(args, &mut i, "--l2-latency")?;
                l2_latency = parse_u32(&value, "--l2-latency")?;
            }
            "--l3-latency" => {
                let value = next_value(args, &mut i, "--l3-latency")?;
                l3_latency = parse_u32(&value, "--l3-latency")?;
            }
            "--memory-latency" => {
                let value = next_value(args, &mut i, "--memory-latency")?;
                memory_latency = parse_u32(&value, "--memory-latency")?;
            }
            "--events-out" => {
                let value = next_value(args, &mut i, "--events-out")?;
                if events_out.is_some() {
                    return Err("--events-out may only be given once".into());
                }
                events_out = Some(PathBuf::from(value));
            }
            _ if a.starts_with('-') => {
                return Err(format!("unknown option for timing: {a}"));
            }
            _ => {
                if elf.is_some() {
                    return Err(format!("unexpected extra argument: {a}"));
                }
                elf = Some(PathBuf::from(a));
                i += 1;
            }
        }
    }

    let elf = elf.ok_or_else(|| "timing: missing <elf>".to_string())?;
    // Ways are fixed defaults: L1/L2 8-way, L3 16-way. The library API exposes every knob;
    // the CLI keeps the experiment surface small and derives set counts from KiB sizes.
    let l1i = cache_from_kib(l1i_kib, 8, line_bytes, l1_latency, "l1i")?;
    let l1d = cache_from_kib(l1d_kib, 8, line_bytes, l1_latency, "l1d")?;
    let l2 = if l2_kib == 0 {
        None
    } else {
        Some(cache_from_kib(l2_kib, 8, line_bytes, l2_latency, "l2")?)
    };
    let l3 = if l3_kib == 0 {
        None
    } else {
        Some(cache_from_kib(l3_kib, 16, line_bytes, l3_latency, "l3")?)
    };
    if memory_latency == 0 {
        return Err("--memory-latency: must be > 0".into());
    }
    let config = TimingConfig {
        pipeline: PipelineConfig {
            forwarding,
            branch_resolution,
        },
        memory: MemoryHierarchyConfig {
            l1i,
            l1d,
            l2,
            l3,
            memory_latency_cycles: memory_latency,
        },
    };
    config.validate().map_err(|e| e.to_string())?;
    if !board_set {
        match profile {
            ProfileArg::Aia => board = BoardSpec::qemu_virt_aia(),
            ProfileArg::HVirt => board = BoardSpec::qemu_virt_h_virt(),
            _ => {}
        }
    }
    board.default_profile = profile.profile();
    board.validate().map_err(|error| error.to_string())?;
    Ok(Command::Timing(TimingArgs {
        elf,
        max_steps,
        board,
        config,
        events_out,
    }))
}

fn parse_boot(args: &[String]) -> Result<Command, String> {
    let Some(mode) = args.first() else {
        return Err("boot: missing mode (expected: linux or smp)".into());
    };
    let default_harts = match mode.as_str() {
        "-h" | "--help" => return Ok(Command::Help),
        // linux defaults to one hart; smp defaults to two. Both accept an explicit
        // --harts 1..=8 override.
        "linux" => 1,
        "smp" => 2,
        other => {
            return Err(format!(
                "boot: unknown mode '{other}' (expected: linux or smp)"
            ));
        }
    };
    let mut bios: Option<PathBuf> = None;
    let mut kernel: Option<PathBuf> = None;
    let mut initrd: Option<PathBuf> = None;
    let mut append = LINUX_BOOTARGS.to_string();
    let mut board = BoardSpec::qemu_virt_1g();
    let mut board_set = false;
    let mut max_steps = 200_000_000u64;
    let mut stop_marker = RUN_INIT_MARKER.to_string();
    let mut harts: Option<u32> = None;
    let mut checkpoint_in: Option<PathBuf> = None;
    let mut checkpoint_out: Option<PathBuf> = None;
    let mut checkpoint_at: Option<u64> = None;
    let mut profile = ProfileArg::C5;
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        if a == "-h" || a == "--help" {
            return Ok(Command::Help);
        }
        match a.as_str() {
            "--bios" => {
                bios = Some(PathBuf::from(next_value(args, &mut i, "--bios")?));
            }
            "--kernel" => {
                kernel = Some(PathBuf::from(next_value(args, &mut i, "--kernel")?));
            }
            "--initrd" => {
                initrd = Some(PathBuf::from(next_value(args, &mut i, "--initrd")?));
            }
            "--append" => append = next_value(args, &mut i, "--append")?,
            "--board" => {
                board = parse_board(&next_value(args, &mut i, "--board")?)?;
                board_set = true;
            }
            "--profile" => profile = parse_profile(&next_value(args, &mut i, "--profile")?)?,
            "--max-steps" => {
                let value = next_value(args, &mut i, "--max-steps")?;
                max_steps = parse_u64(&value, "--max-steps")?;
                if max_steps == 0 {
                    return Err("--max-steps must be > 0".into());
                }
            }
            "--stop-marker" => stop_marker = next_value(args, &mut i, "--stop-marker")?,
            "--harts" => harts = Some(parse_harts(&next_value(args, &mut i, "--harts")?)?),
            "--checkpoint-in" => {
                let value = next_value(args, &mut i, "--checkpoint-in")?;
                if checkpoint_in.is_some() {
                    return Err("--checkpoint-in may only be given once".into());
                }
                checkpoint_in = Some(PathBuf::from(value));
            }
            "--checkpoint-out" => {
                let value = next_value(args, &mut i, "--checkpoint-out")?;
                if checkpoint_out.is_some() {
                    return Err("--checkpoint-out may only be given once".into());
                }
                checkpoint_out = Some(PathBuf::from(value));
            }
            "--checkpoint-at" => {
                let value = next_value(args, &mut i, "--checkpoint-at")?;
                if checkpoint_at.is_some() {
                    return Err("--checkpoint-at may only be given once".into());
                }
                let at = parse_u64(&value, "--checkpoint-at")?;
                if at == 0 {
                    return Err("--checkpoint-at must be > 0".into());
                }
                checkpoint_at = Some(at);
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option for boot: {other}"));
            }
            other => return Err(format!("unexpected boot argument: {other}")),
        }
    }
    let bios = bios.ok_or_else(|| "boot: missing --bios <firmware>".to_string())?;
    let kernel = kernel.ok_or_else(|| "boot: missing --kernel <image>".to_string())?;
    let initrd = initrd.ok_or_else(|| "boot: missing --initrd <rootfs/initrd>".to_string())?;
    if stop_marker.is_empty() {
        return Err("--stop-marker must not be empty".into());
    }
    if let Some(at) = checkpoint_at {
        if at > max_steps {
            return Err(format!(
                "--checkpoint-at {at} exceeds --max-steps {max_steps}"
            ));
        }
        if checkpoint_out.is_none() {
            return Err("--checkpoint-at requires --checkpoint-out".into());
        }
    }
    if !board_set {
        match profile {
            ProfileArg::Aia => board = BoardSpec::qemu_virt_aia_1g(),
            ProfileArg::HVirt => board = BoardSpec::qemu_virt_h_virt_1g(),
            _ => {}
        }
    }
    let mut board = board.with_harts(harts.unwrap_or(default_harts));
    board.default_profile = profile.profile();
    board.validate().map_err(|error| error.to_string())?;
    Ok(Command::Boot(BootArgs {
        bios,
        kernel,
        initrd,
        append,
        board,
        max_steps,
        stop_marker,
        checkpoint_in,
        checkpoint_out,
        checkpoint_at,
    }))
}

pub(crate) fn usage() -> String {
    let boards = BoardSpec::names().join(", ");
    format!(
        "simctl {PKG_VERSION} - simIR CLI ({PROFILE_NAME}; board slice)

Usage:
  simctl run <elf> [--board NAME] [--max-steps N] [--harts N]   run a bare-metal RV64 guest ELF
                   [--dtb FILE] [--backend SEL=SPEC]... [--serial-in FILE]
                   [--profile c5|x1|x2|aia|h|h-virt]
                   [--checkpoint-in FILE] [--checkpoint-out FILE] [--checkpoint-at N]
                   [--rvfi-out FILE] [--events-out FILE]
  simctl timing <elf> [options] [--events-out FILE]   timing model over the same board
  simctl boot linux --bios F --kernel F --initrd F  boot OpenSBI+Linux+initrd (UP default)
  simctl boot smp --bios F --kernel F --initrd F    boot OpenSBI+Linux+initrd (2 harts default)
  simctl boot ... [--profile c5|x1|x2|aia|h|h-virt] [--checkpoint-in FILE] [--checkpoint-out FILE]
                  [--checkpoint-at N]
  simctl inspect dtb <file>                         verify + discovery summary (no execution)
  simctl ckpt read|verify <file>                    summarize or verify a checkpoint (ADR 0011)
  simctl debug gdb <elf> [--board NAME] [--harts N] [--port N]  minimal GDB RSP server (127.0.0.1)
                 [--profile c5|x1|x2|aia|h|h-virt] [--symbols FILE]...
                 [--checkpoint-in FILE] [--checkpoint-out FILE]
  simctl --version                                  print version, profile and build artifact
  simctl --help                                     print this help

Boards: {boards} (default qemu-virt; qemu-virt-1g = 1 GiB for Linux boot tests;
qemu-virt-full = fw_cfg + 8 virtio-mmio slots; qemu-virt-aia / qemu-virt-aia-1g =
IMSIC+APLIC AIA controllers; qemu-virt-h-virt / qemu-virt-h-virt-1g = AIA with one
IMSIC guest file per hart; bare = RAM only, no test-exit). The ELF
must fit the board's RAM; --harts N (1..=8) selects the hart count (1 = Machine,
2..=8 = deterministic round-robin SmpMachine).

Profile options (ADR 0015/0017/0019/0020/0021; c5 is the frozen default, no runtime env switches):
  --profile c5|x1|x2|aia|h|h-virt (c5)  c5 = frozen rv64imafdc_zicsr_zifencei_zba_zbb_zbs;
                                    x1 = c5 + Sstc/Zicntr/Zihpm; x2 = x1 + Svadu (hardware
                                    A/D gated by menvcfg.ADUE); aia = x2 + Smaia/Ssaia and
                                    defaults to qemu-virt-aia (boot: qemu-virt-aia-1g);
                                    h = x2 + H (hypervisor extension, non-AIA qemu-virt);
                                    h-virt = aia + H (VGEIN/hvien/guest interrupt files,
                                    defaults to qemu-virt-h-virt, boot: qemu-virt-h-virt-1g).
                                    Applies to run, timing, boot and debug gdb; the
                                    checkpoint's board and profile sections bind the
                                    chosen profile.

Run platform options:
  --dtb FILE                        external DTB replaces the board preset (no --board/--harts)
  --backend SEL=SPEC                cold backend binding; SEL = node path (/soc/...) or alias;
                                    SPEC = canonical-blk:<image> (non-empty, 512-byte multiple)
                                    or vhost-user-blk:<socket> (x86_64 Linux: connects the
                                    socket, shares RAM via memfd; other hosts exit 2)
  --serial-in FILE                  push file bytes into the console UART RX before running
                                    (after --checkpoint-in restore, if both are given)

Checkpoint options (ADR 0011; versioned fail-closed container, no runtime switches):
  --checkpoint-in FILE              restore FILE after loading the ELF or boot assets; any
                                    board/profile/image/device/RAM mismatch exits 2
  --checkpoint-out FILE             save a checkpoint when the run/boot/debug session stops
  --checkpoint-at N                 pause once cumulative steps reach N and save
                                    --checkpoint-out (run/boot only; requires --checkpoint-out,
                                    1<=N<=--max-steps)
  Applies to `run`, `boot linux|smp`, and `debug gdb` (debug saves at session end).

Debug options (ADR 0012; minimal RSP leaf, zero external crates):
  --board NAME (qemu-virt)          board preset (same as run)
  --harts N (1)                     hart count 1..=8 (1 = Machine, 2..=8 = SmpMachine)
  --port N (1234)                   TCP port on 127.0.0.1; 0 asks the OS for a free port
  --profile c5|x1|x2|aia|h|h-virt (c5)  ISA profile (same as run)
  --symbols FILE                    extra ELF symbols layered over the target ELF (repeatable;
                                    ADR 0016); target ELF symtab is loaded automatically
  --checkpoint-in FILE              restore FILE before serving (after ELF + board load)
  --checkpoint-out FILE             save a checkpoint at session end (breakpoint/stop state)

Timing options (defaults in parentheses):
  --max-steps N (1000000)           step budget
  --no-forwarding                   disable EX/MEM/WB forwarding
  --branch-resolve id|ex (ex)       branch redirect stage
  --line-bytes B (64)               cache line size (power of two)
  --l1i-kib K / --l1d-kib K (32)    L1 I/D sizes; 8-way
  --l2-kib K (256) / --l3-kib K (2048)  L2/L3 sizes; 0 disables; 8/16-way
  --l1-latency C (1) --l2-latency C (8) --l3-latency C (20) --memory-latency C (100)

Boot options (defaults in parentheses):
  --bios F --kernel F --initrd F    external OpenSBI fw_dynamic, Linux Image, initrd (required)
  --append S (console=ttyS0 rdinit=/init)  kernel command line
  --board NAME (qemu-virt-1g)       board with ACLINT/UART/RTC/syscon + PLIC or AIA
  --max-steps N (200000000)         deterministic step budget (1 step = 100 ns platform time)
  --stop-marker S (Run /init as init process)  serial marker that ends a successful boot
  --harts N (linux 1, smp 2)        hart count 1..=8 (multi-hart boot)
  --checkpoint-in FILE              restore a boot checkpoint (binds the boot asset identity)
  --checkpoint-out FILE             save a boot checkpoint when the boot stops
  --checkpoint-at N                 pause once cumulative steps reach N and save (requires
                                    --checkpoint-out, 1<=N<=--max-steps)

Exit codes: 0 guest pass, 1 guest fail, 2 usage/ELF/no-exit/checkpoint failure, 5 timing
internal error; boot: 0 stop marker reached, 1 forbidden marker/failed exit, 2 budget/usage.
checkpoint save/restore failures are fail-closed and exit 2; a --checkpoint-at pause
without guest exit is a clean stop (exit 0).
The guest signals completion through the board's TestExit device (qemu-virt: 0x00100000;
0x5555 pass, 0x3333|code fail). The same ELF runs on QEMU for differential tests.
"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parses_run_and_defaults() {
        assert_eq!(
            parse(&args(&["run", "guest.elf"])).unwrap(),
            Command::Run(RunArgs {
                elf: PathBuf::from("guest.elf"),
                max_steps: 1_000_000,
                board: BoardSpec::qemu_virt(),
                dtb: None,
                backends: Vec::new(),
                serial_in: None,
                checkpoint_in: None,
                checkpoint_out: None,
                checkpoint_at: None,
                rvfi_out: None,
                events_out: None,
            })
        );
        assert_eq!(
            parse(&args(&["run", "guest.elf", "--max-steps", "42"])).unwrap(),
            Command::Run(RunArgs {
                elf: PathBuf::from("guest.elf"),
                max_steps: 42,
                board: BoardSpec::qemu_virt(),
                dtb: None,
                backends: Vec::new(),
                serial_in: None,
                checkpoint_in: None,
                checkpoint_out: None,
                checkpoint_at: None,
                rvfi_out: None,
                events_out: None,
            })
        );
    }

    #[test]
    fn parses_run_platform_options() {
        let Command::Run(run) = parse(&args(&[
            "run",
            "guest.elf",
            "--dtb",
            "board.dtb",
            "--backend",
            "/soc/virtio_mmio@10001000=canonical-blk:disk.img",
            "--backend",
            "serial0=canonical-blk:other.img",
            "--serial-in",
            "input.txt",
        ]))
        .unwrap() else {
            panic!("expected run");
        };
        assert_eq!(run.dtb, Some(PathBuf::from("board.dtb")));
        assert_eq!(run.serial_in, Some(PathBuf::from("input.txt")));
        assert_eq!(run.backends.len(), 2);
        assert_eq!(run.backends[0].selector, "/soc/virtio_mmio@10001000");
        assert_eq!(
            run.backends[0].spec,
            BackendArg::CanonicalBlk(PathBuf::from("disk.img"))
        );
        assert_eq!(run.backends[1].selector, "serial0");

        let Command::Run(run) = parse(&args(&[
            "run",
            "guest.elf",
            "--board",
            "qemu-virt-full",
            "--backend",
            "/soc/virtio_mmio@10001000=vhost-user-blk:/tmp/sock",
        ]))
        .unwrap() else {
            panic!("expected run");
        };
        assert_eq!(run.board, BoardSpec::qemu_virt_full());
        assert_eq!(
            run.backends[0].spec,
            BackendArg::VhostUserBlk(PathBuf::from("/tmp/sock"))
        );
    }

    #[test]
    fn rejects_bad_platform_usage() {
        for bad in [
            "no-equals",
            "=canonical-blk:x",
            "/=canonical-blk:x",
            "a/b=canonical-blk:x",
            "/soc/x=bogus:x",
            "/soc/x=canonical-blk:",
            "/soc/x=canonical-blk",
        ] {
            assert!(
                parse(&args(&["run", "guest.elf", "--backend", bad])).is_err(),
                "--backend {bad} must be rejected"
            );
        }
        assert!(
            parse(&args(&[
                "run",
                "guest.elf",
                "--dtb",
                "a.dtb",
                "--board",
                "qemu-virt"
            ]))
            .is_err()
        );
        assert!(
            parse(&args(&[
                "run",
                "guest.elf",
                "--dtb",
                "a.dtb",
                "--harts",
                "2"
            ]))
            .is_err()
        );
        assert!(
            parse(&args(&[
                "run",
                "guest.elf",
                "--dtb",
                "a.dtb",
                "--dtb",
                "b.dtb"
            ]))
            .is_err()
        );
        assert!(
            parse(&args(&[
                "run",
                "guest.elf",
                "--serial-in",
                "a",
                "--serial-in",
                "b"
            ]))
            .is_err()
        );
        assert!(parse(&args(&["run", "guest.elf", "--dtb"])).is_err());
        assert!(parse(&args(&["run", "guest.elf", "--backend"])).is_err());
        assert!(parse(&args(&["run", "guest.elf", "--serial-in"])).is_err());
    }

    #[test]
    fn parses_checkpoint_options() {
        let Command::Run(run) = parse(&args(&[
            "run",
            "guest.elf",
            "--max-steps",
            "100",
            "--checkpoint-in",
            "in.ckpt",
            "--checkpoint-out",
            "out.ckpt",
            "--checkpoint-at",
            "50",
        ]))
        .unwrap() else {
            panic!("expected run");
        };
        assert_eq!(run.checkpoint_in, Some(PathBuf::from("in.ckpt")));
        assert_eq!(run.checkpoint_out, Some(PathBuf::from("out.ckpt")));
        assert_eq!(run.checkpoint_at, Some(50));

        for bad in [
            vec![
                "run",
                "guest.elf",
                "--checkpoint-at",
                "0",
                "--checkpoint-out",
                "o",
            ],
            // --checkpoint-at requires --checkpoint-out.
            vec!["run", "guest.elf", "--checkpoint-at", "5"],
            // --checkpoint-at must fit the step budget.
            vec![
                "run",
                "guest.elf",
                "--max-steps",
                "5",
                "--checkpoint-at",
                "6",
                "--checkpoint-out",
                "o",
            ],
            vec![
                "run",
                "guest.elf",
                "--checkpoint-in",
                "a",
                "--checkpoint-in",
                "b",
            ],
            vec![
                "run",
                "guest.elf",
                "--checkpoint-out",
                "a",
                "--checkpoint-out",
                "b",
            ],
            vec![
                "run",
                "guest.elf",
                "--checkpoint-at",
                "1",
                "--checkpoint-at",
                "2",
                "--checkpoint-out",
                "o",
            ],
            vec!["run", "guest.elf", "--checkpoint-in"],
            vec!["run", "guest.elf", "--checkpoint-out"],
            vec!["run", "guest.elf", "--checkpoint-at"],
            vec![
                "run",
                "guest.elf",
                "--checkpoint-at",
                "abc",
                "--checkpoint-out",
                "o",
            ],
        ] {
            assert!(parse(&args(&bad)).is_err(), "must reject {bad:?}");
        }
    }

    #[test]
    fn parses_ckpt_and_debug() {
        assert_eq!(
            parse(&args(&["ckpt", "read", "state.ckpt"])).unwrap(),
            Command::Ckpt(CkptArgs {
                mode: CkptMode::Read,
                file: PathBuf::from("state.ckpt"),
            })
        );
        assert_eq!(
            parse(&args(&["ckpt", "verify", "state.ckpt"])).unwrap(),
            Command::Ckpt(CkptArgs {
                mode: CkptMode::Verify,
                file: PathBuf::from("state.ckpt"),
            })
        );
        assert_eq!(parse(&args(&["ckpt", "--help"])).unwrap(), Command::Help);
        for bad in [
            vec!["ckpt"],
            vec!["ckpt", "read"],
            vec!["ckpt", "read", "a", "b"],
            vec!["ckpt", "bogus", "a"],
        ] {
            assert!(parse(&args(&bad)).is_err(), "must reject {bad:?}");
        }

        assert_eq!(
            parse(&args(&["debug", "gdb", "guest.elf"])).unwrap(),
            Command::Debug(DebugArgs {
                elf: PathBuf::from("guest.elf"),
                board: BoardSpec::qemu_virt(),
                port: 1234,
                symbols: Vec::new(),
                checkpoint_in: None,
                checkpoint_out: None,
            })
        );
        let Command::Debug(debug) = parse(&args(&[
            "debug",
            "gdb",
            "guest.elf",
            "--board",
            "qemu-virt-1g",
            "--harts",
            "3",
            "--port",
            "0",
            "--checkpoint-in",
            "in.ckpt",
            "--checkpoint-out",
            "out.ckpt",
        ]))
        .unwrap() else {
            panic!("expected debug");
        };
        assert_eq!(debug.board.harts, 3);
        assert_eq!(debug.board.name, "qemu-virt-1g");
        assert_eq!(debug.port, 0);
        assert_eq!(debug.checkpoint_in, Some(PathBuf::from("in.ckpt")));
        assert_eq!(debug.checkpoint_out, Some(PathBuf::from("out.ckpt")));
        assert_eq!(parse(&args(&["debug", "--help"])).unwrap(), Command::Help);
        for bad in [
            vec!["debug"],
            vec!["debug", "gdb"],
            vec!["debug", "bogus", "a"],
            vec!["debug", "gdb", "a", "b"],
            vec!["debug", "gdb", "a", "--port", "70000"],
            vec!["debug", "gdb", "a", "--port", "abc"],
            vec!["debug", "gdb", "a", "--harts", "0"],
            vec!["debug", "gdb", "a", "--nope"],
            vec!["debug", "gdb", "a", "--checkpoint-in"],
            vec!["debug", "gdb", "a", "--checkpoint-out"],
            vec![
                "debug",
                "gdb",
                "a",
                "--checkpoint-in",
                "x",
                "--checkpoint-in",
                "y",
            ],
            vec![
                "debug",
                "gdb",
                "a",
                "--checkpoint-out",
                "x",
                "--checkpoint-out",
                "y",
            ],
        ] {
            assert!(parse(&args(&bad)).is_err(), "must reject {bad:?}");
        }
    }

    #[test]
    fn parses_inspect_dtb() {
        assert_eq!(
            parse(&args(&["inspect", "dtb", "board.dtb"])).unwrap(),
            Command::Inspect(InspectArgs {
                dtb: PathBuf::from("board.dtb")
            })
        );
        assert_eq!(parse(&args(&["inspect", "--help"])).unwrap(), Command::Help);
        assert!(parse(&args(&["inspect"])).is_err());
        assert!(parse(&args(&["inspect", "dtb"])).is_err());
        assert!(parse(&args(&["inspect", "dtb", "a", "b"])).is_err());
        assert!(parse(&args(&["inspect", "elf", "x"])).is_err());
    }

    #[test]
    fn parses_timing_defaults_and_flags() {
        assert_eq!(
            parse(&args(&["timing", "guest.elf"])).unwrap(),
            Command::Timing(TimingArgs {
                elf: PathBuf::from("guest.elf"),
                max_steps: 1_000_000,
                board: BoardSpec::qemu_virt(),
                config: TimingConfig::default(),
                events_out: None,
            })
        );

        let Command::Timing(timing) = parse(&args(&[
            "timing",
            "guest.elf",
            "--max-steps",
            "42",
            "--no-forwarding",
            "--branch-resolve",
            "id",
            "--line-bytes",
            "32",
            "--l1i-kib",
            "32",
            "--l1d-kib",
            "4",
            "--l2-kib",
            "0",
            "--l3-kib",
            "16",
            "--l1-latency",
            "2",
            "--l2-latency",
            "6",
            "--l3-latency",
            "12",
            "--memory-latency",
            "50",
        ]))
        .unwrap() else {
            panic!("expected timing command");
        };
        assert_eq!(timing.elf, PathBuf::from("guest.elf"));
        assert_eq!(timing.max_steps, 42);
        assert_eq!(timing.board, BoardSpec::qemu_virt());
        assert!(!timing.config.pipeline.forwarding);
        assert_eq!(
            timing.config.pipeline.branch_resolution,
            BranchResolution::Id
        );
        assert_eq!(timing.config.memory.l1i, CacheConfig::new(128, 8, 32, 2));
        assert_eq!(timing.config.memory.l1d, CacheConfig::new(16, 8, 32, 2));
        assert_eq!(timing.config.memory.l2, None);
        assert_eq!(
            timing.config.memory.l3,
            Some(CacheConfig::new(32, 16, 32, 12))
        );
        assert_eq!(timing.config.memory.memory_latency_cycles, 50);
    }

    #[test]
    fn parses_board_option() {
        let Command::Run(run) =
            parse(&args(&["run", "guest.elf", "--board", "qemu-virt-1g"])).unwrap()
        else {
            panic!("expected run");
        };
        assert_eq!(run.board, BoardSpec::qemu_virt_1g());
        assert_eq!(run.board.ram[0].size, machine::QEMU_VIRT_1G_RAM_SIZE);
        let Command::Timing(timing) =
            parse(&args(&["timing", "guest.elf", "--board", "bare"])).unwrap()
        else {
            panic!("expected timing");
        };
        assert_eq!(timing.board, BoardSpec::bare());
        assert!(parse(&args(&["run", "guest.elf", "--board", "nope"])).is_err());
        assert!(parse(&args(&["timing", "guest.elf", "--board"])).is_err());
    }

    #[test]
    fn rejects_bad_usage() {
        assert!(parse(&args(&["run"])).is_err());
        assert!(parse(&args(&["run", "a", "b"])).is_err());
        assert!(parse(&args(&["run", "a", "--nope"])).is_err());
        assert!(parse(&args(&["run", "a", "--max-steps", "0"])).is_err());
        assert!(parse(&args(&["bogus"])).is_err());
        assert!(parse(&args(&["timing"])).is_err());
        assert!(parse(&args(&["timing", "a", "--nope"])).is_err());
        assert!(parse(&args(&["timing", "a", "--max-steps", "0"])).is_err());
        assert!(parse(&args(&["timing", "a", "--branch-resolve", "wb"])).is_err());
        assert!(parse(&args(&["timing", "a", "--line-bytes", "48"])).is_err());
        assert!(parse(&args(&["timing", "a", "--l1d-kib", "0"])).is_err());
        assert!(parse(&args(&["timing", "a", "--l1-latency", "0"])).is_err());
        assert!(parse(&args(&["timing", "a", "--memory-latency", "0"])).is_err());
        assert!(
            parse(&args(&[
                "timing",
                "a",
                "--line-bytes",
                "1024",
                "--l2-kib",
                "3"
            ]))
            .is_err()
        );
        // Resource bounds: huge caches/latencies must fail before allocating or simulating.
        assert!(parse(&args(&["timing", "a", "--l1i-kib", "2147483647"])).is_err());
        assert!(parse(&args(&["timing", "a", "--l1-latency", "100001"])).is_err());
        assert!(parse(&args(&["timing", "a", "--memory-latency", "4000000000"])).is_err());
    }

    #[test]
    fn parses_boot_linux_defaults_and_flags() {
        let Command::Boot(boot) = parse(&args(&[
            "boot",
            "linux",
            "--bios",
            "fw.bin",
            "--kernel",
            "Image",
            "--initrd",
            "rootfs.cpio.gz",
        ]))
        .unwrap() else {
            panic!("expected boot");
        };
        assert_eq!(boot.bios, PathBuf::from("fw.bin"));
        assert_eq!(boot.kernel, PathBuf::from("Image"));
        assert_eq!(boot.initrd, PathBuf::from("rootfs.cpio.gz"));
        assert_eq!(boot.append, "console=ttyS0 rdinit=/init");
        assert_eq!(boot.board, BoardSpec::qemu_virt_1g());
        assert_eq!(boot.max_steps, 200_000_000);
        assert_eq!(boot.stop_marker, "Run /init as init process");
        assert_eq!(boot.checkpoint_in, None);
        assert_eq!(boot.checkpoint_out, None);
        assert_eq!(boot.checkpoint_at, None);

        let Command::Boot(boot) = parse(&args(&[
            "boot",
            "linux",
            "--bios",
            "fw.bin",
            "--kernel",
            "Image",
            "--initrd",
            "rootfs.cpio.gz",
            "--board",
            "qemu-virt",
            "--append",
            "console=ttyS0",
            "--max-steps",
            "42",
            "--stop-marker",
            "READY",
            "--harts",
            "1",
        ]))
        .unwrap() else {
            panic!("expected boot");
        };
        assert_eq!(boot.board, BoardSpec::qemu_virt());
        assert_eq!(boot.append, "console=ttyS0");
        assert_eq!(boot.max_steps, 42);
        assert_eq!(boot.stop_marker, "READY");
        assert_eq!(boot.board.harts, 1);

        let Command::Boot(boot) = parse(&args(&[
            "boot",
            "linux",
            "--bios",
            "ftw.bin",
            "--kernel",
            "Image",
            "--initrd",
            "rootfs.cpio.gz",
            "--max-steps",
            "100",
            "--checkpoint-in",
            "in.ckpt",
            "--checkpoint-out",
            "out.ckpt",
            "--checkpoint-at",
            "40",
        ]))
        .unwrap() else {
            panic!("expected boot");
        };
        assert_eq!(boot.checkpoint_in, Some(PathBuf::from("in.ckpt")));
        assert_eq!(boot.checkpoint_out, Some(PathBuf::from("out.ckpt")));
        assert_eq!(boot.checkpoint_at, Some(40));
    }

    #[test]
    fn parses_smp_harts_for_run_and_boot() {
        // run --harts sets the board hart count; the option works before or after --board.
        let Command::Run(run) = parse(&args(&["run", "guest.elf", "--harts", "3"])).unwrap() else {
            panic!("expected run");
        };
        assert_eq!(run.board.harts, 3);
        assert_eq!(run.board.ram, BoardSpec::qemu_virt().ram);
        let Command::Run(run) = parse(&args(&[
            "run",
            "guest.elf",
            "--harts",
            "2",
            "--board",
            "qemu-virt-1g",
        ]))
        .unwrap() else {
            panic!("expected run");
        };
        assert_eq!(run.board.harts, 2);
        assert_eq!(run.board.name, "qemu-virt-1g");

        // boot smp defaults to 2 harts; linux defaults to 1; both accept --harts overrides.
        let Command::Boot(boot) = parse(&args(&[
            "boot", "smp", "--bios", "f", "--kernel", "k", "--initrd", "i",
        ]))
        .unwrap() else {
            panic!("expected boot");
        };
        assert_eq!(boot.board.harts, 2);
        assert_eq!(boot.board, BoardSpec::qemu_virt_1g().with_harts(2));
        let Command::Boot(boot) = parse(&args(&[
            "boot", "linux", "--bios", "f", "--kernel", "k", "--initrd", "i", "--harts", "4",
        ]))
        .unwrap() else {
            panic!("expected boot");
        };
        assert_eq!(boot.board.harts, 4);
        let Command::Boot(boot) = parse(&args(&[
            "boot", "smp", "--bios", "f", "--kernel", "k", "--initrd", "i", "--harts", "1",
        ]))
        .unwrap() else {
            panic!("expected boot");
        };
        assert_eq!(boot.board.harts, 1);
    }

    #[test]
    fn rejects_bad_boot_usage() {
        assert!(parse(&args(&["boot"])).is_err());
        assert!(parse(&args(&["boot", "bogus"])).is_err());
        assert!(parse(&args(&["boot", "linux"])).is_err());
        for bad in ["0", "9", "abc"] {
            assert!(
                parse(&args(&[
                    "boot", "smp", "--bios", "f", "--kernel", "k", "--initrd", "i", "--harts", bad,
                ]))
                .is_err()
            );
            assert!(
                parse(&args(&["run", "guest.elf", "--harts", bad])).is_err(),
                "run --harts {bad} must be rejected"
            );
        }
        assert!(
            parse(&args(&[
                "boot",
                "linux",
                "--bios",
                "f",
                "--kernel",
                "k",
                "--initrd",
                "i",
                "--max-steps",
                "0"
            ]))
            .is_err()
        );
        assert!(
            parse(&args(&[
                "boot", "linux", "--bios", "f", "--kernel", "k", "--initrd", "i", "--dtb", "x.dtb"
            ]))
            .is_err()
        );
        for bad in [
            vec![
                "boot",
                "linux",
                "--bios",
                "f",
                "--kernel",
                "k",
                "--initrd",
                "i",
                "--checkpoint-at",
                "5",
            ],
            vec![
                "boot",
                "linux",
                "--bios",
                "f",
                "--kernel",
                "k",
                "--initrd",
                "i",
                "--checkpoint-at",
                "0",
                "--checkpoint-out",
                "o",
            ],
            vec![
                "boot",
                "linux",
                "--bios",
                "f",
                "--kernel",
                "k",
                "--initrd",
                "i",
                "--max-steps",
                "10",
                "--checkpoint-at",
                "11",
                "--checkpoint-out",
                "o",
            ],
            vec![
                "boot",
                "linux",
                "--bios",
                "f",
                "--kernel",
                "k",
                "--initrd",
                "i",
                "--checkpoint-in",
            ],
            vec![
                "boot",
                "linux",
                "--bios",
                "f",
                "--kernel",
                "k",
                "--initrd",
                "i",
                "--checkpoint-in",
                "a",
                "--checkpoint-in",
                "b",
            ],
            vec![
                "boot",
                "linux",
                "--bios",
                "f",
                "--kernel",
                "k",
                "--initrd",
                "i",
                "--checkpoint-out",
                "a",
                "--checkpoint-out",
                "b",
            ],
            vec![
                "boot",
                "linux",
                "--bios",
                "f",
                "--kernel",
                "k",
                "--initrd",
                "i",
                "--checkpoint-at",
                "1",
                "--checkpoint-at",
                "2",
                "--checkpoint-out",
                "o",
            ],
            vec![
                "boot",
                "linux",
                "--bios",
                "f",
                "--kernel",
                "k",
                "--initrd",
                "i",
                "--checkpoint-at",
                "abc",
                "--checkpoint-out",
                "o",
            ],
        ] {
            assert!(parse(&args(&bad)).is_err(), "must reject {bad:?}");
        }
    }

    #[test]
    fn parses_profile_and_debug_symbols() {
        let c5 = isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        let x1 = isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm();
        let x2 = isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu();
        for (arg, want) in [("x1", x1), ("x2", x2)] {
            for argv in [
                vec!["run", "guest.elf", "--profile", arg],
                vec!["timing", "guest.elf", "--profile", arg],
                vec![
                    "boot",
                    "linux",
                    "--bios",
                    "f",
                    "--kernel",
                    "k",
                    "--initrd",
                    "i",
                    "--profile",
                    arg,
                ],
                vec!["debug", "gdb", "guest.elf", "--profile", arg],
            ] {
                let parsed = parse(&args(&argv)).unwrap();
                let board = match &parsed {
                    Command::Run(a) => &a.board,
                    Command::Timing(a) => &a.board,
                    Command::Boot(a) => &a.board,
                    Command::Debug(a) => &a.board,
                    other => panic!("unexpected command: {other:?}"),
                };
                assert_eq!(board.default_profile, want, "--profile {arg} for {argv:?}");
            }
        }
        let Command::Run(run) = parse(&args(&["run", "guest.elf", "--profile", "c5"])).unwrap()
        else {
            panic!("expected run");
        };
        assert_eq!(run.board.default_profile, c5);
        // --profile combines with --dtb and --harts; default stays c5.
        let Command::Run(run) = parse(&args(&[
            "run",
            "guest.elf",
            "--dtb",
            "b.dtb",
            "--profile",
            "x1",
        ]))
        .unwrap() else {
            panic!("expected run");
        };
        assert_eq!(run.board.default_profile, x1);
        assert!(parse(&args(&["run", "guest.elf", "--profile", "y2"])).is_err());
        assert!(parse(&args(&["run", "guest.elf", "--profile"])).is_err());
        assert!(parse(&args(&["debug", "gdb", "a", "--profile", "nope"])).is_err());

        // --profile aia selects the AIA board preset unless --board is explicit.
        let aia_profile = machine::board::qemu_virt_aia_profile();
        let aia_board = BoardSpec::qemu_virt_aia();
        let aia_1g = BoardSpec::qemu_virt_aia_1g();
        for (argv, want_board) in [
            (
                vec!["run", "guest.elf", "--profile", "aia"],
                aia_board.clone(),
            ),
            (
                vec!["timing", "guest.elf", "--profile", "aia"],
                aia_board.clone(),
            ),
            (
                vec!["debug", "gdb", "guest.elf", "--profile", "aia"],
                aia_board.clone(),
            ),
            (
                vec![
                    "boot",
                    "linux",
                    "--bios",
                    "f",
                    "--kernel",
                    "k",
                    "--initrd",
                    "i",
                    "--profile",
                    "aia",
                ],
                aia_1g.clone(),
            ),
        ] {
            let parsed = parse(&args(&argv)).unwrap();
            let board = match &parsed {
                Command::Run(a) => &a.board,
                Command::Timing(a) => &a.board,
                Command::Boot(a) => &a.board,
                Command::Debug(a) => &a.board,
                other => panic!("unexpected command: {other:?}"),
            };
            assert_eq!(board, &want_board, "--profile aia for {argv:?}");
            assert_eq!(board.default_profile, aia_profile);
        }
        let Command::Run(run) = parse(&args(&[
            "run",
            "guest.elf",
            "--profile",
            "aia",
            "--harts",
            "2",
        ]))
        .unwrap() else {
            panic!("expected run");
        };
        assert_eq!(run.board.harts, 2);
        run.board.validate().unwrap();
        let Command::Run(run) = parse(&args(&[
            "run",
            "guest.elf",
            "--dtb",
            "b.dtb",
            "--profile",
            "aia",
        ]))
        .unwrap() else {
            panic!("expected run");
        };
        assert_eq!(run.board.default_profile, aia_profile);
        // Mismatched board/profile combinations fail closed at parse time.
        assert!(
            parse(&args(&[
                "run",
                "guest.elf",
                "--profile",
                "aia",
                "--board",
                "qemu-virt",
            ]))
            .is_err()
        );
        assert!(
            parse(&args(&[
                "run",
                "guest.elf",
                "--profile",
                "c5",
                "--board",
                "qemu-virt-aia",
            ]))
            .is_err()
        );
        assert!(
            parse(&args(&[
                "timing",
                "guest.elf",
                "--profile",
                "aia",
                "--board",
                "qemu-virt",
            ]))
            .is_err()
        );
        assert!(
            parse(&args(&[
                "debug",
                "gdb",
                "guest.elf",
                "--profile",
                "aia",
                "--board",
                "qemu-virt",
            ]))
            .is_err()
        );
        assert!(
            parse(&args(&[
                "boot",
                "linux",
                "--bios",
                "f",
                "--kernel",
                "k",
                "--initrd",
                "i",
                "--profile",
                "aia",
                "--board",
                "qemu-virt-1g",
            ]))
            .is_err()
        );

        let Command::Debug(debug) = parse(&args(&[
            "debug",
            "gdb",
            "guest.elf",
            "--symbols",
            "vmlinux",
            "--symbols",
            "extra.elf",
        ]))
        .unwrap() else {
            panic!("expected debug");
        };
        assert_eq!(
            debug.symbols,
            vec![PathBuf::from("vmlinux"), PathBuf::from("extra.elf")]
        );
        assert!(parse(&args(&["debug", "gdb", "a", "--symbols"])).is_err());
    }

    #[test]
    fn parses_h_profile_for_all_commands() {
        let h = isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_h();
        assert!(h.contains(isa::Extension::H));
        for argv in [
            vec!["run", "guest.elf", "--profile", "h"],
            vec!["timing", "guest.elf", "--profile", "h"],
            vec![
                "boot",
                "linux",
                "--bios",
                "f",
                "--kernel",
                "k",
                "--initrd",
                "i",
                "--profile",
                "h",
            ],
            vec!["debug", "gdb", "guest.elf", "--profile", "h"],
        ] {
            let parsed = parse(&args(&argv)).unwrap();
            let board = match &parsed {
                Command::Run(a) => &a.board,
                Command::Timing(a) => &a.board,
                Command::Boot(a) => &a.board,
                Command::Debug(a) => &a.board,
                other => panic!("unexpected command: {other:?}"),
            };
            assert_eq!(board.default_profile, h, "--profile h for {argv:?}");
            // --profile h keeps the non-AIA qemu-virt board (PLIC, no IMSIC/APLIC).
            assert!(!board.devices.iter().any(|d| matches!(
                d,
                machine::board::DeviceSpec::Imsic { .. } | machine::board::DeviceSpec::Aplic { .. }
            )));
        }
        let Command::Run(run) = parse(&args(&[
            "run",
            "guest.elf",
            "--profile",
            "h",
            "--harts",
            "2",
        ]))
        .unwrap() else {
            panic!("expected run");
        };
        assert_eq!(run.board.default_profile, h);
        assert_eq!(run.board.harts, 2);
        run.board.validate().unwrap();
        // H has no Smaia/Ssaia, so the AIA board preset fails closed at parse time.
        assert!(
            parse(&args(&[
                "run",
                "guest.elf",
                "--profile",
                "h",
                "--board",
                "qemu-virt-aia",
            ]))
            .is_err()
        );
    }

    #[test]
    fn parses_h_virt_profile_for_all_commands() {
        let h_virt = machine::board::qemu_virt_h_virt_profile();
        assert!(h_virt.contains(isa::Extension::H));
        assert!(h_virt.contains(isa::Extension::Smaia));
        assert!(h_virt.contains(isa::Extension::Ssaia));
        let board = BoardSpec::qemu_virt_h_virt();
        let board_1g = BoardSpec::qemu_virt_h_virt_1g();
        for (argv, want_board) in [
            (
                vec!["run", "guest.elf", "--profile", "h-virt"],
                board.clone(),
            ),
            (
                vec!["timing", "guest.elf", "--profile", "h-virt"],
                board.clone(),
            ),
            (
                vec!["debug", "gdb", "guest.elf", "--profile", "h-virt"],
                board.clone(),
            ),
            (
                vec![
                    "boot",
                    "linux",
                    "--bios",
                    "f",
                    "--kernel",
                    "k",
                    "--initrd",
                    "i",
                    "--profile",
                    "h-virt",
                ],
                board_1g.clone(),
            ),
        ] {
            let parsed = parse(&args(&argv)).unwrap();
            let got = match &parsed {
                Command::Run(a) => &a.board,
                Command::Timing(a) => &a.board,
                Command::Boot(a) => &a.board,
                Command::Debug(a) => &a.board,
                other => panic!("unexpected command: {other:?}"),
            };
            assert_eq!(got, &want_board, "--profile h-virt for {argv:?}");
            assert_eq!(got.default_profile, h_virt);
        }
        let Command::Run(run) = parse(&args(&[
            "run",
            "guest.elf",
            "--profile",
            "h-virt",
            "--harts",
            "2",
        ]))
        .unwrap() else {
            panic!("expected run");
        };
        assert_eq!(run.board.harts, 2);
        run.board.validate().unwrap();
        // h-virt requires Ssaia, so the non-AIA qemu-virt board and the plain H
        // profile with the h-virt board both fail closed at parse time.
        assert!(
            parse(&args(&[
                "run",
                "guest.elf",
                "--profile",
                "h",
                "--board",
                "qemu-virt-h-virt",
            ]))
            .is_err()
        );
        assert!(
            parse(&args(&[
                "run",
                "guest.elf",
                "--profile",
                "h-virt",
                "--board",
                "qemu-virt",
            ]))
            .is_err()
        );
    }

    #[test]
    fn help_and_version() {
        assert_eq!(parse(&args(&["--help"])).unwrap(), Command::Help);
        assert_eq!(parse(&args(&["--version"])).unwrap(), Command::Version);
        assert_eq!(parse(&args(&[])).unwrap(), Command::Help);
        assert_eq!(parse(&args(&["timing", "--help"])).unwrap(), Command::Help);
    }
}
