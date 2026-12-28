# 0057 — QEMU 11.2.0 oracle re-pin and parity re-baseline

Date: 2026-12-29. Status: accepted; closes DV-06; supersedes
[ADR 0056](0056-qemu-11-2-oracle-delta-probe-and-keep-11-1-3.md). Builds on
[ADR 0047](0047-scalar-crypto-zk-profile-and-workload.md),
[ADR 0052](0052-sdtrig-sdext-debug-profile.md),
[ADR 0053](0053-pcie-minimal-subsystem.md),
[ADR 0054](0054-riscv-iommu-minimal-host-bridge-subset.md), and the
[upstream source register](../dev/upstream-sync.md).

## Context

ADR 0056 kept QEMU 11.1.3 as the frozen oracle and left the staged QEMU 11.2.0 tree
reference-only, with five source/DTB probe rows recording the IMSIC stride refactor and
no required guest-visible delta. DV-06 promotes 11.2.0 to the frozen oracle: build and pin
it reproducibly, re-baseline every oracle parity gate, and record the decision and pin
in the current docs.

## Pin and reproducible build

- Source: upstream `qemu-11.2.0.tar.xz` staged at `.stage/vendor/qemu-11.2.0.tar.xz`
  (sha256 `baae6eac4a6dbeffaff194e23f0fe7f72514480071bb2d0f0e9b70c3b4aaded5`), unpacked
  at `.stage/vendor/qemu-11.2.0` (symlink shared across worktrees).
- Out-of-tree build: `.stage/qemu-11.2.0-build` with
  `configure --target-list=riscv64-softmmu --disable-gtk --disable-sdl --disable-vnc --disable-spice --disable-tools --disable-guest-agent --disable-werror --disable-docs --enable-plugins`
  using the x86_64 development sysroot at
  `fvp/vendor-rem/upstream-qemu/deps/sysroot` (`PKG_CONFIG_SYSROOT_DIR`,
  `PKG_CONFIG_LIBDIR`, `C_INCLUDE_PATH`, `LIBRARY_PATH`), then `ninja -j8`.
- Frozen binary asset path (outside the repository, env-level):
  `../fvp/vendor-rem/upstream-qemu/qemu-11.2.0/build/qemu-system-riscv64`
  (sha256 `185a682f6e0f8bcdc8d48c5155be93ebed53b531de0f8884dd3a68cf39b9c12b`,
  `QEMU emulator version 11.2.0`). The 11.1.3 build remains on disk as historical reference
  only; no tracked code or default gate uses it.
- All oracle default paths, `scripts/setup-toolchain.sh` version checks, and current docs
  point to 11.2.0.

## Re-baseline probes

The five delta rows and DTB probes from ADR 0056 are re-run with 11.2.0 as the frozen pin
and 11.1.3 as the previous source:

| Delta | Source probe (11.2.0 vs 11.1.3) | Behaviour probe | Disposition |
|---|---|---|---|
| IMSIC stride | container mapping and explicit `m_imsic_stride`/`s_imsic_stride` plus overlap assertions; layout unchanged | QEMU 11.2.0 DTB dumps at `aia-guests=1`/`7`: S IMSIC `0x4000`/`0x10000`, `guest_bits=1`/`3` | pinned 11.2.0 |
| G-stage A/D write permission | `get_physical_address` and `riscv_cpu_tlb_fill` identical | `kvm-guest`/`kvm-smp` parity gates stay green | pinned 11.2.0 |
| Svnapot/PBMT PTE checks | page walk and `PTE_PBMT`/`PTE_N` checks identical | `sv` profile tests unchanged | pinned 11.2.0 |
| svinval virtual-instruction | `trans_svinval.c.inc` byte-identical | source probe only | pinned 11.2.0 |
| LCOFI | no LCOFI/scountovf delta; PMU counter accounting differs | `zihpm` gate pins unchanged | pinned 11.2.0 |

The probe tool is [tools/dv/qemu_delta_probe.py](../../tools/dv/qemu_delta_probe.py) with
[tools/dv/test_qemu_delta_probe.py](../../tools/dv/test_qemu_delta_probe.py) and the
optional gate [scripts/check-qemu-delta.sh](../../scripts/check-qemu-delta.sh); missing
source trees still skip cleanly. The IMSIC DTB probes pass on 11.2.0 for `aia-guests=1`
and `aia-guests=7` with two harts.

## Parity re-baseline

Workspace unit/integration tests, the hermetic QEMU parity guests (AIA/GEILEN, Sdtrig,
PCIe, IOMMU), and the env-gated Linux/Zephyr/PCIe/distro workload gates run against QEMU
11.2.0. simIR's own architectural pins (steps, traps, checksums, DTB bytes, profiles,
boards, assets) stay unchanged unless the gate evidence in the closure record says
otherwise; every changed oracle expectation is recorded there. The full gate list and
results are in [the DV-06 closure record](../audits/2026-12-29-dv06-qemu-11-2-0-oracle-rebaseline.md).

## Decision

1. **QEMU 11.2.0 is the frozen oracle.** The oracle pin is QEMU 11.2.0; ADR 0056's
   keep-11.1.3 decision is superseded and 11.1.3 is history.
2. **Delta probes stay repeatable.** The five delta rows and IMSIC DTB probes remain part
   of the optional QEMU delta gate with 11.2.0 as the pinned source and 11.1.3 as the
   reference; any future source delta records `re_pin_review`.
3. **No simIR architecture change.** No profile, board, DTB, device, checkpoint, or guest
   workload change is made by this re-pin; only oracle pins, test fallback paths,
   toolchain checks, probe dispositions, ADR, and current docs change.

## Consequences

- `scripts/setup-toolchain.sh` requires QEMU 11.2.0; tests fall back to the 11.2.0 frozen
  binary path when `SIM_QEMU` is unset.
- ADR 0056 remains append-only history; future oracle re-pins add a new ADR and update
  [cli-config-testing.md §6](../dev/cli-config-testing.md#6-pinned-upstream-assets-and-references)
  and [upstream-sync.md](../dev/upstream-sync.md).
