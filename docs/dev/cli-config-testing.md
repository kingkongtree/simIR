# CLI, configuration, test harness and KB architecture

`simir` is one binary (crate/dir `simctl`) with one typed parser and one unified Linux
workload gate. This document covers the design and ownership boundaries behind the
generated command surface (`simir --help`, `simir --accel-list`), the pinned external
assets it uses, and the test harness. Workload coverage and gap ranking live in
[ISA.md §8](../ISA.md#8-workload-coverage-and-uncovered-items); measured timing/perf data
lives in [performance/baseline.md](../performance/baseline.md).

## 1. Frontend and configuration architecture

- Modules: [simctl/frontend/cli.rs](../../src/rust/simctl/frontend/cli.rs),
  [simctl/main.rs](../../src/rust/simctl/app.rs), [simctl/mcp.rs](../../src/rust/simctl/mcp.rs).
- Commands: `run`, `boot linux|smp`, `timing`, `inspect decode|elf|isa|dtb`,
  `ckpt read|verify`, `debug gdb`, `doctor`, `--accel-list`, `--version`, `--help`.
- `simir --help` is the authoritative generated option reference: verbs, options, defaults,
  and exit codes. `simir --accel-list` is the leaf registry. Docs do not duplicate the
  option table.
- A typed `Command` enum owns every verb and option. One option has one parser and one
  meaning across the binary. Options are long-form only: there are no short aliases
  (`-h`/`-V`), no `help` verb alias, and no legacy `--perf-tier`.
- Unknown options and malformed values fail with a usage error. They are never ignored.
- The binary entry point dispatches commands and maps typed errors to exit codes. Command
  logic stays in the typed frontend and library crates.
- `--config` loads one flat `key=value` file. Supported keys are `board`, `profile`,
  `harts`, `max_steps`, `stop_marker`, and `append`; acceleration has no config keys. A
  single typed `Config` value resolves command-line option over config key over workload
  manifest default over built-in default. Blank lines and `#` comments are ignored;
  unknown keys, duplicate keys, empty values, and malformed lines fail with exit 2 and
  name the config line. `--print-config` prints the resolved values and exits 0 (rejected
  with `--dtb`). There is no project discovery or multi-file merge.
- Environment variables are bootstrap and tool discovery only. They are read in scripts,
  tests, and tool-resolution code. Core crates, the ISA, runtime, devices, timing, IR,
  and config never read environment variables.
- `doctor` is a read-only probe of build, resolved config, and configured tools. Missing
  optional tools report `SKIP`. Invalid configured tools report `FAIL` and exit 2.
- Build identity and source digest come from [machine/build.rs](../../src/rust/machine/build.rs)
  and feed `--version` and checkpoint binding.
- Host codegen for x86-64 Linux uses `-C target-cpu=x86-64-v3` from
  [src/rust/.cargo/config.toml](../../src/rust/.cargo/config.toml) (no PGO/BOLT); other
  targets keep defaults.
- Observation paths are optional observers on the step path: `--events-out`/`--rvfi-out`
  render after the run, and `--dump FILE` streams the filterable IR/dialect/event log from
  [dump.rs](../../src/rust/simctl/dump.rs). The dump sink is created only when `--dump` is
  given, so disabled runs keep the plain fast path.

### Profiles and boards

`--profile` accepts `base`, `sstc`, `svadu`, `aia`, `hypervisor`, `hypervisor-aia`, `rvv`,
`rvv-fp`, `crypto`, `unpriv`, `sv`, `cmo`, `debug`, and `ame` (default `base`); extension
composition is defined in [ISA.md §5](../ISA.md#5-runtime-profiles). `--profile aia` without
`--board` selects `virt-aia` or `virt-aia-1g`; `hypervisor-aia` selects `virt-hypervisor-aia`
or `virt-hypervisor-aia-1g`; the opt-in `virt-hypervisor-aia-geilen7` / `-1g` GEILEN=7 boards
are selected with `--board`; the opt-in `virt-aia-pcie` / `-1g` GEILEN=1 AIA boards add
the minimal PCIe host complex and endpoint selected with `--board` (ADR 0053), and
`virt-aia-pcie-iommu` adds the minimal RISC-V IOMMU platform device and `00:02.0` DMA
endpoint (ADR 0054);
`hypervisor`, `rvv`, `rvv-fp`, `crypto`, `unpriv`, `sv`, `cmo`, `debug`, and `ame` keep `virt`.
There is no server-platform compliance board preset or RVA23S64 profile alias; the
RISC-V Server Platform v1.0 assessment and recorded exclusion are in
[ADR 0050](../adr/0050-server-platform-v1-assessment-and-exclusion.md), the RVA23S64
composition audit/recorded exclusion is in
[ADR 0051](../adr/0051-rva23s64-composition-audit-and-exclusion.md), the opt-in `debug`
profile (Sdtrig/Sdext) is in [ADR 0052](../adr/0052-sdtrig-sdext-debug-profile.md), and the
opt-in `ame` profile (AME Ztt v0.6 pilot) is in [ADR 0069](../adr/0069-isa13-ame-ztt-pilot-profile.md).
The profile is part of checkpoint identity and a cross-profile restore fails closed.

| Board | Platform summary |
|---|---|
| `virt` | Default 128 MiB RAM, ACLINT, PLIC, UART8250, RTC, test-exit |
| `virt-256m` | 256 MiB RAM with the same device map, matching QEMU `-m 256` and the Zephyr gate |
| `virt-1g` | 1 GiB RAM with the same device map, used for Linux boot |
| `virt-full` | Adds fw_cfg, eight virtio-mmio v2 slots, and canonical block support |
| `virt-aia` | AIA board with IMSIC and APLIC instead of PLIC |
| `virt-aia-1g` | AIA board with 1 GiB RAM |
| `virt-aia-pcie` | Opt-in AIA board plus GPEX ECAM/MMIO/PIO host complex and minimal pci-testdev/MSI-X endpoint (ADR 0053) |
| `virt-aia-pcie-1g` | `virt-aia-pcie` with 1 GiB RAM for the Linux PCIe enumeration gate |
| `virt-aia-pcie-iommu` | Opt-in `virt-aia-pcie` plus minimal RISC-V IOMMU at `0x0301_0000` and `iommu-testdev` DMA endpoint `00:02.0` (ADR 0054) |
| `virt-hypervisor-aia` | AIA board with guest interrupt files for `hypervisor-aia` (GEILEN=1) |
| `virt-hypervisor-aia-1g` | `virt-hypervisor-aia` with 1 GiB RAM |
| `virt-hypervisor-aia-geilen7` | Opt-in AIA board with seven guest interrupt files per hart (GEILEN=7, `guest-index-bits=3`) |
| `virt-hypervisor-aia-geilen7-1g` | `virt-hypervisor-aia-geilen7` with 1 GiB RAM for the GEILEN=7 Linux gate |
| `virt-accel` | `virt` plus the deterministic NPU mailbox at `0x0010_2000` |
| `virt-simt` | `virt` plus the deterministic GPU SIMT mailbox at `0x0010_3000` |
| `virt-simt-1g` | `virt-simt` with 1 GiB RAM, for real Linux SIMT/SIMD boot gates |
| `bare` | RAM and test-exit only |

`virt-accel` adds a 4 KiB NPU mailbox window with a bounded command queue, ITCM/DTCM,
two-phase DMA and additive matrix tile registers/commands (ADR 0036, ADR 0037); `virt-simt`
adds a 4 KiB SIMT mailbox window with one 8-lane warp and shared-memory TCM (ADR 0039).
Both are opt-in, have no DTB node, and keep the board profile unchanged; checkpoint board
identity binds their geometry. The opt-in `virt-aia-pcie` boards emit a `/soc/pci@` DTB
node, bind the checkpoint board-identity tag and endpoint state, and keep `virt-aia*`
frozen; `virt-aia-pcie-iommu` adds `/soc/iommu@3010000`, the PCIe `iommu-map`, board
identity tag 4, an IOMMU state payload, and PCIe state version 2. Detailed memory maps,
interrupt wiring, DTB generation, and validation rules live in [board-machine.md](board-machine.md).

### Two-axis acceleration

`--accuracy` and `--speed` select the two-axis acceleration model defined in
[ADR 0040](../adr/0040-two-axis-accuracy-speed-acceleration-model.md). They apply to `run`,
`timing`, `boot`, and `debug gdb`.

| Axis | Words | Meaning |
|---|---|---|
| `--accuracy` | `timing`, `events`, `state` | Observation floor: `timing` = model + full trace; `events` = event order, trace and checkpoint identity; `state` = architectural state + final output. |
| `--speed` | `reference`, `semantic`, `relaxed`, `native` | Host speed: `reference` none; `semantic` bit-exact leaves; `relaxed` adds WFI fast-forward + batch; `native` adds the gated safe-Rust lowered-block leaf (ADR 0059; state accuracy only). |

- Omitted flags default to `reference` + `timing`. Accuracy alone selects the fastest
  speed preserving it (`timing`/`events` → `semantic`, `state` → `relaxed`); speed alone
  selects the strongest accuracy it supports.
- `timing`/`events` with `relaxed` or `native` fail with the reason; `native` always fails.
- Each command binds a surface: `timing` = `timing`; `run` with `--rvfi-out`/`--events-out`/
  `--dump` = `events`; `run`/`boot`/`debug gdb` = `state`. A resolved accuracy below the
  surface fails with exit 2.
- `--accel LEAF` enables a leaf from `--accel-list`; a leaf whose minimum speed exceeds the
  current speed raises speed and lowers accuracy when required, printing a notice.
  `--no-accel LEAF` removes a leaf from the speed default set.
- Every speed preserves guest-visible architectural behaviour; reference preserves
  deterministic event order and timing, semantic is bit-exact, and relaxed trades timing
  determinism for speed under ADR 0040.

### Outputs, checkpoints, and exit codes

- `--rvfi-out FILE` (single-hart `run`/`timing`) and `--events-out FILE` are render-only
  observation files; guest results stay identical.
- `--dump FILE` writes a streaming IR/dialect/event log for single-hart `run`, `timing`,
  and single-hart `boot`; `--dump-layer` selects `ir`, `dialect`, `event`, or `all`,
  `--dump-category` selects `decode`, `effects`, `memory`, `csr`, `control`, `device`,
  `trap`, `commit`, or `all`, `--dump-from`/`--dump-to` bound the 0-based event `seq`
  inclusively, and `--dump-sample N` emits every Nth `seq`. Dump filters require `--dump`; a
  dump requires events accuracy; SMP trace-export/dump attempts exit 2.
- `--checkpoint-out FILE` saves and `--checkpoint-in FILE` restores a checkpoint;
  `--checkpoint-at N` pauses at an absolute step count and exits 0 after saving; a restored
  machine at or past `--checkpoint-at` pauses immediately. Saves and restores bind build
  artifact, board, profile, and boot asset identity; mismatches fail closed.
- `run --stop-marker S` stops successfully once S appears in console output (`simir: run
  stop=Marker(...) steps=... traps=... pc=...`, exit 0); it is used by images that idle
  after their marker instead of writing the finisher (Zephyr gate).
- Exit codes: `0` passed/stop marker/command completed, `1` guest failure, `2` usage/ELF/
  no-exit/checkpoint/config/tool failure, `5` internal timing error. Guest stdout carries
  only guest UART bytes; diagnostics go to stderr.
- `debug gdb <elf>` is a `state` surface: relaxed speed is accepted and single-step never
  fast-forwards. `inspect` and `ckpt` are static (no execution). `boot` generates its own
  DTB and rejects `--dtb`; `boot linux` defaults to one hart and `boot smp` to two;
  `boot --workload` accepts `--initrd`/`--append`/`--rootfs` overrides; `boot` accepts
  `--dump` and trace export only on single-hart boots.

The exact syntax and option table live only in `simir --help`. Design details for
checkpoint binding and debug state are in [core-system-runtime.md](core-system-runtime.md).

## 2. Scripts and quality gates

Source: [scripts/check.sh](../../scripts/check.sh), [scripts/check-perf.sh](../../scripts/check-perf.sh),
[scripts/check-gem5.sh](../../scripts/check-gem5.sh), [scripts/kb.sh](../../scripts/kb.sh), and
[scripts/test-check-docs.sh](../../scripts/test-check-docs.sh).

- [scripts/env.sh](../../scripts/env.sh) resolves tool locations. Every entry point resolves
  the repository root from its own path and works from any working directory.
- [scripts/setup-toolchain.sh](../../scripts/setup-toolchain.sh) verifies the same-host
  LLVM 21/cargo/QEMU/mke2fs toolchain, staged OpenSBI/Linux assets, and the SHA-256 of the
  real-data dataset, builds the freestanding rootfs when missing, and writes
  `.stage/workload-env.sh`.
- Scripts use `set -euo pipefail`. Failures print the exact command and the reason.
- Logic beyond invocation belongs in Rust crates or the unified workload gate. Python is
  used only for the knowledge base, the workload matrix, offline performance baseline
  tooling ([perf.py](../../tools/perf/perf.py)), the GEM5 trace adapter/reference harness
  ([gem5_harness.py](../../tools/gem5/gem5_harness.py)), and the offline calibration and
  op-graph tooling ([calibration.py](../../tools/calib/calibration.py),
  [opgraph.py](../../tools/calib/opgraph.py)), the GEM5 RVV vector harness
  ([vector_harness.py](../../tools/gem5/vector_harness.py)), the bare-metal
  fuzzy/stress timing suite ([fuzz_stress.py](../../tools/perf/fuzz_stress.py)), and the
  QEMU oracle delta probe ([qemu_delta_probe.py](../../tools/dv/qemu_delta_probe.py)), and
  the DV probes ([upstream_suite.py](../../tools/dv/upstream_suite.py),
  [random_diff.py](../../tools/dv/random_diff.py), [formal_hooks.py](../../tools/dv/formal_hooks.py)).
- [scripts/check.sh](../../scripts/check.sh) runs formatting, clippy with warnings denied, the
  docs gate, docs-gate self-tests, performance, GEM5 harness, calibration, DSE, and
  bare-metal fuzzy/stress timing tests, the optional performance drift/FFI/GEM5/QEMU
  delta probe, DV probe, and MSRV gates, workspace tests, KB ingest, KB tests, KB lexical
  and hybrid evaluation gates at 100 percent, the hybrid KB quality gate, and the knowledge/recipe eval gate.
- [scripts/check-perf.sh](../../scripts/check-perf.sh) is the optional performance drift
  gate. It compares a candidate capture with the frozen baseline capture and skips cleanly
  when the candidate or baseline is absent.
- [scripts/check-ffi.sh](../../scripts/check-ffi.sh) builds the `ffi` staticlib, compiles the
  external C fixture against [simir_ffi.h](../../src/rust/ffi/include/simir_ffi.h) and runs
  it; it skips cleanly when clang is unavailable.
- [scripts/check-gem5.sh](../../scripts/check-gem5.sh) runs the pinned GEM5 reference
  harness on the tiny spin timing guest; it skips cleanly when `SIM_GEM5`/PATH locates no
  GEM5 binary or the `simir` binary is not built, and reports a real failure otherwise.
- [scripts/check-dv.sh](../../scripts/check-dv.sh) runs the DV-01 bounded formal hook,
  the optional upstream riscv-tests suite adapter (`SIM_RISCV_TESTS_SRC`), the seeded
  random differential against the QEMU oracle (`SIM_QEMU`), the optional Sail/Spike
  differential (`SIM_SAIL_BIN`, `SIM_SPIKE_BIN`), and the optional RVVTS adapter
  (`SIM_RVVTS_DIR`); each piece skips cleanly when assets are absent.
  [scripts/check-kb-hybrid.sh](../../scripts/check-kb-hybrid.sh) requires hybrid retrieval
  to beat the lexical baseline on the paraphrase benchmark with zero invalid citations
  while the main corpus stays at 100 percent.
- [scripts/check-qemu-delta.sh](../../scripts/check-qemu-delta.sh) runs the DV-04 QEMU
  oracle delta probes against the pinned and reference source trees
  (`SIM_QEMU_DELTA_PIN_SRC`, `SIM_QEMU_DELTA_REF_SRC`) and dumps the frozen oracle DTB
  for the IMSIC layout when `SIM_QEMU`/`SIM_LINUX_FW` are present; it skips cleanly when
  the source trees are not configured.
- [scripts/check-msrv.sh](../../scripts/check-msrv.sh) compiles the workspace with the
  declared `rust-version` toolchain in a scratch target directory, and skips cleanly when
  that toolchain is not installed.
- Acceleration is selected by `--accuracy`/`--speed` (`--accel`/`--no-accel` tune leaves)
  over the registry in [accel.rs](../../src/rust/machine/platform/accel.rs); `relaxed`
  adds the WFI/idle leaf in [fast.rs](../../src/rust/machine/runtime/fast.rs) and rejects
  timing and trace/dump surfaces. There are no legacy tier aliases.
- Scripts do not write report directories, checksums, or dashboard files. Evidence logs
  live in the gitignored `evidence/log/` tree.
- Bootstrap tool discovery uses only these environment variables:
  `SIM_CC`, `SIM_LLD`, `SIM_OBJCOPY`, `SIM_OBJDUMP`, `SIM_QEMU`, `SIM_LLVM_MC`, `SIM_GEM5`
  for [scripts/env.sh](../../scripts/env.sh); `SIM_LINUX_FW`, `SIM_LINUX_KERNEL`,
  `SIM_WORKLOAD_ROOTFS`, `SIM_REALDATA_DATASET`, and `SIM_QEMU` for the Linux workload
  gate (`SIM_DISTRO_KERNEL` and `SIM_DISTRO_ROOTFS` for the opt-in COV-12 distro gate;
  `SIM_DEBIAN_MIRROR` overrides the package mirror for
  [fetch-distro-rootfs.sh](../../scripts/fetch-distro-rootfs.sh)); `SIM_ZEPHYR_ASSETS`
  for the Zephyr gate; `SIM_ZEPHYR_BASE`, `SIM_ZEPHYR_SDK`, and
  `SIM_ZEPHYR_PYTHON` for the Zephyr asset builder. There are no `SIMIR_*` runtime switches.

| Script | Role |
|---|---|
| [scripts/env.sh](../../scripts/env.sh) | Tool discovery only (`SIM_*` overrides; no host paths) |
| [scripts/setup-toolchain.sh](../../scripts/setup-toolchain.sh) | Verify same-host tools/assets; `--check`, `--rebuild-rootfs`, `--print-env` |
| [scripts/build.sh](../../scripts/build.sh) | Build `simir` |
| [scripts/test.sh](../../scripts/test.sh) | Cargo workspace tests |
| [scripts/check.sh](../../scripts/check.sh) | Format, clippy, docs gate, self-tests, tests, KB eval |
| [scripts/check-perf.sh](../../scripts/check-perf.sh) | Optional drift gate; skips without candidate/baseline |
| [scripts/check-gem5.sh](../../scripts/check-gem5.sh) | Optional GEM5 reference gate; skips without GEM5 |
| [scripts/build-base-kernel.sh](../../scripts/build-base-kernel.sh) | `LLVM=1` Linux 7.3 Image (lean base config) |
| [scripts/build-workload-rootfs.sh](../../scripts/build-workload-rootfs.sh) | clang+lld freestanding ext4 rootfs (no libc/sysroot) |
| [scripts/build-distro-kernel.sh](../../scripts/build-distro-kernel.sh) | `LLVM=1` Linux 7.3 Image (COV-12 full-config consumer kernel) |
| [scripts/fetch-distro-rootfs.sh](../../scripts/fetch-distro-rootfs.sh) | Fetch and SHA-256-verify pinned COV-12 Debian trixie riscv64 packages into `.stage/vendor/distro-rootfs/debs/` |
| [scripts/build-distro-rootfs.sh](../../scripts/build-distro-rootfs.sh) | Compile the glibc probe against the pinned dev sysroot and pack the deterministic 64 MiB Debian runtime rootfs ext4 |
| [scripts/build-zephyr-workloads.sh](../../scripts/build-zephyr-workloads.sh) | Zephyr v4.4.3 hello/shell/SMP-Pi debug-stripped ELFs (SDK 1.0.1) |
| [scripts/fetch-realdata-dataset.sh](../../scripts/fetch-realdata-dataset.sh) | Fetch and SHA-256-verify the pinned COV-13 public-domain text dataset into `.stage/vendor/realdata/` |
| [scripts/collect-dump-evidence.sh](../../scripts/collect-dump-evidence.sh) | Sampled dump evidence logs per Linux workload |
| [scripts/kb.sh](../../scripts/kb.sh) | KB `ingest`, `query`, `eval`, `stats`, `list` |
| [docs/performance/generate-baseline.sh](../performance/generate-baseline.sh) | Linux baseline + mandatory coverage sync |

## 3. Workload gate architecture

Modules: [simctl/tests/workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs),
[tests/linux/workloads/](../../tests/linux/workloads/), and
[tests/linux/workloads.manifest](../../tests/linux/workloads.manifest).

- [build-workload-rootfs.sh](../../scripts/build-workload-rootfs.sh) compiles the freestanding
  C workloads with clang/LLD into static Linux ELFs (raw syscalls, local
  `memcpy`/`memset`, no libc/glibc sysroot/libgcc) and packs a deterministic 32 MiB ext4
  rootfs. The KVM host and flat VS guest are freestanding bare-metal ELFs in the same tree.
- The manifest is the single entry list: `base`, `llama2-int8`, `isp-conv`, `crypto`,
  `kvm-guest`, `llm-ops`, `stack`, and `kvm-smp` with board/profile/append/markers/rootfs
  settings, plus initrd entries `simd` (rvv-fp), `smp` (2 harts), `simt`
  (virt-simt-1g), `crypto-zk` (crypto profile), `cmo` (cmo profile), and `realdata`
  (base, pinned real text)
  and HOST-01 initrd entries `kvm-rtos` (harts=1) and `kvm-rtos-smp` (harts=2) on
  `virt-hypervisor-aia-1g` with `rootfs = none`, `initrd = required`; the opt-in COV-12
  `distro` entry (`virt-full`, `rootfs = required`) is booted only by the separate ignored
  distro gate with env-located full-config kernel and distro rootfs assets. `simir boot
  --workload NAME` resolves a section and explicit CLI flags override manifest fields.
- The ignored default gate boots each of its manifest workloads on OpenSBI v1.9 + the
  frozen base Linux 7.3 Image + the base ext4 rootfs or deterministic initramfs, pins
  steps/traps/checksums, and compares the stop marker and checksum with the frozen
  QEMU 11.2.0 oracle. Results are cached under the content digest of the assets.
- Initrd workloads leave the frozen ext4 rootfs untouched: [initrd.py](../../tools/workloads/initrd.py)
  compiles `tests/linux/workloads/<name>.c` into a static initramfs `/init` and a
  deterministic newc cpio; the gate boots with `--initrd`. `simd` executes RVV Zve64x and
  V vector FP, scalar F/D, atomics and bitmanip; `smp` runs a deterministic two-thread
  shared-memory workload with per-CPU affinity; `simt` drives the SIMT mailbox through
  `/dev/mem` with pagemap-translated physical buffers, prints the golden `LINUX_SIMT_OK`
  checksum, and prints an RVV `LINUX_SIMD_OK` line that the QEMU SIMD-only oracle (with
  `simir.qemu_oracle=1`, no SIMT device) matches; `crypto-zk` executes all 27 RV64
  Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh instructions plus AES-128/SM4/SHA-2/SM3/bitmanip
  known-answer and reference checks, printing `LINUX_CRYPTO_OK`, and matches the QEMU
  11.1.3 oracle with explicit zk CPU flags (ADR 0047); `cmo` executes user-mode `cbo.zero`,
  `cbo.clean`, `cbo.flush`, and `prefetch.i/r/w` under the `cmo` profile, checks aligned
  64-byte zeroing and data preservation, and matches the QEMU 11.2.0 oracle with explicit
  `zicbom`/`zicboz`/`zicbop` CPU flags and 64-byte DT block sizes (ADR 0049); `realdata`
  reads the pinned
  public-domain Project Gutenberg eBook #11 text from `/data/corpus.txt` in the initramfs,
  prints byte/line/word counts and an FNV-1a feature checksum (`LINUX_REALDATA_OK`, 151191
  bytes / 3384 lines / 27439 words), and matches QEMU markers and checksum directly while
  all existing synthetic pins stay unchanged. `kvm-rtos` boots the Linux 7.3 `CONFIG_KVM=y`
  host from an initramfs whose `/init` is
  [kvm_rtos_init.c](../../tests/linux/workloads/kvm_rtos_init.c) and whose flat VS guest OS
  runtime ([kvm_rtos_guest.S](../../tests/linux/workloads/kvm_rtos_guest.S),
  `/data/kvm-guest.bin`) exercises SBI BASE/TIME/IPI/RFENCE,
  four Sstc VS timer interrupts, one SBI IPI software interrupt, MMIO console forwarding,
  and a pinned summary checksum; `kvm-rtos-smp` runs the same guest on a 2-hart host. Both
  match the QEMU 11.2.0 H/AIA oracle markers and checksum, and the gate also verifies
  mid-runtime checkpoint/resume equivalence. `simd` and `smp` match QEMU markers and
  checksums directly; the SIMT mailbox golden checksum is pinned on the simIR side.
- The gate command is: [scripts/setup-toolchain.sh](../../scripts/setup-toolchain.sh), then
  source [scripts/env.sh](../../scripts/env.sh) and `.stage/workload-env.sh`, then
  run `cargo test --manifest-path` [src/rust/Cargo.toml](../../src/rust/Cargo.toml)
  `-p simctl --test workloads_linux --release -- --ignored --nocapture` (initrd subset:
  `--test workloads_linux workloads_initrd -- --ignored --nocapture`). The initrd gate
  requires `SIM_REALDATA_DATASET` (staged by
  [fetch-realdata-dataset.sh](../../scripts/fetch-realdata-dataset.sh) and checked by
  [scripts/setup-toolchain.sh](../../scripts/setup-toolchain.sh)). The gate runs in the
  background and caches serial logs/metadata under `evidence/log/workloads/<digest>/`.
- Guest tests and upstream differential entries are not in the gate: ISA/device/accelerator/
  SIMT behaviour is covered by Rust unit/integration tests, and real Linux coverage is the
  unified workload gate.
- The exit status contract is implemented in
  [machine/runtime/exit.rs](../../src/rust/machine/runtime/exit.rs). Harness details and
  workload source layout are documented in [tests/README.md](../../tests/README.md).

Pinned results (reference/semantic cadence; bit-exact leaves):

| Workload | Steps | Traps | Checksum |
|---|---:|---:|---|
| `base` | 185464406 | 98611 | — |
| `llama2-int8` | 193772174 | 100026 | 0f05a352f0a7d9a1 |
| `isp-conv` | 212511858 | 106137 | e57ec28a8a9c30ff |
| `crypto` | 212653920 | 105897 | 7180a0650a6d83a0 |
| `kvm-guest` | 176068146 | 5869 | — |
| `llm-ops` | 226736326 | 109991 | 99553b53b99c5f1a |
| `stack` | 185279921 | 97359 | f3342c6e178c02c6 |
| `kvm-smp` | 361478762 | 12079 | — |
| `simd` | 129978434 | 5463 | 58e40c46c2b1a7ad |
| `smp` | 373035597 | 175991 | efc2e98f9a8e71e9 |
| `simt` | 152425031 | 5489 | 8b074d42bb9d49d9 |
| `crypto-zk` | 175514413 | 93715 | 23f359187d8849af |
| `cmo` | 174129066 | 95142 | 5d71c9b6cdb11f65 |
| `realdata` | 175713234 | 94293 | 5114d974e525314d |
| `kvm-rtos` | 178222679 | 6926 | 8777e048f1c53625 |
| `kvm-rtos-smp` | 364785579 | 12948 | 8777e048f1c53625 |

`llm-ops` runs the mandatory LLM operator classes (int8 GEMM, multi-channel convolution,
transformer core with RMSNorm/RoPE/fixed-point attention/SwiGLU); `stack` runs the
full-tech-stack path (thread clone/identity, file ops, procfs, freestanding middleware);
`kvm-smp` boots a 2-hart SMP Linux host with a Linux KVM guest and matches the QEMU
oracle at `-smp 2` within the 25 s oracle timeout. `kvm-rtos` and
`kvm-rtos-smp` boot the KVM host initrd gate with a VS guest OS runtime and verify
mid-runtime checkpoint/resume equivalence (paused inside the VS timer loop at
steps - 2400000 for `kvm-rtos` and steps - 4600000 for `kvm-rtos-smp`; paused+resumed
stdout equals the uninterrupted run and final checkpoints are byte-identical at 67601662 B
for `kvm-rtos` and 68375898 B for `kvm-rtos-smp`); the QEMU
oracle keeps `-smp 1` for the 50 s TCG budget on `kvm-rtos-smp`. See
[audits/2026-12-27-workload-verification-analysis.md](../audits/2026-12-27-workload-verification-analysis.md)
and [audits/2026-12-28-host01-kvm-completeness.md](../audits/2026-12-28-host01-kvm-completeness.md).

Two boot-path behaviours pinned by the gate remain: virtio-blk accepts merged readahead
requests up to 8 MiB (`MAX_BLK_DATA`), and M-mode `mip` writes clear software SEIP when the
PLIC external line falls. The QEMU oracle uses `-snapshot` so the shared rootfs image stays
clean; markers and checksum lines must match simIR. QEMU is a marker/checksum oracle, not a
cycle oracle.

### Zephyr RTOS gate

Module: [simctl/tests/workloads_zephyr.rs](../../src/rust/simctl/tests/workloads_zephyr.rs).
External assets are built by [build-zephyr-workloads.sh](../../scripts/build-zephyr-workloads.sh)
from the pinned Zephyr v4.4.3 checkout and Zephyr SDK 1.0.1 into `SIM_ZEPHYR_ASSETS`; the
builder verifies the checkout revision, strips debug sections from upstream `zephyr.elf`
outputs so digests are build-directory independent, and never commits images. The images
are upstream samples for the `qemu_riscv64` board: `hello.elf` (`samples/hello_world`),
`shell.elf` (`samples/subsys/shell/shell_module`, NS16550 console plus shell subsystem),
and `smp-pi.elf` (`samples/arch/smp/pi` on the 2-CPU board variant: CLINT IPI/MSIP, PLIC,
PMP, FPU, timer). Zephyr boots in M-mode with its compiled-in devicetree, ignores the
boot DTB, and idles after its console marker without writing the finisher, so the gate uses
`simir run --stop-marker` instead of the OpenSBI/Linux boot path. The gate uses `virt-256m`
(256 MiB RAM, same device map as `virt`), which matches the image's SRAM window with stacks
at the top (`0x8fff_xxxx`) and the upstream QEMU `-bios none -m 256 -cpu rv64i,...`
invocation with `-smp 1` or `-smp 2`; QEMU is killed by `timeout` after its marker appears.
PLIC parity required by the image is pinned:
unimplemented register offsets inside the PLIC aperture read 0 and ignore writes as in
QEMU (Zephyr writes enable word 3 for its 1024-source devicetree), while accesses outside
the aperture stay unmapped.
The gate command sources [scripts/env.sh](../../scripts/env.sh), sets
`SIM_ZEPHYR_ASSETS`, and runs `cargo test --manifest-path` [src/rust/Cargo.toml](../../src/rust/Cargo.toml)
`-p simctl --test workloads_zephyr --release -- --ignored --nocapture`; the test asserts
each image digest, pinned steps/traps/pc, console markers, and QEMU oracle marker parity.

| Zephyr workload | Harts | Steps | Traps | PC | Stop condition |
|---|---:|---:|---:|---|---|
| `hello` | 1 | 19832 | 0 | 0x80000ed4 | `Hello World!` sample line |
| `shell` | 1 | 99126 | 9 | 0x80009ce2 | `uart:~$` prompt |
| `smp-pi` | 2 | 8028136 | 27 | 0x8000527e | `All 16 threads executed by 2 cores` |

The full upstream `tests/kernel/smp` suite is not a gate: its busy-wait tests consume about
60 guest-time seconds (600M+ platform ticks) before the success marker. SMP coverage stays
on the deterministic `smp-pi` sample; the shell gate stops at the prompt and does not
exercise interactive shell commands.

## 4. Knowledge base architecture

Modules: [tools/kb/kb.py](../../tools/kb/kb.py), [scripts/kb.sh](../../scripts/kb.sh),
and [tools/kb/README.md](../../tools/kb/README.md).

- The KB indexes maintained documentation and source files into a disposable local
  SQLite database. The index file is gitignored and rebuilt by ingest.
- Documentation chunks carry heading anchors. Code chunks carry file paths and line
  references so a query can point back to the source.
- Evaluation questions live in [tools/kb/eval/questions.json](../../tools/kb/eval/questions.json),
  [tools/kb/eval/hybrid_questions.json](../../tools/kb/eval/hybrid_questions.json), and
  [tools/kb/eval/knowledge_questions.json](../../tools/kb/eval/knowledge_questions.json) and
  report accuracy, MRR, tag categories, and invalid-citation counts; the knowledge/recipe gate checks strict citations.
- The KB is a retrieval aid; sidecar metadata (no Markdown front matter), pinned external references, and executable recipes live in [tools/kb](../../tools/kb/README.md), while source documents and code remain the source of truth.
- Default retrieval is lexical and metadata-based with a zero-hit stem/synonym fallback; the
  optional `--hybrid` mode fuses the lexical list with the stem/synonym-expanded query list
  by reciprocal rank with the same citations; embedding search is not included and
  [scripts/check-kb-hybrid.sh](../../scripts/check-kb-hybrid.sh) with [scripts/check-kb-knowledge.sh](../../scripts/check-kb-knowledge.sh) are the quality gates.

## 5. Adding or fixing tests

- Module invariants and ISA/device/accelerator/SIMT contracts belong in Rust `#[test]`
  functions. CLI/observation paths belong in hermetic integration tests such as
  [trace_golden.rs](../../src/rust/simctl/tests/trace_golden.rs).
- A new Linux workload adds a source under [tests/linux/workloads/](../../tests/linux/workloads/),
  a manifest section, and a pinned gate row in
  [workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs); rebuild the rootfs
  and re-pin steps/traps/checksum after an intentional workload change.
- An ISA contract change updates [ISA.md](../ISA.md) and the affected evidence rows in
  this document §7; an implementation-module change updates the feature map in
  [architecture.md §12](architecture.md#12-feature-map) when the feature boundary or code
  path changed.
- A knowledge-base question must be updated in the same change when a cited section moves
  or is renamed.
- Run the standard gate from the repository root as described in §2.

## 6. Pinned upstream assets and references

The maintained Linux workload gate and its build scripts are pinned to these inputs. No
host path is hardcoded; scripts locate assets through [scripts/env.sh](../../scripts/env.sh)
and `.stage/workload-env.sh` (see §2).

| Asset / dependency | Pin | Where it is used |
|---|---|---|
| OpenSBI | v1.9 `fw_dynamic.bin`, sha256 `7a5a26027cf4f05a2320cf709067030a522a6a9407dc5324097e25106692ea55` | Boot layout, unified workload gate |
| Linux kernel | 7.3 LTS, clang/LLD `LLVM=1` lean Image (defconfig minus drivers/debug/tracing; KVM, AIA, virtio-blk, ext4, PLIC built in; HZ=100; `RISCV_ISA_V` enabled for KVM), sha256 `9b5444d59a96803dde00f2e98da5ef639931af74ac2099e8ce6e4f7237dcc57e` | Unified workload gate |
| Base rootfs | freestanding clang/LLD ext4 image (raw syscalls, local `memcpy`/`memset`, no libc), sha256 `baa83a4761c304a1c5591fae4c561cf9b7dab1f030827c09f9fcf46aa626f8ff`; rebuild via [build-workload-rootfs.sh](../../scripts/build-workload-rootfs.sh) | Unified workload gate |
| QEMU | frozen oracle 11.2.0 built from the pinned source tarball, used with `-snapshot` so the shared rootfs image stays clean and its digest stable; the SIMT workload uses the SIMD-only oracle path; the previous 11.1.3 oracle stays history per [ADR 0057](../adr/0057-qemu-11-2-oracle-re-pin-and-parity-rebaseline.md) | Marker/checksum oracle in [workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs) |
| Initramfs workloads | deterministic newc cpio built from [tests/linux/workloads/](../../tests/linux/workloads/) by [initrd.py](../../tools/workloads/initrd.py); no frozen binary asset | Initrd gate (`simd`, `smp`, `simt`, `crypto-zk`, `cmo`, `realdata`) and PLAT-09 `pcie` Linux gate in [plat09_pcie_linux.rs](../../src/rust/simctl/tests/plat09_pcie_linux.rs) |
| Real-data dataset | Project Gutenberg eBook #11 (`Alice's Adventures in Wonderland`, public domain) text from `https://www.gutenberg.org/files/11/11-0.txt`, 151191 bytes, sha256 `a3a27f8edbf7fcd9b8ba8435494440e24952deaa3e2f2d65192d4cb7ca403754`; env-located via `SIM_REALDATA_DATASET`, fetched/verified by [fetch-realdata-dataset.sh](../../scripts/fetch-realdata-dataset.sh), packed as `/data/corpus.txt` by [initrd.py](../../tools/workloads/initrd.py) | COV-13 `realdata` manifest workload in [workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs) |
| Distro kernel and rootfs (COV-12) | Full-config Linux 7.3 Image from riscv defconfig plus built-in virtio-mmio blk/net/console, virtio-pci/virtio-fs, NET/IPv6/9p, ext4/xattr/acl, overlayfs/squashfs/fuse/vfat/iso9660, initramfs, POSIX mqueue/audit/seccomp/BPF/io_uring/AIO, cgroups/namespaces, KALLSYMS/IKCONFIG and modules (1521 `=y`/194 `=m`; tracing/BPF-event infrastructure, kprobes/uprobes, and KALLSYMS_ALL disabled to keep the base boot budget; config sha256 `971552ca4eb5ab68a454d4ed495cb5911e347b7d3e2f90d0bb385c6f0193ab5a`, Image sha256 `12c61ae9de72fe92cc2edda90f3683d522e2cd36435c384676524bfe81cf47b2`, built by [build-distro-kernel.sh](../../scripts/build-distro-kernel.sh)); Debian trixie 13.8 riscv64 64 MiB rootfs with glibc 2.41, libgcc_s, base-files, dash, busybox-static 1.37.0, zlib 1.3.1, zstd 1.5.7, lzma 5.8.1 from 11 SHA-256-pinned packages (rootfs sha256 `edec23c3db09cd22cf154a3d38678837de8b9decbf6bf9897b610010f9433e8e`, built by [build-distro-rootfs.sh](../../scripts/build-distro-rootfs.sh) and [fetch-distro-rootfs.sh](../../scripts/fetch-distro-rootfs.sh)); env-located via `SIM_DISTRO_KERNEL`/`SIM_DISTRO_ROOTFS` | COV-12 opt-in `distro` Linux gate in [cov12_distro_linux.rs](../../src/rust/simctl/tests/cov12_distro_linux.rs) |
| Zephyr source | upstream v4.4.3 checkout inside a west workspace, `samples/hello_world`, `samples/subsys/shell/shell_module`, `samples/arch/smp/pi` | Zephyr gate assets built by [build-zephyr-workloads.sh](../../scripts/build-zephyr-workloads.sh) |
| Zephyr SDK | 1.0.1 GNU `riscv64-zephyr-elf` toolchain and host tools layout | Zephyr gate assets (`qemu_riscv64` images) |
| Zephyr images | debug-stripped ELFs `hello.elf` `48a330f1c38dc46538ef3f121f5635560f949452e290af999213ca4d959cedb3`, `shell.elf` `48f7e423f8999917496883ddc5fd151643bc7ec7b1070eb02d3b788975843c6b`, `smp-pi.elf` `dc132d591a2153cfe434f21f5c0f443358f37fb26baca4c270362dda3d7b21a4` | Zephyr gate in [workloads_zephyr.rs](../../src/rust/simctl/tests/workloads_zephyr.rs); rebuild with [build-zephyr-workloads.sh](../../scripts/build-zephyr-workloads.sh) |
| LLVM/clang | LLVM 21 environment pin in [scripts/env.sh](../../scripts/env.sh) | Rootfs build, `llvm-mc` cross-check |
| RISC-V specifications | Ratified manual snapshot 20260120 (Volumes I and II, Cryptography Extensions Volume I v1.0.1), official Ratified index | [ISA.md §7](../ISA.md#7-isa-completeness-and-specification-stages) |
| RISC-V Debug Specification | v1.0, ratified 2025-02-21; Sdtrig trigger fields and Sdext `dcsr`/`dpc`/`dscratch` fields from the specification register XML | ISA-10 Sdtrig/Sdext subset in `--profile debug`; [closure record](../audits/2026-12-28-isa10-sdtrig-sdext-closure.md) |
| QEMU device/board behaviour | Register maps, reset values, and side effects verified by differential guests; GPEX PCIe ECAM/MMIO/PIO and pci-testdev BAR protocol are pinned by ADR 0053, and IOMMU CAP/register/queue/translation/fault and iommu-testdev DMA protocol are pinned by ADR 0054, while PCIe beyond that minimal subset, IOMMU extensions, pflash, virtio-net, and virtio-fs are not included | Native device models and DTB discovery |

QEMU oracle re-pin delta probes (DV-06 closure, 11.2.0 frozen oracle):

| Delta | Staged 11.2.0 reference | Probe | Disposition |
|---|---|---|---|
| IMSIC stride | container mapping plus explicit `m_imsic_stride`/`s_imsic_stride` and overlap assertions | source probe plus QEMU 11.2.0 DTB dumps at `aia-guests=1`/`7`: S IMSIC sizes `0x4000`/`0x10000` with `guest_bits=1`/`3`, matching the 11.2.0 formula | pinned 11.2.0 |
| G-stage A/D write permission | none (`get_physical_address` and `riscv_cpu_tlb_fill` identical) | source probe ([qemu_delta_probe.py](../../tools/dv/qemu_delta_probe.py)); existing `kvm-guest`/`kvm-smp` gates stay the 11.1.3 parity evidence | pinned 11.2.0 |
| Svnapot/PBMT PTE checks | none (page walk and `PTE_PBMT`/`PTE_N` checks identical) | source probe; `sv` profile tests and pins unchanged | pinned 11.2.0 |
| Virtual-instruction on svinval | none (`trans_svinval.c.inc` byte-identical) | source probe; `trans_privileged.c.inc` changes are `Sdext`-only | pinned 11.2.0 |
| LCOFI | none for LCOFI/scountovf; PMU counter accounting changed | source probe notes the PMU accounting delta separately; `zihpm` gate pins unchanged | pinned 11.2.0 |

The probe runs through [scripts/check-qemu-delta.sh](../../scripts/check-qemu-delta.sh)
and skips cleanly when `SIM_QEMU_DELTA_PIN_SRC`/`SIM_QEMU_DELTA_REF_SRC` are unset; the
disposition is in [ADR 0057](../adr/0057-qemu-11-2-oracle-re-pin-and-parity-rebaseline.md)
(superseding ADR 0056).

The source register, sync checklist, and dispositions live in
[upstream-sync.md](upstream-sync.md). Asset pins are environment-level inputs, not repository
content; missing optional tools skip cleanly and never fail the default gate. QEMU is a marker/checksum oracle, not a cycle oracle.
External code is never copied into the repository; borrowing and dependency-tier rules are in
[extension-seams.md §5](extension-seams.md#5-external-dependency-tiers-and-borrowing-boundaries).

## 7. Evidence rules, test inventory, and coverage evidence

- Rust unit tests guard module logic and invariants (ISA decode/effects, hart execution,
  traps/MMU/PMP, devices, fabric, timing, machine, accelerators, SIMT, vhost, cosim).
- Hermetic CLI/integration tests guard parser/config/doctor, checkpoints, GDB, trace and
  dump rendering, platform selection, LLVM-MC cross-check, and performance rows.
- The unified Linux workload gate is the real-Linux evidence: one base (OpenSBI v1.9 +
  Linux 7.3 clang/LLD Image + freestanding ext4 rootfs or deterministic initramfs)
  boots the manifest workloads and compares stop markers and workload checksums with the
  frozen QEMU 11.2.0 oracle (SIMT uses the SIMD-only oracle path plus pinned golden
  checksum).
- The Zephyr RTOS gate is the real non-Linux OS evidence: upstream v4.4.3 hello/shell and
  2-core SMP Pi images run through `run --stop-marker`, with pinned digests, steps/traps/pc,
  console markers, and QEMU 11.2.0 marker parity.
- The `realdata` manifest workload is the real-data coverage evidence: the pinned
  Project Gutenberg #11 corpus is read through `/data/corpus.txt`, and byte/line/word
  counts plus the feature checksum match the QEMU 11.2.0 oracle; the frozen synthetic
  workload pins stay unchanged.
- Default tests do not depend on external guest source trees, cross glibc sysroots, libgcc,
  or Spike/Sail; the opt-in COV-12 ignored distro gate uses the env-located pinned Debian
  glibc/gcc dev sysroot to build its dynamic [distro_probe.c](../../tests/linux/workloads/distro_probe.c).
  Missing optional tooling (`llvm-mc`) skips cleanly; the workload gate is
  ignored by default and requires the staged assets described in §6.
- The Sdtrig/Sdext subset gate runs a hermetic `--profile debug` guest (mcontrol6 execute/store/icount with base-profile rejection) and a shared mcontrol6 execute/store guest on QEMU 11.2.0 `-cpu ...,sdtrig=true,num-triggers=8`; QEMU lacks icount/itrigger/etrigger and Sdext, so those rules use unit evidence and the closure record records the QEMU exclusion.
- The PCIe gate runs a shared ECAM/BAR/PIO enumeration guest on `virt-aia-pcie` and QEMU 11.2.0 `-device pci-testdev,bus=pcie.0`, a simIR-only MSI/MSI-X guest against M IMSIC, and the ignored `pcie` Linux initrd gate on `virt-aia-pcie-1g` with QEMU marker parity; endpoint MSI/MSI-X oracle parity is recorded as an exclusion in ADR 0053.
- The IOMMU gate runs a shared guest on `virt-aia-pcie-iommu` and QEMU 11.2.0 `-M virt,aia=aplic-imsic,iommu-sys=on` with `intremap=false,ats=false,g-stage=false,hpm-counters=0` and `-device iommu-testdev,addr=2.0` (capability subset, queue setup, DDTP transitions, positive/negative DMA, TR debug, command/fault queues, overflow, IPSR, BARE), a simIR-only exact-CAP/exclusions guest (which traps on `virt-aia-pcie`), and mid-run checkpoint resume on the same board; QEMU capability superset bits and context/translation cache differences are recorded in ADR 0054.
- The COV-12 opt-in gate boots the `distro` manifest entry on the full-config Linux 7.3 Image and pinned Debian trixie riscv64 rootfs (glibc 2.41, dash, busybox-static, zlib/zstd/lzma, dynamically linked [distro_probe.c](../../tests/linux/workloads/distro_probe.c)) through `virt-full`/virtio-blk, pins steps/traps and the probe checksum, and matches markers and checksum with the QEMU 11.2.0 oracle; the frozen base kernel/rootfs and default gate list stay unchanged.
- The DV probes are env-gated and state their claim scope: the upstream riscv-tests adapter
  builds upstream ISA sources with clang/LLD against a patched env pass/fail writer and runs
  them on simIR (rv64ui/um/ua/uf/ud/uc/uzba/uzbb/uzbs, 150/150; it exposed the `slli.uw`
  6-bit shamt decode bug fixed in decode/exec tests); the seeded random differential matches
  serial bytes with the QEMU oracle; the bounded formal hook exhaustively compares an
  operand/shamt grid against an independent model; the Sail hook skips unless
  `SIM_SAIL_COMMAND` is configured. No unqualified formal or full-ISA claim is made.
- Behavioural limits and exclusions are recorded in [ISA.md §6](../ISA.md#6-not-included-in-this-release-and-known-limitations).

| Area | Unit | Integration | Ignored |
|---|---:|---:|---:|
| `isa` | 85 | — | — |
| `hart` | 166 | — | — |
| `ir` | 19 | — | — |
| `trace-view` | 19 | — | — |
| `knowledge-view` | 8 | — | — |
| `devices` | 124 | — | — |
| `fabric` | 14 | — | — |
| `timing` | 58 | — | — |
| `machine` | 112 | 25 (`accel`, `accel_leaves`, `checkpoint`, `device_ir_equiv`, `device_trace`, `simt`) | 1 |
| `platform-ir` / `devir` / `dialect` | 8 / 3 / 1 | — | — |
| `accel` / `simt` / `hostsimd` | 20 / 9 / 4 | — | — |
| `vhost` / `cosim-proto` / `ffi` | 11 / 13 / 0 | 1 / 1 / 2 | — |
| `simctl` | 74 | 45 (`checkpoint_cli`, `config_doctor`, `counter_batch_gates`, `gdb`, `isa10_debug`, `mcp_live`, `mc_xcheck`, `perf`, `plat09_pcie`, `plat10_iommu`, `platform_cli`, `trace_golden`) | 20 (`perf` 14 + `cov12_distro_linux` 1 + `plat09_pcie_linux` 1 + `workloads_linux` 3 + `workloads_zephyr` 1) |
| **Total** | **748** | **74** | **21** |

Counts come from `cargo test --workspace --release` (excluding doc-tests; plus one `machine`
doc-test). `simctl` unit tests cover dump filters, CLI rejection, and offline MCP contract/golden tests; `trace_golden` covers
the filterable `--dump` log on `run`, `timing`, and single-hart `boot`; `trace-view` unit
tests cover shared filter masks, render helpers, and typed view/action JSON contracts.

Coverage evidence by area:

- **ISA contracts** — Rust decode/execute/effects tests cover encodings, register effects,
  CSR access, atomics, FP, compressed and bitmanip forms, `unpriv`/`sv` ops (Zacas,
  Svinval, PBMT/Svade), `cmo` ops (`cbo.*`/`prefetch.*`, envcfg legality, aligned
  64-byte `cbo.zero`), traps, privilege, MMU, PMP, vector execution, IMSIC/APLIC, H/VS
  CSRs, and two-stage translation; the workload gate
  exercises these paths end to end on real Linux. Exact cells and gap ranking live in
  [ISA.md §8](../ISA.md#8-workload-coverage-and-uncovered-items).
- **Implementation features** — `machine` UTs and integration tests cover boot, DTB,
  virtio, UART, fw_cfg, PLIC/CLINT/IMSIC/APLIC, SMP, checkpoints, and exit status;
  `timing` tests cover pipeline hazards, caches, branch resolution, report rows, KPI
  baselines, the decoupled queue/ROB local model (hand-derived queue cycles, issue
  width and class throughput bounds, scoreboard chains, redirect penalty, trap drain,
  memory hook, bounded-queue backpressure), the memory-system extensions (posted store
  buffer, forwarding, single-port fetch blocking, TLB LRU walk latency, shared-port
  contention), and the cache-dimension extensions and dialect (FIFO/LRU order,
  sequential/response latencies, next-line/stride prefetch with page stop,
  write-no-allocate/writeback-clean, MSHR slot serialization, admission rejections, and
  default-config report identity); named timing-profile tests cover static presets,
  accuracy gating, and mutual exclusion with timing-model flags; GEM5 harness tests cover
  the trace adapter, pinned timing-simple/O3 presets, RVV vector benchmark/occupancy rows,
  delta report, provenance, and clean SKIP; bare-metal fuzz/stress tests cover deterministic
  ELF generation, option-space invariants, and fail-closed nondeterminism; counter/batch gates cover
  counter-profile access and parallel-batch CLI exposure; DSE tool tests cover surrogate score/replay identity, staged parallel search
  archive/mapping/Pareto, measured-row admission denial, rejected cache dimensions, and
  plugin SKIP/failure; two-axis tests cover surface binding, fail-closed pairs, notices,
  relaxed cadence limits, and checkpoint equivalence; `accel`/`simt` tests cover mailbox/queue,
  TCM/DMA, matrix tiles, host-SIMD kernels, golden checksums, shared-trace replay, and
  split/resume; IR tests cover events/effects/rendering and the dump log; checkpoint/debug
  tests cover identity binding, tamper rejection, and GDB RSP.
- **Cross-cutting** — CLI/config/doctor tests cover long-only options, flat config
  precedence, `--print-config`, doctor PASS/SKIP/FAIL, and `--accel-list`; `mc_xcheck`
  runs an env-gated `llvm-mc` corpus; `tools/perf` tests cover baseline parsing and rows;
  FFI, vhost loopback, and cosim codec/loopback session tests cover their respective
  boundaries.
