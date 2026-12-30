# ACCEL-02 closure: trace-driven device engine prototype, checkpoints, and feedback (2026-12-30)

ACCEL-02 is closed. The offline protocol/domain extension `simir.device-engine/0.1`
([ADR 0070](../adr/0070-accel02-trace-driven-device-engine-protocol.md)) consumes ADR 0064
bundles and their `simir.device-plan/0.1` adapter without any IREE runtime, executes the
eight frozen ACCEL ABI v1 commands over a deterministic bounded device model, and drives
the COV-14 `ame_gemm_epilogue_pilot` computations through a trace-driven golden workload.
The golden marker equals the IREE/NEMU golden digest
`sha256:6eda6f6a51348a2268a6f9baa1bc68082f2a116878dc2353a3c222d08897e511`,
checkpoint split/resume is byte-identical, failure/backpressure and cross-identity
checkpoint rejection paths fail closed, and deterministic feedback plus same-host measured
rows are recorded. No frozen profile, board, DTB, Rust ABI/state version, machine
checkpoint, or oracle pin changes; v0.2-only commands remain excluded.

## Implementation and contract boundary

- [device_engine.py](../../tools/trace/device_engine.py): stdlib-only deterministic
  offline engine (`run`, `bench`) importing only the trace bundle/plan module; no
  `subprocess`, no IREE compiler/runner/runtime, no host clock in state. It validates the
  bundle through `verify`/`replay`, builds `simir.device-plan/0.1`, and maps the eight ABI
  v1 command tags to typed resource-ref operands documented in ADR 0070 (fixed 16×16 INT8
  tiles, 16×16 INT32 accumulators, 8 lanes, 8-entry queue, 4096-byte shared/ITCM/DTCM
  memories). `ACCEL_ABI_VERSION=1`, `ACCEL_STATE_VERSION=2`, matrix ABI, and the Rust
  crate remain unchanged; no elementwise/reduce/barrier command is added.
- Golden fixture: [fixtures/accel02-device](../../tools/trace/fixtures/accel02-device)
  with `manifest.json` (manifest digest `sha256:6d5fbd96941a0225...`, trace digest
  `sha256:3ecce344c7d2ca5d...`), 22-event `trace.jsonl`, and `payloads/inputs.bin`
  carrying the `ame_gemm_epilogue_pilot` A/B/bias patterns. The plan has 20 device records
  (`plan_digest sha256:676a8b89666c824b...`) executing DMA in, matrix load, `matrix.mma`
  with bias preloaded in tile 2, store, DMA out, and fence.
- Pinned workload spec:
  [workloads/accel02-device.json](../../tools/trace/workloads/accel02-device.json) pins
  `marker sha256:6eda6f6a51348a2268a6f9baa1bc68082f2a116878dc2353a3c222d08897e511`,
  `state_digest sha256:a465c425b36e926f833acac5154faadf2d505aea2ad9e6d800aafb6da9f29ff6`,
  `feedback_digest sha256:fa0bb1a595a9b2b0ba68c31c02d81fb493e80db84ff6c4167ec92e9f0a5b1f0b`,
  20 processed records, 10 accepted/completed commands, 10 done events, 1 fence, and
  split point 13 (between `matrix.mma` command and its completion event, so one pending
  queue entry is serialized).

## Deterministic golden run, checkpoint split/resume, and feedback

- `device_engine.py run BUNDLE --workload workloads/accel02-device.json --out DIR` emits
  canonical `result.json` (`simir.device-engine-result/0.1`) and `feedback.json`
  (`simir.device-engine-feedback/0.1`). The feedback report records workload id, plan/
  manifest/trace digests, ABI 1/state 2, declared capabilities, command/event/backpressure/
  fence counters, marker, state digest, and `report_digest`; repeated runs are byte-identical.
- Checkpoint: `--checkpoint-after 13 --checkpoint-out FILE` writes
  `simir.device-engine-checkpoint/0.1` with protocol/ABI/state/capabilities/geometry/
  workload/plan/manifest/trace identity, state bytes, counters, fences, pending queue
  (one `matrix.mma` entry), processed count, and `checkpoint_digest`.
  `--restore-checkpoint FILE` on a fresh engine continues the remaining records and
  produces byte-identical `result.json` and `feedback.json` to the uninterrupted run.
- Rejection tests mutate a valid checkpoint and require exit 2, the specific code, and no
  written answer artifacts: contract/protocol (`E_CHECKPOINT_CONTRACT`), ABI
  (`E_CHECKPOINT_ABI`), state version (`E_CHECKPOINT_STATE`), capabilities
  (`E_CHECKPOINT_CAPABILITY`), geometry (`E_CHECKPOINT_GEOMETRY`), bundle/plan
  (`E_CHECKPOINT_BUNDLE`), and truncated state/digest (`E_CHECKPOINT_CORRUPT`); restoring
  the fixture checkpoint against an altered bundle also fails `E_CHECKPOINT_BUNDLE`.
- Failure/backpressure paths: a `busy` command record counts backpressure without
  enqueue (exit 0 with `backpressure=1`, `busy=1`); `error` command/event records fail
  `E_COMMAND_ERROR`/`E_EVENT_ERROR`; altered event result digests fail
  `E_DIGEST_MISMATCH`; invalid resource operands fail `E_OPERAND`; nine accepted commands
  without completions fail `E_QUEUE_FULL`; all fail before any result artifact is written.

## Same-host measured rows

Command: `device_engine.py bench tools/trace/fixtures/accel02-device --iterations 200`
on the reference host (Linux x86_64 ubuntu 7.0.0-48-generic, Python 3 stdlib, 2026-12-30).
The row asserts identical marker/state across iterations and reports:

| Workload | Records/run | Iterations | ns/run | Marker |
|---|---:|---:|---:|---|
| ame_gemm_epilogue_pilot_device | 20 | 200 | 5117706 | `sha256:6eda6f6a51348a22...` |

Timings are same-host wall rows (load-dependent, not cross-host comparable); the
deterministic marker/state/feedback digests above are host independent. The JSON row uses
`schema=simir.device-engine-bench/0.1` and includes the full marker and state digest.

## Tests and gates

- [test_device_engine.py](../../tools/trace/test_device_engine.py): 5 hermetic tests
  covering bundle consumption/golden/determinism without IREE runtime, checkpoint
  split/resume byte identity, eight checkpoint identity/corruption rejections plus
  cross-bundle rejection, backpressure and command/event/digest/operand/queue-full
  failure codes, and deterministic bench rows; wired into [check.sh](../../scripts/check.sh).
- Coverage mapping: no CPU ISA claim (engine state is offline JSON only); no device MMIO
  claim; v0.2-only `matrix.elementwise`/`matrix.reduce`/`barrier` remain rejected by the
  frozen v0.1 vocabulary until an additive protocol/ABI ADR; all frozen probes, fixtures,
  and asset pins remain unchanged.
