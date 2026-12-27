// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

use std::fmt;

use fabric::{BackendPlan, BackendSpec, BytePort, RouteError, RouteSelector};

use crate::{
    Aclint, Aplic, DeviceKind, DeviceSpec, FwCfg, GoldfishRtc, Imsic, NativeDevice, Plic, TestExit,
    Uart8250, VirtioBlk, VirtioMmio,
};

/// Cold construction inputs shared by generated boards and external devicetrees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuildCtx {
    pub harts: usize,
    pub timebase_hz: u64,
}

/// Typed property projection supplied by the machine FDT parser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeBinding<'a> {
    pub path: &'a str,
    pub compatible: &'a str,
    pub base: u64,
    pub size: u64,
    pub irq: Option<u32>,
    pub ndev: Option<u32>,
    /// IMSIC / APLIC privilege level: `Some(true)` = M-level, `Some(false)` = S-level.
    pub mmode: Option<bool>,
    /// APLIC delivery mode: `true` when the node has `msi-parent` (MSI delivery).
    pub msimode: bool,
    /// APLIC `riscv,num-sources`.
    pub num_sources: Option<u32>,
    /// IMSIC `riscv,num-ids`.
    pub num_ids: Option<u32>,
    /// IMSIC supervisor guest interrupt files (0 when `riscv,guest-index-bits` is absent).
    pub guests: u8,
    /// APLIC has a child domain (`riscv,children`).
    pub children: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrontendError {
    MissingProperty {
        path: String,
        property: &'static str,
    },
    InvalidProperty {
        path: String,
        property: &'static str,
    },
    Unsupported {
        path: String,
        detail: String,
    },
}

impl fmt::Display for FrontendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingProperty { path, property } => {
                write!(f, "{path}: missing {property}")
            }
            Self::InvalidProperty { path, property } => {
                write!(f, "{path}: invalid {property}")
            }
            Self::Unsupported { path, detail } => write!(f, "{path}: unsupported {detail}"),
        }
    }
}

impl std::error::Error for FrontendError {}

/// One compatible registry entry. Construction is a plain function pointer, not a dynamic
/// plugin framework; adding a frontend adds one entry and leaves the machine kernel unchanged.
pub struct FrontendDef {
    pub kind: DeviceKind,
    pub compatibles: &'static [&'static str],
    pub singleton: bool,
    discover: for<'a> fn(&NodeBinding<'a>) -> Result<DeviceSpec, FrontendError>,
}

impl FrontendDef {
    pub fn matches<'a>(&self, compatibles: &'a [String]) -> Option<&'a str> {
        compatibles.iter().find_map(|candidate| {
            self.compatibles
                .contains(&candidate.as_str())
                .then_some(candidate.as_str())
        })
    }

    pub fn discover(&self, node: &NodeBinding<'_>) -> Result<DeviceSpec, FrontendError> {
        (self.discover)(node)
    }
}

fn simple(kind: DeviceKind, node: &NodeBinding<'_>) -> Result<DeviceSpec, FrontendError> {
    let (base, size) = (node.base, node.size);
    Ok(match kind {
        DeviceKind::TestExit => DeviceSpec::TestExit { base, size },
        DeviceKind::Aclint => DeviceSpec::Aclint { base, size },
        DeviceKind::Plic => DeviceSpec::Plic {
            base,
            size,
            ndev: node.ndev.ok_or_else(|| FrontendError::MissingProperty {
                path: node.path.to_string(),
                property: "riscv,ndev",
            })?,
        },
        DeviceKind::Uart8250 => DeviceSpec::Uart8250 { base, size },
        DeviceKind::GoldfishRtc => DeviceSpec::GoldfishRtc { base, size },
        DeviceKind::FwCfg => DeviceSpec::FwCfg { base, size },
        DeviceKind::VirtioMmio => DeviceSpec::VirtioMmio { base, size },
        DeviceKind::Imsic => DeviceSpec::Imsic {
            base,
            size,
            num_ids: node.num_ids.unwrap_or(0),
            mmode: node.mmode.unwrap_or(false),
            guests: node.guests,
        },
        DeviceKind::Aplic => DeviceSpec::Aplic {
            base,
            size,
            num_sources: node.num_sources.unwrap_or(0),
            iprio_bits: crate::virt::APLIC_PRIO_BITS,
            msimode: node.msimode,
            mmode: node.mmode.unwrap_or(false),
            children: node.children,
        },
    })
}

fn test_exit(node: &NodeBinding<'_>) -> Result<DeviceSpec, FrontendError> {
    simple(DeviceKind::TestExit, node)
}
fn aclint(node: &NodeBinding<'_>) -> Result<DeviceSpec, FrontendError> {
    simple(DeviceKind::Aclint, node)
}
fn plic(node: &NodeBinding<'_>) -> Result<DeviceSpec, FrontendError> {
    if node.ndev.is_none_or(|ndev| ndev == 0 || ndev > 95) {
        return Err(FrontendError::InvalidProperty {
            path: node.path.to_string(),
            property: "riscv,ndev",
        });
    }
    simple(DeviceKind::Plic, node)
}
fn uart(node: &NodeBinding<'_>) -> Result<DeviceSpec, FrontendError> {
    if node.irq.is_none() {
        return Err(FrontendError::MissingProperty {
            path: node.path.to_string(),
            property: "interrupts",
        });
    }
    simple(DeviceKind::Uart8250, node)
}
fn rtc(node: &NodeBinding<'_>) -> Result<DeviceSpec, FrontendError> {
    if node.irq.is_none() {
        return Err(FrontendError::MissingProperty {
            path: node.path.to_string(),
            property: "interrupts",
        });
    }
    simple(DeviceKind::GoldfishRtc, node)
}
fn virtio_mmio(node: &NodeBinding<'_>) -> Result<DeviceSpec, FrontendError> {
    if node.irq.is_none() {
        return Err(FrontendError::MissingProperty {
            path: node.path.to_string(),
            property: "interrupts",
        });
    }
    simple(DeviceKind::VirtioMmio, node)
}

fn fw_cfg(node: &NodeBinding<'_>) -> Result<DeviceSpec, FrontendError> {
    simple(DeviceKind::FwCfg, node)
}

fn imsic(node: &NodeBinding<'_>) -> Result<DeviceSpec, FrontendError> {
    let num_ids = node.num_ids.ok_or_else(|| FrontendError::MissingProperty {
        path: node.path.to_string(),
        property: "riscv,num-ids",
    })?;
    if !(crate::imsic::MIN_NUM_IDS..=crate::imsic::MAX_NUM_IDS).contains(&num_ids)
        || (num_ids & crate::imsic::MIN_NUM_IDS) != crate::imsic::MIN_NUM_IDS
    {
        return Err(FrontendError::InvalidProperty {
            path: node.path.to_string(),
            property: "riscv,num-ids",
        });
    }
    if node.mmode.is_none() {
        return Err(FrontendError::MissingProperty {
            path: node.path.to_string(),
            property: "interrupts-extended",
        });
    }
    if node.guests > crate::imsic::MAX_GUESTS || (node.mmode == Some(true) && node.guests != 0) {
        return Err(FrontendError::InvalidProperty {
            path: node.path.to_string(),
            property: "riscv,guest-index-bits",
        });
    }
    simple(DeviceKind::Imsic, node)
}

fn aplic(node: &NodeBinding<'_>) -> Result<DeviceSpec, FrontendError> {
    let num_sources = node
        .num_sources
        .ok_or_else(|| FrontendError::MissingProperty {
            path: node.path.to_string(),
            property: "riscv,num-sources",
        })?;
    if !(1..=crate::aplic::MAX_SOURCES).contains(&num_sources) {
        return Err(FrontendError::InvalidProperty {
            path: node.path.to_string(),
            property: "riscv,num-sources",
        });
    }
    if node.mmode.is_none() {
        return Err(FrontendError::MissingProperty {
            path: node.path.to_string(),
            property: "interrupts-extended",
        });
    }
    simple(DeviceKind::Aplic, node)
}

const FRONTENDS: &[FrontendDef] = &[
    FrontendDef {
        kind: DeviceKind::TestExit,
        compatibles: &["sifive,test1", "sifive,test0", "syscon"],
        singleton: true,
        discover: test_exit,
    },
    FrontendDef {
        kind: DeviceKind::GoldfishRtc,
        compatibles: &["google,goldfish-rtc"],
        singleton: true,
        discover: rtc,
    },
    FrontendDef {
        kind: DeviceKind::Aclint,
        compatibles: &["sifive,clint0", "riscv,clint0"],
        singleton: true,
        discover: aclint,
    },
    FrontendDef {
        kind: DeviceKind::Plic,
        compatibles: &["sifive,plic-1.0.0", "riscv,plic0"],
        singleton: true,
        discover: plic,
    },
    FrontendDef {
        kind: DeviceKind::Uart8250,
        compatibles: &["ns16550a", "ns16550"],
        singleton: true,
        discover: uart,
    },
    FrontendDef {
        kind: DeviceKind::FwCfg,
        compatibles: &["qemu,fw-cfg-mmio"],
        singleton: true,
        discover: fw_cfg,
    },
    FrontendDef {
        kind: DeviceKind::VirtioMmio,
        compatibles: &["virtio,mmio"],
        singleton: false,
        discover: virtio_mmio,
    },
    FrontendDef {
        kind: DeviceKind::Imsic,
        compatibles: &["qemu,imsics", "riscv,imsics"],
        singleton: false,
        discover: imsic,
    },
    FrontendDef {
        kind: DeviceKind::Aplic,
        compatibles: &["qemu,aplic", "riscv,aplic"],
        singleton: false,
        discover: aplic,
    },
];

pub fn frontends() -> &'static [FrontendDef] {
    FRONTENDS
}

pub fn discover(
    node: &NodeBinding<'_>,
    compatibles: &[String],
) -> Result<DeviceSpec, FrontendError> {
    let definition = FRONTENDS
        .iter()
        .find(|definition| definition.matches(compatibles).is_some())
        .ok_or_else(|| FrontendError::Unsupported {
            path: node.path.to_string(),
            detail: format!("compatible {compatibles:?}"),
        })?;
    definition.discover(node)
}

pub fn build_native(spec: &DeviceSpec, ctx: BuildCtx) -> NativeDevice {
    build_with_byte(spec, ctx, BytePort::default())
}

/// Bind cold backend choices without placing selectors in the execution path.
pub fn build_native_with_backend(
    spec: &DeviceSpec,
    ctx: BuildCtx,
    path: &str,
    aliases: &[&str],
    backends: &BackendPlan,
) -> Result<NativeDevice, RouteError> {
    let byte = if matches!(spec, DeviceSpec::Uart8250 { .. }) {
        backends.byte_port(path, aliases)?
    } else {
        BytePort::default()
    };
    if let DeviceSpec::VirtioMmio { base, size } = *spec {
        let binding = backends
            .bindings
            .iter()
            .find(|binding| matches!(&binding.selector, RouteSelector::NodePath(candidate) if candidate == path));
        let blk = match binding.map(|binding| &binding.spec) {
            None => return Ok(build_with_byte(spec, ctx, byte)),
            Some(BackendSpec::CanonicalVirtioBlk { image }) => {
                VirtioBlk::new(image.clone()).map_err(|_| RouteError::InvalidBackendImage)?
            }
            Some(BackendSpec::VhostUser { .. }) => {
                return Err(RouteError::UnsupportedBackend("vhost-user"));
            }
            Some(BackendSpec::Capture) => {
                return Err(RouteError::UnsupportedBackend("capture"));
            }
            Some(BackendSpec::Null) => return Err(RouteError::UnsupportedBackend("null")),
            Some(BackendSpec::Blobs(_)) => return Err(RouteError::UnsupportedBackend("blobs")),
        };
        return Ok(NativeDevice::VirtioMmio(VirtioMmio::with_blk(
            base, size, blk,
        )));
    }
    Ok(build_with_byte(spec, ctx, byte))
}

/// Bind a host-mode virtio-mmio frontend from a backend snapshot (ADR 0008). The live
/// backend stays machine-owned; only virtio-mmio specs accept host mode.
pub fn build_native_with_host(
    spec: &DeviceSpec,
    info: fabric::VirtioDeviceInfo,
) -> Result<NativeDevice, RouteError> {
    match *spec {
        DeviceSpec::VirtioMmio { base, size } => Ok(NativeDevice::VirtioMmio(
            VirtioMmio::with_host(base, size, info),
        )),
        _ => Err(RouteError::UnsupportedBackend("host frontend")),
    }
}

fn build_with_byte(spec: &DeviceSpec, ctx: BuildCtx, byte: BytePort) -> NativeDevice {
    let (base, size) = spec.base_size();
    match *spec {
        DeviceSpec::TestExit { .. } => NativeDevice::TestExit(TestExit::new(base, size)),
        DeviceSpec::Aclint { .. } => {
            NativeDevice::Aclint(Aclint::with_harts(base, size, ctx.timebase_hz, ctx.harts))
        }
        DeviceSpec::Plic { ndev, .. } => {
            NativeDevice::Plic(Plic::with_geometry(base, size, ctx.harts, ndev))
        }
        DeviceSpec::Uart8250 { .. } => {
            NativeDevice::Uart8250(Uart8250::with_backend(base, size, byte))
        }
        DeviceSpec::GoldfishRtc { .. } => {
            NativeDevice::GoldfishRtc(GoldfishRtc::with_timebase(base, size, ctx.timebase_hz))
        }
        DeviceSpec::FwCfg { .. } => NativeDevice::FwCfg(FwCfg::new(base, size, ctx.harts)),
        DeviceSpec::VirtioMmio { .. } => NativeDevice::VirtioMmio(VirtioMmio::new(base, size)),
        DeviceSpec::Imsic {
            num_ids,
            mmode,
            guests,
            ..
        } => NativeDevice::Imsic(Imsic::with_geometry(
            base, size, ctx.harts, num_ids, mmode, guests,
        )),
        DeviceSpec::Aplic {
            num_sources,
            iprio_bits,
            msimode,
            mmode,
            children,
            ..
        } => {
            let harts = if msimode { 0 } else { ctx.harts };
            NativeDevice::Aplic(Aplic::with_geometry(
                base,
                size,
                harts,
                num_sources,
                iprio_bits,
                msimode,
                mmode,
                usize::from(children),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fabric::Device;

    #[test]
    fn registry_uses_linux_compatible_priority() {
        let compatibles = vec!["sifive,test1".to_string(), "syscon".to_string()];
        let node = NodeBinding {
            path: "/soc/test@100000",
            compatible: "sifive,test1",
            base: 0x100000,
            size: 0x1000,
            irq: None,
            ndev: None,
            mmode: None,
            msimode: false,
            num_sources: None,
            num_ids: None,
            guests: 0,
            children: false,
        };
        let spec = discover(&node, &compatibles).unwrap();
        assert_eq!(spec.device_kind(), DeviceKind::TestExit);
        let device = build_native(
            &spec,
            BuildCtx {
                harts: 2,
                timebase_hz: 10_000_000,
            },
        );
        assert_eq!(device.base(), 0x100000);
        for frontend in frontends() {
            // Multi-instance transports/controllers opt out of the singleton rule.
            let multi = matches!(
                frontend.kind,
                DeviceKind::VirtioMmio | DeviceKind::Imsic | DeviceKind::Aplic
            );
            assert_eq!(frontend.singleton, !multi);
        }
    }

    #[test]
    fn unknown_or_bad_bindings_fail_closed() {
        let node = NodeBinding {
            path: "/soc/unknown@1000",
            compatible: "vendor,unknown",
            base: 0x1000,
            size: 0x1000,
            irq: None,
            ndev: None,
            mmode: None,
            msimode: false,
            num_sources: None,
            num_ids: None,
            guests: 0,
            children: false,
        };
        assert!(discover(&node, &["vendor,unknown".to_string()]).is_err());
        let plic = NodeBinding {
            compatible: "riscv,plic0",
            ..node
        };
        assert!(matches!(
            discover(&plic, &["riscv,plic0".to_string()]),
            Err(FrontendError::InvalidProperty {
                property: "riscv,ndev",
                ..
            })
        ));
    }

    #[test]
    fn platform_frontends_discover_and_bind_canonical_images() {
        let ctx = BuildCtx {
            harts: 2,
            timebase_hz: 10_000_000,
        };
        let fw = NodeBinding {
            path: "/fw-cfg@10100000",
            compatible: "qemu,fw-cfg-mmio",
            base: 0x1010_0000,
            size: 0x18,
            irq: None,
            ndev: None,
            mmode: None,
            msimode: false,
            num_sources: None,
            num_ids: None,
            guests: 0,
            children: false,
        };
        let spec = discover(&fw, &["qemu,fw-cfg-mmio".to_string()]).unwrap();
        assert_eq!(spec.device_kind(), DeviceKind::FwCfg);
        let device = build_native(&spec, ctx);
        // NB_CPUS reflects the hart count through the byte-stream data port
        // (the selector store is big-endian, QEMU ctl ops parity).
        let mut device = device;
        Device::write(&mut device, 0x08, 2, 0x0500).unwrap();
        assert_eq!(Device::read(&mut device, 0x00, 2), Ok(2));

        let virtio = NodeBinding {
            path: "/soc/virtio_mmio@10001000",
            compatible: "virtio,mmio",
            base: 0x1000_1000,
            size: 0x1000,
            irq: Some(1),
            ndev: None,
            mmode: None,
            msimode: false,
            num_sources: None,
            num_ids: None,
            guests: 0,
            children: false,
        };
        assert!(matches!(
            discover(
                &NodeBinding {
                    irq: None,
                    ..virtio.clone()
                },
                &["virtio,mmio".to_string()]
            ),
            Err(FrontendError::MissingProperty {
                property: "interrupts",
                ..
            })
        ));
        let spec = discover(&virtio, &["virtio,mmio".to_string()]).unwrap();
        assert_eq!(spec.device_kind(), DeviceKind::VirtioMmio);

        let empty =
            build_native_with_backend(&spec, ctx, virtio.path, &[], &BackendPlan::default())
                .unwrap();
        let mut empty = empty;
        assert_eq!(Device::read(&mut empty, 0x008, 4), Ok(0));

        let plan = BackendPlan {
            bindings: vec![fabric::BackendBinding {
                selector: RouteSelector::NodePath(virtio.path.to_string()),
                spec: BackendSpec::CanonicalVirtioBlk {
                    image: vec![0u8; 1024],
                },
            }],
            routes: Vec::new(),
        };
        let bound = build_native_with_backend(&spec, ctx, virtio.path, &[], &plan).unwrap();
        let mut bound = bound;
        // Device ID 2 and capacity config prove the image was bound at construction.
        assert_eq!(Device::read(&mut bound, 0x008, 4), Ok(2));
        assert_eq!(Device::read(&mut bound, 0x100, 4), Ok(2));

        let bad = BackendPlan {
            bindings: vec![fabric::BackendBinding {
                selector: RouteSelector::NodePath(virtio.path.to_string()),
                spec: BackendSpec::CanonicalVirtioBlk {
                    image: vec![0u8; 513],
                },
            }],
            routes: Vec::new(),
        };
        assert_eq!(
            build_native_with_backend(&spec, ctx, virtio.path, &[], &bad),
            Err(RouteError::InvalidBackendImage)
        );
        let vhost = BackendPlan {
            bindings: vec![fabric::BackendBinding {
                selector: RouteSelector::NodePath(virtio.path.to_string()),
                spec: BackendSpec::VhostUser {
                    socket: "/tmp/sock".into(),
                },
            }],
            routes: Vec::new(),
        };
        assert_eq!(
            build_native_with_backend(&spec, ctx, virtio.path, &[], &vhost),
            Err(RouteError::UnsupportedBackend("vhost-user"))
        );
        // Host mode binds the snapshot; non-virtio specs refuse it.
        let info = fabric::VirtioDeviceInfo {
            device_id: 2,
            features: 1 << 32,
            config: 2048u64.to_le_bytes().to_vec(),
            queue_max: 128,
        };
        let mut host = build_native_with_host(&spec, info).unwrap();
        assert_eq!(Device::read(&mut host, 0x008, 4), Ok(2));
        assert_eq!(Device::read(&mut host, 0x034, 4), Ok(128));
        assert_eq!(Device::read(&mut host, 0x100, 8), Ok(2048));
        let uart_spec = DeviceSpec::Uart8250 {
            base: 0x1000_0000,
            size: 0x100,
        };
        assert_eq!(
            build_native_with_host(
                &uart_spec,
                fabric::VirtioDeviceInfo {
                    device_id: 2,
                    features: 1 << 32,
                    config: Vec::new(),
                    queue_max: 128,
                }
            ),
            Err(RouteError::UnsupportedBackend("host frontend"))
        );
    }
}
