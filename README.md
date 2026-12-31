# simIR — typed, deterministic RISC-V simulator

English | [Chinese](README.zh-CN.md)

simIR is a typed, deterministic RISC-V full-system simulator for ISA, platform, timing, and
accelerator engineering. It boots real Linux and Zephyr guests, attaches an executable
contract to every capability, and checks results against a frozen oracle — so every claim
is reproducible.

## Why simIR

- **Evidence-grade by design** — every ISA, platform, timing, and accelerator capability
  has executable tests plus pinned oracle evidence; gates fail closed, and coverage and
  limitations are documented in [docs/ISA.md](docs/ISA.md).
- **Deterministic and typed** — one Rust workspace with no third-party crates, typed IR,
  events, devices, and configuration; reproducible checkpoints and offline Rust 1.88+ /
  edition 2024 builds.
- **Two-axis acceleration** — `--accuracy timing|events|state` crossed with
  `--speed reference|semantic|relaxed|native` (speed tiers are gated) and per-leaf
  toggles; invalid combinations fail closed and compatible runs preserve guest-visible
  results.
- **Full-system scope** — virt-compatible boards, AIA/IMSIC/APLIC, PCIe, RISC-V IOMMU,
  hypervisor, supervisor counters and timers, RVV vector, scalar crypto, cache management,
  and debug triggers, exercised by pinned Linux 7.3 (OpenSBI v1.9) and Zephyr v4.4.3
  workloads.
- **Deterministic acceleration domains** — opt-in NPU domain (`virt-accel`: mailbox,
  ITCM/DTCM, two-phase DMA, matrix tiles `mt0..mt15` for INT8/BF16/FP32 GEMM) and GPU
  SIMT domain (`virt-simt`: 8-lane lockstep warp, `vec_mac`/`dot_reduce` kernels,
  shared-memory TCM), both with typed events, golden checksums, and checkpoint
  split/resume.
- **Matrix and transformer model workloads** — opt-in `ame`/`rvv-fp-ame` profiles run a
  real YOLOv8n (64×64) and a 4-layer BERT encoder on AME FP32 16×16 tiles plus RVV vector
  ops in real Linux; guest outputs match stock IREE 3.14 goldens, and host AVX2+FMA tile
  kernels under the semantic `hostsimd` leaf accelerate AME FP32 with scalar parity tests.
- **Commercial-friendly** — Apache License 2.0; commercial use, modification, and
  closed-source distribution are permitted under the notice and trademark terms.

## Supported ISA, extensions, and profiles

### ISA and extension groups

| Area | Supported contracts |
|---|---|
| Base architecture | RV64I, M, A, F, D, C; Zba/Zbb/Zbs; Zicsr/Zifencei; M/S/U privilege; Sv39/Sv48/Sv57; PMP |
| Supervisor timer and counters | Sstc, Zicntr, Zihpm |
| Memory and translation | Svadu; Svpbmt, Svinval, Svade, Svvptc (`sv`) |
| Interrupts and virtualization | Smaia, Ssaia; H; H with AIA virtual interrupts |
| Vectors | Zve64x (RVV 1.0 integer subset, VLEN=128); V (vector floating point, VLEN=128, ELEN=64) with Zvfh |
| Scalar cryptography | Zbkb, Zbkc, Zbkx, Zknd, Zkne, Zknh, Zksed, Zksh (`crypto`) |
| Unprivileged breadth | Zbc, Zicond, Zihintpause, Zihintntl, Zimop, Zacas (`unpriv`) |
| Cache management and debug | Zicbom, Zicboz, Zicbop (`cmo`); Sdtrig, Sdext (`debug`) |
| Matrix pilot | AME (Ztt) v0.6 subset: INT8/FP32 16×16 tiles, typed descriptors, `mls`/`mss`/`mmulacc`, AME CSRs; opt-in `ame` and `rvv-fp-ame` (ADR 0069/0071) |

### Runtime profiles

Profiles are named ISA compositions selected with `--profile` and bound into checkpoint
identity; the default is `base`. Full compositions, extension dependencies, and official
specification stages are in [docs/ISA.md §5](docs/ISA.md#5-runtime-profiles).

| Profile | Composition beyond `base` |
|---|---|
| `base` | Frozen baseline (RV64IMAFDC + Zba/Zbb/Zbs + Zicsr/Zifencei, M/S/U, Sv39/Sv48/Sv57, PMP) |
| `sstc` | Sstc, Zicntr, Zihpm |
| `svadu` | `sstc` + Svadu |
| `aia` | `svadu` + Smaia, Ssaia |
| `hypervisor` | `svadu` + H |
| `hypervisor-aia` | `hypervisor` + Smaia, Ssaia |
| `rvv` | `svadu` + Zve64x |
| `rvv-fp` | `rvv` + V |
| `ame` | `base` + AME (Ztt) v0.6 pilot subset |
| `rvv-fp-ame` | `rvv-fp` + AME (Ztt) v0.6 pilot subset |
| `crypto` | Scalar cryptography set |
| `unpriv` | Zbc, Zicond, Zihintpause, Zihintntl, Zimop, Zacas |
| `sv` | Svpbmt, Svinval, Svade, Svvptc |
| `cmo` | Zicbom, Zicboz, Zicbop |
| `debug` | Sdtrig, Sdext |

## Platform, devices, and observability

- **Boards:** `virt`, `virt-256m`, `virt-1g`, `virt-full`, `virt-aia` (and `-1g`,
  `-pcie`, `-pcie-1g`, `-pcie-iommu`), `virt-hypervisor-aia` (and `-1g`, `-geilen7`, `-geilen7-1g`),
  `virt-accel`, `virt-simt`, `virt-simt-1g`, and `bare`.
- **Devices:** ACLINT, PLIC, IMSIC/APLIC, UART8250, RTC, fw_cfg, virtio-mmio, virtio-blk,
  PCIe ECAM/host bridge with MSI/MSI-X, RISC-V IOMMU, and the NPU/SIMT accelerator domains.
- **Observability:** deterministic timing model (pipeline, cache, TLB/page-walk, queue/ROB),
  typed event log, RVFI-style trace export, filterable `--dump` IR/dialect log,
  checkpoint/resume, and a GDB RSP leaf.
- **Interfaces:** long-only typed CLI, flat `key=value` config, `--print-config`,
  read-only `simir doctor`, `--accel-list`, and `--accuracy`/`--speed` acceleration.
  Details are in [docs/dev/cli-config-testing.md §1](docs/dev/cli-config-testing.md#1-frontend-and-configuration-architecture)
  and [docs/dev/board-machine.md](docs/dev/board-machine.md).

## Verification, oracle, and quality gates

| Area | Evidence |
|---|---|
| Rust test suite | 823 tests (748 unit, 74 integration, 1 doctest; 21 opt-in ignored) |
| Linux workloads | 17 manifest workloads (ext4 rootfs, deterministic initramfs, KVM/SMP, and full-config Debian trixie rootfs): markers, checksums, steps, traps, and checkpoint bytes match the frozen QEMU 11.2.0 oracle |
| Zephyr RTOS | v4.4.3 `hello`, `shell`, and 2-core `smp-pi` images: pinned digests, steps/traps/pc, and marker parity against QEMU 11.2.0 |
| AME/RVV model guests | Opt-in `rvv-fp-ame` real-Linux guests: YOLOv8n 64×64 (16,553 AME FP32 `mmulacc` tiles, 100,288 RVV ops) and 4-layer BERT128 (4,416 AME tiles, 440,384 RVV ops); both match stock IREE 3.14 host goldens (max_abs 1.43e-4 and 5.36e-7) |
| Oracle parity | QEMU 11.2.0 frozen oracle: IMSIC DTB and source delta probes; hermetic AIA/GEILEN, Sdtrig, PCIe, and IOMMU checkpoint guests match QEMU 11.2.0 |
| Sail/Spike and RVVTS | Sail 2026-12-28-63268e3 default reference and Spike 1.1.1-dev fallback: 150-test upstream differential (149 match, 1 classified `sail_vs_spike` deviation); RVVTS VLEN=128 subset 10/10 match across simIR, Sail, and Spike |
| Random and formal | Seeded random differential vs QEMU 16/16; bounded operand/shamt formal grid 1,668 cases |
| Knowledge base | 154 indexed questions at 100% retrieval; hybrid paraphrase benchmark 19/19 vs lexical 74% |
| Repository gates | `scripts/check.sh` runs formatting, clippy, docs gate + self-test, unit/integration tests, KB ingest/eval, and optional env-gated DV/QEMU/MSRV gates; pinned assets and evidence rules are in [docs/dev/cli-config-testing.md §6–§7](docs/dev/cli-config-testing.md#6-pinned-upstream-assets-and-references) |

## Acceleration and performance metrics

All numbers are same-host, 3-repetition controlled measurements on the pinned Linux and
bare-metal workloads; they are verification metrics, not cross-host claims. Guest steps,
traps, and checksums stay identical across compatible configurations.

| Scenario | Configuration | Measured effect |
|---|---|---|
| Compute-bound bare-metal guests (2M dispatches) | `--accuracy timing --speed semantic` vs `reference+timing` | 1.22×–1.38× faster on `spin`, `mem_loop`, `working_set`, and `wfi_idle` |
| Idle-heavy guest | `--accuracy state --speed relaxed` | `wfi_idle` fast-forward up to 25.4× (0.936 s → 0.037 s); non-idle guests 1.25×–1.31× |
| Real Linux boot (16 default workloads, 4 configs × 3 reps) | `reference+timing`, `semantic+timing`, `native+state` | `native+state` is fastest on all 13 non-SMP rows (1.031×–1.088× reference; `base` 33.735 s → 31.182 s, `kvm-guest` 33.493 s → 31.996 s); SMP rows keep reference fastest; steps/traps/checksums match |
| Option consistency | 168 `run` + 252 `timing` + 210 `boot` runs | 100% configuration consistency; zero guest-counter drift |
| Timing model sensitivity | `--branch-resolve id`, `--l1-latency 2` | Modeled cycles drop 25.0% or double on the branch-heavy `spin` loop |
| Host AVX2+FMA AME FP32 tile kernel | 100k bare tiles, scalar vs semantic `hostsimd` | 25.45 s → 0.180 s (~141×); scalar/host tile values and flags match in pinned tests |
| Real Linux model guests (`rvv-fp-ame`) | Pre-AME scalar guest vs AME+RVV guest | YOLOv8n 64×64: 871M → 240M steps (3.63× fewer), 148.53 s → 70.66 s (2.10× faster), max_abs 1.43e-4 vs IREE golden; BERT128: 163.0M steps, 36.96 s, max_abs 5.36e-7 |

Baseline tables, boot dimensions, option matrices, and selection guidance are in
[docs/performance/](docs/performance/README.md).

## Quick start

```text
source scripts/env.sh          # toolchain discovery only (cargo, clang, lld, qemu)
scripts/setup-toolchain.sh     # verify tools/assets and write .stage/workload-env.sh
scripts/build.sh --release     # -> target/release/simir
scripts/test.sh                # Rust unit and hermetic integration tests
scripts/check.sh               # fmt, clippy, docs gate, tests, KB ingest and eval
scripts/kb.sh ingest           # rebuild the code and documentation index
scripts/kb.sh query "how does trap entry update mstatus" --limit 5
target/release/simir --help
target/release/simir mcp --profile user --workspace .            # local stdio MCP, bounded tools/resources
target/release/simir mcp --profile developer --workspace .       # + raw trace query and GDB actions
target/release/simir mcp --profile maintainer --workspace .      # + repo-confined design/lowering/oracle tools
```

MCP is the primary agent/user interface: `initialize`, `tools/list`, `tools/call`,
`resources/list|templates|read`, `prompts/list|get`, bounded pagination/cursors/errors,
offline session artifacts plus single-hart ELF live control (pause/resume/step/checkpoint/
restore/dump). `maintainer` is a local open-source role profile (not a paid entitlement);
commercial value stays in optional hosted services with consent/audit gates.

GitHub Releases attach a statically linked x86_64 Linux `simir` executable (musl),
`SHA256SUMS`, a CycloneDX SBOM, and a source package with the full tracked tree and
`Cargo.lock`. The workspace has no third-party crates, so the source package builds
offline with Rust 1.88 or newer (edition 2024).

## Documentation

Detailed documentation is in English. Start with the map in [docs/README.md](docs/README.md).

- [docs/ISA.md](docs/ISA.md) — ISA contracts, profiles, specification stages, coverage
  matrix, and limitations.
- [docs/performance/](docs/performance/README.md) — performance guide, baselines, boot
  dimensions, option matrices, reference rows, and selection guide.
- [docs/dev/README.md](docs/dev/README.md) — architecture, data/control flow, feature map,
  IR and dialects, device seams, and extension guide.
- [docs/dev/cli-config-testing.md](docs/dev/cli-config-testing.md) — CLI/config rules, test
  harness, evidence rules, and pinned upstream assets.
- [docs/ISSUES.md](docs/ISSUES.md) — coverage and issue register; [docs/BASELINES.md](docs/BASELINES.md)
  — baseline definitions; [docs/adr/](docs/adr/README.md) — decision records;
  [docs/DOCS.md](docs/DOCS.md) — documentation standards; [docs/GLOSSARY.md](docs/GLOSSARY.md)
  — terms; [TODO.md](TODO.md) — issue-level execution plan.

## Layout

- `src/rust` — workspace crates: `isa`, `ir`, `hart`, `fabric`, `devices`, `timing`,
  `machine`, `accel`, `platform-ir`, `devir`, `dialect`, `vhost`, `cosim-proto`, `simt`,
  `hostsimd`, `ffi`, and `simctl` (binary `simir`).
- `tests/linux/workloads/` and `tests/linux/workloads.manifest` — freestanding Linux
  workloads, launch harness, KVM host init, and manifest entries.
- `docs/` — reference docs, developer guides, performance data, and ADRs; `tools/` —
  knowledge base, DV probes, performance, calibration, DSE, and GEM5 harness tooling.

## License

[Apache License 2.0](LICENSE): commercial use, modification, and closed-source
distribution are permitted with no additional terms; attribution and notice requirements
are in [NOTICE](NOTICE) and trademark usage is in [TRADEMARK.md](TRADEMARK.md).
