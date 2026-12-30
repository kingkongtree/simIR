# COV-14 closure: stock-IREE AI/NN/RL workload pipeline and AME reference backend (2026-12-30)

COV-14 is closed: five pinned stock-IREE workloads covering GEMM/epilogue, conv
layout/pack, transformer MLP/attention slice, RL policy/value MLP, and the
AME-pilot GEMM/epilogue row compile and run through the real stock-IREE pipeline, emit
content-conforming ADR 0064 bundles and deterministic `feedback.json`, and the pilot row
matches a recreated, hand-encoded NEMU AME seed byte-for-byte. No profile, board, DTB,
checkpoint, QEMU 11.2.0 oracle, or frozen asset pin changes; tooling stays stdlib-only
and env-gated.

## Provenance and pins

- Real compiler and runner: env-level IREE compiler version `3.14.0rc20261115`
  (upstream revision 5332c68297a68fafd596277d7686f91009ebf1cb, LLVM 24.0.0git),
  located through `SIM_IREE_COMPILE`/`SIM_IREE_RUN_MODULE`; not vendored, linked, or
  built in the repository. The offline baseline snapshot pin ff95df24 in [ADR 0063](../adr/0063-tool04-iree-ame-ecosystem-and-fork.md)
  remains the metadata fixture reference.
- AME functional reference: external NEMU checkout at commit
  cfa950f26cd85780a4ee86ecb83d70ca0d45386e (gitee OpenXiangShan mirror, 2026-08-18,
  Mulan PSL v2) built with `CONFIG_RV_AME=y` (TLEN 65536, TRLEN 512, MLEN 32, ROWNUM 128,
  vectorized MMACC/MLDST). This is the executed reference revision; the GitHub master pin
  812c04b88ee5aaaac6bc97e9b86c188bc8b2bd8a in [ADR 0062](../adr/0062-isa12-c950-mme-ame-feasibility.md)
  is recorded as the research pin. Reference-only binary; no NEMU, `nexus-am-ame`, or
  vendor code is copied or vendored.
- Target: `riscv64-unknown-linux-gnu`, features `+m,+a,+f,+d,+c,+v,+zvl128b`, pipeline flag
  `--iree-opt-data-tiling`. Host golden oracle: `iree-run-module` on the host LLVM-CPU
  compile. Golden policies: `integer-exact` for the INT8 rows and `fp32-tolerance-rtol-1e-4`
  for the FP32 rows.

## Workload set and output

Workloads, sources, input patterns, functions, and policies are pinned in
[workloads.json](../../tools/trace/workloads/workloads.json); the runner is
[cov14.py](../../tools/trace/cov14.py). Targets are dev (`gemm_epilogue_small`,
`transformer_mlp_attention_slice`), debug (`conv_layout_pack_small`), and demo
(`rl_policy_value_mlp_small`, `ame_gemm_epilogue_pilot`); new workloads are opt-in through
the manifest.

| Workload | Tier | Kind | Golden bytes | Golden sha256 | Dispatches | Feedback digest |
|---|---|---|---:|---|---:|---|
| gemm_epilogue_small | dev | gemm | 256 | `sha256:6eda6f6a51348a2268a6f9baa1bc68082f2a116878dc2353a3c222d08897e511` | 4 | `sha256:7aca64ff47ba0bc8312f244bf8de9d12bc1aca5f8a2a17991c258d862be02ac9` |
| conv_layout_pack_small | debug | conv | 288 | `sha256:d3807fa1abb4fded09a4692c5a4f702049e0efb2bde1a7ce824c749042be9c5e` | 1 | `sha256:65ad5221425bc2853786d2d722e3390cf669ba9e0a6be91011a782f9e6aca52c` |
| transformer_mlp_attention_slice | dev | transformer | 2048 | `sha256:7fee8ac4b37c28b8bdcd9c0fa38127c594d180eb168bd071d6e916d9f560d5fe` | 7 | `sha256:376737ab4ceb4dccf18510f1aab1c51425fb6967380e3d694eb9675bf37ecd72` |
| rl_policy_value_mlp_small | demo | rl | 1024 | `sha256:e6f305f19eecb2c873b1d118f70e3ab6504f1e6cbf9799b0e61d5a6f37de05e9` | 5 | `sha256:0e4aa853e8a208ae2a9948e4ce83d65a1aa2e1b2deb82ae97ef05692d74b1da3` |
| ame_gemm_epilogue_pilot | demo | gemm | 256 | `sha256:6eda6f6a51348a2268a6f9baa1bc68082f2a116878dc2353a3c222d08897e511` | 4 | `sha256:7553e00b63b348a6f6c938953728912f854476a7699244aae0092003580478f9` |

Each workload run derives an `iree-lowering-export-v1` snapshot from the compiler's
executable source/configuration dumps (ops, pipeline, vector size, tile, fusion groups,
routing, mapping, and MMA entries with output digests), builds and validates the ADR 0064
bundle through [iree_baseline.py](../../tools/trace/iree_baseline.py), replays it through
[bundle.py](../../tools/trace/bundle.py), and records provenance, flags, target, golden
payload bytes/digest, dispatch records, and artifact digests in `record.json`. Bundle
selection picks `ame.ztt.v06` first and keeps `virt-accel.matrix` as the second supported
candidate; fusion attribution matches the contract rules (for example the GEMM
epilogue's matmul/add/max/truncate dispatch is accepted, while separate layout-pack
dispatches are rejected). Transformer functions are recorded individually
(`attention_slice` `sha256:659d5b767269a0e6e17c16a887a724fe8335e16a8926a4977c323f22f175510b`,
`mlp_slice` `sha256:690097b2a13cb5ba82cf74f624090df8ecc13b87ed27295d463a82616fc85c6e`).

## Determinism and pipeline evidence

- Two full real-tool runs into separate output directories produce byte-identical
  `suite.json`, per-workload `export.json`, bundles, `feedback.json`, and `record.json`.
  Suite digest `sha256:30e324aaaa2fa1e40a4127ba937844984b05ad9c7fec947538fec8466cb7bb9a`
  across both runs (13.7 s wall clock for all five workloads on the reference host).
- Manifest/trace digests are recorded per workload in `suite.json` and the workload
  record; `feedback.json` carries `report_digest` and is deterministic across repeats.
  Raw run outputs stay under gitignored `.stage/cov14/`.
- [ame_reference.py](../../tools/trace/ame_reference.py) generates a freestanding RV64
  seed using hand-encoded AME words (opcode 0x2b: `minit`, `msetcfg` INT8/INT8/INT32,
  tile sizes 16, `mzero(md=4)`, `mla`/`mlb`, `mmacc(md=4)`, `msc`, `mrelease`/`macquire`/
  `mfence`, then scalar bias-add/relu/truncate epilogue) and boots it on the NEMU AME
  reference. The 256-byte result `sha256:6eda6f6a51348a2268a6f9baa1bc68082f2a116878dc2353a3c222d08897e511`
  equals the IREE host golden for `ame_gemm_epilogue_pilot`; 6,196 guest instructions, no
  UB warnings. Its `backend_record.json` digest
  `sha256:0ffb802d2527716ccfd2b5709bbbf0b5f5617ec86e868a3e14ca65dc75eeecd7` is byte-identical
  across repeated runs.

## Tests and gates

- [test_cov14.py](../../tools/trace/test_cov14.py): 5 hermetic tests covering the pinned
  workload manifest and dev/debug/demo coverage, input tensor literals, dispatch dump
  parsing/fusion/MMA mapping, clean SKIP when tools are absent, and a fake compiler/runner
  shim that exercises deterministic repeated bundles plus fail-closed compile failure.
- [test_ame_reference.py](../../tools/trace/test_ame_reference.py): 6 hermetic tests
  covering AME encodings, deterministic hand-encoded seed generation against an
  independent scalar expectation, invalid input rejection, clean SKIP, golden-mismatch
  fail-closed behavior, and a fake NEMU/compiler pipeline verifying the record schema and
  repeat determinism.
- Both test suites run in [check.sh](../../scripts/check.sh) alongside the trace bundle and
  stock-IREE exporter tests; the docs gate and self-test run unchanged.

## Freeze boundary

The runner is opt-in and manifest-driven with no default machine/CLI path, no IREE
runtime dependency, no Rust crate or dependency change, and no new unsafe code. Frozen
profiles, boards, DTBs, checkpoint formats, QEMU 11.2.0 oracle pins, and asset sha256
pins remain unchanged.
