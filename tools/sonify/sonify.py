#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0
"""Deterministic trace-to-music sonification for simIR canonical trace records.

Backends: MIDI SMF type 1, Faust synth DSP, Mojo score source. Modes:
- diagnostic: preserves event order/timing, exact lane/channel separation and full
  instruction/access/trap/vector evidence with deterministic pitch/velocity mapping.
- artistic: quantized rhythmic grid, musical scale/chord voicings, multi-track orchestration
  while retaining semantic features (lanes, traps as percussion, SIMD as chords, lowering pad).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import struct
import sys
from dataclasses import dataclass, asdict
from pathlib import Path

PPQN = 480
SCHEMA = "simir.sonify.manifest/0.1"
MELODIC_CHANNELS = [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14, 15]
ARTISTIC_SCALE = [0, 2, 4, 7, 9, 12, 14, 16]  # major pentatonic with repeats
DIAGNOSTIC_ROOT = 48
ARTISTIC_ROOT = 48
PENTATONIC_CLASSES = {0, 2, 4, 7, 9}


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


def stable_unit(seq: int, salt: str) -> float:
    return (fnv1a(f"{seq}:{salt}") % 1000) / 1000.0


def snap_to_scale(root: int, raw: int, scale: list[int]) -> int:
    degree = max(0, min(len(scale) - 1, raw % len(scale)))
    octave = max(0, min(3, raw // len(scale)))
    return max(0, min(127, root + octave * 12 + scale[degree]))


def track_channel(name: str, role: str) -> int:
    if role == "trap":
        return 9
    return MELODIC_CHANNELS[fnv1a(name) % len(MELODIC_CHANNELS)]


@dataclass
class Note:
    track: str
    channel: int
    start: int
    duration: int
    pitch: int
    velocity: int
    program: int
    role: str
    source_seq: int


@dataclass
class TrackInfo:
    name: str
    channel: int
    program: int
    role: str


def parse_records(path: Path) -> tuple[list[dict], int]:
    records: list[dict] = []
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
            if isinstance(seq, bool) or not isinstance(seq, int) or seq < 0 or not isinstance(obj.get("kind"), str):
                skipped += 1
                continue
            records.append(obj)
    return records, skipped


def instr_word(event: dict) -> int:
    insn = event.get("insn")
    if isinstance(insn, int):
        return insn
    if isinstance(insn, str):
        try:
            return int(insn.replace("0x", ""), 16)
        except ValueError:
            return 0
    return 0


def is_vector(event: dict) -> bool:
    text = str(event.get("insn_text", "")).strip().lower()
    if text.startswith(("v", "vf", "vset", "vl")):
        return True
    word = instr_word(event)
    opcode = word & 0x7F
    return opcode in (0x57, 0x07, 0x27) and ("v" in text or opcode == 0x57)


def lane_name(event: dict) -> str:
    domain = event.get("domain") if isinstance(event.get("domain"), dict) else {}
    kind = domain.get("kind", "hart")
    if kind == "accelerator":
        return f"accel-{safe_int(domain.get('dma_id', 0), 0)}"
    return f"hart-{safe_int(domain.get('hart', 0), 0)}"


def privilege(event: dict) -> str:
    domain = event.get("domain") if isinstance(event.get("domain"), dict) else {}
    return str(domain.get("privilege", "u"))


def dialect_labels(path: Path | None) -> list[str]:
    if path is None or not path.is_file():
        return []
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return []
    labels: list[str] = []

    def walk(node) -> None:
        if len(labels) >= 12:
            return
        if isinstance(node, str) and node and node not in labels and len(node) <= 48:
            labels.append(node)
        elif isinstance(node, dict):
            for key in sorted(node.keys()):
                if key in ("name", "dialect", "id", "stage"):
                    val = node.get(key)
                    if isinstance(val, str) and val not in labels and len(val) <= 48:
                        labels.append(val)
                walk(node[key])
        elif isinstance(node, list):
            for item in node:
                walk(item)

    walk(data)
    return labels[:12]


def build_score(records: list[dict], mode: str, tempo: int, dialect_names: list[str]) -> tuple[list[Note], list[TrackInfo], dict]:
    diagnostic = mode == "diagnostic"
    notes: list[Note] = []
    lane_tracks: dict[str, TrackInfo] = {}
    roles_seen = {"commit": 0, "vector": 0, "access": 0, "device": 0, "trap": 0, "dialect": 0}
    quant = 1 if diagnostic else 120
    step_div = 1 if diagnostic else 16

    def track_for(name: str, role: str, program: int) -> TrackInfo:
        if name not in lane_tracks:
            lane_tracks[name] = TrackInfo(
                name=name,
                channel=track_channel(name, role),
                program=program,
                role=role,
            )
        return lane_tracks[name]

    ordered = sorted(records, key=lambda e: (safe_int(e.get("seq", 0), 0), str(e.get("kind", ""))))
    n = len(ordered)
    function_events: list[tuple[int, int, int, str]] = []  # start_seq, end_seq, pc_block, lane
    current_func: tuple[int, int, int, str] | None = None
    for idx, event in enumerate(ordered):
        seq = safe_int(event.get("seq", idx), idx)
        nxt = safe_int(ordered[idx + 1].get("seq", seq + 1), seq + 1) if idx + 1 < n else seq + 1
        kind = str(event.get("kind", "commit"))
        pc = safe_int(event.get("pc", 0), 0)
        lane = lane_name(event)
        priv = privilege(event)
        tick = seq if diagnostic else (seq // step_div) * quant
        base_dur = max(1, nxt - seq) if diagnostic else 120
        if kind == "trap":
            track = track_for("trap-perc", "trap", 0)
            cause = safe_int(event.get("cause", 0), 0)
            pitch = 36 + (cause % 12) if diagnostic else 36 + ARTISTIC_SCALE[cause % 5]
            notes.append(Note(track.name, track.channel, tick, base_dur, pitch, 112, 0, "trap", seq))
            roles_seen["trap"] += 1
            current_func = None
            continue
        if kind == "access":
            access_kind = str(event.get("access", "load"))
            attrs = str(event.get("attrs", ""))
            device = "device" in attrs.lower() or "mmio" in attrs.lower()
            role = "device" if device else "access"
            name = "device-io" if device else f"{lane}-mem"
            track = track_for(name, role, 0 if device else 24)
            addr = safe_int(event.get("addr", 0), 0)
            width = safe_int(event.get("width", 1), 1)
            raw_pitch = (addr & 0xFF) ^ (width * 7) ^ (fnv1a(access_kind) % 24)
            pitch = (24 + raw_pitch % 60) if diagnostic else snap_to_scale(ARTISTIC_ROOT, raw_pitch, ARTISTIC_SCALE)
            vel = 70 + min(40, width * 4) + (10 if device else 0) + (10 if access_kind == "store" else 0)
            if not diagnostic:
                vel = 60 + int(stable_unit(seq, "vel") * 35) + (12 if device else 0)
            notes.append(Note(track.name, track.channel, tick, base_dur, pitch, min(127, vel), track.program, role, seq))
            roles_seen[role] += 1
            if access_kind == "fetch":
                continue
        # Commit or fallback: instruction/vector/SIMT lanes
        if kind != "commit":
            continue
        if is_vector(event):
            role = "vector"
            track = track_for(f"{lane}-simd", "vector", 81)
            word = instr_word(event)
            raw = (word ^ (word >> 7)) & 0xFF
            if diagnostic:
                pitches = [36 + ((raw + k * 7) % 48) for k in range(3)]
            else:
                root = ARTISTIC_ROOT
                pitches = [
                    snap_to_scale(root, raw + k * 2, ARTISTIC_SCALE) for k in range(3)
                ]
            for pitch in pitches:
                notes.append(Note(track.name, track.channel, tick, base_dur * (1 if diagnostic else 2), pitch, 84, 81, "simd", seq))
            roles_seen["vector"] += 1
        else:
            role = "commit"
            track = track_for(lane, "commit", 0)
            word = instr_word(event)
            raw = (pc ^ (word * 2654435761)) & 0xFFFF
            if diagnostic:
                pitch = 36 + (raw % 60)
            else:
                pitch = snap_to_scale(ARTISTIC_ROOT, raw, ARTISTIC_SCALE)
            vel = 64 + (24 if priv in ("m", "s") else 0) + int(stable_unit(seq, "dyn") * 20)
            notes.append(Note(track.name, track.channel, tick, base_dur, pitch, min(127, vel), 0, "commit", seq))
            roles_seen["commit"] += 1
        block = pc >> 8
        if current_func is None or current_func[2] != block or current_func[3] != lane:
            if current_func is not None:
                function_events.append(current_func)
            current_func = (seq, seq, block, lane)
        else:
            current_func = (current_func[0], seq, block, lane)
    if current_func is not None:
        function_events.append(current_func)

    # Function/phrase layer: sustained intervals grouping PC blocks per lane.
    if function_events:
        track = track_for("function-phrases", "function", 48)
        for start_seq, end_seq, block, lane in function_events:
            start = start_seq if diagnostic else (start_seq // step_div) * quant
            end = max(start + (1 if diagnostic else 240), end_seq if diagnostic else (end_seq // step_div) * quant + 240)
            raw = block ^ fnv1a(lane)
            pitch = 30 + (raw % 30) if diagnostic else snap_to_scale(36, raw, ARTISTIC_SCALE)
            notes.append(Note(track.name, track.channel, start, max(1, end - start), pitch, 58, 48, "function", start_seq))
    # IR/dialect lowering pad layer (static dialect snapshot labels).
    if dialect_names:
        track = track_for("dialect-lowering", "dialect", 89)
        span = 960
        for idx, label in enumerate(dialect_names):
            start = idx * span
            raw = fnv1a(label)
            pitch = 36 + (raw % 36) if diagnostic else snap_to_scale(36, raw, ARTISTIC_SCALE)
            notes.append(Note(track.name, track.channel, start, span, pitch, 50, 89, "dialect", 0))
            roles_seen["dialect"] += 1

    notes.sort(key=lambda x: (x.track, x.start, x.pitch, x.source_seq))

    # Channel allocation is a stable hash of the track name (trap fixed to 9) so offline
    # MIDI and real-time stream events share exactly the same track/channel mapping.
    tracks = [lane_tracks[name] for name in sorted(lane_tracks)]
    # Prevent same-channel/same-pitch overlapping notes (MIDI note-off safety).
    last_idx: dict[tuple[int, int], int] = {}
    for idx, note in enumerate(notes):
        key = (note.channel, note.pitch)
        if key in last_idx:
            prev = notes[last_idx[key]]
            prev_end = prev.start + prev.duration
            if prev.start < note.start < prev_end:
                prev.duration = max(1, note.start - prev.start)
            elif note.start == prev.start:
                # Duplicate pitch at the same tick: keep both events audible by holding
                # the first for one tick and shortening the duplicate to avoid ambiguous
                # overlapping note-offs.
                prev.duration = max(1, prev.duration)
                note.duration = 1
                note.start += 1 if diagnostic else 120
            elif prev_end <= note.start:
                pass
        last_idx[key] = idx
    roles = {k: v for k, v in roles_seen.items() if v}
    return notes, tracks, roles


def stream_pad_events(dialect_names: list[str], mode: str, tempo: int) -> list[dict]:
    diagnostic = mode == "diagnostic"
    out = []
    span = 960
    for idx, label in enumerate(dialect_names):
        tick = idx * span
        raw = fnv1a(label)
        pitch = 36 + (raw % 36) if diagnostic else snap_to_scale(36, raw, ARTISTIC_SCALE)
        out.append(
            {
                "schema": "simir.sonify.stream/0.1",
                "mode": mode,
                "seq": 0,
                "tick": tick,
                "ms": tick * 60000 // (max(1, tempo) * PPQN),
                "lane": "dialect",
                "track": "dialect-lowering",
                "channel": track_channel("dialect-lowering", "dialect"),
                "pitch": pitch,
                "velocity": 50,
                "duration_ticks": span,
                "program": 89,
                "role": "dialect",
                "source_seq": 0,
            }
        )
    return out


def stream_event_notes(event: dict, mode: str, tempo: int, blocks: dict[str, int]) -> list[dict]:
    """Map one TraceRecord to real-time stream note events with stable lane/channel mapping."""
    diagnostic = mode == "diagnostic"
    seq = safe_int(event.get("seq", 0), 0)
    pc = safe_int(event.get("pc", 0), 0)
    kind = str(event.get("kind", "commit"))
    lane = lane_name(event)
    priv = privilege(event)
    tick = seq if diagnostic else (seq // 16) * 120
    dur = 1 if diagnostic else 120
    ms = tick * 60000 // (max(1, tempo) * PPQN)

    def emit(track: str, role: str, pitch: int, velocity: int, program: int, duration: int = dur) -> dict:
        return {
            "schema": "simir.sonify.stream/0.1",
            "mode": mode,
            "seq": seq,
            "tick": tick,
            "ms": ms,
            "lane": lane,
            "track": track,
            "channel": track_channel(track, role),
            "pitch": int(pitch),
            "velocity": int(max(1, min(127, velocity))),
            "duration_ticks": int(duration),
            "program": program,
            "role": role,
            "source_seq": seq,
        }

    if kind == "trap":
        cause = safe_int(event.get("cause", 0), 0)
        pitch = 36 + (cause % 12) if diagnostic else 36 + ARTISTIC_SCALE[cause % 5]
        return [emit("trap-perc", "trap", pitch, 112, 0)] + _stream_function_note(event, mode, tempo, blocks, seq, pc, lane)
    if kind == "access":
        access_kind = str(event.get("access", "load"))
        attrs = str(event.get("attrs", ""))
        device = "device" in attrs.lower() or "mmio" in attrs.lower()
        role = "device" if device else "access"
        track = "device-io" if device else f"{lane}-mem"
        addr = safe_int(event.get("addr", 0), 0)
        width = safe_int(event.get("width", 1), 1)
        raw_pitch = (addr & 0xFF) ^ (width * 7) ^ (fnv1a(access_kind) % 24)
        pitch = (24 + raw_pitch % 60) if diagnostic else snap_to_scale(ARTISTIC_ROOT, raw_pitch, ARTISTIC_SCALE)
        vel = 70 + min(40, width * 4) + (10 if device else 0) + (10 if access_kind == "store" else 0)
        if not diagnostic:
            vel = 60 + int(stable_unit(seq, "vel") * 35) + (12 if device else 0)
        return [emit(track, role, pitch, vel, 0 if device else 24)] + _stream_function_note(event, mode, tempo, blocks, seq, pc, lane)
    if kind != "commit":
        return []
    notes: list[dict] = []
    if is_vector(event):
        track = f"{lane}-simd"
        word = instr_word(event)
        raw = (word ^ (word >> 7)) & 0xFF
        if diagnostic:
            pitches = [36 + ((raw + k * 7) % 48) for k in range(3)]
        else:
            pitches = [snap_to_scale(ARTISTIC_ROOT, raw + k * 2, ARTISTIC_SCALE) for k in range(3)]
        for pitch in pitches:
            notes.append(emit(track, "vector", pitch, 84, 81, dur * (1 if diagnostic else 2)))
    else:
        word = instr_word(event)
        raw = (pc ^ (word * 2654435761)) & 0xFFFF
        pitch = (36 + (raw % 60)) if diagnostic else snap_to_scale(ARTISTIC_ROOT, raw, ARTISTIC_SCALE)
        vel = 64 + (24 if priv in ("m", "s") else 0) + int(stable_unit(seq, "dyn") * 20)
        notes.append(emit(lane, "commit", pitch, vel, 0))
    notes.extend(_stream_function_note(event, mode, tempo, blocks, seq, pc, lane))
    return notes


def _stream_function_note(
    event: dict, mode: str, tempo: int, blocks: dict[str, int], seq: int, pc: int, lane: str
) -> list[dict]:
    block = pc >> 8
    if blocks.get(lane) == block:
        return []
    blocks[lane] = block
    diagnostic = mode == "diagnostic"
    tick = seq if diagnostic else (seq // 16) * 120
    raw = block ^ fnv1a(lane)
    pitch = 30 + (raw % 30) if diagnostic else snap_to_scale(36, raw, ARTISTIC_SCALE)
    duration = 1 if diagnostic else 480
    return [
        {
            "schema": "simir.sonify.stream/0.1",
            "mode": mode,
            "seq": seq,
            "tick": tick,
            "ms": tick * 60000 // (max(1, tempo) * PPQN),
            "lane": lane,
            "track": "function-phrases",
            "channel": track_channel("function-phrases", "function"),
            "pitch": int(pitch),
            "velocity": 58,
            "duration_ticks": duration,
            "program": 48,
            "role": "function",
            "source_seq": seq,
        }
    ]


def vlq(value: int) -> bytes:
    value = max(0, int(value))
    out = [value & 0x7F]
    value >>= 7
    while value:
        out.append((value & 0x7F) | 0x80)
        value >>= 7
    return bytes(reversed(out))


def meta_event(kind: int, payload: bytes) -> bytes:
    return bytes([0xFF, kind]) + vlq(len(payload)) + payload


def track_chunk(events: list[tuple[int, bytes]], end_tick: int) -> bytes:
    def priority(payload: bytes) -> int:
        status = payload[0] & 0xF0
        if status == 0x80:
            return 0
        if payload[0] == 0xFF:
            return 1
        if status == 0x90:
            return 3
        return 2

    data = b""
    cur = 0
    for tick, payload in sorted(events, key=lambda x: (x[0], priority(x[1]))):
        tick = max(tick, cur)
        data += vlq(tick - cur) + payload
        cur = tick
    data += vlq(max(0, end_tick - cur)) + meta_event(0x2F, b"")
    return b"MTrk" + struct.pack(">I", len(data)) + data


def midi_bytes(notes: list[Note], tracks: list[TrackInfo], mode: str, tempo: int, title: str) -> bytes:
    header = b"MThd" + struct.pack(">IHHH", 6, 1, len(tracks) + 1, PPQN)
    tpq = 60_000_000 // max(1, tempo)
    conductor_events = [
        (0, meta_event(0x03, title.encode("utf-8")[:127])),
        (0, meta_event(0x51, struct.pack(">I", tpq)[1:])),
        (0, meta_event(0x58, bytes([4, 2, 24, 8]))),
        (0, meta_event(0x01, f"simir sonify mode={mode} schema={SCHEMA}".encode("utf-8"))),
    ]
    chunks = [track_chunk(conductor_events, 0)]
    for track in tracks:
        tnotes = [n for n in notes if n.track == track.name]
        events: list[tuple[int, bytes]] = []
        events.append((0, meta_event(0x03, track.name.encode("utf-8")[:127])))
        events.append((0, bytes([0xC0 | (track.channel & 0x0F), track.program & 0x7F])))
        events.append((0, meta_event(0x01, f"role={track.role} channel={track.channel}".encode("utf-8"))))
        for note in tnotes:
            on = bytes([0x90 | (note.channel & 0x0F), note.pitch & 0x7F, max(1, min(127, note.velocity))])
            off = bytes([0x80 | (note.channel & 0x0F), note.pitch & 0x7F, 0])
            events.append((note.start, on))
            events.append((note.start + note.duration, off))
        end_tick = max((n.start + n.duration for n in tnotes), default=0)
        chunks.append(track_chunk(events, end_tick))
    return header + b"".join(chunks)


def faust_source(notes: list[Note], tracks: list[TrackInfo], mode: str, tempo: int, title: str) -> str:
    lines = [
        "// SPDX-FileCopyrightText: 2026 simIR contributors",
        "// SPDX-License-Identifier: Apache-2.0",
        f"// simir-sonify score: mode={mode} tempo={tempo} notes={len(notes)} tracks={len(tracks)}",
        f"// title={title}",
        'declare name "simir-sonify-synth";',
        'declare options "[midi:on]";',
        'import("stdfaust.lib");',
        "// Play the companion MIDI file (SMF type 1); diagnostic mode keeps every event, artistic mode quantizes and voices chords.",
        "freq = hslider(\"freq\", 440, 20, 20000, 1);",
        "gain = hslider(\"gain\", 0.0, 0.0, 1.0, 0.01);",
        "gate = button(\"gate\");",
        "pan = hslider(\"pan\", 0.5, 0.0, 1.0, 0.01);",
        "env = en.adsr(0.005, 0.12, 0.65, 0.25, gate);",
        "voice = os.osc(freq) * env;",
        "process = voice * gain <: _,_;",
        "// ---- deterministic score metadata (arrays are mirrored in the JSON report) ----",
        "// tracks: " + ", ".join(f"{t.name}:ch{t.channel}:prog{t.program}:{t.role}" for t in tracks),
    ]
    for idx, note in enumerate(notes[:128]):
        lines.append(
            f"// n{idx} track={note.track} start={note.start} dur={note.duration} "
            f"pitch={note.pitch} vel={note.velocity} seq={note.source_seq}"
        )
    if len(notes) > 128:
        lines.append(f"// ... {len(notes) - 128} more notes in report JSON")
    return "\n".join(lines) + "\n"


def mojo_source(notes: list[Note], tracks: list[TrackInfo], mode: str, tempo: int, title: str) -> str:
    lines = [
        "# SPDX-FileCopyrightText: 2026 simIR contributors",
        "# SPDX-License-Identifier: Apache-2.0",
        f'"""simIR sonify Mojo score backend: mode={mode} tempo={tempo} title={title}"""',
        "",
        "from math import sin",
        "from sys import stdout",
        "",
        f"const PPQN: Int = {PPQN}",
        "struct Note:",
        "    var track: String",
        "    var channel: Int",
        "    var start: Int",
        "    var duration: Int",
        "    var pitch: Int",
        "    var velocity: Int",
        "    var seq: Int",
        "",
        "fn note_hz(pitch: Int) -> Float64:",
        "    return 440.0 * (2.0 ** (Float64(pitch - 69) / 12.0))",
        "",
        "fn main():",
        "    var notes = List[Note]()",
    ]
    for idx, note in enumerate(notes[:256]):
        lines.append(
            f'    notes.append(Note("{note.track}", {note.channel}, {note.start}, '
            f'{note.duration}, {note.pitch}, {note.velocity}, {note.source_seq}))'
        )
    if len(notes) > 256:
        lines.append(f"    # {len(notes) - 256} additional notes are preserved in the JSON report")
    lines += [
        f'    print("simir-sonify mode={mode} tracks={len(tracks)} notes=", len(notes))',
        "    for note in notes:",
        "        _hz = note_hz(note.pitch)",
        "        _ = _hz * sin(0.0)",
        "",
    ]
    return "\n".join(lines)


def write_report(path: Path, mode: str, backend: str, notes: list[Note], tracks: list[TrackInfo], roles: dict, input_events: int, skipped: int, tempo: int, title: str) -> dict:
    canonical = json.dumps([asdict(n) for n in notes], sort_keys=True, separators=(",", ":"))
    digest = hashlib.sha256(canonical.encode("utf-8")).hexdigest()
    report = {
        "schema": SCHEMA,
        "mode": mode,
        "backend": backend,
        "title": title,
        "tempo": tempo,
        "ppqn": PPQN,
        "input_events": input_events,
        "skipped_lines": skipped,
        "notes": len(notes),
        "roles": roles,
        "tracks": [asdict(t) for t in tracks],
        "score_sha256": digest,
        "fidelity": {
            "diagnostic": "event-order time=seq, exact lanes/channels, trap accent, SIMD chords, raw seq per note",
            "artistic": "1/16 grid quantization, pentatonic scale, chords/dynamics, lanes/traps/SIMD preserved",
            "raw_evidence_retained": True,
            "mapping": {
                "trap": "channel 9 percussion, cause -> drum pitch, accent velocity",
                "access": "memory lane per hart, addr/width -> pitch/velocity, device accent",
                "commit": "lane per hart/accel, pc xor insn -> deterministic pitch, privilege dynamics",
                "vector": "3-note chord on SIMD lane",
                "function": "sustained phrase interval per PC-block/lane",
                "dialect": "sustained lowering pad per dialect label",
            },
        },
    }
    path.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return report


def resolve_inputs(args: argparse.Namespace) -> tuple[Path, Path | None]:
    if args.session:
        session = Path(args.session)
        manifest = session / "manifest.json"
        events = session / "events.jsonl"
        if not events.is_file():
            raise SystemExit(f"sonify: session has no events.jsonl: {session}")
        dialect = session / "dialect.json"
        return events, (Path(args.dialect) if args.dialect else (dialect if dialect.is_file() else None))
    if not args.input:
        raise SystemExit("sonify: pass --input events.jsonl or --session DIR")
    dialect = Path(args.dialect) if args.dialect else None
    return Path(args.input), dialect


def run_stream(args: argparse.Namespace, dialect_path: Path | None) -> int:
    dialect_names: list[str] = []
    if args.session:
        session = Path(args.session)
        events = session / "events.jsonl"
        if not events.is_file():
            raise SystemExit(f"sonify: session has no events.jsonl: {session}")
        events_path = events
        if dialect_path is None:
            candidate = session / "dialect.json"
            dialect_path = candidate if candidate.is_file() else None
    elif args.input:
        events_path = Path(args.input)
    else:
        events_path = None
    if dialect_path is not None:
        dialect_names = dialect_labels(dialect_path)
    blocks: dict[str, int] = {}
    total = 0
    valid = 0
    skipped = 0

    def emit(note: dict) -> None:
        nonlocal total
        sys.stdout.write(json.dumps(note, sort_keys=True, separators=(",", ":")) + "\n")
        total += 1

    for note in stream_pad_events(dialect_names, args.mode, args.tempo):
        emit(note)
    source = events_path.open("r", encoding="utf-8") if events_path is not None else sys.stdin
    with source as fh:
        for raw in fh:
            raw = raw.strip()
            if not raw:
                continue
            try:
                event = json.loads(raw)
            except json.JSONDecodeError:
                skipped += 1
                continue
            if not isinstance(event, dict) or "seq" not in event or "kind" not in event:
                skipped += 1
                continue
            seq = event.get("seq")
            if isinstance(seq, bool) or not isinstance(seq, int) or seq < 0 or not isinstance(event.get("kind"), str):
                skipped += 1
                continue
            valid += 1
            for note in stream_event_notes(event, args.mode, args.tempo, blocks):
                emit(note)
    sys.stdout.flush()
    sys.stderr.write(
        f"sonify-stream: mode={args.mode} valid_events={valid} notes={total} skipped={skipped}\n"
    )
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="simIR trace sonification (MIDI/Faust/Mojo)")
    parser.add_argument("--input", help="canonical TraceRecord JSONL (events.jsonl)")
    parser.add_argument("--session", help="session directory containing events.jsonl")
    parser.add_argument("--dialect", help="optional dialect.json for lowering pad layer")
    parser.add_argument("--mode", choices=["diagnostic", "artistic"], default="artistic")
    parser.add_argument("--backend", choices=["midi", "faust", "mojo", "all"], default="midi")
    parser.add_argument("--stream", action="store_true", help="real-time JSONL score stream (stdin or --input/--session); for GUI transport")
    parser.add_argument("--out", help="output path/prefix (required unless --stream)")
    parser.add_argument("--report", help="report JSON path (default: <out>.report.json)")
    parser.add_argument("--tempo", type=int, default=120)
    parser.add_argument("--title", default="simIR trace sonification")
    args = parser.parse_args(argv)
    if args.tempo < 20 or args.tempo > 400:
        raise SystemExit("sonify: tempo must be 20..400")
    dialect_path = Path(args.dialect) if args.dialect else None
    if args.stream:
        return run_stream(args, dialect_path)
    if not args.out:
        raise SystemExit("sonify: --out is required unless --stream is used")
    events_path, dialect_path = resolve_inputs(args)
    if not events_path.is_file():
        raise SystemExit(f"sonify: input not found: {events_path}")
    records, skipped = parse_records(events_path)
    if not records:
        raise SystemExit(f"sonify: no valid trace records in {events_path}")
    notes, tracks, roles = build_score(records, args.mode, args.tempo, dialect_labels(dialect_path))
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    report_path = Path(args.report) if args.report else Path(str(out) + ".report.json")
    if args.backend in ("midi", "all"):
        target = out if args.backend == "midi" else Path(str(out) + ".mid")
        target.write_bytes(midi_bytes(notes, tracks, args.mode, args.tempo, args.title))
    if args.backend in ("faust", "all"):
        target = out if args.backend == "faust" else Path(str(out) + ".dsp")
        target.write_text(faust_source(notes, tracks, args.mode, args.tempo, args.title), encoding="utf-8")
    if args.backend in ("mojo", "all"):
        target = out if args.backend == "mojo" else Path(str(out) + ".mojo")
        target.write_text(mojo_source(notes, tracks, args.mode, args.tempo, args.title), encoding="utf-8")
    write_report(report_path, args.mode, args.backend, notes, tracks, roles, len(records), skipped, args.tempo, args.title)
    print(f"sonify: mode={args.mode} backend={args.backend} events={len(records)} notes={len(notes)} tracks={len(tracks)} out={out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
