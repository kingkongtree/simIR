#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Sidecar metadata, external pinned references, and recipe validation for tools/kb.

Stdlib-only. Maintained Markdown carries no front matter; this module derives sidecar
metadata (doc id/path, anchors, audience, prerequisites, tags, validation commands,
version/source/license/sha256) from the maintained documents. External references are a
committed metadata registry with mandatory pins/licenses; recipes are structured executable
contracts validated against backend tool IDs, document anchors, command paths, and version.
"""
from __future__ import annotations

import hashlib
import json
import re
import shlex
from pathlib import Path

RECIPE_SCHEMA = "simir.recipe/0.1"
DOC_LICENSE = "Apache-2.0"
AUDIENCE_LEVELS = ("novice", "customizer", "developer")
EXTERNAL_REFS_PATH = Path("tools/kb/external_refs.json")
RECIPES_DIR = Path("tools/kb/recipes")
CARGO_PATH = Path("src/rust/Cargo.toml")
SCHEMA_PATH = Path("src/rust/trace-view/schema.rs")
VERSION_RE = re.compile(r"^version\s*=\s*\"([^\"]+)\"", re.M)
HEADING_RE = re.compile(r"^(#{1,6})\s+(.+?)\s*$")
FENCE_RE = re.compile(r"^\s*(~~~|```)")
COMMAND_RE = re.compile(r"^(bash|python3|cargo|simir|scripts/kb\.sh)\s+")
ID_RE = re.compile(r"^[a-z0-9][a-z0-9-]*$")
UNPINNED_RE = re.compile(r"^(latest|main|master|head|dev)$", re.I)


def slug(text: str) -> str:
    s = re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")
    return s[:64] or "section"


def workspace_version(root: Path) -> str:
    p = root / CARGO_PATH
    text = p.read_text(encoding="utf-8")
    m = VERSION_RE.search(text)
    if not m:
        raise ValueError(f"workspace version not found in {CARGO_PATH}")
    return m.group(1)


def parse_semver(text: str):
    parts = str(text).split(".")
    if len(parts) != 3 or not all(p.isdigit() for p in parts):
        return None
    return tuple(int(p) for p in parts)


def version_pin_error(pin: str, current: str):
    """Return (code, message) when a recipe minimum version exceeds the workspace version."""
    want = parse_semver(pin)
    have = parse_semver(current)
    if want is None or have is None:
        return ("version_mismatch", f"invalid semver pin {pin!r} vs {current!r}")
    if have < want:
        return ("version_mismatch", f"requires >= {pin}, workspace is {current}")
    return None


def doc_audience(path: str) -> list[str]:
    p = path.replace("\\", "/")
    if p in ("README.md", "README.zh-CN.md", "docs/README.md", "docs/GLOSSARY.md"):
        return ["novice", "customizer", "developer"]
    if p.startswith("docs/adr/") or p.startswith("docs/audits/"):
        return ["developer"]
    if p.startswith("docs/dev/") or p.startswith("docs/performance/"):
        return ["customizer", "developer"]
    if p == "docs/ISA.md":
        return ["customizer", "developer"]
    if p in ("TODO.md", "docs/ISSUES.md", "docs/BASELINES.md"):
        return ["developer"]
    return ["customizer", "developer"]


def doc_prerequisites(path: str) -> list[str]:
    p = path.replace("\\", "/")
    if p.startswith("docs/adr/"):
        return ["docs/adr/README.md", "simir --help"]
    if p.startswith("docs/dev/"):
        return ["README.md", "simir --help"]
    if p.startswith("docs/performance/"):
        return ["docs/performance/README.md", "simir timing"]
    if p.startswith("docs/audits/"):
        return ["docs/ISSUES.md"]
    if p in ("README.md", "README.zh-CN.md"):
        return ["simir --help"]
    if p == "docs/ISA.md":
        return ["README.md"]
    return ["README.md", "docs/README.md"]


def doc_tags(path: str, kind: str) -> list[str]:
    tags = {kind, "doc"}
    parts = [x for x in Path(path).with_suffix("").parts if x not in (".", "docs")]
    for part in parts[-2:]:
        if part not in ("README", "docs"):
            tags.add(part.lower())
    return sorted(tags)


def _split_blocks(text: str):
    """Yield (heading_or_None, line) outside fences and (fence_line) inside fences."""
    in_fence = False
    fence = ""
    for line in text.splitlines():
        if FENCE_RE.match(line):
            token = line.strip()[:3]
            if not in_fence:
                in_fence, fence = True, token
                yield ("fence", "")
                continue
            if token == fence:
                in_fence, fence = False, ""
                yield ("fence", "")
                continue
        if in_fence:
            yield ("code", line)
        else:
            m = HEADING_RE.match(line)
            if m:
                yield ("heading", m.group(2).strip())
            else:
                yield ("text", line)


def extract_anchors(text: str) -> list[str]:
    anchors: list[str] = []
    for kind, value in _split_blocks(text):
        if kind == "heading":
            a = slug(value)
            if a not in anchors:
                anchors.append(a)
    return anchors


def extract_validation_commands(text: str) -> list[str]:
    cmds: list[str] = []
    for kind, value in _split_blocks(text):
        if kind != "code":
            continue
        line = value.strip()
        if line.startswith("$ "):
            line = line[2:].strip()
        if not COMMAND_RE.match(line):
            continue
        if any(x in line for x in ("<", "...", "\t")):
            continue
        if " -- " in line:
            line = line.split(" -- ", 1)[0].strip()
        if line and line not in cmds:
            cmds.append(line)
    return cmds[:16]


def _title(text: str, fallback: str) -> str:
    for line in text.splitlines():
        m = re.match(r"^#\s+(.+)$", line)
        if m:
            return m.group(1).strip()
    return fallback


def doc_metadata(root: Path, rel: str, version: str | None = None) -> dict:
    p = root / rel
    raw = p.read_text(encoding="utf-8", errors="replace")
    kind = "adr" if rel.startswith("docs/adr/") else ("architecture" if rel.startswith(("docs/dev/", "docs/performance/")) else "doc")
    return {
        "path": rel,
        "title": _title(raw, Path(rel).stem),
        "kind": kind,
        "audience": doc_audience(rel),
        "prerequisites": doc_prerequisites(rel),
        "tags": doc_tags(rel, kind),
        "validation_commands": extract_validation_commands(raw),
        "anchors": extract_anchors(raw),
        "source": "project_doc",
        "license": DOC_LICENSE,
        "version": version or workspace_version(root),
        "sha256": hashlib.sha256(raw.encode("utf-8")).hexdigest(),
    }


def validate_doc_metadata(root: Path, db) -> dict:
    """Compare sidecar doc_meta rows against current maintained Markdown in the index."""
    problems = []
    version = workspace_version(root)
    rows = db.execute("SELECT path, sha256 FROM docs WHERE lang = '' ORDER BY path").fetchall()
    have = {r["path"]: r["sha256"] for r in rows}
    meta_rows = {r["path"]: r["sha256"] for r in db.execute("SELECT path, sha256 FROM doc_meta").fetchall()}
    for path, sha in sorted(have.items()):
        if path not in meta_rows:
            problems.append({"code": "missing_meta", "path": path, "message": "sidecar metadata row missing"})
            continue
        if meta_rows[path] != sha:
            problems.append({"code": "stale_meta", "path": path, "message": "sidecar sha256 differs from docs index"})
        raw = (root / path).read_text(encoding="utf-8", errors="replace")
        if raw.startswith("---"):
            problems.append({"code": "front_matter", "path": path, "message": "maintained document carries front matter"})
        current = doc_metadata(root, path, version)
        if current["sha256"] != sha:
            problems.append({"code": "stale_index", "path": path, "message": "docs index sha256 differs from file"})
        if not current["anchors"]:
            problems.append({"code": "no_anchors", "path": path, "message": "no heading anchors derived"})
    for path in sorted(meta_rows):
        if path not in have:
            problems.append({"code": "orphan_meta", "path": path, "message": "doc_meta row has no markdown doc"})
    return {"ok": not problems, "docs": len(have), "version": version, "problems": problems}


def load_external_refs(root: Path) -> list[dict]:
    p = root / EXTERNAL_REFS_PATH
    if not p.exists():
        return []
    data = json.loads(p.read_text(encoding="utf-8"))
    if isinstance(data, dict):
        data = data.get("refs", [])
    if not isinstance(data, list):
        raise ValueError("external_refs.json must be a list or {refs:[...]}")
    return data


def validate_external_refs(root: Path) -> dict:
    problems = []
    try:
        refs = load_external_refs(root)
    except Exception as exc:  # noqa: BLE001
        return {"ok": False, "refs": 0, "problems": [{"code": "invalid_json", "message": str(exc)}]}
    if not refs:
        problems.append({"code": "empty_registry", "message": "no external references registered"})
    required = ("id", "title", "domain", "version", "url", "license", "source", "notes")
    seen = set()
    for index, ref in enumerate(refs):
        rid = ref.get("id", f"#{index}")
        for key in required:
            if key not in ref or not str(ref.get(key, "")).strip():
                problems.append({"code": "missing_field", "id": rid, "message": f"missing {key}"})
        if not ID_RE.match(str(ref.get("id", ""))):
            problems.append({"code": "invalid_id", "id": rid, "message": "id must be lowercase kebab"})
        if str(ref.get("id", "")) in seen:
            problems.append({"code": "duplicate_id", "id": rid, "message": "duplicate reference id"})
        seen.add(ref.get("id"))
        if UNPINNED_RE.match(str(ref.get("version", "")).strip()):
            problems.append({"code": "unpinned_version", "id": rid, "message": "version must be pinned"})
        if not str(ref.get("url", "")).startswith(("https://", "http://")):
            problems.append({"code": "invalid_url", "id": rid, "message": "url must be http(s)"})
        src = str(ref.get("source", ""))
        if src and not src.startswith(("http://", "https://")) and not (root / src).exists():
            problems.append({"code": "missing_source", "id": rid, "message": f"source {src} not found"})
    return {"ok": not problems, "refs": len(refs), "problems": problems}


def allowed_tool_names(root: Path) -> set[str]:
    p = root / SCHEMA_PATH
    if not p.exists():
        return set()
    text = p.read_text(encoding="utf-8")
    return set(re.findall(r"\"(simir\.[a-z_]+)\"", text))


def load_recipes(root: Path) -> list[dict]:
    d = root / RECIPES_DIR
    if not d.is_dir():
        return []
    out = []
    for p in sorted(d.glob("*.json")):
        data = json.loads(p.read_text(encoding="utf-8"))
        data["_source"] = p.relative_to(root).as_posix()
        out.append(data)
    return out


def command_reference_problem(root: Path, cmd: str) -> str:
    try:
        tokens = shlex.split(cmd)
    except ValueError as exc:
        return f"invalid command syntax: {exc}"
    if not tokens:
        return "empty command"
    head = Path(tokens[0]).as_posix()
    if head == "simir" or head == "cargo":
        return ""
    if head in ("bash", "sh") and len(tokens) >= 2:
        script = tokens[1]
        if (root / script).is_file() or (root / "scripts" / script).is_file():
            return ""
        return f"script not found: {script}"
    if head == "python3":
        for tok in tokens[1:]:
            if tok.startswith("-"):
                continue
            if "/" in tok:
                if (root / tok).is_file():
                    return ""
                return f"python target not found: {tok}"
            if tok == "tools/kb/kb.py":
                return ""
        return "python3 command has no checked target"
    if (root / head).is_file():
        return ""
    return f"command not verifiable: {cmd}"


def _nonempty_str_list(value) -> bool:
    return isinstance(value, list) and len(value) > 0 and all(isinstance(x, str) and x.strip() for x in value)


def validate_recipe(root: Path, recipe: dict, meta_by_path: dict, tool_names: set[str], version: str) -> list[dict]:
    rid = str(recipe.get("id", "<missing-id>"))
    errors: list[dict] = []

    def err(code: str, message: str):
        errors.append({"code": code, "recipe": rid, "message": message})

    if recipe.get("schema") != RECIPE_SCHEMA:
        err("invalid_schema", f"schema must be {RECIPE_SCHEMA}")
    if not ID_RE.match(rid):
        err("invalid_id", "recipe id must be lowercase kebab")
    if not str(recipe.get("title", "")).strip():
        err("missing_field", "title is required")
    if recipe.get("audience") not in AUDIENCE_LEVELS:
        err("unknown_audience", f"audience must be one of {AUDIENCE_LEVELS}")
    pin_err = version_pin_error(str(recipe.get("min_version", "")), version)
    if pin_err:
        err(pin_err[0], pin_err[1])
    if not _nonempty_str_list(recipe.get("prerequisites")):
        err("missing_field", "prerequisites must be a non-empty string list")
    if not _nonempty_str_list(recipe.get("validation")):
        err("missing_field", "validation must be a non-empty string list")
    refs = recipe.get("doc_refs")
    if not isinstance(refs, list) or not refs:
        err("missing_field", "doc_refs must be a non-empty list")
    else:
        for ref in refs:
            loc = str(ref.get("locator", ""))
            meta = meta_by_path.get(loc)
            if meta is None:
                err("missing_doc_ref", f"doc_ref locator not found: {loc}")
                continue
            anchor = ref.get("anchor")
            if anchor is not None and anchor not in meta["anchors"]:
                err("missing_anchor", f"anchor {anchor!r} not in {loc}")
    steps = recipe.get("steps")
    if not isinstance(steps, list) or not steps:
        err("missing_field", "steps must be a non-empty list")
    else:
        step_ids = set()
        for step in steps:
            if not isinstance(step, dict):
                err("invalid_step", "step must be an object")
                continue
            sid = str(step.get("id", ""))
            if not sid or sid in step_ids:
                err("invalid_step", f"step id missing/duplicate: {sid!r}")
            step_ids.add(sid)
            if not str(step.get("intent", "")).strip():
                err("invalid_step", f"step {sid}: intent required")
            tools = step.get("tools")
            if not _nonempty_str_list(tools):
                err("invalid_step", f"step {sid}: tools must be a non-empty list")
            else:
                for tool in tools:
                    if tool not in tool_names:
                        err("unknown_tool", f"step {sid}: unknown tool {tool!r}")
            if not _nonempty_str_list(step.get("commands")):
                err("invalid_step", f"step {sid}: commands must be a non-empty list")
            else:
                for cmd in step["commands"]:
                    problem = command_reference_problem(root, cmd)
                    if problem:
                        err("unverified_command", f"step {sid}: {problem}")
            if not _nonempty_str_list(step.get("evidence")):
                err("invalid_step", f"step {sid}: evidence must be a non-empty list")
            if not str(step.get("failure", "")).strip():
                err("invalid_step", f"step {sid}: failure branch required")
    if _nonempty_str_list(recipe.get("validation")):
        for cmd in recipe["validation"]:
            problem = command_reference_problem(root, cmd)
            if problem:
                err("unverified_command", problem)
    return errors


def validate_recipes(root: Path) -> dict:
    try:
        recipes = load_recipes(root)
    except Exception as exc:  # noqa: BLE001
        return {"ok": False, "recipes": 0, "problems": [{"code": "invalid_json", "message": str(exc)}]}
    version = workspace_version(root)
    meta_by_path = {}
    for rel in _markdown_paths(root):
        try:
            meta_by_path[rel] = doc_metadata(root, rel, version)
        except OSError:
            continue
    tools = allowed_tool_names(root)
    problems: list[dict] = []
    ids = set()
    for recipe in recipes:
        rid = recipe.get("id")
        if rid in ids:
            problems.append({"code": "duplicate_id", "recipe": str(rid), "message": "duplicate recipe id"})
        ids.add(rid)
        problems.extend(validate_recipe(root, recipe, meta_by_path, tools, version))
    if not recipes:
        problems.append({"code": "empty_registry", "recipe": "", "message": "no recipes registered"})
    return {"ok": not problems, "recipes": len(recipes), "version": version, "problems": problems}


def _markdown_paths(root: Path) -> list[str]:
    """Maintained Markdown paths, matching the KB corpus roots."""
    roots = ["README.md", "TODO.md", "src/rust/README.md", "tests/README.md", "tools/kb/README.md", "docs"]
    out = []
    for rel in roots:
        p = root / rel
        if p.is_file() and p.suffix == ".md":
            out.append(rel)
            continue
        if p.is_dir():
            for f in p.rglob("*.md"):
                out.append(f.relative_to(root).as_posix())
    return sorted(set(out))


def recipe_summary(recipe: dict) -> dict:
    return {
        "schema": "simir.knowledge/0.1",
        "id": recipe.get("id", ""),
        "title": recipe.get("title", ""),
        "audience": recipe.get("audience", ""),
        "prerequisites": recipe.get("prerequisites", []),
        "validation": recipe.get("validation", []),
        "path": recipe.get("_source", ""),
    }
