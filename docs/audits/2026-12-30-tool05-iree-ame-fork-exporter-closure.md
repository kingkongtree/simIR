# TOOL-05 closure: separate-project iree-ame bootstrap and ADR 0064 exporter (2026-12-30)

TOOL-05 is closed as a separate-project bootstrap. The `iree-ame` repository lives outside
the simIR checkout as a sibling project (`../iree-ame` relative to the simIR root, on the
reference host `/home/kkt/apps/ai/vibecoding/simIR/projects/iree-ame`), with its own git
history (bootstrap commit b2325c5), pins, license notices, CI workflow, sync/rebase
policy, and recorded fallback. It emits an ADR 0064-conforming bundle for the COV-14
`ame_gemm_epilogue_pilot` AME workload that passes simIR TOOL-03 validation (`bundle.py
verify`, `feedback`, and `device-plan`). simIR core acquires no vendoring, submodule,
runtime, crate, or build dependency on the project.

## Separate-project identity and records

- Repository identity: separate standalone git repository `iree-ame`, initial commit
  b2325c5 "Bootstrap separate iree-ame project with ADR 0064 AME bundle exporter",
  Apache-2.0 (own code) with `iree-ame/LICENSE` and upstream `iree-ame/NOTICE`.
- Pins (`iree-ame/pins.json`): IREE base `iree-org/iree` commit
  ff95df24ef86dc2c656da62a85ed2ec26400e33d (Apache-2.0 WITH LLVM-exception); LLVM
  AME fork `ruyisdk/llvm-project` branch `ame0p6` commit
  6de2070f17efcd683d041aa883c7cb1228d44821 (Apache-2.0 WITH LLVM-exception); AME Ztt v0.6
  spec commit 8d27acdcee7a189aad4e2907412e0c40a9d4b9e2 (CC-BY-4.0, facts only); QEMU
  ame-0.6 fork commit 6412f1f1cac57f99460cdf689c52c16c62825e0e (GPL-2.0-only probe only);
  NEMU research pin 812c04b88ee5aaaac6bc97e9b86c188bc8b2bd8a / executed checkout
  cfa950f26cd85780a4ee86ecb83d70ca0d45386e (Mulan PSL v2 reference only). No upstream
  source, binary, or spec text is vendored.
- `tools/check_pins.py` validates `pins.json` against `iree_ame.bundle_export.PINS`,
  required licenses, notice/docs presence, and the no-core-dependency boundary; with
  `IREE_BASE_DIR` pointing at the cached IREE snapshot it proves the pinned
  ff95df24... commit exists (probe OK on the reference host).
- Documentation: `iree-ame/docs/upstream-probe.md` records the IREE
  tree probe (no AME/MME/Ztt dialect/target/backend), upstream LLVM 21.1.8 AME absence,
  the `ame0p6` TableGen probe (143 definitions; pilot 19 encodings match), QEMU
  `ztt.decode`/CSR/MS probe, AME/XuanTie baseline, and the minimal upstream LLVM
  replacement plan (pin `ame0p6` oracle, target-local Ztt feature/instruction definitions
  plus MC tests if needed).
  `iree-ame/docs/sync-policy.md` records quarterly rebase cadence,
  base/LLVM pin update checklist, upstream contribution posture, and interface ownership.
  `iree-ame/docs/fallback.md` records the fallback if review rejects the
  fork: simIR keeps the stock-IREE RVV COV-14 pipeline plus ISA-13/PERF-16/ACCEL-02
  AME validation paths, and the standalone exporter can be folded into offline tooling
  or retired because no core dependency exists.
- CI (`.github/workflows/ci.yml`) runs pin validation, the project test suite, and the
  optional external simIR TOOL-03 validation command when `SIMIR_ROOT` is configured.

## Exporter and TOOL-03 validation evidence

- The self-contained stdlib exporter (`iree_ame/bundle_export.py`, `tools/emit_bundle.py`)
  maps an `iree-lowering-export-v1` snapshot (stock-IREE 3.14.0rc20261115 RVV lowering
  with AME Ztt v0.6 target/fusion/routing/mapping metadata) plus its pinned golden payload
  into canonical `manifest.json`/`trace.jsonl` (`simir.trace.manifest/0.1`). Producer
  identity is `iree-ame` with fork revision `ff95df24ef86+iree-ame.bootstrap.0.1`,
  `iree-ame-exporter/0.1`, Apache-2.0. It declares `manifest.lowerings`,
  `feedback.fusion`, and `trace.mma.ame.ztt.v06` required, keeps
  `trace.mma.virt-accel.matrix` optional, and emits dispatch/fusion/MMA issue+complete
  events with FNV-1a64 MMAs and a sha256 golden payload
  (`sha256:6eda6f6a51348a2268a6f9baa1bc68082f2a116878dc2353a3c222d08897e511`).
- Example input: `examples/ame_gemm_epilogue_pilot/export.json` and
  `payloads/golden.bin` (COV-14 AME pilot export snapshot). Emission is deterministic:
  re-emitting to a second directory is byte-identical.
- External validation on the reference host
  (`SIMIR_ROOT=/home/kkt/apps/ai/vibecoding/simIR/projects/simir python3 -m unittest
  discover -s tests -v`, 5 tests, all pass):
  - `[iree-ame] export OK workload=ame_gemm_epilogue_pilot dispatches=4 events=14
    manifest_digest=sha256:c271592e4e94968b... trace_digest=sha256:225d7a0a1a959a6e...
    golden=sha256:6eda6f6a51348a22...`
  - `[trace] verify OK contract=simir.trace.manifest/0.1 dispatches=4 events=14
    manifest_digest=sha256:c271592e4e94968b... trace_digest=sha256:225d7a0a1a959a6e...`
  - `[trace] feedback OK contract=simir.feedback/0.1 accepted=14 skipped_optional=0
    report_digest=sha256:be4cb1bc43a95256...` with four dispatches and the first
    dispatch selecting `ame.ztt.v06` (supported candidates `ame.ztt.v06` rank 1 and
    `virt-accel.matrix` rank 2);
  - `[trace] device-plan OK contract=simir.device-plan/0.1 records=0
    plan_digest=sha256:e24e12ee449fce9e...` (trace-validated bundle maps the working
    dispatch to `ame.ztt.v06`; no device records are fabricated).
- Tests also cover schema/digests/seq/capability declarations, deterministic re-emission,
  the no-simIR/no-vendoring boundary, pin/license validation and optional base probe,
  external TOOL-03 validation when `SIMIR_ROOT` is set, and fail-closed wrong-golden
  rejection.

## Boundaries, pins, and freeze

- simIR core has no dependency on `iree-ame`: no submodule (`.gitmodules` absent), no
  vendored directory, no crate/workspace/Cargo change, no runtime or CLI path, and the
  added simIR test `tools/trace/test_iree_ame_bundle.py` is env-gated
  (`SIM_IREE_AME_ROOT`) and SKIPs cleanly when the sibling project is absent.
- The exported bundle is an offline metadata artifact only; it does not link IREE,
  invoke an IREE runtime, or add AME device/ISA semantics. No frozen profile, board, DTB,
  checkpoint, oracle, or asset pin changes.
- The implementation follows [ADR 0063](../adr/0063-tool04-iree-ame-ecosystem-and-fork.md)
  and emits the [ADR 0064](../adr/0064-accel01-decoupled-trace-api-and-device-contract.md)
  contract; the existing TOOL-04 decision is unchanged.
