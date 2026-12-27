// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Minimal ELF64 RISC-V loader for bare-metal guest tests.
//!
//! Parses little-endian ELF64 EM_RISCV executables, extracts PT_LOAD segments and loads
//! data + zero-filled BSS into Memory. No dynamic linking, no symbols, no relocations.

use std::fmt;

use hart::BusError;

use crate::memory::Memory;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElfError {
    TooShort,
    BadMagic,
    NotElf64Le,
    NotRiscv,
    BadBounds(&'static str),
    Memory(BusError),
}

impl fmt::Display for ElfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ElfError::TooShort => write!(f, "ELF too short"),
            ElfError::BadMagic => write!(f, "bad ELF magic"),
            ElfError::NotElf64Le => write!(f, "not ELF64 little-endian"),
            ElfError::NotRiscv => write!(f, "not an EM_RISCV ELF"),
            ElfError::BadBounds(what) => write!(f, "ELF bounds error: {what}"),
            ElfError::Memory(e) => write!(f, "ELF load: {e}"),
        }
    }
}

impl std::error::Error for ElfError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub addr: u64,
    pub data: Vec<u8>,
    pub memsz: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub entry: u64,
    pub segments: Vec<Segment>,
}

fn slice<'a>(
    bytes: &'a [u8],
    off: usize,
    len: usize,
    what: &'static str,
) -> Result<&'a [u8], ElfError> {
    let end = off.checked_add(len).ok_or(ElfError::BadBounds(what))?;
    bytes.get(off..end).ok_or(ElfError::BadBounds(what))
}

fn rd16(bytes: &[u8], off: usize) -> Result<u16, ElfError> {
    let b = slice(bytes, off, 2, "u16")?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

fn rd32(bytes: &[u8], off: usize) -> Result<u32, ElfError> {
    let b = slice(bytes, off, 4, "u32")?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn rd64(bytes: &[u8], off: usize) -> Result<u64, ElfError> {
    let b = slice(bytes, off, 8, "u64")?;
    Ok(u64::from_le_bytes([
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
    ]))
}

/// Parse an ELF64 little-endian RISC-V executable into PT_LOAD segments.
pub fn parse(bytes: &[u8]) -> Result<Image, ElfError> {
    if bytes.len() < 64 {
        return Err(ElfError::TooShort);
    }
    if &bytes[0..4] != b"\x7fELF" {
        return Err(ElfError::BadMagic);
    }
    if bytes[4] != 2 || bytes[5] != 1 {
        return Err(ElfError::NotElf64Le);
    }
    if rd16(bytes, 18)? != 243 {
        return Err(ElfError::NotRiscv);
    }
    let entry = rd64(bytes, 24)?;
    let phoff = rd64(bytes, 32)?;
    let phentsize = rd16(bytes, 54)? as u64;
    let phnum = rd16(bytes, 56)? as u64;
    if phentsize < 56 {
        return Err(ElfError::BadBounds("phentsize"));
    }
    let mut segments = Vec::new();
    for i in 0..phnum {
        let off_u64 = i
            .checked_mul(phentsize)
            .and_then(|x| phoff.checked_add(x))
            .ok_or(ElfError::BadBounds("phoff"))?;
        let off = usize::try_from(off_u64).map_err(|_| ElfError::BadBounds("phoff"))?;
        if rd32(bytes, off)? != 1 {
            continue; // PT_LOAD only
        }
        let file_off = usize::try_from(rd64(
            bytes,
            off.checked_add(8).ok_or(ElfError::BadBounds("phdr"))?,
        )?)
        .map_err(|_| ElfError::BadBounds("segment offset"))?;
        let vaddr = rd64(
            bytes,
            off.checked_add(16).ok_or(ElfError::BadBounds("phdr"))?,
        )?;
        let paddr = rd64(
            bytes,
            off.checked_add(24).ok_or(ElfError::BadBounds("phdr"))?,
        )?;
        let filesz = rd64(
            bytes,
            off.checked_add(32).ok_or(ElfError::BadBounds("phdr"))?,
        )?;
        let memsz = rd64(
            bytes,
            off.checked_add(40).ok_or(ElfError::BadBounds("phdr"))?,
        )?;
        if filesz > memsz {
            return Err(ElfError::BadBounds("filesz > memsz"));
        }
        let filesz_usize =
            usize::try_from(filesz).map_err(|_| ElfError::BadBounds("segment size"))?;
        let end = file_off
            .checked_add(filesz_usize)
            .ok_or(ElfError::BadBounds("segment"))?;
        let data = bytes
            .get(file_off..end)
            .ok_or(ElfError::BadBounds("segment data"))?
            .to_vec();
        let addr = if paddr != 0 { paddr } else { vaddr };
        segments.push(Segment { addr, data, memsz });
    }
    if segments.is_empty() {
        return Err(ElfError::BadBounds("no PT_LOAD segments"));
    }
    Ok(Image { entry, segments })
}

/// Load an image into memory (data then zero-fill for BSS).
pub fn load_into(memory: &mut Memory, image: &Image) -> Result<(), ElfError> {
    for seg in &image.segments {
        memory
            .load_bytes(seg.addr, &seg.data)
            .map_err(ElfError::Memory)?;
        if seg.memsz > seg.data.len() as u64 {
            let data_end = seg
                .addr
                .checked_add(seg.data.len() as u64)
                .ok_or(ElfError::BadBounds("segment address"))?;
            let bss = seg.memsz - seg.data.len() as u64;
            data_end
                .checked_add(bss)
                .ok_or(ElfError::BadBounds("segment address"))?;
            memory.zero_range(data_end, bss).map_err(ElfError::Memory)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elf_header(phoff: u64, phnum: u16, phentsize: u16) -> Vec<u8> {
        let mut b = vec![0u8; 64];
        b[0..4].copy_from_slice(b"\x7fELF");
        b[4] = 2; // ELFCLASS64
        b[5] = 1; // little-endian
        b[18..20].copy_from_slice(&243u16.to_le_bytes()); // EM_RISCV
        b[32..40].copy_from_slice(&phoff.to_le_bytes());
        b[54..56].copy_from_slice(&phentsize.to_le_bytes());
        b[56..58].copy_from_slice(&phnum.to_le_bytes());
        b
    }

    #[test]
    fn rejects_truncated_and_bad_magic() {
        assert!(matches!(parse(&[]), Err(ElfError::TooShort)));
        let mut b = vec![0u8; 64];
        b[0..4].copy_from_slice(b"\x7fELF");
        assert!(matches!(parse(&b), Err(ElfError::NotElf64Le)));
    }

    #[test]
    fn rejects_overflowing_offsets_without_panicking() {
        // Huge e_phoff must fail bounds-checked, not overflow a debug build.
        let b = elf_header(u64::MAX, 1, 56);
        assert!(matches!(parse(&b), Err(ElfError::BadBounds(_))));
        // Max phnum with a valid-looking phoff: first header lands beyond file -> error.
        let b = elf_header(64, u16::MAX, 56);
        assert!(matches!(parse(&b), Err(ElfError::BadBounds(_))));
        // Huge segment filesz/memsz must fail checked conversion/slice, not overflow.
        let mut b = elf_header(64, 1, 56);
        b.resize(64 + 56, 0);
        b[64..68].copy_from_slice(&1u32.to_le_bytes()); // PT_LOAD
        b[64 + 32..64 + 40].copy_from_slice(&u64::MAX.to_le_bytes()); // filesz
        b[64 + 40..64 + 48].copy_from_slice(&u64::MAX.to_le_bytes()); // memsz
        assert!(matches!(parse(&b), Err(ElfError::BadBounds(_))));
    }
}
