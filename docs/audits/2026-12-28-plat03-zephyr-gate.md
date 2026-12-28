# PLAT-03 Zephyr RTOS gate closure record (2026-12-28)

Scope: closes `PLAT-03` (Zephyr RTOS boot and SMP workload gate) from the
[platform workload ambition assessment](2026-12-27-platform-workload-ambition-assessment.md).
The gate adds a non-Linux OS target on the `virt` board family: upstream Zephyr images
boot through the ELF loader and `run --stop-marker`, with pinned asset digests,
steps/traps/pc, and console-marker parity against the frozen QEMU 11.1.3 oracle. No
profile, DTB, rootfs, or QEMU oracle asset changed; the frozen Linux workload gate is
untouched.

## P1: env-located assets and build note

- [scripts/build-zephyr-workloads.sh](../../scripts/build-zephyr-workloads.sh) builds the
  pinned upstream Zephyr v4.4.3 samples for the `qemu_riscv64` board with Zephyr SDK
  1.0.1 (`riscv64-zephyr-elf`) into a caller-selected directory (`SIM_ZEPHYR_ASSETS`).
  The builder verifies the checkout revision, the SDK version and toolchain layout, and
  never downloads, bundles, or commits assets. The checkout lives in a west workspace
  under the gitignored `.stage/vendor/` tree; Python dependencies match
  `scripts/requirements-base.txt`.
- Outputs are canonical debug-stripped ELFs. Debug sections embed the build directory;
  stripping them made two independent clean builds byte-identical.

| Workload | Upstream source | Board/build | Pinned ELF sha256 |
|---|---|---|---|
| `hello` | `samples/hello_world` | `qemu_riscv64` | `48a330f1c38dc46538ef3f121f5635560f949452e290af999213ca4d959cedb3` |
| `shell` | `samples/subsys/shell/shell_module` | `qemu_riscv64` | `48f7e423f8999917496883ddc5fd151643bc7ec7b1070eb02d3b788975843c6b` |
| `smp-pi` | `samples/arch/smp/pi` | `qemu_riscv64` 2-CPU variant | `dc132d591a2153cfe434f21f5c0f443358f37fb26baca4c270362dda3d7b21a4` |

## P2/P3: marker, driver, and SMP gates

- Added `simir run --stop-marker S`: a successful stop when S appears in console output
  (`simir: run stop=Marker(...) steps=... traps=... pc=...`, exit 0) for images that idle
  after their marker instead of writing the finisher. The no-marker path keeps the
  existing guest-exit/budget semantics.
- Zephyr boots in M-mode with its compiled-in devicetree and ignores the boot DTB, so the
  gate uses the ELF loader (`simir run`), not the OpenSBI/Linux `boot` layout.
- The gate uses the existing `virt-1g` preset (1 GiB, same device map) because the
  `qemu_riscv64` image links 256 MiB RAM at `0x8000_0000` with stacks at the top of that
  window (`0x8fff_xxxx`); the default `virt` preset (128 MiB) faults on the first stack
  store. The QEMU oracle keeps the upstream `-bios none -m 256 -cpu rv64i,...` command
  with `-smp 1`/`-smp 2` and is killed by `timeout` after its marker.
- Driver path: NS16550 UART console and the Zephyr shell subsystem stop at the
  `uart:~$` prompt; the SMP image exercises 2-core scheduling across 16 threads with
  CLINT IPI/MSIP, PLIC context enables, 16-entry PMP, FPU, and timer.

| Workload | Harts | Steps | Traps | PC | Markers checked | QEMU 11.1.3 |
|---|---:|---:|---:|---|---|---|
| `hello` | 1 | 19832 | 0 | 0x80000ed4 | boot banner, Hello World line | match |
| `shell` | 1 | 99126 | 9 | 0x80009ce2 | `uart:~$` prompt | match |
| `smp-pi` | 2 | 8028136 | 27 | 0x8000527e | boot banner, Pi header, 240-digit Pi value, 2-core completion | match |

The ignored integration test is
[simctl/tests/workloads_zephyr.rs](../../src/rust/simctl/tests/workloads_zephyr.rs); it
verifies each image digest, pinned steps/traps/pc, console markers, and QEMU marker
parity under `--speed semantic --accuracy timing`. The builder and gate run pattern are in
[cli-config-testing.md §3](../../docs/dev/cli-config-testing.md#3-workload-gate-architecture).

## Emulation fidelity fix found by the gate

- The first boot trapped with store access fault at `0x0c00200c` (PLIC enable word 3).
  Zephyr's `qemu_riscv64` devicetree advertises 1024 PLIC sources (from the QEMU
  dumpdtb), so its driver writes enable words beyond the 95 modeled sources; QEMU logs a
  guest error and ignores the write, while the simIR PLIC returned `BadAccess`.
- Updated [devices/interrupt/plic.rs](../../src/rust/devices/interrupt/plic.rs) to QEMU
  parity: width/alignment errors still fault, unimplemented register offsets inside the
  aperture read 0 and ignore writes, and accesses outside the aperture stay unmapped. Unit
  tests pin the Zephyr enable-word-3 write as an ignored write with no enable-bit change;
  Linux PLIC/OpenSBI sequences stay byte-identical.

## Evidence and validation

- Gate output (`SIM_ZEPHYR_ASSETS=.stage/vendor/zephyr-assets`):
  `hello` 19832/0, `shell` 99126/9, `smp-pi` 8028136/27, all digests matched, QEMU
  `match` for all three.
- `cargo test -p devices plic --release`; `cargo test -p simctl --release --bins`;
  `cargo test -p simctl --test workloads_zephyr --release -- --ignored --nocapture`;
  `scripts/check-docs.sh`; `scripts/check.sh`.
- Documented limitations: the full upstream `tests/kernel/smp` suite is not a gate
  (busy-wait guest time is about 60 s, i.e. 600M+ platform ticks before its success
  marker); the SMP gate uses the deterministic 2-core Pi sample. The shell gate stops at
  the prompt and does not exercise interactive commands or `--serial-in`. The `virt-1g`
  oversize RAM workaround is tracked by the promoted `PLAT-01` 256 MiB `virt` preset row.
- Residual: Zephyr uses only covered rv64imafdc + Zicsr/Zifencei, PMP, PLIC, ACLINT, UART
  paths; no new ISA profile claim is made. The R2 re-evaluation after this closure is in
  [the deferred recheck](2026-12-28-r2-trigger-recheck.md).
