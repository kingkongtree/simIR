# DV-06 closure: QEMU 11.2.0 oracle re-pin and parity re-baseline (2026-12-29)

DV-06 is closed: QEMU 11.2.0 becomes the frozen oracle; ADR 0057 supersedes ADR 0056.
No simIR profile, board, DTB, device, checkpoint, or asset pin changes; the change is the
oracle pin, test fallback paths, toolchain checks, probe dispositions, ADR, and current
docs.

## Oracle pin

- Source tarball: `.stage/vendor/qemu-11.2.0.tar.xz`, sha256
  `baae6eac4a6dbeffaff194e23f0fe7f72514480071bb2d0f0e9b70c3b4aaded5`, unpacked at
  `.stage/vendor/qemu-11.2.0`.
- Build: out-of-tree `.stage/qemu-11.2.0-build` with
  `configure --target-list=riscv64-softmmu --disable-gtk --disable-sdl --disable-vnc --disable-spice --disable-tools --disable-guest-agent --disable-werror --disable-docs --enable-plugins`
  under the x86_64 development sysroot `fvp/vendor-rem/upstream-qemu/deps/sysroot`
  (`PKG_CONFIG_SYSROOT_DIR`, `PKG_CONFIG_LIBDIR`, `C_INCLUDE_PATH`, `LIBRARY_PATH`),
  then `ninja -j8`.
- Frozen binary: `../fvp/vendor-rem/upstream-qemu/qemu-11.2.0/build/qemu-system-riscv64`,
  sha256 `185a682f6e0f8bcdc8d48c5155be93ebed53b531de0f8884dd3a68cf39b9c12b`,
  `QEMU emulator version 11.2.0`. The 11.1.3 build stays on disk as previous-oracle
  reference only.

## Probe and parity evidence

- `tools/dv/test_qemu_delta_probe.py`: 7 tests pass.
- `scripts/check-qemu-delta.sh` with `SIM_QEMU_DELTA_PIN_SRC` = 11.2.0 source,
  `SIM_QEMU_DELTA_REF_SRC` = 11.1.3 source, `SIM_QEMU` = 11.2.0 binary, `SIM_LINUX_FW` =
  OpenSBI v1.9: five delta rows report `source=none disposition=pinned_11_2_0`.
- QEMU 11.2.0 DTB probes: `aia-guests=1 harts=2 guest_bits=1 size=0x4000` and
  `aia-guests=7 harts=2 guest_bits=3 size=0x10000`, both pass.
- `cargo test --workspace --release` (worktree, QEMU 11.2.0 fallback paths, hermetic QEMU
  parity guests included) passes.
- Env-gated parity gates run with the 11.2.0 oracle:
  - `workloads_linux`: 3/3 tests pass (geilen7 variant plus the unified base/initrd/KVM
    gates); every workload reports `qemu=match` (base, llama2-int8, isp-conv, crypto,
    kvm-guest, llm-ops, stack, kvm-smp, simd, smp, simt, crypto-zk, cmo, realdata,
    kvm-rtos, kvm-rtos-smp), all steps, traps, pc, checksums, and checkpoint
    bytes unchanged.
  - `plat09_pcie_linux`: 1/1 passes (`steps=175563884 traps=5707 pc=0xffffffff805d37fa
    qemu=match`, 265.26 s).
  - `cov12_distro_linux`: 1/1 passes (`steps=217260931 traps=117317
    pc=0xffffffff8069a39c checksum=0xce9b185aa5783583 qemu=match`, 240.79 s).
  - `workloads_zephyr`: 1/1 passes (hello/shell/smp-pi digests and steps/traps match
    QEMU 11.2.0, 20.45 s).
  - Hermetic QEMU parity guests in workflow tests pass in the workspace suite: AIA/GEILEN,
    Sdtrig mcontrol6 parity (`isa10_debug`), PCIe pci-testdev (`plat09_pcie`), and IOMMU
    iommu-testdev plus checkpoint resume (`plat10_iommu`); `workloads_linux.rs` pins stay
    unchanged.
- `scripts/check-dv.sh` passes (bounded formal grid 1668 cases; `random_diff` 16/16 vs
  QEMU 11.2.0; upstream riscv-tests adapter 150/150 when configured).
- Repository gate: `scripts/check-docs.sh` (OK, 63 files), `scripts/test-check-docs.sh`
  (R1-R13), `scripts/check-qemu-delta.sh` (env-configured), `scripts/check-dv.sh`,
  `scripts/check-msrv.sh`, and `scripts/check.sh` pass.

## Deviations

No delta was classified as a required behaviour deviation; the five tracked rows match
the ADR 0056 inventory with 11.2.0 as the frozen side. The 11.1.3 oracle remains a
historical reference only.
