# PLAT-10 closure record — RISC-V IOMMU minimal host-bridge subset (2026-12-28)

Scope: closes `PLAT-10` under [ADR 0054](../adr/0054-riscv-iommu-minimal-host-bridge-subset.md).
The release adds one opt-in board, a platform RISC-V IOMMU 1.0 subset for untagged
translated requests, its `iommu-testdev`-compatible PCIe DMA endpoint, DTB discovery, and
checkpoint identity/state. Frozen board presets, DTB bytes, profiles, checkpoint bytes for
frozen boards, and workload pins are unchanged.

## Board, DTB, and checkpoint

- `virt-aia-pcie-iommu` (17th preset, 128 MiB) clones `virt-aia-pcie` and adds
  `iommu = 0x0301_0000/0x1000`, wired APLIC_S sources 36..=39, requester ID `0x0010`.
- DTB emits `/soc/iommu@3010000` (`compatible = "riscv,iommu"`, `#iommu-cells = 1`,
  `reg`, `interrupt-parent` S APLIC, four `interrupts = <source 1>` edge-low entries,
  `msi-parent` S IMSIC, phandle after the AIA nodes) and `/soc/pci@` `iommu-map =
  <0 phandle 0 0x10000>` only when configured. `fdt` discovery validates the node shape,
  APLIC/IMSIC targets, and the PCIe cross-link, and fails closed on half topologies.
- Board identity appends tag 4 with `base u64`, `size u64`, `irq_base u32`. The devices
  section appends the IOMMU state payload after PCIe; `PcieHost` uses state version 2 on
  IOMMU boards (version 1 stays byte-identical on frozen boards). Restore validates the
  payload and rebuilds queue owner masks so CQT/FQH/PQH stay writable after resume.

## Subset boundary (ADR 0054)

| Area | Included | Excluded |
|---|---|---|
| Capabilities | version 1.0, SV39, IGS=WSI (1), DBG, PAS=56; `CAP = 0x0000_0038_9000_0210` | SV32/SV48/SV57, all SVx4/SVRSW60T59B (G-stage/nested), MSI_FLAT/MSI_MRIF, AMO_HWAD, ATS/T2GPA, HPM, PD8/PD17/PD20 |
| Registers | CAP, FCTL (WSI=1 read-only), DDTP (OFF/BARE/1LVL/2LVL/3LVL), CQ/FQ/PQ bases/heads/tails/CSRs, IPSR, ICVEC, TR_REQ_IOVA/CTL/RESPONSE | HPM registers (RAZ/WI), MSI configuration table (RAZ/WI), MSI generation |
| Context | 32-byte base DC (`tc`, `iohgatp`, `ta`, `fsc`), `TC.V`, `DTF`, BARE/SV39 S-stage | Extended DC, PDT/PASID/SVA, ATS/PRI/PRPR/T2GPA, GADE/SADE/SBE/SXL/PE/PDTV, G-stage, MSI fields |
| Translation | Sv39 three-level walk, aligned superpages, U/A/D checks, leaf permissions, canonical VA, NAPOT rejected | PBMT, Svnapot/N, hardware A/D update, Sv48/Sv57, non-RAM table/queue targets |
| Queues | CQ command drain (IOTINVAL.VMA/GVMA, IOFENCE.C with AV write, IODIR.DDT/PDT, ATS illegal), FQ records with QEMU causes/TTYPEs/DID/PV/PID and overflow/memfault bits, PQ control without records | Context/IOT caches (commands accepted as no-ops), PRI records, queue sizes above 2^13 entries (LOG2SZ clamped to 12) |
| Interrupts | Wired pulses to APLIC sources 36+vector, IPSR FIP/CIP notify and W1C/update rules, ICVEC clamp 0x3333 | MSI-based IOMMU notification |
| PCIe DMA | `00:02.0` `1b36:0005` BAR0 protocol (trigger/GVA/GPA/len/result/dbell/attrs), per-page translation write, physical readback verify, QEMU result codes | DMA to device/MMIO targets, partial-page failure rollback, ACS/AER/ATS/PASID, PCIe 6.0 |
| Oracle | QEMU 11.1.3 `riscv-iommu-device` with `intremap=false, ats=false, g-stage=false, hpm-counters=0` and `iommu-testdev,addr=2.0` | Linux IOMMU driver integration gate |

## Implementation

- [devices/iommu.rs](../../src/rust/devices/iommu.rs): `IommuHost`, register masks and
  queue/translation/debug/fault logic, state encode/restore.
- [devices/pcie.rs](../../src/rust/devices/pcie.rs): optional `00:02.0` DMA endpoint,
  BAR0 register protocol, DMA request queue/completion, version 2 state.
- [machine/platform/board.rs](../../src/rust/machine/platform/board.rs): preset, field,
  names/CLI mapping, geometry/APLIC-source validation.
- [machine/platform/memory.rs](../../src/rust/machine/platform/memory.rs): IOMMU MMIO
  branch, wired-pulse forwarding through the APLIC, DMA translation/pattern/verify path,
  RAM invalidation, checkpoint payload.
- [machine/load/dtb.rs](../../src/rust/machine/load/dtb.rs) and
  [machine/load/fdt.rs](../../src/rust/machine/load/fdt.rs): node/`iommu-map` emission and
  fail-closed discovery round-trip.
- [machine/state/checkpoint.rs](../../src/rust/machine/state/checkpoint.rs): board
  identity tag 4.
- [simctl/frontend/cli.rs](../../src/rust/simctl/frontend/cli.rs): help text and opt-in
  parse test.

## Evidence

- **Unit (`devices`)**: `capability_register_masks_and_raz_regions`,
  `ddtp_transition_rules_and_multilevel_walks`,
  `sv39_translation_permissions_superpages_and_faults`,
  `context_validation_exclusions_and_dtf_filtering`,
  `translation_request_debug_and_blocked_pid`,
  `queues_masks_overflow_memfault_commands_and_ipsr`,
  `irq_pulses_follow_icvec_and_clear_when_pending`,
  `state_roundtrip_and_fail_closed_tamper`, and
  `iommu_dma_endpoint_protocol_and_state_version`.
- **Unit (`machine`)**: `iommu_board_translates_dma_and_records_faults_through_the_bus`,
  `iommu_preset_validates_and_rejects_bad_topology`,
  `iommu_node_matches_qemu_shape_only_when_configured`,
  `iommu_dtb_discovers_subset_and_rejects_half_topologies`, and
  `iommu_board_identity_appends_tag_four_only_when_configured`.
- **Hermetic guest parity** ([plat10_iommu.rs](../../src/rust/simctl/tests/plat10_iommu.rs),
  shared ELF run on simIR `virt-aia-pcie-iommu` and QEMU 11.1.3 `-M
  virt,aia=aplic-imsic,iommu-sys=on` with the narrowed globals and
  `-device iommu-testdev,addr=2.0`): reset registers, CAP subset fields, FCTL.WSI, ICVEC
  clamp, queue setup, endpoint identity/BAR/unarmed/BAD_LEN/BAD_ATTRS, DDTP OFF fault
  record, DDTP transition rejection, positive DMA readback, mismatched GPA, unmapped IOVA
  `WR_FAULT_S`, read-only write fault, context `TC.V = 0`/reserved-bit faults with
  IOTINVAL+IODIR flushes, TR debug success/faults/blocked DID/PID and QEMU's
  `DMA_DISABLED` response quirk, CQ IOTINVAL/IOFENCE/IODIR/illegal ATS handling, FQ
  overflow + IPSR W1C, and DDTP BARE identity. Both runs pass with a nonzero fail code on a
  failing check.
- **simIR-only guest**: exact `CAP`, excluded-bit zeroing, FCTL read-only WSI, HPM/MSI
  RAZ/WI, CQB LOG2SZ clamp, and DDTP unknown-mode rejection; the same guest traps on
  `virt-aia-pcie` because the IOMMU node is absent.
- **Checkpoint resume**: the shared guest is saved mid-run on `virt-aia-pcie-iommu` and
  resumed from the checkpoint to PASS; tamper tests reject tag, CAP, DDTP, busy, queue,
  pulse, trailing-byte, and truncation corruptions.
- **QEMU 11.1.3 oracle deltas recorded**: QEMU keeps PD8, SV32/SV48/SV57, and IGS=BOTH
  capability bits set; `TR_RESPONSE` hardcodes `DMA_DISABLED` after context fetch failure;
  QEMU caches device contexts/translations so the shared guest issues spec-required
  IOTINVAL/IODIR flushes; QEMU's MSI configuration table is absent from this subset.

## PLAT-02 rows and follow-ups

[PLAT-02 assessment](2026-12-28-plat02-server-platform-assessment.md) updates the IOMMU
category (`IOM_010–320`) from Gap to Partial with this covered subset and the named
exclusions above; `HSOC_010` stays a gap (no Server SoC compliance claim). Remaining
IOMMU extensions (PASID/SVA, ATS/PRI, MSI remapping, G-stage, HPM, Sv48/57, Linux driver
gate) stay outside this release; the PCIe subsystem row records the opt-in IOMMU board
without changing its ACS/AER exclusions.
