# PLAT-09 PCIe minimal subsystem closure (2026-12-28)

Scope: closes `PLAT-09` from the post-PLAT-02 owner decision for HSOC_020 and the Server
SoC PCIe rows (ECM_010–110, MMS_010–080, MSI) in the
[PLAT-02 assessment](2026-12-28-plat02-server-platform-assessment.md). The deliverable is
the minimal PCIe root complex with ECAM config space, BAR MMIO/PIO apertures, a
pci-testdev-compatible endpoint with MSI/MSI-X capabilities, opt-in `virt-aia-pcie` /
`virt-aia-pcie-1g` boards, DTB/discovery, fail-closed checkpoint state, hermetic QEMU
parity guests, and an ignored Linux enumeration gate. Architecture contract:
[ADR 0053](../adr/0053-pcie-minimal-subsystem.md).

## Contract

- `devices::pcie::PcieSpec::virt_default()` pins the QEMU 11.1.3 GPEX geometry: ECAM
  `0x3000_0000`/`0x1000_0000`, MMIO32 `0x4000_0000`/`0x4000_0000`, MMIO64
  `0x4_0000_0000`/`0x4_0000_0000`, PIO `0x0300_0000`/`0x1_0000`.
- `BoardSpec::virt_aia_pcie()` / `virt_aia_pcie_1g()` clone `virt-aia` / `virt-aia-1g`
  (same devices, paths, RAM base sizes 128 MiB / 1 GiB, IRQ wires, `aia` default profile)
  and add `pcie: Some(PcieSpec::virt_default())`. `names()` has 16 entries; validation
  requires AIA (`PcieRequiresAia`), aligned non-zero non-overflowing windows, and no
  overlap with RAM, devices, accelerator, SIMT, or each other.
- `PcieHost` covers root bridge `00:00.0` (`1b36:0008`, class `0x060000`, subsystem
  `1af4:1100`) and endpoint `00:01.0` (`1b36:0005`, class `0x00ff00`, subsystem
  `1af4:1100`). Absent devfn/bus reads all ones and ignores writes; byte/word/dword ECAM
  config accesses compose little-endian; BAR0 4 KiB memory, BAR1 256 B PIO, BAR2 4 KiB
  memory; BAR probes return `0xfffff000`/`0xffffff01`; command `MEM`/`IO` gates decode;
  unassigned GPEX MMIO/PIO window reads return all ones; addresses outside the four windows
  are unmapped.
- Endpoint BAR0/BAR1 implement the QEMU `pci-testdev` byte protocol for six tests
  (`mmio-`/`portio-` × `no-eventfd`/`wildcard-eventfd`/`datamatch-eventfd`, header
  offsets 0/1/4/8/12/16, test offsets `2048+i`/`128+i`). Capabilities `0x40` MSI
  (32-bit address, 16-bit data, enable) and `0x50` MSI-X (4 vectors, table BIR=2 offset 0,
  PBA BIR=2 offset `0x800`, enable/function mask/vector mask/pending) extend the QEMU
  config after offset `0x34`. BAR2 `0xf00` doorbell: write 0 raises MSI, 1..=4 raises
  MSI-X vector 0..=3; masked vectors set PBA pending and flush on unmask/function unmask;
  disabled MSI/MSI-X drops the doorbell.
- MSI/MSI-X requests are 4-byte memory writes queued by the endpoint and drained by
  `Memory::sync_pcie_msi` (up to 64 rounds after PCIe/device accesses) into whichever of
  the M/S IMSIC windows contains the programmed address via `Imsic::msi_write`; addresses
  outside both IMSIC windows are discarded.
- DTB `/soc/pci@30000000` matches the QEMU GPEX node shape (`pci-host-ecam-generic`,
  device_type `pci`, `#address-cells=3`, `#interrupt-cells=1`, `#size-cells=2`,
  `linux,pci-domain=0`, `bus-range 0..0xff`, `dma-coherent`, 21-cell `ranges`,
  `interrupt-map-mask=<0x1800 0 0 7>`, 16-entry AIA `interrupt-map` to `APLIC_S` sources
  `0x20..=0x23`, `msi-parent = <S IMSIC phandle>`). PLIC trees omit `msi-parent`;
  `machine::fdt` parses the node into `PcieSpec` and fails closed on duplicates, malformed
  ranges, missing `msi-parent`, or non-IMSIC targets. Frozen boards emit no PCIe node.
- Checkpoint board identity appends tag 3 plus eight little-endian u64 window values only
  when `board.pcie` is set; the devices section appends a version-1 PCIe payload (root/
  endpoint command, BAR probe/address words, MSI/MSI-X config/table/pending, test
  selection/counts, queued requests). Restore fails closed on tag/version, command mask,
  BAR alignment/probe, unaligned MSI address, PBA bits outside four vectors, invalid test
  selection, >64 requests, or trailing bytes. Frozen board identity and checkpoint bytes
  stay unchanged.

## Evidence

- Unit tests in [pcie.rs](../../src/rust/devices/pcie.rs): ECAM identity/absent/width
  composition; BAR sizing/assignment/decode; BAR0 testdev count rules; MSI-X table/PBA/
  doorbell/vector/function masks and disabled drop; MSI capability, doorbell routing, and
  state encode/restore plus tamper/length rejection.
- Machine tests in [memory.rs](../../src/rust/machine/platform/memory.rs):
  `pcie_endpoint_msi_and_msix_deliver_to_m_imsic` drives M IMSIC `eidelivery=1`, EI 33/34,
  BAR probing/assignment, MSI doorbell to `0x2400_0000`, EIP0 bit/PBA state, `mtopei`
  claim, MSI-X masked flush, outside-IMSIC discard, `meip` line, frozen `virt-aia` trap,
  and debug-read refusal. Board tests in
  [board.rs](../../src/rust/machine/platform/board.rs) cover presets, frozen boards, AIA
  requirement, zero/unaligned windows, RAM/device overlap, and window self-overlap.
- Boot/FDT tests in [dtb.rs](../../src/rust/machine/load/dtb.rs) and
  [fdt.rs](../../src/rust/machine/load/fdt.rs) assert the QEMU-matching node properties,
  ranges, bus-range, AIA/PLIC interrupt maps, DTB round-trip geometry, AIA default profile,
  and frozen DTB absence. CLI tests in
  [cli.rs](../../src/rust/simctl/frontend/cli.rs) assert opt-in selection for `run` and
  `boot` without changing the `aia` default board mapping.
- Hermetic gates in [plat09_pcie.rs](../../src/rust/simctl/tests/plat09_pcie.rs):
  the shared enumeration guest passes on simIR `virt-aia-pcie` and on QEMU 11.1.3
  `-device pci-testdev,bus=pcie.0` (host/endpoint IDs, absent functions, BAR sizing/
  assignment, command decode, BAR0 `mmio-no-eventfd` and BAR1 `portio-no-eventfd` protocol
  with count 1, unassigned MMIO/PIO all-ones). The simIR-only MSI/MSI-X guest passes on
  `virt-aia-pcie` (M IMSIC EIP0/mtopei claims for EI 33/34, PBA pending/unmask flush,
  function-mask flush, disabled drop), traps on frozen `virt-aia`, and resumes from a
  step-32 checkpoint to PASS.
- Ignored Linux gate `plat09_pcie_linux_gate_matches_qemu_pci_testdev` in
  [plat09_pcie_linux.rs](../../src/rust/simctl/tests/plat09_pcie_linux.rs) builds the new
  `pcie` initramfs workload from [pcie.c](../../tests/linux/workloads/pcie.c) and boots it
  on `virt-aia-pcie-1g` with `aia`, OpenSBI v1.9, Linux 7.3, and `--accuracy timing
  --speed semantic`. Pinned simIR result:
  `Marker("PCIE_LINUX_OK") steps=175563884 traps=5707 pc=0xffffffff805d37fa`. Markers:
  `PCIE_HOST 1b36:0008 class=0x060000`, `PCIE_ENDPOINT 1b36:0005 class=0x00ff00`,
  `PCIE_BAR0 base=0x40000000`, `PCIE_BAR0_TEST mmio-no-eventfd count=1`,
  `PCIE_LINUX_OK`; kernel log includes
  `pci 0000:00:01.0: [1b36:0005] type 00 class 0x00ff00 conventional PCI endpoint` and
  `BAR 0 [mem 0x40000000-0x40000fff]: assigned`. The QEMU oracle
  (`-M virt,aia=aplic-imsic -cpu <hypervisor-aia> -m 1G -smp 1 -device pci-testdev,bus=pcie.0`)
  produces the same five markers and both kernel lines. The same gate also confirms the
  BAR2 assignment line only on simIR (capability extension) and no checksum line.
- QEMU 11.1.3 probes: `dumpdtb` emits `pci@30000000` with ECAM `0x30000000`/`0x10000000`,
  PIO `0x03000000`/`0x10000`, MMIO32 `0x40000000`/`0x40000000`, high MMIO
  `0x400000000`/`0x400000000`, `bus-range 0..255`, AIA `msi-parent` S IMSIC, and
  APLIC_S `0x20..0x23` interrupt map; `info pci` shows root `00:00.0` `1b36:0008` and
  `pci-testdev` `00:01.0` `1b36:0005` BAR0 4 KiB mem/BAR1 256 B I/O. Capability lists
  differ after offset `0x34` by design (simIR MSI/MSI-X extension).

## Disposition and limits

- PLAT-02 rows in [the assessment](2026-12-28-plat02-server-platform-assessment.md):
  HSOC_020 is **Partial** (GPEX-equivalent host bridge plus one assignable-style endpoint;
  no broad assignable peripheral set, RCiEP/SID, or PCIe device taxonomy claim); the PCIe
  subsystem category is **Partial** (ECM_010–110 ECAM config enumeration, MMS_010–080 32-bit
  BAR MMIO/PIO apertures, and MSI/MSI-X delivery to IMSIC are covered; ACS, AER, ATS/PASID,
  address/ID routing beyond bus 0, integrated devices, and PCIe 6.0 remain gaps); IOM_010–320
  stays Gap for `PLAT-10`; FIRM_140/RIMT and server compliance claims stay excluded.
- Recorded QEMU exclusions: endpoint MSI/MSI-X parity (QEMU 11.1.3 has no matching simple
  GPEX endpoint; `pci-testdev` lacks MSI/MSI-X and virtio endpoints need a full PCI
  transport); the four eventfd-backed `pci-testdev` count tests (QEMU TCG suppresses their
  counts; simIR implements the device write handler and the shared guest uses the two
  no-eventfd tests). The simIR-only MSI/MSI-X evidence is the hermetic guest plus unit/machine
  tests.
- Boundary exclusions: no ACS/AER/ATS/PASID, PCIe 6.0 details, INTx wiring, legacy CF8/CFC
  config mechanism, multi-bus/bridges, >4 MSI-X vectors, per-vector MSI masks, 64-bit MSI
  address capability, DMA/bus master, virtio PCI transport, or IOMMU; `COV-12` reuses this
  opt-in ECAM/BAR/MSI foundation in parallel and `PLAT-10` attaches IOMMU/DMA next.
- Default `virt`, `virt-aia*`, and every other frozen board preset, DTB byte image, profile
  bitmask, workload manifest pin, and coverage cell set (141 real / 139 formal / 152 none
  over 14 workloads × 27 features) stay unchanged; no Server Platform v1.0 compliance claim
  is added.
- Documents updated: [ADR 0053](../adr/0053-pcie-minimal-subsystem.md),
  [ISSUES.md](../ISSUES.md), [TODO.md](../../TODO.md), [ISA.md](../ISA.md),
  [board-machine.md](../dev/board-machine.md),
  [cli-config-testing.md §1](../dev/cli-config-testing.md#1-frontend-and-configuration-architecture),
  [README.md](../../README.md), [docs/README.md](../README.md),
  [PLAT-02 assessment](2026-12-28-plat02-server-platform-assessment.md), ADR index, and
  the [operation log](2026-12-27-operation-log.md).
- Validation: `scripts/check-docs.sh` passes (55 files) and `scripts/check.sh` passes with
  KB eval 150/150; the ignored Linux gate is pinned and cached under gitignored
  `evidence/log/workloads/<digest>/`.
