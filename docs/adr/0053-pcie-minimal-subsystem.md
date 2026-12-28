# 0053 — PCIe ECAM/MMIO/MSI minimal subsystem and opt-in PCIe boards

Date: 2026-12-28. Status: accepted; closes PLAT-09. Runtime record: adds two opt-in board
presets (`virt-aia-pcie`, `virt-aia-pcie-1g`), a non-DTB PCIe host complex/endpoint device,
DTB `/soc/pci@` discovery, board-identity tag 3, and a fail-closed endpoint state section.
Every frozen board preset, DTB byte image, profile bitmask, checkpoint identity, and
workload pin stays unchanged. Builds on [ADR 0019](0019-x-aia-smaia-ssaia-profile-aia-devices-linux.md),
[ADR 0050](0050-server-platform-v1-assessment-and-exclusion.md), and
[ADR 0052](0052-sdtrig-sdext-debug-profile.md).

## Context

[PLAT-02](0050-server-platform-v1-assessment-and-exclusion.md) left HSOC_020 and the Server
SoC PCIe rows (ECM_010–110, MMS_010–080, MSI) as gaps. The owner registered PLAT-09 as the
oracle-backed minimal slice, coupled in parallel with COV-12. QEMU 11.1.3 `virt` exposes
the GPEX host bridge (`pci@30000000`, host bridge `1b36:0008`) with ECAM at `0x3000_0000`
(`0x1000_0000`), 32-bit MMIO at `0x4000_0000` (`0x4000_0000`), high MMIO at
`0x4_0000_0000` (`0x4_0000_0000`), and PIO at `0x0300_0000` (`0x1_0000`), and provides the
`pci-testdev` endpoint (`1b36:0005`) as an enumeration/BAR oracle. Linux 7.3
`pci-host-generic` enumerates the same DTB node; AIA boards route MSI/MSI-X through the
existing M/S IMSIC windows.

## Decision

1. **Opt-in boards and geometry.** `PcieSpec::virt_default()` in
   [pcie.rs](../../src/rust/devices/pcie.rs) binds the eight GPEX window values above.
   `BoardSpec::virt_aia_pcie()` (128 MiB) and `virt_aia_pcie_1g()` (1 GiB) clone the frozen
   `virt-aia`/`virt-aia-1g` device list, paths, RAM, IRQ wires, and `aia` default profile,
   then add `pcie: Some(PcieSpec::virt_default())`; `BoardSpec::names()` has 16 entries.
   Validation requires the AIA topology (`PcieRequiresAia`), aligned non-zero windows,
   no window overlap with RAM, device slots, accelerator, SIMT, or each other
   (`InvalidDeviceGeometry`/`DeviceOverlap*`). Frozen boards stay byte-identical.
2. **ECAM root complex and endpoint.** The host complex stores root bridge `00:00.0`
   (`1b36:0008`, class `0x060000`) and one endpoint `00:01.0` (`1b36:0005`, class
   `0x00ff00`, subsystem `1af4:1100`) in ECAM bus/device/function/register decoding:
   absent functions and buses read all ones and ignore writes; byte/word/dword config
   accesses compose little-endian with fixed read-only IDs and writable command
   (`IO|MEM|BM` mask), BARs, and capability registers. BAR0 is a 4 KiB 32-bit memory
   window, BAR1 a 256 B PIO window, and BAR2 a 4 KiB 32-bit memory window with MSI-X and
   doorbell state; BAR probing returns QEMU masks (`0xfffff000`, `0xffffff01`) and BAR
   decode is inactive until command `MEM`/`IO` enables. Unassigned reads inside the GPEX
   MMIO/PIO windows return all ones and ignore writes, mirroring
   `allow-unmapped-accesses=true`; addresses outside all four windows are unmapped.
   The endpoint capability list differs from QEMU `pci-testdev` only by the added MSI
   (`0x40`) and MSI-X (`0x50`) capabilities (status capabilities bit set); header fields
   through offset `0x2c` match QEMU.
3. **Market endpoint surface.** BAR0/BAR1 implement the QEMU `pci-testdev` byte protocol:
   six tests (three MMIO, three PIO) with names `*-no-eventfd`, `*-wildcard-eventfd`,
   `*-datamatch-eventfd`, header layout test/width/offset/data/count/name at offsets
   0/1/4/8/12/16, offsets `2048 + i` (MMIO) and `128 + i` (PIO), count reset on select and
   datamatch/size filtering on write. The simIR model follows the device write handler
   semantics for all six tests; QEMU TCG suppresses counts on the four eventfd-backed
   tests, so the shared oracle guest uses the two no-eventfd tests and the QEMU quirk is
   recorded as an oracle exclusion. BAR2 hosts a four-vector MSI-X table at offset `0`
   (BIR 2), PBA at `0x800`, and a simIR doorbell at `0xf00`: writing 0 raises MSI, writing
   1..=4 raises MSI-X vector 0..=3. MSI capability: 32-bit address (`!3` mask), 16-bit
   data, enable bit; MSI-X capability: table size 3, enable bit 15, function mask bit 14,
   per-vector mask bit 0, pending bits for masked vectors, pending flush on unmask/function
   unmask, and drop when disabled.
4. **MSI/MSI-X routing.** The endpoint queues 4-byte little-endian `(address, data)`
   requests; `Memory::sync_pcie_msi` drains up to 64 rounds after every PCIe or device
   access and writes `data` into the matching M or S IMSIC window (`offset = address - base`)
   through the existing `Imsic::msi_write` path. Addresses outside both IMSIC windows are
   discarded. No INTx wires, legacy CF8/CFC config, bus mastering/DMA, or I/O port
   instruction model exist; PIO is the DTB-mapped `0x0300_0000` window.
5. **DTB and discovery.** For PCIe boards `dtb::PciConfig` emits `/soc/pci@ecam_base`
   (`compatible = "pci-host-ecam-generic"`, `device_type = "pci"`, `#address-cells = 3`,
   `#interrupt-cells = 1`, `#size-cells = 2`, `linux,pci-domain = 0`, `bus-range 0..0xff`,
   `dma-coherent`, `reg`, three `ranges` entries typed IO/MMIO32/MMIO64, 16-entry
   `interrupt-map` swizzled to `APLIC_S` sources `0x20..=0x23`, and `msi-parent` pointing to
   the S IMSIC; PLIC trees omit `msi-parent`). The FDT parser recognizes this node before
   non-identity range rejection, recovers all eight window values into `PcieSpec`, rejects
   duplicate host bridges, malformed ranges, missing `msi-parent`, and non-IMSIC
   `msi-parent` targets. `BoardSpec::from_dtb` round-trips the geometry. Frozen DTBs emit
   no PCIe node.
6. **Checkpointing and fail-closed restore.** Board identity appends tag 3 followed by the
   eight little-endian window values only when `board.pcie` is set. The devices section
   appends a version-1 PCIe payload after SIMT containing root/endpoint command, BAR probe
   and address words, MSI/MSI-X controls and table entries, test selection/counts, and
   queued requests; decode rejects invalid tags, command masks, BAR alignment/probe
   mismatches, unaligned MSI addresses, pending bits outside four vectors, invalid test
   selection, >64 queued requests, and trailing bytes. Non-PCIe boards keep their exact
   checkpoint bytes and board identity.
7. **Evidence and oracle scope.** Unit tests cover ECAM identity/absent functions, BAR
   sizing/assignment/decode, BAR0 PIO/MMIO protocol, MSI-X table/PBA/doorbell/masks,
   MSI/state round-trip and tamper; machine tests cover M IMSIC delivery, claiming,
   masked flush, discarded addresses, and frozen-board trapping; boot/fdt tests cover DTB
   shape, PLIC/AIA maps, discovery round-trip, and frozen DTB exclusion; CLI tests cover
   opt-in selection without changing AIA defaults. Hermetic
   [plat09_pcie.rs](../../src/rust/simctl/tests/plat09_pcie.rs) runs a shared enumeration
   guest (ECAM IDs, absent functions, BAR sizing/assignment, command decode, BAR0/BAR1
   no-eventfd protocol, unassigned windows) on both simIR and QEMU 11.1.3
   `-device pci-testdev,bus=pcie.0`, and a simIR-only MSI/MSI-X guest against M IMSIC
   (`mtopei`/EIP/PBA/mask/function-mask claims) plus opt-in-only negative and mid-guest
   checkpoint/resume checks. The ignored Linux gate
   [plat09_pcie_linux.rs](../../src/rust/simctl/tests/plat09_pcie_linux.rs) boots the
   `pcie` initramfs on `virt-aia-pcie-1g` and requires identical markers and BAR0 protocol
   output to QEMU `-M virt,aia=aplic-imsic -device pci-testdev,bus=pcie.0`, plus kernel
   enumeration/BAR0 assignment lines and pinned simIR steps/traps/pc.
8. **Recorded exclusions.** The endpoint's MSI/MSI-X oracle parity is excluded: QEMU
   11.1.3 has no GPEX endpoint that offers a simple config/BAR/MSI/MSI-X surface
   equivalent to this minimal device (`pci-testdev` lacks MSI/MSI-X; virtio PCI needs a
   full transport and device model). ACS, AER, ATS/PASID, PCIe 6.0 details, INTx wiring,
   multi-bus bridges, >4 MSI-X vectors, 64-bit MSI address capability, per-vector MSI
   masking, endpoint DMA/bus mastering, RCiEP/SID, and IOMMU translation are outside this
   issue; IOMMU and DMA translation stay with PLAT-10. The QEMU eventfd test-count quirk is
   an oracle-only exclusion; the shared guest avoids those tests.

## Alternatives

- **Enable PCIe on the frozen `virt`/`virt-aia` boards:** rejected; frozen DTB bytes,
  checkpoint identities, and workload pins must stay unchanged.
- **Reuse a QEMU virtio-blk/net PCIe endpoint:** rejected for this issue; it requires the
  full virtio PCI modern transport and datapath, which belongs to the COV-12 coupling
  rather than the minimal PLAT-09 slice.
- **Route endpoint MSI through APLIC `genmsi` only:** rejected; AIA Linux expects direct
  IMSIC `msi-parent` delivery, and a guest may program either M or S IMSIC identity.
- **Model PCIe as an ordinary single-window `DeviceSpec`:** rejected; ECAM, MMIO32,
  MMIO64, and PIO are four non-contiguous windows with shared endpoint state.
- **Emit a `pci` DTB node on every board:** rejected; QEMU parity for frozen boards is
  byte-pinned and Linux probing must stay opt-in.

## Consequences

- Users select `--board virt-aia-pcie` or `virt-aia-pcie-1g` with `--profile aia`; default
  boards and profile mappings are unchanged. COV-12 can build virtio PCI transport on the
  ECAM/BAR/MSI foundation; PLAT-10 can attach IOMMU/DMA to this host complex.
- `docs/ISA.md`, `docs/ISSUES.md`, `TODO.md`, `docs/dev/board-machine.md`,
  `docs/dev/cli-config-testing.md`, the PLAT-02 assessment (HSOC_020/PCIe rows), and the
  operation log record the contract, evidence, and exclusions.
- Future ACS/AER/ATS, legacy INTx, multi-bus, DMA, or additional endpoint work opens a new
  issue/ADR on top of this opt-in contract rather than changing frozen boards.
