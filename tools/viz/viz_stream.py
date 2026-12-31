#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0
"""v0.7.1 audio/video trace backend: scene/frame projection and unified transport."""

from __future__ import annotations

import argparse
import hashlib
import html
import json
import math
import subprocess
import sys
from pathlib import Path

PPQN = 480
SCENE_SCHEMA = "simir.viz.scene/0.1"
FRAME_SCHEMA = "simir.viz.frame/0.1"
TRANSPORT_SCHEMA = "simir.transport.state/0.2"
MANIFEST_SCHEMA = "simir.viz.manifest/0.1"
ARTISTIC_SCALE = [0, 2, 4, 7, 9]

ROLE_COLORS = {
    "commit": "#4c78a8",
    "vector": "#f58518",
    "access": "#54a24b",
    "device": "#e45756",
    "trap": "#b279a2",
    "function": "#72b7b2",
    "dialect": "#eeca3b",
    "graph": "#9d755d",
}


def fnv1a(text: str) -> int:
    h = 0x811C9DC5
    for b in text.encode("utf-8"):
        h ^= b
        h = (h * 0x01000193) & 0xFFFFFFFF
    return h


def safe_int(value, default: int = 0) -> int:
    if isinstance(value, bool):
        return int(value)
    if isinstance(value, int):
        return value
    if isinstance(value, str):
        text = value.strip()
        try:
            return int(text, 0)
        except (ValueError, TypeError):
            return default
    return default


def parse_events(path: Path) -> tuple[list[dict], int]:
    records = []
    skipped = 0
    with path.open("r", encoding="utf-8") as fh:
        for raw in fh:
            raw = raw.strip()
            if not raw:
                continue
            try:
                obj = json.loads(raw)
            except json.JSONDecodeError:
                skipped += 1
                continue
            if not isinstance(obj, dict) or "seq" not in obj or "kind" not in obj:
                skipped += 1
                continue
            seq = obj.get("seq")
            if not isinstance(seq, int) or isinstance(seq, bool) or seq < 0 or not isinstance(obj.get("kind"), str):
                skipped += 1
                continue
            records.append(obj)
    records.sort(key=lambda e: (e.get("seq", 0), str(e.get("kind", ""))))
    return records, skipped


def tick_for_seq(seq: int, mode: str) -> int:
    return seq if mode == "diagnostic" else (seq // 16) * 120


def ms_for_tick(tick: int, tempo: int) -> int:
    return tick * 60000 // (max(1, tempo) * PPQN)


def frame_for_tick(tick: int, tempo: int, fps: int) -> int:
    return tick * tempo * fps // (60 * PPQN)


def tick_for_frame(frame: int, tempo: int, fps: int) -> int:
    return frame * 60 * PPQN // (max(1, tempo) * fps)


def seq_for_tick(tick: int, mode: str) -> int:
    if tick < 0:
        raise ValueError("tick must be >= 0")
    return tick if mode == "diagnostic" else (tick // 120) * 16


def seq_for_ms(ms: int, mode: str, tempo: int) -> int:
    if ms < 0:
        raise ValueError("ms must be >= 0")
    tick = ms * tempo * PPQN // 60000
    return seq_for_tick(tick, mode)


def die(code: str, message: str, hint: str) -> None:
    sys.stderr.write(json.dumps({"schema": "simir.viz.error/0.1", "code": code, "message": message, "hint": hint}, sort_keys=True) + "\n")
    raise SystemExit(2)


class Transport:
    """Authoritative transport state shared by audio, video and raw evidence."""

    def __init__(self, session: str, mode: str = "diagnostic", tempo: int = 120, fps: int = 30, clock_domain: str = "step"):
        if mode not in ("diagnostic", "artistic") or tempo < 20 or tempo > 400 or fps < 1 or fps > 120:
            raise ValueError("invalid transport parameters")
        self.session = session
        self.mode = mode
        self.tempo = tempo
        self.fps = fps
        self.clock_domain = clock_domain
        self.playing = False
        self.speed = 1.0
        self.seq = 0
        self.loop: tuple[int, int] | None = None
        self.muted: list[str] = []
        self.solo: str | None = None
        self.viewport = {"seq_from": 0, "seq_to": None}

    def tick(self) -> int:
        return tick_for_seq(self.seq, self.mode)

    def ms(self) -> int:
        return ms_for_tick(self.tick(), self.tempo)

    def frame(self) -> int:
        return frame_for_tick(self.tick(), self.tempo, self.fps)

    def play(self) -> None:
        self.playing = True

    def pause(self) -> None:
        self.playing = False

    def seek_seq(self, seq: int) -> None:
        if seq < 0:
            raise ValueError("seq must be >= 0")
        self.seq = seq

    def seek_ms(self, ms: int) -> None:
        self.seq = seq_for_ms(ms, self.mode, self.tempo)

    def seek_frame(self, frame: int) -> None:
        if frame < 0:
            raise ValueError("frame must be >= 0")
        self.seq = seq_for_tick(tick_for_frame(frame, self.tempo, self.fps), self.mode)

    def set_loop(self, seq_from: int, seq_to: int) -> None:
        if seq_from < 0 or seq_to < seq_from:
            raise ValueError("invalid loop range")
        self.loop = (seq_from, seq_to)

    def clear_loop(self) -> None:
        self.loop = None

    def set_speed(self, speed: float) -> None:
        if speed <= 0 or speed > 16:
            raise ValueError("speed must be in (0, 16]")
        self.speed = float(speed)

    def mute(self, lane: str) -> None:
        if lane not in self.muted:
            self.muted.append(lane)
            self.muted.sort()

    def unmute(self, lane: str) -> None:
        if lane in self.muted:
            self.muted.remove(lane)

    def set_solo(self, lane: str | None) -> None:
        self.solo = lane

    def lane_audible(self, lane: str) -> bool:
        if self.solo is not None:
            return lane == self.solo
        return lane not in self.muted

    def set_viewport(self, seq_from: int, seq_to: int | None) -> None:
        if seq_from < 0 or (seq_to is not None and seq_to < seq_from):
            raise ValueError("invalid viewport")
        self.viewport = {"seq_from": seq_from, "seq_to": seq_to}

    def to_dict(self) -> dict:
        return {
            "schema": TRANSPORT_SCHEMA,
            "session": self.session,
            "mode": self.mode,
            "clock_domain": self.clock_domain,
            "tempo": self.tempo,
            "fps": self.fps,
            "ppqn": PPQN,
            "playing": self.playing,
            "speed": self.speed,
            "playhead": {"seq": self.seq, "tick": self.tick(), "ms": self.ms(), "frame": self.frame()},
            "loop": list(self.loop) if self.loop else None,
            "muted_lanes": list(self.muted),
            "solo_lane": self.solo,
            "viewport": self.viewport,
            "actions": [
                "play",
                "pause",
                "seek_seq",
                "seek_ms",
                "seek_frame",
                "set_loop",
                "clear_loop",
                "set_speed",
                "mute",
                "unmute",
                "set_solo",
                "set_viewport",
            ],
        }


def role_for(event: dict) -> tuple[str, str]:
    kind = str(event.get("kind", "commit"))
    domain = event.get("domain") if isinstance(event.get("domain"), dict) else {}
    lane = (
        f"accel-{safe_int(domain.get('dma_id'), 0)}"
        if domain.get("kind") == "accelerator"
        else f"hart-{safe_int(domain.get('hart'), 0)}"
    )
    if kind == "trap":
        return "trap", "trap-perc"
    if kind == "access":
        attrs = str(event.get("attrs", "")).lower()
        if "device" in attrs or "mmio" in attrs:
            return "device", "device-io"
        return "access", f"{lane}-mem"
    text = str(event.get("insn_text", "")).lower()
    insn = event.get("insn", "")
    word = safe_int(insn, 0) if not isinstance(insn, str) else safe_int(insn, 0)
    if text.startswith(("v", "vf", "vset", "vl")) or (word & 0x7F) == 0x57:
        return "vector", f"{lane}-simd"
    return "commit", lane


def load_dialect(path: Path | None) -> list[str]:
    if path is None or not path.is_file():
        return []
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return []
    labels: list[str] = []

    def walk(node):
        if len(labels) >= 12:
            return
        if isinstance(node, str) and 0 < len(node) <= 48 and node not in labels:
            labels.append(node)
        elif isinstance(node, dict):
            for key in ("name", "dialect", "stage", "id"):
                val = node.get(key)
                if isinstance(val, str) and val and val not in labels:
                    labels.append(val)
            for key in sorted(node):
                walk(node[key])
        elif isinstance(node, list):
            for item in node:
                walk(item)

    walk(data)
    return labels[:12]


def load_graph(path: Path | None) -> tuple[list[dict], list[dict], bool]:
    if path is None:
        return [], [], False
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return [], [], False
    nodes = raw.get("nodes", []) if isinstance(raw, dict) else []
    edges = raw.get("edges", []) if isinstance(raw, dict) else []
    clean_nodes = []
    for idx, node in enumerate(nodes):
        if isinstance(node, dict):
            clean_nodes.append({"id": str(node.get("id", f"n{idx}")), "label": str(node.get("label", node.get("id", f"n{idx}")))})
        else:
            clean_nodes.append({"id": str(node), "label": str(node)})
    clean_edges = []
    for edge in edges:
        if isinstance(edge, dict) and "from" in edge and "to" in edge:
            clean_edges.append({"from": str(edge["from"]), "to": str(edge["to"])})
    return clean_nodes, clean_edges, True


def build_scene(records: list[dict], mode: str, tempo: int, fps: int, session: str, dialect_names: list[str], graph_nodes: list[dict], graph_edges: list[dict], graph_present: bool, max_rows: int, max_spans: int, seq_from: int | None, seq_to: int | None) -> tuple[dict, dict]:
    spans: list[dict] = []
    rows: dict[str, dict] = {}
    edges: list[dict] = []
    blocks: dict[str, int] = {}
    filter_from = seq_from if seq_from is not None else -1
    filter_to = seq_to if seq_to is not None else 1 << 62
    selected = [e for e in records if filter_from <= safe_int(e.get("seq"), 0) <= filter_to]
    for idx, event in enumerate(selected):
        seq = safe_int(event.get("seq"), idx)
        nxt = safe_int(selected[idx + 1].get("seq"), seq + 1) if idx + 1 < len(selected) else seq + 1
        pc = safe_int(event.get("pc"), 0)
        role, row_id = role_for(event)
        tick = tick_for_seq(seq, mode)
        duration = max(1, nxt - seq) if mode == "diagnostic" else (240 if role == "vector" else 120)
        rows.setdefault(row_id, {"id": row_id, "role": role, "color": ROLE_COLORS.get(role, "#888888"), "muted": False})
        span = {
            "id": f"{seq}:{role}:{idx}",
            "row": row_id,
            "role": role,
            "start_tick": tick,
            "end_tick": tick + duration,
            "start_ms": ms_for_tick(tick, tempo),
            "end_ms": ms_for_tick(tick + duration, tempo),
            "label": str(event.get("insn_text") or event.get("access") or event.get("cause") or role),
            "source_seq": seq,
            "pc": pc,
        }
        spans.append(span)
        if role == "trap":
            rows.setdefault("trap-perc", {"id": "trap-perc", "role": "trap", "color": ROLE_COLORS["trap"], "muted": False})
            edges.append({"from": role_row_for(event), "to": "trap-perc", "source_seq": seq, "tick": tick})
        elif role in ("access", "device"):
            domain = event.get("domain") if isinstance(event.get("domain"), dict) else {}
            src = f"accel-{safe_int(domain.get('dma_id'), 0)}" if domain.get("kind") == "accelerator" else f"hart-{safe_int(domain.get('hart'), 0)}"
            dst = f"device-0x{safe_int(event.get('addr'), 0):x}" if role == "device" else "memory"
            if dst not in rows:
                rows[dst] = {"id": dst, "role": role, "color": ROLE_COLORS[role], "muted": False}
            edges.append({"from": src, "to": dst, "source_seq": seq, "tick": tick})
        elif role == "commit":
            block = pc >> 8
            lane = role_row_for(event)
            if blocks.get(lane) != block:
                blocks[lane] = block
                ftick = tick
                fdur = 1 if mode == "diagnostic" else 480
                rows.setdefault("function-phrases", {"id": "function-phrases", "role": "function", "color": ROLE_COLORS["function"], "muted": False})
                spans.append({"id": f"fn:{seq}:{lane}", "row": "function-phrases", "role": "function", "start_tick": ftick, "end_tick": ftick + fdur, "start_ms": ms_for_tick(ftick, tempo), "end_ms": ms_for_tick(ftick + fdur, tempo), "label": f"{lane} block 0x{block:x}", "source_seq": seq, "pc": pc})
    if dialect_names:
        rows.setdefault("dialect-lowering", {"id": "dialect-lowering", "role": "dialect", "color": ROLE_COLORS["dialect"], "muted": False})
        for idx, label in enumerate(dialect_names):
            tick = idx * 960
            spans.append({"id": f"dialect:{idx}", "row": "dialect-lowering", "role": "dialect", "start_tick": tick, "end_tick": tick + 960, "start_ms": ms_for_tick(tick, tempo), "end_ms": ms_for_tick(tick + 960, tempo), "label": label, "source_seq": 0, "pc": 0})
    if graph_present:
        rows.setdefault("transformer-graph", {"id": "transformer-graph", "role": "graph", "color": ROLE_COLORS["graph"], "muted": False})
        for idx, node in enumerate(graph_nodes[:64]):
            tick = idx * 240
            spans.append({"id": f"graph:{node['id']}", "row": "transformer-graph", "role": "graph", "start_tick": tick, "end_tick": tick + 240, "start_ms": ms_for_tick(tick, tempo), "end_ms": ms_for_tick(tick + 240, tempo), "label": node["label"], "source_seq": 0, "pc": 0})
        for edge in graph_edges[:128]:
            edges.append({"from": f"graph:{edge['from']}", "to": f"graph:{edge['to']}", "source_seq": 0, "tick": 0})
    all_spans_count = len(spans)
    # Deterministic row bound.
    sorted_rows = sorted(rows.values(), key=lambda r: (r["role"], r["id"]))
    dropped_rows = max(0, len(sorted_rows) - max_rows)
    sorted_rows = sorted_rows[:max_rows]
    rows = {r["id"]: r for r in sorted_rows}
    # Spans outside kept rows are explicit drops; deterministic LOD stride when span bound exceeded.
    spans = [s for s in spans if s["row"] in rows]
    spans.sort(key=lambda s: (s["start_tick"], s["row"], s["id"]))
    stride = 1
    if len(spans) > max_spans:
        stride = math.ceil(len(spans) / max_spans)
        spans = spans[::stride]
    dropped_spans = max(0, all_spans_count - len(spans))
    sampled = dropped_spans > 0 or stride > 1
    for span in spans:
        span["sampled"] = sampled
        span["stride"] = stride if stride > 1 else 1
    degraded = {
        "pipeline_stages": "degraded: per-cycle stage timeline unavailable; event-level rows only",
        "routing_decisions": "degraded: access-derived source->target edges only; runtime route audit unavailable",
        "transformer_graph": "available" if graph_present else "unavailable: pass --graph nodes/edges JSON",
        "raw_evidence": "complete: source_seq retained; scene may be sampled/dropped explicitly",
    }
    all_edges = len(edges)
    max_edges = 4096
    kept_edges = edges[:max_edges]
    dropped_edges = max(0, all_edges - len(kept_edges))
    scene = {
        "schema": SCENE_SCHEMA,
        "session": session,
        "mode": mode,
        "tempo": tempo,
        "fps": fps,
        "ppqn": PPQN,
        "rows": sorted_rows,
        "spans": spans,
        "edges": kept_edges,
        "dropped": {"rows": dropped_rows, "spans": dropped_spans, "edges": dropped_edges},
        "limits": {"max_rows": max_rows, "max_spans": max_spans, "max_edges": max_edges},
        "sampled": sampled,
        "degraded": degraded,
        "accessibility": {
            "color_alone": False,
            "role_labels": True,
            "note": "v0.7.2 frontend must pair colors with patterns/shapes and verify contrast",
        },
        "legend": ROLE_COLORS,
    }
    return scene, {"sample_stride": stride, "dropped_rows": dropped_rows, "dropped_spans": dropped_spans}


def role_row_for(event: dict) -> str:
    domain = event.get("domain") if isinstance(event.get("domain"), dict) else {}
    return f"accel-{safe_int(domain.get('dma_id'), 0)}" if domain.get("kind") == "accelerator" else f"hart-{safe_int(domain.get('hart'), 0)}"


def frame_stats(scene: dict, fps: int, max_frames: int, start_ms: int) -> dict:
    spans = scene["spans"]
    end_ms = max((s["end_ms"] for s in spans), default=0)
    total_frames = max(1, int(math.ceil(end_ms * fps / 1000.0))) if end_ms > 0 else 1
    first_frame = start_ms * fps // 1000
    first_frame = max(0, min(first_frame, max(0, total_frames - 1))) if start_ms > 0 else 0
    last_frame = min(total_frames, first_frame + max_frames)
    return {
        "total_frames": total_frames,
        "frame_start": first_frame,
        "frame_end": last_frame - 1 if last_frame > first_frame else first_frame,
        "frames": max(0, last_frame - first_frame),
        "truncated": total_frames > max_frames or first_frame > 0,
        "start_ms": int(round(first_frame * 1000.0 / fps)),
        "end_ms": int(round((last_frame - 1) * 1000.0 / fps)) if last_frame > first_frame else 0,
    }


def build_frames(scene: dict, tempo: int, fps: int, max_frames: int, start_ms: int = 0) -> list[dict]:
    spans = scene["spans"]
    stats = frame_stats(scene, fps, max_frames, start_ms)
    total_frames = stats["total_frames"]
    first_frame = stats["frame_start"]
    last_frame = first_frame + stats["frames"]
    by_id = {s["id"]: s for s in spans}
    starts = sorted(spans, key=lambda s: (s["start_ms"], s["id"]))
    ends = sorted(spans, key=lambda s: (s["end_ms"], s["id"]))
    active: set[str] = set()
    prev_active: set[str] = set()
    si = 0
    ei = 0
    frames = []
    first_ms = int(round(first_frame * 1000.0 / fps))
    # Initialize active spans at the window start without emitting earlier frames.
    while si < len(starts) and starts[si]["start_ms"] <= first_ms:
        active.add(starts[si]["id"])
        si += 1
    while ei < len(ends) and ends[ei]["end_ms"] <= first_ms:
        active.discard(ends[ei]["id"])
        ei += 1
    for offset, frame_idx in enumerate(range(first_frame, last_frame)):
        ms = int(round(frame_idx * 1000.0 / fps))
        tick = tick_for_frame(frame_idx, tempo, fps)
        if offset > 0:
            while si < len(starts) and starts[si]["start_ms"] <= ms:
                active.add(starts[si]["id"])
                si += 1
            while ei < len(ends) and ends[ei]["end_ms"] <= ms:
                active.discard(ends[ei]["id"])
                ei += 1
        if offset == 0:
            frames.append({"schema": FRAME_SCHEMA, "frame": frame_idx, "ms": ms, "tick": tick, "keyframe": True, "spans": [by_id[i] for i in sorted(active)], "active_count": len(active), "sampled": scene["sampled"]})
        else:
            added_ids = active - prev_active
            removed_ids = prev_active - active
            frames.append({"schema": FRAME_SCHEMA, "frame": frame_idx, "ms": ms, "tick": tick, "keyframe": False, "added": [by_id[i] for i in sorted(added_ids)], "removed": sorted(removed_ids), "active_count": len(active), "sampled": scene["sampled"]})
        prev_active = set(active)
    return frames


def render_svg(scene: dict, ms: int | None = None) -> str:
    rows = {r["id"]: r for r in scene["rows"]}
    row_h = 26
    width = 960
    height = 24 + row_h * max(1, len(rows))
    span_stop = ms if ms is not None else max((s["end_ms"] for s in scene["spans"]), default=1)
    span_stop = max(1, span_stop)
    out = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">', '<rect width="100%" height="100%" fill="#111820"/>']
    row_order = list(rows)
    for idx, row in enumerate(rows.values()):
        label = html.escape(str(row["id"]))
        out.append(f'<text x="4" y="{18 + idx * row_h}" fill="#dbe7f3" font-size="10" font-family="monospace">{label}</text>')
    for span in scene["spans"]:
        if ms is not None and not (span["start_ms"] <= ms < span["end_ms"]):
            continue
        if span["row"] not in rows:
            continue
        row_idx = row_order.index(span["row"])
        x = 150 + int(span["start_ms"] / span_stop * (width - 160))
        w = max(2, int((span["end_ms"] - span["start_ms"]) / span_stop * (width - 160)))
        x = min(max(150, x), width - 2)
        color = rows[span["row"]]["color"]
        out.append(f'<rect x="{x}" y="{8 + row_idx * row_h}" width="{min(w, width - x)}" height="16" fill="{color}" opacity="0.9"/>')
    out.append("</svg>")
    return "\n".join(out) + "\n"


def render_html(scene: dict, frames: list[dict]) -> str:
    payload = (
        json.dumps({"scene": scene, "frames": frames}, sort_keys=True, separators=(",", ":"))
        .replace("<", "\\u003c")
        .replace(">", "\\u003e")
        .replace("&", "\\u0026")
    )
    session = html.escape(str(scene.get("session", "")))
    mode = html.escape(str(scene.get("mode", "")))
    return f"""<!doctype html>
<html><head><meta charset="utf-8"><title>simIR viz trace</title>
<style>body{{margin:0;background:#111820;color:#dbe7f3;font-family:monospace}}canvas{{display:block}}#hud{{padding:6px}}</style></head>
<body><div id="hud">simIR trace scene ({session}, {mode}, rows={len(scene['rows'])}, spans={len(scene['spans'])})</div>
<canvas id="c" width="1200" height="400"></canvas>
<script id="data" type="application/json">{payload}</script>
<script>
(function(){{const d=JSON.parse(document.getElementById('data').textContent);const c=document.getElementById('c').getContext('2d');
const rows=d.scene.rows;const h=24;c.fillStyle='#111820';c.fillRect(0,0,1200,400);
c.font='11px monospace';rows.forEach((r,i)=>{{c.fillStyle='#dbe7f3';c.fillText(r.id,4,18+i*h);}});
d.scene.spans.forEach(s=>{{const i=rows.findIndex(r=>r.id===s.row);c.fillStyle=rows[i].color;c.fillRect(150+(s.start_tick%4800)/4800*1000,8+i*h,Math.max(2,(s.end_tick-s.start_tick)/4800*1000),16);}});
}})();
</script></body></html>
"""


def run_with_audio(events_path: Path | None, dialect_path: Path | None, out_path: Path, mode: str, tempo: int, session_dir: Path | None) -> bool:
    sonify = Path(__file__).resolve().parents[1] / "sonify" / "sonify.py"
    if not sonify.is_file():
        return False
    args = [sys.executable, str(sonify), "--stream", "--mode", mode, "--tempo", str(tempo)]
    if session_dir is not None:
        args += ["--session", str(session_dir)]
    elif events_path is not None:
        args += ["--input", str(events_path)]
    if dialect_path is not None:
        args += ["--dialect", str(dialect_path)]
    res = subprocess.run(args, capture_output=True, text=True)
    if res.returncode != 0:
        die("unavailable", f"audio stream failed: {res.stderr.strip()}", "check tools/sonify/sonify.py")
    out_path.write_text(res.stdout, encoding="utf-8")
    return True


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="simIR v0.7.1 audio/video trace scene/frame backend")
    parser.add_argument("--session", help="session directory containing events.jsonl")
    parser.add_argument("--input", help="canonical TraceRecord JSONL")
    parser.add_argument("--dialect", help="optional dialect.json")
    parser.add_argument("--graph", help="optional graph JSON {nodes, edges} (e.g. Transformer graph)")
    parser.add_argument("--mode", choices=["diagnostic", "artistic"], default="diagnostic")
    parser.add_argument("--tempo", type=int, default=120)
    parser.add_argument("--fps", type=int, default=30)
    parser.add_argument("--out", required=True, help="output directory")
    parser.add_argument("--max-rows", type=int, default=64)
    parser.add_argument("--max-spans", type=int, default=200000)
    parser.add_argument("--max-frames", type=int, default=120)
    parser.add_argument("--start-ms", type=int, default=0, help="frame window start in milliseconds (absolute transport frame numbering)")
    parser.add_argument("--seq-from", type=int)
    parser.add_argument("--seq-to", type=int)
    parser.add_argument("--with-audio", action="store_true", help="invoke tools/sonify --stream and save audio.jsonl")
    parser.add_argument("--export-html", action="store_true", help="write self-contained offline viewer.html")
    parser.add_argument("--export-svg", action="store_true", help="write timeline.svg")
    args = parser.parse_args(argv)
    if args.tempo < 20 or args.tempo > 400 or args.fps < 1 or args.fps > 120:
        die("invalid_argument", "invalid tempo/fps", "use tempo 20..400 and fps 1..120")
    if args.max_rows < 1 or args.max_spans < 1 or args.max_frames < 1 or args.start_ms < 0:
        die("invalid_argument", "limits must be positive", "max_rows/max_spans/max_frames >= 1 and start_ms >= 0")
    if args.seq_from is not None and args.seq_from < 0:
        die("invalid_argument", "seq_from must be >= 0", "use a non-negative seq window")
    if args.seq_to is not None and args.seq_to < 0:
        die("invalid_argument", "seq_to must be >= 0", "use a non-negative seq window")
    if args.seq_from is not None and args.seq_to is not None and args.seq_to < args.seq_from:
        die("invalid_argument", "seq_to < seq_from", "ensure seq_to >= seq_from")
    dialect_path = Path(args.dialect) if args.dialect else None
    session_dir = Path(args.session) if args.session else None
    if session_dir is not None:
        events_path = session_dir / "events.jsonl"
        if not events_path.is_file():
            die("no_evidence", f"session has no events.jsonl: {session_dir}", "record a session first or pass --input events.jsonl")
        if dialect_path is None:
            candidate = session_dir / "dialect.json"
            dialect_path = candidate if candidate.is_file() else None
        session_id = session_dir.name
    elif args.input:
        events_path = Path(args.input)
        session_id = events_path.parent.name
    else:
        die("invalid_argument", "missing input", "pass --session DIR or --input events.jsonl")
    if not events_path.is_file():
        die("no_evidence", f"input not found: {events_path}", "check the path")
    records, skipped = parse_events(events_path)
    if not records:
        die("no_evidence", f"no valid trace records in {events_path}", "pass canonical simir.trace.view/0.1 JSONL")
    transport = Transport(session_id, args.mode, args.tempo, args.fps)
    dialect_names = load_dialect(dialect_path)
    graph_nodes, graph_edges, graph_present = load_graph(Path(args.graph) if args.graph else None)
    scene, stats = build_scene(records, args.mode, args.tempo, args.fps, session_id, dialect_names, graph_nodes, graph_edges, graph_present, args.max_rows, args.max_spans, args.seq_from, args.seq_to)
    frames = build_frames(scene, args.tempo, args.fps, args.max_frames, args.start_ms)
    fstats = frame_stats(scene, args.fps, args.max_frames, args.start_ms)
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    scene_path = out / "scene.json"
    transport_path = out / "transport.json"
    frames_path = out / "frames.jsonl"
    manifest_path = out / "manifest.json"
    scene_text = json.dumps(scene, sort_keys=True, separators=(",", ":")) + "\n"
    scene_path.write_text(scene_text, encoding="utf-8")
    transport_path.write_text(json.dumps(transport.to_dict(), indent=2, sort_keys=True) + "\n", encoding="utf-8")
    frames_path.write_text("".join(json.dumps(f, sort_keys=True, separators=(",", ":")) + "\n" for f in frames), encoding="utf-8")
    if args.export_svg:
        (out / "timeline.svg").write_text(render_svg(scene, None), encoding="utf-8")
    if args.export_html:
        (out / "viewer.html").write_text(render_html(scene, frames), encoding="utf-8")
    audio_path = None
    if args.with_audio:
        audio_path = out / "audio.jsonl"
        run_with_audio(events_path, dialect_path, audio_path, args.mode, args.tempo, session_dir)
    manifest = {
        "schema": MANIFEST_SCHEMA,
        "mode": args.mode,
        "tempo": args.tempo,
        "fps": args.fps,
        "ppqn": PPQN,
        "session": session_id,
        "input_events": len(records),
        "skipped_lines": skipped,
        "rows": len(scene["rows"]),
        "spans": len(scene["spans"]),
        "frames": len(frames),
        "scene_sha256": hashlib.sha256(scene_text.encode("utf-8")).hexdigest(),
        "sampled": scene["sampled"],
        "dropped": scene["dropped"],
        "frames_total": fstats["total_frames"],
        "frames_truncated": fstats["truncated"],
        "frame_window": {
            "start_frame": fstats["frame_start"],
            "end_frame": fstats["frame_end"],
            "start_ms": fstats["start_ms"],
            "end_ms": fstats["end_ms"],
        },
        "sample_stride": stats["sample_stride"],
        "degraded": scene["degraded"],
        "sources": {"events": str(events_path), "dialect": str(dialect_path) if dialect_path else None, "graph": str(args.graph) if args.graph else None},
        "audio": str(audio_path) if audio_path else None,
        "transport_schema": TRANSPORT_SCHEMA,
        "scene_schema": SCENE_SCHEMA,
        "frame_schema": FRAME_SCHEMA,
        "raw_evidence_retained": True,
    }
    manifest_path.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(f"viz: mode={args.mode} events={len(records)} rows={len(scene['rows'])} spans={len(scene['spans'])} frames={len(frames)} out={out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
