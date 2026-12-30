// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Machine: hart(s) + board memory + guest exit + run loop.
//!
//! Machine owns platform policy: board validation, ELF/boot-image loading against board RAM,
//! test-exit observation/exit-code mapping and step/run accounting. Hart owns ISA semantics
//! and only sees a Bus. The board is injected data (`BoardSpec`); no QEMU-virt address is
//! hardcoded here. `Machine` is the single-hart path; `SmpMachine` runs N cooperating harts
//! over one shared memory with deterministic round-robin dispatch.

use std::fmt;

use fabric::{BackendPlan, SharedBacking};
use hart::{Bus, Hart, StepOutcome as HartStep};
use ir::event::EventSink;
use isa::Profile;

use crate::board::{BoardError, BoardSpec};
use crate::boot::{BootError, BootIdentity, BootImage, BootLayout};
use crate::checkpoint::{self, CheckpointError};
use crate::elf::{self, ElfError};
use crate::exit::test_exit_code;
use crate::host::HostPlan;
use crate::identity;
use crate::memory::{FrontendPlan, Memory};
use crate::sha256;

use super::fast;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineError {
    Board(BoardError),
    Elf(ElfError),
    Boot(BootError),
}

impl fmt::Display for MachineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MachineError::Board(e) => write!(f, "board: {e}"),
            MachineError::Elf(e) => write!(f, "{e}"),
            MachineError::Boot(e) => write!(f, "boot: {e}"),
        }
    }
}

impl std::error::Error for MachineError {}

/// Outcome of one machine step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepOutcome {
    Retired,
    Trapped,
    /// Hart halted in architectural Debug Mode (Sdext DM seam); no further steps execute
    /// until a debugger resume seam is driven externally.
    Halted,
    Exited(u32),
}

/// Outcome of a run loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunResult {
    pub exit: Option<u32>,
    pub steps: u64,
    pub traps: u64,
}

/// Cryptographic source identity bound into checkpoints: an ELF file digest for
/// ELF-loaded machines, or a boot asset identity for boot-loaded machines.
#[derive(Clone)]
enum ImageSource {
    Elf([u8; 32]),
    Boot(BootIdentity),
}

/// One hart plus its board memory.
pub struct Machine {
    hart: Hart,
    memory: Memory,
    board: BoardSpec,
    profile: Profile,
    /// Source identity bound into checkpoints (ELF SHA-256 or boot asset identity).
    source: ImageSource,
    steps: u64,
    traps: u64,
}

impl Machine {
    /// Load an ELF image into a fresh machine for `board` at its entry point, using the
    /// board's default ISA profile.
    ///
    /// Fails closed when the board is invalid, the entry or any PT_LOAD segment does not fit
    /// the board's RAM, or the image is malformed.
    pub fn new(elf_bytes: &[u8], board: &BoardSpec) -> Result<Self, MachineError> {
        Self::with_profile(elf_bytes, board.default_profile, board)
    }

    /// `new` with an explicit profile override for tests/experiments on the same board.
    pub fn with_profile(
        elf_bytes: &[u8],
        profile: Profile,
        board: &BoardSpec,
    ) -> Result<Self, MachineError> {
        let (entry, memory) = load_elf_memory(board, elf_bytes)?;
        let mut hart = Hart::new(entry, profile);
        hart.set_geilen(board.s_imsic_geilen());
        Ok(Self {
            hart,
            memory,
            board: board.clone(),
            profile,
            source: ImageSource::Elf(sha256::sha256(elf_bytes)),
            steps: 0,
            traps: 0,
        })
    }

    /// `new` with explicit cold backend bindings (console byte port, canonical blk images).
    pub fn with_backends(
        elf_bytes: &[u8],
        board: &BoardSpec,
        backends: &BackendPlan,
    ) -> Result<Self, MachineError> {
        let (entry, memory) = load_elf_memory_with(board, elf_bytes, backends)?;
        let mut hart = Hart::new(entry, board.default_profile);
        hart.set_geilen(board.s_imsic_geilen());
        Ok(Self {
            hart,
            memory,
            board: board.clone(),
            profile: board.default_profile,
            source: ImageSource::Elf(sha256::sha256(elf_bytes)),
            steps: 0,
            traps: 0,
        })
    }

    /// `with_backends` plus explicit host data-plane backends and an optional shared RAM
    /// backing (ADR 0008). Same fail-closed load rules; the host plan must pair with the
    /// plan's `VhostUser` bindings.
    pub fn with_hosts(
        elf_bytes: &[u8],
        board: &BoardSpec,
        backends: &BackendPlan,
        hosts: HostPlan,
        backing: Option<Box<dyn SharedBacking>>,
    ) -> Result<Self, MachineError> {
        let (entry, memory) =
            load_elf_memory_with_hosts(board, elf_bytes, backends, hosts, backing)?;
        let mut hart = Hart::new(entry, board.default_profile);
        hart.set_geilen(board.s_imsic_geilen());
        Ok(Self {
            hart,
            memory,
            board: board.clone(),
            profile: board.default_profile,
            source: ImageSource::Elf(sha256::sha256(elf_bytes)),
            steps: 0,
            traps: 0,
        })
    }

    /// Build a machine from boot assets at their validated boot layout: firmware at
    /// firmware base, kernel/initrd/DTB/fw_dynamic_info loaded into RAM, hart started in
    /// M-mode at the firmware entry with a0=0, a1=DTB base, a2=info base.
    pub(crate) fn from_boot(
        board: &BoardSpec,
        profile: Profile,
        layout: &BootLayout,
        image: &BootImage<'_>,
        info: &[u8],
        backends: &BackendPlan,
    ) -> Result<Self, MachineError> {
        let memory = load_boot_memory(board, layout, image, info, backends)?;
        let mut hart = Hart::new(layout.firmware.base, profile);
        hart.set_geilen(board.s_imsic_geilen());
        hart.write_register(isa::Reg::X(10), 0);
        hart.write_register(isa::Reg::X(11), layout.dtb.base);
        hart.write_register(isa::Reg::X(12), layout.info.base);
        Ok(Self {
            hart,
            memory,
            board: board.clone(),
            profile,
            source: ImageSource::Boot(BootIdentity::from_image(image)),
            steps: 0,
            traps: 0,
        })
    }

    pub fn hart(&self) -> &Hart {
        &self.hart
    }

    /// Mutable hart access for debugger register/memory edits.
    pub fn hart_mut(&mut self) -> &mut Hart {
        &mut self.hart
    }

    pub fn memory(&self) -> &Memory {
        &self.memory
    }

    pub fn memory_mut(&mut self) -> &mut Memory {
        &mut self.memory
    }

    pub fn board(&self) -> &BoardSpec {
        &self.board
    }

    pub fn profile(&self) -> Profile {
        self.profile
    }

    pub fn set_perf_tier(&mut self, tier: crate::PerfTier) {
        self.set_accel_leaves(tier.leaves());
    }

    /// Enable an explicit leaf set (ADR 0040); memory and hart leaves are derived from the
    /// same mask so `--accel`/`--no-accel` control every host fast path independently.
    pub fn set_accel_leaves(&mut self, leaves: crate::AccelLeaves) {
        self.memory.set_accel_leaves(leaves);
        self.hart
            .set_idle_detect(leaves.contains(crate::AccelLeaves::WFI_IDLE));
        self.hart
            .set_effects_fusion(leaves.contains(crate::AccelLeaves::EFFECTS_FUSION));
        self.hart
            .set_simd_kernels(leaves.contains(crate::AccelLeaves::HOST_SIMD));
        self.hart
            .set_irq_cache_leaf(leaves.contains(crate::AccelLeaves::IRQ_CACHE));
        self.hart
            .set_native_dbt(leaves.contains(crate::AccelLeaves::NATIVE_DBT));
    }

    /// Currently enabled acceleration leaves (host configuration).
    pub fn accel_leaves(&self) -> crate::AccelLeaves {
        self.memory.accel_leaves()
    }

    pub fn steps(&self) -> u64 {
        self.steps
    }

    pub fn traps(&self) -> u64 {
        self.traps
    }

    /// State accessor for the CLI/debug output.
    pub fn state(&self) -> &hart::State {
        self.hart.state()
    }

    /// SHA-256 of the loaded ELF image, or `None` when built from boot assets.
    pub fn image_sha256(&self) -> Option<[u8; 32]> {
        match &self.source {
            ImageSource::Elf(digest) => Some(*digest),
            ImageSource::Boot(_) => None,
        }
    }

    /// Serialize the full machine state into a versioned checkpoint container (ADR 0011).
    ///
    /// ELF machines store their ELF digest and an ELF boot section; boot machines store
    /// their [`BootIdentity`] descriptor and digest so restore binds the exact boot assets.
    /// Fails closed when any memory component is not checkpointable (host-backed devices,
    /// shared RAM, IR frontends).
    pub fn save_checkpoint(&self) -> Result<Vec<u8>, CheckpointError> {
        let (boot, image) = match &self.source {
            ImageSource::Elf(digest) => (checkpoint::encode_boot_elf(), *digest),
            ImageSource::Boot(boot_identity) => (
                checkpoint::encode_boot_identity(boot_identity.descriptor()),
                boot_identity.digest(),
            ),
        };
        let states = [self.hart.state().clone()];
        let scheduler =
            checkpoint::encode_scheduler(checkpoint::SCHEDULER_SINGLE, self.steps, self.traps, 0);
        let sections = checkpoint_sections(
            &self.memory,
            &self.board,
            self.profile,
            &states,
            boot,
            scheduler,
        )?;
        checkpoint::build_checkpoint(sections, identity::artifact_id(), image)
    }

    /// Restore a checkpoint transactionally: every decode, board/profile/image, device,
    /// RAM, reservation and hart check runs before any live state changes.
    pub fn restore_checkpoint(&mut self, bytes: &[u8]) -> Result<(), CheckpointError> {
        let expected = match &self.source {
            ImageSource::Elf(digest) => checkpoint::RestoreIdentity::Elf(*digest),
            ImageSource::Boot(boot_identity) => {
                checkpoint::RestoreIdentity::Boot(boot_identity.digest())
            }
        };
        let sections = checkpoint::sections_for_restore(bytes, expected)?;
        let board = checkpoint::encode_board(&self.board);
        if sections.board != board.as_slice() {
            return Err(CheckpointError::BoardMismatch);
        }
        let profile_bits = checkpoint::decode_profile(sections.profile)?;
        if profile_bits != self.profile.bits() {
            return Err(CheckpointError::ProfileMismatch {
                expected: self.profile.bits(),
                found: profile_bits,
            });
        }
        let states = checkpoint::decode_harts(sections.harts, self.profile, 1)?;
        let prepared = self.memory.prepare_checkpoint_restore(
            sections.devices,
            sections.memory,
            sections.ram,
            &states,
        )?;
        let (kind, steps, traps, next) = checkpoint::decode_scheduler(sections.scheduler)?;
        if kind != checkpoint::SCHEDULER_SINGLE {
            return Err(CheckpointError::SchedulerKind {
                expected: scheduler_kind_name(checkpoint::SCHEDULER_SINGLE),
                found: scheduler_kind_name(kind),
            });
        }
        if next != 0 {
            return Err(CheckpointError::NextHartOutOfRange { next, harts: 1 });
        }
        let state = states
            .into_iter()
            .next()
            .expect("decode_harts with expected count 1 returns one state");
        self.hart
            .validate_restore(&state)
            .map_err(|error| CheckpointError::HartState { hart: 0, error })?;
        // All validation passed; commit the new state.
        self.hart
            .restore_state(state)
            .map_err(|error| CheckpointError::HartState { hart: 0, error })?;
        self.memory.apply_checkpoint_restore(prepared);
        self.steps = steps;
        self.traps = traps;
        Ok(())
    }

    /// Execute one step attempt and account for it. Test-exit is observed after retire/trap.
    pub fn step(&mut self) -> StepOutcome {
        self.step_with_observer_budget(None, 1)
    }

    /// Execute one step attempt while emitting typed hart events to `sink`.
    pub fn step_observed(&mut self, sink: &mut dyn EventSink) -> StepOutcome {
        self.step_with_observer_budget(Some(sink), 1)
    }

    /// Run-loop step with the remaining dispatch budget so L3 idle fast-forward can clamp
    /// its skip to the caller's `max_steps` without overshooting.
    pub(crate) fn step_budget(&mut self, remaining: u64) -> StepOutcome {
        self.step_with_observer_budget(None, remaining)
    }

    /// Run up to `remaining` steps through the block-level canonical interpreter loop,
    /// accounting steps/traps exactly and reporting exit/halt at the same step the per-step
    /// loop would. Console and test-exit events stop the block so outer marker scanning sees
    /// them at the exact step.
    pub fn run_block_budget(&mut self, remaining: u64) -> StepOutcome {
        let run = self.hart.run_block(&mut self.memory, remaining);
        self.steps = self.steps.saturating_add(run.steps);
        self.traps = self.traps.saturating_add(run.traps);
        Bus::clear_block_stop(&mut self.memory);
        if self
            .memory
            .accel_leaves()
            .contains(crate::AccelLeaves::WFI_IDLE)
            && self.hart.take_idle_wfi_loop().is_some()
        {
            let skipped = fast::fast_forward_single(
                &mut self.memory,
                &self.hart,
                remaining.saturating_sub(run.steps),
            );
            self.steps = self.steps.saturating_add(skipped);
        }
        if let Some(value) = self.memory.test_exit()
            && let Some(code) = test_exit_code(value)
        {
            return StepOutcome::Exited(code);
        }
        if run.halted {
            StepOutcome::Halted
        } else {
            StepOutcome::Retired
        }
    }

    fn step_with_observer_budget(
        &mut self,
        sink: Option<&mut dyn EventSink>,
        remaining: u64,
    ) -> StepOutcome {
        let observed = sink.is_some();
        self.steps += 1;
        // Deterministic platform clock: advance ACLINT/RTC, accelerator quantum and PLIC
        // gateways before the hart samples IRQ lines at its step boundary. Accelerator
        // observation events are drained to the same sink before the hart step events.
        let hart_outcome = match sink {
            Some(sink) => {
                self.memory.tick_observed(Some(&mut *sink));
                self.hart.step_observed(&mut self.memory, &mut *sink)
            }
            None => {
                self.memory.tick_observed(None);
                self.hart.step(&mut self.memory)
            }
        };
        let outcome = match hart_outcome {
            HartStep::Retired => StepOutcome::Retired,
            HartStep::Trapped => {
                self.traps += 1;
                StepOutcome::Trapped
            }
            HartStep::Halted => StepOutcome::Halted,
        };
        if !observed
            && self
                .memory
                .accel_leaves()
                .contains(crate::AccelLeaves::WFI_IDLE)
            && matches!(hart_outcome, HartStep::Retired)
            && self.hart.take_idle_wfi_loop().is_some()
        {
            let skipped = fast::fast_forward_single(
                &mut self.memory,
                &self.hart,
                remaining.saturating_sub(1),
            );
            self.steps = self.steps.saturating_add(skipped);
        }
        if let Some(value) = self.memory.test_exit()
            && let Some(code) = test_exit_code(value)
        {
            return StepOutcome::Exited(code);
        }
        outcome
    }

    /// Run until guest exit or max_steps (each step attempt counts toward max_steps).
    pub fn run(&mut self, max_steps: u64) -> RunResult {
        self.run_inner(max_steps, None)
    }

    /// Run like `run`, emitting typed events for every step attempt to `sink`.
    pub fn run_observed(&mut self, max_steps: u64, sink: &mut dyn EventSink) -> RunResult {
        self.run_inner(max_steps, Some(sink))
    }

    fn run_inner(&mut self, max_steps: u64, mut sink: Option<&mut dyn EventSink>) -> RunResult {
        let mut exit = None;
        while self.steps < max_steps {
            let remaining = max_steps - self.steps;
            let outcome = match sink.as_deref_mut() {
                Some(sink) => self.step_observed(sink),
                None => {
                    // Unobserved canonical loop: the block engine advances the tick and
                    // reports exact step/trap counts; with the relaxed idle leaf on it yields
                    // on a detected tight WFI loop and fast-forwards here.
                    self.run_block_budget(remaining)
                }
            };
            match outcome {
                StepOutcome::Retired | StepOutcome::Trapped => {}
                StepOutcome::Halted => break,
                StepOutcome::Exited(code) => {
                    exit = Some(code);
                    break;
                }
            }
        }
        RunResult {
            exit,
            steps: self.steps,
            traps: self.traps,
        }
    }
}

/// Validate the board and ELF entry, then load every PT_LOAD segment into fresh memory.
/// Shared by `Machine` and `SmpMachine` so both enforce identical fail-closed load rules.
fn load_elf_memory(board: &BoardSpec, elf_bytes: &[u8]) -> Result<(u64, Memory), MachineError> {
    load_elf_memory_with(board, elf_bytes, &BackendPlan::default())
}

/// `load_elf_memory` with explicit cold backend bindings.
fn load_elf_memory_with(
    board: &BoardSpec,
    elf_bytes: &[u8],
    backends: &BackendPlan,
) -> Result<(u64, Memory), MachineError> {
    load_elf_memory_with_hosts(board, elf_bytes, backends, HostPlan::default(), None)
}

/// `load_elf_memory_with` plus an injected host plan and shared RAM backing (ADR 0008).
fn load_elf_memory_with_hosts(
    board: &BoardSpec,
    elf_bytes: &[u8],
    backends: &BackendPlan,
    hosts: HostPlan,
    backing: Option<Box<dyn SharedBacking>>,
) -> Result<(u64, Memory), MachineError> {
    board.validate().map_err(MachineError::Board)?;
    let image = elf::parse(elf_bytes).map_err(MachineError::Elf)?;
    if !board.ram_contains(image.entry, 2) {
        return Err(MachineError::Board(BoardError::EntryOutsideRam(
            image.entry,
        )));
    }
    let mut memory =
        Memory::with_host_plan(board, backends, &FrontendPlan::default(), hosts, backing)
            .map_err(MachineError::Board)?;
    elf::load_into(&mut memory, &image).map_err(MachineError::Elf)?;
    Ok((image.entry, memory))
}

/// Revalidate the caller-supplied boot layout/ABI placement invariant, load firmware,
/// kernel, initrd, DTB and fw_dynamic_info into fresh board memory.
fn load_boot_memory(
    board: &BoardSpec,
    layout: &BootLayout,
    image: &BootImage<'_>,
    info: &[u8],
    backends: &BackendPlan,
) -> Result<Memory, MachineError> {
    board.validate().map_err(MachineError::Board)?;
    if board.ram.len() != 1 || board.ram[0] != layout.ram {
        return Err(MachineError::Boot(BootError::Layout(
            "boot layout RAM does not match board RAM".into(),
        )));
    }
    if info.len() != crate::boot::FW_DYNAMIC_INFO_BYTES {
        return Err(MachineError::Boot(BootError::Machine(
            "fw_dynamic_info has the wrong size".into(),
        )));
    }
    // Revalidate caller-supplied BootLayout fields: BootLayout is public, and BootMachine
    // only checks asset lengths. The info page must be a 4 KiB page immediately below the
    // kernel, firmware must start at RAM base, and all loaded ranges must fit in RAM and
    // not overlap each other.
    if layout.info.size != 0x1000
        || layout.info.base.checked_add(0x1000) != Some(layout.kernel.base)
        || layout.firmware.base != board.ram[0].base
    {
        return Err(MachineError::Boot(BootError::Layout(
            "fw_dynamic_info page / kernel / firmware placement is not the boot ABI".into(),
        )));
    }
    let ranges = [
        (
            "firmware",
            layout.firmware.base,
            image.firmware.len() as u64,
        ),
        ("kernel", layout.kernel.base, image.kernel.len() as u64),
        ("initrd", layout.initrd.base, image.initrd.len() as u64),
        ("dtb", layout.dtb.base, image.dtb.len() as u64),
        ("fw_dynamic_info", layout.info.base, info.len() as u64),
    ];
    for (name, base, size) in ranges {
        if size == 0 || !board.ram_contains(base, size) {
            return Err(MachineError::Boot(BootError::Fit(format!(
                "{name} range 0x{base:x}+0x{size:x} is not inside board RAM"
            ))));
        }
    }
    for i in 0..ranges.len() {
        for j in (i + 1)..ranges.len() {
            let (na, ba, sa) = ranges[i];
            let (nb, bb, sb) = ranges[j];
            if ba < bb + sb && bb < ba + sa {
                return Err(MachineError::Boot(BootError::Fit(format!(
                    "{na} range 0x{ba:x}+0x{sa:x} overlaps {nb} 0x{bb:x}+0x{sb:x}"
                ))));
            }
        }
    }
    let mut memory = Memory::with_backends(board, backends).map_err(MachineError::Board)?;
    let loads = [
        (layout.firmware.base, image.firmware, "firmware"),
        (layout.kernel.base, image.kernel, "kernel"),
        (layout.initrd.base, image.initrd, "initrd"),
        (layout.dtb.base, image.dtb, "dtb"),
        (layout.info.base, info, "fw_dynamic_info"),
    ];
    for (addr, data, what) in loads {
        memory
            .load_bytes(addr, data)
            .map_err(|e| MachineError::Boot(BootError::Machine(format!("load {what}: {e}"))))?;
    }
    Ok(memory)
}

/// Encode the nine canonical checkpoint sections for `memory`/`board`/`profile`, the
/// source `boot` section and the decoded hart states. Fails closed when the state count
/// disagrees with the bus or when the board state cannot be checkpointed.
fn checkpoint_sections(
    memory: &Memory,
    board: &BoardSpec,
    profile: Profile,
    states: &[hart::State],
    boot: Vec<u8>,
    scheduler: Vec<u8>,
) -> Result<[Vec<u8>; 9], CheckpointError> {
    if states.len() != memory.harts() {
        return Err(CheckpointError::HartCountMismatch {
            expected: memory.harts() as u32,
            found: states.len() as u32,
        });
    }
    Ok([
        checkpoint::encode_board(board),
        boot,
        memory.encode_devices_section()?,
        checkpoint::encode_harts(states),
        memory.encode_memory_section()?,
        checkpoint::encode_meta(),
        checkpoint::encode_profile(profile),
        memory.encode_ram_section()?,
        scheduler,
    ])
}

fn scheduler_kind_name(kind: u8) -> &'static str {
    match kind {
        checkpoint::SCHEDULER_SINGLE => "single-hart",
        checkpoint::SCHEDULER_SMP => "smp",
        _ => "unknown",
    }
}

/// Cooperative multi-hart machine: N harts sharing one board memory.
///
/// Determinism: each dispatch advances the platform clock once and executes exactly one
/// hart for one step, rotating 0,1,..,N-1,0,...; one guest-visible hart step therefore
/// costs N dispatches. `steps` counts dispatches (all hart steps), `traps` sums traps over
/// harts, and any hart writing a terminating test-exit value ends the run immediately.
/// No host thread or wall clock is consulted, so the schedule is reproducible.
pub struct SmpMachine {
    harts: Vec<Hart>,
    memory: Memory,
    board: BoardSpec,
    profile: Profile,
    /// Next hart to dispatch (round-robin cursor).
    next: usize,
    /// Source identity bound into checkpoints (ELF SHA-256 or boot asset identity).
    source: ImageSource,
    steps: u64,
    traps: u64,
}

impl SmpMachine {
    /// Load an ELF image into a fresh N-hart machine for `board` at its entry point.
    ///
    /// Every hart starts at the ELF entry with a0 = its hartid (mhartid) and the board's
    /// default ISA profile. Fails closed on the same conditions as `Machine::new` plus an
    /// invalid board (including harts outside 1..=MAX_HARTS).
    pub fn new(elf_bytes: &[u8], board: &BoardSpec) -> Result<Self, MachineError> {
        Self::with_profile(elf_bytes, board.default_profile, board)
    }

    /// `new` with an explicit profile override for tests/experiments on the same board.
    pub fn with_profile(
        elf_bytes: &[u8],
        profile: Profile,
        board: &BoardSpec,
    ) -> Result<Self, MachineError> {
        let (entry, memory) = load_elf_memory(board, elf_bytes)?;
        let geilen = board.s_imsic_geilen();
        let harts = (0..board.harts)
            .map(|hartid| {
                let mut hart = Hart::with_hartid(entry, profile, hartid);
                hart.set_geilen(geilen);
                hart.write_register(isa::Reg::X(10), u64::from(hartid));
                hart
            })
            .collect();
        Ok(Self {
            harts,
            memory,
            board: board.clone(),
            profile,
            next: 0,
            source: ImageSource::Elf(sha256::sha256(elf_bytes)),
            steps: 0,
            traps: 0,
        })
    }

    /// `new` with explicit cold backend bindings; every hart keeps the board default profile.
    pub fn with_backends(
        elf_bytes: &[u8],
        board: &BoardSpec,
        backends: &BackendPlan,
    ) -> Result<Self, MachineError> {
        let (entry, memory) = load_elf_memory_with(board, elf_bytes, backends)?;
        let profile = board.default_profile;
        let geilen = board.s_imsic_geilen();
        let harts = (0..board.harts)
            .map(|hartid| {
                let mut hart = Hart::with_hartid(entry, profile, hartid);
                hart.set_geilen(geilen);
                hart.write_register(isa::Reg::X(10), u64::from(hartid));
                hart
            })
            .collect();
        Ok(Self {
            harts,
            memory,
            board: board.clone(),
            profile,
            next: 0,
            source: ImageSource::Elf(sha256::sha256(elf_bytes)),
            steps: 0,
            traps: 0,
        })
    }

    /// `with_backends` plus explicit host data-plane backends and an optional shared RAM
    /// backing (ADR 0008); every hart keeps the board default profile.
    pub fn with_hosts(
        elf_bytes: &[u8],
        board: &BoardSpec,
        backends: &BackendPlan,
        hosts: HostPlan,
        backing: Option<Box<dyn SharedBacking>>,
    ) -> Result<Self, MachineError> {
        let (entry, memory) =
            load_elf_memory_with_hosts(board, elf_bytes, backends, hosts, backing)?;
        let profile = board.default_profile;
        let geilen = board.s_imsic_geilen();
        let harts = (0..board.harts)
            .map(|hartid| {
                let mut hart = Hart::with_hartid(entry, profile, hartid);
                hart.set_geilen(geilen);
                hart.write_register(isa::Reg::X(10), u64::from(hartid));
                hart
            })
            .collect();
        Ok(Self {
            harts,
            memory,
            board: board.clone(),
            profile,
            next: 0,
            source: ImageSource::Elf(sha256::sha256(elf_bytes)),
            steps: 0,
            traps: 0,
        })
    }

    /// Multi-hart counterpart of `Machine::from_boot`: every hart starts in M-mode at the
    /// firmware entry with a0=hartid, a1=DTB base, a2=fw_dynamic_info base.
    pub(crate) fn from_boot(
        board: &BoardSpec,
        profile: Profile,
        layout: &BootLayout,
        image: &BootImage<'_>,
        info: &[u8],
        backends: &BackendPlan,
    ) -> Result<Self, MachineError> {
        let memory = load_boot_memory(board, layout, image, info, backends)?;
        let geilen = board.s_imsic_geilen();
        let harts = (0..board.harts)
            .map(|hartid| {
                let mut hart = Hart::with_hartid(layout.firmware.base, profile, hartid);
                hart.set_geilen(geilen);
                hart.write_register(isa::Reg::X(10), u64::from(hartid));
                hart.write_register(isa::Reg::X(11), layout.dtb.base);
                hart.write_register(isa::Reg::X(12), layout.info.base);
                hart
            })
            .collect();
        Ok(Self {
            harts,
            memory,
            board: board.clone(),
            profile,
            next: 0,
            source: ImageSource::Boot(BootIdentity::from_image(image)),
            steps: 0,
            traps: 0,
        })
    }

    /// Number of harts (1..=MAX_HARTS).
    pub fn hart_count(&self) -> usize {
        self.harts.len()
    }

    /// Hart state by hartid, if the hart exists.
    pub fn hart(&self, hartid: u32) -> Option<&Hart> {
        self.harts.get(hartid as usize)
    }

    /// Mutable hart access by hartid for debugger register/memory edits.
    pub fn hart_mut(&mut self, hartid: u32) -> Option<&mut Hart> {
        self.harts.get_mut(hartid as usize)
    }

    /// Round-robin cursor: the hartid that the next dispatch will run.
    pub fn next_hart(&self) -> u32 {
        self.next as u32
    }

    /// Architectural state of one hart by hartid.
    pub fn state(&self, hartid: u32) -> Option<&hart::State> {
        self.hart(hartid).map(Hart::state)
    }

    pub fn memory(&self) -> &Memory {
        &self.memory
    }

    pub fn memory_mut(&mut self) -> &mut Memory {
        &mut self.memory
    }

    pub fn board(&self) -> &BoardSpec {
        &self.board
    }

    pub fn profile(&self) -> Profile {
        self.profile
    }

    pub fn set_perf_tier(&mut self, tier: crate::PerfTier) {
        self.set_accel_leaves(tier.leaves());
    }

    /// Enable an explicit leaf set (ADR 0040); see [`Machine::set_accel_leaves`].
    pub fn set_accel_leaves(&mut self, leaves: crate::AccelLeaves) {
        self.memory.set_accel_leaves(leaves);
        for hart in &mut self.harts {
            hart.set_idle_detect(leaves.contains(crate::AccelLeaves::WFI_IDLE));
            hart.set_effects_fusion(leaves.contains(crate::AccelLeaves::EFFECTS_FUSION));
            hart.set_simd_kernels(leaves.contains(crate::AccelLeaves::HOST_SIMD));
            hart.set_irq_cache_leaf(leaves.contains(crate::AccelLeaves::IRQ_CACHE));
            hart.set_native_dbt(leaves.contains(crate::AccelLeaves::NATIVE_DBT));
        }
    }

    /// Currently enabled acceleration leaves (host configuration).
    pub fn accel_leaves(&self) -> crate::AccelLeaves {
        self.memory.accel_leaves()
    }

    /// Number of dispatches (one hart step each) attempted so far.
    pub fn steps(&self) -> u64 {
        self.steps
    }

    /// Traps summed over all harts.
    pub fn traps(&self) -> u64 {
        self.traps
    }

    /// SHA-256 of the loaded ELF image, or `None` when built from boot assets.
    pub fn image_sha256(&self) -> Option<[u8; 32]> {
        match &self.source {
            ImageSource::Elf(digest) => Some(*digest),
            ImageSource::Boot(_) => None,
        }
    }

    /// Serialize the full machine state into a versioned checkpoint container (ADR 0011).
    pub fn save_checkpoint(&self) -> Result<Vec<u8>, CheckpointError> {
        let (boot, image) = match &self.source {
            ImageSource::Elf(digest) => (checkpoint::encode_boot_elf(), *digest),
            ImageSource::Boot(boot_identity) => (
                checkpoint::encode_boot_identity(boot_identity.descriptor()),
                boot_identity.digest(),
            ),
        };
        let states: Vec<hart::State> = self.harts.iter().map(|hart| hart.state().clone()).collect();
        let next = u32::try_from(self.next)
            .map_err(|_| CheckpointError::Unsupported("next hart exceeds u32"))?;
        let scheduler =
            checkpoint::encode_scheduler(checkpoint::SCHEDULER_SMP, self.steps, self.traps, next);
        let sections = checkpoint_sections(
            &self.memory,
            &self.board,
            self.profile,
            &states,
            boot,
            scheduler,
        )?;
        checkpoint::build_checkpoint(sections, identity::artifact_id(), image)
    }

    /// Restore a checkpoint transactionally; see [`Machine::restore_checkpoint`].
    pub fn restore_checkpoint(&mut self, bytes: &[u8]) -> Result<(), CheckpointError> {
        let expected = match &self.source {
            ImageSource::Elf(digest) => checkpoint::RestoreIdentity::Elf(*digest),
            ImageSource::Boot(boot_identity) => {
                checkpoint::RestoreIdentity::Boot(boot_identity.digest())
            }
        };
        let sections = checkpoint::sections_for_restore(bytes, expected)?;
        let board = checkpoint::encode_board(&self.board);
        if sections.board != board.as_slice() {
            return Err(CheckpointError::BoardMismatch);
        }
        let profile_bits = checkpoint::decode_profile(sections.profile)?;
        if profile_bits != self.profile.bits() {
            return Err(CheckpointError::ProfileMismatch {
                expected: self.profile.bits(),
                found: profile_bits,
            });
        }
        let expected_harts = u32::try_from(self.harts.len())
            .map_err(|_| CheckpointError::Unsupported("hart count exceeds u32"))?;
        let states = checkpoint::decode_harts(sections.harts, self.profile, expected_harts)?;
        let prepared = self.memory.prepare_checkpoint_restore(
            sections.devices,
            sections.memory,
            sections.ram,
            &states,
        )?;
        let (kind, steps, traps, next) = checkpoint::decode_scheduler(sections.scheduler)?;
        if kind != checkpoint::SCHEDULER_SMP {
            return Err(CheckpointError::SchedulerKind {
                expected: scheduler_kind_name(checkpoint::SCHEDULER_SMP),
                found: scheduler_kind_name(kind),
            });
        }
        if next >= expected_harts {
            return Err(CheckpointError::NextHartOutOfRange {
                next,
                harts: expected_harts,
            });
        }
        for (hartid, (hart, state)) in self.harts.iter().zip(&states).enumerate() {
            hart.validate_restore(state)
                .map_err(|error| CheckpointError::HartState {
                    hart: hartid as u32,
                    error,
                })?;
        }
        // All validation passed; commit the new state.
        for (hart, state) in self.harts.iter_mut().zip(states) {
            hart.restore_state(state)
                .map_err(|error| CheckpointError::HartState {
                    hart: hart.hartid(),
                    error,
                })?;
        }
        self.memory.apply_checkpoint_restore(prepared);
        self.next = next as usize;
        self.steps = steps;
        self.traps = traps;
        Ok(())
    }

    /// Dispatch the next hart for one step attempt and account for it.
    pub fn step(&mut self) -> StepOutcome {
        let hartid = self.next;
        self.next += 1;
        if self.next == self.harts.len() {
            self.next = 0;
        }
        self.dispatch(hartid, 1)
    }

    pub(crate) fn step_budget(&mut self, remaining: u64) -> StepOutcome {
        let hartid = self.next;
        self.next += 1;
        if self.next == self.harts.len() {
            self.next = 0;
        }
        self.dispatch(hartid, remaining)
    }

    /// Step one designated hart without advancing the round-robin cursor (debugger path).
    ///
    /// Counts as one dispatch (one platform clock tick); returns `None` for an out-of-range
    /// hartid. The deterministic scheduler used by `run`/`step` is unchanged.
    pub fn step_hart(&mut self, hartid: u32) -> Option<StepOutcome> {
        let index = usize::try_from(hartid).ok()?;
        if index >= self.harts.len() {
            return None;
        }
        Some(self.dispatch(index, 1))
    }

    fn dispatch(&mut self, hartid: usize, remaining: u64) -> StepOutcome {
        self.steps += 1;
        // One platform clock tick per dispatch, before the dispatched hart samples IRQ lines.
        self.memory.tick();
        if self
            .memory
            .accel_leaves()
            .contains(crate::AccelLeaves::WFI_IDLE)
        {
            let parked = |hart: &Hart| hart.idle_wfi_resume_pc().is_some();
            let all_parked = self.harts.iter().all(parked);
            if remaining > 1
                && !all_parked
                && parked(&self.harts[hartid])
                && !self.harts[hartid].pending_interrupt_with(
                    self.memory.irq_lines(hartid as u32),
                    self.memory.time(),
                )
            {
                // A parked hart's tight idle loop is architectural state-neutral: keep the
                // cooperative tick/step slot but skip executing its jump/WFI pair so a
                // busy peer hart makes progress sooner under the relaxed cadence leaf.
                if let Some(value) = self.memory.test_exit()
                    && let Some(code) = test_exit_code(value)
                {
                    return StepOutcome::Exited(code);
                }
                return StepOutcome::Retired;
            }
        }
        let hart_outcome = self.harts[hartid].step(&mut self.memory);
        let outcome = match hart_outcome {
            HartStep::Retired => StepOutcome::Retired,
            HartStep::Trapped => {
                self.traps += 1;
                StepOutcome::Trapped
            }
            HartStep::Halted => StepOutcome::Halted,
        };
        if self
            .memory
            .accel_leaves()
            .contains(crate::AccelLeaves::WFI_IDLE)
            && matches!(hart_outcome, HartStep::Retired)
        {
            let skipped =
                fast::fast_forward_smp(&mut self.memory, &self.harts, remaining.saturating_sub(1));
            self.steps = self.steps.saturating_add(skipped);
        }
        if let Some(value) = self.memory.test_exit()
            && let Some(code) = test_exit_code(value)
        {
            return StepOutcome::Exited(code);
        }
        outcome
    }

    /// Run until guest exit or max_steps dispatches.
    pub fn run(&mut self, max_steps: u64) -> RunResult {
        let mut exit = None;
        while self.steps < max_steps {
            let remaining = max_steps - self.steps;
            match self.step_budget(remaining) {
                StepOutcome::Exited(code) => {
                    exit = Some(code);
                    break;
                }
                StepOutcome::Halted => break,
                StepOutcome::Retired | StepOutcome::Trapped => {}
            }
        }
        RunResult {
            exit,
            steps: self.steps,
            traps: self.traps,
        }
    }
}

// Board tests: validation and machine-level fail-closed load rules. The bare-metal board
// probe guest evidences the same contract against QEMU; these tests cover custom boards.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{DeviceSpec, MemRegion};

    /// Minimal 64-bit little-endian RISC-V ELF with one PT_LOAD segment at `entry`.
    fn tiny_elf(entry: u64, code: &[u8]) -> Vec<u8> {
        let phoff = 64u64;
        let phentsize = 56u16;
        let code_off = phoff + u64::from(phentsize);
        let mut b = vec![0u8; (code_off as usize) + code.len()];
        b[0..4].copy_from_slice(b"\x7fELF");
        b[4] = 2; // ELFCLASS64
        b[5] = 1; // little-endian
        b[6] = 1; // EV_CURRENT
        b[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
        b[18..20].copy_from_slice(&243u16.to_le_bytes()); // EM_RISCV
        b[20..24].copy_from_slice(&1u32.to_le_bytes()); // e_version
        b[24..32].copy_from_slice(&entry.to_le_bytes());
        b[32..40].copy_from_slice(&phoff.to_le_bytes());
        b[52..54].copy_from_slice(&64u16.to_le_bytes());
        b[54..56].copy_from_slice(&phentsize.to_le_bytes());
        b[56..58].copy_from_slice(&1u16.to_le_bytes());
        // program header
        let ph = phoff as usize;
        b[ph..ph + 4].copy_from_slice(&1u32.to_le_bytes()); // PT_LOAD
        b[ph + 4..ph + 8].copy_from_slice(&5u32.to_le_bytes()); // PF_R|PF_X
        b[ph + 8..ph + 16].copy_from_slice(&code_off.to_le_bytes());
        b[ph + 16..ph + 24].copy_from_slice(&entry.to_le_bytes());
        b[ph + 24..ph + 32].copy_from_slice(&entry.to_le_bytes());
        b[ph + 32..ph + 40].copy_from_slice(&(code.len() as u64).to_le_bytes());
        b[ph + 40..ph + 48].copy_from_slice(&(code.len() as u64).to_le_bytes());
        b[ph + 48..ph + 52].copy_from_slice(&0x1000u32.to_le_bytes());
        b[(code_off as usize)..].copy_from_slice(code);
        b
    }

    #[test]
    fn custom_board_loads_and_runs_a_tiny_guest() {
        // addi a0, x0, 0; jal x0, 0 (spin forever) -> Machine loads at custom RAM base.
        let elf = tiny_elf(0x4000_0000, &0x0000_0513u32.to_le_bytes());
        let board = BoardSpec {
            name: "custom",
            harts: 1,
            ram: vec![MemRegion::new(0x4000_0000, 0x1_0000)],
            devices: vec![DeviceSpec::TestExit {
                base: 0x0020_0000,
                size: 0x1000,
            }],
            device_paths: Vec::new(),
            console_path: None,
            timebase_hz: devices::virt::TIMEBASE_HZ,
            irq_wires: Vec::new(),
            accel: None,
            simt: None,
            pcie: None,
            iommu: None,
            default_profile: isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs(),
        };
        let mut m = Machine::new(&elf, &board).expect("load custom board");
        assert_eq!(m.board().name, "custom");
        assert_eq!(m.board().test_exit(), Some((0x0020_0000, 0x0020_1000)));
        assert_eq!(m.step(), StepOutcome::Retired);
        assert_eq!(m.state().read_x(isa::Reg::new(10).unwrap()), 0);
    }

    #[test]
    fn entry_or_segment_outside_ram_fails_closed() {
        let elf = tiny_elf(0x4000_0000, &[0u8; 4]);
        // virt RAM starts at 0x8000_0000; the entry is outside.
        assert!(matches!(
            Machine::new(&elf, &BoardSpec::virt()),
            Err(MachineError::Board(BoardError::EntryOutsideRam(
                0x4000_0000
            )))
        ));
        // Entry inside RAM but segment overruns the RAM end.
        let board = BoardSpec {
            name: "tiny",
            harts: 1,
            ram: vec![MemRegion::new(0x8000_0000, 0x1000)],
            devices: Vec::new(),
            device_paths: Vec::new(),
            console_path: None,
            timebase_hz: devices::virt::TIMEBASE_HZ,
            irq_wires: Vec::new(),
            accel: None,
            simt: None,
            pcie: None,
            iommu: None,
            default_profile: isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs(),
        };
        let elf = tiny_elf(0x8000_0f00, &[0u8; 0x200]);
        assert!(matches!(
            Machine::new(&elf, &board),
            Err(MachineError::Elf(ElfError::Memory(_)))
        ));
        // Invalid board fails before loading.
        let bad = BoardSpec {
            name: "bad",
            harts: 1,
            ram: Vec::new(),
            devices: Vec::new(),
            device_paths: Vec::new(),
            console_path: None,
            timebase_hz: devices::virt::TIMEBASE_HZ,
            irq_wires: Vec::new(),
            accel: None,
            simt: None,
            pcie: None,
            iommu: None,
            default_profile: board.default_profile,
        };
        assert!(matches!(
            Machine::new(&elf, &bad),
            Err(MachineError::Board(BoardError::EmptyRam))
        ));
    }

    #[test]
    fn with_profile_overrides_the_board_default() {
        // Minimal rv64im profile on virt: an addi still works; the board default stays base.
        let elf = tiny_elf(0x8000_0000, &0x0000_0513u32.to_le_bytes());
        let board = BoardSpec::virt();
        let mut m = Machine::with_profile(&elf, isa::Profile::rv64im_zicsr_zifencei(), &board)
            .expect("load with C1 profile");
        assert_eq!(m.profile(), isa::Profile::rv64im_zicsr_zifencei());
        assert_eq!(m.board().default_profile, board.default_profile);
        assert_eq!(m.step(), StepOutcome::Retired);
    }

    #[test]
    fn bare_board_runs_but_never_exits() {
        let elf = tiny_elf(0x8000_0000, &0x0000_0013u32.to_le_bytes());
        let board = BoardSpec::bare();
        let mut m = Machine::new(&elf, &board).expect("load bare board");
        let r = m.run(3);
        assert_eq!(r.exit, None);
        assert_eq!(r.steps, 3);
    }

    #[test]
    fn smp_harts_start_at_entry_with_hartid_in_a0() {
        // nop; each hart starts at the entry with a0 = hartid and its mhartid visible.
        let elf = tiny_elf(0x8000_0000, &0x0000_0013u32.to_le_bytes());
        let board = BoardSpec::virt().with_harts(2);
        let m = SmpMachine::new(&elf, &board).expect("load 2-hart machine");
        assert_eq!(m.hart_count(), 2);
        assert_eq!(m.memory().harts(), 2);
        for hartid in 0..2u32 {
            let state = m.state(hartid).unwrap();
            assert_eq!(state.pc(), 0x8000_0000);
            assert_eq!(state.read_x(isa::Reg::X(10)), u64::from(hartid));
            assert_eq!(state.hartid(), hartid);
        }
        assert!(m.state(2).is_none());
        assert!(m.hart(2).is_none());
    }

    #[test]
    fn smp_dispatches_harts_round_robin_one_step_each() {
        // addi x5, x5, 1 ; jal x0, -4 : each hart increments its own x5 every 2nd step.
        let code = [0x0012_8293u32, 0xffdf_f06f];
        let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
        let elf = tiny_elf(0x8000_0000, &bytes);
        let board = BoardSpec::virt().with_harts(2);
        let mut m = SmpMachine::new(&elf, &board).expect("load 2-hart machine");
        let x5 = |m: &SmpMachine, hartid: u32| m.state(hartid).unwrap().read_x(isa::Reg::X(5));
        // Dispatch 1: hart 0 steps addi, then the cursor rotates to hart 1.
        assert_eq!(m.step(), StepOutcome::Retired);
        assert_eq!((x5(&m, 0), x5(&m, 1)), (1, 0));
        assert_eq!(m.step(), StepOutcome::Retired);
        assert_eq!((x5(&m, 0), x5(&m, 1)), (1, 1));
        // Dispatches 3 and 4 are the looping jal on hart 0 then hart 1.
        assert_eq!(m.step(), StepOutcome::Retired);
        assert_eq!(m.step(), StepOutcome::Retired);
        assert_eq!((x5(&m, 0), x5(&m, 1)), (1, 1));
        // Dispatch 5 wraps back to hart 0's addi.
        assert_eq!(m.step(), StepOutcome::Retired);
        assert_eq!((x5(&m, 0), x5(&m, 1)), (2, 1));
        assert_eq!(m.steps(), 5);
        assert_eq!(m.traps(), 0);
        let r = m.run(10);
        assert_eq!(r.exit, None);
        assert_eq!(r.steps, 10);
        assert_eq!((x5(&m, 0), x5(&m, 1)), (3, 3));
    }

    #[test]
    fn smp_secondary_hart_can_end_the_run() {
        // bne a0, x0, +8  ; hart 0 spins at the next instruction, others jump to exit
        // jal x0, 0       ; spin
        // lui  t0, 0x100  ; 0x0010_0000 (test-exit)
        // lui  t1, 0x5    ; t1 = 0x5000
        // addi t1, t1, 0x555 ; t1 = 0x5555 (FINISHER_PASS)
        // sw   t1, 0(t0)
        // jal x0, 0
        let code = [
            0x0005_1463u32,
            0x0000_006f,
            0x0010_02b7,
            0x0000_5337,
            0x5553_0313,
            0x0062_a023,
            0x0000_006f,
        ];
        let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
        let elf = tiny_elf(0x8000_0000, &bytes);
        let board = BoardSpec::virt().with_harts(2);
        let mut m = SmpMachine::new(&elf, &board).expect("load 2-hart machine");
        let r = m.run(100);
        assert_eq!(r.exit, Some(0), "hart 1 should write test-exit pass");
        // hart 0 spins from dispatch 1; hart 1's sw is its 5th step (dispatch 10).
        assert_eq!(r.steps, 10);
        assert_eq!(r.traps, 0);
        assert_eq!(m.memory().test_exit(), Some(0x5555));
    }

    #[test]
    fn smp_rejects_invalid_board_harts() {
        let elf = tiny_elf(0x8000_0000, &0x0000_0013u32.to_le_bytes());
        for bad in [0, crate::board::MAX_HARTS + 1] {
            let board = BoardSpec::virt().with_harts(bad);
            assert!(matches!(
                SmpMachine::new(&elf, &board),
                Err(MachineError::Board(BoardError::InvalidHarts(_)))
            ));
        }
    }

    #[test]
    fn with_backends_binds_canonical_blk_on_the_full_board() {
        use hart::Bus;
        let elf = tiny_elf(0x8000_0000, &0x0000_0013u32.to_le_bytes());
        let board = BoardSpec::virt_full();
        let plan = BackendPlan {
            bindings: vec![fabric::BackendBinding {
                selector: fabric::RouteSelector::NodePath("/soc/virtio_mmio@10001000".into()),
                spec: fabric::BackendSpec::CanonicalVirtioBlk {
                    image: vec![0u8; 1024],
                },
            }],
            routes: Vec::new(),
        };
        let mut m = Machine::with_backends(&elf, &board, &plan).expect("bind full board");
        assert_eq!(m.memory_mut().read(0x1000_1008, 4).unwrap(), 2);
        assert_eq!(m.memory_mut().read(0x1000_1100, 8).unwrap(), 2);
        let mut smp = SmpMachine::with_backends(&elf, &board, &plan).expect("bind smp full board");
        assert_eq!(smp.memory_mut().read(0x1000_1008, 4).unwrap(), 2);
        // An invalid image fails closed during construction.
        let bad = BackendPlan {
            bindings: vec![fabric::BackendBinding {
                selector: fabric::RouteSelector::NodePath("/soc/virtio_mmio@10001000".into()),
                spec: fabric::BackendSpec::CanonicalVirtioBlk {
                    image: vec![0u8; 513],
                },
            }],
            routes: Vec::new(),
        };
        assert!(matches!(
            Machine::with_backends(&elf, &board, &bad),
            Err(MachineError::Board(BoardError::Backend(
                fabric::RouteError::InvalidBackendImage
            )))
        ));
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn with_hosts_binds_loopback_blk_on_the_full_board() {
        use hart::Bus;
        let elf = tiny_elf(0x8000_0000, &0x0000_0013u32.to_le_bytes());
        let board = BoardSpec::virt_full();
        let region = board.ram[0];
        let selector = fabric::RouteSelector::NodePath("/soc/virtio_mmio@10001000".into());
        let plan = BackendPlan {
            bindings: vec![fabric::BackendBinding {
                selector: selector.clone(),
                spec: fabric::BackendSpec::VhostUser {
                    socket: "/run/simir-loopback.sock".into(),
                },
            }],
            routes: Vec::new(),
        };
        let host_plan = || {
            let mem = vhost::Memfd::new(region.size).unwrap();
            let slave = vhost::Memfd::from_fd(mem.dup_fd().unwrap(), region.size).unwrap();
            let hosts = crate::host::HostPlan {
                bindings: vec![crate::host::HostBinding {
                    selector: selector.clone(),
                    backend: Box::new(vhost::loopback::LoopbackBlk::new(slave, region.base, 2)),
                }],
            };
            (hosts, Box::new(mem) as Box<dyn SharedBacking>)
        };
        let (hosts, backing) = host_plan();
        let mut m = Machine::with_hosts(&elf, &board, &plan, hosts, Some(backing))
            .expect("bind host full board");
        assert!(m.memory().ram_is_shared());
        assert_eq!(m.memory_mut().read(0x1000_1008, 4).unwrap(), 2);
        assert_eq!(m.memory_mut().read(0x1000_1100, 8).unwrap(), 2);
        assert_eq!(m.step(), StepOutcome::Retired);
        let (hosts, backing) = host_plan();
        let mut smp = SmpMachine::with_hosts(&elf, &board, &plan, hosts, Some(backing))
            .expect("bind host smp full board");
        assert_eq!(smp.memory_mut().read(0x1000_1008, 4).unwrap(), 2);
        assert_eq!(smp.step(), StepOutcome::Retired);
    }
}
