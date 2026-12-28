# PLAT-08 AIA GEILEN>=5 board variant closure: GEILEN=7 presets (2026-12-28)

Scope: closes `PLAT-08` from the post-PLAT-02 owner decision for the `IIC_040` server gap
(≥5 VS guest interrupt files per hart) in the
[PLAT-02 assessment](2026-12-28-plat02-server-platform-assessment.md). The deliverable is
two opt-in AIA×H board presets with GEILEN=7, matching the QEMU `aia-guests=7` oracle,
plus hermetic and ignored Linux gate evidence. No ADR is needed: the change is preset data,
registry/CLI wiring, and tests; it extends the board plumbing already accepted in
ADR 0021 (AIA×H guest interrupt files; see [ADR index](../adr/README.md)) which caps GEILEN
at QEMU's seven guest files, and touches no ISA, hart, IR, timing, or frozen oracle contract.

## Contract and registry

- `VIRT_IMSIC_GUESTS_GEILEN7 = 7` in
  [board.rs](../../src/rust/machine/platform/board.rs); the shared
  `virt_hypervisor_aia_devices_with_guests(harts, guests)` helper sets the S-level IMSIC
  guest count and resizes its window to `harts * stride_bytes(guests)`.
- `BoardSpec::virt_hypervisor_aia_geilen7()` (`--board virt-hypervisor-aia-geilen7`, 128 MiB
  RAM) and `BoardSpec::virt_hypervisor_aia_geilen7_1g()` (`--board
  virt-hypervisor-aia-geilen7-1g`, 1 GiB RAM for Linux gates) keep the AIA device list,
  paths, console, timebase, IRQ wires, and `hypervisor-aia` default profile.
- Geometry: GEILEN=7 with `riscv,guest-index-bits = 3`, S IMSIC window `harts * 0x8000`
  (`0x8000` for one hart, `0x10000` for two), M IMSIC window `harts * 0x1000`. The frozen
  `virt`, `virt-aia*`, and `virt-hypervisor-aia*` presets keep their exact GEILEN=1
  geometry (`0x2000` S window) and DTB bytes.
- Both presets appear in `BoardSpec::names()` (14 entries), `by_name`, and CLI help; they
  are selected with `--board` plus `--profile hypervisor-aia` and never replace the
  profile's default board mapping.
- DTB round-trip: `BoardSpec::from_dtb` recovers `guests = 7` from `guest-index-bits = 3`
  (2^3 - 1) and validates the 0x8000/0x10000 S windows. Checkpoint state stays 1689 B for
  `hypervisor-aia`; GEILEN remains platform-injected and never serialized, while `hgeip`
  masks accept bits 1..=7 (`0xfe`) and reject bit 8.

## Evidence

- Unit tests: `board::tests::hypervisor_aia_geilen7_preset_exposes_seven_guest_files`
  (presets, geometry, frozen 1-guest boards, negative stride/count);
  `memory::tests::hypervisor_aia_geilen7_drives_seven_guest_files_and_clears_each`
  (guest pages 1..=7 `eidelivery`/`eie`/MSI writes accumulate `hgeip = 0xfe`, host `seip`
  stays low, each `topei` clears its bit, `vgein=8` is rejected, the 1-guest board rejects
  guest 2); `load::boot::tests::geilen7_dtb_encodes_guest_index_bits_three_and_round_trips`
  (both RAM variants, two-hart windows, frozen DTB unchanged);
  `arch::state::tests::hypervisor_aia_checkpoint_appends_guest_interrupt_state_fail_closed`
  (`hgeip = 0xfe` round-trips; bit 8 fails closed); CLI preset parse assertions in
  [cli.rs](../../src/rust/simctl/frontend/cli.rs).
- QEMU 11.1.3 DTB probe: `-machine virt,aia=aplic-imsic,aia-guests=7,dumpdtb` emits
  `riscv,guest-index-bits = <0x03>`, S IMSIC `reg = 0x28000000 size 0x8000`, and M IMSIC
  `size 0x1000`, matching the simIR preset geometry.
- Linux gate: `geilen7_kvm_guest_boot_matches_qemu` in
  [simctl/tests/workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs) boots
  the `kvm-guest` workload on `virt-hypervisor-aia-geilen7-1g` with `hypervisor-aia`,
  OpenSBI v1.9, Linux 7.3 LTS, and the freestanding rootfs. Pinned simIR result:
  `Marker("SIMIR_KVM_HOST_DONE") steps=177290479 traps=5972 pc=0xffffffff805d37fa`; markers
  include `kvm [1]: AIA available with 7 guest external interrupts`, `guest-index-bits: 3`,
  `SIMIR_KVM_GUEST_ENTRY_OK`, and `SIMIR_KVM_HOST_DONE` (no checksum line for `kvm-guest`).
  The QEMU oracle runs `-M virt,aia=aplic-imsic,aia-guests=7` with the hypervisor-aia CPU
  and `-m 1G`; markers and checksum-line state match. Run:
  `cargo test -p simctl --test workloads_linux --release geilen7_kvm_guest_boot_matches_qemu
  -- --ignored --nocapture` → `1 passed`, `GEILEN7_GATE ... qemu=match` (254.44 s), cached
  under gitignored `evidence/log/workloads/geilen7/`.

## PLAT-02 gap update and limits

- The PLAT-02 assessment `IIC_040` row now records coverage through the opt-in GEILEN=7
  boards; PLAT-08 is closed and removed from [ISSUES.md](../ISSUES.md) and [TODO.md](../../TODO.md).
  Remaining server gaps stay with `PLAT-09` (PCIe), `PLAT-10` (IOMMU), `ISA-10`
  (Sdtrig/Sdext), and `ISA-11` (RVA23S64 composition).
- GEILEN=7 is the QEMU maximum; no `>7` guest-file geometry is claimed. The default
  `hypervisor-aia` board mapping, frozen DTB bytes, workload manifest pins, coverage cells
  (141 real / 139 formal / 152 none over 14 workloads × 27 features), and QEMU 11.1.3
  version stay unchanged. No Server Platform v1.0 compliance claim is added.
- Documents updated: [ISSUES.md](../ISSUES.md), [TODO.md](../../TODO.md), [ISA.md](../ISA.md),
  [board-machine.md](../dev/board-machine.md), [cli-config-testing.md §1](../dev/cli-config-testing.md#1-frontend-and-configuration-architecture),
  [README.md](../../README.md), [docs/README.md](../README.md), the [PLAT-02 assessment](2026-12-28-plat02-server-platform-assessment.md),
  and the [operation log](2026-12-27-operation-log.md).
- Validation: `scripts/check-docs.sh` and `scripts/check.sh` pass; KB eval stays 150/150.
