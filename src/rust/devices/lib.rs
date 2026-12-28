// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Native device frontends and the devicetree-compatible registry.
//!
//! Device behaviour remains deterministic and host-I/O-free. `NativeDevice` is a closed,
//! statically dispatched enum for production frontends; exploratory IR and external adapters
//! are separate slots and never alter these device semantics.
#![forbid(unsafe_code)]

mod board;
mod boot;
mod interrupt;
pub mod iommu;
mod model;
pub mod pcie;
mod serial;
mod storage;
mod timer;

pub use board::virt;
pub use boot::fw_cfg;
pub use interrupt::{aclint, aplic, imsic, plic};
pub use iommu::{IommuHost, IommuSpec};
pub(crate) use model::{codec, ir, native, registry};
pub use pcie::{PcieDmaRequest, PcieHost, PcieMsiRequest, PcieSpec};
pub use serial::uart8250;
pub use storage::{virtio_blk, virtio_mmio};
pub use timer::goldfish_rtc;

pub use aclint::Aclint;
pub use aplic::Aplic;
pub use codec::DeviceStateError;
pub use fw_cfg::FwCfg;
pub use goldfish_rtc::GoldfishRtc;
pub use imsic::Imsic;
pub use ir::test_exit_ir;
pub use native::{DeviceKind, DeviceSpec, NativeDevice, TestExit};
pub use plic::Plic;
pub use registry::{
    BuildCtx, FrontendDef, FrontendError, NodeBinding, build_native, build_native_with_backend,
    build_native_with_host, discover, frontends,
};
pub use uart8250::Uart8250;
pub use virtio_blk::VirtioBlk;
pub use virtio_mmio::{HostEvents, VirtioDataPlane, VirtioMmio};
