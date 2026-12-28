// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Versioned checkpoint container (ADR 0011): header, canonical sections, fail-closed parse.
//!
//! Layout (all little-endian):
//! - 140-byte header: magic `SIMIRCHK`, format version/ABI, state/device ABI, flags,
//!   reserved, section count, payload length, build artifact id, image identity (ELF
//!   SHA-256 or boot identity digest) and payload SHA-256.
//! - Payload: exactly nine sections in fixed ASCII key order, each framed as
//!   `key_len u16 + key + codec_version u32 + data_len u32 + data`.
//!
//! Every structural mismatch (magic, version/ABI, flags, count, length, checksum, section
//! key/order/version/trailing bytes) rejects the whole file before any state is touched.
//! Build identity is bound through [`crate::identity`]; restore-time cross-checks live in
//! `memory`/`machine` and remain transactional.

use std::fmt;

use devices::DeviceStateError;
use fabric::RamError;
use hart::{State, StateError};
use isa::Profile;

use crate::board::BoardSpec;
use crate::boot::{BOOT_DESCRIPTOR_LEN, boot_digest};
use crate::identity;
use crate::sha256::{hex, sha256};

pub const MAGIC: &[u8; 8] = b"SIMIRCHK";
pub const FORMAT_VERSION: u32 = 2;
pub const FORMAT_ABI: u32 = 1;
pub const STATE_ABI: u32 = 2;
pub const DEVICE_ABI: u32 = 1;
pub const SECTION_CODEC_VERSION: u32 = 1;
pub const HEADER_LEN: usize = 140;
/// Canonical section keys in strictly ascending ASCII order.
pub const SECTION_KEYS: [&str; 9] = [
    "board",
    "boot",
    "devices",
    "harts",
    "memory",
    "meta",
    "profile",
    "ram",
    "scheduler",
];

pub(crate) const SCHEDULER_SINGLE: u8 = 0;
pub(crate) const SCHEDULER_SMP: u8 = 1;
const SCHEDULER_LEN: usize = 21;

/// Boot section kind for ELF-loaded machines (1 byte: `[0]`).
pub(crate) const BOOT_ELF_KIND: u8 = 0;
/// Boot section kind for boot-asset-loaded machines (161 bytes: `[1] + descriptor[160]`).
pub(crate) const BOOT_IDENTITY_KIND: u8 = 1;
const BOOT_SECTION_IDENTITY_LEN: usize = 1 + BOOT_DESCRIPTOR_LEN;

/// Fail-closed checkpoint errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckpointError {
    Truncated,
    BadMagic,
    UnsupportedFormatVersion(u32),
    UnsupportedFormatAbi(u32),
    UnsupportedStateAbi(u32),
    UnsupportedDeviceAbi(u32),
    NonZeroFlags(u32),
    NonZeroReserved(u32),
    BadSectionCount(u32),
    LengthMismatch {
        expected: u64,
        found: u64,
    },
    PayloadChecksum,
    Corrupt(&'static str),
    Unsupported(&'static str),
    MissingSection(&'static str),
    UnknownSection(String),
    SectionVersion {
        key: &'static str,
        version: u32,
    },
    ArtifactMismatch {
        expected: String,
        found: String,
    },
    ImageMismatch {
        expected: String,
        found: String,
    },
    BootMismatch {
        expected: String,
        found: String,
    },
    BoardMismatch,
    ProfileMismatch {
        expected: u64,
        found: u64,
    },
    HartCountMismatch {
        expected: u32,
        found: u32,
    },
    HartState {
        hart: u32,
        error: StateError,
    },
    DeviceState {
        index: usize,
        error: DeviceStateError,
    },
    Ram(RamError),
    ReservationMismatch {
        hart: u32,
    },
    SchedulerKind {
        expected: &'static str,
        found: &'static str,
    },
    NextHartOutOfRange {
        next: u32,
        harts: u32,
    },
}

impl fmt::Display for CheckpointError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => write!(f, "checkpoint is truncated"),
            Self::BadMagic => write!(f, "checkpoint magic is not SIMIRCHK"),
            Self::UnsupportedFormatVersion(v) => write!(f, "unsupported checkpoint format {v}"),
            Self::UnsupportedFormatAbi(v) => write!(f, "unsupported checkpoint format abi {v}"),
            Self::UnsupportedStateAbi(v) => write!(f, "unsupported checkpoint state abi {v}"),
            Self::UnsupportedDeviceAbi(v) => write!(f, "unsupported checkpoint device abi {v}"),
            Self::NonZeroFlags(v) => write!(f, "checkpoint flags 0x{v:x} are not supported"),
            Self::NonZeroReserved(v) => write!(f, "checkpoint reserved field 0x{v:x} is nonzero"),
            Self::BadSectionCount(v) => write!(f, "checkpoint section count {v} is invalid"),
            Self::LengthMismatch { expected, found } => {
                write!(
                    f,
                    "checkpoint length mismatch: expected {expected}, found {found}"
                )
            }
            Self::PayloadChecksum => write!(f, "checkpoint payload checksum mismatch"),
            Self::Corrupt(what) => write!(f, "checkpoint is corrupt: {what}"),
            Self::Unsupported(what) => write!(f, "checkpoint is unsupported: {what}"),
            Self::MissingSection(key) => write!(f, "checkpoint is missing section {key:?}"),
            Self::UnknownSection(key) => write!(f, "checkpoint has unknown section {key:?}"),
            Self::SectionVersion { key, version } => {
                write!(f, "section {key:?} has unsupported codec version {version}")
            }
            Self::ArtifactMismatch { expected, found } => {
                write!(f, "artifact mismatch: expected {expected}, found {found}")
            }
            Self::ImageMismatch { expected, found } => {
                write!(f, "ELF image mismatch: expected {expected}, found {found}")
            }
            Self::BootMismatch { expected, found } => {
                write!(
                    f,
                    "checkpoint boot identity mismatch: expected {expected}, found {found}"
                )
            }
            Self::BoardMismatch => write!(f, "checkpoint board does not match this machine"),
            Self::ProfileMismatch { expected, found } => {
                write!(
                    f,
                    "profile mismatch: expected {}, found {}",
                    hex_profile_bits(*expected),
                    hex_profile_bits(*found)
                )
            }
            Self::HartCountMismatch { expected, found } => {
                write!(f, "hart count mismatch: expected {expected}, found {found}")
            }
            Self::HartState { hart, error } => write!(f, "hart {hart} state: {error}"),
            Self::DeviceState { index, error } => write!(f, "device {index} state: {error}"),
            Self::Ram(error) => write!(f, "checkpoint RAM: {error}"),
            Self::ReservationMismatch { hart } => {
                write!(
                    f,
                    "hart {hart} reservation disagrees with the bus reservation table"
                )
            }
            Self::SchedulerKind { expected, found } => {
                write!(
                    f,
                    "scheduler kind mismatch: expected {expected}, found {found}"
                )
            }
            Self::NextHartOutOfRange { next, harts } => {
                write!(f, "next hart {next} outside 0..{harts}")
            }
        }
    }
}

impl std::error::Error for CheckpointError {}

/// Public summary of a checkpoint container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointInfo {
    pub format_version: u32,
    pub format_abi: u32,
    pub state_abi: u32,
    pub device_abi: u32,
    pub artifact_id: [u8; 32],
    pub image_sha256: [u8; 32],
    pub payload_len: u64,
    pub sections: Vec<SectionInfo>,
}

impl CheckpointInfo {
    pub fn artifact_hex(&self) -> String {
        hex(&self.artifact_id)
    }

    pub fn image_sha256_hex(&self) -> String {
        hex(&self.image_sha256)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionInfo {
    pub key: &'static str,
    pub codec_version: u32,
    pub len: u32,
}

/// Bounds-checked little-endian reader for section payloads.
pub(crate) struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    pub(crate) fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    pub(crate) fn take(
        &mut self,
        len: usize,
        what: &'static str,
    ) -> Result<&'a [u8], CheckpointError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or(CheckpointError::Corrupt(what))?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or(CheckpointError::Corrupt(what))?;
        self.pos = end;
        Ok(slice)
    }

    pub(crate) fn u8(&mut self, what: &'static str) -> Result<u8, CheckpointError> {
        Ok(self.take(1, what)?[0])
    }

    pub(crate) fn u16(&mut self, what: &'static str) -> Result<u16, CheckpointError> {
        let bytes: [u8; 2] = self.take(2, what)?.try_into().expect("2 bytes");
        Ok(u16::from_le_bytes(bytes))
    }

    pub(crate) fn u32(&mut self, what: &'static str) -> Result<u32, CheckpointError> {
        let bytes: [u8; 4] = self.take(4, what)?.try_into().expect("4 bytes");
        Ok(u32::from_le_bytes(bytes))
    }

    pub(crate) fn u64(&mut self, what: &'static str) -> Result<u64, CheckpointError> {
        let bytes: [u8; 8] = self.take(8, what)?.try_into().expect("8 bytes");
        Ok(u64::from_le_bytes(bytes))
    }

    pub(crate) fn finish(self, what: &'static str) -> Result<(), CheckpointError> {
        if self.pos == self.bytes.len() {
            Ok(())
        } else {
            Err(CheckpointError::Corrupt(what))
        }
    }
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("header field in bounds"),
    )
}

fn u64_at(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(
        bytes[offset..offset + 8]
            .try_into()
            .expect("header field in bounds"),
    )
}

struct Parsed<'a> {
    format_version: u32,
    format_abi: u32,
    state_abi: u32,
    device_abi: u32,
    artifact_id: [u8; 32],
    image_sha256: [u8; 32],
    payload_len: u64,
    sections: [&'a [u8]; 9],
}

impl Parsed<'_> {
    fn into_info(self) -> CheckpointInfo {
        let sections = SECTION_KEYS
            .iter()
            .zip(self.sections)
            .map(|(key, data)| SectionInfo {
                key,
                codec_version: SECTION_CODEC_VERSION,
                len: u32::try_from(data.len()).expect("section length parsed from u32"),
            })
            .collect();
        CheckpointInfo {
            format_version: self.format_version,
            format_abi: self.format_abi,
            state_abi: self.state_abi,
            device_abi: self.device_abi,
            artifact_id: self.artifact_id,
            image_sha256: self.image_sha256,
            payload_len: self.payload_len,
            sections,
        }
    }
}

fn parse(bytes: &[u8]) -> Result<Parsed<'_>, CheckpointError> {
    if bytes.len() < HEADER_LEN {
        return Err(CheckpointError::Truncated);
    }
    if &bytes[0..8] != MAGIC {
        return Err(CheckpointError::BadMagic);
    }
    let format_version = u32_at(bytes, 8);
    if format_version != FORMAT_VERSION {
        return Err(CheckpointError::UnsupportedFormatVersion(format_version));
    }
    let format_abi = u32_at(bytes, 12);
    if format_abi != FORMAT_ABI {
        return Err(CheckpointError::UnsupportedFormatAbi(format_abi));
    }
    let state_abi = u32_at(bytes, 16);
    if state_abi != STATE_ABI {
        return Err(CheckpointError::UnsupportedStateAbi(state_abi));
    }
    let device_abi = u32_at(bytes, 20);
    if device_abi != DEVICE_ABI {
        return Err(CheckpointError::UnsupportedDeviceAbi(device_abi));
    }
    let flags = u32_at(bytes, 24);
    if flags != 0 {
        return Err(CheckpointError::NonZeroFlags(flags));
    }
    let reserved = u32_at(bytes, 28);
    if reserved != 0 {
        return Err(CheckpointError::NonZeroReserved(reserved));
    }
    let section_count = u32_at(bytes, 32);
    if section_count != SECTION_KEYS.len() as u32 {
        return Err(CheckpointError::BadSectionCount(section_count));
    }
    let payload_len = u64_at(bytes, 36);
    let found_len = bytes.len() as u64;
    let expected_len =
        (HEADER_LEN as u64)
            .checked_add(payload_len)
            .ok_or(CheckpointError::LengthMismatch {
                expected: u64::MAX,
                found: found_len,
            })?;
    if expected_len != found_len {
        return Err(CheckpointError::LengthMismatch {
            expected: expected_len,
            found: found_len,
        });
    }
    let artifact_id: [u8; 32] = bytes[44..76].try_into().expect("32 bytes");
    let image_sha256: [u8; 32] = bytes[76..108].try_into().expect("32 bytes");
    let payload_sha256: [u8; 32] = bytes[108..140].try_into().expect("32 bytes");
    let payload = &bytes[HEADER_LEN..];
    if sha256(payload) != payload_sha256 {
        return Err(CheckpointError::PayloadChecksum);
    }

    let mut cursor = Reader::new(payload);
    let mut sections: Vec<&[u8]> = Vec::with_capacity(SECTION_KEYS.len());
    for expected_key in SECTION_KEYS {
        if cursor.remaining() == 0 {
            return Err(CheckpointError::MissingSection(expected_key));
        }
        let key_len = usize::from(cursor.u16("truncated section header")?);
        let raw_key = cursor.take(key_len, "truncated section key")?;
        let key = std::str::from_utf8(raw_key)
            .map_err(|_| CheckpointError::Corrupt("section key is not ASCII"))?;
        if key != expected_key {
            if SECTION_KEYS.contains(&key) {
                return Err(CheckpointError::Corrupt(
                    "checkpoint sections are out of order or duplicated",
                ));
            }
            return Err(CheckpointError::UnknownSection(key.to_string()));
        }
        let version = cursor.u32("truncated section header")?;
        if version != SECTION_CODEC_VERSION {
            return Err(CheckpointError::SectionVersion {
                key: expected_key,
                version,
            });
        }
        let len = cursor.u32("truncated section header")? as usize;
        let data = cursor.take(len, "truncated section data")?;
        sections.push(data);
    }
    if cursor.remaining() != 0 {
        return Err(CheckpointError::Corrupt(
            "checkpoint payload has trailing bytes",
        ));
    }
    let sections: [&[u8]; 9] = sections
        .try_into()
        .map_err(|_| CheckpointError::Corrupt("checkpoint section count"))?;
    Ok(Parsed {
        format_version,
        format_abi,
        state_abi,
        device_abi,
        artifact_id,
        image_sha256,
        payload_len,
        sections,
    })
}

/// Parse and validate the container structure, checksums and section framing.
///
/// This does not compare the build artifact id or meta version with the running build;
/// use [`verify_checkpoint`] for that.
pub fn inspect_checkpoint(bytes: &[u8]) -> Result<CheckpointInfo, CheckpointError> {
    parse(bytes).map(Parsed::into_info)
}

/// Validate the container plus this build's artifact id and version meta section.
pub fn verify_checkpoint(bytes: &[u8]) -> Result<CheckpointInfo, CheckpointError> {
    let parsed = parse(bytes)?;
    check_build_identity(&parsed)?;
    Ok(parsed.into_info())
}

fn check_build_identity(parsed: &Parsed<'_>) -> Result<(), CheckpointError> {
    let artifact = identity::artifact_id();
    if parsed.artifact_id != artifact {
        return Err(CheckpointError::ArtifactMismatch {
            expected: hex(&artifact),
            found: hex(&parsed.artifact_id),
        });
    }
    let expected_meta = encode_meta();
    if parsed.sections[5] != expected_meta.as_slice() {
        return Err(CheckpointError::Corrupt(
            "meta section does not match this build version",
        ));
    }
    Ok(())
}

/// Expected source identity for restoring a checkpoint: an ELF digest for ELF-loaded
/// machines, or a boot identity digest for boot-asset-loaded machines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RestoreIdentity {
    Elf([u8; 32]),
    Boot([u8; 32]),
}

/// Sections required by a restore, already structure/identity validated.
#[derive(Debug)]
pub(crate) struct RestoreSections<'a> {
    pub(crate) board: &'a [u8],
    pub(crate) devices: &'a [u8],
    pub(crate) harts: &'a [u8],
    pub(crate) memory: &'a [u8],
    pub(crate) profile: &'a [u8],
    pub(crate) ram: &'a [u8],
    pub(crate) scheduler: &'a [u8],
}

/// Validate container, build identity, meta version and source identity for restore.
///
/// ELF machines only accept ELF checkpoints (header = ELF SHA-256); boot machines only
/// accept boot checkpoints (boot section descriptor + header = boot identity digest).
/// Mixing the two or restoring against different assets fails closed.
pub(crate) fn sections_for_restore<'a>(
    bytes: &'a [u8],
    expected: RestoreIdentity,
) -> Result<RestoreSections<'a>, CheckpointError> {
    let parsed = parse(bytes)?;
    check_build_identity(&parsed)?;
    let descriptor = boot_descriptor(parsed.sections[1])?;
    match expected {
        RestoreIdentity::Elf(expected_image) => {
            if descriptor.is_some() {
                return Err(CheckpointError::BootMismatch {
                    expected: "ELF image".into(),
                    found: "boot identity".into(),
                });
            }
            if parsed.image_sha256 != expected_image {
                return Err(CheckpointError::ImageMismatch {
                    expected: hex(&expected_image),
                    found: hex(&parsed.image_sha256),
                });
            }
        }
        RestoreIdentity::Boot(expected_digest) => {
            let Some(descriptor) = descriptor else {
                return Err(CheckpointError::BootMismatch {
                    expected: "boot identity".into(),
                    found: "ELF image".into(),
                });
            };
            if boot_digest(descriptor) != parsed.image_sha256 {
                return Err(CheckpointError::Corrupt(
                    "boot identity digest does not match the header",
                ));
            }
            if parsed.image_sha256 != expected_digest {
                return Err(CheckpointError::BootMismatch {
                    expected: hex(&expected_digest),
                    found: hex(&parsed.image_sha256),
                });
            }
        }
    }
    Ok(RestoreSections {
        board: parsed.sections[0],
        devices: parsed.sections[2],
        harts: parsed.sections[3],
        memory: parsed.sections[4],
        profile: parsed.sections[6],
        ram: parsed.sections[7],
        scheduler: parsed.sections[8],
    })
}

/// Boot section for ELF-loaded machines: one byte `[BOOT_ELF_KIND]`.
pub(crate) fn encode_boot_elf() -> Vec<u8> {
    vec![BOOT_ELF_KIND]
}

/// Boot section for boot-asset-loaded machines: `[BOOT_IDENTITY_KIND] + descriptor[160]`.
pub(crate) fn encode_boot_identity(descriptor: &[u8; BOOT_DESCRIPTOR_LEN]) -> Vec<u8> {
    let mut out = Vec::with_capacity(BOOT_SECTION_IDENTITY_LEN);
    out.push(BOOT_IDENTITY_KIND);
    out.extend_from_slice(descriptor);
    out
}

/// Decode the boot section: `Ok(None)` for ELF, `Ok(Some(descriptor))` for boot assets.
fn boot_descriptor(bytes: &[u8]) -> Result<Option<&[u8; BOOT_DESCRIPTOR_LEN]>, CheckpointError> {
    match bytes {
        [BOOT_ELF_KIND] => Ok(None),
        [BOOT_IDENTITY_KIND, rest @ ..] if rest.len() == BOOT_DESCRIPTOR_LEN => Ok(Some(
            rest.try_into().expect("boot descriptor length checked"),
        )),
        _ => Err(CheckpointError::Corrupt("boot section is malformed")),
    }
}

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
}

/// Canonical board identity bytes: any board topology/profile change rejects restore.
pub(crate) fn encode_board(board: &BoardSpec) -> Vec<u8> {
    let mut out = Vec::new();
    put_bytes(&mut out, board.name.as_bytes());
    out.extend_from_slice(&board.harts.to_le_bytes());
    out.extend_from_slice(&(board.ram.len() as u32).to_le_bytes());
    for region in &board.ram {
        out.extend_from_slice(&region.base.to_le_bytes());
        out.extend_from_slice(&region.size.to_le_bytes());
    }
    out.extend_from_slice(&(board.devices.len() as u32).to_le_bytes());
    for spec in &board.devices {
        let (base, size) = spec.base_size();
        let ndev = match spec {
            devices::DeviceSpec::Plic { ndev, .. } => *ndev,
            _ => 0,
        };
        out.push(spec.device_kind().tag());
        out.extend_from_slice(&base.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&ndev.to_le_bytes());
        // AIA devices append their geometry; non-AIA boards keep the original bytes.
        match spec {
            devices::DeviceSpec::Imsic {
                num_ids,
                mmode,
                guests,
                ..
            } => {
                out.extend_from_slice(&num_ids.to_le_bytes());
                out.push(u8::from(*mmode));
                // Boards with guest files append the guest count; boards without them
                // keep their original bytes (and checkpoint identity) unchanged.
                if *guests != 0 {
                    out.push(*guests);
                }
            }
            devices::DeviceSpec::Aplic {
                num_sources,
                iprio_bits,
                msimode,
                mmode,
                children,
                ..
            } => {
                out.extend_from_slice(&num_sources.to_le_bytes());
                out.extend_from_slice(&iprio_bits.to_le_bytes());
                out.push(u8::from(*msimode));
                out.push(u8::from(*mmode));
                out.push(u8::from(*children));
            }
            _ => {}
        }
    }
    out.extend_from_slice(&(board.device_paths.len() as u32).to_le_bytes());
    for path in &board.device_paths {
        put_bytes(&mut out, path.as_bytes());
    }
    match &board.console_path {
        Some(path) => {
            out.push(1);
            put_bytes(&mut out, path.as_bytes());
        }
        None => out.push(0),
    }
    out.extend_from_slice(&board.timebase_hz.to_le_bytes());
    out.extend_from_slice(&(board.irq_wires.len() as u32).to_le_bytes());
    for wire in &board.irq_wires {
        out.push(wire.device.tag());
        out.extend_from_slice(&wire.base.to_le_bytes());
        out.extend_from_slice(&wire.source.to_le_bytes());
    }
    let profile_bits = board.default_profile.bits();
    out.extend_from_slice(&(profile_bits as u32).to_le_bytes());
    // Profiles that use extension bits above bit 31 append the high word; legacy profiles
    // keep their original 4-byte encoding and frozen board identity unchanged.
    if profile_bits >> 32 != 0 {
        out.extend_from_slice(&((profile_bits >> 32) as u32).to_le_bytes());
    }
    // Boards with an accelerator append its typed geometry (tag 1); boards without one keep
    // the frozen board-identity bytes unchanged.
    if let Some(accel) = board.accel {
        out.push(1);
        out.extend_from_slice(&accel.base.to_le_bytes());
        out.extend_from_slice(&accel.size.to_le_bytes());
        out.extend_from_slice(&accel.tcm_bytes.to_le_bytes());
    }
    // Boards with a SIMT domain append its typed geometry (tag 2, distinct from the
    // accelerator tag so accel-only and SIMT-only boards cannot collide); other boards keep
    // the frozen board-identity bytes unchanged.
    if let Some(simt) = board.simt {
        out.push(2);
        out.extend_from_slice(&simt.base.to_le_bytes());
        out.extend_from_slice(&simt.size.to_le_bytes());
        out.extend_from_slice(&simt.shared_bytes.to_le_bytes());
    }
    // Boards with a PCIe root complex append the four typed windows (tag 3); other boards
    // keep the frozen board-identity bytes unchanged.
    if let Some(pcie) = board.pcie {
        out.push(3);
        for value in [
            pcie.ecam_base,
            pcie.ecam_size,
            pcie.mmio32_base,
            pcie.mmio32_size,
            pcie.mmio64_base,
            pcie.mmio64_size,
            pcie.pio_base,
            pcie.pio_size,
        ] {
            out.extend_from_slice(&value.to_le_bytes());
        }
    }
    // Boards with a platform IOMMU append its typed geometry (tag 4, distinct from the
    // PCIe tag); other boards keep the frozen board-identity bytes unchanged.
    if let Some(iommu) = board.iommu {
        out.push(4);
        out.extend_from_slice(&iommu.base.to_le_bytes());
        out.extend_from_slice(&iommu.size.to_le_bytes());
        out.extend_from_slice(&iommu.irq_base.to_le_bytes());
    }
    out
}

/// Canonical profile section: the ISA profile bits of the booted machine.
///
/// Profiles confined to bits 0..31 use the frozen 4-byte encoding; profiles that set
/// higher extension bits append the high word (8 bytes total).
pub(crate) fn encode_profile(profile: Profile) -> Vec<u8> {
    let bits = profile.bits();
    if bits >> 32 == 0 {
        (bits as u32).to_le_bytes().to_vec()
    } else {
        let mut out = Vec::with_capacity(8);
        out.extend_from_slice(&(bits as u32).to_le_bytes());
        out.extend_from_slice(&((bits >> 32) as u32).to_le_bytes());
        out
    }
}

pub(crate) fn decode_profile(bytes: &[u8]) -> Result<u64, CheckpointError> {
    match bytes {
        [lo0, lo1, lo2, lo3] => Ok(u64::from(u32::from_le_bytes([*lo0, *lo1, *lo2, *lo3]))),
        [lo0, lo1, lo2, lo3, hi0, hi1, hi2, hi3] => {
            let lo = u32::from_le_bytes([*lo0, *lo1, *lo2, *lo3]);
            let hi = u32::from_le_bytes([*hi0, *hi1, *hi2, *hi3]);
            Ok(u64::from(lo) | (u64::from(hi) << 32))
        }
        _ => Err(CheckpointError::Corrupt(
            "profile section must be 4 or 8 bytes",
        )),
    }
}

fn hex_profile_bits(bits: u64) -> String {
    if bits <= u64::from(u32::MAX) {
        format!("0x{:08x}", bits as u32)
    } else {
        format!("0x{bits:016x}")
    }
}

/// Meta section: length-prefixed build version string.
pub(crate) fn encode_meta() -> Vec<u8> {
    let mut out = Vec::new();
    put_bytes(&mut out, identity::VERSION.as_bytes());
    out
}

/// Harts section: count + per-hart length-prefixed `State::encode_checkpoint` payloads.
pub(crate) fn encode_harts(states: &[State]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(states.len() as u32).to_le_bytes());
    for state in states {
        let mut payload = Vec::new();
        state.encode_checkpoint(&mut payload);
        out.extend_from_slice(
            &u32::try_from(payload.len())
                .expect("fixed-size hart state fits u32")
                .to_le_bytes(),
        );
        out.extend_from_slice(&payload);
    }
    out
}

pub(crate) fn decode_harts(
    bytes: &[u8],
    profile: Profile,
    expected_count: u32,
) -> Result<Vec<State>, CheckpointError> {
    let mut reader = Reader::new(bytes);
    let count = reader.u32("truncated harts section")?;
    if count != expected_count {
        return Err(CheckpointError::HartCountMismatch {
            expected: expected_count,
            found: count,
        });
    }
    let mut states = Vec::with_capacity(count as usize);
    for hartid in 0..count {
        let len = reader.u32("truncated harts section")? as usize;
        let payload = reader.take(len, "truncated hart state payload")?;
        let state = State::decode_checkpoint(payload, profile, hartid).map_err(|error| {
            CheckpointError::HartState {
                hart: hartid,
                error,
            }
        })?;
        states.push(state);
    }
    reader.finish("harts section has trailing bytes")?;
    Ok(states)
}

/// Scheduler section: dispatch kind, step/trap counters and next-hart cursor.
pub(crate) fn encode_scheduler(kind: u8, steps: u64, traps: u64, next_hart: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(SCHEDULER_LEN);
    out.push(kind);
    out.extend_from_slice(&steps.to_le_bytes());
    out.extend_from_slice(&traps.to_le_bytes());
    out.extend_from_slice(&next_hart.to_le_bytes());
    out
}

pub(crate) fn decode_scheduler(bytes: &[u8]) -> Result<(u8, u64, u64, u32), CheckpointError> {
    if bytes.len() != SCHEDULER_LEN {
        return Err(CheckpointError::Corrupt(
            "scheduler section must be exactly 21 bytes",
        ));
    }
    let kind = bytes[0];
    if !matches!(kind, SCHEDULER_SINGLE | SCHEDULER_SMP) {
        return Err(CheckpointError::Corrupt(
            "scheduler section has an unknown kind",
        ));
    }
    let steps = u64::from_le_bytes(bytes[1..9].try_into().expect("8 bytes"));
    let traps = u64::from_le_bytes(bytes[9..17].try_into().expect("8 bytes"));
    let next = u32::from_le_bytes(bytes[17..21].try_into().expect("4 bytes"));
    Ok((kind, steps, traps, next))
}

/// Assemble a checkpoint container from sections in canonical key order.
pub(crate) fn build_checkpoint(
    sections: [Vec<u8>; 9],
    artifact_id: [u8; 32],
    image_sha256: [u8; 32],
) -> Result<Vec<u8>, CheckpointError> {
    let mut payload_len = 0usize;
    for (key, data) in SECTION_KEYS.iter().zip(&sections) {
        let key_len = u16::try_from(key.len())
            .map_err(|_| CheckpointError::Unsupported("section key length"))?;
        let data_len = u32::try_from(data.len())
            .map_err(|_| CheckpointError::Unsupported("section exceeds 4 GiB"))?;
        let frame_len = 10usize
            .checked_add(usize::from(key_len))
            .and_then(|len| len.checked_add(data_len as usize))
            .ok_or(CheckpointError::Unsupported(
                "checkpoint payload length overflow",
            ))?;
        payload_len = payload_len
            .checked_add(frame_len)
            .ok_or(CheckpointError::Unsupported(
                "checkpoint payload length overflow",
            ))?;
    }
    let total_len = HEADER_LEN
        .checked_add(payload_len)
        .ok_or(CheckpointError::Unsupported(
            "checkpoint payload length overflow",
        ))?;
    let mut out = vec![0u8; total_len];
    let mut cursor = HEADER_LEN;
    for (key, data) in SECTION_KEYS.iter().zip(&sections) {
        let key_len = u16::try_from(key.len()).expect("validated section key length");
        let data_len = u32::try_from(data.len()).expect("validated section data length");
        out[cursor..cursor + 2].copy_from_slice(&key_len.to_le_bytes());
        cursor += 2;
        out[cursor..cursor + key.len()].copy_from_slice(key.as_bytes());
        cursor += key.len();
        out[cursor..cursor + 4].copy_from_slice(&SECTION_CODEC_VERSION.to_le_bytes());
        cursor += 4;
        out[cursor..cursor + 4].copy_from_slice(&data_len.to_le_bytes());
        cursor += 4;
        out[cursor..cursor + data.len()].copy_from_slice(data);
        cursor += data.len();
    }
    debug_assert_eq!(cursor, total_len);
    let payload_sha256 = sha256(&out[HEADER_LEN..]);
    out[0..8].copy_from_slice(MAGIC);
    out[8..12].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
    out[12..16].copy_from_slice(&FORMAT_ABI.to_le_bytes());
    out[16..20].copy_from_slice(&STATE_ABI.to_le_bytes());
    out[20..24].copy_from_slice(&DEVICE_ABI.to_le_bytes());
    out[24..28].copy_from_slice(&0u32.to_le_bytes());
    out[28..32].copy_from_slice(&0u32.to_le_bytes());
    out[32..36].copy_from_slice(&(SECTION_KEYS.len() as u32).to_le_bytes());
    out[36..44].copy_from_slice(&(payload_len as u64).to_le_bytes());
    out[44..76].copy_from_slice(&artifact_id);
    out[76..108].copy_from_slice(&image_sha256);
    out[108..140].copy_from_slice(&payload_sha256);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use isa::Reg;

    fn fixture_sections() -> [Vec<u8>; 9] {
        [
            encode_board(&BoardSpec::virt()),
            encode_boot_elf(),
            vec![0x11; 3],
            vec![0x22; 5],
            vec![0x33; 2],
            encode_meta(),
            encode_profile(Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs()),
            vec![0x44; 4],
            encode_scheduler(SCHEDULER_SINGLE, 7, 1, 0),
        ]
    }

    fn sample() -> Vec<u8> {
        build_checkpoint(fixture_sections(), identity::artifact_id(), [0xab; 32]).unwrap()
    }

    fn put_u32_at(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u64_at(bytes: &mut [u8], offset: usize, value: u64) {
        bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    /// Raw container builder for malformed-section tests; always recomputes header checks.
    fn raw_checkpoint(
        sections: &[(&str, u32, &[u8])],
        section_count: u32,
        trailing: &[u8],
    ) -> Vec<u8> {
        let mut payload = Vec::new();
        for (key, version, data) in sections {
            payload.extend_from_slice(&(key.len() as u16).to_le_bytes());
            payload.extend_from_slice(key.as_bytes());
            payload.extend_from_slice(&version.to_le_bytes());
            payload.extend_from_slice(&(data.len() as u32).to_le_bytes());
            payload.extend_from_slice(data);
        }
        payload.extend_from_slice(trailing);
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        out.extend_from_slice(&FORMAT_ABI.to_le_bytes());
        out.extend_from_slice(&STATE_ABI.to_le_bytes());
        out.extend_from_slice(&DEVICE_ABI.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&section_count.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        out.extend_from_slice(&[0u8; 32]);
        out.extend_from_slice(&[0u8; 32]);
        out.extend_from_slice(&sha256(&payload));
        out.extend_from_slice(&payload);
        out
    }

    #[test]
    fn aia_board_identity_binds_controller_geometry() {
        let plic = encode_board(&BoardSpec::virt());
        let aia = encode_board(&BoardSpec::virt_aia());
        assert_ne!(plic, aia);
        let mut resized = BoardSpec::virt_aia();
        resized.devices[4] = devices::DeviceSpec::Imsic {
            base: crate::board::VIRT_IMSIC_M_BASE,
            size: 0x2000,
            num_ids: crate::board::VIRT_IMSIC_NUM_IDS,
            mmode: true,
            guests: 0,
        };
        assert_ne!(aia, encode_board(&resized));
        // Guest count is bound independently of the window size: three and seven guest
        // files (the legal 2^k - 1 geometries) differ in the encoded board identity.
        let mut three_guests = BoardSpec::virt_hypervisor_aia();
        three_guests.devices[5] = devices::DeviceSpec::Imsic {
            base: crate::board::VIRT_IMSIC_S_BASE,
            size: 0x4000,
            num_ids: crate::board::VIRT_IMSIC_NUM_IDS,
            mmode: false,
            guests: 3,
        };
        let mut seven_guests = three_guests.clone();
        seven_guests.devices[5] = devices::DeviceSpec::Imsic {
            base: crate::board::VIRT_IMSIC_S_BASE,
            size: 0x8000,
            num_ids: crate::board::VIRT_IMSIC_NUM_IDS,
            mmode: false,
            guests: 7,
        };
        assert_ne!(encode_board(&three_guests), encode_board(&seven_guests));
        let mut other_sources = BoardSpec::virt_aia();
        other_sources.devices[6] = devices::DeviceSpec::Aplic {
            base: crate::board::VIRT_APLIC_M_BASE,
            size: crate::board::VIRT_APLIC_SIZE,
            num_sources: 64,
            iprio_bits: crate::board::VIRT_APLIC_PRIO_BITS,
            msimode: true,
            mmode: true,
            children: true,
        };
        assert_ne!(aia, encode_board(&other_sources));
    }

    #[test]
    fn accelerator_and_simt_board_identity_tags_are_distinct() {
        let mut accel = BoardSpec::virt();
        accel.name = "domain-same-name";
        accel.accel = Some(crate::board::AccelBoardSpec {
            base: 0x0010_2000,
            size: 0x1000,
            tcm_bytes: 0x1000,
        });
        let mut simt = BoardSpec::virt();
        simt.name = "domain-same-name";
        simt.simt = Some(crate::board::SimtBoardSpec {
            base: 0x0010_2000,
            size: 0x1000,
            shared_bytes: 0x1000,
        });
        assert_ne!(encode_board(&accel), encode_board(&simt));
    }

    #[test]
    fn iommu_board_identity_appends_tag_four_only_when_configured() {
        let frozen = BoardSpec::virt_aia_pcie();
        let frozen_bytes = encode_board(&frozen);
        let mut with_iommu = frozen.clone();
        with_iommu.iommu = Some(devices::IommuSpec::virt_default());
        let mut expected = frozen_bytes.clone();
        let spec = devices::IommuSpec::virt_default();
        expected.push(4);
        expected.extend_from_slice(&spec.base.to_le_bytes());
        expected.extend_from_slice(&spec.size.to_le_bytes());
        expected.extend_from_slice(&spec.irq_base.to_le_bytes());
        assert_eq!(encode_board(&with_iommu), expected);
        // Frozen boards without an IOMMU keep their previous bytes.
        assert_eq!(encode_board(&BoardSpec::virt_aia_pcie()), frozen_bytes);
        // Geometry changes are bound into the appended tag.
        let mut moved = with_iommu.clone();
        if let Some(iommu) = &mut moved.iommu {
            iommu.irq_base += 4;
        }
        assert_ne!(encode_board(&moved), expected);
        let mut resized = with_iommu.clone();
        if let Some(iommu) = &mut resized.iommu {
            iommu.size = 0x2000;
        }
        assert_ne!(encode_board(&resized), expected);
    }

    #[test]
    fn inspect_and_verify_accept_a_valid_container() {
        let bytes = sample();
        let info = inspect_checkpoint(&bytes).unwrap();
        assert_eq!(info.format_version, FORMAT_VERSION);
        assert_eq!(info.format_abi, FORMAT_ABI);
        assert_eq!(info.state_abi, STATE_ABI);
        assert_eq!(info.device_abi, DEVICE_ABI);
        assert_eq!(info.artifact_id, identity::artifact_id());
        assert_eq!(info.image_sha256, [0xab; 32]);
        assert_eq!(info.artifact_hex().len(), 64);
        assert_eq!(info.image_sha256_hex().len(), 64);
        let keys: Vec<&str> = info.sections.iter().map(|s| s.key).collect();
        assert_eq!(keys, SECTION_KEYS);
        assert!(
            info.sections
                .iter()
                .all(|s| s.codec_version == SECTION_CODEC_VERSION)
        );
        assert_eq!(verify_checkpoint(&bytes).unwrap(), info);

        let sections = sections_for_restore(&bytes, RestoreIdentity::Elf([0xab; 32])).unwrap();
        assert_eq!(sections.board, fixture_sections()[0].as_slice());
        assert_eq!(boot_descriptor(&fixture_sections()[1]), Ok(None));
        assert_eq!(sections.devices, [0x11; 3]);
        assert_eq!(sections.harts, [0x22; 5]);
        assert_eq!(sections.memory, [0x33; 2]);
        assert_eq!(sections.profile, fixture_sections()[6].as_slice());
        assert_eq!(sections.ram, [0x44; 4]);
        assert_eq!(
            sections.scheduler,
            encode_scheduler(SCHEDULER_SINGLE, 7, 1, 0).as_slice()
        );
    }

    #[test]
    fn artifact_image_and_meta_checks_fail_closed() {
        let invalid_artifact = build_checkpoint(fixture_sections(), [0u8; 32], [0xab; 32]).unwrap();
        assert!(inspect_checkpoint(&invalid_artifact).is_ok());
        assert!(matches!(
            verify_checkpoint(&invalid_artifact),
            Err(CheckpointError::ArtifactMismatch { .. })
        ));
        assert!(matches!(
            sections_for_restore(&invalid_artifact, RestoreIdentity::Elf([0xab; 32])),
            Err(CheckpointError::ArtifactMismatch { .. })
        ));

        let bytes = sample();
        assert!(matches!(
            sections_for_restore(&bytes, RestoreIdentity::Elf([0xac; 32])),
            Err(CheckpointError::ImageMismatch { .. })
        ));
        // ELF and boot checkpoints cannot be restored into each other.
        assert_eq!(
            sections_for_restore(&bytes, RestoreIdentity::Boot([0xab; 32])).unwrap_err(),
            CheckpointError::BootMismatch {
                expected: "boot identity".into(),
                found: "ELF image".into(),
            }
        );

        let descriptor = [0x5a; BOOT_DESCRIPTOR_LEN];
        let digest = boot_digest(&descriptor);
        let boot_section = encode_boot_identity(&descriptor);
        assert_eq!(boot_descriptor(&boot_section), Ok(Some(&descriptor)));
        let mut boot_sections = fixture_sections();
        boot_sections[1] = boot_section;
        let boot_bytes = build_checkpoint(boot_sections, identity::artifact_id(), digest).unwrap();
        let info = verify_checkpoint(&boot_bytes).unwrap();
        assert_eq!(info.image_sha256, digest);
        let _ = sections_for_restore(&boot_bytes, RestoreIdentity::Boot(digest)).unwrap();
        assert_eq!(
            sections_for_restore(&boot_bytes, RestoreIdentity::Elf([0xab; 32])).unwrap_err(),
            CheckpointError::BootMismatch {
                expected: "ELF image".into(),
                found: "boot identity".into(),
            }
        );
        assert!(matches!(
            sections_for_restore(&boot_bytes, RestoreIdentity::Boot([0xab; 32])),
            Err(CheckpointError::BootMismatch { .. })
        ));
        // A descriptor whose digest disagrees with the header is corrupt.
        let bad_boot_digest = build_checkpoint(
            {
                let mut s = fixture_sections();
                s[1] = encode_boot_identity(&descriptor);
                s
            },
            identity::artifact_id(),
            [0xcd; 32],
        )
        .unwrap();
        assert!(matches!(
            sections_for_restore(&bad_boot_digest, RestoreIdentity::Boot(digest)),
            Err(CheckpointError::Corrupt(_))
        ));
        // Malformed boot sections fail closed.
        for bad_boot in [vec![BOOT_ELF_KIND, 0], vec![BOOT_IDENTITY_KIND; 3], vec![9]] {
            let mut s = fixture_sections();
            s[1] = bad_boot;
            let bytes = build_checkpoint(s, identity::artifact_id(), [0xab; 32]).unwrap();
            assert!(matches!(
                sections_for_restore(&bytes, RestoreIdentity::Elf([0xab; 32])),
                Err(CheckpointError::Corrupt(_))
            ));
        }

        let mut sections = fixture_sections();
        sections[5] = b"5\0\0\0other".to_vec();
        let bad_meta = build_checkpoint(sections, identity::artifact_id(), [0xab; 32]).unwrap();
        assert!(inspect_checkpoint(&bad_meta).is_ok());
        assert!(matches!(
            verify_checkpoint(&bad_meta),
            Err(CheckpointError::Corrupt(_))
        ));
    }

    #[test]
    fn header_tampering_matrix_fails_closed() {
        let bytes = sample();
        assert_eq!(
            inspect_checkpoint(&bytes[..HEADER_LEN - 1]).unwrap_err(),
            CheckpointError::Truncated
        );
        assert_eq!(
            inspect_checkpoint(&[]).unwrap_err(),
            CheckpointError::Truncated
        );

        let mut bad = bytes.clone();
        bad[0] ^= 1;
        assert_eq!(
            inspect_checkpoint(&bad).unwrap_err(),
            CheckpointError::BadMagic
        );

        for (offset, value, expected) in [
            (8, 3, CheckpointError::UnsupportedFormatVersion(3)),
            (12, 2, CheckpointError::UnsupportedFormatAbi(2)),
            (16, 1, CheckpointError::UnsupportedStateAbi(1)),
            (20, 2, CheckpointError::UnsupportedDeviceAbi(2)),
        ] {
            let mut bad = bytes.clone();
            put_u32_at(&mut bad, offset, value);
            assert_eq!(inspect_checkpoint(&bad).unwrap_err(), expected);
        }

        let mut bad = bytes.clone();
        put_u32_at(&mut bad, 24, 1);
        assert_eq!(
            inspect_checkpoint(&bad).unwrap_err(),
            CheckpointError::NonZeroFlags(1)
        );
        let mut bad = bytes.clone();
        put_u32_at(&mut bad, 28, 1);
        assert_eq!(
            inspect_checkpoint(&bad).unwrap_err(),
            CheckpointError::NonZeroReserved(1)
        );
        let mut bad = bytes.clone();
        put_u32_at(&mut bad, 32, 8);
        assert_eq!(
            inspect_checkpoint(&bad).unwrap_err(),
            CheckpointError::BadSectionCount(8)
        );

        let payload_len = u64::from_le_bytes(bytes[36..44].try_into().unwrap());
        let total = bytes.len() as u64;
        for delta in [-1i64, 1] {
            let mut bad = bytes.clone();
            put_u64_at(&mut bad, 36, payload_len.wrapping_add_signed(delta));
            assert_eq!(
                inspect_checkpoint(&bad).unwrap_err(),
                CheckpointError::LengthMismatch {
                    expected: HEADER_LEN as u64 + payload_len.wrapping_add_signed(delta),
                    found: total,
                }
            );
        }

        let mut extra = bytes.clone();
        extra.push(0);
        assert_eq!(
            inspect_checkpoint(&extra).unwrap_err(),
            CheckpointError::LengthMismatch {
                expected: total,
                found: total + 1,
            }
        );

        let mut bad = bytes.clone();
        *bad.last_mut().unwrap() ^= 0xff;
        assert_eq!(
            inspect_checkpoint(&bad).unwrap_err(),
            CheckpointError::PayloadChecksum
        );
        let mut bad = bytes.clone();
        bad[108] ^= 1;
        assert_eq!(
            inspect_checkpoint(&bad).unwrap_err(),
            CheckpointError::PayloadChecksum
        );
    }

    #[test]
    fn section_framing_tampering_fails_closed() {
        let entries: Vec<(&str, u32, &[u8])> = SECTION_KEYS
            .iter()
            .map(|key| (*key, SECTION_CODEC_VERSION, b"x".as_slice()))
            .collect();
        assert!(inspect_checkpoint(&raw_checkpoint(&entries, 9, &[])).is_ok());

        // Missing trailing section.
        let missing = raw_checkpoint(&entries[..8], 9, &[]);
        assert_eq!(
            inspect_checkpoint(&missing).unwrap_err(),
            CheckpointError::MissingSection("scheduler")
        );

        // Out of order / duplicated keys.
        let mut swapped = entries.clone();
        swapped.swap(0, 1);
        let bytes = raw_checkpoint(&swapped, 9, &[]);
        assert!(matches!(
            inspect_checkpoint(&bytes),
            Err(CheckpointError::Corrupt(_))
        ));
        let mut duplicated = entries.clone();
        duplicated[1].0 = "board";
        let bytes = raw_checkpoint(&duplicated, 9, &[]);
        assert!(matches!(
            inspect_checkpoint(&bytes),
            Err(CheckpointError::Corrupt(_))
        ));

        // Unknown key.
        let mut unknown = entries.clone();
        unknown[0].0 = "bogus";
        let bytes = raw_checkpoint(&unknown, 9, &[]);
        assert_eq!(
            inspect_checkpoint(&bytes).unwrap_err(),
            CheckpointError::UnknownSection("bogus".into())
        );

        // Unsupported section codec version.
        let mut versioned = entries.clone();
        versioned[3].1 = 2;
        let bytes = raw_checkpoint(&versioned, 9, &[]);
        assert_eq!(
            inspect_checkpoint(&bytes).unwrap_err(),
            CheckpointError::SectionVersion {
                key: "harts",
                version: 2
            }
        );

        // Trailing payload bytes after the nine sections.
        let bytes = raw_checkpoint(&entries, 9, &[0]);
        assert!(matches!(
            inspect_checkpoint(&bytes),
            Err(CheckpointError::Corrupt(_))
        ));

        // Truncated key/data framing.
        let truncated_key = raw_checkpoint(&[("board", 1, b"")], 9, &b"de"[..]);
        assert!(matches!(
            inspect_checkpoint(&truncated_key),
            Err(CheckpointError::Corrupt(_))
        ));
        let short_data = raw_checkpoint(&entries, 9, &[]);
        let cut = short_data.len() - 3;
        let mut short = short_data[..cut].to_vec();
        let payload_len = (short.len() - HEADER_LEN) as u64;
        put_u64_at(&mut short, 36, payload_len);
        let new_checksum = sha256(&short[HEADER_LEN..]);
        short[108..140].copy_from_slice(&new_checksum);
        assert!(matches!(
            inspect_checkpoint(&short),
            Err(CheckpointError::Corrupt(_))
        ));
    }

    #[test]
    fn section_helpers_roundtrip_and_reject_malformed() {
        let profile2 = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        let mut first = State::with_hartid(0x8000_0000, profile2, 0);
        first.write_x(Reg::X(5), 42);
        first.write_f(Reg::F(3), 0x4009_21fb_5444_2d18);
        let second = State::with_hartid(0x8000_0010, profile2, 1);
        let encoded = encode_harts(&[first.clone(), second.clone()]);
        let decoded = decode_harts(&encoded, profile2, 2).unwrap();
        assert_eq!(decoded, vec![first.clone(), second]);
        assert_eq!(
            decode_harts(&encoded, profile2, 1).unwrap_err(),
            CheckpointError::HartCountMismatch {
                expected: 1,
                found: 2
            }
        );
        assert!(matches!(
            decode_harts(&encoded[..encoded.len() - 1], profile2, 2),
            Err(CheckpointError::Corrupt(_))
        ));
        let mut trailing = encoded.clone();
        trailing.push(0);
        assert!(matches!(
            decode_harts(&trailing, profile2, 2),
            Err(CheckpointError::Corrupt(_))
        ));
        assert!(matches!(
            decode_harts(&[], profile2, 0),
            Err(CheckpointError::Corrupt(_))
        ));

        let scheduler = encode_scheduler(SCHEDULER_SMP, 9, 2, 1);
        assert_eq!(decode_scheduler(&scheduler).unwrap(), (1, 9, 2, 1));
        let mut bad_kind = scheduler.clone();
        bad_kind[0] = 2;
        assert!(matches!(
            decode_scheduler(&bad_kind),
            Err(CheckpointError::Corrupt(_))
        ));
        assert!(matches!(
            decode_scheduler(&scheduler[..20]),
            Err(CheckpointError::Corrupt(_))
        ));

        let encoded_profile = encode_profile(profile2);
        assert_eq!(decode_profile(&encoded_profile).unwrap(), profile2.bits());
        assert!(matches!(
            decode_profile(&encoded_profile[..3]),
            Err(CheckpointError::Corrupt(_))
        ));

        let board = encode_board(&BoardSpec::virt());
        assert_eq!(board, encode_board(&BoardSpec::virt()));
        assert_ne!(board, encode_board(&BoardSpec::virt().with_harts(2)));
        let mut changed = BoardSpec::virt();
        changed.irq_wires[0].source += 1;
        assert_ne!(board, encode_board(&changed));

        let descriptor = [0x5a; BOOT_DESCRIPTOR_LEN];
        assert_eq!(boot_descriptor(&encode_boot_elf()).unwrap(), None);
        let encoded_boot = encode_boot_identity(&descriptor);
        assert_eq!(encoded_boot.len(), 1 + BOOT_DESCRIPTOR_LEN);
        assert_eq!(boot_descriptor(&encoded_boot).unwrap(), Some(&descriptor));
        assert!(matches!(
            boot_descriptor(&[]),
            Err(CheckpointError::Corrupt(_))
        ));
        assert!(matches!(
            boot_descriptor(&[BOOT_IDENTITY_KIND, 0, 0]),
            Err(CheckpointError::Corrupt(_))
        ));
        assert!(matches!(
            boot_descriptor(&[9]),
            Err(CheckpointError::Corrupt(_))
        ));
    }

    #[test]
    fn profile_and_board_sections_keep_legacy_encoding_and_append_high_word() {
        let base = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs();
        let legacy = encode_profile(base);
        assert_eq!(legacy.len(), 4);
        assert_eq!(decode_profile(&legacy).unwrap(), base.bits());
        let unpriv =
            Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbc_zicond_zihintpause_zihintntl_zimop_zacas(
            );
        let sv = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_svpbmt_svinval_svade_svvptc();
        let cmo = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zicbom_zicboz_zicbop();
        for profile in [unpriv, sv, cmo] {
            let bytes = encode_profile(profile);
            assert_eq!(bytes.len(), 8);
            assert_eq!(&bytes[..4], &((profile.bits() as u32).to_le_bytes()));
            assert_eq!(
                &bytes[4..],
                &(((profile.bits() >> 32) as u32).to_le_bytes())
            );
            assert_eq!(decode_profile(&bytes).unwrap(), profile.bits());
        }
        for bad in [&[0u8; 5][..], &[0u8; 3][..], &[0u8; 7][..]] {
            assert!(matches!(
                decode_profile(bad),
                Err(CheckpointError::Corrupt(_))
            ));
        }
        // Board identity: the frozen base board bytes are unchanged; a high-bit profile
        // appends only the high word after the legacy 4-byte low word.
        let mut board = BoardSpec::virt();
        let legacy_board = encode_board(&board);
        assert_eq!(
            &legacy_board[legacy_board.len() - 4..],
            &0x0effu32.to_le_bytes()
        );
        board.default_profile = unpriv;
        let new_board = encode_board(&board);
        assert_eq!(new_board.len(), legacy_board.len() + 4);
        let profile_at = legacy_board.len() - 4;
        assert_eq!(
            &new_board[..profile_at],
            &legacy_board[..profile_at],
            "board bytes before the profile field stay unchanged"
        );
        assert_eq!(
            &new_board[profile_at..profile_at + 4],
            &((unpriv.bits() as u32).to_le_bytes())
        );
        assert_eq!(
            &new_board[profile_at + 4..],
            &(((unpriv.bits() >> 32) as u32).to_le_bytes())
        );
        let mut sstc = BoardSpec::virt();
        sstc.default_profile = Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm();
        assert_eq!(encode_board(&sstc).len(), legacy_board.len());
    }
}
