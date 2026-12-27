// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Machine: board-driven platform around one or more harts.
//!
//! Owns sparse RAM mapped by a typed `BoardSpec`, board devices, ELF/boot loading and the
//! run loop; the hart crate owns architectural state and execution. `Machine` is the
//! single-hart path and `SmpMachine` runs N cooperating harts over shared memory with
//! deterministic round-robin dispatch.
#![forbid(unsafe_code)]

mod load;
mod platform;
mod runtime;
mod state;

pub use load::{boot, dtb, elf, fdt};
pub use platform::accel::{
    AccelLeaves, Accuracy, LEAF_SPECS, LeafSpec, PerfTier, Speed, leaf_by_name,
};
pub use platform::direct::DirectMemory;
pub use platform::{board, host, memory};
pub(crate) use runtime::exit;
pub use runtime::machine;
pub use state::checkpoint;
pub(crate) use state::{identity, sha256};

pub use board::{
    BoardError, BoardSpec, DeviceSpec, MAX_HARTS, MemRegion, PAGE_SIZE, VIRT_1G_RAM_SIZE,
    VIRT_RAM_BASE, VIRT_RAM_SIZE, VIRT_TEST_EXIT_BASE, VIRT_TEST_EXIT_SIZE,
};
pub use boot::{
    BOOT_DESCRIPTOR_LEN, BootError, BootIdentity, BootImage, BootLayout, BootMachine, BootResult,
    BootStop, FwDynamicInfo, LINUX_BOOTARGS, LINUX_FORBIDDEN, RUN_INIT_MARKER, dtb_for_layout,
    prepare_boot, prepare_boot_from_sizes,
};
pub use checkpoint::{
    CheckpointError, CheckpointInfo, SectionInfo, inspect_checkpoint, verify_checkpoint,
};
pub use dtb::{DtbConfig, InitrdRange, build_dtb};
pub use exit::{is_test_exit, test_exit_code};
pub use fdt::{FdtError, board_from_dtb};
pub use host::{HostBinding, HostPlan};
pub use identity::{SOURCE_DIGEST_HEX, VERSION as BUILD_VERSION, artifact_hex, artifact_id};
pub use machine::{Machine, MachineError, RunResult, SmpMachine, StepOutcome};
pub use memory::{FrontendPlan, Memory, TestExitFrontend};
pub use runtime::parallel::{ParallelError, ParallelJob, run_parallel};
