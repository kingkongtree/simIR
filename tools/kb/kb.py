#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Local knowledge base (RAG baseline) for simIR.

Stdlib only. Mixed corpus (Markdown docs + Rust/C/asm/scripts) -> chunks -> SQLite FTS5
index -> BM25 query with metadata filters and line/heading citations. Code is indexed with
exact line ranges (path#Lstart-Lend); docs use path#section anchors. Sources are truth; the
index is derived and gitignored.

Usage:
  python3 tools/kb/kb.py ingest
  python3 tools/kb/kb.py query "typed decoder" --kind architecture --limit 5
  python3 tools/kb/kb.py query "decode_imm" --kind code --lang rust --limit 5
  python3 tools/kb/kb.py query "test exit code" --crate machine
  python3 tools/kb/kb.py stats
  python3 tools/kb/kb.py list
  python3 tools/kb/kb.py eval [--min 0.8]
Global: --root DIR (repo root), --db FILE (index path).
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import sqlite3
import sys
import time
from pathlib import Path

from codeindex import chunk_code, code_crate, code_lang, iter_code
import knowledge

ROOT_DEFAULT = Path(__file__).resolve().parents[2]
CORPUS_ROOTS = ["README.md", "TODO.md", "src/rust/README.md", "tests/README.md", "tools/kb/README.md", "docs"]
EXCLUDE_RE = re.compile(r"(^|/)(\.git|target|temps|toolchain|logs|evidence|assets|vendor|__pycache__)(/|$)")
SKIP_NAMES = {"index.sqlite", "index.sqlite-journal", "index.sqlite-wal", "index.sqlite-shm"}
HEADING_RE = re.compile(r"^(#{1,6})\s+(.+?)\s*$")
FENCE_RE = re.compile(r"^\s*(~~~|\x60\x60\x60)")

TRACK_WORDS = {
    "isa": ["isa", "rv64", "decoder", "instruction", "csr", "extension", "rvc", "pmp", "mmu", "hart", "trap", "execute", "decode"],
    "ir": ["ir", "cfg", "ssa", "lift"],
    "timing": ["timing", "pipeline", "cache", "perf", "ipc", "cpi", "amat", "hazard"],
    "system": ["system", "device", "bus", "checkpoint", "boot", "linux", "smp", "plic", "clint", "uart", "machine", "elf", "memory", "fabric", "test-exit"],
    "tests": ["test", "oracle", "qemu", "workload", "coverage", "differential", "gate", "negative"],
    "kb": ["knowledge", "rag", "kb", "glossary", "reading", "reference"],
    "cli": ["cli", "config", "script", "command", "simir", "simctl", "dump"],
}


def die(msg: str, code: int = 2) -> "NoReturn":
    print("kb: " + msg, file=sys.stderr)
    raise SystemExit(code)


def slug(text: str) -> str:
    s = re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")
    return s[:64] or "section"


def parse_front_matter(text: str):
    if not text.startswith("---"):
        return {}, text
    lines = text.splitlines()
    if lines[0].strip() != "---":
        return {}, text
    end = None
    for i in range(1, len(lines)):
        if lines[i].strip() == "---":
            end = i
            break
    if end is None:
        return {}, text
    meta = {}
    for line in lines[1:end]:
        if ":" not in line or line.lstrip().startswith("#"):
            continue
        k, v = line.split(":", 1)
        k, v = k.strip(), v.strip()
        if v.startswith("[") and v.endswith("]"):
            meta[k] = [x.strip().strip("'\"") for x in v[1:-1].split(",") if x.strip()]
        else:
            meta[k] = v.strip("'\"")
    return meta, "\n".join(lines[end + 1:])


def infer_kind(path: str) -> str:
    p = path.replace("\\", "/")
    if p.startswith("docs/dev/"):
        return "architecture"
    if p.startswith("docs/adr/"):
        return "adr"
    if p == "docs/ISA.md":
        return "isa"
    return "doc"


def infer_audience(path: str, kind: str):
    if kind == "code":
        return ["developer"]
    return ["user", "developer"]


def infer_tracks(path: str, text: str, meta: dict):
    if "tracks" in meta:
        return meta["tracks"] if isinstance(meta["tracks"], list) else [meta["tracks"]]
    p = path.replace("\\", "/").lower()
    found = []
    for track, words in TRACK_WORDS.items():
        if any(w in p for w in words):
            found.append(track)
    if not found:
        low = text.lower()
        for track, words in TRACK_WORDS.items():
            if sum(1 for w in words if w in low) >= 2:
                found.append(track)
    return sorted(set(found)) or ["general"]


def infer_tags(path: str, kind: str):
    tags = [kind]
    parts = [x for x in Path(path).with_suffix("").parts if x not in (".", "")]
    for part in parts[-2:]:
        if part.lower() not in ("readme", "docs"):
            tags.append(part.lower())
    return sorted(set(tags))


def iter_corpus(root: Path):
    out = []
    for rel in CORPUS_ROOTS:
        p = root / rel
        if p.is_file():
            if p.suffix == ".md":
                out.append(rel)
            continue
        if not p.is_dir():
            continue
        for dirpath, dirnames, filenames in os.walk(p):
            dirnames[:] = [d for d in dirnames if d not in (".git", "target", "temps", "toolchain", "logs", "evidence", "assets", "vendor", "__pycache__")]
            for fn in sorted(filenames):
                if not fn.endswith(".md") or fn in SKIP_NAMES:
                    continue
                full = Path(dirpath) / fn
                relp = full.relative_to(root).as_posix()
                if EXCLUDE_RE.search(relp):
                    continue
                out.append(relp)
    return sorted(set(out))


def split_chunks(text: str, title: str):
    """Split markdown by headings, respecting fences; return [(heading_path, anchor, body)]."""
    lines = text.splitlines()
    chunks = []
    stack = []  # (level, heading)
    cur_heading = title
    cur_anchor = slug(title)
    cur_lines = []
    in_fence = False
    fence = ""
    seen_heading = False

    def flush():
        nonlocal cur_lines
        body = "\n".join(cur_lines).strip()
        if body:
            # split overly long bodies on blank lines
            if len(body) > 1600:
                parts, buf = [], []
                for para in re.split(r"\n\s*\n", body):
                    if buf and sum(len(x) + 2 for x in buf) + len(para) > 1600:
                        parts.append("\n\n".join(buf))
                        buf = []
                    buf.append(para)
                if buf:
                    parts.append("\n\n".join(buf))
                for idx, part in enumerate(parts):
                    anchor = cur_anchor if idx == 0 else f"{cur_anchor}-{idx + 1}"
                    chunks.append((cur_heading, anchor, part.strip()))
            else:
                chunks.append((cur_heading, cur_anchor, body))
        cur_lines = []

    for line in lines:
        if FENCE_RE.match(line):
            token = line.strip()[:3]
            if not in_fence:
                in_fence, fence = True, token
            elif token == fence:
                in_fence, fence = False, ""
        m = None if in_fence else HEADING_RE.match(line)
        if m:
            flush()
            level, htext = len(m.group(1)), m.group(2).strip()
            if level == 1 and not seen_heading:
                seen_heading = True
                cur_heading, cur_anchor = htext, slug(htext)
                continue
            while stack and stack[-1][0] >= level:
                stack.pop()
            stack.append((level, htext))
            cur_heading = " / ".join(x[1] for x in stack)
            cur_anchor = slug(htext)
            cur_lines = [line]
        else:
            cur_lines.append(line)
    flush()
    return chunks


def load_docs(root: Path):
    docs, chunks = [], []
    for rel in iter_corpus(root):
        p = root / rel
        try:
            raw = p.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        meta, body = parse_front_matter(raw)
        m = re.search(r"^#\s+(.+)$", body, re.M)
        title = meta.get("title") or (m.group(1).strip() if m else p.stem)
        kind = meta.get("kind") or infer_kind(rel)
        audience = meta.get("audience") or infer_audience(rel, kind)
        if isinstance(audience, str):
            audience = [audience]
        tracks = infer_tracks(rel, body, meta)
        tags = meta.get("tags") or infer_tags(rel, kind)
        if isinstance(tags, str):
            tags = [tags]
        status = meta.get("status") or "active"
        updated = meta.get("updated") or ""
        doc = {
            "path": rel, "title": title, "kind": kind,
            "audience": ",".join(audience), "tracks": ",".join(tracks),
            "tags": ",".join(tags), "status": status, "updated": updated,
            "lang": "", "crate": "",
            "sha256": hashlib.sha256(raw.encode("utf-8")).hexdigest(),
            "mtime": p.stat().st_mtime,
        }
        docs.append(doc)
        for heading, anchor, body_text in split_chunks(body, title):
            chunks.append({"path": rel, "doc_title": title, "kind": kind,
                           "audience": doc["audience"], "tracks": doc["tracks"],
                           "tags": doc["tags"], "heading": heading,
                           "anchor": anchor, "text": body_text,
                           "lang": "", "crate": "", "start_line": 0, "end_line": 0,
                           "status": doc["status"]})
    for rel in iter_code(root):
        full = root / rel
        try:
            raw = full.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        lang = code_lang(rel)
        crate = code_crate(rel)
        tracks = infer_tracks(rel, raw, {})
        tags = sorted({"code", lang, crate, Path(rel).suffix.lstrip(".") or "code"})
        doc = {
            "path": rel, "title": rel, "kind": "code",
            "audience": "developer,agent", "tracks": ",".join(tracks),
            "tags": ",".join(tags), "status": "active", "updated": "",
            "lang": lang, "crate": crate,
            "sha256": hashlib.sha256(raw.encode("utf-8")).hexdigest(),
            "mtime": full.stat().st_mtime,
        }
        docs.append(doc)
        for c in chunk_code(rel, raw):
            chunks.append({"path": rel, "doc_title": rel, "kind": "code",
                           "audience": doc["audience"], "tracks": doc["tracks"],
                           "tags": doc["tags"], "heading": c["heading"],
                           "anchor": c["anchor"], "text": c["text"],
                           "lang": lang, "crate": crate,
                           "start_line": c["start_line"], "end_line": c["end_line"],
                           "status": doc["status"]})
    return docs, chunks


def connect(db: Path):
    db.parent.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(str(db))
    con.row_factory = sqlite3.Row
    return con


def cmd_ingest(args, root: Path, db: Path, quiet=False):
    docs, chunks = load_docs(root)
    tmp = db.with_suffix(db.suffix + ".tmp")
    if tmp.exists():
        tmp.unlink()
    con = connect(tmp)
    con.executescript("""
    CREATE TABLE docs (
      id INTEGER PRIMARY KEY, path TEXT UNIQUE, title TEXT, kind TEXT,
      audience TEXT, tracks TEXT, tags TEXT, status TEXT, updated TEXT,
      lang TEXT, crate TEXT, sha256 TEXT, mtime REAL
    );
    CREATE TABLE chunks (
      id INTEGER PRIMARY KEY, doc_path TEXT, title TEXT, kind TEXT,
      audience TEXT, tracks TEXT, tags TEXT, heading TEXT, anchor TEXT, body TEXT,
      lang TEXT, crate TEXT, start_line INTEGER, end_line INTEGER
    );
    CREATE VIRTUAL TABLE chunks_fts USING fts5(
      body, heading, title, doc_path UNINDEXED, kind UNINDEXED,
      tracks UNINDEXED, audience UNINDEXED, tags UNINDEXED, anchor UNINDEXED,
      lang UNINDEXED, crate UNINDEXED, status UNINDEXED, chunk_id UNINDEXED, tokenize='unicode61'
    );
    CREATE TABLE doc_meta (
      path TEXT PRIMARY KEY, title TEXT, kind TEXT, audience TEXT, prerequisites TEXT,
      tags TEXT, validation_commands TEXT, anchors TEXT, source TEXT, license TEXT,
      version TEXT, sha256 TEXT
    );
    CREATE TABLE external_refs (
      id TEXT PRIMARY KEY, title TEXT, domain TEXT, version TEXT, url TEXT,
      license TEXT, source TEXT, notes TEXT
    );
    CREATE TABLE recipes (
      id TEXT PRIMARY KEY, title TEXT, audience TEXT, prerequisites TEXT,
      validation TEXT, path TEXT, data TEXT
    );
    """)
    idmap = {}
    for i, d in enumerate(docs, 1):
        con.execute(
            "INSERT INTO docs(id,path,title,kind,audience,tracks,tags,status,updated,lang,crate,sha256,mtime) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
            (i, d["path"], d["title"], d["kind"], d["audience"], d["tracks"], d["tags"], d["status"], d["updated"], d.get("lang", ""), d.get("crate", ""), d["sha256"], d["mtime"]),
        )
        idmap[d["path"]] = i
    for i, c in enumerate(chunks, 1):
        con.execute(
            "INSERT INTO chunks(id,doc_path,title,kind,audience,tracks,tags,heading,anchor,body,lang,crate,start_line,end_line) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            (i, c["path"], c["doc_title"], c["kind"], c["audience"], c["tracks"], c["tags"], c["heading"], c["anchor"], c["text"], c.get("lang", ""), c.get("crate", ""), c.get("start_line", 0), c.get("end_line", 0)),
        )
        con.execute(
            "INSERT INTO chunks_fts(rowid,body,heading,title,doc_path,kind,tracks,audience,tags,anchor,lang,crate,status,chunk_id) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            (i, c["text"], c["heading"], c["doc_title"], c["path"], c["kind"], c["tracks"], c["audience"], c["tags"], c["anchor"], c.get("lang", ""), c.get("crate", ""), c.get("status", "active"), i),
        )
    version = knowledge.workspace_version(root) if (root / knowledge.CARGO_PATH).exists() else "0.0.0"
    for d in docs:
        rel = d["path"]
        if not rel.endswith(".md") or not (root / rel).exists():
            continue
        try:
            meta = knowledge.doc_metadata(root, rel, version)
        except OSError:
            continue
        con.execute(
            "INSERT OR REPLACE INTO doc_meta(path,title,kind,audience,prerequisites,tags,validation_commands,anchors,source,license,version,sha256) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
            (meta["path"], meta["title"], meta["kind"], json.dumps(meta["audience"]),
             json.dumps(meta["prerequisites"]), json.dumps(meta["tags"]),
             json.dumps(meta["validation_commands"]), json.dumps(meta["anchors"]),
             meta["source"], meta["license"], meta["version"], meta["sha256"]),
        )
    try:
        refs = knowledge.load_external_refs(root)
    except Exception:
        refs = []
    for ref in refs:
        con.execute(
            "INSERT OR REPLACE INTO external_refs(id,title,domain,version,url,license,source,notes) VALUES(?,?,?,?,?,?,?,?)",
            (str(ref.get("id", "")), str(ref.get("title", "")), str(ref.get("domain", "")),
             str(ref.get("version", "")), str(ref.get("url", "")), str(ref.get("license", "")),
             str(ref.get("source", "")), str(ref.get("notes", ""))),
        )
    try:
        recipes = knowledge.load_recipes(root)
    except Exception:
        recipes = []
    for recipe in recipes:
        con.execute(
            "INSERT OR REPLACE INTO recipes(id,title,audience,prerequisites,validation,path,data) VALUES(?,?,?,?,?,?,?)",
            (str(recipe.get("id", "")), str(recipe.get("title", "")), str(recipe.get("audience", "")),
             json.dumps(recipe.get("prerequisites", [])), json.dumps(recipe.get("validation", [])),
             str(recipe.get("_source", "")), json.dumps(recipe, ensure_ascii=False)),
        )
    con.commit()
    con.execute("INSERT INTO chunks_fts(chunks_fts) VALUES('optimize')")
    con.commit()
    con.close()
    os.replace(tmp, db)
    if not quiet:
        print(f"[kb] indexed {len(docs)} docs, {len(chunks)} chunks -> {db}")
    return len(docs), len(chunks)


def fts_query(q: str) -> str:
    """Base FTS5 term expansion: tokenize and quote; identical to the historical
    behavior so existing eval questions keep their exact hit ordering."""
    terms = [t for t in re.findall(r"[A-Za-z0-9_./+-]+", q) if any(c.isalnum() for c in t)]
    if not terms:
        die("empty query (no searchable terms)")
    seen, parts = set(), []
    for t in terms:
        tl = t.lower()
        if tl in seen or tl in ("and", "or", "not", "the", "a", "an", "of", "to", "in", "is", "for", "on", "with", "vs", "via"):
            continue
        seen.add(tl)
        parts.append('"' + t.replace('"', '') + '"')
    if not parts:
        parts = ['"' + terms[0].replace('"', '') + '"']
    return " OR ".join(parts)


def fts_query_expanded(q: str) -> str:
    """Fallback expansion (used only when the base query finds nothing): plural
    stemming plus curated domain synonyms, so boundary/extreme/compatibility
    phrasing still reaches the right chunks."""
    terms = [t for t in re.findall(r"[A-Za-z0-9_./+-]+", q) if any(c.isalnum() for c in t)]
    if not terms:
        die("empty query (no searchable terms)")
    seen, parts = set(), []
    for t in terms:
        tl = t.lower()
        if tl in seen or tl in ("and", "or", "not", "the", "a", "an", "of", "to", "in", "is", "for", "on", "with", "vs", "via"):
            continue
        variants = [tl]
        stem = plural_stem(tl)
        if stem != tl:
            variants.append(stem)
        variants.extend(SYNONYMS.get(tl) or SYNONYMS.get(plural_stem(tl), ()))
        for v in dict.fromkeys(variants):
            if v in seen:
                continue
            seen.add(v)
            parts.append('"' + v.replace('"', '') + '"')
    if not parts:
        parts = ['"' + terms[0].replace('"', '') + '"']
    return " OR ".join(parts)


def plural_stem(t: str) -> str:
    """Lightweight English plural fold: drives->drive, boxes->box, kernels->kernel."""
    if len(t) > 4 and t.endswith("ies"):
        return t[:-3] + "y"
    if len(t) > 4 and t.endswith("ses"):
        return t[:-2]
    if len(t) > 3 and t.endswith("s") and not t.endswith("ss"):
        return t[:-1]
    return t


SYNONYMS = {
    "gemm": ("gemm", "matmul", "matrix"),
    "matmul": ("gemm", "matmul", "matrix"),
    "matvec": ("matvec", "gemm", "matrix"),
    "conv": ("conv", "convolution", "kernel"),
    "convolution": ("conv", "convolution", "kernel"),
    "transformer": ("transformer", "attention", "mlp"),
    "attention": ("attention", "transformer", "softmax"),
    "softmax": ("softmax", "attention"),
    "kvm": ("kvm", "virtualization", "virtual"),
    "virtualization": ("kvm", "virtualization", "virtual"),
    "smp": ("smp", "multi", "hart"),
    "multihart": ("smp", "multi", "hart"),
    "workload": ("workload", "gate", "workloads"),
    "rootfs": ("rootfs", "initramfs", "filesystem"),
    "freestanding": ("freestanding", "nostdlib", "libc"),
    "oracle": ("oracle", "qemu"),
    "qemu": ("qemu", "oracle"),
    "checksum": ("checksum", "fnv", "marker"),
    "marker": ("marker", "checksum", "stop"),
    "vector": ("vector", "rvv", "simd"),
    "rvv": ("rvv", "vector"),
    "crypto": ("crypto", "sha", "x25519", "sha256"),
    "profile": ("profile", "isa", "profiles"),
    "extension": ("extension", "isa", "extensions"),
    "timing": ("timing", "pipeline", "cycle"),
    "pipeline": ("pipeline", "timing"),
    "cache": ("cache", "tlb", "lru"),
    "tlb": ("tlb", "cache", "mmu"),
    "interrupt": ("interrupt", "irq", "plic", "imsic", "aplic"),
    "register": ("register", "csr", "registers"),
    "board": ("board", "preset", "boards"),
    "device": ("device", "peripheral", "devices"),
    "budget": ("budget", "limit", "line"),
    "markdown": ("markdown", "docs", "documentation"),
    "anchor": ("anchor", "link", "heading"),
    "documentation": ("docs", "documentation", "markdown", "doc"),
    "docs": ("docs", "documentation", "markdown"),
    "emulator": ("qemu", "oracle", "emulator"),
    "emulation": ("qemu", "emulation"),
    "snapshot": ("checkpoint", "snapshot"),
    "checkpoint": ("checkpoint", "snapshot", "checkpointing"),
    "checkpointing": ("checkpoint", "snapshot"),
    "firmware": ("opensbi", "firmware", "bios"),
    "profiler": ("perf", "performance", "profiler"),
    "profiling": ("perf", "performance", "profiling"),
    "tracing": ("trace", "tracing"),
    "processor": ("hart", "cpu", "processor"),
    "compiler": ("llvm", "clang", "compiler"),
    "configuration": ("config", "configuration"),
    "config": ("config", "configuration"),
    "configured": ("config", "configured"),
    "checker": ("check", "gate", "checker"),
    "option": ("option", "options"),
    "instruction": ("instruction", "opcode", "insn"),
    "opcode": ("opcode", "instruction"),
    "encoding": ("encode", "encoding", "decoder"),
    "decoding": ("decode", "decoding", "decoder"),
    "decode": ("decode", "decoding"),
    "encode": ("encode", "encoding"),
    "cpu": ("hart", "cpu", "core"),
    "core": ("hart", "core", "cpu"),
    "guest": ("guest", "vm", "virtual"),
    "vm": ("guest", "vm", "virtual"),
    "trace": ("trace", "tracing", "log"),
    "counter": ("counter", "counters"),
    "metric": ("metric", "metrics"),
    "metrics": ("metric", "metrics"),
    "report": ("report", "summary"),
    "summary": ("summary", "report"),
    "loader": ("loader", "load", "boot"),
    "booting": ("boot", "booting"),
    "flags": ("option", "flags"),
    "switches": ("option", "switches"),
}


def like_pattern(value: str) -> str:
    """Escape LIKE wildcards; pair with ESCAPE '!'."""
    return "%" + value.replace("!", "!!").replace("%", "!%").replace("_", "!_") + "%"


def _filter_clauses(args):
    """Build the shared metadata filter clause list for lexical and hybrid queries."""
    where, params = [], []
    if getattr(args, "kind", None):
        where.append("kind = ?"); params.append(args.kind)
    if getattr(args, "audience", None):
        where.append("audience LIKE ? ESCAPE '!'"); params.append(like_pattern(args.audience))
    if getattr(args, "track", None):
        where.append("tracks LIKE ? ESCAPE '!'"); params.append(like_pattern(args.track))
    if getattr(args, "status", None):
        where.append("status = ?"); params.append(args.status)
    if getattr(args, "tag", None):
        where.append("tags LIKE ? ESCAPE '!'"); params.append(like_pattern(args.tag))
    if getattr(args, "path", None):
        where.append("doc_path LIKE ? ESCAPE '!'"); params.append(args.path.replace("!", "!!").replace("%", "!%").replace("_", "!_") + "%")
    if getattr(args, "lang", None):
        where.append("lang = ?"); params.append(args.lang)
    if getattr(args, "crate", None):
        where.append("crate = ?"); params.append(args.crate)
    return where, params


def _hybrid_rows(con, match, args, limit):
    where, params = _filter_clauses(args)
    sql = ("SELECT chunk_id, doc_path, title, heading, anchor, kind, tracks, audience, tags, lang, crate, "
           "snippet(chunks_fts, 0, '[', ']', '...', 16) AS snip, "
           "bm25(chunks_fts, 1.0, 4.0, 6.0) AS score "
           "FROM chunks_fts WHERE " + " AND ".join(["chunks_fts MATCH ?"] + where) +
           " ORDER BY score LIMIT ?")
    return con.execute(sql, [match] + params + [limit]).fetchall()


def hybrid_query(db: Path, q: str, args):
    """Optional hybrid retrieval: fuse lexical BM25 with the expanded synonym/stem list
    by reciprocal rank. Citations keep the same path#anchor format."""
    con = connect(db)
    try:
        limit = max(1, min(int(getattr(args, "limit", 8)), 50))
        pool = min(50, max(limit, limit * 4))
        base = _hybrid_rows(con, fts_query(q), args, pool)
        expanded = _hybrid_rows(con, fts_query_expanded(q), args, pool)
        # Expanded-list weight 0.70 keeps the lexical ranking dominant while letting the
        # synonym/stem expansion lift paraphrase queries; the main corpus stays at 100%
        # accuracy in both modes and citations keep the same path#anchor form.
        fused = {}
        for rows, weight in ((base, 1.0), (expanded, 0.70)):
            for rank, r in enumerate(rows, 1):
                key = r["chunk_id"]
                if key not in fused:
                    fused[key] = {"row": r, "score": 0.0}
                fused[key]["score"] += weight / (60 + rank)
        ranked = sorted(fused.values(), key=lambda item: (-item["score"], item["row"]["chunk_id"]))[:limit]
        out = []
        for item in ranked:
            r = item["row"]
            entry = {
                "score": round(item["score"], 4),
                "path": r["doc_path"], "anchor": r["anchor"],
                "citation": f"{r['doc_path']}#{r['anchor']}",
                "title": r["title"], "heading": r["heading"],
                "kind": r["kind"], "tracks": r["tracks"],
                "audience": r["audience"], "tags": r["tags"],
                "lang": r["lang"], "crate": r["crate"],
                "snippet": re.sub(r"\s+", " ", r["snip"]).strip(),
            }
            if getattr(args, "full", False):
                row = con.execute("SELECT body FROM chunks WHERE id = ?", (r["chunk_id"],)).fetchone()
                entry["text"] = row["body"] if row else ""
            out.append(entry)
        return out
    finally:
        con.close()


def run_query(db: Path, q: str, args):
    if not db.exists():
        die("index missing; run: scripts/kb.sh ingest")
    if getattr(args, "hybrid", False):
        return hybrid_query(db, q, args)
    con = connect(db)
    match = fts_query(q)
    where, params = ["chunks_fts MATCH ?"], [match]
    if getattr(args, "kind", None):
        where.append("kind = ?"); params.append(args.kind)
    if getattr(args, "audience", None):
        where.append("audience LIKE ? ESCAPE '!'") ; params.append(like_pattern(args.audience))
    if getattr(args, "track", None):
        where.append("tracks LIKE ? ESCAPE '!'"); params.append(like_pattern(args.track))
    if getattr(args, "status", None):
        where.append("status = ?"); params.append(args.status)
    if getattr(args, "tag", None):
        where.append("tags LIKE ? ESCAPE '!'"); params.append(like_pattern(args.tag))
    if getattr(args, "path", None):
        where.append("doc_path LIKE ? ESCAPE '!'"); params.append(args.path.replace("!", "!!").replace("%", "!%").replace("_", "!_") + "%")
    if getattr(args, "lang", None):
        where.append("lang = ?"); params.append(args.lang)
    if getattr(args, "crate", None):
        where.append("crate = ?"); params.append(args.crate)
    limit = max(1, min(int(getattr(args, "limit", 8)), 50))
    sql = ("SELECT chunk_id, doc_path, title, heading, anchor, kind, tracks, audience, tags, lang, crate, "
           "snippet(chunks_fts, 0, '[', ']', '...', 16) AS snip, "
           "bm25(chunks_fts, 1.0, 4.0, 6.0) AS score "
           "FROM chunks_fts WHERE " + " AND ".join(where) +
           " ORDER BY score LIMIT ?")
    params.append(limit)
    rows = con.execute(sql, params).fetchall()
    if not rows and not any(getattr(args, k) for k in
                            ("kind", "audience", "track", "status", "tag", "path", "lang", "crate")):
        # Fallback expansion: stem + synonyms, used only when the base query
        # finds nothing, so existing hit ordering is never perturbed.
        where, params = ["chunks_fts MATCH ?"], [fts_query_expanded(q)]
        if getattr(args, "kind", None):
            where.append("kind = ?"); params.append(args.kind)
        if getattr(args, "audience", None):
            where.append("audience LIKE ? ESCAPE '!'"); params.append(like_pattern(args.audience))
        if getattr(args, "track", None):
            where.append("tracks LIKE ? ESCAPE '!'"); params.append(like_pattern(args.track))
        if getattr(args, "status", None):
            where.append("status = ?"); params.append(args.status)
        if getattr(args, "tag", None):
            where.append("tags LIKE ? ESCAPE '!'"); params.append(like_pattern(args.tag))
        if getattr(args, "path", None):
            where.append("doc_path LIKE ? ESCAPE '!'"); params.append(args.path.replace("!", "!!").replace("%", "!%").replace("_", "!_") + "%")
        if getattr(args, "lang", None):
            where.append("lang = ?"); params.append(args.lang)
        if getattr(args, "crate", None):
            where.append("crate = ?"); params.append(args.crate)
        sql = ("SELECT chunk_id, doc_path, title, heading, anchor, kind, tracks, audience, tags, lang, crate, "
               "snippet(chunks_fts, 0, '[', ']', '...', 16) AS snip, "
               "bm25(chunks_fts, 1.0, 4.0, 6.0) AS score "
               "FROM chunks_fts WHERE " + " AND ".join(where) +
               " ORDER BY score LIMIT ?")
        params.append(limit)
        rows = con.execute(sql, params).fetchall()
    out = []
    for r in rows:
        item = {
            "score": round(float(r["score"]), 4),
            "path": r["doc_path"], "anchor": r["anchor"],
            "citation": f"{r['doc_path']}#{r['anchor']}",
            "title": r["title"], "heading": r["heading"],
            "kind": r["kind"], "tracks": r["tracks"],
            "audience": r["audience"], "tags": r["tags"],
            "lang": r["lang"], "crate": r["crate"],
            "snippet": re.sub(r"\s+", " ", r["snip"]).strip(),
        }
        if getattr(args, "full", False):
            row = con.execute("SELECT body FROM chunks WHERE id = ?", (r["chunk_id"],)).fetchone()
            item["text"] = row["body"] if row else ""
        out.append(item)
    con.close()
    return out


def cmd_query(args, root: Path, db: Path):
    if not args.query:
        die("query text required")
    hits = run_query(db, " ".join(args.query), args)
    if not hits:
        if args.json:
            print("[]")
        else:
            print("[kb] no hits")
        return 1
    if args.json:
        print(json.dumps(hits, ensure_ascii=False, indent=2))
        return 0
    for i, h in enumerate(hits, 1):
        print(f"{i}. [{h['kind']}] {h['title']} — {h['citation']}")
        print(f"   {h['snippet']}")
        if args.full and h.get("text"):
            print("   ---")
            for line in h["text"].splitlines():
                print("   " + line)
    print(f"[kb] {len(hits)} hits")
    return 0


def cmd_stats(args, root: Path, db: Path):
    if not db.exists():
        die("index missing; run: scripts/kb.sh ingest")
    con = connect(db)
    docs = con.execute("SELECT COUNT(*) FROM docs").fetchone()[0]
    chunks = con.execute("SELECT COUNT(*) FROM chunks").fetchone()[0]
    print(f"docs: {docs}  chunks: {chunks}  db: {db}")
    print("by kind:")
    for r in con.execute("SELECT kind, COUNT(*) n FROM docs GROUP BY kind ORDER BY n DESC"):
        print(f"  {r['kind']:<14} {r['n']}")
    print("by language:")
    for r in con.execute("SELECT lang, COUNT(*) n FROM docs WHERE kind = 'code' GROUP BY lang ORDER BY n DESC"):
        print(f"  {r['lang']:<14} {r['n']}")
    print("by track:")
    counts = {}
    for r in con.execute("SELECT tracks FROM docs"):
        for t in (r["tracks"] or "").split(","):
            if t:
                counts[t] = counts.get(t, 0) + 1
    for k in sorted(counts, key=lambda x: -counts[x]):
        print(f"  {k:<14} {counts[k]}")
    con.close()
    return 0


def cmd_list(args, root: Path, db: Path):
    if not db.exists():
        die("index missing; run: scripts/kb.sh ingest")
    con = connect(db)
    for r in con.execute("SELECT path, kind, title FROM docs ORDER BY path"):
        print(f"{r['path']}\t{r['kind']}\t{r['title']}")
    con.close()
    return 0


def valid_citation(root: Path, row, line_cache: dict) -> str:
    """Return an error string if a hit citation is malformed/missing, else empty."""
    path = row["path"]
    p = root / path
    if not p.is_file():
        return f"missing path {path}"
    if row["kind"] == "code":
        m = re.match(r"^L(\d+)-L(\d+)$", row["anchor"] or "")
        if not m:
            return f"bad code anchor {path}#{row['anchor']}"
        start, end = int(m.group(1)), int(m.group(2))
        if start < 1 or end < start:
            return f"bad line range {path}#{row['anchor']}"
        if path not in line_cache:
            line_cache[path] = len(p.read_text(encoding="utf-8", errors="replace").splitlines())
        if end > line_cache[path]:
            return f"line range beyond EOF {path}#{row['anchor']} (lines={line_cache[path]})"
        return ""
    if not row["anchor"]:
        return f"empty anchor {path}"
    return ""


def cmd_eval(args, root: Path, db: Path):
    qfile = Path(args.queries) if getattr(args, "queries", None) else root / "tools/kb/eval/questions.json"
    if not qfile.exists():
        die(f"missing {qfile}")
    data = json.loads(qfile.read_text(encoding="utf-8"))
    items = data if isinstance(data, list) else data.get("questions", [])
    total = hits = invalid_total = 0
    mrr_sum = 0.0
    results = []
    tag_stats: dict[str, tuple[int, int]] = {}
    line_cache = {}
    for item in items:
        q = item.get("question", "")
        ns = argparse.Namespace(limit=item.get("top_k", 5), kind=None, audience=None, track=None,
                                status=None, tag=None, path=None, lang=None, crate=None, full=False,
                                hybrid=bool(getattr(args, "hybrid", False)))
        for k, v in (item.get("filters") or {}).items():
            setattr(ns, k, v)
        rows = run_query(db, q, ns)
        valid, invalid, seen = [], [], set()
        for r in rows:
            err = valid_citation(root, r, line_cache)
            if err:
                invalid.append(err)
                continue
            if r["citation"] in seen:
                continue
            seen.add(r["citation"])
            valid.append(r)
        got = [r["path"] for r in valid]
        expect = item.get("expect_paths", [])
        if item.get("expect_empty"):
            ok = len(rows) == 0
        elif expect:
            ok = any(p in got for p in expect)
        else:
            ok = bool(valid)
        if getattr(args, "strict_citations", False) and invalid:
            ok = False
        rank = next((i for i, p in enumerate(got, 1) if p in expect), None)
        if rank:
            mrr_sum += 1.0 / rank
        total += 1
        invalid_total += len(invalid)
        hits += 1 if ok else 0
        results.append({"id": item.get("id"), "ok": ok, "got": got, "expect": expect,
                        "invalid": invalid, "rank": rank, "tags": item.get("tags", [])})
        if not args.json:
            print(("PASS" if ok else "FAIL") + f" {item.get('id', '?')}: {q}")
            print("   got: " + (", ".join(got[:5]) if got else "(no hits)"))
            if invalid:
                print("   invalid citations: " + "; ".join(invalid[:3]))
            if not ok:
                if item.get("expect_empty"):
                    print("   expected no hits")
                else:
                    print("   expected one of: " + ", ".join(expect))
    acc = hits / total if total else 0.0
    mrr = mrr_sum / total if total else 0.0
    for r in results:
        for tag in r.get("tags", []):
            p, t = tag_stats.get(tag, (0, 0))
            tag_stats[tag] = (p + (1 if r["ok"] else 0), t + 1)
    if args.json:
        print(json.dumps({"hits": hits, "total": total, "accuracy": round(acc, 3),
                          "mrr": round(mrr, 3), "hybrid": bool(getattr(args, "hybrid", False)),
                          "strict_citations": bool(getattr(args, "strict_citations", False)),
                          "invalid_citations": invalid_total,
                          "tags": {tag: {"hits": p, "total": t} for tag, (p, t) in sorted(tag_stats.items())},
                          "results": results}, ensure_ascii=False, indent=2))
    else:
        print(f"[kb] eval: {hits}/{total} = {acc:.0%} metric=mrr={mrr:.3f} hybrid={bool(getattr(args, 'hybrid', False))} invalid_citations={invalid_total}")
        if results:
            for tag in sorted(tag_stats):
                p, t = tag_stats[tag]
                print(f"[kb] tag {tag}: {p}/{t}")
    if getattr(args, "strict_citations", False) and invalid_total:
        return 1
    if args.min is not None and acc < args.min:
        return 1
    return 0



def _open_row_db(db: Path):
    if not db.exists():
        die("index missing; run ingest first")
    con = connect(db)
    return con


def cmd_meta(args, root: Path, db: Path):
    if args.validate:
        con = _open_row_db(db)
        try:
            result = knowledge.validate_doc_metadata(root, con)
        finally:
            con.close()
        if args.json:
            print(json.dumps(result, ensure_ascii=False, indent=2))
        else:
            print(f"[kb] meta validate: {'OK' if result['ok'] else 'FAIL'} docs={result['docs']} version={result['version']}")
            for problem in result["problems"]:
                print(f"[kb] {problem['code']}: {problem['path']} - {problem['message']}")
        return 0 if result["ok"] else 1
    con = _open_row_db(db)
    try:
        if args.path:
            row = con.execute("SELECT * FROM doc_meta WHERE path = ?", (args.path,)).fetchone()
            if row is None:
                die(f"metadata not found for {args.path}", 1)
            meta = _meta_row(row)
            if args.json:
                print(json.dumps(meta, ensure_ascii=False, indent=2))
            else:
                print(f"{meta['path']} audience={','.join(meta['audience'])} version={meta['version']} anchors={len(meta['anchors'])}")
            return 0
        rows = con.execute("SELECT * FROM doc_meta ORDER BY path").fetchall()
    finally:
        con.close()
    metas = [_meta_row(r) for r in rows]
    if args.json:
        print(json.dumps(metas, ensure_ascii=False, indent=2))
    else:
        for meta in metas:
            print(f"{meta['path']}  audience={','.join(meta['audience'])}  anchors={len(meta['anchors'])}  cmd={len(meta['validation_commands'])}")
    return 0


def _meta_row(row) -> dict:
    out = dict(row)
    for key in ("audience", "prerequisites", "tags", "validation_commands", "anchors"):
        out[key] = json.loads(out.get(key) or "[]")
    return out


def cmd_refs(args, root: Path, db: Path):
    if args.validate:
        result = knowledge.validate_external_refs(root)
        if args.json:
            print(json.dumps(result, ensure_ascii=False, indent=2))
        else:
            print(f"[kb] refs validate: {'OK' if result['ok'] else 'FAIL'} refs={result['refs']}")
            for problem in result["problems"]:
                print(f"[kb] {problem['code']}: {problem.get('id', '')} - {problem['message']}")
        return 0 if result["ok"] else 1
    refs = knowledge.load_external_refs(root)
    if args.id:
        match = [r for r in refs if str(r.get("id")) == args.id]
        if not match:
            die(f"external reference not found: {args.id}", 1)
        if args.json:
            print(json.dumps(match[0], ensure_ascii=False, indent=2))
        else:
            r = match[0]
            print(f"{r.get('id')}  version={r.get('version')}  license={r.get('license')}  url={r.get('url')}")
        return 0
    if args.json:
        print(json.dumps({"schema": "simir.external_refs/0.1", "refs": refs}, ensure_ascii=False, indent=2))
    else:
        for r in refs:
            print(f"{r.get('id')}  domain={r.get('domain')}  version={r.get('version')}  license={r.get('license')}")
    return 0


def cmd_recipes(args, root: Path, db: Path):
    if args.action == "validate":
        result = knowledge.validate_recipes(root)
        if args.json:
            print(json.dumps(result, ensure_ascii=False, indent=2))
        else:
            print(f"[kb] recipes validate: {'OK' if result['ok'] else 'FAIL'} recipes={result['recipes']} version={result['version']}")
            for problem in result["problems"]:
                print(f"[kb] {problem['code']}: {problem.get('recipe', '')} - {problem['message']}")
        return 0 if result["ok"] else 1
    recipes = knowledge.load_recipes(root)
    if args.action == "show":
        if not args.target:
            die("recipes show requires an id")
        match = [r for r in recipes if str(r.get("id")) == args.target]
        if not match:
            die(f"recipe not found: {args.target}", 1)
        recipe = dict(match[0])
        recipe["path"] = recipe.pop("_source", "")
        if args.json:
            print(json.dumps(recipe, ensure_ascii=False, indent=2))
        else:
            print(f"{recipe.get('id')}  audience={recipe.get('audience')}  steps={len(recipe.get('steps', []))}")
            for idx, step in enumerate(recipe.get("steps", []), 1):
                print(f"  {idx}. [{step.get('id')}] {step.get('intent')}")
        return 0
    summaries = [knowledge.recipe_summary(r) for r in recipes]
    if args.json:
        print(json.dumps(summaries, ensure_ascii=False, indent=2))
    else:
        for s in summaries:
            print(f"{s['id']}  audience={s['audience']}  validation={len(s['validation'])}  path={s['path']}")
    return 0


def main(argv=None):
    ap = argparse.ArgumentParser(description="simIR knowledge base (FTS5 RAG baseline)")
    ap.add_argument("--root", default=None, help="repo root (default: auto)")
    ap.add_argument("--db", default=None, help="index path (default: ROOT/tools/kb/index.sqlite)")
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("ingest")
    q = sub.add_parser("query")
    q.add_argument("query", nargs="+")
    q.add_argument("--limit", type=int, default=8)
    q.add_argument("--kind"); q.add_argument("--audience"); q.add_argument("--track")
    q.add_argument("--status"); q.add_argument("--tag"); q.add_argument("--path")
    q.add_argument("--lang"); q.add_argument("--crate")
    q.add_argument("--json", action="store_true"); q.add_argument("--full", action="store_true")
    q.add_argument("--hybrid", action="store_true")
    sub.add_parser("stats")
    sub.add_parser("list")
    ev = sub.add_parser("eval")
    ev.add_argument("--min", type=float, default=None)
    ev.add_argument("--json", action="store_true")
    ev.add_argument("--queries", default=None)
    ev.add_argument("--hybrid", action="store_true")
    ev.add_argument("--strict-citations", action="store_true")
    meta = sub.add_parser("meta")
    meta.add_argument("--json", action="store_true")
    meta.add_argument("--path", default=None)
    meta.add_argument("--validate", action="store_true")
    refs = sub.add_parser("refs")
    refs.add_argument("--json", action="store_true")
    refs.add_argument("--id", default=None)
    refs.add_argument("--validate", action="store_true")
    rec = sub.add_parser("recipes")
    rec.add_argument("action", choices=["list", "show", "validate"])
    rec.add_argument("target", nargs="?", default=None)
    rec.add_argument("--json", action="store_true")
    args = ap.parse_args(argv)
    root = Path(args.root).resolve() if args.root else ROOT_DEFAULT
    db = Path(args.db).resolve() if args.db else root / "tools/kb/index.sqlite"
    if args.cmd == "ingest":
        cmd_ingest(args, root, db)
        return 0
    if args.cmd == "query":
        return cmd_query(args, root, db)
    if args.cmd == "stats":
        return cmd_stats(args, root, db)
    if args.cmd == "list":
        return cmd_list(args, root, db)
    if args.cmd == "eval":
        return cmd_eval(args, root, db)
    if args.cmd == "meta":
        return cmd_meta(args, root, db)
    if args.cmd == "refs":
        return cmd_refs(args, root, db)
    if args.cmd == "recipes":
        return cmd_recipes(args, root, db)
    die("unknown command")


if __name__ == "__main__":
    sys.exit(main())
