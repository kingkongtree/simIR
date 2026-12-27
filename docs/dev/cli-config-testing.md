# CLI, configuration, test harness and KB architecture

`simir` is one binary (crate/dir `simctl`) with one typed parser and one unified Linux
workload gate. This document covers the design and ownership boundaries behind the
generated command surface (`simir --help`, `simir --accel-list`), the pinned external
assets it uses, and the test harness. Workload coverage and gap ranking live in
[ISA.md §8](../ISA.md#8-workload-coverage-and-uncovered-items); measured timing/perf data
lives in [performance/baseline.md](../performance/baseline.md).

## 1. Frontend and configuration architecture

- Modules: [simctl/frontend/cli.rs](../../src/rust/simctl/frontend/cli.rs),
  [simctl/main.rs](../../src/rust/simctl/main.rs).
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
`rvv-fp`, `crypto`, `unpriv`, and `sv` (default `base`); extension composition is defined
in [ISA.md §5](../ISA.md#5-runtime-profiles). `--profile aia` without `--board` selects
`virt-aia` or `virt-aia-1g`; `hypervisor-aia` selects `virt-hypervisor-aia` or
`virt-hypervisor-aia-1g`; `hypervisor`, `rvv`, `rvv-fp`, `crypto`, `unpriv`, and `sv` keep
`virt`. The profile is part of checkpoint identity and a cross-profile restore fails closed.

| Board | Platform summary |
|---|---|
| `virt` | Default 128 MiB RAM, ACLINT, PLIC, UART8250, RTC, test-exit |
| `virt-1g` | 1 GiB RAM with the same device map, used for Linux boot |
| `virt-full` | Adds fw_cfg, eight virtio-mmio v2 slots, and canonical block support |
| `virt-aia` | AIA board with IMSIC and APLIC instead of PLIC |
| `virt-aia-1g` | AIA board with 1 GiB RAM |
| `virt-hypervisor-aia` | AIA board with guest interrupt files for `hypervisor-aia` |
| `virt-hypervisor-aia-1g` | `virt-hypervisor-aia` with 1 GiB RAM |
| `virt-accel` | `virt` plus the deterministic NPU mailbox at `0x0010_2000` |
| `virt-simt` | `virt` plus the deterministic GPU SIMT mailbox at `0x0010_3000` |
| `virt-simt-1g` | `virt-simt` with 1 GiB RAM, for real Linux SIMT/SIMD boot gates |
| `bare` | RAM and test-exit only |

`virt-accel` adds a 4 KiB NPU mailbox window with a bounded command queue, ITCM/DTCM,
two-phase DMA and additive matrix tile registers/commands (ADR 0036, ADR 0037); `virt-simt`
adds a 4 KiB SIMT mailbox window with one 8-lane warp and shared-memory TCM (ADR 0039).
Both are opt-in, have no DTB node, and keep the board profile unchanged; checkpoint board
identity binds their geometry. Detailed memory maps, interrupt wiring, DTB generation, and
validation rules live in [board-machine.md](board-machine.md).

### Two-axis acceleration

`--accuracy` and `--speed` select the two-axis acceleration model defined in
[ADR 0040](../adr/0040-two-axis-accuracy-speed-acceleration-model.md). They apply to `run`,
`timing`, `boot`, and `debug gdb`.

| Axis | Words | Meaning |
|---|---|---|
| `--accuracy` | `timing`, `events`, `state` | Observation floor: `timing` = model + full trace; `events` = event order, trace and checkpoint identity; `state` = architectural state + final output. |
| `--speed` | `reference`, `semantic`, `relaxed`, `native` | Host speed: `reference` none; `semantic` bit-exact leaves; `relaxed` adds WFI fast-forward + batch; `native` unavailable (ADR 0029). |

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
  LLVM 21/cargo/QEMU/mke2fs toolchain and staged OpenSBI/Linux assets, builds the
  freestanding rootfs when missing, and writes `.stage/workload-env.sh`.
- Scripts use `set -euo pipefail`. Failures print the exact command and the reason.
- Logic beyond invocation belongs in Rust crates or the unified workload gate. Python is
  used only for the knowledge base, the workload matrix, offline performance baseline
  tooling ([perf.py](../../tools/perf/perf.py)), the GEM5 trace adapter/reference harness
  ([gem5_harness.py](../../tools/gem5/gem5_harness.py)), and the offline calibration and
  op-graph tooling ([calibration.py](../../tools/calib/calibration.py),
  [opgraph.py](../../tools/calib/opgraph.py)), the GEM5 RVV vector harness
  ([vector_harness.py](../../tools/gem5/vector_harness.py)), and the bare-metal
  fuzzy/stress timing suite ([fuzz_stress.py](../../tools/perf/fuzz_stress.py)).
- [scripts/check.sh](../../scripts/check.sh) runs formatting, clippy with warnings denied, the
  docs gate, docs-gate self-tests, performance, GEM5 harness, calibration, DSE, and
  bare-metal fuzzy/stress timing tests, the optional performance drift/FFI/GEM5 gates,
  workspace tests, KB ingest, KB tests, and KB evaluation at 100 percent.
- [scripts/check-perf.sh](../../scripts/check-perf.sh) is the optional performance drift
  gate. It compares a candidate capture with the frozen baseline capture and skips cleanly
  when the candidate or baseline is absent.
- [scripts/check-ffi.sh](../../scripts/check-ffi.sh) builds the `ffi` staticlib, compiles the
  external C fixture against [simir_ffi.h](../../src/rust/ffi/include/simir_ffi.h) and runs
  it; it skips cleanly when clang is unavailable.
- [scripts/check-gem5.sh](../../scripts/check-gem5.sh) runs the pinned GEM5 reference
  harness on the tiny spin timing guest; it skips cleanly when `SIM_GEM5`/PATH locates no
  GEM5 binary or the `simir` binary is not built, and reports a real failure otherwise.
- Acceleration is selected by `--accuracy`/`--speed` (`--accel`/`--no-accel` tune leaves)
  over the registry in [accel.rs](../../src/rust/machine/platform/accel.rs); `relaxed`
  adds the WFI/idle leaf in [fast.rs](../../src/rust/machine/runtime/fast.rs) and rejects
  timing and trace/dump surfaces. There are no legacy tier aliases.
- Scripts do not write report directories, checksums, or dashboard files. Evidence logs
  live in the gitignored `evidence/log/` tree.
- Bootstrap tool discovery uses only these environment variables:
  `SIM_CC`, `SIM_LLD`, `SIM_OBJCOPY`, `SIM_OBJDUMP`, `SIM_QEMU`, `SIM_LLVM_MC`, `SIM_GEM5`
  for [scripts/env.sh](../../scripts/env.sh); `SIM_LINUX_FW`, `SIM_LINUX_KERNEL`,
  `SIM_WORKLOAD_ROOTFS`, and `SIM_QEMU` for the unified workload gate. There are no
  `SIMIR_*` runtime switches.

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
  settings, plus R2 initrd entries `simd` (rvv-fp), `smp` (2 harts), `simt`
  (virt-simt-1g), and `crypto-zk` (crypto profile) with `rootfs = none`, `initrd =
  required`. `simir boot --workload NAME` resolves a section and explicit CLI flags override
  manifest fields.
- The ignored gate boots each manifest workload on OpenSBI v1.9 + Linux 7.3 + the ext4
  rootfs, pins steps/traps/checksums, and compares the stop marker and checksum with the
  frozen QEMU 11.1.3 oracle. Results are cached under the content digest of the assets.
- R2 initrd workloads leave the frozen ext4 rootfs untouched: [initrd.py](../../tools/workloads/initrd.py)
  compiles `tests/linux/workloads/<name>.c` into a static initramfs `/init` and a
  deterministic newc cpio; the gate boots with `--initrd`. `simd` executes RVV Zve64x and
  V vector FP, scalar F/D, atomics and bitmanip; `smp` runs a deterministic two-thread
  shared-memory workload with per-CPU affinity; `simt` drives the SIMT mailbox through
  `/dev/mem` with pagemap-translated physical buffers, prints the golden `LINUX_SIMT_OK`
  checksum, and prints an RVV `LINUX_SIMD_OK` line that the QEMU SIMD-only oracle (with
  `simir.qemu_oracle=1`, no SIMT device) matches; `crypto-zk` executes all 27 RV64
  Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh instructions plus AES-128/SM4/SHA-2/SM3/bitmanip
  known-answer and reference checks, printing `LINUX_CRYPTO_OK`, and matches the QEMU
  11.1.3 oracle with explicit zk CPU flags (ADR 0047). `simd` and `smp` match QEMU markers and
  checksums directly; the SIMT mailbox golden checksum is pinned on the simIR side.
- The gate command is: [scripts/setup-toolchain.sh](../../scripts/setup-toolchain.sh), then
  source [scripts/env.sh](../../scripts/env.sh) and `.stage/workload-env.sh`, then
  run `cargo test --manifest-path` [src/rust/Cargo.toml](../../src/rust/Cargo.toml)
  `-p simctl --test workloads_linux --release -- --ignored --nocapture` (R2 initrd subset:
  `--test workloads_linux workloads_r2_initrd -- --ignored --nocapture`). The gate runs in
  the background and caches serial logs/metadata under `evidence/log/workloads/<digest>/`.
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

`llm-ops` runs the mandatory LLM operator classes (int8 GEMM, multi-channel convolution,
transformer core with RMSNorm/RoPE/fixed-point attention/SwiGLU); `stack` runs the
full-tech-stack path (thread clone/identity, file ops, procfs, freestanding middleware);
`kvm-smp` boots a 2-hart SMP Linux host with a Linux KVM guest. See
[audits/2026-12-27-workload-verification-analysis.md](../audits/2026-12-27-workload-verification-analysis.md).

Two boot-path behaviours pinned by the gate remain: virtio-blk accepts merged readahead
requests up to 8 MiB (`MAX_BLK_DATA`), and M-mode `mip` writes clear software SEIP when the
PLIC external line falls. The QEMU oracle uses `-snapshot` so the shared rootfs image stays
clean; markers and checksum lines must match simIR. QEMU is a marker/checksum oracle, not a
cycle oracle.

## 4. Knowledge base architecture

Modules: [tools/kb/kb.py](../../tools/kb/kb.py), [scripts/kb.sh](../../scripts/kb.sh),
and [tools/kb/README.md](../../tools/kb/README.md).

- The KB indexes maintained documentation and source files into a disposable local
  SQLite database. The index file is gitignored and rebuilt by ingest.
- Documentation chunks carry heading anchors. Code chunks carry file paths and line
  references so a query can point back to the source.
- Evaluation questions live in [tools/kb/eval/questions.json](../../tools/kb/eval/questions.json)
  and require 100 percent retrieval on the expected paths.
- The KB is a retrieval aid. The source documents and code remain the source of truth.
- Retrieval is lexical and metadata-based with a zero-hit stem/synonym fallback. Embedding
  search is not included.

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
| QEMU | frozen oracle 11.1.3, used with `-snapshot` so the shared rootfs image stays clean and its digest stable; R2 SIMT uses the SIMD-only oracle path | Marker/checksum oracle in [workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs) |
| Initramfs workloads | deterministic newc cpio built from [tests/linux/workloads/](../../tests/linux/workloads/) by [initrd.py](../../tools/workloads/initrd.py); no frozen binary asset | R2 initrd gate (`simd`, `smp`, `simt`, `crypto-zk`) |
| LLVM/clang | LLVM 21 environment pin in [scripts/env.sh](../../scripts/env.sh) | Rootfs build, `llvm-mc` cross-check |
| RISC-V specifications | Ratified manual snapshot 20260120 (Volumes I and II, Cryptography Extensions Volume I v1.0.1), official Ratified index | [ISA.md §7](../ISA.md#7-isa-completeness-and-specification-stages) |
| QEMU device/board behaviour | Register maps, reset values, and side effects verified by differential guests; PCIe, pflash, virtio-net, and virtio-fs are not included | Native device models and DTB discovery |

Asset pins are environment-level inputs, not repository content; missing optional tools skip
cleanly and never fail the default gate. QEMU is a marker/checksum oracle, not a cycle oracle.
External code is never copied into the repository; borrowing and dependency-tier rules are in
[extension-seams.md §5](extension-seams.md#5-external-dependency-tiers-and-borrowing-boundaries).

## 7. Evidence rules, test inventory, and coverage evidence

- Rust unit tests guard module logic and invariants (ISA decode/effects, hart execution,
  traps/MMU/PMP, devices, fabric, timing, machine, accelerators, SIMT, vhost, cosim).
- Hermetic CLI/integration tests guard parser/config/doctor, checkpoints, GDB, trace and
  dump rendering, platform selection, LLVM-MC cross-check, and performance rows.
- The unified Linux workload gate is the real-Linux evidence: one base (OpenSBI v1.9 +
  Linux 7.3 clang/LLD Image + freestanding ext4 rootfs or deterministic R2 initramfs)
  boots the manifest workloads and compares stop markers and workload checksums with the
  frozen QEMU 11.1.3 oracle (SIMT uses the SIMD-only oracle path plus pinned golden
  checksum).
- Tests do not depend on external guest source trees, cross glibc sysroots, libgcc, or
  Spike/Sail. Missing optional tooling (`llvm-mc`) skips cleanly; the workload gate is
  ignored by default and requires the staged assets described in §6.
- Behavioural limits and exclusions are recorded in [ISA.md §6](../ISA.md#6-not-included-in-this-release-and-known-limitations).

| Area | Unit | Integration | Ignored |
|---|---:|---:|---:|
| `isa` | 80 | — | — |
| `hart` | 156 | — | — |
| `ir` | 19 | — | — |
| `devices` | 110 | — | — |
| `fabric` | 14 | — | — |
| `timing` | 58 | — | — |
| `machine` | 98 | 25 (`accel`, `accel_leaves`, `checkpoint`, `device_ir_equiv`, `device_trace`, `simt`) | 1 |
| `platform-ir` / `devir` / `dialect` | 8 / 3 / 1 | — | — |
| `accel` / `simt` / `hostsimd` | 20 / 9 / 4 | — | — |
| `vhost` / `cosim-proto` / `ffi` | 11 / 13 / 0 | 1 / 1 / 2 | — |
| `simctl` | 61 | 36 (`checkpoint_cli`, `config_doctor`, `gdb`, `mc_xcheck`, `perf`, `platform_cli`, `r2_gates`, `trace_golden`) | 16 (`perf` 14 + `workloads_linux` 2) |
| **Total** | **665** | **65** | **17** |

Counts come from `cargo test --workspace --release` (excluding doc-tests; plus one `machine`
doc-test). `simctl` unit tests cover dump filters and CLI rejection; `trace_golden` covers
the filterable `--dump` log on `run`, `timing`, and single-hart `boot`.

Coverage evidence by area:

- **ISA contracts** — Rust decode/execute/effects tests cover encodings, register effects,
  CSR access, atomics, FP, compressed and bitmanip forms, `unpriv`/`sv` ops (Zacas,
  Svinval, PBMT/Svade), traps, privilege, MMU, PMP, vector execution, IMSIC/APLIC, H/VS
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
  ELF generation, option-space invariants, and fail-closed nondeterminism; R2 gates cover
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
