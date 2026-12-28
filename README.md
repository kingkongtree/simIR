# simIR — RISC-V simulator

simIR is a typed, deterministic RISC-V simulator for ISA, platform, timing, hypervisor,
and IR work. Its contracts are executable and documented for end users and third-party
developers.

## Highlights

- RV64IMAFDC with Zicsr, Zifencei, and Zba/Zbb/Zbs.
- M/S/U privilege, Sv39/Sv48/Sv57, PMP, and deterministic SMP.
- Profile-selected Sstc, Zicntr, Zihpm, Svadu, AIA, H, H+AIA virtual interrupts, the
  Zve64x integer vector subset (`rvv`), and full V vector floating point (`rvv-fp`).
- Virt-compatible platform (golden-gated against QEMU 11.2.0), ACLINT, PLIC, IMSIC/APLIC,
  UART8250, RTC, fw_cfg, virtio-mmio, and virtio-blk.
- Deterministic timing model, typed event/IR layer, checkpoints, GDB RSP leaf, RVFI-style
  trace export, optional filterable IR/dialect dump log (`--dump`), and an indexed
  knowledge base.
- Opt-in deterministic NPU accelerator domain (`virt-accel`, ADR 0036): mailbox/command
  queue, ITCM/DTCM, two-phase DMA, shared-domain events, checkpoint split/resume, and
  golden-model evidence; additive matrix tile submodule (`mt0..mt15`,
  INT8/BF16/FP32 GEMM, ADR 0037).
- Opt-in deterministic GPU SIMT domain (`virt-simt`/`virt-simt-1g`, ADR 0039): one 8-lane
  lockstep warp, fixed `vec_mac`/`dot_reduce` kernels, shared-memory TCM, two-phase DMA,
  typed events, and checkpoint split/resume.
- Unified Linux workload gate: OpenSBI v1.9 + clang/LLD Linux 7.3 Image + freestanding
  ext4 rootfs or deterministic initramfs (SIMD/SMP/SIMT/crypto/real-data), pinned and
  compared against the frozen QEMU 11.2.0 oracle.
- Zephyr RTOS gate: upstream v4.4.3 hello/shell and 2-core SMP images with pinned digests,
  steps/traps, and marker parity against QEMU 11.2.0 (`run --stop-marker`).
- Extension seams for device IR, vhost-user-blk, co-simulation protocol, the accelerator
  domain, and host-backend work.

## Quick start

```text
source scripts/env.sh          # toolchain locations only (cargo, clang, lld, qemu)
scripts/setup-toolchain.sh     # verify tools/assets and write .stage/workload-env.sh
scripts/build.sh --release     # -> target/release/simir
scripts/test.sh                # Rust unit and hermetic integration tests
scripts/check.sh               # fmt, clippy, docs gate, tests, KB ingest and eval
scripts/kb.sh ingest           # rebuild code and documentation index
scripts/kb.sh query "how does trap entry update mstatus" --limit 5
target/release/simir --help
```

## Releases

GitHub Releases attach a statically linked x86_64 Linux `simir` executable (musl) and a
source package containing the full tracked tree and `Cargo.lock`. The workspace has no
third-party crates, so the source package builds offline with Rust 1.88 or newer (edition 2024).

## Interfaces

- Profiles: `--profile base|sstc|svadu|aia|hypervisor|hypervisor-aia|rvv|rvv-fp|crypto|unpriv|sv`, default `base`. Composition and extension
  dependencies are defined in [docs/ISA.md](docs/ISA.md#5-runtime-profiles).
- Boards: `virt`, `virt-256m`, `virt-1g`, `virt-full`, `virt-aia`,
  `virt-aia-1g`, `virt-aia-pcie`, `virt-aia-pcie-1g`, `virt-aia-pcie-iommu`, `virt-hypervisor-aia`,
  `virt-hypervisor-aia-1g`, `virt-hypervisor-aia-geilen7`, `virt-hypervisor-aia-geilen7-1g`,
  `virt-accel`, `virt-simt`, `virt-simt-1g`, and `bare`.
- Two-axis acceleration: `--accuracy timing|events|state` and
  `--speed reference|semantic|relaxed|native` (see
  [docs/dev/cli-config-testing.md §1](docs/dev/cli-config-testing.md#two-axis-acceleration));
  long options only, no aliases.
- Observation logs: `--events-out`, `--rvfi-out`, and filterable `--dump FILE`
  (`--dump-layer`, `--dump-category`, `--dump-from`, `--dump-to`, `--dump-sample`) on
  `run`/`timing` and single-hart `boot`.
- Configuration: global `--config FILE` in flat `key=value` form, `--print-config`, and
  read-only `simir doctor`. Tool lookup uses environment variables; there are no runtime
  environment switches.
- Command reference: `simir --help` (typed option table and exit codes) and
  `simir --accel-list`; design rules live in
  [docs/dev/cli-config-testing.md §1](docs/dev/cli-config-testing.md#1-frontend-and-configuration-architecture).

## Documentation

- [docs/README.md](docs/README.md) — documentation map.
- [docs/ISA.md](docs/ISA.md) — ISA and extension contracts, profiles, official stages,
  completeness matrix, workload coverage, and limitations.
- [docs/performance/](docs/performance/README.md) — performance guide, latest baseline
  data, boot baselines, option matrices, and selection guide.
- [docs/ISSUES.md](docs/ISSUES.md) — single issue register for uncovered work and coverage
  summary.
- [docs/BASELINES.md](docs/BASELINES.md) — baseline commits, timestamps, and synchronization
  checklist.
- [docs/dev/README.md](docs/dev/README.md) — third-party developer guide: architecture,
  control/data flow, feature map, data structures, interfaces, IR, dialects, and seams.
- [docs/dev/cli-config-testing.md](docs/dev/cli-config-testing.md) — CLI/config rules, test
  harness, evidence, pinned upstream assets.
- [docs/adr/](docs/adr/README.md) — append-only decision records.
- [docs/DOCS.md](docs/DOCS.md) — documentation standards and writing rules;
  [docs/GLOSSARY.md](docs/GLOSSARY.md) — terms.
- [TODO.md](TODO.md) — issue-level execution plan linked to [docs/ISSUES.md](docs/ISSUES.md).

## Layout

- `src/rust` — workspace crates: `isa`, `ir`, `hart`, `fabric`, `devices`, `timing`,
  `machine`, `accel`, `platform-ir`, `devir`, `dialect`, `vhost`, `cosim-proto`,
  `simt`, `hostsimd`, `ffi`, and `simctl` (binary `simir`).
- `tests/linux/workloads/` — freestanding static Linux workloads, runtime, KVM host init,
  flat VS guest, and VS guest OS runtime; `tests/linux/workloads.manifest` lists gate entries.
- `docs/` — release references, developer guides, performance data, and ADRs.
- `tools/kb/` — knowledge-base indexing, query, and evaluation.
- Scratch files are written to gitignored `.stage/`. Run evidence is written to gitignored
  `evidence/log/`.

## License

[Apache License 2.0](LICENSE): commercial use, modification, and closed-source distribution are
permitted with no additional terms; attribution and notice requirements are in [NOTICE](NOTICE)
and trademark usage is in [TRADEMARK.md](TRADEMARK.md). The workspace has no third-party crates.
