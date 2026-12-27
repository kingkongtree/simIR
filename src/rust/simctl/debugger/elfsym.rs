// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Zero-dependency ELF64 symbol and minimal DWARF `.debug_line` reader (ADR 0016).
//!
//! Pure byte parsing with fail-closed bounds checks: every offset/length is validated
//! against the input slice, counts and name lengths are capped, and malformed input
//! returns [`SymError`] instead of panicking. Only ELF64 little-endian is accepted.
//!
//! Symbols come from `.symtab` (falling back to `.dynsym`) + its string table, keeping
//! `STT_NOTYPE`/`STT_OBJECT`/`STT_FUNC` entries with a non-empty name and non-zero value.
//! Lines come from `.debug_line` (DWARF 4 and 5 header, strings and line-number program);
//! `.debug_info` (types, variables, expressions) and inline/macro trees are out of scope.

use std::collections::BTreeMap;

/// Hard caps that keep hostile inputs bounded (all fail-closed).
const MAX_SECTIONS: usize = 4096;
const MAX_SYMBOLS: usize = 500_000;
const MAX_NAME_LEN: usize = 4096;
const MAX_LINE_ROWS: usize = 2_000_000;
const MAX_LINE_OPS: usize = 4_000_000;
/// `lookup_addr` falls back to the nearest preceding symbol only inside this window.
const NEAREST_WINDOW: u64 = 0x10_0000;

const SHT_SYMTAB: u32 = 2;
const SHT_STRTAB: u32 = 3;
const SHT_DYNSYM: u32 = 11;
const SHT_NOBITS: u32 = 8;
const SHN_XINDEX: u16 = 0xffff;

const STT_OBJECT: u8 = 1;
const STT_FUNC: u8 = 2;

const DW_LNCT_PATH: u64 = 1;
const DW_LNCT_DIRECTORY_INDEX: u64 = 2;

const DW_LNS_COPY: u8 = 1;
const DW_LNS_ADVANCE_PC: u8 = 2;
const DW_LNS_ADVANCE_LINE: u8 = 3;
const DW_LNS_SET_FILE: u8 = 4;
const DW_LNS_SET_COLUMN: u8 = 5;
const DW_LNS_NEGATE_STMT: u8 = 6;
const DW_LNS_SET_BASIC_BLOCK: u8 = 7;
const DW_LNS_CONST_ADD_PC: u8 = 8;
const DW_LNS_FIXED_ADVANCE_PC: u8 = 9;
const DW_LNS_SET_PROLOGUE_END: u8 = 10;
const DW_LNS_SET_EPILOGUE_BEGIN: u8 = 11;
const DW_LNS_SET_ISA: u8 = 12;

const DW_LNE_END_SEQUENCE: u8 = 1;
const DW_LNE_SET_ADDRESS: u8 = 2;
const DW_LNE_DEFINE_FILE: u8 = 3;
const DW_LNE_SET_DISCRIMINATOR: u8 = 4;

/// Parse/validation failure; the message is suitable for CLI diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SymError {
    message: String,
}

impl SymError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for SymError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SymError {}

/// One retained ELF symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Symbol {
    pub name: String,
    pub addr: u64,
    pub size: u64,
}

/// Address resolution result: `name+0x<offset>` and the declared symbol size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SymbolHit {
    pub name: String,
    pub offset: u64,
    pub size: u64,
}

/// Resolved source location for an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LineHit {
    pub file: String,
    pub line: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LineRow {
    addr: u64,
    file: String,
    line: i64,
    end_sequence: bool,
}

/// Format an address the way monitor replies print it.
pub(crate) fn format_addr(addr: u64) -> String {
    format!("0x{addr:x}")
}

/// Parsed symbols and line table from one ELF64 file.
#[derive(Debug, Clone, Default)]
pub(crate) struct SymbolTable {
    symbols: Vec<Symbol>,
    by_name: BTreeMap<String, u64>,
    lines: Vec<LineRow>,
}

struct Section<'a> {
    name: String,
    kind: u32,
    link: u32,
    entsize: u64,
    data: &'a [u8],
}

impl SymbolTable {
    /// Parse an ELF64 LE image. Fail-closed on malformed headers/tables/line programs.
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, SymError> {
        let sections = parse_sections(bytes)?;
        let sym_section = sections
            .iter()
            .find(|s| s.name == ".symtab" && s.kind == SHT_SYMTAB)
            .or_else(|| {
                sections
                    .iter()
                    .find(|s| s.name == ".dynsym" && s.kind == SHT_DYNSYM)
            })
            .or_else(|| {
                sections
                    .iter()
                    .find(|s| s.kind == SHT_SYMTAB || s.kind == SHT_DYNSYM)
            });
        let line_section = sections.iter().find(|s| s.name == ".debug_line");
        if sym_section.is_none() && line_section.is_none() {
            return Err(SymError::new("no .symtab/.dynsym or .debug_line section"));
        }
        let symbols = match sym_section {
            Some(sym) => {
                let strtab = strtab_for(&sections, sym)?;
                parse_symbols(sym, strtab)?
            }
            None => Vec::new(),
        };
        let lines = match line_section {
            Some(section) => {
                let debug_str = sections
                    .iter()
                    .find(|s| s.name == ".debug_str")
                    .map_or(&[][..], |s| s.data);
                let debug_line_str = sections
                    .iter()
                    .find(|s| s.name == ".debug_line_str")
                    .map_or(&[][..], |s| s.data);
                parse_debug_line(section.data, debug_str, debug_line_str)?
            }
            None => Vec::new(),
        };
        let mut by_name = BTreeMap::new();
        for symbol in &symbols {
            by_name.entry(symbol.name.clone()).or_insert(symbol.addr);
        }
        Ok(Self {
            symbols,
            by_name,
            lines,
        })
    }

    #[cfg(test)]
    pub(crate) fn symbols(&self) -> &[Symbol] {
        &self.symbols
    }

    /// Resolve `addr`: an enclosing symbol (`addr < sym.addr + size`) wins, choosing the
    /// largest start (then smallest size) when ranges nest; otherwise the nearest preceding
    /// symbol inside [`NEAREST_WINDOW`], else `None`.
    pub(crate) fn lookup_addr(&self, addr: u64) -> Option<SymbolHit> {
        let end = self.symbols.partition_point(|s| s.addr <= addr);
        if end == 0 {
            return None;
        }
        let mut containing: Option<&Symbol> = None;
        for symbol in &self.symbols[..end] {
            if symbol.size == 0 || addr - symbol.addr >= symbol.size {
                continue;
            }
            let better = match containing {
                None => true,
                Some(best) => {
                    symbol.addr > best.addr || (symbol.addr == best.addr && symbol.size < best.size)
                }
            };
            if better {
                containing = Some(symbol);
            }
        }
        if let Some(symbol) = containing {
            return Some(SymbolHit {
                name: symbol.name.clone(),
                offset: addr - symbol.addr,
                size: symbol.size,
            });
        }
        let last = self.symbols.get(end - 1)?;
        let offset = addr - last.addr;
        (offset <= NEAREST_WINDOW).then(|| SymbolHit {
            name: last.name.clone(),
            offset,
            size: last.size,
        })
    }

    /// Resolve an exact name or `name+0x<offset>`; duplicate names pick the lowest address.
    pub(crate) fn lookup_name(&self, query: &str) -> Option<u64> {
        if let Some(&addr) = self.by_name.get(query) {
            return Some(addr);
        }
        let (name, offset_text) = query.rsplit_once('+')?;
        if name.is_empty() || offset_text.is_empty() {
            return None;
        }
        let digits = offset_text
            .strip_prefix("0x")
            .or_else(|| offset_text.strip_prefix("0X"))
            .unwrap_or(offset_text);
        if digits.is_empty() {
            return None;
        }
        let offset = u64::from_str_radix(digits, 16).ok()?;
        self.by_name.get(name)?.checked_add(offset)
    }

    /// Resolve the source line covering `addr` (last row with `row.addr <= addr` that is
    /// not an `end_sequence` marker).
    pub(crate) fn line_for(&self, addr: u64) -> Option<LineHit> {
        let end = self.lines.partition_point(|row| row.addr <= addr);
        if end == 0 {
            return None;
        }
        let row = self.lines.get(end - 1)?;
        if row.end_sequence {
            return None;
        }
        Some(LineHit {
            file: row.file.clone(),
            line: row.line,
        })
    }
}

/// Layered symbols from the debug target ELF plus any `--symbols` files (later layers win).
#[derive(Debug, Default)]
pub(crate) struct Symbols {
    tables: Vec<SymbolTable>,
}

impl Symbols {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn push(&mut self, table: SymbolTable) {
        self.tables.push(table);
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.tables
            .iter()
            .all(|table| table.symbols.is_empty() && table.lines.is_empty())
    }

    pub(crate) fn lookup_addr(&self, addr: u64) -> Option<SymbolHit> {
        self.tables
            .iter()
            .rev()
            .find_map(|table| table.lookup_addr(addr))
    }

    pub(crate) fn lookup_name(&self, query: &str) -> Option<u64> {
        self.tables
            .iter()
            .rev()
            .find_map(|table| table.lookup_name(query))
    }

    pub(crate) fn line_for(&self, addr: u64) -> Option<LineHit> {
        self.tables
            .iter()
            .rev()
            .find_map(|table| table.line_for(addr))
    }

    /// Sorted, de-duplicated `(symbols capped at `limit`, total matching)` listing with an
    /// optional case-sensitive substring filter.
    pub(crate) fn list(&self, filter: Option<&str>, limit: usize) -> (Vec<Symbol>, usize) {
        let mut all: Vec<Symbol> = self
            .tables
            .iter()
            .flat_map(|table| table.symbols.iter().cloned())
            .collect();
        all.sort_by(|a, b| {
            a.addr
                .cmp(&b.addr)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.size.cmp(&b.size))
        });
        all.dedup();
        let matching: Vec<Symbol> = match filter {
            Some(needle) if !needle.is_empty() => all
                .into_iter()
                .filter(|symbol| symbol.name.contains(needle))
                .collect(),
            _ => all,
        };
        let total = matching.len();
        (matching.into_iter().take(limit).collect(), total)
    }
}

fn parse_sections(bytes: &[u8]) -> Result<Vec<Section<'_>>, SymError> {
    if bytes.len() < 64 {
        return Err(SymError::new("truncated ELF64 header"));
    }
    if &bytes[0..4] != b"\x7fELF" {
        return Err(SymError::new("not an ELF file"));
    }
    if bytes[4] != 2 {
        return Err(SymError::new("ELF class must be 64-bit"));
    }
    if bytes[5] != 1 {
        return Err(SymError::new("ELF data must be little-endian"));
    }
    let shoff = read_u64(bytes, 40, "e_shoff")?;
    let shentsize = read_u16(bytes, 58, "e_shentsize")?;
    let shnum = read_u16(bytes, 60, "e_shnum")?;
    let shstrndx = read_u16(bytes, 62, "e_shstrndx")?;
    if shentsize != 64 {
        return Err(SymError::new("unexpected ELF64 section header size"));
    }
    if shoff == 0 || shnum == 0 {
        return Err(SymError::new("ELF has no section header table"));
    }
    if usize::from(shnum) > MAX_SECTIONS {
        return Err(SymError::new("too many ELF sections"));
    }
    if shstrndx == SHN_XINDEX || shstrndx >= shnum {
        return Err(SymError::new("bad e_shstrndx"));
    }
    let table = slice_at(bytes, shoff, u64::from(shnum) * 64, "section header table")?;
    struct Raw {
        name: u32,
        kind: u32,
        offset: u64,
        size: u64,
        link: u32,
        entsize: u64,
    }
    let mut raw = Vec::with_capacity(usize::from(shnum));
    for index in 0..usize::from(shnum) {
        let entry = &table[index * 64..(index + 1) * 64];
        raw.push(Raw {
            name: read_u32(entry, 0, "sh_name")?,
            kind: read_u32(entry, 4, "sh_type")?,
            offset: read_u64(entry, 24, "sh_offset")?,
            size: read_u64(entry, 32, "sh_size")?,
            link: read_u32(entry, 40, "sh_link")?,
            entsize: read_u64(entry, 56, "sh_entsize")?,
        });
    }
    let shstr_raw = &raw[usize::from(shstrndx)];
    if shstr_raw.kind != SHT_STRTAB {
        return Err(SymError::new("e_shstrndx is not a string table"));
    }
    let shstr = section_data(bytes, shstr_raw.offset, shstr_raw.size, ".shstrtab")?;
    let mut sections = Vec::with_capacity(raw.len());
    for entry in &raw {
        let name = strtab_string(shstr, entry.name, "section name")?.to_string();
        let data = if entry.kind == SHT_NOBITS {
            &[][..]
        } else {
            section_data(bytes, entry.offset, entry.size, &name)?
        };
        sections.push(Section {
            name,
            kind: entry.kind,
            link: entry.link,
            entsize: entry.entsize,
            data,
        });
    }
    Ok(sections)
}

fn section_data<'a>(
    bytes: &'a [u8],
    offset: u64,
    size: u64,
    what: &str,
) -> Result<&'a [u8], SymError> {
    slice_at(bytes, offset, size, what)
}

fn strtab_for<'a>(sections: &[Section<'a>], sym: &Section<'a>) -> Result<&'a [u8], SymError> {
    if sym.link != 0 {
        let index = sym.link as usize;
        let linked = sections
            .get(index)
            .ok_or_else(|| SymError::new("symbol string table link out of range"))?;
        if linked.kind != SHT_STRTAB {
            return Err(SymError::new("symbol string table link is not SHT_STRTAB"));
        }
        return Ok(linked.data);
    }
    sections
        .iter()
        .find(|s| s.kind == SHT_STRTAB && (s.name == ".strtab" || s.name == ".dynstr"))
        .map(|s| s.data)
        .ok_or_else(|| SymError::new("symbol table has no string table"))
}

fn parse_symbols(sym: &Section<'_>, strtab: &[u8]) -> Result<Vec<Symbol>, SymError> {
    let entsize = if sym.entsize == 0 { 24 } else { sym.entsize };
    if entsize != 24 {
        return Err(SymError::new("unexpected ELF64 symbol entry size"));
    }
    let data = sym.data;
    if !data.len().is_multiple_of(24) {
        return Err(SymError::new("truncated ELF symbol table"));
    }
    let count = data.len() / 24;
    if count > MAX_SYMBOLS {
        return Err(SymError::new("too many ELF symbols"));
    }
    let mut symbols = Vec::new();
    for index in 0..count {
        let entry = &data[index * 24..(index + 1) * 24];
        let kind = entry[4] & 0x0f;
        if kind != 0 && kind != STT_OBJECT && kind != STT_FUNC {
            continue;
        }
        let shndx = read_u16(entry, 6, "symbol shndx")?;
        if shndx == SHN_XINDEX {
            return Err(SymError::new("SHN_XINDEX symbol section index unsupported"));
        }
        let value = read_u64(entry, 8, "symbol value")?;
        if value == 0 {
            continue;
        }
        let name_offset = read_u32(entry, 0, "symbol name offset")?;
        let name = strtab_string(strtab, name_offset, "symbol name")?;
        if name.is_empty() {
            continue;
        }
        let size = read_u64(entry, 16, "symbol size")?;
        symbols.push(Symbol {
            name: name.to_string(),
            addr: value,
            size,
        });
    }
    symbols.sort_by(|a, b| {
        a.addr
            .cmp(&b.addr)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.size.cmp(&b.size))
    });
    Ok(symbols)
}

fn strtab_string<'a>(table: &'a [u8], offset: u32, what: &str) -> Result<&'a str, SymError> {
    let offset = offset as usize;
    let rest = table
        .get(offset..)
        .ok_or_else(|| SymError::new(format!("{what} offset out of range")))?;
    let end = rest
        .iter()
        .position(|&byte| byte == 0)
        .ok_or_else(|| SymError::new(format!("unterminated {what}")))?;
    if end > MAX_NAME_LEN {
        return Err(SymError::new(format!("{what} too long")));
    }
    std::str::from_utf8(&rest[..end]).map_err(|_| SymError::new(format!("non-UTF-8 {what}")))
}

fn slice_at<'a>(bytes: &'a [u8], offset: u64, size: u64, what: &str) -> Result<&'a [u8], SymError> {
    let start =
        usize::try_from(offset).map_err(|_| SymError::new(format!("{what} offset overflow")))?;
    let len = usize::try_from(size).map_err(|_| SymError::new(format!("{what} size overflow")))?;
    let end = start
        .checked_add(len)
        .ok_or_else(|| SymError::new(format!("{what} range overflow")))?;
    bytes
        .get(start..end)
        .ok_or_else(|| SymError::new(format!("{what} out of file bounds")))
}

fn read_u16(bytes: &[u8], at: usize, what: &str) -> Result<u16, SymError> {
    let end = at
        .checked_add(2)
        .ok_or_else(|| SymError::new(format!("{what} overflow")))?;
    let slice = bytes
        .get(at..end)
        .ok_or_else(|| SymError::new(format!("truncated {what}")))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], at: usize, what: &str) -> Result<u32, SymError> {
    let end = at
        .checked_add(4)
        .ok_or_else(|| SymError::new(format!("{what} overflow")))?;
    let slice = bytes
        .get(at..end)
        .ok_or_else(|| SymError::new(format!("truncated {what}")))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64(bytes: &[u8], at: usize, what: &str) -> Result<u64, SymError> {
    let end = at
        .checked_add(8)
        .ok_or_else(|| SymError::new(format!("{what} overflow")))?;
    let slice = bytes
        .get(at..end)
        .ok_or_else(|| SymError::new(format!("truncated {what}")))?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn read_u8_cursor(data: &[u8], pos: &mut usize, what: &str) -> Result<u8, SymError> {
    let byte = *data
        .get(*pos)
        .ok_or_else(|| SymError::new(format!("truncated {what}")))?;
    *pos += 1;
    Ok(byte)
}

fn read_uleb128(data: &[u8], pos: &mut usize, what: &str) -> Result<u64, SymError> {
    let mut value = 0u64;
    let mut shift = 0u32;
    loop {
        let byte = read_u8_cursor(data, pos, what)?;
        if shift >= 64 {
            return Err(SymError::new(format!("{what} overflows u64")));
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
    }
}

fn read_sleb128(data: &[u8], pos: &mut usize, what: &str) -> Result<i64, SymError> {
    let mut value = 0i64;
    let mut shift = 0u32;
    loop {
        let byte = read_u8_cursor(data, pos, what)?;
        if shift >= 64 {
            return Err(SymError::new(format!("{what} overflows i64")));
        }
        value |= i64::from(byte & 0x7f) << shift;
        shift += 7;
        if byte & 0x80 == 0 {
            if shift < 64 && byte & 0x40 != 0 {
                value |= !0i64 << shift;
            }
            return Ok(value);
        }
    }
}

fn read_cstr<'a>(data: &'a [u8], pos: &mut usize, what: &str) -> Result<&'a str, SymError> {
    let start = *pos;
    let rest = data
        .get(start..)
        .ok_or_else(|| SymError::new(format!("truncated {what}")))?;
    let end = rest
        .iter()
        .position(|&byte| byte == 0)
        .ok_or_else(|| SymError::new(format!("unterminated {what}")))?;
    if end > MAX_NAME_LEN {
        return Err(SymError::new(format!("{what} too long")));
    }
    let text = std::str::from_utf8(&rest[..end])
        .map_err(|_| SymError::new(format!("non-UTF-8 {what}")))?;
    *pos = start + end + 1;
    Ok(text)
}

#[derive(Debug)]
enum FormValue {
    Text(String),
    Number(u64),
    Other,
}

fn read_form(
    header: &[u8],
    pos: &mut usize,
    form: u64,
    address_size: u8,
    debug_str: &[u8],
    debug_line_str: &[u8],
) -> Result<FormValue, SymError> {
    match form {
        // DW_FORM_string
        0x08 => Ok(FormValue::Text(
            read_cstr(header, pos, "DWARF string")?.to_string(),
        )),
        // DW_FORM_strp
        0x0e => {
            let offset = read_u32(header, *pos, "DW_FORM_strp")?;
            *pos += 4;
            Ok(FormValue::Text(
                strtab_string(debug_str, offset, "debug_str entry")?.to_string(),
            ))
        }
        // DW_FORM_line_strp
        0x1f => {
            let offset = read_u32(header, *pos, "DW_FORM_line_strp")?;
            *pos += 4;
            Ok(FormValue::Text(
                strtab_string(debug_line_str, offset, "debug_line_str entry")?.to_string(),
            ))
        }
        // DW_FORM_udata / DW_FORM_sdata
        0x0f => Ok(FormValue::Number(read_uleb128(
            header,
            pos,
            "DW_FORM_udata",
        )?)),
        0x0d => Ok(FormValue::Number(
            read_sleb128(header, pos, "DW_FORM_sdata")? as u64,
        )),
        // DW_FORM_data1 / data2 / data4 / data8
        0x0b => Ok(FormValue::Number(u64::from(read_u8_cursor(
            header,
            pos,
            "DW_FORM_data1",
        )?))),
        0x05 => {
            let value = read_u16(header, *pos, "DW_FORM_data2")?;
            *pos += 2;
            Ok(FormValue::Number(u64::from(value)))
        }
        0x06 => {
            let value = read_u32(header, *pos, "DW_FORM_data4")?;
            *pos += 4;
            Ok(FormValue::Number(u64::from(value)))
        }
        0x07 => {
            let value = read_u64(header, *pos, "DW_FORM_data8")?;
            *pos += 8;
            Ok(FormValue::Number(value))
        }
        // DW_FORM_data16
        0x1e => {
            skip_bytes(header, pos, 16, "DW_FORM_data16")?;
            Ok(FormValue::Other)
        }
        // DW_FORM_flag / DW_FORM_flag_present
        0x0c => Ok(FormValue::Number(u64::from(read_u8_cursor(
            header,
            pos,
            "DW_FORM_flag",
        )?))),
        0x19 => Ok(FormValue::Number(0)),
        // DW_FORM_sec_offset
        0x17 => {
            let value = read_u32(header, *pos, "DW_FORM_sec_offset")?;
            *pos += 4;
            Ok(FormValue::Number(u64::from(value)))
        }
        // DW_FORM_addr / DW_FORM_ref_addr
        0x01 | 0x10 => {
            skip_bytes(header, pos, usize::from(address_size), "DW_FORM_addr")?;
            Ok(FormValue::Other)
        }
        // DW_FORM_ref1/2/4/8
        0x11 => {
            skip_bytes(header, pos, 1, "DW_FORM_ref1")?;
            Ok(FormValue::Other)
        }
        0x12 => {
            skip_bytes(header, pos, 2, "DW_FORM_ref2")?;
            Ok(FormValue::Other)
        }
        0x13 => {
            skip_bytes(header, pos, 4, "DW_FORM_ref4")?;
            Ok(FormValue::Other)
        }
        0x14 => {
            skip_bytes(header, pos, 8, "DW_FORM_ref8")?;
            Ok(FormValue::Other)
        }
        // DW_FORM_ref_udata
        0x15 => {
            let _ = read_uleb128(header, pos, "DW_FORM_ref_udata")?;
            Ok(FormValue::Other)
        }
        // DW_FORM_block1 / block2 / block4 / block
        0x0a => {
            let len = usize::from(read_u8_cursor(header, pos, "DW_FORM_block1")?);
            skip_bytes(header, pos, len, "DW_FORM_block1 data")?;
            Ok(FormValue::Other)
        }
        0x03 => {
            let len = usize::from(read_u16(header, *pos, "DW_FORM_block2")?);
            *pos += 2;
            skip_bytes(header, pos, len, "DW_FORM_block2 data")?;
            Ok(FormValue::Other)
        }
        0x04 => {
            let len = usize::try_from(read_u32(header, *pos, "DW_FORM_block4")?)
                .map_err(|_| SymError::new("DW_FORM_block4 too large"))?;
            *pos += 4;
            skip_bytes(header, pos, len, "DW_FORM_block4 data")?;
            Ok(FormValue::Other)
        }
        0x09 | 0x18 => {
            let len = usize::try_from(read_uleb128(header, pos, "DWARF block length")?)
                .map_err(|_| SymError::new("DWARF block too large"))?;
            skip_bytes(header, pos, len, "DWARF block data")?;
            Ok(FormValue::Other)
        }
        // DW_FORM_ref_sig8
        0x20 => {
            skip_bytes(header, pos, 8, "DW_FORM_ref_sig8")?;
            Ok(FormValue::Other)
        }
        // DW_FORM_strx / addrx / loclistx / rnglistx
        0x1a | 0x1b | 0x22 | 0x23 => {
            let _ = read_uleb128(header, pos, "DWARF indexed form")?;
            Ok(FormValue::Other)
        }
        // DW_FORM_strx1..4 (0x25..=0x28), DW_FORM_addrx1..4 (0x29..=0x2c)
        0x25..=0x2c => {
            skip_bytes(
                header,
                pos,
                1 + ((form - 0x25) % 4) as usize,
                "DWARF indexed form",
            )?;
            Ok(FormValue::Other)
        }
        // DW_FORM_ref_sup4 / DW_FORM_strp_sup
        0x1c | 0x1d => {
            skip_bytes(header, pos, 4, "DWARF supplementary form")?;
            Ok(FormValue::Other)
        }
        // DW_FORM_ref_sup8
        0x24 => {
            skip_bytes(header, pos, 8, "DW_FORM_ref_sup8")?;
            Ok(FormValue::Other)
        }
        other => Err(SymError::new(format!("unsupported DWARF form 0x{other:x}"))),
    }
}

fn skip_bytes(data: &[u8], pos: &mut usize, len: usize, what: &str) -> Result<(), SymError> {
    let end = pos
        .checked_add(len)
        .ok_or_else(|| SymError::new(format!("{what} length overflow")))?;
    if end > data.len() {
        return Err(SymError::new(format!("truncated {what}")));
    }
    *pos = end;
    Ok(())
}

fn join_path(dir: &str, name: &str) -> String {
    if dir.is_empty() || name.starts_with('/') {
        name.to_string()
    } else if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

type V5Entry = (Option<String>, Option<u64>);

fn parse_v5_entries(
    header: &[u8],
    pos: &mut usize,
    debug_str: &[u8],
    debug_line_str: &[u8],
    address_size: u8,
) -> Result<Vec<V5Entry>, SymError> {
    let format_count = usize::from(read_u8_cursor(header, pos, "line table format count")?);
    let mut formats = Vec::with_capacity(format_count);
    for _ in 0..format_count {
        let content = read_uleb128(header, pos, "line table content type")?;
        let form = read_uleb128(header, pos, "line table form")?;
        formats.push((content, form));
    }
    let count = read_uleb128(header, pos, "line table entry count")?;
    let count =
        usize::try_from(count).map_err(|_| SymError::new("line table entry count overflow"))?;
    if count > MAX_SYMBOLS {
        return Err(SymError::new("too many line table entries"));
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let mut path = None;
        let mut dir = None;
        for &(content, form) in &formats {
            let value = read_form(header, pos, form, address_size, debug_str, debug_line_str)?;
            match (content, value) {
                (DW_LNCT_PATH, FormValue::Text(text)) => path = Some(text),
                (DW_LNCT_DIRECTORY_INDEX, FormValue::Number(number)) => dir = Some(number),
                (DW_LNCT_PATH, _) => {
                    return Err(SymError::new("line table path field is not a string"));
                }
                (DW_LNCT_DIRECTORY_INDEX, _) => {
                    return Err(SymError::new("line table directory index is not a number"));
                }
                _ => {}
            }
        }
        entries.push((path, dir));
    }
    Ok(entries)
}

struct LineState {
    address: u64,
    file: u64,
    line: i64,
    is_stmt: bool,
    end_sequence: bool,
}

fn parse_debug_line(
    data: &[u8],
    debug_str: &[u8],
    debug_line_str: &[u8],
) -> Result<Vec<LineRow>, SymError> {
    let mut rows = Vec::new();
    let mut offset = 0usize;
    let mut total_ops = 0usize;
    while offset < data.len() {
        if data.len() - offset < 4 {
            return Err(SymError::new("truncated .debug_line unit length"));
        }
        let length = read_u32(data, offset, "unit_length")?;
        if length == 0 {
            if data[offset..].iter().all(|&byte| byte == 0) {
                break;
            }
            return Err(SymError::new("zero-length .debug_line unit"));
        }
        if length == 0xffff_ffff {
            return Err(SymError::new("DWARF64 .debug_line unsupported"));
        }
        let unit_start = offset + 4;
        let unit_end = unit_start
            .checked_add(length as usize)
            .ok_or_else(|| SymError::new("unit_length overflow"))?;
        let unit = data
            .get(unit_start..unit_end)
            .ok_or_else(|| SymError::new("truncated .debug_line unit"))?;
        offset = unit_end;
        let mut pos = 0usize;
        let version = read_u16(unit, pos, "line version")?;
        pos += 2;
        if version != 4 && version != 5 {
            return Err(SymError::new(format!(
                "unsupported .debug_line version {version}"
            )));
        }
        let address_size = if version == 5 {
            let address_size = read_u8_cursor(unit, &mut pos, "address_size")?;
            let segment_selector_size = read_u8_cursor(unit, &mut pos, "segment_selector_size")?;
            if address_size != 8 {
                return Err(SymError::new(
                    "only 64-bit .debug_line address size supported",
                ));
            }
            if segment_selector_size != 0 {
                return Err(SymError::new("segmented .debug_line unsupported"));
            }
            address_size
        } else {
            8
        };
        let header_length = read_u32(unit, pos, "header_length")?;
        pos += 4;
        let header_start = pos;
        let program_start = header_start
            .checked_add(header_length as usize)
            .ok_or_else(|| SymError::new("header_length overflow"))?;
        if program_start > unit.len() {
            return Err(SymError::new(
                ".debug_line header_length out of unit bounds",
            ));
        }
        let header = &unit[header_start..program_start];
        let program = &unit[program_start..];

        let mut hpos = 0usize;
        let min_insn = read_u8_cursor(header, &mut hpos, "minimum_instruction_length")?;
        let max_ops = read_u8_cursor(header, &mut hpos, "maximum_operations_per_instruction")?;
        let default_is_stmt = read_u8_cursor(header, &mut hpos, "default_is_stmt")?;
        let line_base = read_u8_cursor(header, &mut hpos, "line_base")? as i8;
        let line_range = read_u8_cursor(header, &mut hpos, "line_range")?;
        let opcode_base = read_u8_cursor(header, &mut hpos, "opcode_base")?;
        if min_insn == 0 || max_ops != 1 || line_range == 0 || opcode_base == 0 {
            return Err(SymError::new("invalid .debug_line header parameters"));
        }
        let mut standard_lengths = Vec::new();
        for _ in 1..opcode_base {
            standard_lengths.push(read_u8_cursor(
                header,
                &mut hpos,
                "standard_opcode_lengths",
            )?);
        }
        let (file_names, file_base) = if version == 4 {
            let mut dirs = Vec::new();
            loop {
                let dir = read_cstr(header, &mut hpos, "include_directories entry")?;
                if dir.is_empty() {
                    break;
                }
                dirs.push(dir.to_string());
            }
            let mut files = Vec::new();
            loop {
                let name = read_cstr(header, &mut hpos, "file_names entry")?;
                if name.is_empty() {
                    break;
                }
                let dir_index = read_uleb128(header, &mut hpos, "file directory index")?;
                let _ = read_uleb128(header, &mut hpos, "file mtime")?;
                let _ = read_uleb128(header, &mut hpos, "file size")?;
                let dir = if dir_index == 0 {
                    ""
                } else {
                    dirs.get((dir_index - 1) as usize)
                        .map(|s| s.as_str())
                        .unwrap_or("")
                };
                files.push(join_path(dir, name));
            }
            (files, 1u64)
        } else {
            let directories =
                parse_v5_entries(header, &mut hpos, debug_str, debug_line_str, address_size)?;
            let dirs: Vec<String> = directories
                .into_iter()
                .map(|(path, _)| path.unwrap_or_default())
                .collect();
            let file_entries =
                parse_v5_entries(header, &mut hpos, debug_str, debug_line_str, address_size)?;
            let mut files = Vec::with_capacity(file_entries.len());
            for (path, dir_index) in file_entries {
                let name = path.unwrap_or_default();
                let dir = dir_index
                    .and_then(|index| usize::try_from(index).ok())
                    .and_then(|index| dirs.get(index))
                    .map(|s| s.as_str())
                    .unwrap_or("");
                files.push(join_path(dir, &name));
            }
            (files, 0u64)
        };
        if hpos != header.len() {
            return Err(SymError::new(".debug_line header length mismatch"));
        }

        let mut state = LineState {
            address: 0,
            file: 1,
            line: 1,
            is_stmt: default_is_stmt != 0,
            end_sequence: false,
        };
        let mut ppos = 0usize;
        while ppos < program.len() {
            total_ops += 1;
            if total_ops > MAX_LINE_OPS {
                return Err(SymError::new("too many .debug_line operations"));
            }
            let opcode = read_u8_cursor(program, &mut ppos, "line opcode")?;
            if opcode == 0 {
                let length =
                    usize::try_from(read_uleb128(program, &mut ppos, "extended opcode length")?)
                        .map_err(|_| SymError::new("extended opcode length overflow"))?;
                let payload_start = ppos;
                let payload_end = payload_start
                    .checked_add(length)
                    .ok_or_else(|| SymError::new("extended opcode length overflow"))?;
                if length == 0 || payload_end > program.len() {
                    return Err(SymError::new("truncated extended line opcode"));
                }
                let sub = read_u8_cursor(program, &mut ppos, "extended opcode")?;
                match sub {
                    DW_LNE_END_SEQUENCE => {
                        state.end_sequence = true;
                        push_row(&mut rows, &state, &file_names, file_base)?;
                        state = LineState {
                            address: 0,
                            file: 1,
                            line: 1,
                            is_stmt: default_is_stmt != 0,
                            end_sequence: false,
                        };
                    }
                    DW_LNE_SET_ADDRESS => {
                        if payload_end - ppos != usize::from(address_size) {
                            return Err(SymError::new(
                                "DW_LNE_set_address length does not match address size",
                            ));
                        }
                        let value = read_u64(program, ppos, "DW_LNE_set_address")?;
                        state.address = value;
                    }
                    DW_LNE_DEFINE_FILE => {
                        let _ = read_cstr(program, &mut ppos, "define_file name")?;
                        let _ = read_uleb128(program, &mut ppos, "define_file dir")?;
                        let _ = read_uleb128(program, &mut ppos, "define_file mtime")?;
                        let _ = read_uleb128(program, &mut ppos, "define_file size")?;
                    }
                    DW_LNE_SET_DISCRIMINATOR => {
                        let _ = read_uleb128(program, &mut ppos, "set_discriminator")?;
                    }
                    _ => {}
                }
                ppos = payload_end;
            } else if opcode < opcode_base {
                match opcode {
                    DW_LNS_COPY => push_row(&mut rows, &state, &file_names, file_base)?,
                    DW_LNS_ADVANCE_PC => {
                        let advance = read_uleb128(program, &mut ppos, "advance_pc operand")?;
                        let delta = advance
                            .checked_mul(u64::from(min_insn))
                            .ok_or_else(|| SymError::new("address advance overflow"))?;
                        state.address = state
                            .address
                            .checked_add(delta)
                            .ok_or_else(|| SymError::new("address overflow"))?;
                    }
                    DW_LNS_ADVANCE_LINE => {
                        let advance = read_sleb128(program, &mut ppos, "advance_line operand")?;
                        state.line = state
                            .line
                            .checked_add(advance)
                            .ok_or_else(|| SymError::new("line number overflow"))?;
                    }
                    DW_LNS_SET_FILE => {
                        state.file = read_uleb128(program, &mut ppos, "set_file operand")?;
                    }
                    DW_LNS_SET_COLUMN => {
                        let _ = read_uleb128(program, &mut ppos, "set_column operand")?;
                    }
                    DW_LNS_NEGATE_STMT => state.is_stmt = !state.is_stmt,
                    DW_LNS_SET_BASIC_BLOCK => {}
                    DW_LNS_CONST_ADD_PC => {
                        let advance = u64::from((255 - opcode_base) / line_range);
                        let delta = advance * u64::from(min_insn);
                        state.address = state
                            .address
                            .checked_add(delta)
                            .ok_or_else(|| SymError::new("address overflow"))?;
                    }
                    DW_LNS_FIXED_ADVANCE_PC => {
                        let advance = read_u16(program, ppos, "fixed_advance_pc operand")?;
                        ppos += 2;
                        state.address = state
                            .address
                            .checked_add(u64::from(advance))
                            .ok_or_else(|| SymError::new("address overflow"))?;
                    }
                    DW_LNS_SET_PROLOGUE_END | DW_LNS_SET_EPILOGUE_BEGIN => {}
                    DW_LNS_SET_ISA => {
                        let _ = read_uleb128(program, &mut ppos, "set_isa operand")?;
                    }
                    other => {
                        let index = usize::from(other) - 1;
                        let count = standard_lengths
                            .get(index)
                            .copied()
                            .ok_or_else(|| SymError::new("unknown standard line opcode"))?;
                        for _ in 0..count {
                            let _ = read_uleb128(program, &mut ppos, "standard opcode operand")?;
                        }
                    }
                }
            } else {
                let adjusted = u64::from(opcode - opcode_base);
                let op_advance = adjusted / u64::from(line_range);
                let line_advance = i64::from(line_base) + (adjusted % u64::from(line_range)) as i64;
                let delta = op_advance
                    .checked_mul(u64::from(min_insn))
                    .ok_or_else(|| SymError::new("address advance overflow"))?;
                state.address = state
                    .address
                    .checked_add(delta)
                    .ok_or_else(|| SymError::new("address overflow"))?;
                state.line = state
                    .line
                    .checked_add(line_advance)
                    .ok_or_else(|| SymError::new("line number overflow"))?;
                push_row(&mut rows, &state, &file_names, file_base)?;
            }
        }
    }
    rows.sort_by_key(|row| row.addr);
    Ok(rows)
}

fn push_row(
    rows: &mut Vec<LineRow>,
    state: &LineState,
    file_names: &[String],
    file_base: u64,
) -> Result<(), SymError> {
    if rows.len() >= MAX_LINE_ROWS {
        return Err(SymError::new("too many .debug_line rows"));
    }
    if state.end_sequence {
        rows.push(LineRow {
            addr: state.address,
            file: String::new(),
            line: 0,
            end_sequence: true,
        });
        return Ok(());
    }
    let index = state
        .file
        .checked_sub(file_base)
        .ok_or_else(|| SymError::new("line program file index out of range"))?;
    let index =
        usize::try_from(index).map_err(|_| SymError::new("line program file index overflow"))?;
    let file = file_names
        .get(index)
        .ok_or_else(|| SymError::new("line program references unknown file"))?
        .clone();
    rows.push(LineRow {
        addr: state.address,
        file,
        line: state.line,
        end_sequence: false,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build an ELF64 LE image with the given named sections plus `section 0` and
    /// `.shstrtab` (last). Provided sections start at section index 1 in slice order.
    fn elf(sections: &[(&str, u32, Vec<u8>, u32)]) -> Vec<u8> {
        let mut shstr = vec![0u8];
        let mut name_offsets = Vec::new();
        for (name, ..) in sections {
            name_offsets.push(shstr.len() as u32);
            shstr.extend_from_slice(name.as_bytes());
            shstr.push(0);
        }
        let shstr_name_off = shstr.len() as u32;
        shstr.extend_from_slice(b".shstrtab\0");
        let shstr_index = sections.len() + 1;
        let mut b = vec![0u8; 64];
        let mut offsets = Vec::new();
        for (_, _, data, _) in sections {
            while !b.len().is_multiple_of(8) {
                b.push(0);
            }
            offsets.push((b.len() as u64, data.len() as u64));
            b.extend_from_slice(data);
        }
        while !b.len().is_multiple_of(8) {
            b.push(0);
        }
        let shstr_off = b.len() as u64;
        b.extend_from_slice(&shstr);
        while !b.len().is_multiple_of(8) {
            b.push(0);
        }
        let shoff = b.len() as u64;
        b.extend_from_slice(&[0u8; 64]);
        for (index, (_, kind, data, link)) in sections.iter().enumerate() {
            let (offset, _) = offsets[index];
            push_shdr(
                &mut b,
                name_offsets[index],
                *kind,
                offset,
                data.len() as u64,
                *link,
                0,
            );
        }
        push_shdr(
            &mut b,
            shstr_name_off,
            SHT_STRTAB,
            shstr_off,
            shstr.len() as u64,
            0,
            0,
        );
        b[0..4].copy_from_slice(b"\x7fELF");
        b[4] = 2;
        b[5] = 1;
        b[6] = 1;
        b[16..18].copy_from_slice(&2u16.to_le_bytes());
        b[18..20].copy_from_slice(&243u16.to_le_bytes());
        b[20..24].copy_from_slice(&1u32.to_le_bytes());
        b[40..48].copy_from_slice(&shoff.to_le_bytes());
        b[52..54].copy_from_slice(&64u16.to_le_bytes());
        b[58..60].copy_from_slice(&64u16.to_le_bytes());
        b[60..62].copy_from_slice(&((sections.len() + 2) as u16).to_le_bytes());
        b[62..64].copy_from_slice(&(shstr_index as u16).to_le_bytes());
        b
    }

    fn push_shdr(
        b: &mut Vec<u8>,
        name: u32,
        kind: u32,
        offset: u64,
        size: u64,
        link: u32,
        entsize: u64,
    ) {
        let mut sh = [0u8; 64];
        sh[0..4].copy_from_slice(&name.to_le_bytes());
        sh[4..8].copy_from_slice(&kind.to_le_bytes());
        sh[24..32].copy_from_slice(&offset.to_le_bytes());
        sh[32..40].copy_from_slice(&size.to_le_bytes());
        sh[40..44].copy_from_slice(&link.to_le_bytes());
        sh[56..64].copy_from_slice(&entsize.to_le_bytes());
        b.extend_from_slice(&sh);
    }

    fn strtab(names: &[&str]) -> (Vec<u8>, Vec<u32>) {
        let mut table = vec![0u8];
        let mut offsets = Vec::new();
        for name in names {
            offsets.push(table.len() as u32);
            table.extend_from_slice(name.as_bytes());
            table.push(0);
        }
        (table, offsets)
    }

    fn sym(name_off: u32, kind: u8, shndx: u16, value: u64, size: u64) -> [u8; 24] {
        let mut entry = [0u8; 24];
        entry[0..4].copy_from_slice(&name_off.to_le_bytes());
        entry[4] = 0x10 | (kind & 0x0f);
        entry[6..8].copy_from_slice(&shndx.to_le_bytes());
        entry[8..16].copy_from_slice(&value.to_le_bytes());
        entry[16..24].copy_from_slice(&size.to_le_bytes());
        entry
    }

    fn symbol_sections() -> Vec<(&'static str, u32, Vec<u8>, u32)> {
        let (table, offs) = strtab(&[
            "_start", "main", "data_obj", "dup", "label", "outer", "inner",
        ]);
        let mut syms = vec![0u8; 24];
        syms.extend_from_slice(&sym(offs[0], 2, 1, 0x8000_0000, 0x10));
        syms.extend_from_slice(&sym(offs[1], 2, 1, 0x8000_0010, 0x30));
        syms.extend_from_slice(&sym(offs[2], STT_OBJECT, 2, 0x8000_0100, 0x8));
        syms.extend_from_slice(&sym(offs[3], 2, 1, 0x8000_0200, 0x10));
        syms.extend_from_slice(&sym(offs[3], 2, 1, 0x8000_0300, 0x10));
        syms.extend_from_slice(&sym(offs[4], 0, 1, 0x8000_0400, 0));
        syms.extend_from_slice(&sym(offs[5], 2, 1, 0x8000_1000, 0x100));
        syms.extend_from_slice(&sym(offs[6], 2, 1, 0x8000_1020, 0x10));
        // Skipped: zero value, empty name, and a section symbol.
        syms.extend_from_slice(&sym(offs[0], 2, 1, 0, 0x10));
        syms.extend_from_slice(&sym(0, 2, 1, 0x8000_0500, 0x10));
        syms.extend_from_slice(&sym(offs[0], 3, 1, 0x8000_0000, 0));
        vec![
            (".strtab", SHT_STRTAB, table, 0),
            (".symtab", SHT_SYMTAB, syms, 1),
        ]
    }

    fn wrap_line_unit(prefix: &[u8], header: &[u8], program: &[u8]) -> Vec<u8> {
        let mut body = prefix.to_vec();
        body.extend_from_slice(&(header.len() as u32).to_le_bytes());
        body.extend_from_slice(header);
        body.extend_from_slice(program);
        let mut unit = Vec::new();
        unit.extend_from_slice(&(body.len() as u32).to_le_bytes());
        unit.extend_from_slice(&body);
        unit
    }

    fn line_header_tail() -> Vec<u8> {
        let mut header = vec![1, 1, 1, (-5i8) as u8, 14, 13];
        header.extend_from_slice(&[0, 1, 1, 1, 1, 0, 0, 0, 1, 0, 0, 1]);
        header
    }

    fn dwarf4_line_unit() -> Vec<u8> {
        let mut header = line_header_tail();
        header.extend_from_slice(b"src\0\0");
        header.extend_from_slice(b"main.c\0");
        header.extend_from_slice(&[1, 0, 0, 0]);
        let mut program = Vec::new();
        program.extend_from_slice(&[0, 9, DW_LNE_SET_ADDRESS]);
        program.extend_from_slice(&0x8000_0000u64.to_le_bytes());
        program.extend_from_slice(&[DW_LNS_SET_FILE, 1]);
        program.extend_from_slice(&[DW_LNS_ADVANCE_LINE, 9]);
        program.push(DW_LNS_COPY);
        program.extend_from_slice(&[DW_LNS_ADVANCE_PC, 0x10]);
        // Special opcode: line_advance +1 -> adjusted 6 -> opcode 13 + 6 = 19.
        program.push(19);
        program.extend_from_slice(&[DW_LNS_ADVANCE_PC, 0x20]);
        program.extend_from_slice(&[DW_LNS_ADVANCE_LINE, 4]);
        program.push(DW_LNS_COPY);
        program.extend_from_slice(&[0, 1, DW_LNE_END_SEQUENCE]);
        wrap_line_unit(&4u16.to_le_bytes(), &header, &program)
    }

    fn dwarf5_line_unit() -> Vec<u8> {
        let mut header = line_header_tail();
        // Directory table: one DW_FORM_line_strp path.
        header.push(1);
        header.extend_from_slice(&[DW_LNCT_PATH as u8, 0x1f]);
        header.push(1);
        header.extend_from_slice(&0u32.to_le_bytes());
        // File table: line_strp path + udata directory index.
        header.push(2);
        header.extend_from_slice(&[DW_LNCT_PATH as u8, 0x1f]);
        header.extend_from_slice(&[DW_LNCT_DIRECTORY_INDEX as u8, 0x0f]);
        header.push(1);
        header.extend_from_slice(&5u32.to_le_bytes());
        header.push(0);
        let mut program = Vec::new();
        program.extend_from_slice(&[0, 9, DW_LNE_SET_ADDRESS]);
        program.extend_from_slice(&0x8000_1000u64.to_le_bytes());
        program.extend_from_slice(&[DW_LNS_SET_FILE, 0]);
        program.extend_from_slice(&[DW_LNS_ADVANCE_LINE, 9]);
        program.push(DW_LNS_COPY);
        program.extend_from_slice(&[DW_LNS_ADVANCE_PC, 0x10]);
        program.extend_from_slice(&[0, 1, DW_LNE_END_SEQUENCE]);
        let mut prefix = Vec::new();
        prefix.extend_from_slice(&5u16.to_le_bytes());
        prefix.extend_from_slice(&[8, 0]);
        wrap_line_unit(&prefix, &header, &program)
    }

    #[test]
    fn parses_symbols_and_lookup_rules() {
        let elf_bytes = elf(&symbol_sections());
        let table = SymbolTable::parse(&elf_bytes).unwrap();
        assert_eq!(table.symbols().len(), 8);
        let hit = table.lookup_addr(0x8000_0000).unwrap();
        assert_eq!(
            (hit.name.as_str(), hit.offset, hit.size),
            ("_start", 0, 0x10)
        );
        let hit = table.lookup_addr(0x8000_0008).unwrap();
        assert_eq!((hit.name.as_str(), hit.offset), ("_start", 8));
        let hit = table.lookup_addr(0x8000_0010).unwrap();
        assert_eq!((hit.name.as_str(), hit.offset, hit.size), ("main", 0, 0x30));
        let hit = table.lookup_addr(0x8000_0018).unwrap();
        assert_eq!((hit.name.as_str(), hit.offset), ("main", 8));
        let hit = table.lookup_addr(0x8000_0104).unwrap();
        assert_eq!(
            (hit.name.as_str(), hit.offset, hit.size),
            ("data_obj", 4, 8)
        );
        // Nested ranges: the innermost (largest start) symbol wins.
        let hit = table.lookup_addr(0x8000_1010).unwrap();
        assert_eq!((hit.name.as_str(), hit.offset), ("outer", 0x10));
        let hit = table.lookup_addr(0x8000_1028).unwrap();
        assert_eq!((hit.name.as_str(), hit.offset), ("inner", 8));
        // Size-less label: nearest preceding inside the window.
        let hit = table.lookup_addr(0x8000_0404).unwrap();
        assert_eq!((hit.name.as_str(), hit.offset, hit.size), ("label", 4, 0));
        assert!(
            table
                .lookup_addr(0x8000_1020 + NEAREST_WINDOW + 1)
                .is_none()
        );
        assert!(table.lookup_addr(0x7fff_ffff).is_none());

        assert_eq!(table.lookup_name("_start"), Some(0x8000_0000));
        assert_eq!(table.lookup_name("main+0x8"), Some(0x8000_0018));
        assert_eq!(table.lookup_name("main+8"), Some(0x8000_0018));
        assert_eq!(table.lookup_name("dup"), Some(0x8000_0200));
        assert_eq!(table.lookup_name("dup+0x4"), Some(0x8000_0204));
        assert_eq!(table.lookup_name("missing"), None);
        assert_eq!(table.lookup_name("main+0xzz"), None);
        assert_eq!(table.lookup_name("+0x4"), None);
        assert_eq!(format_addr(0x8000_0000), "0x80000000");
        assert_eq!(table.line_for(0x8000_0000), None);
    }

    #[test]
    fn layers_symbols_and_lists_sorted_filtered_and_capped() {
        let first = SymbolTable::parse(&elf(&symbol_sections())).unwrap();
        let (table, offs) = strtab(&["_start"]);
        let mut syms = vec![0u8; 24];
        syms.extend_from_slice(&sym(offs[0], 2, 1, 0x9000_0000, 0x10));
        let second = SymbolTable::parse(&elf(&[
            (".strtab", SHT_STRTAB, table, 0),
            (".symtab", SHT_SYMTAB, syms, 1),
        ]))
        .unwrap();
        let mut symbols = Symbols::new();
        assert!(symbols.is_empty());
        symbols.push(first);
        symbols.push(second);
        assert!(!symbols.is_empty());
        // Later layers win name lookups; address lookups fall through to earlier layers.
        assert_eq!(symbols.lookup_name("_start"), Some(0x9000_0000));
        let hit = symbols.lookup_addr(0x8000_0008).unwrap();
        assert_eq!((hit.name.as_str(), hit.offset), ("_start", 8));
        let (list, total) = symbols.list(None, 3);
        assert_eq!((list.len(), total), (3, 9));
        assert!(list[0].addr <= list[1].addr && list[1].addr <= list[2].addr);
        let (filtered, total) = symbols.list(Some("ma"), 10);
        assert_eq!((filtered.len(), total), (1, 1));
        assert_eq!(filtered[0].name, "main");
        let (none, total) = symbols.list(Some("no-such-symbol"), 10);
        assert_eq!((none.len(), total), (0, 0));
    }

    #[test]
    fn parses_dwarf4_and_dwarf5_line_tables() {
        let elf4 = elf(&[(".debug_line", 1, dwarf4_line_unit(), 0)]);
        let table4 = SymbolTable::parse(&elf4).unwrap();
        assert!(table4.symbols().is_empty());
        let line = table4.line_for(0x8000_0000).unwrap();
        assert_eq!((line.file.as_str(), line.line), ("src/main.c", 10));
        assert_eq!(table4.line_for(0x8000_000f).unwrap().line, 10);
        let line = table4.line_for(0x8000_0010).unwrap();
        assert_eq!((line.file.as_str(), line.line), ("src/main.c", 11));
        assert_eq!(table4.line_for(0x8000_002f).unwrap().line, 11);
        assert!(table4.line_for(0x8000_0030).is_none());
        assert!(table4.line_for(0x7fff_ffff).is_none());
        assert!(table4.line_for(0x9000_0000).is_none());

        let elf5 = elf(&[
            (".debug_line_str", SHT_STRTAB, b"src5\0boot.c\0".to_vec(), 0),
            (".debug_line", 1, dwarf5_line_unit(), 0),
        ]);
        let table5 = SymbolTable::parse(&elf5).unwrap();
        let line = table5.line_for(0x8000_1004).unwrap();
        assert_eq!((line.file.as_str(), line.line), ("src5/boot.c", 10));
        assert!(table5.line_for(0x8000_1010).is_none());
    }

    #[test]
    fn malformed_inputs_fail_closed() {
        let valid = elf(&symbol_sections());
        assert!(SymbolTable::parse(&valid[..10]).is_err());
        let mut bad = valid.clone();
        bad[0] = 0;
        assert!(SymbolTable::parse(&bad).is_err());
        let mut bad = valid.clone();
        bad[4] = 1;
        assert!(SymbolTable::parse(&bad).is_err());
        let mut bad = valid.clone();
        bad[5] = 2;
        assert!(SymbolTable::parse(&bad).is_err());
        let mut bad = valid.clone();
        bad[62..64].copy_from_slice(&99u16.to_le_bytes());
        assert!(SymbolTable::parse(&bad).is_err());

        // Truncated symbol table (not a multiple of 24) and SHN_XINDEX entries.
        let (table, offs) = strtab(&["f"]);
        let mut short = vec![0u8; 24];
        short.extend_from_slice(&sym(offs[0], 2, 1, 0x8000_0000, 4));
        short.push(0);
        assert!(
            SymbolTable::parse(&elf(&[
                (".strtab", SHT_STRTAB, table.clone(), 0),
                (".symtab", SHT_SYMTAB, short, 1),
            ]))
            .is_err()
        );
        let mut xindex = vec![0u8; 24];
        xindex.extend_from_slice(&sym(offs[0], 2, SHN_XINDEX, 0x8000_0000, 4));
        assert!(
            SymbolTable::parse(&elf(&[
                (".strtab", SHT_STRTAB, table.clone(), 0),
                (".symtab", SHT_SYMTAB, xindex, 1),
            ]))
            .is_err()
        );

        // No symbol/line sections at all fails; an empty symtab section is a valid empty table.
        assert!(SymbolTable::parse(&elf(&[(".text", 1, vec![0; 4], 0)])).is_err());
        let empty = SymbolTable::parse(&elf(&[
            (".strtab", SHT_STRTAB, vec![0], 0),
            (".symtab", SHT_SYMTAB, vec![0u8; 24], 1),
        ]))
        .unwrap();
        assert!(empty.symbols().is_empty());
        assert!(empty.lookup_addr(0x8000_0000).is_none());
        assert!(empty.lookup_name("_start").is_none());
        assert!(empty.line_for(0x8000_0000).is_none());

        // Truncated unit, bad version, and out-of-bounds debug_string references fail closed.
        let unit = dwarf4_line_unit();
        let truncated = unit[..unit.len() - 3].to_vec();
        assert!(SymbolTable::parse(&elf(&[(".debug_line", 1, truncated, 0)])).is_err());
        let mut wrong_version = unit.clone();
        wrong_version[4..6].copy_from_slice(&3u16.to_le_bytes());
        assert!(SymbolTable::parse(&elf(&[(".debug_line", 1, wrong_version, 0)])).is_err());
        // A DWARF5 unit referencing `.debug_line_str` without that section fails closed.
        assert!(SymbolTable::parse(&elf(&[(".debug_line", 1, dwarf5_line_unit(), 0)])).is_err());
    }
}
