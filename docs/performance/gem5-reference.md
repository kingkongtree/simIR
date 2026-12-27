# GEM5 pipeline reference comparison

Purpose: same-trace comparison of the simIR timing model against a pinned GEM5 SE reference
over tiny bare-metal guests. The comparison is delta-only evidence for the local timing
model (ADR 0026); GEM5 is an external reference model, not a cycle oracle, and no hardware
or cross-simulator absolute claim is made.

## Pinned harness

- GEM5: gem5 v26.0.0.0 RISC-V SE build, pinned configuration in
  [gem5_pinned.py](../../tools/gem5/gem5_pinned.py): `RiscvTimingSimpleCPU` at 1 GHz,
  private L1I/L1D 32 KiB 8-way 64 B lines, private L2 256 KiB 4-way (classic cache
  defaults, including the default stride prefetcher and replacement policies),
  single-channel DDR3-1600 2 GiB, bounded by `simulator.schedule_max_insts(N)`.
- simIR side: `simir timing <elf> --max-steps N --events-out TRACE` (default 5-stage model
  and cache hierarchy).
- Trace adapter ([trace_adapter.py](../../tools/gem5/trace_adapter.py)): reconstructs a
  self-contained replay ELF from the event trace (committed instruction bytes at their PCs
  plus the memory image seeded from load/store access values); non-Hart
  accelerator-domain lines are ignored and trap steps fail closed.
- Orchestrator ([gem5_harness.py](../../tools/gem5/gem5_harness.py)): located by `SIM_GEM5`
  or `gem5.opt`/`gem5` on PATH. It writes `trace_summary.json`, `report.json`,
  `report.md`, and a calibration feedback record (`runtime_inference: false`). Without a
  GEM5 binary it prints `[gem5] SKIP` and exits 0. Hermetic tests with fake `simir`/`gem5`
  stubs live in [test_gem5_harness.py](../../tools/gem5/test_gem5_harness.py); the optional
  gate [check-gem5.sh](../../scripts/check-gem5.sh) runs the tiny `spin` guest and skips
  cleanly when GEM5 is absent.

Reproduce (with a GEM5 v26.0.0.0 RISC-V binary available):

```sh
source scripts/env.sh
python3 tools/gem5/gem5_harness.py --simir target/release/simir \
  --elf <tiny guest ELF> --max-steps 50000 --out-dir evidence/log/gem5/<guest> \
  --report evidence/log/gem5/<guest>/report.json \
  --markdown evidence/log/gem5/<guest>/report.md \
  --feedback evidence/log/gem5/<guest>/feedback.json
SIM_GEM5=/path/to/gem5.opt scripts/check-gem5.sh
```

Raw captures stay under gitignored `evidence/log/gem5/`.

## Reference rows (50,000 trace instructions, gem5 v26.0.0.0)

Replay correctness: GEM5 retires exactly the trace instruction count on every row.

| Guest | Instructions | simIR cycles | GEM5 cycles | simIR IPC | GEM5 IPC | IPC delta | L1I misses (simIR/GEM5) | L1D misses (simIR/GEM5) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| spin | 50,000 | 100,130 | 50,081 | 0.4994 | 0.9984 | +99.92% | 1 / 1 | 0 / 0 |
| mem_loop | 50,000 | 75,258 | 75,142 | 0.6644 | 0.6654 | +0.15% | 1 / 1 | 1 / 1 |
| working_set | 50,000 | 271,972 | 55,085 | 0.1838 | 0.9077 | +393.85% | 1 / 1 | 1,024 / 68 |

Readings:

- `mem_loop` (add/load/store mix) is within 0.15% IPC of the reference; other rows differ
  by construction of the local model.
- `spin` is dominated by the trace-sequential taken-`jal` redirect rule in the simIR
  5-stage model (EX resolution pays two bubbles per iteration); the GEM5 timing CPU
  executes the loop at about one instruction per cycle, hence the large positive delta.
- `working_set` cycles in simIR are dominated by cold L1D misses on a 1,024-line scan
  without a prefetcher; the pinned GEM5 classic cache hierarchy keeps its default stride
  prefetcher, so its L1D misses are much lower. The delta is a reference-policy
  difference, not a claim about either model's accuracy.

The separate pinned `RiscvO3CPU` preset (`--cpu o3`) is a distinct provenance identity;
its delta-only reference rows are in [dse-loop.md](dse-loop.md).

## Provenance

Each report records the pinned configuration hash, trace hash, replay ELF hash, guest ELF
hash, simIR `--version` line, GEM5 build line, step/instruction bound, and host identity.
The calibration feedback JSON carries the same provenance plus the delta rows for offline
use by a later calibration decision; nothing in the runtime reads it.

Commands and full provenance hashes for the captured rows are kept in the gitignored
evidence logs (`evidence/log/gem5/`); the table above pins the rows for this configuration
and GEM5 version. Changing a pinned parameter or the GEM5 version requires a new capture,
never an edit of an existing row.
