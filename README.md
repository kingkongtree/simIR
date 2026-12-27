---
kind: doc
audience: user maintainer
updated: 2026-12-27
---
# simIR — RISC-V simulator

simIR is a typed, deterministic RISC-V simulator for ISA, platform, timing, hypervisor,
and IR work. It is designed as a teaching vehicle and as an executable specification of
its boundaries.

## Highlights

- RV64IMAFDC with Zicsr, Zifencei, and Zba/Zbb/Zbs.
- M/S/U privilege, Sv39/Sv48/Sv57, PMP, and deterministic SMP.
- Profile-selected Sstc, Zicntr, Zihpm, Svadu, AIA, H, H+AIA virtual interrupts, the
  Zve64x integer vector subset (`rvv`), and full V vector floating point (`rvv-fp`).
- Virt-compatible platform (golden-gated against QEMU 11.1.3), ACLINT, PLIC, IMSIC/APLIC,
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
  ext4 rootfs, pinned and compared against the frozen QEMU 11.1.3 oracle.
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

## Interfaces

- Profiles: `--profile base|sstc|svadu|aia|hypervisor|hypervisor-aia|rvv|rvv-fp`, default `base`. Composition and extension
  dependencies are defined in [docs/ISA.md](docs/ISA.md#5-runtime-profiles).
- Boards: `virt`, `virt-1g`, `virt-full`, `virt-aia`,
  `virt-aia-1g`, `virt-hypervisor-aia`, `virt-hypervisor-aia-1g`, `virt-accel`,
  `virt-simt`, `virt-simt-1g`, and `bare`.
- Two-axis acceleration: `--accuracy timing|events|state` and
  `--speed reference|semantic|relaxed|native` (see
  [docs/performance/README.md](docs/performance/README.md)); long options only, no aliases.
- Observation logs: `--events-out`, `--rvfi-out`, and filterable `--dump FILE`
  (`--dump-layer`, `--dump-category`, `--dump-from`, `--dump-to`, `--dump-sample`) on
  `run`/`timing` and single-hart `boot`.
- Configuration: global `--config FILE` in flat `key=value` form, `--print-config`, and
  read-only `simir doctor`. Tool lookup uses environment variables; there are no runtime
  environment switches.
- Full command reference: [docs/CLI.md](docs/CLI.md).

## Documentation

- [docs/README.md](docs/README.md) — documentation map.
- [docs/ISA.md](docs/ISA.md) — ISA and extension contracts, profiles, official stages, and
  completeness matrix.
- [docs/CLI.md](docs/CLI.md) — commands, options, boards, config, scripts, exit codes.
- [docs/FEATURES.md](docs/FEATURES.md) — hierarchical implementation feature catalog with
  code homes.
- [docs/VERIFICATION.md](docs/VERIFICATION.md) — evidence, test inventory, coverage,
  Linux gates, known limitations, and release exclusions.
- [docs/performance/README.md](docs/performance/README.md) — current R2 baseline, option
  matrix, selection guide, coverage evidence, boot baselines/gap tests, and capture schema.
- [docs/BRANCH_POLICY.md](docs/BRANCH_POLICY.md) — single-`master` branch policy, cleanup
  report, and team sync announcement.
- [docs/DELIVERY_R2.md](docs/DELIVERY_R2.md) — R2 delivery checklist with status,
  deliverables, verification links, and reproducible commands.
- [docs/dev/README.md](docs/dev/README.md) — third-party developer guide: code organization,
  control/data flow, data structures, interfaces, IR, and dialects with diagrams.
- [docs/architecture/](docs/architecture/README.md) — architecture and code walkthroughs.
- [docs/adr/](docs/adr/README.md) — append-only decision records.
- [docs/REFERENCES.md](docs/REFERENCES.md) and [docs/GLOSSARY.md](docs/GLOSSARY.md) —
  external reading, upstream pins, and terms.
- [docs/DOCS.md](docs/DOCS.md) — documentation standards.
- [TODO.md](TODO.md) — single planning and tracking document for future capabilities.

## Layout

- `src/rust` — workspace crates: `isa`, `ir`, `hart`, `fabric`, `devices`, `timing`,
  `machine`, `accel`, `platform-ir`, `devir`, `dialect`, `vhost`, `cosim-proto`,
  `simt`, `hostsimd`, `ffi`, and `simctl` (binary `simir`).
- `tests/linux/workloads/` — freestanding static Linux workloads, runtime, KVM host init,
  and flat VS guest; `tests/linux/workloads.manifest` lists the unified gate entries.
- `docs/` — release references, architecture, ADRs, and design appendices.
- `tools/kb/` — knowledge-base indexing, query, and evaluation.
- Scratch files are written to gitignored `.stage/`. Run evidence is written to gitignored
  `evidence/log/`.
