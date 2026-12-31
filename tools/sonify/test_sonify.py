#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0
import json
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRIPT = HERE / "sonify.py"


def read_records(path: Path) -> list[dict]:
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines() if line.strip()]


def midi_summary(data: bytes) -> dict:
    assert data[:4] == b"MThd"
    fmt, ntrks, div = struct.unpack(">HHH", data[8:14])
    assert fmt == 1 and div == 480
    pos = 14
    tracks = []
    for _ in range(ntrks):
        assert data[pos : pos + 4] == b"MTrk"
        length = struct.unpack(">I", data[pos + 4 : pos + 8])[0]
        body = data[pos + 8 : pos + 8 + length]
        pos += 8 + length
        name = None
        channel = None
        program = None
        notes_on = []
        notes_off = 0
        running = 0
        i = 0
        tick = 0

        def vlq(idx: int) -> tuple[int, int]:
            value = 0
            while True:
                b = body[idx]
                idx += 1
                value = (value << 7) | (b & 0x7F)
                if not b & 0x80:
                    return value, idx

        while i < len(body):
            delta, i = vlq(i)
            tick += delta
            status = body[i]
            i += 1
            if status & 0x80:
                running = status
            else:
                status = running
                i -= 1
            if status == 0xFF:
                meta = body[i]
                i += 1
                length, i = vlq(i)
                payload = body[i : i + length]
                i += length
                if meta == 0x03 and name is None:
                    name = payload.decode("utf-8", "replace")
                if meta == 0x2F:
                    break
            elif status & 0xF0 in (0xC0, 0xD0):
                data1 = body[i]
                i += 1
                if status & 0xF0 == 0xC0 and program is None:
                    program = data1
                    channel = status & 0x0F
            else:
                data1, data2 = body[i], body[i + 1]
                i += 2
                kind = status & 0xF0
                if kind == 0x90 and data2 > 0:
                    channel = status & 0x0F
                    notes_on.append((tick, data1, data2))
                elif kind == 0x80 or (kind == 0x90 and data2 == 0):
                    notes_off += 1
        tracks.append(
            {
                "name": name,
                "channel": channel,
                "program": program,
                "notes_on": notes_on,
                "notes_off": notes_off,
            }
        )
    return {"tracks": tracks, "division": div}


class SonifyTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)
        self.events = self.dir / "events.jsonl"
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
        self.events.write_text("\n".join(json.dumps(r) for r in recs) + "\n", encoding="utf-8")
        self.dialect = self.dir / "dialect.json"
        self.dialect.write_text(json.dumps({"dialects": [{"name": "RISCV", "stage": "verify"}, {"name": "PLATFORM-IR", "stage": "lower"}]}), encoding="utf-8")

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def run_cli(self, *args: str) -> subprocess.CompletedProcess:
        return subprocess.run([sys.executable, str(SCRIPT), *args], capture_output=True, text=True)

    def test_diagnostic_midi_preserves_lanes_chords_traps_and_timing(self) -> None:
        out = self.dir / "diag.mid"
        report = self.dir / "diag.json"
        res = self.run_cli("--input", str(self.events), "--dialect", str(self.dialect), "--mode", "diagnostic", "--backend", "midi", "--out", str(out), "--report", str(report))
        self.assertEqual(res.returncode, 0, res.stderr)
        data = out.read_bytes()
        summary = midi_summary(data)
        names = [t["name"] for t in summary["tracks"]]
        for expected in ("hart-0", "hart-1", "hart-0-simd", "hart-0-mem", "device-io", "trap-perc", "function-phrases", "dialect-lowering"):
            self.assertIn(expected, names)
        trap = next(t for t in summary["tracks"] if t["name"] == "trap-perc")
        self.assertEqual(trap["channel"], 9)
        simd = next(t for t in summary["tracks"] if t["name"] == "hart-0-simd")
        self.assertEqual(len(simd["notes_on"]), 3)  # three-note chord
        self.assertEqual(len({pitch for _, pitch, _ in simd["notes_on"]}), 3)
        self.assertTrue(all(0 <= pitch <= 127 and 1 <= vel <= 127 for t in summary["tracks"] for _, pitch, vel in t["notes_on"]))
        diag = json.loads(report.read_text(encoding="utf-8"))
        self.assertEqual(diag["schema"], "simir.sonify.manifest/0.1")
        self.assertEqual(diag["input_events"], 6)
        self.assertGreaterEqual(diag["roles"]["vector"], 1)
        self.assertGreaterEqual(diag["roles"]["trap"], 1)
        self.assertGreaterEqual(diag["roles"]["dialect"], 2)
        self.assertTrue(diag["fidelity"]["raw_evidence_retained"])
        # deterministic repeat
        out2 = self.dir / "diag2.mid"
        self.run_cli("--input", str(self.events), "--dialect", str(self.dialect), "--mode", "diagnostic", "--backend", "midi", "--out", str(out2), "--report", str(self.dir / "d2.json"))
        self.assertEqual(data, out2.read_bytes())

    def test_artistic_quantizes_to_pentatonic_grid_but_keeps_semantics(self) -> None:
        out = self.dir / "art.mid"
        report = self.dir / "art.json"
        res = self.run_cli("--input", str(self.events), "--dialect", str(self.dialect), "--mode", "artistic", "--backend", "midi", "--out", str(out), "--report", str(report))
        self.assertEqual(res.returncode, 0, res.stderr)
        summary = midi_summary(out.read_bytes())
        notes = [(tick, pitch) for t in summary["tracks"] for tick, pitch, _ in t["notes_on"]]
        starts = {tick for tick, _ in notes}
        self.assertTrue(all(tick % 120 == 0 for tick in starts))
        self.assertTrue(all((pitch - 48) % 12 in {0, 2, 4, 7, 9} for _, pitch in notes))
        trap = next(t for t in summary["tracks"] if t["name"] == "trap-perc")
        self.assertEqual(trap["channel"], 9)
        simd = next(t for t in summary["tracks"] if t["name"] == "hart-0-simd")
        self.assertEqual(len(simd["notes_on"]), 3)
        roles = json.loads(report.read_text(encoding="utf-8"))["roles"]
        self.assertGreaterEqual(roles["vector"], 1)
        self.assertGreaterEqual(roles["trap"], 1)

    def test_faust_mojo_all_backends_and_report(self) -> None:
        prefix = self.dir / "score"
        report = self.dir / "all.json"
        res = self.run_cli("--input", str(self.events), "--mode", "artistic", "--backend", "all", "--out", str(prefix), "--report", str(report), "--tempo", "96")
        self.assertEqual(res.returncode, 0, res.stderr)
        for suffix in (".mid", ".dsp", ".mojo"):
            self.assertTrue(Path(str(prefix) + suffix).is_file(), suffix)
        dsp = Path(str(prefix) + ".dsp").read_text(encoding="utf-8")
        self.assertIn('declare name "simir-sonify-synth";', dsp)
        self.assertIn("process =", dsp)
        self.assertIn("simir-sonify score", dsp)
        mojo = Path(str(prefix) + ".mojo").read_text(encoding="utf-8")
        self.assertIn("struct Note:", mojo)
        self.assertIn("fn main():", mojo)
        self.assertIn("simir-sonify", mojo)
        rep = json.loads(report.read_text(encoding="utf-8"))
        self.assertEqual(rep["backend"], "all")
        self.assertEqual(rep["tempo"], 96)
        self.assertGreaterEqual(rep["notes"], 6)
        self.assertEqual(len(rep["score_sha256"]), 64)

    def test_session_directory_input_and_error_paths(self) -> None:
        session = self.dir / "session"
        session.mkdir()
        (session / "events.jsonl").write_text(self.events.read_text(encoding="utf-8"), encoding="utf-8")
        (session / "dialect.json").write_text(self.dialect.read_text(encoding="utf-8"), encoding="utf-8")
        out = self.dir / "session.mid"
        res = self.run_cli("--session", str(session), "--backend", "midi", "--out", str(out))
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertTrue(out.is_file())
        self.assertIn("dialect-lowering", [t["name"] for t in midi_summary(out.read_bytes())["tracks"]])
        self.assertNotEqual(self.run_cli("--session", str(self.dir / "missing"), "--backend", "midi", "--out", str(out)).returncode, 0)
        bad = self.dir / "bad.jsonl"
        bad.write_text("not-json\n", encoding="utf-8")
        self.assertNotEqual(self.run_cli("--input", str(bad), "--out", str(out)).returncode, 0)


    def test_stream_mode_emits_jsonl_with_same_track_and_chords(self) -> None:
        payload = self.events.read_text(encoding="utf-8")
        res = subprocess.run(
            [sys.executable, str(SCRIPT), "--stream", "--mode", "diagnostic", "--dialect", str(self.dialect), "--tempo", "120"],
            input=payload, capture_output=True, text=True,
        )
        self.assertEqual(res.returncode, 0, res.stderr)
        notes = [json.loads(line) for line in res.stdout.splitlines() if line.strip()]
        self.assertTrue(all(n["schema"] == "simir.sonify.stream/0.1" for n in notes))
        self.assertTrue(all(n["ms"] == n["tick"] * 60000 // (120 * 480) for n in notes))
        self.assertTrue(any(n["role"] == "dialect" and n["track"] == "dialect-lowering" for n in notes))
        self.assertTrue(any(n["role"] == "trap" and n["channel"] == 9 for n in notes))
        simd = [n for n in notes if n["role"] == "vector"]
        self.assertEqual(len(simd), 3)
        self.assertEqual(len({n["pitch"] for n in simd}), 3)
        self.assertEqual(len({n["seq"] for n in simd}), 1)
        self.assertTrue(any(n["lane"] == "hart-1" for n in notes))
        self.assertTrue(any(n["role"] == "device" and n["track"] == "device-io" for n in notes))
        res2 = subprocess.run(
            [sys.executable, str(SCRIPT), "--stream", "--mode", "diagnostic", "--dialect", str(self.dialect), "--tempo", "120"],
            input=payload, capture_output=True, text=True,
        )
        self.assertEqual(res.stdout, res2.stdout)
        art = subprocess.run(
            [sys.executable, str(SCRIPT), "--stream", "--mode", "artistic", "--tempo", "120"],
            input=payload, capture_output=True, text=True,
        )
        self.assertEqual(art.returncode, 0, art.stderr)
        art_notes = [json.loads(line) for line in art.stdout.splitlines() if line.strip()]
        self.assertTrue(all(n["tick"] % 120 == 0 for n in art_notes))
        self.assertTrue(any(n["role"] == "vector" for n in art_notes))

    def test_malformed_stream_and_offline_inputs_skip_explicitly(self) -> None:
        bad = self.dir / "malformed.jsonl"
        raw_lines = [
            "not json",
            json.dumps(["not", "an", "object"]),
            json.dumps({"kind": "commit"}),
            json.dumps({"seq": True, "kind": "commit"}),
            json.dumps({"seq": -1, "kind": "commit"}),
            json.dumps({"seq": "3", "kind": "commit"}),
            json.dumps({"seq": 3, "kind": 7}),
            json.dumps({"schema": "simir.trace.view/0.1", "seq": 1, "kind": "commit",
                        "pc": "0x10", "insn": "not-hex", "insn_text": None, "domain": "hart"}),
            json.dumps({"schema": "simir.trace.view/0.1", "seq": 2, "kind": "access",
                        "pc": {}, "addr": [], "attrs": [], "access": {}, "width": "bogus",
                        "domain": {"kind": "hart", "hart": "bad"}}),
        ]
        payload = "\n".join(raw_lines) + "\n"
        bad.write_text(payload, encoding="utf-8")
        out = self.dir / "malformed.mid"
        report = self.dir / "malformed.json"
        res = self.run_cli("--input", str(bad), "--mode", "diagnostic", "--out", str(out), "--report", str(report))
        self.assertEqual(res.returncode, 0, res.stderr)
        rep = json.loads(report.read_text(encoding="utf-8"))
        self.assertEqual(rep["input_events"], 2)
        self.assertEqual(rep["skipped_lines"], 7)
        self.assertGreater(rep["notes"], 0)
        for track in midi_summary(out.read_bytes())["tracks"]:
            self.assertTrue(all(0 <= pitch <= 127 and 1 <= vel <= 127 for _, pitch, vel in track["notes_on"]))
        stream = subprocess.run(
            [sys.executable, str(SCRIPT), "--stream", "--mode", "diagnostic", "--tempo", "120"],
            input=payload, capture_output=True, text=True,
        )
        self.assertEqual(stream.returncode, 0, stream.stderr)
        self.assertIn("valid_events=2", stream.stderr)
        self.assertIn("skipped=7", stream.stderr)
        notes = [json.loads(line) for line in stream.stdout.splitlines() if line.strip()]
        self.assertTrue(notes)
        self.assertTrue(all(n["schema"] == "simir.sonify.stream/0.1" for n in notes))
        self.assertTrue(all(n["seq"] in (1, 2) for n in notes))
        self.assertTrue(all(0 <= n["pitch"] <= 127 and 1 <= n["velocity"] <= 127 for n in notes))
        missing = subprocess.run(
            [sys.executable, str(SCRIPT), "--stream", "--session", str(self.dir / "missing")],
            input="", capture_output=True, text=True,
        )
        self.assertNotEqual(missing.returncode, 0)
        self.assertIn("no events.jsonl", missing.stderr)


if __name__ == "__main__":
    unittest.main()
