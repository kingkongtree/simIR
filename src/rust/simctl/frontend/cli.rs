// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed CLI parser. All argument handling is centralized here and unit-tested; main.rs only
//! dispatches. Later cycles add boot/inspect/debug groups without changing this shape.

use std::path::PathBuf;

use machine::board::BoardSpec;
use machine::boot::{LINUX_BOOTARGS, RUN_INIT_MARKER};
use machine::{AccelLeaves, Accuracy, LEAF_SPECS, Speed, leaf_by_name};

use super::workloads::{DEFAULT_MANIFEST, load_workload};
use crate::dump::{
    ALL_CATEGORIES, ALL_LAYERS, DumpArgs, DumpFilter, parse_categories, parse_layers,
};
use timing::{
    BranchResolution, CacheConfig, ContentionConfig, HazardConfig, MemoryHierarchyConfig,
    PipelineConfig, PrefetchConfig, PrefetchKind, QueueConfig, ReplacementPolicy, TimingConfig,
    TlbConfig,
};

pub(crate) const PKG_VERSION: &str = env!("CARGO_PKG_VERSION");
pub(crate) const PROFILE_NAME: &str = "rv64imafdc_zicsr_zifencei_zba_zbb_zbs";

/// Typed `--profile base|sstc|svadu|aia|hypervisor|hypervisor-aia|rvv|rvv-fp|rvv-fp-ame|crypto|unpriv|sv|cmo|debug|ame`: base is the frozen
/// profile, sstc adds Sstc/Zicntr/Zihpm (ADR 0015), svadu adds Svadu/ADUE (ADR 0017), aia
/// adds Smaia/Ssaia on top of svadu (ADR 0019), hypervisor adds the hypervisor extension H
/// on top of svadu (ADR 0020, non-AIA virt), hypervisor-aia adds H on top of aia
/// (ADR 0021, virt-hypervisor-aia), rvv adds Zve64x on top of svadu (ADR 0025), crypto
/// adds the scalar cryptography extensions Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh on top
/// of base (ADR 0047), unpriv adds Zbc/Zicond/Zihintpause/Zihintntl/Zimop/Zacas on top of
/// base, and sv adds Svpbmt/Svinval/Svade/Svvptc on top of base (ADR 0048).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProfileArg {
    Base,
    Sstc,
    Svadu,
    Aia,
    Hypervisor,
    HypervisorAia,
    Rvv,
    RvvFp,
    RvvFpAme,
    Crypto,
    Unpriv,
    Sv,
    Cmo,
    Debug,
    Ame,
}

fn parse_profile_value(value: &str) -> Result<ProfileArg, String> {
    match value {
        "base" => Ok(ProfileArg::Base),
        "sstc" => Ok(ProfileArg::Sstc),
        "svadu" => Ok(ProfileArg::Svadu),
        "aia" => Ok(ProfileArg::Aia),
        "hypervisor" => Ok(ProfileArg::Hypervisor),
        "hypervisor-aia" => Ok(ProfileArg::HypervisorAia),
        "rvv" => Ok(ProfileArg::Rvv),
        "rvv-fp" => Ok(ProfileArg::RvvFp),
        "rvv-fp-ame" => Ok(ProfileArg::RvvFpAme),
        "crypto" => Ok(ProfileArg::Crypto),
        "unpriv" => Ok(ProfileArg::Unpriv),
        "sv" => Ok(ProfileArg::Sv),
        "cmo" => Ok(ProfileArg::Cmo),
        "debug" => Ok(ProfileArg::Debug),
        "ame" => Ok(ProfileArg::Ame),
        other => Err(format!(
            "expected base, sstc, svadu, aia, hypervisor, hypervisor-aia, rvv, rvv-fp, rvv-fp-ame, crypto, unpriv, sv, cmo, debug or ame, got '{other}'"
        )),
    }
}

fn parse_profile(value: &str) -> Result<ProfileArg, String> {
    parse_profile_value(value).map_err(|error| format!("--profile: {error}"))
}

impl ProfileArg {
    pub(crate) fn name(self) -> &'static str {
        match self {
            ProfileArg::Base => "base",
            ProfileArg::Sstc => "sstc",
            ProfileArg::Svadu => "svadu",
            ProfileArg::Aia => "aia",
            ProfileArg::Hypervisor => "hypervisor",
            ProfileArg::HypervisorAia => "hypervisor-aia",
            ProfileArg::Rvv => "rvv",
            ProfileArg::RvvFp => "rvv-fp",
            ProfileArg::RvvFpAme => "rvv-fp-ame",
            ProfileArg::Crypto => "crypto",
            ProfileArg::Unpriv => "unpriv",
            ProfileArg::Sv => "sv",
            ProfileArg::Cmo => "cmo",
            ProfileArg::Debug => "debug",
            ProfileArg::Ame => "ame",
        }
    }

    pub(crate) fn profile(self) -> isa::Profile {
        match self {
            ProfileArg::Base => isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs(),
            ProfileArg::Sstc => {
                isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm()
            }
            ProfileArg::Svadu => {
                isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu()
            }
            ProfileArg::Aia => machine::board::aia_profile(),
            ProfileArg::Hypervisor => {
                isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_h()
            }
            ProfileArg::HypervisorAia => machine::board::hypervisor_aia_profile(),
            ProfileArg::Rvv => {
                isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x()
            }
            ProfileArg::RvvFp => {
                isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x_v(
                )
            }
            ProfileArg::Crypto => {
                isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbkb_zbkc_zbkx_zknd_zkne_zknh_zksed_zksh()
            }
            ProfileArg::Unpriv => {
                isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbc_zicond_zihintpause_zihintntl_zimop_zacas()
            }
            ProfileArg::Sv => {
                isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_svpbmt_svinval_svade_svvptc()
            }
            ProfileArg::Cmo => {
                isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zicbom_zicboz_zicbop()
            }
            ProfileArg::Debug => {
                isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sdtrig_sdext()
            }
            ProfileArg::Ame => isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_ame(),
            ProfileArg::RvvFpAme => {
                isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x_v_ame()
            }
        }
    }
}

/// Resolved acceleration choice: accuracy floor, speed word and enabled leaf mask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AccelArgs {
    pub accuracy: Accuracy,
    pub speed: Speed,
    pub leaves: AccelLeaves,
    /// stderr notices for leaf-driven speed raises / accuracy lowering.
    pub notices: Vec<String>,
}

impl Default for AccelArgs {
    fn default() -> Self {
        Self {
            accuracy: Accuracy::Timing,
            speed: Speed::Reference,
            leaves: AccelLeaves::NONE,
            notices: Vec::new(),
        }
    }
}

impl AccelArgs {
    pub fn leaves_text(&self) -> String {
        let names: Vec<&str> = LEAF_SPECS
            .iter()
            .filter(|spec| {
                spec.available && !spec.flag.is_empty() && self.leaves.contains(spec.flag)
            })
            .map(|spec| spec.name)
            .collect();
        if names.is_empty() {
            "none".to_string()
        } else {
            names.join(",")
        }
    }
}

/// Observation surface that constrains the accuracy floor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Surface {
    State,
    Events,
    Timing,
}

impl Surface {
    fn name(self) -> &'static str {
        match self {
            Surface::State => "state",
            Surface::Events => "events",
            Surface::Timing => "timing",
        }
    }

    fn required(self) -> Accuracy {
        match self {
            Surface::State => Accuracy::State,
            Surface::Events => Accuracy::Events,
            Surface::Timing => Accuracy::Timing,
        }
    }
}

fn max_accuracy_for_speed(speed: Speed) -> Accuracy {
    match speed {
        Speed::Reference | Speed::Semantic => Accuracy::Timing,
        Speed::Relaxed | Speed::Native => Accuracy::State,
    }
}

fn check_accuracy_speed(accuracy: Accuracy, speed: Speed) -> Result<(), String> {
    if matches!(speed, Speed::Relaxed | Speed::Native) && accuracy > Accuracy::State {
        let cadence = if speed == Speed::Relaxed {
            "relaxed"
        } else {
            "native"
        };
        return Err(format!(
            "accuracy '{}' is incompatible with speed '{}': {cadence} cadence is state-only (use reference or semantic)",
            accuracy.name(),
            speed.name()
        ));
    }
    Ok(())
}

fn parse_accuracy(value: &str) -> Result<Accuracy, String> {
    match value {
        "timing" => Ok(Accuracy::Timing),
        "events" => Ok(Accuracy::Events),
        "state" => Ok(Accuracy::State),
        other => Err(format!(
            "--accuracy: expected timing|events|state, got '{other}'"
        )),
    }
}

fn parse_speed(value: &str) -> Result<Speed, String> {
    match value {
        "reference" => Ok(Speed::Reference),
        "semantic" => Ok(Speed::Semantic),
        "relaxed" => Ok(Speed::Relaxed),
        "native" => Ok(Speed::Native),
        other => Err(format!(
            "--speed: expected reference|semantic|relaxed|native, got '{other}'"
        )),
    }
}

#[derive(Debug, Default)]
struct AccelParser {
    accuracy: Option<Accuracy>,
    speed: Option<Speed>,
    accel: Vec<&'static machine::LeafSpec>,
    no_accel: Vec<&'static machine::LeafSpec>,
}

impl AccelParser {
    fn set_accuracy(&mut self, value: &str) -> Result<(), String> {
        if self.accuracy.is_some() {
            return Err("--accuracy may only be given once".into());
        }
        self.accuracy = Some(parse_accuracy(value)?);
        Ok(())
    }

    fn set_speed(&mut self, value: &str) -> Result<(), String> {
        if self.speed.is_some() {
            return Err("--speed may only be given once".into());
        }
        self.speed = Some(parse_speed(value)?);
        Ok(())
    }

    fn lookup_leaf(option: &str, name: &str) -> Result<&'static machine::LeafSpec, String> {
        let spec = leaf_by_name(name)
            .ok_or_else(|| format!("{option}: unknown leaf '{name}' (see --accel-list)"))?;
        if !spec.available {
            return Err(format!(
                "{option}: leaf '{}' is unavailable: {}",
                spec.name, spec.detail
            ));
        }
        Ok(spec)
    }

    fn add_accel(&mut self, name: &str) -> Result<(), String> {
        let spec = Self::lookup_leaf("--accel", name)?;
        self.accel.push(spec);
        Ok(())
    }

    fn add_no_accel(&mut self, name: &str) -> Result<(), String> {
        let spec = Self::lookup_leaf("--no-accel", name)?;
        self.no_accel.push(spec);
        Ok(())
    }

    fn resolve(self, surface: Surface) -> Result<AccelArgs, String> {
        let (mut accuracy, mut speed) = match (self.accuracy, self.speed) {
            (None, None) => (Accuracy::Timing, Speed::Reference),
            (Some(accuracy), None) => (
                accuracy,
                match accuracy {
                    Accuracy::Timing | Accuracy::Events => Speed::Semantic,
                    Accuracy::State => Speed::Relaxed,
                },
            ),
            (None, Some(speed)) => {
                let accuracy = match speed {
                    Speed::Reference | Speed::Semantic => Accuracy::Timing,
                    Speed::Relaxed | Speed::Native => Accuracy::State,
                };
                (accuracy, speed)
            }
            (Some(accuracy), Some(speed)) => (accuracy, speed),
        };
        check_accuracy_speed(accuracy, speed)?;
        let mut leaves = AccelLeaves::for_speed(speed);
        for spec in &self.no_accel {
            leaves = leaves.without(spec.flag);
        }
        let mut notices = Vec::new();
        for spec in &self.accel {
            leaves = leaves.union(spec.flag);
            if spec.min_speed > speed {
                let old_speed = speed;
                speed = spec.min_speed;
                let max_accuracy = max_accuracy_for_speed(speed);
                if accuracy > max_accuracy {
                    let old_accuracy = accuracy;
                    accuracy = max_accuracy;
                    notices.push(format!(
                        "simir: --accel {} raises speed {} -> {} (accuracy {} -> {})",
                        spec.name,
                        old_speed.name(),
                        speed.name(),
                        old_accuracy.name(),
                        accuracy.name()
                    ));
                } else {
                    notices.push(format!(
                        "simir: --accel {} raises speed {} -> {}",
                        spec.name,
                        old_speed.name(),
                        speed.name()
                    ));
                }
            }
        }
        check_accuracy_speed(accuracy, speed)?;
        if accuracy < surface.required() {
            return Err(format!(
                "{} surface requires accuracy '{}', got '{}' (speed '{}')",
                surface.name(),
                surface.required().name(),
                accuracy.name(),
                speed.name()
            ));
        }
        Ok(AccelArgs {
            accuracy,
            speed,
            leaves,
            notices,
        })
    }
}

#[derive(Debug, Default)]
struct DumpParser {
    path: Option<PathBuf>,
    layers: Option<u8>,
    categories: Option<u16>,
    from: Option<u64>,
    to: Option<u64>,
    sample: Option<u64>,
}

impl DumpParser {
    fn set_path(&mut self, value: &str) -> Result<(), String> {
        if self.path.is_some() {
            return Err("--dump may only be given once".into());
        }
        self.path = Some(PathBuf::from(value));
        Ok(())
    }

    fn set_layers(&mut self, value: &str) -> Result<(), String> {
        if self.layers.is_some() {
            return Err("--dump-layer may only be given once".into());
        }
        self.layers = Some(parse_layers(value)?);
        Ok(())
    }

    fn set_categories(&mut self, value: &str) -> Result<(), String> {
        if self.categories.is_some() {
            return Err("--dump-category may only be given once".into());
        }
        self.categories = Some(parse_categories(value)?);
        Ok(())
    }

    fn set_from(&mut self, value: &str) -> Result<(), String> {
        if self.from.is_some() {
            return Err("--dump-from may only be given once".into());
        }
        self.from = Some(parse_u64(value, "--dump-from")?);
        Ok(())
    }

    fn set_to(&mut self, value: &str) -> Result<(), String> {
        if self.to.is_some() {
            return Err("--dump-to may only be given once".into());
        }
        self.to = Some(parse_u64(value, "--dump-to")?);
        Ok(())
    }

    fn set_sample(&mut self, value: &str) -> Result<(), String> {
        if self.sample.is_some() {
            return Err("--dump-sample may only be given once".into());
        }
        let sample = parse_u64(value, "--dump-sample")?;
        if sample == 0 {
            return Err("--dump-sample must be > 0".into());
        }
        self.sample = Some(sample);
        Ok(())
    }

    fn finish(self) -> Result<Option<DumpArgs>, String> {
        let Some(path) = self.path else {
            if self.layers.is_some()
                || self.categories.is_some()
                || self.from.is_some()
                || self.to.is_some()
                || self.sample.is_some()
            {
                return Err(
                    "--dump-layer/--dump-category/--dump-from/--dump-to/--dump-sample require --dump FILE"
                        .into(),
                );
            }
            return Ok(None);
        };
        if let (Some(from), Some(to)) = (self.from, self.to)
            && from > to
        {
            return Err(format!("--dump-from {from} exceeds --dump-to {to}"));
        }
        Ok(Some(DumpArgs {
            path,
            filter: DumpFilter {
                layers: self.layers.unwrap_or(ALL_LAYERS),
                categories: self.categories.unwrap_or(ALL_CATEGORIES),
                from: self.from,
                to: self.to,
                sample: self.sample.unwrap_or(1),
            },
        }))
    }
}

fn accel_config_entries(accel: &AccelArgs, surface: Surface) -> Vec<(&'static str, String)> {
    vec![
        ("accuracy", accel.accuracy.name().to_string()),
        ("speed", accel.speed.name().to_string()),
        ("leaves", accel.leaves_text()),
        ("surfaces", surface.name().to_string()),
    ]
}

/// Human-readable leaf registry for `--accel-list`.
pub(crate) fn accel_list_text() -> String {
    let mut out = String::from("Acceleration leaves:\n");
    for spec in LEAF_SPECS {
        out.push_str(&format!(
            "  {:<24} min_speed={:<9} available={:<3} {}\n",
            spec.name,
            spec.min_speed.name(),
            if spec.available { "yes" } else { "no" },
            spec.detail
        ));
    }
    out
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Run(RunArgs),
    Timing(Box<TimingArgs>),
    Boot(BootArgs),
    Inspect(InspectArgs),
    Ckpt(CkptArgs),
    Debug(DebugArgs),
    Doctor,
    /// Resolved key=value settings printed by the global `--print-config` flag.
    PrintConfig(Vec<(&'static str, String)>),
    Version,
    Help,
}

/// Flat `key=value` config file values (global `--config FILE`). Every field is optional;
/// CLI flags override config values, which override built-in defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Config {
    pub board: Option<BoardSpec>,
    pub profile: Option<ProfileArg>,
    pub harts: Option<u32>,
    pub max_steps: Option<u64>,
    pub stop_marker: Option<String>,
    pub append: Option<String>,
}

/// Global flags accepted before the subcommand: `--config FILE`, `--print-config`, and
/// `--accel-list`.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct GlobalArgs {
    pub config: Option<PathBuf>,
    pub print_config: bool,
    pub accel_list: bool,
}

/// Split leading global flags from the subcommand arguments. Global flags are only
/// recognized before the subcommand; anything after belongs to the subcommand parser.
pub(crate) fn split_globals(args: &[String]) -> Result<(GlobalArgs, Vec<String>), String> {
    let mut globals = GlobalArgs::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--config" => {
                if globals.config.is_some() {
                    return Err("--config may only be given once".into());
                }
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| "--config: missing <file>".to_string())?;
                globals.config = Some(PathBuf::from(value));
                i += 2;
            }
            "--print-config" => {
                if globals.print_config {
                    return Err("--print-config may only be given once".into());
                }
                globals.print_config = true;
                i += 1;
            }
            "--accel-list" => {
                if globals.accel_list {
                    return Err("--accel-list may only be given once".into());
                }
                globals.accel_list = true;
                i += 1;
            }
            _ => break,
        }
    }
    Ok((globals, args[i..].to_vec()))
}

fn config_entries(config: &Config) -> Vec<(&'static str, String)> {
    let mut entries = Vec::new();
    if let Some(board) = &config.board {
        entries.push(("board", board.name.to_string()));
    }
    if let Some(profile) = config.profile {
        entries.push(("profile", profile.name().to_string()));
    }
    if let Some(harts) = config.harts {
        entries.push(("harts", harts.to_string()));
    }
    if let Some(max_steps) = config.max_steps {
        entries.push(("max_steps", max_steps.to_string()));
    }
    if let Some(stop_marker) = &config.stop_marker {
        entries.push(("stop_marker", stop_marker.clone()));
    }
    if let Some(append) = &config.append {
        entries.push(("append", append.clone()));
    }
    entries
}

/// Parse a flat `key=value` config file. Blank lines and full-line `#` comments are
/// ignored; inline comments are not supported. Unknown, duplicate or empty fields fail
/// closed with the 1-based line number.
pub(crate) fn parse_config(text: &str) -> Result<Config, String> {
    let mut config = Config::default();
    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            return Err(format!("config line {line}: expected key=value"));
        };
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() {
            return Err(format!("config line {line}: empty key"));
        }
        if value.is_empty() {
            return Err(format!("config line {line}: empty value for '{key}'"));
        }
        match key {
            "board" => {
                if config.board.is_some() {
                    return Err(format!("config line {line}: duplicate key 'board'"));
                }
                let board = BoardSpec::by_name(value)
                    .ok_or_else(|| format!("config line {line}: board: unknown board '{value}'"))?;
                config.board = Some(board);
            }
            "profile" => {
                if config.profile.is_some() {
                    return Err(format!("config line {line}: duplicate key 'profile'"));
                }
                let profile = parse_profile_value(value)
                    .map_err(|error| format!("config line {line}: profile: {error}"))?;
                config.profile = Some(profile);
            }
            "harts" => {
                if config.harts.is_some() {
                    return Err(format!("config line {line}: duplicate key 'harts'"));
                }
                let harts = value
                    .parse::<u32>()
                    .map_err(|_| format!("config line {line}: harts: bad number: {value}"))?;
                if !(1..=machine::MAX_HARTS).contains(&harts) {
                    return Err(format!(
                        "config line {line}: harts: must be in 1..={} (got {harts})",
                        machine::MAX_HARTS
                    ));
                }
                config.harts = Some(harts);
            }
            "max_steps" => {
                if config.max_steps.is_some() {
                    return Err(format!("config line {line}: duplicate key 'max_steps'"));
                }
                let max_steps = value
                    .parse::<u64>()
                    .map_err(|_| format!("config line {line}: max_steps: bad number: {value}"))?;
                if max_steps == 0 {
                    return Err(format!("config line {line}: max_steps: must be > 0"));
                }
                config.max_steps = Some(max_steps);
            }
            "stop_marker" => {
                if config.stop_marker.is_some() {
                    return Err(format!("config line {line}: duplicate key 'stop_marker'"));
                }
                config.stop_marker = Some(value.to_string());
            }
            "append" => {
                if config.append.is_some() {
                    return Err(format!("config line {line}: duplicate key 'append'"));
                }
                config.append = Some(value.to_string());
            }
            other => {
                return Err(format!(
                    "config line {line}: unknown key '{other}' (known: board, profile, harts, \
                     max_steps, stop_marker, append)"
                ));
            }
        }
    }
    Ok(config)
}

/// Linux boot command: external firmware/kernel/initrd, generated DTB.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct BootArgs {
    pub bios: PathBuf,
    pub kernel: PathBuf,
    /// Initrd asset; `None` means a workload entry booted with an empty initramfs
    /// (`initrd = none`, disk root via virtio-blk).
    pub initrd: Option<PathBuf>,
    /// Resolved workload manifest entry name (`--workload NAME`).
    pub workload: Option<String>,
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
    /// Cold backend bindings (canonical-blk disk images on `virt-full`).
    pub backends: Vec<BackendArgBinding>,
    /// Optional streaming IR/dialect/event dump log.
    pub dump: Option<DumpArgs>,
    /// Resolved acceleration choice (accuracy, speed, leaves).
    pub accel: AccelArgs,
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
    /// Optional streaming IR/dialect/event dump log.
    pub dump: Option<DumpArgs>,
    /// Optional serial stop marker: stop successfully once it appears on the console.
    pub stop_marker: Option<String>,
    /// Resolved acceleration choice (accuracy, speed, leaves).
    pub accel: AccelArgs,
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
    /// Resolved acceleration choice (accuracy, speed, leaves).
    pub accel: AccelArgs,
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
    /// Optional streaming IR/dialect/event dump log.
    pub dump: Option<DumpArgs>,
    /// Resolved acceleration choice (accuracy, speed, leaves).
    pub accel: AccelArgs,
}

#[cfg(test)]
pub(crate) fn parse(args: &[String]) -> Result<Command, String> {
    parse_with_config(args, &Config::default(), false)
}

/// Parse subcommand arguments with config-file defaults, optionally returning the resolved
/// `--print-config` entries instead of the executable command.
pub(crate) fn parse_with_config(
    args: &[String],
    config: &Config,
    print_config: bool,
) -> Result<Command, String> {
    let Some(first) = args.first() else {
        if print_config {
            return Ok(Command::PrintConfig(config_entries(config)));
        }
        return Ok(Command::Help);
    };
    match first.as_str() {
        "--help" => {
            if print_config {
                return Err("--print-config cannot be combined with help".into());
            }
            Ok(Command::Help)
        }
        "--version" => {
            if print_config {
                return Err("--print-config cannot be combined with --version".into());
            }
            Ok(Command::Version)
        }
        "run" => parse_run(&args[1..], config, print_config),
        "timing" => parse_timing(&args[1..], config, print_config),
        "boot" => parse_boot(&args[1..], config, print_config),
        "debug" => parse_debug(&args[1..], config, print_config),
        "doctor" => {
            if print_config {
                return Err("--print-config does not apply to doctor".into());
            }
            parse_doctor(&args[1..])
        }
        "inspect" => {
            if print_config {
                return Err("--print-config does not apply to inspect".into());
            }
            parse_inspect(&args[1..])
        }
        "ckpt" => {
            if print_config {
                return Err("--print-config does not apply to ckpt".into());
            }
            parse_ckpt(&args[1..])
        }
        other => Err(format!("unknown command: {other} (try --help)")),
    }
}

fn sub_help(print_config: bool) -> Result<Command, String> {
    if print_config {
        Err("--print-config cannot be combined with help".into())
    } else {
        Ok(Command::Help)
    }
}

fn parse_doctor(args: &[String]) -> Result<Command, String> {
    match args.first().map(String::as_str) {
        None => Ok(Command::Doctor),
        Some("--help") => Ok(Command::Help),
        Some(other) => Err(format!("unknown option for doctor: {other}")),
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
        [mode, ..] if mode == "--help" => Ok(Command::Help),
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
        [mode, ..] if mode == "--help" => Ok(Command::Help),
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

fn parse_debug(args: &[String], config: &Config, print_config: bool) -> Result<Command, String> {
    let Some(mode) = args.first() else {
        return Err("debug: missing mode (expected: gdb <elf>)".into());
    };
    match mode.as_str() {
        "--help" => return sub_help(print_config),
        "gdb" => {}
        other => {
            return Err(format!("debug: unknown mode '{other}' (expected: gdb)"));
        }
    }
    let mut elf: Option<PathBuf> = None;
    let mut board = config.board.clone().unwrap_or_else(BoardSpec::virt);
    let mut board_set = false;
    let mut harts_cli: Option<u32> = None;
    let mut port: u16 = 1234;
    let mut profile = config.profile.unwrap_or(ProfileArg::Base);
    let mut accel = AccelParser::default();
    let mut symbols: Vec<PathBuf> = Vec::new();
    let mut checkpoint_in: Option<PathBuf> = None;
    let mut checkpoint_out: Option<PathBuf> = None;
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        if a == "--help" {
            return sub_help(print_config);
        }
        match a.as_str() {
            "--board" => {
                board = parse_board(&next_value(args, &mut i, "--board")?)?;
                board_set = true;
            }
            "--harts" => harts_cli = Some(parse_harts(&next_value(args, &mut i, "--harts")?)?),
            "--profile" => profile = parse_profile(&next_value(args, &mut i, "--profile")?)?,
            "--accuracy" => {
                let value = next_value(args, &mut i, "--accuracy")?;
                accel.set_accuracy(&value)?;
            }
            "--speed" => {
                let value = next_value(args, &mut i, "--speed")?;
                accel.set_speed(&value)?;
            }
            "--accel" => {
                let value = next_value(args, &mut i, "--accel")?;
                accel.add_accel(&value)?;
            }
            "--no-accel" => {
                let value = next_value(args, &mut i, "--no-accel")?;
                accel.add_no_accel(&value)?;
            }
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
    if !board_set && config.board.is_none() {
        match profile {
            ProfileArg::Aia => board = BoardSpec::virt_aia(),
            ProfileArg::HypervisorAia => board = BoardSpec::virt_hypervisor_aia(),
            _ => {}
        }
    }
    if let Some(harts) = harts_cli.or(config.harts) {
        board = board.with_harts(harts);
    }
    board.default_profile = profile.profile();
    board.validate().map_err(|error| error.to_string())?;
    let accel = accel.resolve(Surface::State)?;
    if print_config {
        let mut entries = vec![
            ("board", board.name.to_string()),
            ("profile", profile.name().to_string()),
            ("harts", board.harts.to_string()),
        ];
        entries.extend(accel_config_entries(&accel, Surface::State));
        return Ok(Command::PrintConfig(entries));
    }
    Ok(Command::Debug(DebugArgs {
        elf,
        board,
        port,
        symbols,
        checkpoint_in,
        checkpoint_out,
        accel,
    }))
}

fn parse_run(args: &[String], config: &Config, print_config: bool) -> Result<Command, String> {
    let mut elf: Option<PathBuf> = None;
    let mut max_steps = config.max_steps.unwrap_or(1_000_000u64);
    let mut board = config.board.clone().unwrap_or_else(BoardSpec::virt);
    let mut board_set = false;
    let mut harts_cli: Option<u32> = None;
    let mut dtb: Option<PathBuf> = None;
    let mut backends: Vec<BackendArgBinding> = Vec::new();
    let mut serial_in: Option<PathBuf> = None;
    let mut stop_marker: Option<String> = None;
    let mut checkpoint_in: Option<PathBuf> = None;
    let mut checkpoint_out: Option<PathBuf> = None;
    let mut checkpoint_at: Option<u64> = None;
    let mut profile = config.profile.unwrap_or(ProfileArg::Base);
    let mut accel = AccelParser::default();
    let mut rvfi_out: Option<PathBuf> = None;
    let mut events_out: Option<PathBuf> = None;
    let mut dump = DumpParser::default();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--help" {
            return sub_help(print_config);
        }
        if a == "--profile" {
            let value = next_value(args, &mut i, "--profile")?;
            profile = parse_profile(&value)?;
            continue;
        }
        if a == "--accuracy" {
            let value = next_value(args, &mut i, "--accuracy")?;
            accel.set_accuracy(&value)?;
            continue;
        }
        if a == "--speed" {
            let value = next_value(args, &mut i, "--speed")?;
            accel.set_speed(&value)?;
            continue;
        }
        if a == "--accel" {
            let value = next_value(args, &mut i, "--accel")?;
            accel.add_accel(&value)?;
            continue;
        }
        if a == "--no-accel" {
            let value = next_value(args, &mut i, "--no-accel")?;
            accel.add_no_accel(&value)?;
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
            harts_cli = Some(parse_harts(&value)?);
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
        if a == "--stop-marker" {
            let value = next_value(args, &mut i, "--stop-marker")?;
            if value.is_empty() {
                return Err("--stop-marker must not be empty".into());
            }
            stop_marker = Some(value);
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
        if a == "--dump" {
            let value = next_value(args, &mut i, "--dump")?;
            dump.set_path(&value)?;
            continue;
        }
        if a == "--dump-layer" {
            let value = next_value(args, &mut i, "--dump-layer")?;
            dump.set_layers(&value)?;
            continue;
        }
        if a == "--dump-category" {
            let value = next_value(args, &mut i, "--dump-category")?;
            dump.set_categories(&value)?;
            continue;
        }
        if a == "--dump-from" {
            let value = next_value(args, &mut i, "--dump-from")?;
            dump.set_from(&value)?;
            continue;
        }
        if a == "--dump-to" {
            let value = next_value(args, &mut i, "--dump-to")?;
            dump.set_to(&value)?;
            continue;
        }
        if a == "--dump-sample" {
            let value = next_value(args, &mut i, "--dump-sample")?;
            dump.set_sample(&value)?;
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
    if dtb.is_some() && (board_set || harts_cli.is_some()) {
        return Err("--dtb cannot be combined with --board or --harts".into());
    }
    if print_config && dtb.is_some() {
        return Err(
            "--print-config cannot be combined with --dtb (board/harts come from the DTB)".into(),
        );
    }
    if !board_set && config.board.is_none() {
        match profile {
            ProfileArg::Aia => board = BoardSpec::virt_aia(),
            ProfileArg::HypervisorAia => board = BoardSpec::virt_hypervisor_aia(),
            _ => {}
        }
    }
    if let Some(harts) = harts_cli.or(config.harts) {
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
    let dump = dump.finish()?;
    let surface = if rvfi_out.is_some() || events_out.is_some() || dump.is_some() {
        Surface::Events
    } else {
        Surface::State
    };
    let accel = accel.resolve(surface)?;
    if print_config {
        let mut entries = vec![
            ("board", board.name.to_string()),
            ("profile", profile.name().to_string()),
            ("harts", board.harts.to_string()),
            ("max_steps", max_steps.to_string()),
        ];
        if let Some(marker) = &stop_marker {
            entries.push(("stop_marker", marker.clone()));
        }
        entries.extend(accel_config_entries(&accel, surface));
        return Ok(Command::PrintConfig(entries));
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
        dump,
        stop_marker,
        accel,
    }))
}

fn parse_prefetch_kind(value: &str, flag: &str) -> Result<PrefetchKind, String> {
    match value {
        "none" => Ok(PrefetchKind::None),
        "next-line" => Ok(PrefetchKind::NextLine),
        "stride" => Ok(PrefetchKind::Stride),
        other => Err(format!(
            "{flag}: expected none|next-line|stride, got {other}"
        )),
    }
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
    if ways == 0 {
        return Err(format!("--{name}-ways: must be > 0"));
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

macro_rules! push_level_diff {
    ($name:literal, $cfg:expr, $def:expr, $entries:expr) => {{
        let cfg: &CacheConfig = $cfg;
        let def: &CacheConfig = $def;
        let entries: &mut Vec<(&'static str, String)> = $entries;
        if cfg.sets != def.sets {
            entries.push((concat!($name, "_sets"), cfg.sets.to_string()));
        }
        if cfg.ways != def.ways {
            entries.push((concat!($name, "_ways"), cfg.ways.to_string()));
        }
        if cfg.line_bytes != def.line_bytes {
            entries.push((concat!($name, "_line_bytes"), cfg.line_bytes.to_string()));
        }
        if cfg.tag_latency != def.tag_latency {
            entries.push((concat!($name, "_tag_latency"), cfg.tag_latency.to_string()));
        }
        if cfg.data_latency != def.data_latency {
            entries.push((
                concat!($name, "_data_latency"),
                cfg.data_latency.to_string(),
            ));
        }
        if cfg.response_latency != def.response_latency {
            entries.push((
                concat!($name, "_response_latency"),
                cfg.response_latency.to_string(),
            ));
        }
        if cfg.sequential_access != def.sequential_access {
            entries.push((
                concat!($name, "_sequential"),
                cfg.sequential_access.to_string(),
            ));
        }
        if cfg.mshrs != def.mshrs {
            entries.push((concat!($name, "_mshrs"), cfg.mshrs.to_string()));
        }
        if cfg.mshrs > 0 && cfg.tgts_per_mshr != def.tgts_per_mshr {
            entries.push((
                concat!($name, "_mshr_targets"),
                cfg.tgts_per_mshr.to_string(),
            ));
        }
        if cfg.replacement != def.replacement {
            entries.push((
                concat!($name, "_replacement"),
                cfg.replacement.name().to_string(),
            ));
        }
        if cfg.prefetch.kind != def.prefetch.kind {
            entries.push((
                concat!($name, "_prefetch"),
                cfg.prefetch.kind.name().to_string(),
            ));
        }
        if cfg.prefetch.degree != def.prefetch.degree {
            entries.push((
                concat!($name, "_prefetch_degree"),
                cfg.prefetch.degree.to_string(),
            ));
        }
        if cfg.prefetch.distance != def.prefetch.distance {
            entries.push((
                concat!($name, "_prefetch_distance"),
                cfg.prefetch.distance.to_string(),
            ));
        }
        if cfg.prefetch.page_bytes != def.prefetch.page_bytes {
            entries.push((
                concat!($name, "_prefetch_page_bytes"),
                cfg.prefetch.page_bytes.to_string(),
            ));
        }
        if cfg.prefetch.on_miss != def.prefetch.on_miss {
            entries.push((
                concat!($name, "_prefetch_on_miss"),
                cfg.prefetch.on_miss.to_string(),
            ));
        }
        if cfg.prefetch.on_inst != def.prefetch.on_inst {
            entries.push((
                concat!($name, "_prefetch_on_inst"),
                cfg.prefetch.on_inst.to_string(),
            ));
        }
        if cfg.prefetch.on_read != def.prefetch.on_read {
            entries.push((
                concat!($name, "_prefetch_on_read"),
                cfg.prefetch.on_read.to_string(),
            ));
        }
        if cfg.prefetch.on_write != def.prefetch.on_write {
            entries.push((
                concat!($name, "_prefetch_on_write"),
                cfg.prefetch.on_write.to_string(),
            ));
        }
        if cfg.prefetch.on_data != def.prefetch.on_data {
            entries.push((
                concat!($name, "_prefetch_on_data"),
                cfg.prefetch.on_data.to_string(),
            ));
        }
    }};
}

/// Resolved cache-extension entries for a named timing profile: every level field that
/// differs from the default hierarchy is reported with its resolved value.
fn resolved_profile_cache_entries(memory: &MemoryHierarchyConfig) -> Vec<(&'static str, String)> {
    let defaults = MemoryHierarchyConfig::default();
    let mut entries: Vec<(&'static str, String)> = Vec::new();
    if !memory.l1d.write_allocate {
        entries.push(("write_allocate", "false".to_string()));
    }
    let writeback_clean = memory.l1i.writeback_clean
        || memory.l1d.writeback_clean
        || memory
            .l2
            .as_ref()
            .is_some_and(|level| level.writeback_clean)
        || memory
            .l3
            .as_ref()
            .is_some_and(|level| level.writeback_clean);
    if writeback_clean {
        entries.push(("writeback_clean", "true".to_string()));
    }
    if memory.memory_channels != defaults.memory_channels {
        entries.push(("memory_channels", memory.memory_channels.to_string()));
    }
    if memory.memory_bus_bytes != defaults.memory_bus_bytes {
        entries.push(("memory_bus_bytes", memory.memory_bus_bytes.to_string()));
    }
    if memory.l1i != memory.l1d {
        push_level_diff!("l1i", &memory.l1i, &defaults.l1i, &mut entries);
        push_level_diff!("l1d", &memory.l1d, &defaults.l1d, &mut entries);
    } else {
        push_level_diff!("l1", &memory.l1d, &defaults.l1d, &mut entries);
    }
    match (&memory.l2, &defaults.l2) {
        (Some(cfg), Some(def)) => push_level_diff!("l2", cfg, def, &mut entries),
        (None, _) => entries.push(("l2_kib", "0".to_string())),
        _ => {}
    }
    match (&memory.l3, &defaults.l3) {
        (Some(cfg), Some(def)) => push_level_diff!("l3", cfg, def, &mut entries),
        (None, _) => entries.push(("l3_kib", "0".to_string())),
        _ => {}
    }
    entries
}

fn parse_timing(args: &[String], config: &Config, print_config: bool) -> Result<Command, String> {
    let mut elf: Option<PathBuf> = None;
    let mut max_steps = config.max_steps.unwrap_or(1_000_000u64);
    let mut forwarding = true;
    let mut branch_resolution = BranchResolution::Ex;
    let mut board = config.board.clone().unwrap_or_else(BoardSpec::virt);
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
    let mut profile = config.profile.unwrap_or(ProfileArg::Base);
    let mut accel = AccelParser::default();
    let mut events_out: Option<PathBuf> = None;
    let mut dump = DumpParser::default();
    let mut queue_enabled = false;
    let mut queue_knob: Option<&'static str> = None;
    let mut cq_depth: Option<u32> = None;
    let mut uq_depth: Option<u32> = None;
    let mut rs_depth: Option<u32> = None;
    let mut rob_depth: Option<u32> = None;
    let mut issue_width: Option<u32> = None;
    let mut scoreboard = true;
    let mut memory_hook: Option<u32> = None;
    let mut store_buffer: Option<u32> = None;
    let mut store_forwarding = false;
    let mut memory_ports: Option<u32> = None;
    let mut tlb_enabled = false;
    let mut tlb_knob: Option<&'static str> = None;
    let mut tlb_entries: Option<u32> = None;
    let mut tlb_page_bytes: Option<u32> = None;
    let mut tlb_walk_latency: Option<u32> = None;
    let mut multihart: Option<u32> = None;
    let mut shared_ports: Option<u32> = None;
    let mut l1_sequential = false;
    let mut l2_sequential = false;
    let mut l3_sequential = false;
    let mut l1_response: Option<u32> = None;
    let mut l2_response: Option<u32> = None;
    let mut l3_response: Option<u32> = None;
    let mut l1_tag: Option<u32> = None;
    let mut l1_data: Option<u32> = None;
    let mut l2_tag: Option<u32> = None;
    let mut l2_data: Option<u32> = None;
    let mut l3_tag: Option<u32> = None;
    let mut l3_data: Option<u32> = None;
    let mut l1_ways: Option<u32> = None;
    let mut l2_ways: Option<u32> = None;
    let mut l3_ways: Option<u32> = None;
    let mut l1_prefetch: Option<PrefetchKind> = None;
    let mut l2_prefetch: Option<PrefetchKind> = None;
    let mut l3_prefetch: Option<PrefetchKind> = None;
    let mut prefetch_knob: Option<&'static str> = None;
    let mut prefetch_degree: Option<u32> = None;
    let mut prefetch_distance: Option<u32> = None;
    let mut prefetch_page_bytes: Option<u32> = None;
    let mut prefetch_on_miss = false;
    let mut prefetch_on_inst = true;
    let mut replacement: Option<ReplacementPolicy> = None;
    let mut write_allocate = true;
    let mut writeback_clean = false;
    let mut l1_mshrs: Option<u32> = None;
    let mut l2_mshrs: Option<u32> = None;
    let mut l3_mshrs: Option<u32> = None;
    let mut l1_targets: Option<u32> = None;
    let mut l2_targets: Option<u32> = None;
    let mut l3_targets: Option<u32> = None;
    let mut mshr_targets: Option<u32> = None;
    let mut mshr_knob: Option<&'static str> = None;
    let mut memory_channels: Option<u32> = None;
    let mut memory_bus_bytes: Option<u32> = None;
    let mut timing_profile: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "--help" => return sub_help(print_config),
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
            "--accuracy" => {
                let value = next_value(args, &mut i, "--accuracy")?;
                accel.set_accuracy(&value)?;
            }
            "--speed" => {
                let value = next_value(args, &mut i, "--speed")?;
                accel.set_speed(&value)?;
            }
            "--accel" => {
                let value = next_value(args, &mut i, "--accel")?;
                accel.add_accel(&value)?;
            }
            "--no-accel" => {
                let value = next_value(args, &mut i, "--no-accel")?;
                accel.add_no_accel(&value)?;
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
            "--queue" => {
                queue_enabled = true;
                i += 1;
            }
            "--cq-depth" => {
                let value = next_value(args, &mut i, "--cq-depth")?;
                cq_depth = Some(parse_u32(&value, "--cq-depth")?);
                queue_knob.get_or_insert("--cq-depth");
            }
            "--uq-depth" => {
                let value = next_value(args, &mut i, "--uq-depth")?;
                uq_depth = Some(parse_u32(&value, "--uq-depth")?);
                queue_knob.get_or_insert("--uq-depth");
            }
            "--rs-depth" => {
                let value = next_value(args, &mut i, "--rs-depth")?;
                rs_depth = Some(parse_u32(&value, "--rs-depth")?);
                queue_knob.get_or_insert("--rs-depth");
            }
            "--rob-depth" => {
                let value = next_value(args, &mut i, "--rob-depth")?;
                rob_depth = Some(parse_u32(&value, "--rob-depth")?);
                queue_knob.get_or_insert("--rob-depth");
            }
            "--issue-width" => {
                let value = next_value(args, &mut i, "--issue-width")?;
                issue_width = Some(parse_u32(&value, "--issue-width")?);
                queue_knob.get_or_insert("--issue-width");
            }
            "--no-scoreboard" => {
                scoreboard = false;
                queue_knob.get_or_insert("--no-scoreboard");
                i += 1;
            }
            "--memory-hook" => {
                let value = next_value(args, &mut i, "--memory-hook")?;
                memory_hook = Some(parse_u32(&value, "--memory-hook")?);
                queue_knob.get_or_insert("--memory-hook");
            }
            "--store-buffer" => {
                let value = next_value(args, &mut i, "--store-buffer")?;
                store_buffer = Some(parse_u32(&value, "--store-buffer")?);
            }
            "--store-forwarding" => {
                store_forwarding = true;
                i += 1;
            }
            "--memory-ports" => {
                let value = next_value(args, &mut i, "--memory-ports")?;
                memory_ports = Some(parse_u32(&value, "--memory-ports")?);
            }
            "--tlb" => {
                tlb_enabled = true;
                i += 1;
            }
            "--tlb-entries" => {
                let value = next_value(args, &mut i, "--tlb-entries")?;
                tlb_entries = Some(parse_u32(&value, "--tlb-entries")?);
                tlb_knob.get_or_insert("--tlb-entries");
            }
            "--tlb-page-bytes" => {
                let value = next_value(args, &mut i, "--tlb-page-bytes")?;
                tlb_page_bytes = Some(parse_u32(&value, "--tlb-page-bytes")?);
                tlb_knob.get_or_insert("--tlb-page-bytes");
            }
            "--tlb-walk-latency" => {
                let value = next_value(args, &mut i, "--tlb-walk-latency")?;
                tlb_walk_latency = Some(parse_u32(&value, "--tlb-walk-latency")?);
                tlb_knob.get_or_insert("--tlb-walk-latency");
            }
            "--multihart" => {
                let value = next_value(args, &mut i, "--multihart")?;
                multihart = Some(parse_u32(&value, "--multihart")?);
            }
            "--shared-ports" => {
                let value = next_value(args, &mut i, "--shared-ports")?;
                shared_ports = Some(parse_u32(&value, "--shared-ports")?);
            }
            "--l1-sequential" => {
                l1_sequential = true;
                i += 1;
            }
            "--l2-sequential" => {
                l2_sequential = true;
                i += 1;
            }
            "--l3-sequential" => {
                l3_sequential = true;
                i += 1;
            }
            "--l1-response-latency" => {
                let value = next_value(args, &mut i, "--l1-response-latency")?;
                l1_response = Some(parse_u32(&value, "--l1-response-latency")?);
            }
            "--l2-response-latency" => {
                let value = next_value(args, &mut i, "--l2-response-latency")?;
                l2_response = Some(parse_u32(&value, "--l2-response-latency")?);
            }
            "--l3-response-latency" => {
                let value = next_value(args, &mut i, "--l3-response-latency")?;
                l3_response = Some(parse_u32(&value, "--l3-response-latency")?);
            }
            "--l1-tag-latency" => {
                let value = next_value(args, &mut i, "--l1-tag-latency")?;
                l1_tag = Some(parse_u32(&value, "--l1-tag-latency")?);
            }
            "--l1-data-latency" => {
                let value = next_value(args, &mut i, "--l1-data-latency")?;
                l1_data = Some(parse_u32(&value, "--l1-data-latency")?);
            }
            "--l2-tag-latency" => {
                let value = next_value(args, &mut i, "--l2-tag-latency")?;
                l2_tag = Some(parse_u32(&value, "--l2-tag-latency")?);
            }
            "--l2-data-latency" => {
                let value = next_value(args, &mut i, "--l2-data-latency")?;
                l2_data = Some(parse_u32(&value, "--l2-data-latency")?);
            }
            "--l3-tag-latency" => {
                let value = next_value(args, &mut i, "--l3-tag-latency")?;
                l3_tag = Some(parse_u32(&value, "--l3-tag-latency")?);
            }
            "--l3-data-latency" => {
                let value = next_value(args, &mut i, "--l3-data-latency")?;
                l3_data = Some(parse_u32(&value, "--l3-data-latency")?);
            }
            "--l1-ways" => {
                let value = next_value(args, &mut i, "--l1-ways")?;
                l1_ways = Some(parse_u32(&value, "--l1-ways")?);
            }
            "--l2-ways" => {
                let value = next_value(args, &mut i, "--l2-ways")?;
                l2_ways = Some(parse_u32(&value, "--l2-ways")?);
            }
            "--l3-ways" => {
                let value = next_value(args, &mut i, "--l3-ways")?;
                l3_ways = Some(parse_u32(&value, "--l3-ways")?);
            }
            "--l1-prefetch" => {
                let value = next_value(args, &mut i, "--l1-prefetch")?;
                l1_prefetch = Some(parse_prefetch_kind(&value, "--l1-prefetch")?);
                prefetch_knob.get_or_insert("--l1-prefetch");
            }
            "--l2-prefetch" => {
                let value = next_value(args, &mut i, "--l2-prefetch")?;
                l2_prefetch = Some(parse_prefetch_kind(&value, "--l2-prefetch")?);
                prefetch_knob.get_or_insert("--l2-prefetch");
            }
            "--l3-prefetch" => {
                let value = next_value(args, &mut i, "--l3-prefetch")?;
                l3_prefetch = Some(parse_prefetch_kind(&value, "--l3-prefetch")?);
                prefetch_knob.get_or_insert("--l3-prefetch");
            }
            "--prefetch-degree" => {
                let value = next_value(args, &mut i, "--prefetch-degree")?;
                prefetch_degree = Some(parse_u32(&value, "--prefetch-degree")?);
                prefetch_knob.get_or_insert("--prefetch-degree");
            }
            "--prefetch-distance" => {
                let value = next_value(args, &mut i, "--prefetch-distance")?;
                prefetch_distance = Some(parse_u32(&value, "--prefetch-distance")?);
                prefetch_knob.get_or_insert("--prefetch-distance");
            }
            "--prefetch-page-bytes" => {
                let value = next_value(args, &mut i, "--prefetch-page-bytes")?;
                prefetch_page_bytes = Some(parse_u32(&value, "--prefetch-page-bytes")?);
                prefetch_knob.get_or_insert("--prefetch-page-bytes");
            }
            "--prefetch-on-miss" => {
                prefetch_on_miss = true;
                prefetch_knob.get_or_insert("--prefetch-on-miss");
                i += 1;
            }
            "--no-prefetch-on-inst" => {
                prefetch_on_inst = false;
                prefetch_knob.get_or_insert("--no-prefetch-on-inst");
                i += 1;
            }
            "--replacement" => {
                let value = next_value(args, &mut i, "--replacement")?;
                replacement = Some(match value.as_str() {
                    "lru" => ReplacementPolicy::Lru,
                    "fifo" => ReplacementPolicy::Fifo,
                    other => {
                        return Err(format!("--replacement: expected lru or fifo, got {other}"));
                    }
                });
            }
            "--no-write-allocate" => {
                write_allocate = false;
                i += 1;
            }
            "--writeback-clean" => {
                writeback_clean = true;
                i += 1;
            }
            "--l1-mshrs" => {
                let value = next_value(args, &mut i, "--l1-mshrs")?;
                l1_mshrs = Some(parse_u32(&value, "--l1-mshrs")?);
                mshr_knob.get_or_insert("--l1-mshrs");
            }
            "--l2-mshrs" => {
                let value = next_value(args, &mut i, "--l2-mshrs")?;
                l2_mshrs = Some(parse_u32(&value, "--l2-mshrs")?);
                mshr_knob.get_or_insert("--l2-mshrs");
            }
            "--l3-mshrs" => {
                let value = next_value(args, &mut i, "--l3-mshrs")?;
                l3_mshrs = Some(parse_u32(&value, "--l3-mshrs")?);
                mshr_knob.get_or_insert("--l3-mshrs");
            }
            "--mshr-targets" => {
                let value = next_value(args, &mut i, "--mshr-targets")?;
                mshr_targets = Some(parse_u32(&value, "--mshr-targets")?);
                mshr_knob.get_or_insert("--mshr-targets");
            }
            "--l1-mshr-targets" => {
                let value = next_value(args, &mut i, "--l1-mshr-targets")?;
                l1_targets = Some(parse_u32(&value, "--l1-mshr-targets")?);
                mshr_knob.get_or_insert("--l1-mshr-targets");
            }
            "--l2-mshr-targets" => {
                let value = next_value(args, &mut i, "--l2-mshr-targets")?;
                l2_targets = Some(parse_u32(&value, "--l2-mshr-targets")?);
                mshr_knob.get_or_insert("--l2-mshr-targets");
            }
            "--l3-mshr-targets" => {
                let value = next_value(args, &mut i, "--l3-mshr-targets")?;
                l3_targets = Some(parse_u32(&value, "--l3-mshr-targets")?);
                mshr_knob.get_or_insert("--l3-mshr-targets");
            }
            "--memory-channels" => {
                let value = next_value(args, &mut i, "--memory-channels")?;
                memory_channels = Some(parse_u32(&value, "--memory-channels")?);
            }
            "--memory-bus-bytes" => {
                let value = next_value(args, &mut i, "--memory-bus-bytes")?;
                memory_bus_bytes = Some(parse_u32(&value, "--memory-bus-bytes")?);
            }
            "--timing-profile" => {
                let value = next_value(args, &mut i, "--timing-profile")?;
                if timing_profile.is_some() {
                    return Err("--timing-profile may only be given once".into());
                }
                timing_profile = Some(value);
            }
            "--events-out" => {
                let value = next_value(args, &mut i, "--events-out")?;
                if events_out.is_some() {
                    return Err("--events-out may only be given once".into());
                }
                events_out = Some(PathBuf::from(value));
            }
            "--dump" => {
                let value = next_value(args, &mut i, "--dump")?;
                dump.set_path(&value)?;
            }
            "--dump-layer" => {
                let value = next_value(args, &mut i, "--dump-layer")?;
                dump.set_layers(&value)?;
            }
            "--dump-category" => {
                let value = next_value(args, &mut i, "--dump-category")?;
                dump.set_categories(&value)?;
            }
            "--dump-from" => {
                let value = next_value(args, &mut i, "--dump-from")?;
                dump.set_from(&value)?;
            }
            "--dump-to" => {
                let value = next_value(args, &mut i, "--dump-to")?;
                dump.set_to(&value)?;
            }
            "--dump-sample" => {
                let value = next_value(args, &mut i, "--dump-sample")?;
                dump.set_sample(&value)?;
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
    for (name, ways) in [
        ("--l1-ways", l1_ways),
        ("--l2-ways", l2_ways),
        ("--l3-ways", l3_ways),
    ] {
        if ways == Some(0) {
            return Err(format!("{name}: must be > 0"));
        }
    }
    // Ways are fixed defaults: L1/L2 8-way, L3 16-way. The library API exposes every knob;
    // the CLI keeps the experiment surface small and derives set counts from KiB sizes.
    let l1i = cache_from_kib(l1i_kib, l1_ways.unwrap_or(8), line_bytes, l1_latency, "l1i")?;
    let l1d = cache_from_kib(l1d_kib, l1_ways.unwrap_or(8), line_bytes, l1_latency, "l1d")?;
    let l2 = if l2_kib == 0 {
        None
    } else {
        Some(cache_from_kib(
            l2_kib,
            l2_ways.unwrap_or(8),
            line_bytes,
            l2_latency,
            "l2",
        )?)
    };
    let l3 = if l3_kib == 0 {
        None
    } else {
        Some(cache_from_kib(
            l3_kib,
            l3_ways.unwrap_or(16),
            line_bytes,
            l3_latency,
            "l3",
        )?)
    };
    if memory_latency == 0 {
        return Err("--memory-latency: must be > 0".into());
    }
    if !queue_enabled && let Some(knob) = queue_knob {
        return Err(format!("{knob} requires --queue"));
    }
    if store_forwarding && store_buffer.is_none() {
        return Err("--store-forwarding requires --store-buffer".into());
    }
    if store_buffer == Some(0) {
        return Err("--store-buffer: must be > 0".into());
    }
    if !tlb_enabled && let Some(knob) = tlb_knob {
        return Err(format!("{knob} requires --tlb"));
    }
    if multihart.is_none() && shared_ports.is_some() {
        return Err("--shared-ports requires --multihart".into());
    }
    let queue = if queue_enabled {
        let defaults = QueueConfig::default();
        Some(QueueConfig {
            command_queue: cq_depth.unwrap_or(defaults.command_queue),
            uop_queue: uq_depth.unwrap_or(defaults.uop_queue),
            reservation_stations: rs_depth.unwrap_or(defaults.reservation_stations),
            rob_depth: rob_depth.unwrap_or(defaults.rob_depth),
            issue_width: issue_width.unwrap_or(defaults.issue_width),
            scoreboard,
            memory_latency_hook: memory_hook.unwrap_or(defaults.memory_latency_hook),
            classes: defaults.classes,
        })
    } else {
        None
    };
    let hazards = if store_buffer.is_some() || memory_ports.is_some() || store_forwarding {
        Some(HazardConfig {
            store_buffer_entries: store_buffer.unwrap_or(0),
            store_forwarding,
            memory_ports: memory_ports.unwrap_or(0),
        })
    } else {
        None
    };
    let tlb = if tlb_enabled {
        Some(TlbConfig::new(
            tlb_entries.unwrap_or(16),
            tlb_page_bytes.unwrap_or(4096),
            tlb_walk_latency.unwrap_or(20),
        ))
    } else {
        None
    };
    let contention = multihart.map(|harts| ContentionConfig::new(harts, shared_ports.unwrap_or(1)));

    // Extended cache dimensions (prefetch, replacement, write policy, MSHR, latencies).
    if prefetch_knob.is_some()
        && l1_prefetch.is_none()
        && l2_prefetch.is_none()
        && l3_prefetch.is_none()
    {
        return Err(
            "--prefetch-degree/--prefetch-distance/--prefetch-on-miss/--no-prefetch-on-inst require --l1-prefetch, --l2-prefetch, or --l3-prefetch"
                .into(),
        );
    }
    if mshr_knob.is_some() && l1_mshrs.is_none() && l2_mshrs.is_none() && l3_mshrs.is_none() {
        return Err("--mshr-targets requires --l1-mshrs, --l2-mshrs, or --l3-mshrs".into());
    }
    if mshr_targets.is_some()
        && l1_mshrs.unwrap_or(0) == 0
        && l2_mshrs.unwrap_or(0) == 0
        && l3_mshrs.unwrap_or(0) == 0
    {
        return Err("--mshr-targets requires a positive MSHR count".into());
    }
    if l2.is_none()
        && (l2_sequential || l2_response.is_some() || l2_prefetch.is_some() || l2_mshrs.is_some())
    {
        return Err("--l2-* options require an enabled L2 (--l2-kib > 0)".into());
    }
    if l3.is_none()
        && (l3_sequential
            || l3_response.is_some()
            || l3_prefetch.is_some()
            || l3_mshrs.is_some()
            || l3_tag.is_some()
            || l3_data.is_some()
            || l3_ways.is_some()
            || l3_targets.is_some())
    {
        return Err("--l3-* options require an enabled L3 (--l3-kib > 0)".into());
    }
    if l2.is_none()
        && (l2_tag.is_some() || l2_data.is_some() || l2_ways.is_some() || l2_targets.is_some())
    {
        return Err("--l2-* options require an enabled L2 (--l2-kib > 0)".into());
    }
    if (l1_targets.is_some() && l1_mshrs == Some(0)) || (l1_targets.is_some() && l1_mshrs.is_none())
    {
        return Err("--l1-mshr-targets requires --l1-mshrs > 0".into());
    }
    if l2_targets.is_some() && l2_mshrs.unwrap_or(0) == 0 {
        return Err("--l2-mshr-targets requires --l2-mshrs > 0".into());
    }
    if l3_targets.is_some() && l3_mshrs.unwrap_or(0) == 0 {
        return Err("--l3-mshr-targets requires --l3-mshrs > 0".into());
    }
    let defaults = PrefetchConfig::default();
    let make_prefetch = |kind: Option<PrefetchKind>| match kind {
        None => defaults,
        Some(PrefetchKind::None) => defaults,
        Some(PrefetchKind::NextLine) => PrefetchConfig {
            kind: PrefetchKind::NextLine,
            degree: prefetch_degree.unwrap_or(1),
            distance: prefetch_distance.unwrap_or(0),
            page_bytes: prefetch_page_bytes.unwrap_or(4096),
            on_miss: prefetch_on_miss,
            on_read: true,
            on_write: true,
            on_data: true,
            on_inst: prefetch_on_inst,
        },
        Some(PrefetchKind::Stride) => PrefetchConfig {
            kind: PrefetchKind::Stride,
            degree: prefetch_degree.unwrap_or(4),
            distance: prefetch_distance.unwrap_or(0),
            page_bytes: prefetch_page_bytes.unwrap_or(4096),
            on_miss: prefetch_on_miss,
            on_read: true,
            on_write: true,
            on_data: true,
            on_inst: prefetch_on_inst,
        },
    };
    let apply = |cache: &mut CacheConfig,
                 sequential: bool,
                 response: Option<u32>,
                 tag: Option<u32>,
                 data: Option<u32>,
                 prefetch: Option<PrefetchKind>,
                 mshrs: Option<u32>,
                 targets: Option<u32>| {
        cache.sequential_access = sequential;
        if let Some(value) = response {
            cache.response_latency = value;
        }
        if let Some(value) = tag {
            cache.tag_latency = value;
        }
        if let Some(value) = data {
            cache.data_latency = value;
        }
        cache.prefetch = make_prefetch(prefetch);
        if let Some(policy) = replacement {
            cache.replacement = policy;
        }
        cache.writeback_clean = writeback_clean;
        if let Some(count) = mshrs {
            cache.mshrs = count;
            cache.tgts_per_mshr = if count == 0 {
                0
            } else {
                targets.or(mshr_targets).unwrap_or(1)
            };
        }
    };
    let mut l1i = l1i;
    let mut l1d = l1d;
    let mut l2 = l2;
    let mut l3 = l3;
    apply(
        &mut l1i,
        l1_sequential,
        l1_response,
        l1_tag,
        l1_data,
        l1_prefetch,
        l1_mshrs,
        l1_targets,
    );
    apply(
        &mut l1d,
        l1_sequential,
        l1_response,
        l1_tag,
        l1_data,
        l1_prefetch,
        l1_mshrs,
        l1_targets,
    );
    // Write-no-allocate is modeled on the L1 data cache only (admission rejects it on
    // other levels), so the flag never marks read-only or unified levels.
    l1d.write_allocate = write_allocate;
    if let Some(level) = l2.as_mut() {
        apply(
            level,
            l2_sequential,
            l2_response,
            l2_tag,
            l2_data,
            l2_prefetch,
            l2_mshrs,
            l2_targets,
        );
    }
    if let Some(level) = l3.as_mut() {
        apply(
            level,
            l3_sequential,
            l3_response,
            l3_tag,
            l3_data,
            l3_prefetch,
            l3_mshrs,
            l3_targets,
        );
    }
    let cache_extended_used = replacement.is_some()
        || !write_allocate
        || writeback_clean
        || l1_sequential
        || l2_sequential
        || l3_sequential
        || l1_response.is_some()
        || l2_response.is_some()
        || l3_response.is_some()
        || l1_tag.is_some()
        || l1_data.is_some()
        || l2_tag.is_some()
        || l2_data.is_some()
        || l3_tag.is_some()
        || l3_data.is_some()
        || l1_ways.is_some()
        || l2_ways.is_some()
        || l3_ways.is_some()
        || l1_targets.is_some()
        || l2_targets.is_some()
        || l3_targets.is_some()
        || prefetch_page_bytes.is_some()
        || l1_prefetch.is_some()
        || l2_prefetch.is_some()
        || l3_prefetch.is_some()
        || l1_mshrs.is_some()
        || l2_mshrs.is_some()
        || l3_mshrs.is_some()
        || memory_channels.is_some()
        || memory_bus_bytes.is_some();
    let mut timing_config = TimingConfig {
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
            memory_channels: memory_channels.unwrap_or(1),
            memory_bus_bytes: memory_bus_bytes.unwrap_or(8),
        },
        queue,
        hazards,
        tlb,
        contention,
    };
    timing_config.validate().map_err(|e| e.to_string())?;
    if !board_set && config.board.is_none() {
        match profile {
            ProfileArg::Aia => board = BoardSpec::virt_aia(),
            ProfileArg::HypervisorAia => board = BoardSpec::virt_hypervisor_aia(),
            _ => {}
        }
    }
    board.default_profile = profile.profile();
    board.validate().map_err(|error| error.to_string())?;
    let dump = dump.finish()?;
    let accel = accel.resolve(Surface::Timing)?;
    if let Some(name) = &timing_profile
        && name != timing::DEFAULT_PROFILE
    {
        if accel.accuracy != Accuracy::Timing {
            return Err(format!(
                "--timing-profile {name} requires accuracy 'timing', got '{}'",
                accel.accuracy.name()
            ));
        }
        const PROFILE_ALLOWED: &[&str] = &[
            "--timing-profile",
            "--accuracy",
            "--speed",
            "--accel",
            "--no-accel",
            "--accel-list",
            "--perf-tier",
            "--max-steps",
            "--board",
            "--profile",
            "--events-out",
            "--dump",
            "--dump-layer",
            "--dump-category",
            "--dump-from",
            "--dump-to",
            "--dump-sample",
            "--help",
        ];
        for token in args {
            if token.starts_with("--") && !PROFILE_ALLOWED.contains(&token.as_str()) {
                return Err(format!(
                    "--timing-profile cannot be combined with timing-model option {token}"
                ));
            }
        }
        timing_config = timing::profile(name).map_err(|e| e.to_string())?;
        timing_config.validate().map_err(|e| e.to_string())?;
    }
    if print_config {
        let mut entries = vec![
            ("board", board.name.to_string()),
            ("profile", profile.name().to_string()),
            ("max_steps", max_steps.to_string()),
            (
                "queue",
                if timing_config.queue.is_some() {
                    "on".to_string()
                } else {
                    "off".to_string()
                },
            ),
        ];
        if let Some(name) = &timing_profile {
            entries.push(("timing_profile", name.clone()));
        }
        if let Some(queue) = &timing_config.queue {
            entries.push(("cq_depth", queue.command_queue.to_string()));
            entries.push(("uq_depth", queue.uop_queue.to_string()));
            entries.push(("rs_depth", queue.reservation_stations.to_string()));
            entries.push(("rob_depth", queue.rob_depth.to_string()));
            entries.push(("issue_width", queue.issue_width.to_string()));
            entries.push(("scoreboard", queue.scoreboard.to_string()));
            entries.push(("memory_hook", queue.memory_latency_hook.to_string()));
        }
        if let Some(hazards) = &timing_config.hazards {
            entries.push(("hazards", "on".to_string()));
            entries.push(("store_buffer", hazards.store_buffer_entries.to_string()));
            entries.push(("store_forwarding", hazards.store_forwarding.to_string()));
            entries.push(("memory_ports", hazards.memory_ports.to_string()));
        }
        if let Some(tlb) = &timing_config.tlb {
            entries.push(("tlb", "on".to_string()));
            entries.push(("tlb_entries", tlb.entries.to_string()));
            entries.push(("tlb_page_bytes", tlb.page_bytes.to_string()));
            entries.push(("tlb_walk_latency", tlb.walk_latency_cycles.to_string()));
        }
        if let Some(contention) = &timing_config.contention {
            entries.push(("contention", "on".to_string()));
            entries.push(("harts", contention.harts.to_string()));
            entries.push(("shared_ports", contention.shared_ports.to_string()));
        }
        if cache_extended_used {
            entries.push(("cache_extensions", "on".to_string()));
            if let Some(policy) = replacement {
                entries.push(("replacement", policy.name().to_string()));
            }
            if !write_allocate {
                entries.push(("write_allocate", "false".to_string()));
            }
            if writeback_clean {
                entries.push(("writeback_clean", "true".to_string()));
            }
            if l1_sequential {
                entries.push(("l1_sequential", "true".to_string()));
            }
            if l2_sequential {
                entries.push(("l2_sequential", "true".to_string()));
            }
            if l3_sequential {
                entries.push(("l3_sequential", "true".to_string()));
            }
            for (name, value) in [
                ("l1_response_latency", l1_response),
                ("l2_response_latency", l2_response),
                ("l3_response_latency", l3_response),
                ("l1_tag_latency", l1_tag),
                ("l1_data_latency", l1_data),
                ("l2_tag_latency", l2_tag),
                ("l2_data_latency", l2_data),
                ("l3_tag_latency", l3_tag),
                ("l3_data_latency", l3_data),
                ("l1_ways", l1_ways),
                ("l2_ways", l2_ways),
                ("l3_ways", l3_ways),
                ("l1_mshrs", l1_mshrs),
                ("l2_mshrs", l2_mshrs),
                ("l3_mshrs", l3_mshrs),
                ("l1_mshr_targets", l1_targets),
                ("l2_mshr_targets", l2_targets),
                ("l3_mshr_targets", l3_targets),
                ("mshr_targets", mshr_targets),
                ("prefetch_page_bytes", prefetch_page_bytes),
                ("memory_channels", memory_channels),
                ("memory_bus_bytes", memory_bus_bytes),
            ] {
                if let Some(value) = value {
                    entries.push((name, value.to_string()));
                }
            }
            for (name, kind) in [
                ("l1_prefetch", l1_prefetch),
                ("l2_prefetch", l2_prefetch),
                ("l3_prefetch", l3_prefetch),
            ] {
                if let Some(kind) = kind {
                    entries.push((name, kind.name().to_string()));
                }
            }
            if prefetch_knob.is_some() {
                if let Some(degree) = prefetch_degree {
                    entries.push(("prefetch_degree", degree.to_string()));
                }
                if let Some(distance) = prefetch_distance {
                    entries.push(("prefetch_distance", distance.to_string()));
                }
                entries.push(("prefetch_on_miss", prefetch_on_miss.to_string()));
                entries.push(("prefetch_on_inst", prefetch_on_inst.to_string()));
            }
        }
        if let Some(name) = &timing_profile
            && name != timing::DEFAULT_PROFILE
        {
            let resolved = resolved_profile_cache_entries(&timing_config.memory);
            if !resolved.is_empty() {
                entries.push(("cache_extensions", "on".to_string()));
                entries.extend(resolved);
            }
        }
        entries.extend(accel_config_entries(&accel, Surface::Timing));
        return Ok(Command::PrintConfig(entries));
    }
    Ok(Command::Timing(Box::new(TimingArgs {
        elf,
        max_steps,
        board,
        config: timing_config,
        events_out,
        dump,
        accel,
    })))
}

fn parse_boot(args: &[String], config: &Config, print_config: bool) -> Result<Command, String> {
    let Some(mode) = args.first() else {
        return Err("boot: missing mode (expected: linux or smp)".into());
    };
    let default_harts = match mode.as_str() {
        "--help" => return sub_help(print_config),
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
    let mut workload: Option<String> = None;
    let mut manifest: Option<PathBuf> = None;
    let mut rootfs: Option<PathBuf> = None;
    let mut append_cli = false;
    let mut append = config
        .append
        .clone()
        .unwrap_or_else(|| LINUX_BOOTARGS.to_string());
    let mut board = config.board.clone().unwrap_or_else(BoardSpec::virt_1g);
    let mut board_set = false;
    let mut max_steps = config.max_steps.unwrap_or(200_000_000u64);
    let mut stop_marker_cli = false;
    let mut stop_marker = config
        .stop_marker
        .clone()
        .unwrap_or_else(|| RUN_INIT_MARKER.to_string());
    let mut harts_cli: Option<u32> = None;
    let mut checkpoint_in: Option<PathBuf> = None;
    let mut checkpoint_out: Option<PathBuf> = None;
    let mut checkpoint_at: Option<u64> = None;
    let mut profile_cli = false;
    let mut profile = config.profile.unwrap_or(ProfileArg::Base);
    let mut accel = AccelParser::default();
    let mut dump = DumpParser::default();
    let mut backends: Vec<BackendArgBinding> = Vec::new();
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        if a == "--help" {
            return sub_help(print_config);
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
            "--workload" => {
                if workload.is_some() {
                    return Err("--workload may only be given once".into());
                }
                workload = Some(next_value(args, &mut i, "--workload")?);
            }
            "--manifest" => {
                if manifest.is_some() {
                    return Err("--manifest may only be given once".into());
                }
                manifest = Some(PathBuf::from(next_value(args, &mut i, "--manifest")?));
            }
            "--rootfs" => {
                if rootfs.is_some() {
                    return Err("--rootfs may only be given once".into());
                }
                rootfs = Some(PathBuf::from(next_value(args, &mut i, "--rootfs")?));
            }
            "--append" => {
                append = next_value(args, &mut i, "--append")?;
                append_cli = true;
            }
            "--board" => {
                board = parse_board(&next_value(args, &mut i, "--board")?)?;
                board_set = true;
            }
            "--profile" => {
                profile = parse_profile(&next_value(args, &mut i, "--profile")?)?;
                profile_cli = true;
            }
            "--accuracy" => {
                let value = next_value(args, &mut i, "--accuracy")?;
                accel.set_accuracy(&value)?;
            }
            "--speed" => {
                let value = next_value(args, &mut i, "--speed")?;
                accel.set_speed(&value)?;
            }
            "--accel" => {
                let value = next_value(args, &mut i, "--accel")?;
                accel.add_accel(&value)?;
            }
            "--no-accel" => {
                let value = next_value(args, &mut i, "--no-accel")?;
                accel.add_no_accel(&value)?;
            }
            "--dump" => {
                let value = next_value(args, &mut i, "--dump")?;
                dump.set_path(&value)?;
            }
            "--dump-layer" => {
                let value = next_value(args, &mut i, "--dump-layer")?;
                dump.set_layers(&value)?;
            }
            "--dump-category" => {
                let value = next_value(args, &mut i, "--dump-category")?;
                dump.set_categories(&value)?;
            }
            "--dump-from" => {
                let value = next_value(args, &mut i, "--dump-from")?;
                dump.set_from(&value)?;
            }
            "--dump-to" => {
                let value = next_value(args, &mut i, "--dump-to")?;
                dump.set_to(&value)?;
            }
            "--dump-sample" => {
                let value = next_value(args, &mut i, "--dump-sample")?;
                dump.set_sample(&value)?;
            }
            "--backend" => {
                let value = next_value(args, &mut i, "--backend")?;
                backends.push(parse_backend(&value)?);
            }
            "--max-steps" => {
                let value = next_value(args, &mut i, "--max-steps")?;
                max_steps = parse_u64(&value, "--max-steps")?;
                if max_steps == 0 {
                    return Err("--max-steps must be > 0".into());
                }
            }
            "--stop-marker" => {
                stop_marker = next_value(args, &mut i, "--stop-marker")?;
                stop_marker_cli = true;
            }
            "--harts" => harts_cli = Some(parse_harts(&next_value(args, &mut i, "--harts")?)?),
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
    if workload.is_none() {
        if manifest.is_some() {
            return Err("--manifest requires --workload NAME".into());
        }
        if rootfs.is_some() {
            return Err("--rootfs requires --workload NAME".into());
        }
        if initrd.is_none() {
            return Err("boot: missing --initrd <rootfs/initrd>".into());
        }
    }
    let mut resolved_workload: Option<String> = None;
    if let Some(name) = &workload {
        let manifest_path = manifest
            .clone()
            .unwrap_or_else(|| PathBuf::from(DEFAULT_MANIFEST));
        let entry = load_workload(&manifest_path, name)?;
        if !board_set
            && config.board.is_none()
            && let Some(board_name) = &entry.board
        {
            board = parse_board(board_name)?;
        }
        if !profile_cli
            && config.profile.is_none()
            && let Some(profile_name) = &entry.profile
        {
            profile = parse_profile(profile_name)?;
        }
        if !append_cli && config.append.is_none() {
            append = entry.append.clone();
        }
        if !stop_marker_cli && config.stop_marker.is_none() {
            stop_marker = entry.stop_marker.clone();
        }
        if harts_cli.is_none()
            && config.harts.is_none()
            && let Some(harts) = entry.harts
        {
            harts_cli = Some(harts);
        }
        if entry.rootfs {
            let rootfs = rootfs
                .as_ref()
                .ok_or_else(|| format!("boot --workload {name} requires --rootfs <image>"))?;
            let binding = format!(
                "{}=canonical-blk:{}",
                entry.backend_selector,
                rootfs.display()
            );
            backends.push(parse_backend(&binding)?);
        } else if rootfs.is_some() {
            return Err(format!("boot --workload {name} does not take --rootfs"));
        }
        if !entry.initrd_none && initrd.is_none() {
            return Err(format!("boot --workload {name} requires --initrd <file>"));
        }
        resolved_workload = Some(entry.name);
    }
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
    if !board_set && config.board.is_none() {
        match profile {
            ProfileArg::Aia => board = BoardSpec::virt_aia_1g(),
            ProfileArg::HypervisorAia => board = BoardSpec::virt_hypervisor_aia_1g(),
            _ => {}
        }
    }
    let harts = harts_cli.or(config.harts).unwrap_or(default_harts);
    let mut board = board.with_harts(harts);
    board.default_profile = profile.profile();
    board.validate().map_err(|error| error.to_string())?;
    let dump = dump.finish()?;
    if dump.is_some() && board.harts != 1 {
        return Err(format!(
            "--dump requires a single-hart boot (got --harts {})",
            board.harts
        ));
    }
    let surface = if dump.is_some() {
        Surface::Events
    } else {
        Surface::State
    };
    let accel = accel.resolve(surface)?;
    if print_config {
        let mut entries = vec![
            ("board", board.name.to_string()),
            ("profile", profile.name().to_string()),
            ("harts", board.harts.to_string()),
            ("max_steps", max_steps.to_string()),
            ("stop_marker", stop_marker.clone()),
            ("append", append.clone()),
        ];
        if let Some(name) = &resolved_workload {
            entries.push(("workload", name.clone()));
        }
        entries.extend(accel_config_entries(&accel, surface));
        return Ok(Command::PrintConfig(entries));
    }
    Ok(Command::Boot(BootArgs {
        bios,
        kernel,
        initrd,
        workload: resolved_workload,
        append,
        board,
        max_steps,
        stop_marker,
        checkpoint_in,
        checkpoint_out,
        checkpoint_at,
        backends,
        dump,
        accel,
    }))
}

pub(crate) fn usage() -> String {
    let boards = BoardSpec::names().join(", ");
    format!(
        "simir {PKG_VERSION} - simIR CLI ({PROFILE_NAME}; board slice)

Global options (before the command):
  --config FILE                      key=value config defaults (see Config keys below)
  --print-config                     print resolved key=value settings and exit 0
  --accel-list                       print the acceleration leaf registry and exit 0

Config keys (flat key=value, full-line # comments, no inline comments, no duplicates):
  board NAME, profile base|sstc|svadu|aia|hypervisor|hypervisor-aia|rvv|rvv-fp|rvv-fp-ame|crypto|unpriv|sv|cmo|debug|ame, harts N, max_steps N,
  stop_marker S, append S   (CLI flags override config; config overrides defaults)

Usage:
  simir run <elf> [--board NAME] [--max-steps N] [--harts N]   run a bare-metal RV64 guest ELF
                   [--dtb FILE] [--backend SEL=SPEC]... [--serial-in FILE] [--stop-marker S]
                   [--profile base|sstc|svadu|aia|hypervisor|hypervisor-aia|rvv|rvv-fp|rvv-fp-ame|crypto|unpriv|sv|cmo|debug|ame]
                   [--accuracy timing|events|state] [--speed reference|semantic|relaxed|native]
                   [--accel LEAF]... [--no-accel LEAF]...
                   [--checkpoint-in FILE] [--checkpoint-out FILE] [--checkpoint-at N]
                   [--rvfi-out FILE] [--events-out FILE]
                   [--dump FILE] [--dump-layer LIST] [--dump-category LIST]
                   [--dump-from N] [--dump-to N] [--dump-sample N]
  simir timing <elf> [options] [--events-out FILE] [--dump FILE]  timing model over the same board
  simir boot linux --bios F --kernel F --initrd F  boot OpenSBI+Linux+initrd (UP default)
  simir boot smp --bios F --kernel F --initrd F    boot OpenSBI+Linux+initrd (2 harts default)
  simir boot ... [--profile base|sstc|svadu|aia|hypervisor|hypervisor-aia|rvv|rvv-fp|rvv-fp-ame|crypto|unpriv|sv|cmo|debug|ame]
                  [--workload NAME] [--manifest FILE] [--rootfs FILE]
                  [--backend SEL=SPEC]... [--accuracy ...] [--speed ...] [--accel ...] [--no-accel ...]
                  [--checkpoint-in FILE] [--checkpoint-out FILE]
                  [--checkpoint-at N] [--dump FILE] [--dump-layer LIST] [--dump-category LIST]
                  [--dump-from N] [--dump-to N] [--dump-sample N]
  simir inspect dtb <file>                         verify + discovery summary (no execution)
  simir ckpt read|verify <file>                    summarize or verify a checkpoint (ADR 0011)
  simir doctor                                     host/toolchain/config diagnostics
  simir debug gdb <elf> [--board NAME] [--harts N] [--port N]  minimal GDB RSP server (127.0.0.1)
                 [--profile base|sstc|svadu|aia|hypervisor|hypervisor-aia|rvv|rvv-fp|rvv-fp-ame|crypto|unpriv|sv|cmo|debug|ame]
                 [--accuracy ...] [--speed ...] [--accel ...] [--no-accel ...]
                 [--symbols FILE]...
                 [--checkpoint-in FILE] [--checkpoint-out FILE]
  simir mcp [--profile user|developer] [--workspace DIR]     local stdio MCP server (JSON-RPC 2.0)
  simir --version                                  print version, profile and build artifact
  simir --help                                     print this help

Boards: {boards} (default virt; virt-256m = 256 MiB RAM for the Zephyr gate;
virt-1g = 1 GiB for Linux boot tests;
virt-full = fw_cfg + 8 virtio-mmio slots; virt-aia / virt-aia-1g =
IMSIC+APLIC AIA controllers; virt-hypervisor-aia / virt-hypervisor-aia-1g = AIA with one
IMSIC guest file per hart; virt-hypervisor-aia-geilen7 / virt-hypervisor-aia-geilen7-1g =
AIA with seven IMSIC guest files per hart (GEILEN=7);
virt-aia-pcie / virt-aia-pcie-1g = virt-aia + GPEX PCIe ECAM/MMIO host complex with a
minimal pci-testdev/MSI-X endpoint (ADR 0053); virt-aia-pcie-iommu = virt-aia-pcie +
minimal RISC-V IOMMU platform device and iommu-testdev DMA endpoint at 00:02.0 (ADR 0054);
virt-accel = virt + deterministic ACC-01 NPU mailbox (ADR 0036);
virt-simt = virt + deterministic ACC-04 GPU SIMT mailbox (ADR 0039);
virt-simt-1g = virt-simt with 1 GiB RAM for real Linux SIMT/SIMD boot gates;
bare = RAM only, no test-exit). The ELF
must fit the board's RAM; --harts N (1..=8) selects the hart count (1 = Machine,
2..=8 = deterministic round-robin SmpMachine).

Profile options (ADR 0015/0017/0019/0020/0021/0025; base is the frozen default, no runtime env switches):
  --profile base|sstc|svadu|aia|hypervisor|hypervisor-aia|rvv|rvv-fp|rvv-fp-ame|crypto|unpriv|sv|cmo|debug|ame (base)  base = frozen rv64imafdc_zicsr_zifencei_zba_zbb_zbs;
                                    sstc = base + Sstc/Zicntr/Zihpm; svadu = sstc + Svadu
                                    (hardware A/D gated by menvcfg.ADUE); aia = svadu + Smaia/Ssaia
                                    and defaults to virt-aia (boot: virt-aia-1g);
                                    hypervisor = svadu + H (hypervisor extension, non-AIA virt);
                                    hypervisor-aia = aia + H (VGEIN/hvien/guest interrupt files,
                                    defaults to virt-hypervisor-aia, boot: virt-hypervisor-aia-1g);
                                    rvv = svadu + Zve64x (RVV 1.0 integer subset, VLEN=128);
                                    crypto = base + Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh
                                    (scalar cryptography, ADR 0047);
                                    unpriv = base + Zbc/Zicond/Zihintpause/Zihintntl/Zimop/Zacas
                                    (unprivileged breadth, ADR 0048);
                                    sv = base + Svpbmt/Svinval/Svade/Svvptc
                                    (supervisor paging breadth, ADR 0048);
                                    cmo = base + Zicbom/Zicboz/Zicbop
                                    (cache management and prefetch, ADR 0049);
                                    debug = base + Sdtrig/Sdext
                                    (8-trigger debug module + dcsr.step, ADR 0052);
                                    ame = base + AME (Ztt) v0.6 opt-in pilot (ADR 0069).
                                    Applies to run, timing, boot and debug gdb; the
                                    checkpoint's board and profile sections bind the
                                    chosen profile.

Acceleration (two axes, ADR 0040; applies to run, timing, boot and debug gdb):
  --accuracy timing|events|state    observation floor: timing (timing model + full trace),
                                    events (deterministic event order, trace and checkpoint),
                                    state (architectural state + final output)
  --speed reference|semantic|relaxed|native  host acceleration: reference interpreter,
                                    semantic (bit-exact leaves), relaxed (idle/tick
                                    fast-forward; state accuracy only), native (relaxed
                                    cadence plus gated native lowered-block leaf)
  --accel LEAF / --no-accel LEAF    tune one leaf (repeatable; see --accel-list); a leaf whose
                                    minimum speed exceeds the choice raises speed (and lowers
                                    accuracy when required) with a notice
  Omitted flags default to reference+timing (L1). Timing accuracy rejects relaxed/native;
  events accuracy rejects relaxed/native; relaxed keeps checkpoint and debug gdb and rejects
  timing/trace surfaces. `--print-config` reports accuracy, speed, leaves and surfaces.

Dump log options (run, timing and boot; observation-only, attached only when --dump is given):
  --dump FILE                       stream IR/dialect/event dump lines to FILE ('-' = stderr)
  --dump-layer LIST                 comma list: ir,dialect,event or all (default all)
  --dump-category LIST              comma list: decode,effects,memory,csr,control,device,trap,commit
                                    or all (default all)
  --dump-from N / --dump-to N       inclusive event seq (0-based step) range
  --dump-sample N                   emit only every Nth event seq (default 1; sampling)
  A dump requires events accuracy (like trace export); single-hart run only.

Run platform options:
  --dtb FILE                        external DTB replaces the board preset (no --board/--harts)
  --backend SEL=SPEC                cold backend binding; SEL = node path (/soc/...) or alias;
                                    SPEC = canonical-blk:<image> (non-empty, 512-byte multiple)
                                    or vhost-user-blk:<socket> (x86_64 Linux: connects the
                                    socket, shares RAM via memfd; other hosts exit 2)
  --serial-in FILE                  push file bytes into the console UART RX before running
                                    (after --checkpoint-in restore, if both are given)
  --stop-marker S                   stop successfully once S appears in console output
                                    (exit 0; for images that never write the finisher)

Checkpoint options (ADR 0011; versioned fail-closed container, no runtime switches):
  --checkpoint-in FILE              restore FILE after loading the ELF or boot assets; any
                                    board/profile/image/device/RAM mismatch exits 2
  --checkpoint-out FILE             save a checkpoint when the run/boot/debug session stops
  --checkpoint-at N                 pause once cumulative steps reach N and save
                                    --checkpoint-out (run/boot only; requires --checkpoint-out,
                                    1<=N<=--max-steps)
  Applies to `run`, `boot linux|smp`, and `debug gdb` (debug saves at session end).

Debug options (ADR 0012; minimal RSP leaf, zero external crates):
  --board NAME (virt)          board preset (same as run)
  --harts N (1)                     hart count 1..=8 (1 = Machine, 2..=8 = SmpMachine)
  --port N (1234)                   TCP port on 127.0.0.1; 0 asks the OS for a free port
  --profile base|sstc|svadu|aia|hypervisor|hypervisor-aia|rvv|rvv-fp|rvv-fp-ame|crypto|unpriv|sv|cmo|debug|ame (base)  ISA profile (same as run)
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
  --queue                           add the decoupled command/uop queue and ROB local model
                                    (ADR 0026); the 5-stage report prints unchanged
  --cq-depth N (8) --uq-depth N (16) --rs-depth N (8) --rob-depth N (16)
                                    queue capacities in commands (CQ/ROB) or uops (UQ/RS)
  --issue-width N (2)               maximum uops issued per cycle
  --no-scoreboard                   disable register-dependency (scoreboard) waits
  --memory-hook C (0)               extra data-access latency cycles for memory commands
                                    (queue knobs require --queue)
  --store-buffer N                  post cacheable stores into an N-entry FIFO store buffer
                                    (1..=64; store cache access drains in the background)
  --store-forwarding                forward buffered store data to a younger matching load
                                    (requires --store-buffer)
  --memory-ports N                  0 = no port conflict rule (default); 1 = single shared
                                    memory port (a data lookup blocks a new fetch start)
  --l1-sequential/--l2-sequential/--l3-sequential  sequential tag+data hit latency
  --l1-response-latency C / --l2-response-latency C / --l3-response-latency C (0)
                                    extra latency on a miss at that level
  --l1-tag-latency C / --l1-data-latency C / --l2-tag-latency C / --l2-data-latency C /
  --l3-tag-latency C / --l3-data-latency C  per-level tag/data latency split
  --l1-ways N (8) --l2-ways N (8) --l3-ways N (16)   per-level set associativity
  --l1-prefetch K / --l2-prefetch K / --l3-prefetch K  prefetcher kind: none|next-line|stride
  --prefetch-degree N (1/4) --prefetch-distance N (0)  prefetch depth and stride skip
  --prefetch-page-bytes B (4096)    prefetch page boundary
  --prefetch-on-miss                only prefetch on misses (default: every access)
  --no-prefetch-on-inst             do not notify prefetchers for fetches
  --replacement lru|fifo (lru)      cache replacement policy
  --no-write-allocate               store misses do not allocate in L1D
  --writeback-clean                 count clean evictions as writebacks
  --l1-mshrs N / --l2-mshrs N / --l3-mshrs N  MSHR count (0 = unlimited default; >=1 bounds)
  --mshr-targets N (1)              targets per MSHR when MSHRs are enabled
  --l1-mshr-targets N / --l2-mshr-targets N / --l3-mshr-targets N  per-level target override
  --memory-channels N (1) --memory-bus-bytes B (8)  memory organization dimensions
  --timing-profile NAME             named timing-model preset selecting pipeline, queue,
                                    and cache hierarchy together
                                    (default|prefetch-nextline|prefetch-stride-4|pinned-gem5-classic);
                                    non-default requires --accuracy timing and cannot be
                                    combined with individual timing-model options
  --tlb                             enable the LRU TLB/page-walk latency model
  --tlb-entries N (16) --tlb-page-bytes B (4096) --tlb-walk-latency C (20)
                                    TLB parameters (knobs require --tlb)
  --multihart N (2..=8)             multi-hart shared-port contention model
  --shared-ports N (1)              shared request slots serving --multihart harts

Boot options (defaults in parentheses):
  --bios F --kernel F --initrd F    external OpenSBI fw_dynamic, Linux Image, initrd (required)
  --append S (console=ttyS0 rdinit=/init)  kernel command line
  --workload NAME                   boot a workload manifest entry (default manifest
                                    tests/linux/workloads.manifest); entry supplies board,
                                    harts, profile, append, stop marker and root-disk binding
  --manifest FILE                   workload manifest (requires --workload)
  --rootfs FILE                     canonical-blk rootfs image for a rootfs=required workload
  --backend SEL=SPEC                cold canonical-blk disk binding (virt-full; boot supports
                                    canonical-blk only)
  --board NAME (virt-1g)       board with ACLINT/UART/RTC/syscon + PLIC or AIA
  --max-steps N (200000000)         deterministic step budget (1 step = 100 ns platform time)
  --stop-marker S (Run /init as init process)  serial marker that ends a successful boot
  --harts N (linux 1, smp 2)        hart count 1..=8 (multi-hart boot)
  --checkpoint-in FILE              restore a boot checkpoint (binds the boot asset identity)
  --checkpoint-out FILE             save a boot checkpoint when the boot stops
  --checkpoint-at N                 pause once cumulative steps reach N and save (requires
                                    --checkpoint-out, 1<=N<=--max-steps)

Exit codes: 0 guest pass, 1 guest fail, 2 usage/ELF/no-exit/checkpoint/config/doctor failure,
5 timing internal error; boot: 0 stop marker reached, 1 forbidden marker/failed exit,
2 budget/usage. `--print-config` exits 0 with `key=value` lines on stdout.
checkpoint save/restore failures are fail-closed and exit 2; a --checkpoint-at pause
without guest exit is a clean stop (exit 0).
The guest signals completion through the board's TestExit device (virt: 0x00100000;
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
                board: BoardSpec::virt(),
                dtb: None,
                backends: Vec::new(),
                serial_in: None,
                checkpoint_in: None,
                checkpoint_out: None,
                checkpoint_at: None,
                rvfi_out: None,
                events_out: None,
                dump: None,
                stop_marker: None,
                accel: AccelArgs::default(),
            })
        );
        assert_eq!(
            parse(&args(&["run", "guest.elf", "--max-steps", "42"])).unwrap(),
            Command::Run(RunArgs {
                elf: PathBuf::from("guest.elf"),
                max_steps: 42,
                board: BoardSpec::virt(),
                dtb: None,
                backends: Vec::new(),
                serial_in: None,
                checkpoint_in: None,
                checkpoint_out: None,
                checkpoint_at: None,
                rvfi_out: None,
                events_out: None,
                dump: None,
                stop_marker: None,
                accel: AccelArgs::default(),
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
            "virt-full",
            "--backend",
            "/soc/virtio_mmio@10001000=vhost-user-blk:/tmp/sock",
        ]))
        .unwrap() else {
            panic!("expected run");
        };
        assert_eq!(run.board, BoardSpec::virt_full());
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
                "virt"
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
    fn run_stop_marker_parses_and_rejects_empty() {
        let Command::Run(run) = parse(&args(&[
            "run",
            "guest.elf",
            "--stop-marker",
            "Hello World!",
        ]))
        .unwrap() else {
            panic!("expected run");
        };
        assert_eq!(run.stop_marker.as_deref(), Some("Hello World!"));
        assert!(parse(&args(&["run", "guest.elf", "--stop-marker"])).is_err());
        assert!(parse(&args(&["run", "guest.elf", "--stop-marker", ""])).is_err());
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
                board: BoardSpec::virt(),
                port: 1234,
                symbols: Vec::new(),
                checkpoint_in: None,
                checkpoint_out: None,
                accel: AccelArgs::default(),
            })
        );
        let Command::Debug(debug) = parse(&args(&[
            "debug",
            "gdb",
            "guest.elf",
            "--board",
            "virt-1g",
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
        assert_eq!(debug.board.name, "virt-1g");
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
            Command::Timing(Box::new(TimingArgs {
                elf: PathBuf::from("guest.elf"),
                max_steps: 1_000_000,
                board: BoardSpec::virt(),
                config: TimingConfig::default(),
                events_out: None,
                dump: None,
                accel: AccelArgs::default(),
            }))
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
        assert_eq!(timing.board, BoardSpec::virt());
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
    fn parses_timing_queue_flags() {
        let Command::Timing(default_timing) = parse(&args(&["timing", "guest.elf"])).unwrap()
        else {
            panic!("expected timing");
        };
        assert!(default_timing.config.queue.is_none());

        // --queue alone enables the decoupled model with its documented defaults.
        let Command::Timing(timing) = parse(&args(&["timing", "guest.elf", "--queue"])).unwrap()
        else {
            panic!("expected timing");
        };
        assert_eq!(timing.config.queue, Some(QueueConfig::default()));

        let Command::Timing(timing) = parse(&args(&[
            "timing",
            "guest.elf",
            "--queue",
            "--cq-depth",
            "4",
            "--uq-depth",
            "8",
            "--rs-depth",
            "6",
            "--rob-depth",
            "12",
            "--issue-width",
            "3",
            "--no-scoreboard",
            "--memory-hook",
            "7",
        ]))
        .unwrap() else {
            panic!("expected timing");
        };
        let queue = timing.config.queue.expect("queue enabled");
        assert_eq!(queue.command_queue, 4);
        assert_eq!(queue.uop_queue, 8);
        assert_eq!(queue.reservation_stations, 6);
        assert_eq!(queue.rob_depth, 12);
        assert_eq!(queue.issue_width, 3);
        assert!(!queue.scoreboard);
        assert_eq!(queue.memory_latency_hook, 7);

        // Queue knobs require --queue; invalid values fail closed through validation.
        for flag in [
            "--cq-depth",
            "--uq-depth",
            "--rs-depth",
            "--rob-depth",
            "--issue-width",
            "--no-scoreboard",
            "--memory-hook",
        ] {
            let mut argv = vec!["timing", "guest.elf", flag];
            if flag != "--no-scoreboard" {
                argv.push("4");
            }
            assert!(parse(&args(&argv)).is_err(), "{flag} without --queue");
        }
        assert!(parse(&args(&["timing", "a", "--queue", "--cq-depth", "0"])).is_err());
        assert!(parse(&args(&["timing", "a", "--queue", "--rob-depth", "2048"])).is_err());
        assert!(parse(&args(&["timing", "a", "--queue", "--issue-width", "32"])).is_err());
        assert!(
            parse(&args(&[
                "timing",
                "a",
                "--queue",
                "--memory-hook",
                "1000001"
            ]))
            .is_err()
        );

        // --print-config reports the queue toggle and its resolved parameters.
        let Command::PrintConfig(entries) = parse_with_config(
            &args(&["timing", "guest.elf", "--queue", "--rob-depth", "12"]),
            &Config::default(),
            true,
        )
        .unwrap() else {
            panic!("expected print-config");
        };
        let get = |key: &str| {
            entries
                .iter()
                .find_map(|(k, v)| (*k == key).then(|| v.clone()))
                .unwrap()
        };
        assert_eq!(get("queue"), "on");
        assert_eq!(get("cq_depth"), "8");
        assert_eq!(get("rob_depth"), "12");
        assert_eq!(get("issue_width"), "2");
        assert_eq!(get("scoreboard"), "true");
    }

    #[test]
    fn parses_timing_hazard_tlb_and_contention_flags() {
        let Command::Timing(default_timing) = parse(&args(&["timing", "guest.elf"])).unwrap()
        else {
            panic!("expected timing");
        };
        assert!(default_timing.config.hazards.is_none());
        assert!(default_timing.config.tlb.is_none());
        assert!(default_timing.config.contention.is_none());

        let Command::Timing(timing) = parse(&args(&[
            "timing",
            "guest.elf",
            "--store-buffer",
            "6",
            "--store-forwarding",
            "--memory-ports",
            "1",
            "--tlb",
            "--tlb-entries",
            "32",
            "--tlb-page-bytes",
            "8192",
            "--tlb-walk-latency",
            "25",
            "--multihart",
            "4",
            "--shared-ports",
            "2",
        ]))
        .unwrap() else {
            panic!("expected timing");
        };
        let hazards = timing.config.hazards.expect("hazards enabled");
        assert_eq!(hazards.store_buffer_entries, 6);
        assert!(hazards.store_forwarding);
        assert_eq!(hazards.memory_ports, 1);
        let tlb = timing.config.tlb.expect("tlb enabled");
        assert_eq!(tlb.entries, 32);
        assert_eq!(tlb.page_bytes, 8192);
        assert_eq!(tlb.walk_latency_cycles, 25);
        let contention = timing.config.contention.expect("contention enabled");
        assert_eq!(contention.harts, 4);
        assert_eq!(contention.shared_ports, 2);

        // TLB defaults when --tlb alone is given.
        let Command::Timing(tlb_default) = parse(&args(&["timing", "guest.elf", "--tlb"])).unwrap()
        else {
            panic!("expected timing");
        };
        assert_eq!(
            tlb_default.config.tlb,
            Some(timing::TlbConfig::new(16, 4096, 20))
        );
        let Command::Timing(ports) =
            parse(&args(&["timing", "guest.elf", "--memory-ports", "1"])).unwrap()
        else {
            panic!("expected timing");
        };
        assert_eq!(ports.config.hazards.unwrap().memory_ports, 1);
        assert_eq!(ports.config.hazards.unwrap().store_buffer_entries, 0);

        // Dependent knobs fail closed.
        assert!(parse(&args(&["timing", "a", "--store-forwarding"])).is_err());
        assert!(parse(&args(&["timing", "a", "--tlb-entries", "8"])).is_err());
        assert!(parse(&args(&["timing", "a", "--tlb-page-bytes", "4096"])).is_err());
        assert!(parse(&args(&["timing", "a", "--tlb-walk-latency", "4"])).is_err());
        assert!(parse(&args(&["timing", "a", "--shared-ports", "2"])).is_err());
        // Ranges fail closed through validation.
        assert!(parse(&args(&["timing", "a", "--store-buffer", "0"])).is_err());
        assert!(parse(&args(&["timing", "a", "--store-buffer", "65"])).is_err());
        assert!(parse(&args(&["timing", "a", "--memory-ports", "9"])).is_err());
        assert!(parse(&args(&["timing", "a", "--tlb", "--tlb-entries", "0"])).is_err());
        assert!(parse(&args(&["timing", "a", "--tlb", "--tlb-page-bytes", "1024"])).is_err());
        assert!(parse(&args(&["timing", "a", "--tlb", "--tlb-walk-latency", "0"])).is_err());
        assert!(parse(&args(&["timing", "a", "--multihart", "0"])).is_err());
        assert!(parse(&args(&["timing", "a", "--multihart", "9"])).is_err());
        assert!(
            parse(&args(&[
                "timing",
                "a",
                "--multihart",
                "2",
                "--shared-ports",
                "0"
            ]))
            .is_err()
        );

        // --print-config reports the enabled toggles and their resolved parameters.
        let Command::PrintConfig(entries) = parse_with_config(
            &args(&[
                "timing",
                "guest.elf",
                "--store-buffer",
                "3",
                "--tlb",
                "--multihart",
                "2",
            ]),
            &Config::default(),
            true,
        )
        .unwrap() else {
            panic!("expected print-config");
        };
        let get = |key: &str| {
            entries
                .iter()
                .find_map(|(k, v)| (*k == key).then(|| v.clone()))
                .unwrap()
        };
        assert_eq!(get("hazards"), "on");
        assert_eq!(get("store_buffer"), "3");
        assert_eq!(get("store_forwarding"), "false");
        assert_eq!(get("memory_ports"), "0");
        assert_eq!(get("tlb"), "on");
        assert_eq!(get("tlb_entries"), "16");
        assert_eq!(get("contention"), "on");
        assert_eq!(get("harts"), "2");
        assert_eq!(get("shared_ports"), "1");
    }

    #[test]
    fn parses_cache_dimension_flags_and_rejects_invalid_combinations() {
        let Command::Timing(default_timing) = parse(&args(&["timing", "guest.elf"])).unwrap()
        else {
            panic!("expected timing");
        };
        let memory = &default_timing.config.memory;
        assert_eq!(memory.l1i.tag_latency, 1);
        assert_eq!(memory.l1i.data_latency, 1);
        assert_eq!(memory.l1i.response_latency, 0);
        assert!(!memory.l1i.sequential_access);
        assert_eq!(memory.l1i.replacement, timing::ReplacementPolicy::Lru);
        assert_eq!(memory.l1i.prefetch.kind, timing::PrefetchKind::None);
        assert!(memory.l1i.write_allocate);
        assert!(!memory.l1i.writeback_clean);
        assert_eq!(memory.l1i.mshrs, 0);
        assert_eq!(memory.l1i.tgts_per_mshr, 0);
        assert_eq!(memory.memory_channels, 1);
        assert_eq!(memory.memory_bus_bytes, 8);
        assert_eq!(memory.l1i.hit_latency(), 1);

        let Command::Timing(timing) = parse(&args(&[
            "timing",
            "guest.elf",
            "--l1-sequential",
            "--l2-response-latency",
            "3",
            "--l2-prefetch",
            "stride",
            "--prefetch-degree",
            "4",
            "--prefetch-distance",
            "1",
            "--prefetch-on-miss",
            "--no-prefetch-on-inst",
            "--replacement",
            "fifo",
            "--no-write-allocate",
            "--writeback-clean",
            "--l1-mshrs",
            "2",
            "--mshr-targets",
            "4",
            "--memory-channels",
            "2",
            "--memory-bus-bytes",
            "16",
        ]))
        .unwrap() else {
            panic!("expected timing");
        };
        let l1i = timing.config.memory.l1i;
        let l2 = timing.config.memory.l2.expect("L2 enabled by default");
        assert!(l1i.sequential_access);
        assert_eq!(l1i.hit_latency(), 2, "sequential hit = tag + data");
        assert_eq!(l2.response_latency, 3);
        assert_eq!(l2.prefetch.kind, timing::PrefetchKind::Stride);
        assert_eq!(l2.prefetch.degree, 4);
        assert_eq!(l2.prefetch.distance, 1);
        assert!(l2.prefetch.on_miss);
        assert!(!l2.prefetch.on_inst);
        assert_eq!(l1i.replacement, timing::ReplacementPolicy::Fifo);
        assert_eq!(l2.replacement, timing::ReplacementPolicy::Fifo);
        assert!(l1i.write_allocate, "read-only L1I keeps allocation");
        assert!(!timing.config.memory.l1d.write_allocate);
        assert!(l2.write_allocate, "L2 allocation is not a CLI surface");
        assert!(l2.writeback_clean);
        assert_eq!(l1i.mshrs, 2);
        assert_eq!(l1i.tgts_per_mshr, 4);
        assert_eq!(timing.config.memory.memory_channels, 2);
        assert_eq!(timing.config.memory.memory_bus_bytes, 16);

        // Next-line default degree is 1; stride default degree is 4.
        let Command::Timing(next_line) = parse(&args(&[
            "timing",
            "guest.elf",
            "--l1-prefetch",
            "next-line",
        ]))
        .unwrap() else {
            panic!("expected timing");
        };
        assert_eq!(next_line.config.memory.l1d.prefetch.degree, 1);
        let Command::Timing(stride) =
            parse(&args(&["timing", "guest.elf", "--l2-prefetch", "stride"])).unwrap()
        else {
            panic!("expected timing");
        };
        assert_eq!(stride.config.memory.l2.unwrap().prefetch.degree, 4);

        for bad in [
            vec!["timing", "a", "--prefetch-degree", "2"],
            vec!["timing", "a", "--prefetch-on-miss"],
            vec!["timing", "a", "--no-prefetch-on-inst"],
            vec!["timing", "a", "--mshr-targets", "2"],
            vec!["timing", "a", "--l1-mshrs", "0", "--mshr-targets", "1"],
            vec!["timing", "a", "--l1-prefetch", "magic"],
            vec!["timing", "a", "--replacement", "random"],
            vec!["timing", "a", "--l2-sequential", "--l2-kib", "0"],
            vec!["timing", "a", "--l3-prefetch", "stride", "--l3-kib", "0"],
            vec!["timing", "a", "--l1-mshrs", "1025"],
            vec!["timing", "a", "--memory-channels", "0"],
            vec!["timing", "a", "--memory-bus-bytes", "12"],
            vec!["timing", "a", "--l1-response-latency", "100001"],
            vec![
                "timing",
                "a",
                "--l1-prefetch",
                "stride",
                "--prefetch-degree",
                "65",
            ],
        ] {
            assert!(
                parse(&args(&bad)).is_err(),
                "expected failure for {:?}",
                bad
            );
        }

        let Command::PrintConfig(entries) = parse_with_config(
            &args(&[
                "timing",
                "guest.elf",
                "--l1-prefetch",
                "stride",
                "--prefetch-degree",
                "4",
                "--replacement",
                "fifo",
                "--no-write-allocate",
                "--writeback-clean",
                "--l1-sequential",
                "--l2-response-latency",
                "3",
                "--l1-mshrs",
                "2",
                "--mshr-targets",
                "4",
                "--memory-channels",
                "2",
                "--memory-bus-bytes",
                "16",
            ]),
            &Config::default(),
            true,
        )
        .unwrap() else {
            panic!("expected print-config");
        };
        let get = |key: &str| {
            entries
                .iter()
                .find_map(|(k, v)| (*k == key).then(|| v.clone()))
                .unwrap()
        };
        assert_eq!(get("cache_extensions"), "on");
        assert_eq!(get("replacement"), "fifo");
        assert_eq!(get("write_allocate"), "false");
        assert_eq!(get("writeback_clean"), "true");
        assert_eq!(get("l1_sequential"), "true");
        assert_eq!(get("l2_response_latency"), "3");
        assert_eq!(get("l1_prefetch"), "stride");
        assert_eq!(get("prefetch_degree"), "4");
        assert_eq!(get("prefetch_on_miss"), "false");
        assert_eq!(get("prefetch_on_inst"), "true");
        assert_eq!(get("l1_mshrs"), "2");
        assert_eq!(get("mshr_targets"), "4");
        assert_eq!(get("memory_channels"), "2");
        assert_eq!(get("memory_bus_bytes"), "16");
    }

    #[test]
    fn rejects_zero_ways_for_every_level_without_panicking() {
        for (argv, expected) in [
            (
                vec!["timing", "guest.elf", "--l1-ways", "0"],
                "--l1-ways: must be > 0",
            ),
            (
                vec!["timing", "guest.elf", "--l2-kib", "256", "--l2-ways", "0"],
                "--l2-ways: must be > 0",
            ),
            (
                vec!["timing", "guest.elf", "--l3-kib", "1024", "--l3-ways", "0"],
                "--l3-ways: must be > 0",
            ),
            (
                vec![
                    "timing",
                    "guest.elf",
                    "--timing-profile",
                    "prefetch-nextline",
                    "--l1-ways",
                    "0",
                ],
                "--l1-ways: must be > 0",
            ),
        ] {
            let error = match parse(&args(&argv)) {
                Ok(_) => panic!("expected --*-ways 0 to fail for {argv:?}"),
                Err(error) => error,
            };
            assert_eq!(error, expected);
        }
    }

    #[test]
    fn parses_named_timing_profiles_and_gates_them_by_accuracy() {
        let Command::Timing(default_named) = parse(&args(&[
            "timing",
            "guest.elf",
            "--timing-profile",
            "default",
        ]))
        .unwrap() else {
            panic!("expected timing");
        };
        assert_eq!(default_named.config, TimingConfig::default());

        let Command::Timing(nextline) = parse(&args(&[
            "timing",
            "guest.elf",
            "--timing-profile",
            "prefetch-nextline",
        ]))
        .unwrap() else {
            panic!("expected timing");
        };
        assert_eq!(
            nextline.config.memory.l1d.prefetch.kind,
            timing::PrefetchKind::NextLine
        );
        assert_eq!(nextline.config.memory.l1d.prefetch.degree, 2);
        assert!(nextline.config.memory.l1d.prefetch.on_miss);
        assert!(nextline.config.queue.is_none());

        let Command::Timing(pinned) = parse(&args(&[
            "timing",
            "guest.elf",
            "--timing-profile",
            "pinned-gem5-classic",
            "--accuracy",
            "timing",
        ]))
        .unwrap() else {
            panic!("expected timing");
        };
        let l2 = pinned.config.memory.l2.unwrap();
        assert_eq!(l2.ways, 4);
        assert_eq!(l2.tag_latency, 10);
        assert_eq!(l2.mshrs, 20);
        assert_eq!(l2.tgts_per_mshr, 12);
        assert_eq!(pinned.config.memory.l1d.response_latency, 1);

        assert!(parse(&args(&["timing", "a", "--timing-profile", "unknown"])).is_err());
        assert!(
            parse(&args(&[
                "timing",
                "a",
                "--timing-profile",
                "prefetch-nextline",
                "--l1-latency",
                "2"
            ]))
            .is_err()
        );
        assert!(
            parse(&args(&[
                "timing",
                "a",
                "--timing-profile",
                "prefetch-nextline",
                "--queue"
            ]))
            .is_err()
        );
        assert!(
            parse(&args(&[
                "timing",
                "a",
                "--timing-profile",
                "prefetch-nextline",
                "--accuracy",
                "state"
            ]))
            .is_err()
        );
        assert!(
            parse(&args(&[
                "timing",
                "a",
                "--timing-profile",
                "prefetch-nextline",
                "--accuracy",
                "timing",
                "--speed",
                "relaxed"
            ]))
            .is_err()
        );
        assert!(
            parse(&args(&[
                "timing",
                "a",
                "--timing-profile",
                "default",
                "--timing-profile",
                "default"
            ]))
            .is_err()
        );

        let Command::PrintConfig(entries) = parse_with_config(
            &args(&[
                "timing",
                "guest.elf",
                "--timing-profile",
                "prefetch-nextline",
            ]),
            &Config::default(),
            true,
        )
        .unwrap() else {
            panic!("expected print-config");
        };
        let get = |key: &str| {
            entries
                .iter()
                .find_map(|(k, v)| (*k == key).then(|| v.clone()))
                .unwrap()
        };
        assert_eq!(get("timing_profile"), "prefetch-nextline");
        assert_eq!(get("queue"), "off");
        assert_eq!(get("cache_extensions"), "on");
        assert_eq!(get("l1_prefetch"), "next-line");
        assert_eq!(get("l1_prefetch_degree"), "2");
        assert_eq!(get("l1_prefetch_on_miss"), "true");
        assert_eq!(get("l2_prefetch"), "next-line");
    }

    #[test]
    fn print_config_reports_resolved_named_profile_cache_parameters() {
        let entries_for = |profile: &str| {
            let Command::PrintConfig(entries) = parse_with_config(
                &args(&["timing", "guest.elf", "--timing-profile", profile]),
                &Config::default(),
                true,
            )
            .unwrap() else {
                panic!("expected print-config");
            };
            entries
        };
        let get = |entries: &[(&'static str, String)], key: &str| {
            entries
                .iter()
                .find_map(|(k, v)| (*k == key).then(|| v.clone()))
        };

        let default_entries = entries_for("default");
        assert_eq!(
            get(&default_entries, "cache_extensions"),
            None,
            "default profile keeps the default print-config rows"
        );

        let pinned = entries_for("pinned-gem5-classic");
        assert_eq!(get(&pinned, "cache_extensions").as_deref(), Some("on"));
        assert_eq!(get(&pinned, "l1_mshrs").as_deref(), Some("16"));
        assert_eq!(get(&pinned, "l1_mshr_targets").as_deref(), Some("20"));
        assert_eq!(get(&pinned, "l1_response_latency").as_deref(), Some("1"));
        assert_eq!(get(&pinned, "l1_prefetch").as_deref(), Some("stride"));
        assert_eq!(get(&pinned, "l1_prefetch_degree").as_deref(), Some("4"));
        assert_eq!(
            get(&pinned, "l1_prefetch_on_inst").as_deref(),
            Some("false")
        );
        assert_eq!(get(&pinned, "l2_ways").as_deref(), Some("4"));
        assert_eq!(get(&pinned, "l2_tag_latency").as_deref(), Some("10"));
        assert_eq!(get(&pinned, "l2_data_latency").as_deref(), Some("10"));
        assert_eq!(get(&pinned, "l2_response_latency").as_deref(), Some("1"));
        assert_eq!(get(&pinned, "l2_mshrs").as_deref(), Some("20"));
        assert_eq!(get(&pinned, "l2_mshr_targets").as_deref(), Some("12"));
        assert_eq!(get(&pinned, "l2_prefetch").as_deref(), Some("stride"));
        assert_eq!(get(&pinned, "l3_kib").as_deref(), Some("0"));
        assert_eq!(
            get(&pinned, "l1_ways"),
            None,
            "unchanged geometry stays hidden"
        );

        // The diff helper also reports L1I/L1D asymmetry and global policy switches.
        let mut memory = MemoryHierarchyConfig::default();
        memory.l1d.write_allocate = false;
        memory.l1i.ways = 4;
        memory.l1d.prefetch.on_read = false;
        memory.l2 = None;
        memory.l3.as_mut().expect("default L3").writeback_clean = true;
        memory.memory_channels = 2;
        let resolved = resolved_profile_cache_entries(&memory);
        assert_eq!(get(&resolved, "write_allocate").as_deref(), Some("false"));
        assert_eq!(get(&resolved, "writeback_clean").as_deref(), Some("true"));
        assert_eq!(get(&resolved, "memory_channels").as_deref(), Some("2"));
        assert_eq!(get(&resolved, "l1i_ways").as_deref(), Some("4"));
        assert_eq!(
            get(&resolved, "l1d_prefetch_on_read").as_deref(),
            Some("false")
        );
        assert_eq!(get(&resolved, "l2_kib").as_deref(), Some("0"));
    }

    #[test]
    fn parses_board_option() {
        let Command::Run(run) = parse(&args(&["run", "guest.elf", "--board", "virt-1g"])).unwrap()
        else {
            panic!("expected run");
        };
        assert_eq!(run.board, BoardSpec::virt_1g());
        assert_eq!(run.board.ram[0].size, machine::VIRT_1G_RAM_SIZE);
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
        assert_eq!(boot.initrd, Some(PathBuf::from("rootfs.cpio.gz")));
        assert_eq!(boot.workload, None);
        assert_eq!(boot.append, "console=ttyS0 rdinit=/init");
        assert_eq!(boot.board, BoardSpec::virt_1g());
        assert_eq!(boot.max_steps, 200_000_000);
        assert_eq!(boot.stop_marker, "Run /init as init process");
        assert_eq!(boot.checkpoint_in, None);
        assert_eq!(boot.checkpoint_out, None);
        assert_eq!(boot.checkpoint_at, None);
        assert_eq!(boot.dump, None);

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
            "virt",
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
        assert_eq!(boot.board, BoardSpec::virt());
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
        assert_eq!(run.board.ram, BoardSpec::virt().ram);
        let Command::Run(run) = parse(&args(&[
            "run",
            "guest.elf",
            "--harts",
            "2",
            "--board",
            "virt-1g",
        ]))
        .unwrap() else {
            panic!("expected run");
        };
        assert_eq!(run.board.harts, 2);
        assert_eq!(run.board.name, "virt-1g");

        // boot smp defaults to 2 harts; linux defaults to 1; both accept --harts overrides.
        let Command::Boot(boot) = parse(&args(&[
            "boot", "smp", "--bios", "f", "--kernel", "k", "--initrd", "i",
        ]))
        .unwrap() else {
            panic!("expected boot");
        };
        assert_eq!(boot.board.harts, 2);
        assert_eq!(boot.board, BoardSpec::virt_1g().with_harts(2));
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
    fn boot_workload_manifest_resolves_entry() {
        let dir = std::env::temp_dir().join(format!("simir-manifest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = dir.join("workloads.manifest");
        std::fs::write(
            &manifest,
            "[base]\n\
             append = console=ttyS0 root=/dev/vda rw init=/init simir.workload=base\n\
             stop_marker = SIMIR_BOOT_OK\n\
             markers = SIMIR_BOOT_OK\n\
             \n\
             [kvm]\n\
             board = virt-hypervisor-aia-1g\n\
             profile = hypervisor-aia\n\
             append = console=ttyS0 root=/dev/vda rw init=/init simir.workload=kvm\n\
             stop_marker = SIMIR_WORKLOAD_DONE kvm\n\
             markers = SIMIR_KVM_HOST_DONE\n\
             rootfs = none\n",
        )
        .unwrap();
        let rootfs = dir.join("rootfs.ext4");
        std::fs::write(&rootfs, b"x").unwrap();
        let m = manifest.to_str().unwrap();
        let r = rootfs.to_str().unwrap();

        let Command::Boot(boot) = parse(&args(&[
            "boot",
            "linux",
            "--bios",
            "b",
            "--kernel",
            "k",
            "--workload",
            "base",
            "--manifest",
            m,
            "--rootfs",
            r,
        ]))
        .unwrap() else {
            panic!("expected boot");
        };
        assert_eq!(boot.workload.as_deref(), Some("base"));
        assert_eq!(boot.initrd, None);
        assert_eq!(boot.board.name, "virt-1g");
        assert_eq!(
            boot.append,
            "console=ttyS0 root=/dev/vda rw init=/init simir.workload=base"
        );
        assert_eq!(boot.stop_marker, "SIMIR_BOOT_OK");
        assert_eq!(boot.backends.len(), 1);
        assert_eq!(boot.backends[0].selector, "/soc/virtio_mmio@10001000");

        let Command::Boot(kvm) = parse(&args(&[
            "boot",
            "linux",
            "--bios",
            "b",
            "--kernel",
            "k",
            "--workload",
            "kvm",
            "--manifest",
            m,
        ]))
        .unwrap() else {
            panic!("expected boot");
        };
        assert_eq!(kvm.board.name, "virt-hypervisor-aia-1g");
        assert_eq!(
            kvm.board.default_profile,
            ProfileArg::HypervisorAia.profile()
        );
        assert_eq!(kvm.stop_marker, "SIMIR_WORKLOAD_DONE kvm");
        assert!(kvm.backends.is_empty());

        let err = parse(&args(&[
            "boot",
            "linux",
            "--bios",
            "b",
            "--kernel",
            "k",
            "--workload",
            "base",
            "--manifest",
            m,
        ]))
        .unwrap_err();
        assert!(err.contains("requires --rootfs"), "{err}");
        let err = parse(&args(&[
            "boot",
            "linux",
            "--bios",
            "b",
            "--kernel",
            "k",
            "--workload",
            "nope",
            "--manifest",
            m,
        ]))
        .unwrap_err();
        assert!(err.contains("unknown workload"), "{err}");
        let err = parse(&args(&[
            "boot",
            "linux",
            "--bios",
            "b",
            "--kernel",
            "k",
            "--manifest",
            m,
        ]))
        .unwrap_err();
        assert!(err.contains("--manifest requires --workload"), "{err}");
        let err = parse(&args(&[
            "boot", "linux", "--bios", "b", "--kernel", "k", "--rootfs", r,
        ]))
        .unwrap_err();
        assert!(err.contains("--rootfs requires --workload"), "{err}");
        let err = parse(&args(&[
            "boot",
            "linux",
            "--bios",
            "b",
            "--kernel",
            "k",
            "--workload",
            "kvm",
            "--manifest",
            m,
            "--rootfs",
            r,
        ]))
        .unwrap_err();
        assert!(err.contains("does not take --rootfs"), "{err}");

        // CLI explicit flags override manifest values.
        let Command::Boot(boot) = parse(&args(&[
            "boot",
            "linux",
            "--bios",
            "b",
            "--kernel",
            "k",
            "--workload",
            "base",
            "--manifest",
            m,
            "--rootfs",
            r,
            "--stop-marker",
            "OVERRIDE",
            "--append",
            "custom",
        ]))
        .unwrap() else {
            panic!("expected boot");
        };
        assert_eq!(boot.stop_marker, "OVERRIDE");
        assert_eq!(boot.append, "custom");
        std::fs::remove_dir_all(&dir).unwrap();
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

    fn accel_of(command: &Command) -> &AccelArgs {
        match command {
            Command::Run(a) => &a.accel,
            Command::Timing(a) => &a.accel,
            Command::Boot(a) => &a.accel,
            Command::Debug(a) => &a.accel,
            _ => panic!("unexpected command"),
        }
    }

    #[test]
    fn accuracy_speed_words_auto_select_and_reject_impossible_pairs() {
        // Omitted flags: canonical reference + timing (L1 byte-identical default).
        let run = parse(&args(&["run", "guest.elf"])).unwrap();
        let accel = accel_of(&run);
        assert_eq!(
            (accel.accuracy, accel.speed, accel.leaves),
            (Accuracy::Timing, Speed::Reference, AccelLeaves::NONE)
        );
        // Only accuracy: fastest speed preserving the floor.
        for (word, want_acc, want_speed) in [
            ("timing", Accuracy::Timing, Speed::Semantic),
            ("events", Accuracy::Events, Speed::Semantic),
            ("state", Accuracy::State, Speed::Relaxed),
        ] {
            let parsed = parse(&args(&["run", "guest.elf", "--accuracy", word])).unwrap();
            let accel = accel_of(&parsed);
            assert_eq!(accel.accuracy, want_acc, "{word}");
            assert_eq!(accel.speed, want_speed, "{word}");
        }
        // Only speed: strongest accuracy the speed supports.
        for (word, want_acc, want_leaves) in [
            ("reference", Accuracy::Timing, AccelLeaves::NONE),
            ("semantic", Accuracy::Timing, AccelLeaves::SEMANTIC),
            ("relaxed", Accuracy::State, AccelLeaves::RELAXED),
            ("native", Accuracy::State, AccelLeaves::NATIVE),
        ] {
            let parsed = parse(&args(&["run", "guest.elf", "--speed", word])).unwrap();
            let accel = accel_of(&parsed);
            assert_eq!(accel.accuracy, want_acc, "{word}");
            assert_eq!(accel.leaves, want_leaves, "{word}");
        }
        // Impossible pairs and native speed fail with the reason.
        for argv in [
            vec![
                "run",
                "guest.elf",
                "--accuracy",
                "timing",
                "--speed",
                "relaxed",
            ],
            vec![
                "run",
                "guest.elf",
                "--accuracy",
                "events",
                "--speed",
                "relaxed",
            ],
            vec![
                "run",
                "guest.elf",
                "--accuracy",
                "timing",
                "--speed",
                "native",
            ],
            vec![
                "run",
                "guest.elf",
                "--accuracy",
                "events",
                "--speed",
                "native",
            ],
        ] {
            let err = parse(&args(&argv)).unwrap_err();
            assert!(
                err.contains("incompatible") || err.contains("unavailable"),
                "{argv:?}: {err}"
            );
        }
        // Timing command requires timing accuracy.
        let err = parse(&args(&["timing", "guest.elf", "--accuracy", "state"])).unwrap_err();
        assert!(err.contains("timing surface requires accuracy"), "{err}");
        // Trace options require events accuracy.
        let err = parse(&args(&[
            "run",
            "guest.elf",
            "--accuracy",
            "state",
            "--events-out",
            "e",
        ]))
        .unwrap_err();
        assert!(err.contains("events surface requires accuracy"), "{err}");
        // Relaxed keeps checkpoint and debug gdb.
        for argv in [
            vec![
                "run",
                "guest.elf",
                "--speed",
                "relaxed",
                "--checkpoint-out",
                "c",
            ],
            vec!["debug", "gdb", "guest.elf", "--speed", "relaxed"],
            vec![
                "boot", "linux", "--bios", "f", "--kernel", "k", "--initrd", "i", "--speed",
                "relaxed",
            ],
        ] {
            let parsed = parse(&args(&argv)).unwrap();
            assert_eq!(accel_of(&parsed).speed, Speed::Relaxed, "{argv:?}");
        }
        // Unknown words/leaves fail closed.
        for argv in [
            vec!["run", "guest.elf", "--accuracy", "fast"],
            vec!["run", "guest.elf", "--speed", "fast"],
            vec!["run", "guest.elf", "--accel", "nope"],
            vec!["run", "guest.elf", "--accel", "intra-machine-mt"],
            vec!["run", "guest.elf", "--no-accel", "nope"],
        ] {
            assert!(parse(&args(&argv)).is_err(), "{argv:?}");
        }
        let parsed = parse(&args(&["run", "guest.elf", "--accel", "dbt"])).unwrap();
        let accel = accel_of(&parsed);
        assert_eq!(accel.speed, Speed::Native);
        assert_eq!(accel.accuracy, Accuracy::State);
        assert!(accel.leaves.contains(AccelLeaves::NATIVE_DBT));
    }

    #[test]
    fn leaf_tuning_raises_speed_and_lowers_accuracy_with_notice() {
        // Semantic leaf on the reference default raises speed only.
        let run = parse(&args(&["run", "guest.elf", "--accel", "ram-page-cache"])).unwrap();
        let accel = accel_of(&run);
        assert_eq!(accel.speed, Speed::Semantic);
        assert_eq!(accel.accuracy, Accuracy::Timing);
        assert!(accel.leaves.contains(AccelLeaves::RAM_PAGE_CACHE));
        assert!(!accel.leaves.contains(AccelLeaves::IRQ_CACHE));
        assert_eq!(accel.notices.len(), 1);
        assert!(accel.notices[0].contains("raises speed reference -> semantic"));

        // Relaxed leaf lowers timing accuracy to state with a notice.
        let run = parse(&args(&[
            "run",
            "guest.elf",
            "--accel",
            "wfi-idle-fast-forward",
        ]))
        .unwrap();
        let accel = accel_of(&run);
        assert_eq!(accel.speed, Speed::Relaxed);
        assert_eq!(accel.accuracy, Accuracy::State);
        assert!(accel.leaves.contains(AccelLeaves::WFI_IDLE));
        assert!(accel.notices[0].contains("accuracy timing -> state"));

        // --no-accel removes an individual leaf from the speed default set.
        let run = parse(&args(&[
            "run",
            "guest.elf",
            "--speed",
            "semantic",
            "--no-accel",
            "irq-cache",
            "--no-accel",
            "hostsimd",
        ]))
        .unwrap();
        let accel = accel_of(&run);
        assert_eq!(accel.speed, Speed::Semantic);
        assert!(!accel.leaves.contains(AccelLeaves::IRQ_CACHE));
        assert!(!accel.leaves.contains(AccelLeaves::HOST_SIMD));
        assert!(accel.leaves.contains(AccelLeaves::RAM_PAGE_CACHE));
        assert_eq!(
            accel.leaves_text(),
            "ram-page-cache,effects-fusion,direct-memory"
        );

        // A relaxed leaf on the timing command cannot lower below the timing surface.
        let err = parse(&args(&[
            "timing",
            "guest.elf",
            "--accel",
            "wfi-idle-fast-forward",
        ]))
        .unwrap_err();
        assert!(err.contains("timing surface requires accuracy"), "{err}");
    }

    #[test]
    fn print_config_reports_two_axis_fields() {
        let config = Config::default();
        let Command::PrintConfig(entries) = parse_with_config(
            &args(&[
                "run",
                "guest.elf",
                "--speed",
                "semantic",
                "--no-accel",
                "irq-cache",
                "--events-out",
                "e",
            ]),
            &config,
            true,
        )
        .unwrap() else {
            panic!("expected print-config");
        };
        let get = |key: &str| {
            entries
                .iter()
                .find_map(|(k, v)| (*k == key).then(|| v.clone()))
                .unwrap()
        };
        assert_eq!(get("accuracy"), "timing");
        assert_eq!(get("speed"), "semantic");
        assert!(!get("leaves").contains("irq-cache"));
        assert_eq!(get("surfaces"), "events");

        let Command::PrintConfig(entries) =
            parse_with_config(&args(&["timing", "guest.elf"]), &config, true).unwrap()
        else {
            panic!("expected print-config");
        };
        let get = |key: &str| {
            entries
                .iter()
                .find_map(|(k, v)| (*k == key).then(|| v.clone()))
                .unwrap()
        };
        assert_eq!(get("accuracy"), "timing");
        assert_eq!(get("speed"), "reference");
        assert_eq!(get("leaves"), "none");
        assert_eq!(get("surfaces"), "timing");
    }

    #[test]
    fn parses_profile_and_debug_symbols() {
        let base = isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        let sstc = isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm();
        let svadu = isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu();
        for (arg, want) in [("sstc", sstc), ("svadu", svadu)] {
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
        let Command::Run(run) = parse(&args(&["run", "guest.elf", "--profile", "base"])).unwrap()
        else {
            panic!("expected run");
        };
        assert_eq!(run.board.default_profile, base);
        // --profile combines with --dtb and --harts; default stays base.
        let Command::Run(run) = parse(&args(&[
            "run",
            "guest.elf",
            "--dtb",
            "b.dtb",
            "--profile",
            "sstc",
        ]))
        .unwrap() else {
            panic!("expected run");
        };
        assert_eq!(run.board.default_profile, sstc);
        assert!(parse(&args(&["run", "guest.elf", "--profile", "y2"])).is_err());
        assert!(parse(&args(&["run", "guest.elf", "--profile"])).is_err());
        assert!(parse(&args(&["debug", "gdb", "a", "--profile", "nope"])).is_err());

        // --profile aia selects the AIA board preset unless --board is explicit.
        let aia_profile = machine::board::aia_profile();
        let aia_board = BoardSpec::virt_aia();
        let aia_1g = BoardSpec::virt_aia_1g();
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
                "virt",
            ]))
            .is_err()
        );
        assert!(
            parse(&args(&[
                "run",
                "guest.elf",
                "--profile",
                "base",
                "--board",
                "virt-aia",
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
                "virt",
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
                "virt",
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
                "virt-1g",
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
    fn parses_hypervisor_profile_for_all_commands() {
        let h = isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_h();
        assert!(h.contains(isa::Extension::H));
        for argv in [
            vec!["run", "guest.elf", "--profile", "hypervisor"],
            vec!["timing", "guest.elf", "--profile", "hypervisor"],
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
                "hypervisor",
            ],
            vec!["debug", "gdb", "guest.elf", "--profile", "hypervisor"],
        ] {
            let parsed = parse(&args(&argv)).unwrap();
            let board = match &parsed {
                Command::Run(a) => &a.board,
                Command::Timing(a) => &a.board,
                Command::Boot(a) => &a.board,
                Command::Debug(a) => &a.board,
                other => panic!("unexpected command: {other:?}"),
            };
            assert_eq!(
                board.default_profile, h,
                "--profile hypervisor for {argv:?}"
            );
            // --profile hypervisor keeps the non-AIA virt board (PLIC, no IMSIC/APLIC).
            assert!(!board.devices.iter().any(|d| matches!(
                d,
                machine::board::DeviceSpec::Imsic { .. } | machine::board::DeviceSpec::Aplic { .. }
            )));
        }
        let Command::Run(run) = parse(&args(&[
            "run",
            "guest.elf",
            "--profile",
            "hypervisor",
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
                "hypervisor",
                "--board",
                "virt-aia",
            ]))
            .is_err()
        );
    }

    #[test]
    fn parses_hypervisor_aia_profile_for_all_commands() {
        let hypervisor_aia_profile = machine::board::hypervisor_aia_profile();
        assert!(hypervisor_aia_profile.contains(isa::Extension::H));
        assert!(hypervisor_aia_profile.contains(isa::Extension::Smaia));
        assert!(hypervisor_aia_profile.contains(isa::Extension::Ssaia));
        let board = BoardSpec::virt_hypervisor_aia();
        let board_1g = BoardSpec::virt_hypervisor_aia_1g();
        for (argv, want_board) in [
            (
                vec!["run", "guest.elf", "--profile", "hypervisor-aia"],
                board.clone(),
            ),
            (
                vec!["timing", "guest.elf", "--profile", "hypervisor-aia"],
                board.clone(),
            ),
            (
                vec!["debug", "gdb", "guest.elf", "--profile", "hypervisor-aia"],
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
                    "hypervisor-aia",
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
            assert_eq!(got, &want_board, "--profile hypervisor-aia for {argv:?}");
            assert_eq!(got.default_profile, hypervisor_aia_profile);
        }
        let Command::Run(run) = parse(&args(&[
            "run",
            "guest.elf",
            "--profile",
            "hypervisor-aia",
            "--harts",
            "2",
        ]))
        .unwrap() else {
            panic!("expected run");
        };
        assert_eq!(run.board.harts, 2);
        run.board.validate().unwrap();
        // hypervisor-aia requires Ssaia, so the non-AIA virt board and the plain H
        // profile with the hypervisor-aia board both fail closed at parse time.
        assert!(
            parse(&args(&[
                "run",
                "guest.elf",
                "--profile",
                "hypervisor",
                "--board",
                "virt-hypervisor-aia",
            ]))
            .is_err()
        );
        assert!(
            parse(&args(&[
                "run",
                "guest.elf",
                "--profile",
                "hypervisor-aia",
                "--board",
                "virt",
            ]))
            .is_err()
        );
        // The GEILEN=7 presets are opt-in boards selected with the hypervisor-aia profile.
        for (argv, want) in [
            (
                vec![
                    "run",
                    "guest.elf",
                    "--profile",
                    "hypervisor-aia",
                    "--board",
                    "virt-hypervisor-aia-geilen7",
                ],
                BoardSpec::virt_hypervisor_aia_geilen7(),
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
                    "hypervisor-aia",
                    "--board",
                    "virt-hypervisor-aia-geilen7-1g",
                ],
                BoardSpec::virt_hypervisor_aia_geilen7_1g(),
            ),
        ] {
            let parsed = parse(&args(&argv)).unwrap();
            let got = match &parsed {
                Command::Run(a) => &a.board,
                Command::Boot(a) => &a.board,
                other => panic!("unexpected command: {other:?}"),
            };
            assert_eq!(got, &want);
            assert_eq!(got.default_profile, hypervisor_aia_profile);
            assert_eq!(got.s_imsic_geilen(), 7);
        }
        assert!(
            parse(&args(&[
                "run",
                "guest.elf",
                "--profile",
                "hypervisor",
                "--board",
                "virt-hypervisor-aia-geilen7",
            ]))
            .is_err()
        );
    }

    #[test]
    fn parses_opt_in_pcie_boards_without_changing_aia_defaults() {
        for (argv, want) in [
            (
                vec![
                    "run",
                    "guest.elf",
                    "--profile",
                    "aia",
                    "--board",
                    "virt-aia-pcie",
                ],
                BoardSpec::virt_aia_pcie(),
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
                    "--board",
                    "virt-aia-pcie-1g",
                ],
                BoardSpec::virt_aia_pcie_1g(),
            ),
            (
                vec![
                    "run",
                    "guest.elf",
                    "--profile",
                    "aia",
                    "--board",
                    "virt-aia-pcie-iommu",
                ],
                BoardSpec::virt_aia_pcie_iommu(),
            ),
        ] {
            let parsed = parse(&args(&argv)).unwrap();
            let got = match &parsed {
                Command::Run(a) => &a.board,
                Command::Boot(a) => &a.board,
                other => panic!("unexpected command: {other:?}"),
            };
            assert_eq!(got, &want);
            assert_eq!(got.pcie, want.pcie);
            assert_eq!(got.iommu, want.iommu);
            assert!(got.pcie.is_some());
        }
        let parsed = parse(&args(&["run", "guest.elf", "--profile", "aia"])).unwrap();
        let got = match &parsed {
            Command::Run(a) => &a.board,
            other => panic!("unexpected command: {other:?}"),
        };
        assert_eq!(got, &BoardSpec::virt_aia());
        assert_eq!(got.pcie, None);
        assert_eq!(got.iommu, None);
    }

    #[test]
    fn parses_rvv_profile_for_all_commands() {
        let rvv =
            isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_zve64x();
        assert!(rvv.contains(isa::Extension::Zve64x));
        assert_eq!(rvv.bits(), 0x47fff);
        for argv in [
            vec!["run", "guest.elf", "--profile", "rvv"],
            vec!["timing", "guest.elf", "--profile", "rvv"],
            vec!["debug", "gdb", "guest.elf", "--profile", "rvv"],
        ] {
            let parsed = parse(&args(&argv)).unwrap();
            let board = match &parsed {
                Command::Run(a) => &a.board,
                Command::Timing(a) => &a.board,
                Command::Debug(a) => &a.board,
                other => panic!("unexpected command: {other:?}"),
            };
            // rvv keeps the non-AIA virt board (PLIC, no IMSIC/APLIC).
            assert_eq!(board.name, "virt", "--profile rvv for {argv:?}");
            assert_eq!(board.default_profile, rvv, "--profile rvv for {argv:?}");
            assert!(!board.devices.iter().any(|d| matches!(
                d,
                machine::board::DeviceSpec::Imsic { .. } | machine::board::DeviceSpec::Aplic { .. }
            )));
            board.validate().unwrap();
        }
        assert_eq!(
            parse_config("profile = rvv\n").unwrap().profile,
            Some(ProfileArg::Rvv)
        );
    }

    #[test]
    fn help_and_version() {
        assert_eq!(parse(&args(&["--help"])).unwrap(), Command::Help);
        assert_eq!(parse(&args(&["--version"])).unwrap(), Command::Version);
        assert_eq!(parse(&args(&[])).unwrap(), Command::Help);
        assert_eq!(parse(&args(&["timing", "--help"])).unwrap(), Command::Help);
    }

    #[test]
    fn doctor_command_parsing() {
        assert_eq!(parse(&args(&["doctor"])).unwrap(), Command::Doctor);
        assert_eq!(parse(&args(&["doctor", "--help"])).unwrap(), Command::Help);
        assert!(parse(&args(&["doctor", "--json"])).is_err());
    }

    #[test]
    fn split_globals_only_consumes_leading_flags() {
        let (globals, sub) = split_globals(&args(&[
            "--config",
            "a.conf",
            "--print-config",
            "run",
            "g.elf",
        ]))
        .unwrap();
        assert_eq!(globals.config, Some(PathBuf::from("a.conf")));
        assert!(globals.print_config);
        assert_eq!(sub, args(&["run", "g.elf"]));

        let (globals, sub) = split_globals(&args(&["run", "g.elf", "--config", "a.conf"])).unwrap();
        assert!(globals.config.is_none());
        assert!(!globals.print_config);
        assert_eq!(sub, args(&["run", "g.elf", "--config", "a.conf"]));

        assert!(split_globals(&args(&["--config"])).is_err());
        assert!(split_globals(&args(&["--config", "a", "--config", "b"])).is_err());
        assert!(split_globals(&args(&["--print-config", "--print-config"])).is_err());
    }

    #[test]
    fn parse_config_accepts_flat_key_value_and_comments() {
        let cfg = parse_config(
            "# defaults\n\nboard = virt-1g\nprofile=sstc\nharts = 3\nmax_steps=123\n\
             stop_marker=READY\nappend = console=ttyS0 debug\n",
        )
        .unwrap();
        assert_eq!(cfg.board, Some(BoardSpec::virt_1g()));
        assert_eq!(cfg.profile, Some(ProfileArg::Sstc));
        assert_eq!(cfg.harts, Some(3));
        assert_eq!(cfg.max_steps, Some(123));
        assert_eq!(cfg.stop_marker.as_deref(), Some("READY"));
        assert_eq!(cfg.append.as_deref(), Some("console=ttyS0 debug"));
        assert_eq!(parse_config("").unwrap(), Config::default());
    }

    #[test]
    fn parse_config_fails_closed() {
        for (text, needle) in [
            ("board", "line 1: expected key=value"),
            ("=x", "line 1: empty key"),
            ("board =", "line 1: empty value for 'board'"),
            ("board nope", "line 1: expected key=value"),
            ("board = nope", "line 1: board: unknown board 'nope'"),
            ("profile = nope", "line 1: profile: expected base"),
            ("harts = 0", "line 1: harts: must be in 1..=8"),
            ("harts = nine", "line 1: harts: bad number"),
            ("max_steps = 0", "line 1: max_steps: must be > 0"),
            ("max_steps = -1", "line 1: max_steps: bad number"),
            (
                "board = virt\nboard = virt-1g",
                "line 2: duplicate key 'board'",
            ),
            (
                "profile = sstc\nprofile = svadu",
                "line 2: duplicate key 'profile'",
            ),
            ("harts = 1\nharts = 2", "line 2: duplicate key 'harts'"),
            (
                "max_steps = 1\nmax_steps = 2",
                "line 2: duplicate key 'max_steps'",
            ),
            (
                "stop_marker = a\nstop_marker = b",
                "line 2: duplicate key 'stop_marker'",
            ),
            ("append = a\nappend = b", "line 2: duplicate key 'append'"),
            ("unknown = 1", "unknown key 'unknown'"),
        ] {
            let error = parse_config(text).unwrap_err();
            assert!(error.contains(needle), "{text:?} -> {error}");
        }
    }

    #[test]
    fn config_defaults_apply_and_cli_overrides() {
        let cfg =
            parse_config("board = virt-1g\nprofile = sstc\nharts = 3\nmax_steps = 123\n").unwrap();
        let Command::Run(run) =
            parse_with_config(&args(&["run", "guest.elf"]), &cfg, false).unwrap()
        else {
            panic!("expected run");
        };
        assert_eq!(run.board.name, "virt-1g");
        assert_eq!(run.board.harts, 3);
        assert_eq!(run.max_steps, 123);
        assert_eq!(run.board.default_profile, ProfileArg::Sstc.profile());

        let Command::Run(run) = parse_with_config(
            &args(&[
                "run",
                "guest.elf",
                "--board",
                "virt",
                "--harts",
                "2",
                "--max-steps",
                "9",
                "--profile",
                "base",
            ]),
            &cfg,
            false,
        )
        .unwrap() else {
            panic!("expected run");
        };
        assert_eq!(run.board.name, "virt");
        assert_eq!(run.board.harts, 2);
        assert_eq!(run.max_steps, 9);
        assert_eq!(run.board.default_profile, ProfileArg::Base.profile());

        // --dtb (CLI) overrides config board/harts; only explicit CLI --board/--harts conflict.
        let Command::Run(run) =
            parse_with_config(&args(&["run", "guest.elf", "--dtb", "b.dtb"]), &cfg, false).unwrap()
        else {
            panic!("expected run");
        };
        assert_eq!(run.dtb, Some(PathBuf::from("b.dtb")));

        // Config profile selects the matching default board when config sets no board.
        let cfg = parse_config("profile = aia\n").unwrap();
        let Command::Run(run) =
            parse_with_config(&args(&["run", "guest.elf"]), &cfg, false).unwrap()
        else {
            panic!("expected run");
        };
        assert_eq!(run.board.name, "virt-aia");
        assert_eq!(run.board.default_profile, ProfileArg::Aia.profile());
    }

    #[test]
    fn print_config_reports_resolved_entries() {
        let cfg = parse_config(
            "board = virt-1g\nprofile = sstc\nharts = 3\nmax_steps = 123\n\
             stop_marker = READY\nappend = console=ttyS0\n",
        )
        .unwrap();
        assert_eq!(
            parse_with_config(&args(&["run", "guest.elf", "--max-steps", "9"]), &cfg, true)
                .unwrap(),
            Command::PrintConfig(vec![
                ("board", "virt-1g".into()),
                ("profile", "sstc".into()),
                ("harts", "3".into()),
                ("max_steps", "9".into()),
                ("accuracy", "timing".into()),
                ("speed", "reference".into()),
                ("leaves", "none".into()),
                ("surfaces", "state".into()),
            ])
        );
        assert_eq!(
            parse_with_config(
                &args(&[
                    "boot", "linux", "--bios", "b", "--kernel", "k", "--initrd", "i"
                ]),
                &cfg,
                true
            )
            .unwrap(),
            Command::PrintConfig(vec![
                ("board", "virt-1g".into()),
                ("profile", "sstc".into()),
                ("harts", "3".into()),
                ("max_steps", "123".into()),
                ("stop_marker", "READY".into()),
                ("append", "console=ttyS0".into()),
                ("accuracy", "timing".into()),
                ("speed", "reference".into()),
                ("leaves", "none".into()),
                ("surfaces", "state".into()),
            ])
        );
        assert_eq!(
            parse_with_config(&args(&["debug", "gdb", "guest.elf"]), &cfg, true).unwrap(),
            Command::PrintConfig(vec![
                ("board", "virt-1g".into()),
                ("profile", "sstc".into()),
                ("harts", "3".into()),
                ("accuracy", "timing".into()),
                ("speed", "reference".into()),
                ("leaves", "none".into()),
                ("surfaces", "state".into()),
            ])
        );
        assert_eq!(
            parse_with_config(&args(&["timing", "guest.elf"]), &cfg, true).unwrap(),
            Command::PrintConfig(vec![
                ("board", "virt-1g".into()),
                ("profile", "sstc".into()),
                ("max_steps", "123".into()),
                ("queue", "off".into()),
                ("accuracy", "timing".into()),
                ("speed", "reference".into()),
                ("leaves", "none".into()),
                ("surfaces", "timing".into()),
            ])
        );
        assert_eq!(
            parse_with_config(&args(&[]), &cfg, true).unwrap(),
            Command::PrintConfig(vec![
                ("board", "virt-1g".into()),
                ("profile", "sstc".into()),
                ("harts", "3".into()),
                ("max_steps", "123".into()),
                ("stop_marker", "READY".into()),
                ("append", "console=ttyS0".into()),
            ])
        );
        assert!(parse_with_config(&args(&["doctor"]), &cfg, true).is_err());
        assert!(parse_with_config(&args(&["inspect", "dtb", "x"]), &cfg, true).is_err());
        assert!(parse_with_config(&args(&["--help"]), &cfg, true).is_err());
    }
    #[test]
    fn parses_dump_options_and_filters() {
        let run = parse(&args(&["run", "guest.elf", "--dump", "out.log"])).unwrap();
        let Command::Run(run) = run else {
            panic!("expected run");
        };
        assert_eq!(
            run.dump,
            Some(DumpArgs {
                path: PathBuf::from("out.log"),
                filter: DumpFilter {
                    layers: ALL_LAYERS,
                    categories: ALL_CATEGORIES,
                    from: None,
                    to: None,
                    sample: 1,
                },
            })
        );
        let filtered = parse(&args(&[
            "run",
            "guest.elf",
            "--dump",
            "-",
            "--dump-layer",
            "ir,dialect",
            "--dump-category",
            "decode,device",
            "--dump-from",
            "10",
            "--dump-to",
            "20",
            "--dump-sample",
            "5",
        ]))
        .unwrap();
        let Command::Run(run) = filtered else {
            panic!("expected run");
        };
        let dump = run.dump.unwrap();
        assert_eq!(dump.path, PathBuf::from("-"));
        assert_eq!(
            dump.filter.layers,
            crate::dump::LAYER_IR | crate::dump::LAYER_DIALECT
        );
        assert_eq!(
            dump.filter.categories,
            crate::dump::CAT_DECODE | crate::dump::CAT_DEVICE
        );
        assert_eq!(dump.filter.from, Some(10));
        assert_eq!(dump.filter.to, Some(20));
        assert_eq!(dump.filter.sample, 5);

        let timing = parse(&args(&["timing", "guest.elf", "--dump", "t.log"])).unwrap();
        let Command::Timing(timing) = timing else {
            panic!("expected timing");
        };
        assert!(timing.dump.is_some());

        let boot = parse(&args(&[
            "boot",
            "linux",
            "--bios",
            "fw.bin",
            "--kernel",
            "Image",
            "--initrd",
            "initrd.img",
            "--dump",
            "b.log",
            "--dump-sample",
            "7",
        ]))
        .unwrap();
        let Command::Boot(boot) = boot else {
            panic!("expected boot");
        };
        assert_eq!(boot.dump.unwrap().filter.sample, 7);
        let err = parse(&args(&[
            "boot",
            "linux",
            "--bios",
            "fw.bin",
            "--kernel",
            "Image",
            "--initrd",
            "initrd.img",
            "--harts",
            "2",
            "--dump",
            "b.log",
        ]))
        .unwrap_err();
        assert!(err.contains("single-hart boot"), "{err}");

        for bad in [
            vec!["run", "guest.elf", "--dump-layer", "ir"],
            vec!["run", "guest.elf", "--dump-category", "all"],
            vec!["run", "guest.elf", "--dump-from", "1"],
            vec!["run", "guest.elf", "--dump", "a", "--dump", "b"],
            vec!["run", "guest.elf", "--dump", "a", "--dump-layer", "bogus"],
            vec![
                "run",
                "guest.elf",
                "--dump",
                "a",
                "--dump-category",
                "bogus",
            ],
            vec![
                "run",
                "guest.elf",
                "--dump",
                "a",
                "--dump-from",
                "5",
                "--dump-to",
                "4",
            ],
        ] {
            assert!(parse(&args(&bad)).is_err(), "must reject {bad:?}");
        }
        let err = parse(&args(&[
            "run",
            "guest.elf",
            "--speed",
            "relaxed",
            "--dump",
            "a",
        ]))
        .unwrap_err();
        assert!(err.contains("events surface requires accuracy"), "{err}");
        let help = usage();
        assert!(help.contains("--dump FILE"));
        assert!(help.contains("--dump-layer LIST"));
        assert!(help.contains("--dump-category LIST"));
        assert!(help.contains("--dump-from N"));
        assert!(help.contains("--dump-sample N"));
    }
}
