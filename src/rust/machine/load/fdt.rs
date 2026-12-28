// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Fail-closed flattened devicetree input and board discovery.
//!
//! The writer in [`crate::dtb`] remains the canonical boot-tree encoder. This module is the
//! independent input boundary for external DTBs: it validates the container before allocating
//! typed nodes, then projects only bindings implemented by `devices` into [`BoardSpec`].
//! Unknown MMIO compatibles, malformed properties and incomplete interrupt topology are errors;
//! a partially recognized machine is never returned.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use devices::{DeviceKind, DeviceSpec, FrontendError, NodeBinding, discover, frontends};

use crate::board::{BoardError, BoardSpec, IrqWire, MemRegion};

const HEADER_SIZE: usize = 40;
const MAGIC: u32 = 0xd00d_feed;
const VERSION: u32 = 17;
const BEGIN_NODE: u32 = 1;
const END_NODE: u32 = 2;
const PROP: u32 = 3;
const NOP: u32 = 4;
const END: u32 = 9;
const MAX_DEPTH: usize = 64;
const MAX_NODES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FdtError {
    Truncated {
        offset: usize,
        needed: usize,
    },
    BadMagic(u32),
    UnsupportedVersion(u32),
    InvalidHeader(&'static str),
    InvalidReservationMap {
        offset: usize,
    },
    InvalidToken {
        offset: usize,
        token: u32,
    },
    InvalidStructure(&'static str),
    InvalidUtf8 {
        offset: usize,
    },
    InvalidString {
        offset: usize,
    },
    DuplicateProperty {
        path: String,
        property: String,
    },
    DuplicateNode {
        path: String,
    },
    MissingProperty {
        path: String,
        property: &'static str,
    },
    InvalidProperty {
        path: String,
        property: &'static str,
    },
    UnsupportedCompatible {
        path: String,
        compatible: String,
    },
    UnsupportedTopology {
        path: String,
        detail: String,
    },
    DuplicatePhandle(u32),
    UnknownPhandle {
        path: String,
        phandle: u32,
    },
    Frontend(FrontendError),
    Board(BoardError),
}

impl fmt::Display for FdtError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { offset, needed } => {
                write!(f, "truncated DTB at 0x{offset:x}: need {needed} bytes")
            }
            Self::BadMagic(magic) => write!(f, "bad DTB magic 0x{magic:08x}"),
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported DTB version {version}; expected 17")
            }
            Self::InvalidHeader(detail) => write!(f, "invalid DTB header: {detail}"),
            Self::InvalidReservationMap { offset } => {
                write!(f, "unterminated DTB reservation map at 0x{offset:x}")
            }
            Self::InvalidToken { offset, token } => {
                write!(f, "invalid DTB token {token} at 0x{offset:x}")
            }
            Self::InvalidStructure(detail) => write!(f, "invalid DTB structure: {detail}"),
            Self::InvalidUtf8 { offset } => write!(f, "non-UTF-8 DTB name at 0x{offset:x}"),
            Self::InvalidString { offset } => {
                write!(f, "unterminated DTB strings entry at 0x{offset:x}")
            }
            Self::DuplicateProperty { path, property } => {
                write!(f, "{path}: duplicate property {property}")
            }
            Self::DuplicateNode { path } => write!(f, "duplicate DTB node {path}"),
            Self::MissingProperty { path, property } => write!(f, "{path}: missing {property}"),
            Self::InvalidProperty { path, property } => write!(f, "{path}: invalid {property}"),
            Self::UnsupportedCompatible { path, compatible } => {
                write!(f, "{path}: unsupported MMIO compatible {compatible:?}")
            }
            Self::UnsupportedTopology { path, detail } => {
                write!(f, "{path}: unsupported topology: {detail}")
            }
            Self::DuplicatePhandle(phandle) => write!(f, "duplicate phandle {phandle}"),
            Self::UnknownPhandle { path, phandle } => {
                write!(f, "{path}: unknown phandle {phandle}")
            }
            Self::Frontend(error) => error.fmt(f),
            Self::Board(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for FdtError {}

impl From<FrontendError> for FdtError {
    fn from(value: FrontendError) -> Self {
        Self::Frontend(value)
    }
}

impl From<BoardError> for FdtError {
    fn from(value: BoardError) -> Self {
        Self::Board(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Node {
    name: String,
    path: String,
    properties: BTreeMap<String, Vec<u8>>,
    children: Vec<Node>,
}

impl Node {
    fn new(name: String, path: String) -> Self {
        Self {
            name,
            path,
            properties: BTreeMap::new(),
            children: Vec::new(),
        }
    }

    fn property(&self, name: &str) -> Option<&[u8]> {
        self.properties.get(name).map(Vec::as_slice)
    }

    fn enabled(&self) -> Result<bool, FdtError> {
        let Some(status) = self.property("status") else {
            return Ok(true);
        };
        match string(status, &self.path, "status")? {
            "okay" | "ok" => Ok(true),
            "disabled" => Ok(false),
            _ => Err(invalid(&self.path, "status")),
        }
    }

    fn u32_property(&self, name: &'static str) -> Result<Option<u32>, FdtError> {
        self.property(name)
            .map(|bytes| cell(bytes, &self.path, name))
            .transpose()
    }

    fn compatible(&self) -> Result<Option<Vec<String>>, FdtError> {
        self.property("compatible")
            .map(|bytes| string_list(bytes, &self.path, "compatible"))
            .transpose()
    }

    fn phandle(&self) -> Result<Option<u32>, FdtError> {
        self.u32_property("phandle")
    }
}

#[derive(Debug)]
struct Header {
    total: usize,
    structure: usize,
    structure_size: usize,
    strings: usize,
    strings_size: usize,
    reservations: usize,
}

fn be_u32(bytes: &[u8], offset: usize) -> Result<u32, FdtError> {
    let raw: [u8; 4] = bytes
        .get(
            offset
                ..offset
                    .checked_add(4)
                    .ok_or(FdtError::Truncated { offset, needed: 4 })?,
        )
        .ok_or(FdtError::Truncated { offset, needed: 4 })?
        .try_into()
        .map_err(|_| FdtError::Truncated { offset, needed: 4 })?;
    Ok(u32::from_be_bytes(raw))
}

fn be_u64(bytes: &[u8], offset: usize) -> Result<u64, FdtError> {
    let raw: [u8; 8] = bytes
        .get(
            offset
                ..offset
                    .checked_add(8)
                    .ok_or(FdtError::Truncated { offset, needed: 8 })?,
        )
        .ok_or(FdtError::Truncated { offset, needed: 8 })?
        .try_into()
        .map_err(|_| FdtError::Truncated { offset, needed: 8 })?;
    Ok(u64::from_be_bytes(raw))
}

fn checked_end(start: usize, len: usize, limit: usize) -> Result<usize, FdtError> {
    let end = start.checked_add(len).ok_or(FdtError::Truncated {
        offset: start,
        needed: len,
    })?;
    if end > limit {
        return Err(FdtError::Truncated {
            offset: start,
            needed: len,
        });
    }
    Ok(end)
}

fn parse_header(bytes: &[u8]) -> Result<Header, FdtError> {
    if bytes.len() < HEADER_SIZE {
        return Err(FdtError::Truncated {
            offset: bytes.len(),
            needed: HEADER_SIZE - bytes.len(),
        });
    }
    let magic = be_u32(bytes, 0)?;
    if magic != MAGIC {
        return Err(FdtError::BadMagic(magic));
    }
    let total = be_u32(bytes, 4)? as usize;
    if !(HEADER_SIZE..=bytes.len()).contains(&total) {
        return Err(FdtError::InvalidHeader("totalsize is outside the input"));
    }
    let version = be_u32(bytes, 20)?;
    if version != VERSION {
        return Err(FdtError::UnsupportedVersion(version));
    }
    let structure = be_u32(bytes, 8)? as usize;
    let strings = be_u32(bytes, 12)? as usize;
    let reservations = be_u32(bytes, 16)? as usize;
    let strings_size = be_u32(bytes, 32)? as usize;
    let structure_size = be_u32(bytes, 36)? as usize;
    if structure < HEADER_SIZE
        || strings < HEADER_SIZE
        || reservations < HEADER_SIZE
        || !structure.is_multiple_of(4)
        || !strings.is_multiple_of(4)
        || !reservations.is_multiple_of(8)
    {
        return Err(FdtError::InvalidHeader(
            "unaligned or overlapping block offset",
        ));
    }
    let structure_end = checked_end(structure, structure_size, total)
        .map_err(|_| FdtError::InvalidHeader("structure block exceeds totalsize"))?;
    let strings_end = checked_end(strings, strings_size, total)
        .map_err(|_| FdtError::InvalidHeader("strings block exceeds totalsize"))?;
    if structure < strings_end && strings < structure_end {
        return Err(FdtError::InvalidHeader(
            "structure and strings blocks overlap",
        ));
    }
    Ok(Header {
        total,
        structure,
        structure_size,
        strings,
        strings_size,
        reservations,
    })
}

fn validate_reservations(bytes: &[u8], header: &Header) -> Result<(), FdtError> {
    let structure_end = header.structure + header.structure_size;
    let strings_end = header.strings + header.strings_size;
    let mut cursor = header.reservations;
    loop {
        let end = checked_end(cursor, 16, header.total)
            .map_err(|_| FdtError::InvalidReservationMap { offset: cursor })?;
        let address = be_u64(bytes, cursor)?;
        let size = be_u64(bytes, cursor + 8)?;
        if address == 0 && size == 0 {
            if cursor < strings_end && header.strings < end
                || cursor < structure_end && header.structure < end
            {
                return Err(FdtError::InvalidHeader(
                    "reservation map overlaps another block",
                ));
            }
            return Ok(());
        }
        cursor = end;
    }
}

fn align4(value: usize) -> Result<usize, FdtError> {
    value
        .checked_add(3)
        .map(|value| value & !3)
        .ok_or(FdtError::InvalidStructure("offset overflow"))
}

fn parse(bytes: &[u8]) -> Result<Node, FdtError> {
    let header = parse_header(bytes)?;
    validate_reservations(bytes, &header)?;
    let structure_end = header.structure + header.structure_size;
    let strings_end = header.strings + header.strings_size;
    let strings = bytes
        .get(header.strings..strings_end)
        .ok_or(FdtError::InvalidHeader(
            "strings block is outside totalsize",
        ))?;
    let mut cursor = header.structure;
    let mut stack: Vec<Node> = Vec::new();
    let mut root = None;
    let mut node_count = 0usize;
    let mut ended = false;
    while cursor < structure_end {
        let token_offset = cursor;
        let token = be_u32(bytes, cursor)?;
        cursor += 4;
        match token {
            BEGIN_NODE => {
                if ended || root.is_some() && stack.is_empty() {
                    return Err(FdtError::InvalidStructure("multiple root nodes"));
                }
                if stack.len() >= MAX_DEPTH || node_count >= MAX_NODES {
                    return Err(FdtError::InvalidStructure(
                        "node depth/count limit exceeded",
                    ));
                }
                let tail = bytes
                    .get(cursor..structure_end)
                    .ok_or(FdtError::InvalidStructure("node name outside structure"))?;
                let len = tail
                    .iter()
                    .position(|byte| *byte == 0)
                    .ok_or(FdtError::InvalidStructure("unterminated node name"))?;
                let name = std::str::from_utf8(&tail[..len])
                    .map_err(|_| FdtError::InvalidUtf8 { offset: cursor })?
                    .to_string();
                if stack.is_empty() && !name.is_empty() || !stack.is_empty() && name.is_empty() {
                    return Err(FdtError::InvalidStructure("invalid root/child node name"));
                }
                let path = match stack.last() {
                    None => "/".to_string(),
                    Some(parent) if parent.path == "/" => format!("/{name}"),
                    Some(parent) => format!("{}/{name}", parent.path),
                };
                if let Some(parent) = stack.last()
                    && parent.children.iter().any(|child| child.name == name)
                {
                    return Err(FdtError::DuplicateNode { path });
                }
                stack.push(Node::new(name, path));
                node_count += 1;
                cursor = align4(cursor + len + 1)?;
                if cursor > structure_end {
                    return Err(FdtError::InvalidStructure("node name exceeds structure"));
                }
            }
            END_NODE => {
                let node = stack
                    .pop()
                    .ok_or(FdtError::InvalidStructure("END_NODE without BEGIN_NODE"))?;
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(node);
                } else if root.replace(node).is_some() {
                    return Err(FdtError::InvalidStructure("multiple root nodes"));
                }
            }
            PROP => {
                let len = be_u32(bytes, cursor)? as usize;
                let name_offset = be_u32(bytes, cursor + 4)? as usize;
                cursor = checked_end(cursor, 8, structure_end)?;
                let data_end = checked_end(cursor, len, structure_end)?;
                let name_tail = strings.get(name_offset..).ok_or(FdtError::InvalidString {
                    offset: header.strings + name_offset,
                })?;
                let name_len = name_tail.iter().position(|byte| *byte == 0).ok_or(
                    FdtError::InvalidString {
                        offset: header.strings + name_offset,
                    },
                )?;
                let property = std::str::from_utf8(&name_tail[..name_len])
                    .map_err(|_| FdtError::InvalidUtf8 {
                        offset: header.strings + name_offset,
                    })?
                    .to_string();
                let node = stack
                    .last_mut()
                    .ok_or(FdtError::InvalidStructure("property outside a node"))?;
                let value = bytes[cursor..data_end].to_vec();
                if node.properties.insert(property.clone(), value).is_some() {
                    return Err(FdtError::DuplicateProperty {
                        path: node.path.clone(),
                        property,
                    });
                }
                cursor = align4(data_end)?;
                if cursor > structure_end {
                    return Err(FdtError::InvalidStructure("property exceeds structure"));
                }
            }
            NOP => {}
            END => {
                if !stack.is_empty() || root.is_none() {
                    return Err(FdtError::InvalidStructure("END before the root was closed"));
                }
                ended = true;
                if bytes[cursor..structure_end].iter().any(|byte| *byte != 0) {
                    return Err(FdtError::InvalidStructure("data follows END"));
                }
                cursor = structure_end;
            }
            _ => {
                return Err(FdtError::InvalidToken {
                    offset: token_offset,
                    token,
                });
            }
        }
    }
    if !ended || !stack.is_empty() {
        return Err(FdtError::InvalidStructure("missing END"));
    }
    root.ok_or(FdtError::InvalidStructure("missing root"))
}

fn invalid(path: &str, property: &'static str) -> FdtError {
    FdtError::InvalidProperty {
        path: path.to_string(),
        property,
    }
}

fn missing(path: &str, property: &'static str) -> FdtError {
    FdtError::MissingProperty {
        path: path.to_string(),
        property,
    }
}

fn cell(bytes: &[u8], path: &str, property: &'static str) -> Result<u32, FdtError> {
    if bytes.len() != 4 {
        return Err(invalid(path, property));
    }
    be_u32(bytes, 0).map_err(|_| invalid(path, property))
}

fn cells(bytes: &[u8], path: &str, property: &'static str) -> Result<Vec<u32>, FdtError> {
    if !bytes.len().is_multiple_of(4) {
        return Err(invalid(path, property));
    }
    (0..bytes.len() / 4)
        .map(|index| cell(&bytes[index * 4..index * 4 + 4], path, property))
        .collect()
}

fn string<'a>(bytes: &'a [u8], path: &str, property: &'static str) -> Result<&'a str, FdtError> {
    if bytes.last() != Some(&0) || bytes[..bytes.len().saturating_sub(1)].contains(&0) {
        return Err(invalid(path, property));
    }
    std::str::from_utf8(&bytes[..bytes.len() - 1]).map_err(|_| invalid(path, property))
}

fn string_list(bytes: &[u8], path: &str, property: &'static str) -> Result<Vec<String>, FdtError> {
    if bytes.last() != Some(&0) {
        return Err(invalid(path, property));
    }
    let mut result = Vec::new();
    for item in bytes[..bytes.len() - 1].split(|byte| *byte == 0) {
        if item.is_empty() {
            return Err(invalid(path, property));
        }
        result.push(
            std::str::from_utf8(item)
                .map_err(|_| invalid(path, property))?
                .to_string(),
        );
    }
    if result.is_empty() {
        return Err(invalid(path, property));
    }
    Ok(result)
}

fn number(cells: &[u32]) -> Option<u64> {
    match cells {
        [] => Some(0),
        [value] => Some(u64::from(*value)),
        [high, low] => Some((u64::from(*high) << 32) | u64::from(*low)),
        _ => None,
    }
}

fn cell_count(node: &Node, name: &'static str, inherited: usize) -> Result<usize, FdtError> {
    let count = node
        .u32_property(name)?
        .map_or(inherited, |value| value as usize);
    if count > 2 {
        return Err(invalid(&node.path, name));
    }
    Ok(count)
}

fn interrupts_extended_mmode(node: &Node) -> Result<Option<bool>, FdtError> {
    let Some(bytes) = node.property("interrupts-extended") else {
        return Ok(None);
    };
    let values = cells(bytes, &node.path, "interrupts-extended")?;
    if values.is_empty() || !values.len().is_multiple_of(2) {
        return Err(invalid(&node.path, "interrupts-extended"));
    }
    let mut mmode = None;
    for pair in values.as_chunks::<2>().0 {
        let level = match pair[1] {
            11 => true,
            9 => false,
            _ => return Err(invalid(&node.path, "interrupts-extended")),
        };
        if mmode.is_some_and(|previous| previous != level) {
            return Err(invalid(&node.path, "interrupts-extended"));
        }
        mmode = Some(level);
    }
    Ok(mmode)
}

fn aplic_mmode(
    node: &Node,
    aplic_children: &BTreeSet<u32>,
    phandles: &BTreeMap<u32, &Node>,
) -> Result<Option<bool>, FdtError> {
    if node.property("riscv,children").is_some() {
        return Ok(Some(true));
    }
    if let Some(phandle) = node.phandle()?
        && aplic_children.contains(&phandle)
    {
        return Ok(Some(false));
    }
    if let Some(phandle) = node.u32_property("msi-parent")? {
        let target = phandles
            .get(&phandle)
            .copied()
            .ok_or(FdtError::UnknownPhandle {
                path: node.path.clone(),
                phandle,
            })?;
        return interrupts_extended_mmode(target);
    }
    interrupts_extended_mmode(node)
}

fn registers(
    node: &Node,
    address_cells: usize,
    size_cells: usize,
) -> Result<Vec<MemRegion>, FdtError> {
    let bytes = node
        .property("reg")
        .ok_or_else(|| missing(&node.path, "reg"))?;
    let cells = cells(bytes, &node.path, "reg")?;
    let stride = address_cells + size_cells;
    if stride == 0 || cells.is_empty() || !cells.len().is_multiple_of(stride) {
        return Err(invalid(&node.path, "reg"));
    }
    cells
        .chunks_exact(stride)
        .map(|entry| {
            let base = number(&entry[..address_cells]).ok_or_else(|| invalid(&node.path, "reg"))?;
            let size = number(&entry[address_cells..]).ok_or_else(|| invalid(&node.path, "reg"))?;
            Ok(MemRegion::new(base, size))
        })
        .collect()
}

fn frontend_kind(compatibles: &[String]) -> Option<DeviceKind> {
    frontends()
        .iter()
        .find(|frontend| frontend.matches(compatibles).is_some())
        .map(|frontend| frontend.kind)
}

/// Discover the optional `/soc/pci@` ECAM host bridge node: reg (ECAM) plus the three
/// QEMU GPEX ranges and the AIA `msi-parent` link. Anything else fails closed.
fn discover_pci(
    node: &Node,
    inherited_address_cells: usize,
    inherited_size_cells: usize,
    phandles: &BTreeMap<u32, &Node>,
    discovery: &mut Discovery,
) -> Result<(), FdtError> {
    if discovery.pcie.is_some() {
        return Err(FdtError::UnsupportedTopology {
            path: node.path.clone(),
            detail: "multiple PCIe host bridges are not supported".to_string(),
        });
    }
    let regs = registers(node, inherited_address_cells, inherited_size_cells)?;
    if regs.len() != 1 || regs[0].size == 0 {
        return Err(invalid(&node.path, "reg"));
    }
    let ecam = regs[0];
    let ranges_bytes = node
        .property("ranges")
        .ok_or_else(|| missing(&node.path, "ranges"))?;
    let values = cells(ranges_bytes, &node.path, "ranges")?;
    if values.len() < 21 || !values.len().is_multiple_of(7) {
        return Err(invalid(&node.path, "ranges"));
    }
    let mut pio: Option<(u64, u64)> = None;
    let mut mmio32: Option<(u64, u64)> = None;
    let mut mmio64: Option<(u64, u64)> = None;
    for entry in values.chunks(7) {
        let kind = entry[0] & 0x0300_0000;
        let parent = (u64::from(entry[3]) << 32) | u64::from(entry[4]);
        let size = (u64::from(entry[5]) << 32) | u64::from(entry[6]);
        let slot = match kind {
            0x0100_0000 => &mut pio,
            0x0200_0000 => &mut mmio32,
            0x0300_0000 => &mut mmio64,
            _ => return Err(invalid(&node.path, "ranges")),
        };
        if slot.replace((parent, size)).is_some() {
            return Err(invalid(&node.path, "ranges"));
        }
    }
    let (
        Some((pio_base, pio_size)),
        Some((mmio32_base, mmio32_size)),
        Some((mmio64_base, mmio64_size)),
    ) = (pio, mmio32, mmio64)
    else {
        return Err(invalid(&node.path, "ranges"));
    };
    let msi_parent = node
        .u32_property("msi-parent")?
        .ok_or_else(|| missing(&node.path, "msi-parent"))?;
    let target = phandles.get(&msi_parent).ok_or(FdtError::UnknownPhandle {
        path: node.path.clone(),
        phandle: msi_parent,
    })?;
    let compat = target.compatible()?.unwrap_or_default();
    if !compat
        .iter()
        .any(|item| item == "qemu,imsics" || item == "riscv,imsics")
    {
        return Err(FdtError::UnsupportedTopology {
            path: node.path.clone(),
            detail: "PCIe msi-parent must be an IMSIC".to_string(),
        });
    }
    if let Some(raw) = node.property("iommu-map") {
        let map = cells(raw, &node.path, "iommu-map")?;
        if map.len() != 4 || map[0] != 0 || map[2] != 0 || map[3] != 0x1_0000 {
            return Err(FdtError::UnsupportedTopology {
                path: node.path.clone(),
                detail: "PCIe iommu-map must map RIDs 0..0xffff to one IOMMU".to_string(),
            });
        }
        let iommu_phandle = map[1];
        let target = phandles
            .get(&iommu_phandle)
            .ok_or(FdtError::UnknownPhandle {
                path: node.path.clone(),
                phandle: iommu_phandle,
            })?;
        if !target
            .compatible()?
            .unwrap_or_default()
            .iter()
            .any(|item| item == "riscv,iommu")
        {
            return Err(FdtError::UnsupportedTopology {
                path: node.path.clone(),
                detail: "PCIe iommu-map must reference a riscv,iommu node".to_string(),
            });
        }
        discovery.pci_iommu_map = Some(iommu_phandle);
    }
    discovery.pcie = Some(devices::PcieSpec {
        ecam_base: ecam.base,
        ecam_size: ecam.size,
        mmio32_base,
        mmio32_size,
        mmio64_base,
        mmio64_size,
        pio_base,
        pio_size,
    });
    Ok(())
}

fn discover_console(
    root: &Node,
    devices: &[(DeviceSpec, String)],
) -> Result<Option<String>, FdtError> {
    let chosen = root.children.iter().find(|node| node.path == "/chosen");
    let aliases = root.children.iter().find(|node| node.path == "/aliases");
    let selected = if let Some(node) = chosen {
        node.property("stdout-path")
            .map(|bytes| string(bytes, &node.path, "stdout-path"))
            .transpose()?
    } else {
        None
    };
    let selected = match selected {
        Some(path) => Some(path),
        None => aliases
            .and_then(|node| node.property("serial0"))
            .map(|bytes| string(bytes, "/aliases", "serial0"))
            .transpose()?,
    };
    let Some(selected) = selected else {
        return Ok(None);
    };
    let path = selected.split(':').next().unwrap_or_default();
    let valid = path.starts_with('/')
        && devices.iter().any(|(device, candidate)| {
            candidate == path && device.device_kind() == DeviceKind::Uart8250
        });
    if !valid {
        return Err(FdtError::UnsupportedTopology {
            path: "/chosen".to_string(),
            detail: format!("console path {selected:?} does not name an enabled UART"),
        });
    }
    Ok(Some(path.to_string()))
}

fn collect_phandles<'a>(node: &'a Node, map: &mut BTreeMap<u32, &'a Node>) -> Result<(), FdtError> {
    if let Some(phandle) = node.phandle()?
        && (phandle == 0 || map.insert(phandle, node).is_some())
    {
        return Err(FdtError::DuplicatePhandle(phandle));
    }
    for child in &node.children {
        collect_phandles(child, map)?;
    }
    Ok(())
}

fn validate_references(node: &Node, phandles: &BTreeMap<u32, &Node>) -> Result<(), FdtError> {
    for property in ["interrupt-parent", "regmap", "cpu", "msi-parent"] {
        if let Some(phandle) = node.u32_property(property)?
            && !phandles.contains_key(&phandle)
        {
            return Err(FdtError::UnknownPhandle {
                path: node.path.clone(),
                phandle,
            });
        }
    }
    if let Some(bytes) = node.property("riscv,children") {
        for phandle in cells(bytes, &node.path, "riscv,children")? {
            if !phandles.contains_key(&phandle) {
                return Err(FdtError::UnknownPhandle {
                    path: node.path.clone(),
                    phandle,
                });
            }
        }
    }
    if let Some(bytes) = node.property("riscv,delegation") {
        let values = cells(bytes, &node.path, "riscv,delegation")?;
        if values.len() != 3 {
            return Err(invalid(&node.path, "riscv,delegation"));
        }
        if !phandles.contains_key(&values[0]) {
            return Err(FdtError::UnknownPhandle {
                path: node.path.clone(),
                phandle: values[0],
            });
        }
    }
    if let Some(bytes) = node.property("interrupts-extended") {
        let values = cells(bytes, &node.path, "interrupts-extended")?;
        if !values.len().is_multiple_of(2) {
            return Err(invalid(&node.path, "interrupts-extended"));
        }
        for phandle in values.iter().step_by(2) {
            if !phandles.contains_key(phandle) {
                return Err(FdtError::UnknownPhandle {
                    path: node.path.clone(),
                    phandle: *phandle,
                });
            }
        }
    }
    for child in &node.children {
        validate_references(child, phandles)?;
    }
    Ok(())
}

fn collect_aplic_children(node: &Node, children: &mut BTreeSet<u32>) -> Result<(), FdtError> {
    if let Some(bytes) = node.property("riscv,children") {
        for phandle in cells(bytes, &node.path, "riscv,children")? {
            if !children.insert(phandle) {
                return Err(FdtError::UnsupportedTopology {
                    path: node.path.clone(),
                    detail: format!("APLIC child phandle {phandle} referenced twice"),
                });
            }
        }
    }
    for child in &node.children {
        collect_aplic_children(child, children)?;
    }
    Ok(())
}

fn is_imsic_target(target: &Node) -> Result<bool, FdtError> {
    let compat = target.compatible()?.unwrap_or_default();
    Ok(compat
        .iter()
        .any(|item| item == "qemu,imsics" || item == "riscv,imsics"))
}

fn is_aplic_target(target: &Node) -> Result<bool, FdtError> {
    let compat = target.compatible()?.unwrap_or_default();
    Ok(compat
        .iter()
        .any(|item| item == "qemu,aplic" || item == "riscv,aplic"))
}

/// Discover the optional `/soc/iommu@` platform IOMMU node (ADR 0054): `riscv,iommu`,
/// `#iommu-cells = 1`, one register window, four edge-low interrupts on an APLIC node,
/// and an IMSIC `msi-parent`. Anything else fails closed.
fn discover_iommu(
    node: &Node,
    inherited_address_cells: usize,
    inherited_size_cells: usize,
    inherited_interrupt_parent: Option<u32>,
    phandles: &BTreeMap<u32, &Node>,
    discovery: &mut Discovery,
) -> Result<(), FdtError> {
    if discovery.iommu.is_some() {
        return Err(FdtError::UnsupportedTopology {
            path: node.path.clone(),
            detail: "multiple IOMMU nodes are not supported".to_string(),
        });
    }
    let phandle = node
        .phandle()?
        .ok_or_else(|| missing(&node.path, "phandle"))?;
    if node.u32_property("#iommu-cells")? != Some(1) {
        return Err(FdtError::UnsupportedTopology {
            path: node.path.clone(),
            detail: "IOMMU requires #iommu-cells = 1".to_string(),
        });
    }
    let regs = registers(node, inherited_address_cells, inherited_size_cells)?;
    if regs.len() != 1 || regs[0].size == 0 {
        return Err(invalid(&node.path, "reg"));
    }
    let range = regs[0];
    let msi_parent = node
        .u32_property("msi-parent")?
        .ok_or_else(|| missing(&node.path, "msi-parent"))?;
    let target = phandles.get(&msi_parent).ok_or(FdtError::UnknownPhandle {
        path: node.path.clone(),
        phandle: msi_parent,
    })?;
    if !is_imsic_target(target)? {
        return Err(FdtError::UnsupportedTopology {
            path: node.path.clone(),
            detail: "IOMMU msi-parent must be an IMSIC".to_string(),
        });
    }
    let irq_parent_phandle = node
        .u32_property("interrupt-parent")?
        .or(inherited_interrupt_parent)
        .ok_or_else(|| missing(&node.path, "interrupt-parent"))?;
    let irq_parent = phandles
        .get(&irq_parent_phandle)
        .ok_or(FdtError::UnknownPhandle {
            path: node.path.clone(),
            phandle: irq_parent_phandle,
        })?;
    if !is_aplic_target(irq_parent)? || !discovery.aplic_children.contains(&irq_parent_phandle) {
        return Err(FdtError::UnsupportedTopology {
            path: node.path.clone(),
            detail: "IOMMU wired interrupts must target the S-level APLIC".to_string(),
        });
    }
    let irq_cells = cells(
        node.property("interrupts")
            .ok_or_else(|| missing(&node.path, "interrupts"))?,
        &node.path,
        "interrupts",
    )?;
    if irq_cells.len() != 8 {
        return Err(invalid(&node.path, "interrupts"));
    }
    let irq_base = irq_cells[0];
    if irq_base == 0 {
        return Err(invalid(&node.path, "interrupts"));
    }
    for entry in 0..4u32 {
        if irq_cells[entry as usize * 2] != irq_base + entry
            || irq_cells[entry as usize * 2 + 1] != 1
        {
            return Err(invalid(&node.path, "interrupts"));
        }
    }
    discovery.iommu = Some(devices::IommuSpec {
        base: range.base,
        size: range.size,
        irq_base,
    });
    discovery.iommu_phandle = Some(phandle);
    Ok(())
}

#[derive(Default)]
struct Discovery {
    ram: Vec<MemRegion>,
    devices: Vec<(DeviceSpec, String)>,
    irq_wires: Vec<IrqWire>,
    harts: Vec<u32>,
    interrupt_controllers: BTreeMap<u32, u32>,
    aplic_children: BTreeSet<u32>,
    timebase_hz: Option<u64>,
    pcie: Option<devices::PcieSpec>,
    iommu: Option<devices::IommuSpec>,
    iommu_phandle: Option<u32>,
    pci_iommu_map: Option<u32>,
}

fn external_irq(
    node: &Node,
    inherited_parent: Option<u32>,
    phandles: &BTreeMap<u32, &Node>,
) -> Result<Option<u32>, FdtError> {
    let parent = if let Some(phandle) = node.u32_property("interrupt-parent")? {
        let target = phandles
            .get(&phandle)
            .copied()
            .ok_or(FdtError::UnknownPhandle {
                path: node.path.clone(),
                phandle,
            })?;
        Some(target)
    } else if let Some(phandle) = inherited_parent {
        let target = phandles
            .get(&phandle)
            .copied()
            .ok_or(FdtError::UnknownPhandle {
                path: node.path.clone(),
                phandle,
            })?;
        Some(target)
    } else {
        None
    };
    if let Some(bytes) = node.property("interrupts-extended") {
        let values = cells(bytes, &node.path, "interrupts-extended")?;
        if values.len() < 2 {
            return Err(FdtError::UnsupportedTopology {
                path: node.path.clone(),
                detail: "only one external IRQ is supported".to_string(),
            });
        }
        let target = phandles
            .get(&values[0])
            .copied()
            .ok_or(FdtError::UnknownPhandle {
                path: node.path.clone(),
                phandle: values[0],
            })?;
        let cells_len = target.u32_property("#interrupt-cells")?.unwrap_or(0) as usize;
        if cells_len == 0 || values.len() != 1 + cells_len {
            return Err(FdtError::UnsupportedTopology {
                path: node.path.clone(),
                detail: "only one external IRQ is supported".to_string(),
            });
        }
        return controller_irq(node, target, &values[1..]).map(Some);
    }
    let Some(bytes) = node.property("interrupts") else {
        return Ok(None);
    };
    let values = cells(bytes, &node.path, "interrupts")?;
    let parent = parent.ok_or_else(|| missing(&node.path, "interrupt-parent"))?;
    let cells_len = parent.u32_property("#interrupt-cells")?.unwrap_or(0) as usize;
    if cells_len == 0 || values.len() != cells_len {
        return Err(FdtError::UnsupportedTopology {
            path: node.path.clone(),
            detail: "only one external IRQ is supported".to_string(),
        });
    }
    controller_irq(node, parent, &values).map(Some)
}

fn controller_irq(node: &Node, parent: &Node, specifier: &[u32]) -> Result<u32, FdtError> {
    let compatibles = parent.compatible()?.unwrap_or_default();
    match frontend_kind(&compatibles) {
        Some(DeviceKind::Plic) => {
            if parent.u32_property("#interrupt-cells")? != Some(1) {
                return Err(FdtError::UnsupportedTopology {
                    path: node.path.clone(),
                    detail: "external IRQ parent is not a one-cell PLIC".to_string(),
                });
            }
            if specifier.len() != 1 {
                return Err(FdtError::UnsupportedTopology {
                    path: node.path.clone(),
                    detail: "PLIC interrupt specifier must be one cell".to_string(),
                });
            }
            Ok(specifier[0])
        }
        Some(DeviceKind::Aplic) => {
            if parent.u32_property("#interrupt-cells")? != Some(2) {
                return Err(FdtError::UnsupportedTopology {
                    path: node.path.clone(),
                    detail: "external IRQ parent is not a two-cell APLIC".to_string(),
                });
            }
            if specifier.len() != 2 {
                return Err(FdtError::UnsupportedTopology {
                    path: node.path.clone(),
                    detail: "APLIC interrupt specifier must be two cells".to_string(),
                });
            }
            if !matches!(specifier[1], 1 | 2 | 4 | 8) {
                return Err(FdtError::UnsupportedTopology {
                    path: node.path.clone(),
                    detail: "APLIC trigger type is not a level/edge encoding".to_string(),
                });
            }
            Ok(specifier[0])
        }
        _ => Err(FdtError::UnsupportedTopology {
            path: node.path.clone(),
            detail: "external IRQ parent is not a one-cell PLIC".to_string(),
        }),
    }
}

fn discover_cpu(
    node: &Node,
    address_cells: usize,
    size_cells: usize,
    discovery: &mut Discovery,
) -> Result<(), FdtError> {
    if size_cells != 0 {
        return Err(invalid(&node.path, "reg"));
    }
    let ranges = registers(node, address_cells, size_cells)?;
    if ranges.len() != 1 {
        return Err(invalid(&node.path, "reg"));
    }
    let hart = u32::try_from(ranges[0].base).map_err(|_| invalid(&node.path, "reg"))?;
    if discovery.harts.contains(&hart) {
        return Err(FdtError::UnsupportedTopology {
            path: node.path.clone(),
            detail: format!("duplicate hart ID {hart}"),
        });
    }
    discovery.harts.push(hart);
    let mut found_intc = false;
    for child in &node.children {
        if child
            .compatible()?
            .is_some_and(|list| list.iter().any(|item| item == "riscv,cpu-intc"))
        {
            if found_intc {
                return Err(FdtError::UnsupportedTopology {
                    path: node.path.clone(),
                    detail: "multiple CPU interrupt controllers".to_string(),
                });
            }
            found_intc = true;
            let phandle = child
                .phandle()?
                .ok_or_else(|| missing(&child.path, "phandle"))?;
            discovery.interrupt_controllers.insert(phandle, hart);
        }
    }
    if !found_intc {
        return Err(FdtError::UnsupportedTopology {
            path: node.path.clone(),
            detail: "CPU lacks riscv,cpu-intc".to_string(),
        });
    }
    Ok(())
}

fn discover_node(
    node: &Node,
    inherited_address_cells: usize,
    inherited_size_cells: usize,
    inherited_interrupt_parent: Option<u32>,
    phandles: &BTreeMap<u32, &Node>,
    discovery: &mut Discovery,
) -> Result<(), FdtError> {
    if !node.enabled()? {
        return Ok(());
    }
    let compatibles = node.compatible()?;
    let device_type = node
        .property("device_type")
        .map(|bytes| string(bytes, &node.path, "device_type"))
        .transpose()?;
    let is_pci = device_type == Some("pci")
        || compatibles
            .as_ref()
            .is_some_and(|list| list.iter().any(|item| item == "pci-host-ecam-generic"));
    if is_pci {
        discover_pci(
            node,
            inherited_address_cells,
            inherited_size_cells,
            phandles,
            discovery,
        )?;
        return Ok(());
    }
    if compatibles
        .as_ref()
        .is_some_and(|list| list.iter().any(|item| item == "riscv,iommu"))
    {
        discover_iommu(
            node,
            inherited_address_cells,
            inherited_size_cells,
            inherited_interrupt_parent,
            phandles,
            discovery,
        )?;
        return Ok(());
    }
    let address_cells = cell_count(node, "#address-cells", inherited_address_cells)?;
    let size_cells = cell_count(node, "#size-cells", inherited_size_cells)?;
    let interrupt_parent = node
        .u32_property("interrupt-parent")?
        .or(inherited_interrupt_parent);
    if node
        .property("ranges")
        .is_some_and(|ranges| !ranges.is_empty())
    {
        return Err(FdtError::UnsupportedTopology {
            path: node.path.clone(),
            detail: "non-identity bus address translation is not implemented".to_string(),
        });
    }
    if node.path == "/cpus" {
        discovery.timebase_hz = Some(u64::from(
            node.u32_property("timebase-frequency")?
                .ok_or_else(|| missing(&node.path, "timebase-frequency"))?,
        ));
    }
    if device_type == Some("memory") {
        discovery.ram.extend(registers(
            node,
            inherited_address_cells,
            inherited_size_cells,
        )?);
    } else if device_type == Some("cpu") {
        discover_cpu(
            node,
            inherited_address_cells,
            inherited_size_cells,
            discovery,
        )?;
    } else if let Some(compatibles) = compatibles.as_ref() {
        let known = frontend_kind(compatibles);
        if known.is_some() && node.property("reg").is_none() {
            return Err(missing(&node.path, "reg"));
        }
        if node.property("reg").is_some() {
            let kind = known.ok_or_else(|| FdtError::UnsupportedCompatible {
                path: node.path.clone(),
                compatible: compatibles.join(","),
            })?;
            let ranges = registers(node, inherited_address_cells, inherited_size_cells)?;
            if ranges.len() != 1 {
                return Err(FdtError::UnsupportedTopology {
                    path: node.path.clone(),
                    detail: "multi-window devices are not supported".to_string(),
                });
            }
            let range = ranges[0];
            let irq = if matches!(
                kind,
                DeviceKind::Uart8250 | DeviceKind::GoldfishRtc | DeviceKind::VirtioMmio
            ) {
                external_irq(node, inherited_interrupt_parent, phandles)?
            } else {
                None
            };
            let (mmode, msimode, num_sources, num_ids, guests, children) = match kind {
                DeviceKind::Imsic => {
                    if node.u32_property("#interrupt-cells")? != Some(0)
                        || node.property("msi-controller").is_none()
                    {
                        return Err(FdtError::UnsupportedTopology {
                            path: node.path.clone(),
                            detail: "IMSIC requires #interrupt-cells = 0 and msi-controller"
                                .to_string(),
                        });
                    }
                    let mmode = interrupts_extended_mmode(node)?;
                    // QEMU emits `riscv,guest-index-bits = ceil(log2(guests + 1))` on
                    // the S-level IMSIC only. An external DTB is packed tightly: the
                    // guest file count takes the whole stride (`2^bits - 1`), the only
                    // count that round-trips this field (`BoardSpec::validate` enforces
                    // the same set: 0, 1, 3, 7).
                    let guests = match node.u32_property("riscv,guest-index-bits")? {
                        None => 0,
                        Some(bits) if bits <= 3 => (1u8 << bits) - 1,
                        Some(_) => {
                            return Err(FdtError::UnsupportedTopology {
                                path: node.path.clone(),
                                detail: "IMSIC riscv,guest-index-bits exceeds 3".to_string(),
                            });
                        }
                    };
                    if mmode == Some(true) && guests != 0 {
                        return Err(FdtError::UnsupportedTopology {
                            path: node.path.clone(),
                            detail: "M-level IMSIC has no guest files".to_string(),
                        });
                    }
                    (
                        mmode,
                        false,
                        None,
                        node.u32_property("riscv,num-ids")?,
                        guests,
                        false,
                    )
                }
                DeviceKind::Aplic => {
                    if node.u32_property("#interrupt-cells")? != Some(2)
                        || node.u32_property("#address-cells")? != Some(0)
                    {
                        return Err(FdtError::UnsupportedTopology {
                            path: node.path.clone(),
                            detail: "APLIC requires #interrupt-cells = 2 and #address-cells = 0"
                                .to_string(),
                        });
                    }
                    let has_msi_parent = node.property("msi-parent").is_some();
                    let has_extended = node.property("interrupts-extended").is_some();
                    if has_msi_parent == has_extended {
                        return Err(FdtError::UnsupportedTopology {
                            path: node.path.clone(),
                            detail:
                                "APLIC must declare exactly one of msi-parent or interrupts-extended"
                                    .to_string(),
                        });
                    }
                    (
                        aplic_mmode(node, &discovery.aplic_children, phandles)?,
                        has_msi_parent,
                        node.u32_property("riscv,num-sources")?,
                        None,
                        0,
                        node.property("riscv,children").is_some(),
                    )
                }
                _ => (None, false, None, None, 0, false),
            };
            let binding = NodeBinding {
                path: &node.path,
                compatible: compatibles.first().map_or("", String::as_str),
                base: range.base,
                size: range.size,
                irq,
                ndev: node.u32_property("riscv,ndev")?,
                mmode,
                msimode,
                num_sources,
                num_ids,
                guests,
                children,
            };
            let spec = discover(&binding, compatibles)?;
            if let Some(source) = irq {
                discovery.irq_wires.push(IrqWire {
                    device: kind,
                    base: range.base,
                    source,
                });
            }
            discovery.devices.push((spec, node.path.clone()));
        }
    }
    for child in &node.children {
        discover_node(
            child,
            address_cells,
            size_cells,
            interrupt_parent,
            phandles,
            discovery,
        )?;
    }
    Ok(())
}

fn hart_intc_phandles(
    harts: &[u32],
    intcs: &BTreeMap<u32, u32>,
    path: &str,
) -> Result<Vec<u32>, FdtError> {
    harts
        .iter()
        .map(|hart| {
            intcs
                .iter()
                .find_map(|(phandle, mapped)| (*mapped == *hart).then_some(*phandle))
                .ok_or_else(|| FdtError::UnsupportedTopology {
                    path: path.to_string(),
                    detail: format!("hart {hart} lacks an interrupt-controller phandle"),
                })
        })
        .collect()
}

fn validate_controller_interrupts(
    node: &Node,
    harts: &[u32],
    intcs: &BTreeMap<u32, u32>,
    phandles: &BTreeMap<u32, &Node>,
    aplic_children: &BTreeSet<u32>,
) -> Result<(), FdtError> {
    if !node.enabled()? {
        return Ok(());
    }
    if let Some(kind) = frontend_kind(&node.compatible()?.unwrap_or_default()) {
        match kind {
            DeviceKind::Plic | DeviceKind::Aclint => {
                let expected_lines = if kind == DeviceKind::Plic {
                    [11, 9]
                } else {
                    [3, 7]
                };
                let values = cells(
                    node.property("interrupts-extended")
                        .ok_or_else(|| missing(&node.path, "interrupts-extended"))?,
                    &node.path,
                    "interrupts-extended",
                )?;
                let mut expected = Vec::with_capacity(harts.len() * 4);
                for phandle in hart_intc_phandles(harts, intcs, &node.path)? {
                    expected.extend_from_slice(&[
                        phandle,
                        expected_lines[0],
                        phandle,
                        expected_lines[1],
                    ]);
                }
                if values != expected {
                    return Err(FdtError::UnsupportedTopology {
                        path: node.path.clone(),
                        detail: "interrupts-extended does not match fixed M/S hart routing"
                            .to_string(),
                    });
                }
            }
            DeviceKind::Imsic => {
                let values = cells(
                    node.property("interrupts-extended")
                        .ok_or_else(|| missing(&node.path, "interrupts-extended"))?,
                    &node.path,
                    "interrupts-extended",
                )?;
                let line = if interrupts_extended_mmode(node)? == Some(true) {
                    11
                } else {
                    9
                };
                let mut expected = Vec::with_capacity(harts.len() * 2);
                for phandle in hart_intc_phandles(harts, intcs, &node.path)? {
                    expected.extend_from_slice(&[phandle, line]);
                }
                if values != expected {
                    return Err(FdtError::UnsupportedTopology {
                        path: node.path.clone(),
                        detail: "IMSIC interrupts-extended does not match harts in order"
                            .to_string(),
                    });
                }
            }
            DeviceKind::Aplic => {
                let has_children = node.property("riscv,children").is_some();
                let mmode = aplic_mmode(node, aplic_children, phandles)?;
                if let Some(msi_parent) = node.u32_property("msi-parent")? {
                    let target = phandles.get(&msi_parent).copied().ok_or_else(|| {
                        FdtError::UnknownPhandle {
                            path: node.path.clone(),
                            phandle: msi_parent,
                        }
                    })?;
                    if frontend_kind(&target.compatible()?.unwrap_or_default())
                        != Some(DeviceKind::Imsic)
                    {
                        return Err(FdtError::UnsupportedTopology {
                            path: node.path.clone(),
                            detail: "APLIC msi-parent must reference an IMSIC".to_string(),
                        });
                    }
                    if interrupts_extended_mmode(target)? != mmode {
                        return Err(FdtError::UnsupportedTopology {
                            path: node.path.clone(),
                            detail: "APLIC msi-parent privilege level mismatch".to_string(),
                        });
                    }
                } else {
                    let values = cells(
                        node.property("interrupts-extended")
                            .ok_or_else(|| missing(&node.path, "interrupts-extended"))?,
                        &node.path,
                        "interrupts-extended",
                    )?;
                    let line = if mmode == Some(true) { 11 } else { 9 };
                    let mut expected = Vec::with_capacity(harts.len() * 2);
                    for phandle in hart_intc_phandles(harts, intcs, &node.path)? {
                        expected.extend_from_slice(&[phandle, line]);
                    }
                    if values != expected {
                        return Err(FdtError::UnsupportedTopology {
                            path: node.path.clone(),
                            detail: "APLIC interrupts-extended does not match harts in order"
                                .to_string(),
                        });
                    }
                }
                if has_children {
                    let child_values = cells(
                        node.property("riscv,children").unwrap(),
                        &node.path,
                        "riscv,children",
                    )?;
                    if child_values.len() != 1 {
                        return Err(invalid(&node.path, "riscv,children"));
                    }
                    let child_phandle = child_values[0];
                    let child = phandles.get(&child_phandle).copied().ok_or_else(|| {
                        FdtError::UnknownPhandle {
                            path: node.path.clone(),
                            phandle: child_phandle,
                        }
                    })?;
                    if frontend_kind(&child.compatible()?.unwrap_or_default())
                        != Some(DeviceKind::Aplic)
                        || !child
                            .phandle()?
                            .is_some_and(|phandle| aplic_children.contains(&phandle))
                        || child.property("riscv,children").is_some()
                    {
                        return Err(FdtError::UnsupportedTopology {
                            path: node.path.clone(),
                            detail: "APLIC riscv,children must name a leaf APLIC child".to_string(),
                        });
                    }
                    if let Some(bytes) = node.property("riscv,delegation") {
                        let values = cells(bytes, &node.path, "riscv,delegation")?;
                        let num_sources = node.u32_property("riscv,num-sources")?.unwrap_or(0);
                        if values != [child_phandle, 1, num_sources] {
                            return Err(invalid(&node.path, "riscv,delegation"));
                        }
                    }
                } else if node.property("riscv,delegation").is_some() {
                    return Err(FdtError::UnsupportedTopology {
                        path: node.path.clone(),
                        detail: "APLIC riscv,delegation requires riscv,children".to_string(),
                    });
                }
            }
            _ => {}
        }
    }
    for child in &node.children {
        validate_controller_interrupts(child, harts, intcs, phandles, aplic_children)?;
    }
    Ok(())
}

/// Parse an external DTB and construct a validated board using only registered frontends.
pub fn board_from_dtb(bytes: &[u8]) -> Result<BoardSpec, FdtError> {
    let root = parse(bytes)?;
    let mut phandles = BTreeMap::new();
    collect_phandles(&root, &mut phandles)?;
    validate_references(&root, &phandles)?;
    let mut discovery = Discovery::default();
    collect_aplic_children(&root, &mut discovery.aplic_children)?;
    discover_node(&root, 2, 1, None, &phandles, &mut discovery)?;
    discovery.harts.sort_unstable();
    let expected_harts: Vec<u32> = (0..discovery.harts.len() as u32).collect();
    if discovery.harts != expected_harts {
        return Err(FdtError::UnsupportedTopology {
            path: "/cpus".to_string(),
            detail: "enabled hart IDs must be contiguous from zero".to_string(),
        });
    }
    validate_controller_interrupts(
        &root,
        &discovery.harts,
        &discovery.interrupt_controllers,
        &phandles,
        &discovery.aplic_children,
    )?;
    let has_aia = discovery
        .devices
        .iter()
        .any(|(spec, _)| matches!(spec.device_kind(), DeviceKind::Imsic | DeviceKind::Aplic));
    let has_h = cpu_advertises(&root, "h")?;
    discovery.devices.sort_by_key(|device| {
        (
            frontends()
                .iter()
                .position(|frontend| frontend.kind == device.0.device_kind())
                .unwrap_or(usize::MAX),
            // Multi-instance frontends (virtio-mmio) keep a stable address order.
            device.0.base(),
        )
    });
    discovery.irq_wires.sort_by_key(|wire| wire.source);
    let console_path = discover_console(&root, &discovery.devices)?;
    let iommu = match (discovery.iommu, discovery.pci_iommu_map) {
        (Some(spec), Some(mapped))
            if discovery.iommu_phandle == Some(mapped) && discovery.pcie.is_some() =>
        {
            Some(spec)
        }
        (Some(_), _) => {
            return Err(FdtError::UnsupportedTopology {
                path: "/soc".to_string(),
                detail: "IOMMU node requires a matching PCIe iommu-map".to_string(),
            });
        }
        (None, Some(_)) => {
            return Err(FdtError::UnsupportedTopology {
                path: "/soc".to_string(),
                detail: "PCIe iommu-map references a missing IOMMU node".to_string(),
            });
        }
        (None, None) => None,
    };
    let board = BoardSpec {
        name: "external-dtb",
        harts: discovery.harts.len() as u32,
        ram: discovery.ram,
        devices: discovery.devices.iter().map(|device| device.0).collect(),
        device_paths: discovery
            .devices
            .into_iter()
            .map(|device| device.1)
            .collect(),
        console_path,
        timebase_hz: discovery
            .timebase_hz
            .ok_or_else(|| missing("/cpus", "timebase-frequency"))?,
        irq_wires: discovery.irq_wires,
        accel: None,
        simt: None,
        pcie: discovery.pcie,
        iommu,
        default_profile: match (has_aia, has_h) {
            (true, true) => crate::board::hypervisor_aia_profile(),
            (true, false) => crate::board::aia_profile(),
            (false, true) => {
                isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_h()
            }
            (false, false) => isa::Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs(),
        },
    };
    board.validate()?;
    Ok(board)
}

/// True when an enabled CPU node advertises extension `ext` in
/// `riscv,isa-extensions`.
fn cpu_advertises(root: &Node, ext: &str) -> Result<bool, FdtError> {
    fn walk(node: &Node, ext: &str) -> Result<bool, FdtError> {
        let is_cpu = node
            .property("device_type")
            .is_some_and(|raw| raw.strip_suffix(b"\0").unwrap_or(raw) == b"cpu");
        if is_cpu
            && node.enabled()?
            && let Some(raw) = node.property("riscv,isa-extensions")
            && string_list(raw, &node.path, "riscv,isa-extensions")?
                .iter()
                .any(|name| name == ext)
        {
            return Ok(true);
        }
        for child in &node.children {
            if walk(child, ext)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    walk(root, ext)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dtb::{DtbConfig, build_dtb};
    use crate::memory::Memory;
    use hart::Bus;

    #[test]
    fn generated_tree_discovers_ram_devices_and_two_hart_irq_geometry() {
        let bytes = build_dtb(&DtbConfig::default().with_harts(2));
        let board = board_from_dtb(&bytes).unwrap();
        let expected = BoardSpec::virt_1g().with_harts(2);
        assert_eq!(board.harts, expected.harts);
        assert_eq!(board.ram, expected.ram);
        assert_eq!(board.devices, expected.devices);
        assert_eq!(board.device_paths, expected.device_paths);
        assert_eq!(board.console_path, expected.console_path);
        assert_eq!(board.timebase_hz, expected.timebase_hz);
        assert_eq!(board.irq_wires, expected.irq_wires);

        let mut memory = Memory::from_dtb(&bytes).unwrap();
        memory
            .write(crate::board::VIRT_UART_BASE, 1, u64::from(b'X'))
            .unwrap();
        assert_eq!(memory.uart_output(), b"X");
    }

    #[test]
    fn full_platform_tree_round_trips_through_discovery() {
        let bytes = build_dtb(&DtbConfig::virt_full());
        let board = board_from_dtb(&bytes).unwrap();
        let expected = BoardSpec::virt_full();
        assert_eq!(board.harts, expected.harts);
        assert_eq!(board.ram, expected.ram);
        assert_eq!(board.devices, expected.devices);
        assert_eq!(board.device_paths, expected.device_paths);
        assert_eq!(board.console_path, expected.console_path);
        assert_eq!(board.timebase_hz, expected.timebase_hz);
        // Discovery sorts wires by PLIC source; the preset lists UART/RTC first.
        let mut wires = board.irq_wires;
        let mut expected_wires = expected.irq_wires;
        wires.sort_by_key(|wire| wire.source);
        expected_wires.sort_by_key(|wire| wire.source);
        assert_eq!(wires, expected_wires);

        let mut memory = Memory::from_dtb(&bytes).unwrap();
        assert_eq!(memory.read(0x1000_1000, 4).unwrap(), 0x7472_6976); // virtio magic
        assert_eq!(memory.read(0x1000_1008, 4).unwrap(), 0); // empty slot DEVICE_ID
        assert_eq!(
            memory.read(0x1010_0010, 8).unwrap(),
            0x4746_4320_554d_4551 // fw_cfg DMA signature
        );
    }

    #[test]
    fn pcie_dtb_discovers_host_bridge_windows_and_round_trips() {
        let pci = crate::dtb::PciConfig {
            ecam_base: 0x3000_0000,
            ecam_size: 0x1000_0000,
            mmio32_base: 0x4000_0000,
            mmio32_size: 0x4000_0000,
            mmio64_base: 0x4_0000_0000,
            mmio64_size: 0x4_0000_0000,
            pio_base: 0x0300_0000,
            pio_size: 0x1_0000,
        };
        let bytes = build_dtb(&DtbConfig::virt_aia().with_pci(pci));
        let board = board_from_dtb(&bytes).unwrap();
        assert_eq!(board.pcie, Some(devices::PcieSpec::virt_default()));
        assert_eq!(board.default_profile, crate::board::aia_profile());
        // Frozen AIA DTB stays PCIe-free.
        let frozen = build_dtb(&DtbConfig::virt_aia());
        assert_eq!(board_from_dtb(&frozen).unwrap().pcie, None);
    }

    #[test]
    fn iommu_dtb_discovers_subset_and_rejects_half_topologies() {
        let pci = crate::dtb::PciConfig {
            ecam_base: 0x3000_0000,
            ecam_size: 0x1000_0000,
            mmio32_base: 0x4000_0000,
            mmio32_size: 0x4000_0000,
            mmio64_base: 0x4_0000_0000,
            mmio64_size: 0x4_0000_0000,
            pio_base: 0x0300_0000,
            pio_size: 0x1_0000,
        };
        let iommu = crate::dtb::IommuConfig {
            base: 0x0301_0000,
            size: 0x1000,
            irq_base: 36,
        };
        let bytes = build_dtb(&DtbConfig::virt_aia().with_pci(pci).with_iommu(iommu));
        let board = board_from_dtb(&bytes).unwrap();
        assert_eq!(board.iommu, Some(devices::IommuSpec::virt_default()));
        assert_eq!(board.pcie, Some(devices::PcieSpec::virt_default()));
        assert_eq!(board.default_profile, crate::board::aia_profile());
        // PCIe-only and frozen AIA DTBs remain IOMMU-free.
        let pcie_only = build_dtb(&DtbConfig::virt_aia().with_pci(pci));
        assert_eq!(board_from_dtb(&pcie_only).unwrap().iommu, None);
        assert_eq!(
            board_from_dtb(&build_dtb(&DtbConfig::virt_aia()))
                .unwrap()
                .iommu,
            None
        );
        // An IOMMU node without a PCIe iommu-map fails closed.
        let mut bad = bytes.clone();
        let needle = b"iommu-map";
        let mut replaced = false;
        let mut cursor = 0;
        while let Some(pos) = bad[cursor..]
            .windows(needle.len())
            .position(|w| w == needle)
        {
            let start = cursor + pos;
            bad[start..start + needle.len()].copy_from_slice(b"iommu-maP");
            replaced = true;
            cursor = start + needle.len();
        }
        assert!(replaced);
        assert!(board_from_dtb(&bad).is_err());
        // A PCIe iommu-map referencing a non-riscv,iommu node fails closed.
        let mut bad = bytes.clone();
        let needle = b"riscv,iommu\0";
        let mut replaced = false;
        let mut cursor = 0;
        while let Some(pos) = bad[cursor..]
            .windows(needle.len())
            .position(|w| w == needle)
        {
            let start = cursor + pos;
            bad[start..start + needle.len()].copy_from_slice(b"riscv,ioMMu\0");
            replaced = true;
            cursor = start + needle.len();
        }
        assert!(replaced);
        assert!(board_from_dtb(&bad).is_err());
    }

    #[test]
    fn console_uses_stdout_then_serial_alias_and_rejects_non_uart_targets() {
        let bytes = build_dtb(&DtbConfig::default());
        let board = board_from_dtb(&bytes).unwrap();
        let devices: Vec<(DeviceSpec, String)> =
            board.devices.into_iter().zip(board.device_paths).collect();
        let mut root = parse(&bytes).unwrap();
        let chosen = root
            .children
            .iter()
            .position(|node| node.path == "/chosen")
            .unwrap();
        root.children[chosen].properties.remove("stdout-path");
        assert_eq!(
            discover_console(&root, &devices).unwrap(),
            Some("/soc/serial@10000000".to_string())
        );
        root.children[chosen].properties.insert(
            "stdout-path".to_string(),
            b"/soc/serial@10000000:115200n8\0".to_vec(),
        );
        assert_eq!(
            discover_console(&root, &devices).unwrap(),
            Some("/soc/serial@10000000".to_string())
        );
        root.children[chosen]
            .properties
            .insert("stdout-path".to_string(), b"/soc/rtc@101000\0".to_vec());
        assert!(discover_console(&root, &devices).is_err());
    }

    #[test]
    fn every_truncated_prefix_fails_without_a_partial_board() {
        let bytes = build_dtb(&DtbConfig::default().with_harts(2));
        for end in 0..bytes.len() {
            assert!(
                board_from_dtb(&bytes[..end]).is_err(),
                "accepted prefix {end}"
            );
        }
        assert!(board_from_dtb(&bytes).is_ok());
    }

    #[test]
    fn malformed_headers_and_unknown_devices_fail_closed() {
        let bytes = build_dtb(&DtbConfig::default());
        let mut bad = bytes.clone();
        bad[0] = 0;
        assert!(matches!(board_from_dtb(&bad), Err(FdtError::BadMagic(_))));
        let mut bad = bytes.clone();
        bad[4..8].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(matches!(
            board_from_dtb(&bad),
            Err(FdtError::InvalidHeader(_))
        ));
        let mut bad = bytes.clone();
        let offset = bad
            .windows(8)
            .position(|window| window == b"ns16550a")
            .unwrap();
        bad[offset..offset + 8].copy_from_slice(b"vendor,x");
        assert!(matches!(
            board_from_dtb(&bad),
            Err(FdtError::UnsupportedCompatible { .. })
        ));
    }

    #[test]
    fn bad_plic_geometry_is_not_silently_clamped() {
        let mut bytes = build_dtb(&DtbConfig::default());
        let offset = bytes
            .windows(4)
            .position(|window| window == 95u32.to_be_bytes())
            .unwrap();
        bytes[offset..offset + 4].copy_from_slice(&0u32.to_be_bytes());
        assert!(matches!(
            board_from_dtb(&bytes),
            Err(FdtError::Frontend(FrontendError::InvalidProperty {
                property: "riscv,ndev",
                ..
            }))
        ));
    }

    #[test]
    fn bad_phandle_references_are_typed_errors() {
        let bytes = build_dtb(&DtbConfig::default());
        let mut root = parse(&bytes).unwrap();
        let phandles = &BTreeMap::new();
        let poweroff = root
            .children
            .iter_mut()
            .find(|node| node.name == "poweroff")
            .unwrap();
        poweroff
            .properties
            .insert("regmap".to_string(), 99u32.to_be_bytes().to_vec());
        assert!(matches!(
            validate_references(&root, phandles),
            Err(FdtError::UnknownPhandle { phandle: 99, .. })
        ));
    }

    #[test]
    fn dt_timebase_reaches_the_rtc() {
        let config = DtbConfig {
            timebase_hz: 1_000_000,
            ..DtbConfig::default()
        };
        let board = board_from_dtb(&build_dtb(&config)).unwrap();
        let mut memory = Memory::new(&board).unwrap();
        memory.tick();
        assert_eq!(memory.read(crate::board::VIRT_RTC_BASE, 4).unwrap(), 1_000);
    }

    #[test]
    fn plic_geometry_constructor_retains_dt_ndev() {
        let mut plic = devices::Plic::with_geometry(0, 0x1000, 1, 7);
        assert_eq!(plic.ndev(), 7);
        plic.set_level(8, true);
        assert!(!plic.meip(0));
    }
}
