#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0
import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRIPT = HERE / "viz_stream.py"


def load_module():
    spec = importlib.util.spec_from_file_location("viz_stream", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(module)
    return module


class VizStreamTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)
        self.session = self.dir / "session"
        self.session.mkdir()
        recs = [
            {"schema": "simir.trace.view/0.1", "seq": 1, "pc": 0x80000000, "kind": "commit",
             "domain": {"kind": "hart", "hart": 0, "privilege": "m"},
             "insn": "0x00100093", "insn_text": "addi x1,x0,1", "next_pc": 0x80000004},
            {"schema": "simir.trace.view/0.1", "seq": 2, "pc": 0x80000004, "kind": "commit",
             "domain": {"kind": "hart", "hart": 0, "privilege": "m"},
             "insn": "0x02008157", "insn_text": "vadd.vv v2,v3,v4", "next_pc": 0x80000008},
            {"schema": "simir.trace.view/0.1", "seq": 3, "pc": 0x80000008, "kind": "access",
             "domain": {"kind": "hart", "hart": 0, "privilege": "s"},
             "access": "load", "addr": 0x1000, "width": 8, "value": 42, "attrs": "ram"},
            {"schema": "simir.trace.view/0.1", "seq": 4, "pc": 0x8000000C, "kind": "access",
             "domain": {"kind": "accelerator", "dma_id": 2},
             "access": "store", "addr": 0x100000, "width": 4, "value": 7, "attrs": "device"},
            {"schema": "simir.trace.view/0.1", "seq": 5, "pc": 0x80000010, "kind": "trap",
             "domain": {"kind": "hart", "hart": 0, "privilege": "m"},
             "cause": 2, "tval": 0, "epc": 0x80000010, "next_pc": 0x80000000, "insn": "0x00000073"},
            {"schema": "simir.trace.view/0.1", "seq": 6, "pc": 0x80000100, "kind": "commit",
             "domain": {"kind": "hart", "hart": 1, "privilege": "u"},
             "insn": "0x0000006f", "insn_text": "jal x0,0", "next_pc": 0x80000100},
        ]
        (self.session / "events.jsonl").write_text("\n".join(json.dumps(r) for r in recs) + "\n", encoding="utf-8")
        (self.session / "dialect.json").write_text(json.dumps({"dialects": [{"name": "RISCV", "stage": "verify"}, {"name": "PLATFORM-IR", "stage": "lower"}]}), encoding="utf-8")
        self.graph = self.dir / "graph.json"
        self.graph.write_text(json.dumps({"nodes": [{"id": "q", "label": "query"}, {"id": "k", "label": "key"}, {"id": "v", "label": "value"}], "edges": [{"from": "q", "to": "k"}, {"from": "k", "to": "v"}]}), encoding="utf-8")

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def run_cli(self, *args: str) -> subprocess.CompletedProcess:
        return subprocess.run([sys.executable, str(SCRIPT), *args], capture_output=True, text=True)

    def read_frames(self, path: Path) -> list[dict]:
        return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines() if line.strip()]

    def test_scene_rows_edges_degraded_metadata_and_determinism(self) -> None:
        out = self.dir / "out1"
        res = self.run_cli("--session", str(self.session), "--graph", str(self.graph), "--mode", "diagnostic", "--fps", "30", "--out", str(out))
        self.assertEqual(res.returncode, 0, res.stderr)
        scene = json.loads((out / "scene.json").read_text(encoding="utf-8"))
        self.assertEqual(scene["schema"], "simir.viz.scene/0.1")
        row_ids = {r["id"] for r in scene["rows"]}
        for expected in ("hart-0", "hart-1", "hart-0-simd", "hart-0-mem", "device-io", "trap-perc", "function-phrases", "dialect-lowering", "transformer-graph"):
            self.assertIn(expected, row_ids)
        self.assertTrue(any(e["to"] == "memory" for e in scene["edges"]))
        self.assertTrue(any(e["to"].startswith("device-0x") for e in scene["edges"]))
        self.assertTrue(any(e["to"] == "trap-perc" for e in scene["edges"]))
        self.assertTrue(any(e["from"] == "graph:q" and e["to"] == "graph:k" for e in scene["edges"]))
        self.assertIn("degraded", scene["degraded"]["pipeline_stages"])
        self.assertIn("degraded", scene["degraded"]["routing_decisions"])
        self.assertEqual(scene["degraded"]["transformer_graph"], "available")
        self.assertFalse(scene["sampled"])
        self.assertEqual(scene["dropped"], {"rows": 0, "spans": 0})
        manifest = json.loads((out / "manifest.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest["schema"], "simir.viz.manifest/0.1")
        self.assertEqual(len(manifest["scene_sha256"]), 64)
        self.assertTrue(manifest["raw_evidence_retained"])
        out2 = self.dir / "out2"
        self.run_cli("--session", str(self.session), "--graph", str(self.graph), "--mode", "diagnostic", "--fps", "30", "--out", str(out2))
        self.assertEqual((out / "scene.json").read_bytes(), (out2 / "scene.json").read_bytes())
        self.assertEqual((out / "frames.jsonl").read_bytes(), (out2 / "frames.jsonl").read_bytes())

    def test_lod_sampling_and_window_are_explicit(self) -> None:
        out = self.dir / "lod"
        res = self.run_cli("--session", str(self.session), "--mode", "artistic", "--max-spans", "3", "--max-rows", "4", "--seq-from", "2", "--seq-to", "6", "--out", str(out))
        self.assertEqual(res.returncode, 0, res.stderr)
        scene = json.loads((out / "scene.json").read_text(encoding="utf-8"))
        self.assertTrue(scene["sampled"])
        self.assertGreater(scene["dropped"]["spans"], 0)
        self.assertLessEqual(len(scene["spans"]), 3)
        self.assertLessEqual(len(scene["rows"]), 4)
        self.assertGreater(scene["dropped"]["rows"], 0)
        self.assertTrue(all(s["sampled"] and s["stride"] >= 1 for s in scene["spans"]))
        manifest = json.loads((out / "manifest.json").read_text(encoding="utf-8"))
        self.assertTrue(manifest["sampled"])
        self.assertGreater(manifest["dropped"]["spans"], 0)

    def test_frames_are_keyframe_deltas_and_reconstruct_active_spans(self) -> None:
        out = self.dir / "frames"
        res = self.run_cli("--session", str(self.session), "--mode", "diagnostic", "--fps", "10", "--max-frames", "20", "--out", str(out))
        self.assertEqual(res.returncode, 0, res.stderr)
        scene = json.loads((out / "scene.json").read_text(encoding="utf-8"))
        frames = self.read_frames(out / "frames.jsonl")
        self.assertGreater(len(frames), 1)
        self.assertTrue(frames[0]["keyframe"])
        self.assertTrue(all(not f["keyframe"] for f in frames[1:]))
        self.assertTrue(all(f["schema"] == "simir.viz.frame/0.1" for f in frames))
        active = {s["id"] for s in frames[0]["spans"]}
        for idx, frame in enumerate(frames):
            if idx > 0:
                active.difference_update(frame["removed"])
                active.update(s["id"] for s in frame["added"])
            expected = {s["id"] for s in scene["spans"] if s["start_ms"] <= frame["ms"] < s["end_ms"]}
            self.assertEqual(active, expected, f"frame {idx}")
            self.assertEqual(frame["active_count"], len(expected))
        transport = json.loads((out / "transport.json").read_text(encoding="utf-8"))
        self.assertEqual(transport["schema"], "simir.transport.state/0.2")
        self.assertEqual(transport["playhead"]["seq"], 0)
        self.assertEqual(transport["playhead"]["tick"], 0)
        self.assertEqual(transport["playhead"]["ms"], 0)
        self.assertEqual(transport["playhead"]["frame"], 0)

    def test_audio_integration_ms_matches_transport(self) -> None:
        out = self.dir / "av"
        res = self.run_cli("--session", str(self.session), "--mode", "diagnostic", "--tempo", "120", "--with-audio", "--out", str(out))
        self.assertEqual(res.returncode, 0, res.stderr)
        audio = self.read_frames(out / "audio.jsonl")
        self.assertTrue(audio)
        self.assertTrue(all(a["schema"] == "simir.sonify.stream/0.1" for a in audio))
        event_audio = {a["seq"]: a for a in audio if a["role"] in ("commit", "vector", "trap", "access", "device")}
        self.assertTrue(event_audio)
        for seq, note in event_audio.items():
            expected_tick = seq if seq else 0
            self.assertEqual(note["tick"], expected_tick)
            self.assertEqual(note["ms"], expected_tick * 60000 // (120 * 480))
        manifest = json.loads((out / "manifest.json").read_text(encoding="utf-8"))
        self.assertTrue(Path(manifest["audio"]).is_file())

    def test_transport_actions_validate_state(self) -> None:
        mod = load_module()
        tr = mod.Transport("demo", "artistic", 120, 30)
        tr.play()
        tr.seek_seq(32)
        self.assertEqual(tr.tick(), 240)
        self.assertEqual(tr.ms(), 240 * 60000 // (120 * 480))
        self.assertEqual(tr.frame(), mod.frame_for_tick(240, 120, 30))
        tr.set_loop(0, 64)
        tr.set_speed(1.5)
        tr.mute("hart-0")
        tr.set_solo("hart-1")
        self.assertTrue(tr.lane_audible("hart-1"))
        self.assertFalse(tr.lane_audible("hart-0"))
        tr.set_solo(None)
        self.assertFalse(tr.lane_audible("hart-0"))
        tr.unmute("hart-0")
        self.assertTrue(tr.lane_audible("hart-0"))
        with self.assertRaises(ValueError):
            tr.seek_seq(-1)
        with self.assertRaises(ValueError):
            tr.set_loop(10, 5)
        with self.assertRaises(ValueError):
            tr.set_speed(0)
        tr.seek_ms(500)
        self.assertEqual(tr.seq, mod.seq_for_ms(500, "artistic", 120))
        tr.seek_frame(15)  # artistic grid: rounded to the 1/16 grid tick
        self.assertEqual(tr.frame(), 15)
        state = tr.to_dict()
        self.assertEqual(state["schema"], "simir.transport.state/0.2")
        self.assertEqual(state["loop"], [0, 64])
        self.assertEqual(state["speed"], 1.5)
        self.assertIn("seek_frame", state["actions"])

    def test_offline_html_svg_export_and_errors(self) -> None:
        out = self.dir / "export"
        res = self.run_cli("--session", str(self.session), "--fps", "10", "--max-frames", "5", "--export-html", "--export-svg", "--out", str(out))
        self.assertEqual(res.returncode, 0, res.stderr)
        html = (out / "viewer.html").read_text(encoding="utf-8")
        svg = (out / "timeline.svg").read_text(encoding="utf-8")
        self.assertIn("<!doctype html>", html)
        self.assertIn("simIR trace scene", html)
        self.assertIn("<svg", svg)
        self.assertIn("hart-0", svg)
        self.assertIn("trap-perc", svg)
        self.assertNotEqual(self.run_cli("--session", str(self.dir / "missing"), "--out", str(out)).returncode, 0)
        bad_tempo = self.run_cli("--session", str(self.session), "--tempo", "5", "--out", str(out))
        self.assertNotEqual(bad_tempo.returncode, 0)
        err = json.loads(bad_tempo.stderr)
        self.assertEqual(err["schema"], "simir.viz.error/0.1")
        self.assertEqual(err["code"], "invalid_argument")
        self.assertTrue(err["hint"])
        self.assertNotEqual(self.run_cli("--session", str(self.session), "--fps", "0", "--out", str(out)).returncode, 0)


if __name__ == "__main__":
    unittest.main()
