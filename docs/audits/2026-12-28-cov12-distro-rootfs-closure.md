# COV-12 full-config kernel and distro-rootfs closure (2026-12-28)

Scope: closes `COV-12` (full-kernel, driver, and distro-rootfs coverage) from the
[decision triage](2026-12-28-decision-todo-triage.md) under the owner-approved 2026-12-28
scenario. An opt-in manifest workload boots a full-config Linux 7.3 kernel with a pinned
Debian trixie riscv64 rootfs through `virt-full`/virtio-blk and matches the frozen QEMU
11.1.3 oracle at the marker/checksum level; the frozen base kernel, base rootfs, default
workload list, and every existing workload pin stay unchanged. No new ISA/profile/board
claim and no ADR are introduced.

## Scenario decision

- Selected consumer: Debian trixie 13.8 riscv64 runtime subset (glibc 2.41, libgcc_s,
  base-files, dash, busybox-static 1.37.0, zlib 1.3.1, libzstd 1.5.7, liblzma 5.8.1)
  with a dynamically linked glibc probe built by clang/LLD against the pinned Debian
  glibc/gcc dev sysroot, plus a full-config Linux 7.3 Image.
- Asset policy: environment-located and never committed; packages are fetched and
  SHA-256-verified by [fetch-distro-rootfs.sh](../../scripts/fetch-distro-rootfs.sh),
  the rootfs and probe are built by [build-distro-rootfs.sh](../../scripts/build-distro-rootfs.sh),
  and the kernel is built by [build-distro-kernel.sh](../../scripts/build-distro-kernel.sh).
  `SIM_DISTRO_KERNEL` and `SIM_DISTRO_ROOTFS` select the assets; `SIM_DEBIAN_MIRROR`
  overrides the package mirror (default `https://deb.debian.org/debian`).
- Opt-in isolation: the manifest adds only the `[distro]` section; the default gate's
  `WORKLOADS`/`INITRD_WORKLOADS` lists and `SIM_LINUX_KERNEL`/`SIM_WORKLOAD_ROOTFS` paths
  are untouched, so the base kernel/rootfs digests and all existing pins stay identical.

## Kernel pin

- Recipe: riscv `defconfig` promoted to the consumer/distro feature set (built-in
  virtio-mmio blk/net/console, virtio-pci/virtio-fs, NET/IPv6/9p, ext4/xattr/acl,
  overlayfs/squashfs/fuse/vfat/iso9660, initramfs, POSIX mqueue/audit/seccomp/BPF/
  io_uring/AIO, cgroups/namespaces, KALLSYMS/IKCONFIG, modules; SMP, NR_CPUS=8, KVM,
  RISCV_ISA_V, RISCV_IOMMU, HZ=250; tracing/BPF-event infrastructure, kprobes/uprobes, and
  KALLSYMS_ALL disabled so the boot budget matches the base kernel; final config 1521
  `=y` / 194 `=m`).
- Pins: config sha256
  `971552ca4eb5ab68a454d4ed495cb5911e347b7d3e2f90d0bb385c6f0193ab5a`, Image sha256
  `12c61ae9de72fe92cc2edda90f3683d522e2cd36435c384676524bfe81cf47b2` (24323072 bytes,
  built with LLVM 21 `LLVM=1` from the clean Linux 7.3 source tree).

## Rootfs pin and package flow

- Runtime packages (Debian trixie 13.8 riscv64 main): `base-files` 13.8+deb13u8,
  `libc6` 2.41-12+deb13u5, `libgcc-s1` 14.2.0-19, `dash` 0.5.12-12,
  `busybox-static` 1:1.37.0-6+b9, `zlib1g` 1:1.3.dfsg+really1.3.1-1+deb13u1,
  `libzstd1` 1.5.7+dfsg-1, `liblzma5` 5.8.1-1+deb13u2.
- Build-time glibc/gcc sysroot packages: the same `base-files`, `libc6`, `libgcc-s1`
  plus `libc6-dev` 2.41-12+deb13u5, `linux-libc-dev` 6.12.117-1, and `libgcc-14-dev`
  14.2.0-19 (11 pinned packages total; each exact `.deb` path and SHA-256 is in the
  fetch script and verified on every run, cached files included).
- Probe: [distro_probe.c](../../tests/linux/workloads/distro_probe.c) is compiled with
  clang 21 + LLD against the dev sysroot and linked dynamically to glibc 2.41; it runs
  two pthreads, libm `sqrt`, prints `DISTRO_GLIBC 2.41`, dlopen()s `libz.so.1`,
  `libzstd.so.1`, and `liblzma.so.5` and prints their pinned versions, then reports
  `DISTRO_PROBE checksum=0xce9b185aa5783583`. Probe sha256
  `291aed0970d8c0b4b5098840b36f05a874b5c7e9274a24ccf72996c882ee3309`.
- Image: deterministic 64 MiB ext4 (`-b 1024`, UUID
  `00000000-0000-0000-0000-000000000003`, hash seed
  `00000000-0000-0000-0000-000000000004`, tree timestamps @0,
  `SOURCE_DATE_EPOCH=0 E2FSPROGS_FAKE_TIME=1`); repeated builds yield byte-identical
  rootfs sha256
  `edec23c3db09cd22cf154a3d38678837de8b9decbf6bf9897b610010f9433e8e`.
- Init: `/init` (dash) prints `SIMIR_DISTRO_BEGIN debian 13.8 arch=riscv64`, a busybox
  `sha256sum` shell line, runs `/usr/bin/distro_probe`, prints `SIMIR_DISTRO_OK`, then
  `poweroff -f` (QEMU 11.1.3 exits cleanly through the virtual poweroff path).

## Workload, markers, and gate evidence

- Manifest section `[distro]`: `board = virt-full`, `rootfs = required`,
  `append = console=ttyS0 root=/dev/vda rw init=/init simir.workload=distro`,
  `stop_marker = SIMIR_DISTRO_OK`, with markers pinning the Debian version, busybox
  shell hash, glibc version, three middleware library versions, probe checksum, and
  stop marker.
- Ignored gate: [cov12_distro_linux.rs](../../src/rust/simctl/tests/cov12_distro_linux.rs)
  verifies the OpenSBI, kernel, and rootfs SHA-256 pins before boot, runs `simir boot
  linux --workload distro` with `--speed semantic --accuracy timing --max-steps
  600000000`, checks the stop marker, serial markers, probe checksum, and pinned
  steps/traps, then boots the same kernel/rootfs/append on the frozen QEMU 11.1.3
  oracle (`-M virt`, base CPU string, `-m 128M`, `-smp 1`, virtio-blk, `-snapshot`) and
  compares markers and checksum.

| Side | Steps | Traps | PC | Probe checksum | Oracle |
|---|---:|---:|---|---|---|
| simIR `distro` | 217260931 | 117317 | 0xffffffff8069a39c | 0xce9b185aa5783583 | QEMU 11.1.3 match |

- QEMU 11.1.3 and simIR both print the full nine-line marker/checksum block; the QEMU
  boot reaches `/init` in about 4 s and powers down, while the simIR semantic/timing
  boot is the opt-in gate cost (not part of the default gate).
- Frozen base unchanged: default manifest sections and `SIM_LINUX_KERNEL`/
  `SIM_WORKLOAD_ROOTFS` remain unchanged; the base ext4 workload rerun matches its pinned
  `steps=185464406 traps=98611 pc=0xffffffff805d37fa` and `SIMIR_BOOT_OK` marker.

## Recorded exclusions (with evidence)

- **Network device, virtio-fs, and PCI device gates** — the kernel config enables
  VIRTIO_NET, VIRTIO_FS, 9P, PCI, and RISCV_IOMMU built-in, but simIR's device model
  provides virtio-blk/console and the opt-in PCIe/IOMMU test endpoints only; the COV-12
  boot attaches only virtio-blk (no `-netdev`/`-device virtio-net-device`, no
  `-device vhost-user-fs`, no PCI endpoint). virtio-net, virtio-fs, and PCI device
  probes remain outside this boot gate (PLAT-09/PLAT-10 cover the minimal PCIe/IOMMU
  subsets).
- **Full distribution userland, package manager, init system, and services** — the
  rootfs is a pinned 8-package Debian runtime subset with dash, busybox-static applets,
  glibc, and three shared libraries; `apt`/`dpkg`, systemd/OpenRC, multi-user init,
  locales, PAM, and service management are not installed or exercised. Evidence: the
  package list above and the `/init` script in the build script.
- **GCC cross toolchain execution** — the glibc/gcc path is clang 21 + LLD linking
  against Debian `libc6-dev`/`libgcc-14-dev` CRT/headers/libs; no host
  `riscv64-linux-gnu-gcc` binary and no guest gcc compile job are run (`which
  riscv64-linux-gnu-gcc` finds none on the staging host).
- **Module tree** — the config keeps 194 `=m` options, but only the built-in Image is
  built and shipped; no `/lib/modules` tree or `.ko` module is loaded, so module
  loading/unloading is not exercised.
- **Coverage matrix and performance baseline** — the opt-in `distro` scenario is a
  marker/checksum boot gate, not a new dump-coverage or timing/perf baseline row; the
  [ISA.md §8](../ISA.md#8-workload-coverage-and-uncovered-items) coverage matrix and
  default workload pins stay unchanged.

## Validation

- Build: `SIM_DEBIAN_MIRROR=https://mirrors.tuna.tsinghua.edu.cn/debian
  scripts/build-distro-rootfs.sh .stage/vendor/distro-rootfs` and
  `scripts/build-distro-kernel.sh .stage/vendor/linux-7.3-clang-src
  .stage/vendor/linux-7.3-clang-distro` (the mirror override is optional; digests are
  mirror-independent).
- Gate: `cargo test --manifest-path src/rust/Cargo.toml -p simctl --test
  cov12_distro_linux --release -- --ignored --nocapture` with `SIM_LINUX_FW`,
  `SIM_DISTRO_KERNEL`, and `SIM_DISTRO_ROOTFS` set; skipped cleanly without the distro
  assets.
- Docs gate: `scripts/check-docs.sh`; full gate: `scripts/check.sh` (format, clippy,
  docs gate, self-tests, workspace tests, KB eval); results: check-docs OK (57 files),
  check.sh EXIT 0 with 709 unit / 72 integration / 21 ignored tests and KB eval 150/150,
  plus the opt-in `cov12_distro` gate pass with QEMU 11.1.3 marker/checksum match.
