#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Code chunking for the simIR knowledge base (stdlib only).

Code is learning material: source files under src/rust, tests/linux and scripts are indexed
alongside docs, with exact line ranges. Rust is chunked by top-level items and impl methods
(doc comments attached); guest C/asm and scripts are chunked by blank-line blocks. Text is
never parsed back from the index; citations are path#Lstart-Lend.
"""
from __future__ import annotations

import os
import re
from pathlib import Path

CODE_ROOTS = ["src/rust", "tests/linux", "scripts"]
CODE_EXTS = {".rs": "rust", ".c": "c", ".h": "c", ".S": "asm", ".ld": "linker", ".sh": "bash", ".manifest": "manifest"}
SKIP_DIRS = {".git", "target", "temps", "toolchain", "logs", "evidence", "assets", "vendor", "__pycache__"}

RUST_ITEM = re.compile(
    r"^(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?"
    r"(fn|struct|enum|trait|impl|mod|const|static|type|macro_rules!)\b"
)
RUST_METHOD = re.compile(
    r"^\s{4}(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)"
)
COMMENT_PREFIX = ("///", "//!", "//", "#[", "#![")
BLOCK_MAX_LINES = 90
BLOCK_MAX_CHARS = 2400
OTHER_MAX_LINES = 50


def iter_code(root: Path):
    """Return code files relative to root, sorted."""
    out = []
    for rel in CODE_ROOTS:
        base = root / rel
        if not base.is_dir():
            continue
        for dirpath, dirnames, filenames in os.walk(base):
            dirnames[:] = sorted(d for d in dirnames if d not in SKIP_DIRS)
            for fn in sorted(filenames):
                ext = Path(fn).suffix
                if ext not in CODE_EXTS:
                    continue
                full = Path(dirpath) / fn
                if full.is_file():
                    out.append(full.relative_to(root).as_posix())
    return sorted(set(out))


def code_lang(rel: str) -> str:
    return CODE_EXTS.get(Path(rel).suffix, "text")


def code_crate(rel: str) -> str:
    parts = Path(rel).parts
    if len(parts) >= 3 and parts[0] == "src" and parts[1] == "rust":
        return parts[2]
    if parts and parts[0] == "tests":
        return "workload"
    if parts and parts[0] == "scripts":
        return "scripts"
    return "repo"


def _clean_heading(line: str) -> str:
    s = " ".join(line.strip().split())
    if s.endswith("{"):
        s = s[:-1].rstrip()
    return s[:120] or "(code)"


def _with_prefix(lines, idx: int, floor: int) -> int:
    """Include contiguous doc/attribute/comment lines immediately above idx."""
    j = idx - 1
    while j >= floor and lines[j].strip().startswith(COMMENT_PREFIX):
        j -= 1
    return j + 1


def _trim_span(lines, start: int):
    """Drop leading/trailing blank lines so ranges match the visible chunk text."""
    i, j = 0, len(lines)
    while i < j and not lines[i].strip():
        i += 1
    while j > i and not lines[j - 1].strip():
        j -= 1
    return i, j


def _split_long(lines, start: int, heading: str, max_lines: int, max_chars: int):
    """Split a chunk on blank lines (or fixed windows) if too large; preserve line ranges."""
    text = "\n".join(lines)
    if len(lines) <= max_lines and len(text) <= max_chars:
        i, j = _trim_span(lines, start)
        if i >= j:
            return []
        return [(heading, start + i, start + j - 1, "\n".join(lines[i:j]))]
    parts = []
    i = 0
    part = 1
    n = len(lines)
    while i < n:
        j = i
        chars = 0
        while j < n and (j - i) < max_lines and chars < max_chars:
            chars += len(lines[j]) + 1
            j += 1
            if j < n and not lines[j].strip() and j - i >= max(8, max_lines // 3):
                break
        if j == i:
            j = i + 1
        ti, tj = _trim_span(lines[i:j], start + i)
        if ti < tj:
            parts.append((f"{heading} (part {part})", start + i + ti, start + i + tj - 1, "\n".join(lines[i + ti:i + tj])))
            part += 1
        i = j
    return parts


def rust_chunks(text: str):
    """Chunk Rust by top-level items and impl/trait methods; attach doc comments; line ranges."""
    lines = text.splitlines()
    n = len(lines)
    raw = []  # (decl_line_idx, heading)
    depth = 0
    container = None
    for i, line in enumerate(lines):
        top = RUST_ITEM.match(line)
        if top:
            if depth == 0:
                kind = top.group(1)
                heading = _clean_heading(line)
                if kind in ("impl", "trait"):
                    container = heading
                else:
                    container = None
                raw.append((i, heading))
        elif depth <= 1:
            m = RUST_METHOD.match(line)
            if m:
                name = m.group(1)
                heading = f"{container} :: {name}" if container and depth == 1 else f"fn {name}"
                raw.append((i, heading))
        depth = max(0, depth + line.count("{") - line.count("}"))
    if not raw:
        return _split_long(lines, 0, "(file)", BLOCK_MAX_LINES, BLOCK_MAX_CHARS)

    starts = []
    prev_decl = -1
    for decl, heading in raw:
        s = _with_prefix(lines, decl, prev_decl + 1)
        starts.append((s, decl, heading))
        prev_decl = decl

    parts = []
    first_start = starts[0][0]
    if first_start > 0:
        head = "\n".join(lines[0:first_start]).strip("\n")
        if head.strip():
            parts.extend(_split_long(lines[0:first_start], 0, "(module header)", BLOCK_MAX_LINES, BLOCK_MAX_CHARS))
    for k, (start, _decl, heading) in enumerate(starts):
        end = starts[k + 1][0] - 1 if k + 1 < len(starts) else n - 1
        if end < start:
            continue
        parts.extend(_split_long(lines[start:end + 1], start, heading, BLOCK_MAX_LINES, BLOCK_MAX_CHARS))
    return parts


def other_chunks(text: str):
    """Chunk C/asm/linker/script by blank-line blocks; heading = nearby function/label/line."""
    lines = text.splitlines()
    n = len(lines)
    blocks = []  # (start, end) inclusive
    i = 0
    while i < n:
        while i < n and not lines[i].strip():
            i += 1
        if i >= n:
            break
        j = i
        while j < n and lines[j].strip():
            j += 1
        blocks.append((i, j - 1))
        i = j
    if not blocks:
        return []
    parts = []
    cur_start = blocks[0][0]
    cur_end = blocks[0][1]
    for b_start, b_end in blocks[1:]:
        if (b_end - cur_start + 1) <= OTHER_MAX_LINES:
            cur_end = b_end
        else:
            parts.append((cur_start, cur_end))
            cur_start, cur_end = b_start, b_end
    parts.append((cur_start, cur_end))
    out = []
    for start, end in parts:
        seg = lines[start:end + 1]
        heading = ""
        for ln in seg:
            s = ln.strip()
            if not s or s.startswith(("//", "#", "/*", "*", ".section", ".text")):
                continue
            heading = s
            break
        if not heading:
            heading = "(code)"
        out.extend(_split_long(seg, start, _clean_heading(heading), OTHER_MAX_LINES, BLOCK_MAX_CHARS))
    return out


def chunk_code(rel: str, text: str):
    """Return chunk dicts for one code file."""
    if Path(rel).suffix == ".rs":
        raw = rust_chunks(text)
    else:
        raw = other_chunks(text)
    out = []
    for heading, start, end, body in raw:
        if not body.strip():
            continue
        out.append({
            "heading": heading,
            "anchor": f"L{start + 1}-L{end + 1}",
            "text": body,
            "start_line": start + 1,
            "end_line": end + 1,
        })
    return out
