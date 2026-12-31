#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0
"""Real-workload HCI backend test: real Linux boot + BERT/YOLO event traces.

Runs with real sampled traces generated from complete Linux boot + BERT/YOLO guests
(SIMIR_REAL_TRACE_BERT / SIMIR_REAL_TRACE_YOLO, default .stage/real-trace/*.events.jsonl).
Skipped when absent unless --require is passed.
"""

from __future__ import annotations

import argparse
import json
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
VIZ = HERE / "viz_stream.py"
SONIFY = HERE.parent / "sonify" / "sonify.py"
PPQN = 480


def load_events(path: Path) -> list[dict]:
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines() if line.strip()]


def run_backend(events: Path, out: Path, *extra: str) -> tuple[float, subprocess.CompletedProcess]:
    t0 = time.perf_counter()
    res = subprocess.run(
        [sys.executable, str(VIZ), "--input", str(events), "--out", str(out), *extra],
        capture_output=True, text=True,
    )
    elapsed = time.perf_counter() - t0
    if res.returncode != 0:
        raise AssertionError(f"backend failed rc={res.returncode}: {res.stderr}")
    return elapsed, res


def reconstruct_frames(scene: dict, frames: list[dict]) -> None:
    assert frames and frames[0]["keyframe"], "first frame must be keyframe"
    assert all(not f["keyframe"] for f in frames[1:]), "deltas expected after keyframe"
    active = {s["id"] for s in frames[0]["spans"]}
    for idx, frame in enumerate(frames):
        if idx > 0:
            active.difference_update(frame["removed"])
            active.update(s["id"] for s in frame["added"])
        expected = {s["id"] for s in scene["spans"] if s["start_ms"] <= frame["ms"] < s["end_ms"]}
        if active != expected:
            missing = sorted(expected - active)[:3]
            extra = sorted(active - expected)[:3]
            raise AssertionError(f"frame {idx} mismatch missing={missing} extra={extra}")
        if frame["active_count"] != len(expected):
            raise AssertionError(f"frame {idx} active_count {frame['active_count']} != {len(expected)}")


def test_real_trace(name: str, path: Path, tmp: Path) -> dict:
    events = load_events(path)
    assert len(events) >= 1000, f"{name}: real trace too small: {len(events)}"
    event_seqs = {int(e["seq"]) for e in events}
    kinds = {str(e["kind"]) for e in events}
    transitions = {str(e.get("access")) for e in events if e.get("kind") == "access"}
    assert "commit" in kinds and "access" in kinds, f"{name}: missing canonical kinds {kinds}"
    # Real complete Linux boot + workload trace must span millions of steps.
    assert max(event_seqs) >= 50_000_000, f"{name}: trace does not look like a full Linux+workload run (seq_max={max(event_seqs)})"
    assert "device" in {e.get("attrs", "") for e in events if e.get("kind") == "access"} or "load" in transitions or "store" in transitions
    out = tmp / name
    timings = []
    core_timings = []
    scene_bytes = None
    frames_bytes = None
    for _ in range(2):
        core_elapsed, _res = run_backend(path, out, "--mode", "diagnostic", "--fps", "30")
        core_timings.append(core_elapsed)
        elapsed, _res = run_backend(path, out, "--mode", "diagnostic", "--fps", "30", "--with-audio", "--export-html", "--export-svg")
        timings.append(elapsed)
        current = (out / "scene.json").read_bytes()
        current_frames = (out / "frames.jsonl").read_bytes()
        if scene_bytes is None:
            scene_bytes = current
            frames_bytes = current_frames
        else:
            assert current == scene_bytes, f"{name}: scene.json not deterministic"
            assert current_frames == frames_bytes, f"{name}: frames.jsonl not deterministic"
    tmp_ref = tmp / "refs"
    tmp_ref.mkdir(exist_ok=True)
    ref = tmp_ref / name
    run_backend(path, ref, "--mode", "diagnostic", "--fps", "30", "--with-audio")
    assert (out / "scene.json").read_bytes() == (ref / "scene.json").read_bytes()
    assert (out / "frames.jsonl").read_bytes() == (ref / "frames.jsonl").read_bytes()
    assert (out / "audio.jsonl").read_bytes() == (ref / "audio.jsonl").read_bytes()
    scene = json.loads((out / "scene.json").read_text(encoding="utf-8"))
    frames = [json.loads(l) for l in (out / "frames.jsonl").read_text(encoding="utf-8").splitlines() if l.strip()]
    manifest = json.loads((out / "manifest.json").read_text(encoding="utf-8"))
    transport = json.loads((out / "transport.json").read_text(encoding="utf-8"))
    audio = [json.loads(l) for l in (out / "audio.jsonl").read_text(encoding="utf-8").splitlines() if l.strip()]
    assert scene["schema"] == "simir.viz.scene/0.1" and scene["mode"] == "diagnostic"
    assert transport["schema"] == "simir.transport.state/0.2"
    assert manifest["schema"] == "simir.viz.manifest/0.1"
    assert manifest["raw_evidence_retained"] is True
    assert manifest["input_events"] == len(events), f"{name}: input_events mismatch"
    assert manifest["skipped_lines"] == 0, f"{name}: real canonical trace has skipped lines"
    assert scene["sampled"] is False and scene["dropped"]["spans"] == 0 and scene["dropped"]["rows"] == 0
    # Real workloads exceed the edge budget; truncation must be explicit, not silent.
    assert scene["limits"]["max_edges"] == 4096
    assert len(scene["edges"]) <= scene["limits"]["max_edges"]
    assert scene["dropped"]["edges"] > 0, f"{name}: expected real workload edges beyond 4096"
    assert manifest["dropped"]["edges"] == scene["dropped"]["edges"]
    assert manifest["frames_total"] > len(frames) and manifest["frames_truncated"] is True
    assert manifest["frames"] == len(frames)
    assert manifest["frame_window"]["start_frame"] == 0
    assert manifest["frame_window"]["end_frame"] == len(frames) - 1
    assert manifest["frame_window"]["start_ms"] == 0
    assert manifest["frame_window"]["end_ms"] == round((len(frames) - 1) * 1000 / 30)
    assert scene["degraded"]["transformer_graph"].startswith("unavailable")
    assert "degraded" in scene["degraded"]["pipeline_stages"]
    row_ids = {r["id"] for r in scene["rows"]}
    role_counts: dict[str, int] = {}
    for span in scene["spans"]:
        role_counts[span["role"]] = role_counts.get(span["role"], 0) + 1
    assert any(r.startswith("hart-") for r in row_ids), f"{name}: no hart rows"
    assert any(r.endswith("-mem") for r in row_ids) or "device-io" in row_ids, f"{name}: no memory/device rows"
    assert role_counts.get("commit", 0) > 0 and role_counts.get("access", 0) > 0, f"{name}: missing commit/access layers"
    assert role_counts.get("vector", 0) > 0, f"{name}: real workload trace has no SIMD/vector spans"
    assert role_counts.get("device", 0) > 0, f"{name}: real Linux trace has no device spans"
    assert role_counts.get("function", 0) > 0, f"{name}: no function phrase spans"
    assert scene["spans"], f"{name}: empty spans"
    # Provenance + source consistency: each span references a real input seq or 0 for dialect.
    for span in scene["spans"]:
        assert int(span["source_seq"]) in event_seqs or int(span["source_seq"]) == 0, f"{name}: bad source_seq {span['source_seq']}"
        assert span["start_ms"] >= 0 and span["end_ms"] > span["start_ms"]
    assert len(scene["edges"]) > 0, f"{name}: no access/routing edges"
    reconstruct_frames(scene, frames)
    # Transport/audio sync on real trace: same seq -> same tick/ms mapping.
    live_audio = {int(a["seq"]): a for a in audio if a.get("role") in ("commit", "vector", "trap", "access", "device")}
    common = sorted(set(live_audio) & event_seqs)
    assert len(common) >= 100, f"{name}: too few synced audio/event seqs: {len(common)}"
    for seq in common[:500]:
        note = live_audio[seq]
        assert note["tick"] == seq, f"{name}: diagnostic tick mismatch seq={seq}"
        assert note["ms"] == seq * 60000 // (120 * PPQN), f"{name}: ms mismatch seq={seq}"
    assert len(audio) > 0 and len(frames) > 0
    html_bytes = (out / "viewer.html").stat().st_size
    svg_bytes = (out / "timeline.svg").stat().st_size
    assert html_bytes > 1024 and svg_bytes > 1024
    # User scenario: tight window around the tail (real workload region), then LOD bound.
    tail_path = tmp / f"{name}.tail.jsonl"
    seq_lo = max(event_seqs) - 200000
    seq_hi = max(event_seqs)
    tail = [e for e in events if seq_lo <= int(e["seq"]) <= seq_hi]
    tail_path.write_text("\n".join(json.dumps(e, sort_keys=True) for e in tail) + "\n", encoding="utf-8")
    tail_out = tmp / f"{name}.tail"
    tail_elapsed, _ = run_backend(tail_path, tail_out, "--seq-from", str(seq_lo), "--seq-to", str(seq_hi), "--with-audio")
    tail_scene = json.loads((tail_out / "scene.json").read_text(encoding="utf-8"))
    assert tail_scene["spans"], f"{name}: empty tail scene"
    assert all(seq_lo <= int(s["source_seq"]) <= seq_hi for s in tail_scene["spans"] if int(s["source_seq"])), f"{name}: tail source_seq leak"
    # Full-trace frame window into the workload region via --start-ms (absolute frame numbers).
    max_span_ms = max(int(s["end_ms"]) for s in scene["spans"])
    anchor = scene["spans"][-10]
    window_start_ms = max(0, int(anchor["start_ms"]) - 100)
    window_out = tmp / f"{name}.window"
    window_elapsed, _ = run_backend(path, window_out, "--mode", "diagnostic", "--fps", "30", "--max-frames", "60", "--start-ms", str(window_start_ms))
    window_scene = json.loads((window_out / "scene.json").read_text(encoding="utf-8"))
    window_frames = [json.loads(l) for l in (window_out / "frames.jsonl").read_text(encoding="utf-8").splitlines() if l.strip()]
    window_manifest = json.loads((window_out / "manifest.json").read_text(encoding="utf-8"))
    expected_start = window_start_ms * 30 // 1000
    assert window_frames and window_frames[0]["frame"] == expected_start, f"{name}: window frame numbering mismatch"
    assert window_frames[0]["keyframe"] and all(not f["keyframe"] for f in window_frames[1:])
    assert window_manifest["frame_window"]["start_frame"] == expected_start
    assert window_manifest["frame_window"]["end_frame"] == expected_start + len(window_frames) - 1
    assert window_manifest["frames_truncated"] is True
    assert window_manifest["frames_total"] == manifest["frames_total"]
    assert max_span_ms > window_start_ms
    reconstruct_frames(window_scene, window_frames)
    assert any(f["active_count"] > 0 for f in window_frames), f"{name}: workload window has no active spans"
    lod_out = tmp / f"{name}.lod"
    start = time.perf_counter()
    run_backend(path, lod_out, "--max-spans", "256", "--max-rows", "8", "--max-frames", "24")
    lod_time = time.perf_counter() - start
    lod_scene = json.loads((lod_out / "scene.json").read_text(encoding="utf-8"))
    assert lod_scene["sampled"] is True and lod_scene["dropped"]["spans"] > 0 and lod_scene["dropped"]["rows"] > 0
    assert len(lod_scene["spans"]) <= 256 and len(lod_scene["rows"]) <= 8
    lod_frames = [json.loads(l) for l in (lod_out / "frames.jsonl").read_text(encoding="utf-8").splitlines() if l.strip()]
    assert all(f["sampled"] for f in lod_frames)
    # Artistic mode real trace sanity.
    art_out = tmp / f"{name}.art"
    run_backend(path, art_out, "--mode", "artistic", "--max-frames", "16")
    art_scene = json.loads((art_out / "scene.json").read_text(encoding="utf-8"))
    assert art_scene["mode"] == "artistic" and art_scene["spans"]
    # Backend generation budget for a real sampled full-boot workload trace.
    assert min(core_timings) < 3.0, f"{name}: core scene+frames generation too slow: {core_timings}"
    assert tail_elapsed < 2.0, f"{name}: window query too slow: {tail_elapsed}"
    assert lod_time < 3.0, f"{name}: LOD generation too slow: {lod_time}"
    assert window_elapsed < 3.0, f"{name}: frame window generation too slow: {window_elapsed}"
    return {
        "name": name,
        "input_events": len(events),
        "seq_min": min(event_seqs),
        "seq_max": max(event_seqs),
        "scene_rows": len(scene["rows"]),
        "scene_spans": len(scene["spans"]),
        "scene_edges": len(scene["edges"]),
        "scene_edges_dropped": scene["dropped"]["edges"],
        "frames": len(frames),
        "frames_total": manifest["frames_total"],
        "frame_window": manifest["frame_window"],
        "window_start_ms": window_start_ms,
        "window_frames": len(window_frames),
        "window_seconds": round(window_elapsed, 4),
        "audio_notes": len(audio),
        "synced_seqs": len(common),
        "cli_seconds_runs": [round(t, 4) for t in timings],
        "cli_seconds_best": round(min(timings), 4),
        "cli_seconds_mean": round(statistics.mean(timings), 4),
        "core_seconds_runs": [round(t, 4) for t in core_timings],
        "core_seconds_best": round(min(core_timings), 4),
        "core_seconds_mean": round(statistics.mean(core_timings), 4),
        "lod_seconds": round(lod_time, 4),
        "tail_seconds": round(tail_elapsed, 4),
        "scene_bytes": len(scene_bytes),
        "html_bytes": html_bytes,
        "svg_bytes": svg_bytes,
        "tail_events": len(tail),
        "tail_spans": len(tail_scene["spans"]),
        "role_counts": role_counts,
        "row_ids": sorted(row_ids),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="real Linux+BERT/YOLO trace HCI backend test")
    parser.add_argument("--bert", default=str(Path(__file__).resolve().parents[2] / ".stage/real-trace/bert.events.jsonl"))
    parser.add_argument("--yolo", default=str(Path(__file__).resolve().parents[2] / ".stage/real-trace/yolo.events.jsonl"))
    parser.add_argument("--require", action="store_true")
    args = parser.parse_args()
    paths = {"bert": Path(args.bert), "yolo": Path(args.yolo)}
    missing = [name for name, p in paths.items() if not p.is_file()]
    if missing:
        msg = f"real-trace HCI test: missing traces {missing}; capture with scripts/check-viz-real.sh --capture"
        if args.require:
            raise SystemExit(msg)
        print(msg)
        return 0
    results = []
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        for name, path in paths.items():
            results.append(test_real_trace(name, path, tmp))
    print(json.dumps({"schema": "simir.viz.real_trace_test/0.1", "ok": True, "results": results}, indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
