# 0054 — RISC-V IOMMU minimal host-bridge subset and opt-in IOMMU board

Date: 2026-12-28. Status: accepted; closes PLAT-10. Runtime record: adds one opt-in board
preset (`virt-aia-pcie-iommu`), a platform IOMMU device (`riscv,iommu`), an
`iommu-testdev`-compatible PCIe DMA endpoint at `00:02.0`, DTB `/soc/iommu@` discovery and
`pci/iommu-map`, board-identity tag 4, and a fail-closed IOMMU state section with a PCIe
state version 2 when the DMA endpoint is present. Every frozen board preset, DTB byte
image, profile bitmask, checkpoint identity, and workload pin stays unchanged. Builds on
[ADR 0050](0050-server-platform-v1-assessment-and-exclusion.md) and
[ADR 0053](0053-pcie-minimal-subsystem.md).

## Context

[PLAT-02](0050-server-platform-v1-assessment-and-exclusion.md) left HSOC_010 and the
Server SoC IOM rows (IOM_010–320) as gaps. QEMU 11.1.3 exposes the RISC-V IOMMU 1.0
platform device through `-M virt,iommu-sys=on` as `/soc/iommu@3010000`
(`compatible = "riscv,iommu"`, four APLIC_S wired interrupts `0x24..=0x27`, `msi-parent`
S IMSIC, `#iommu-cells = 1`), adds `iommu-map = <0 phandle 0 0x10000>` to the GPEX
`/soc/pci@30000000` node, and provides the `iommu-testdev` PCI endpoint
(`1b36:0005`, MMIO BAR0) that issues a translated DMA write and verifies the untranslated
result. The QEMU device type is `riscv-iommu-device`; its capability set can be narrowed
with `-global riscv-iommu-device.intremap=false`, `.ats=false`, `.g-stage=false`, and
`.hpm-counters=0`. PLAT-09 already supplies the GPEX ECAM/MMIO geometry and endpoint MSI
routing on `virt-aia-pcie`.

## Decision

1. **One opt-in board.** `BoardSpec::virt_aia_pcie_iommu()` (128 MiB) clones
   `virt-aia-pcie` (devices, paths, RAM, IRQ wires, `aia` default profile) and adds
   `iommu: Some(IommuSpec::virt_default())`: base `0x0301_0000`, size `0x1000`, wired
   interrupt base `36` (APLIC sources `0x24..=0x27`), endpoint requester ID `0x0010`
   (`00:02.0`). `BoardSpec::names()` has 17 entries. Validation requires the AIA topology
   and a PCIe root complex (`IommuRequiresPcie`), aligned non-zero windows, no overlap
   with RAM, device slots, accelerator, SIMT, PCIe windows, or other windows, and the four
   wired sources inside the APLIC source count. Boards without `iommu` keep their exact
   device list, DTB bytes, checkpoint identity, and endpoint map (`00:02.0` stays absent).
2. **Capability boundary (version 1.0, untagged).** `CAP = 0x0000_0038_9000_0210`:
   - Included: `VERSION = 0x10`, `SV39`, `IGS = 1` (wire-signaled interrupts only),
     `DBG` (translation-request debug registers), `PAS = 56` physical-address bits.
   - Excluded (bit clear): `SV32`/`SV48`/`SV57`, all `SV*X4` and `SVRSW60T59B` (no
     G-stage or nested translation), `MSI_FLAT` and `MSI_MRIF` (PCIe endpoint MSI/MSI-X
     and IOMMU-internal MSI generation stay outside translation; PLAT-09 MSI routing is
     unchanged), `AMO_HWAD` (no hardware A/D updates), `ATS` and `T2GPA` (no ATS/PRI/page
     requests), `HPM` (no performance counters), and `PD8`/`PD17`/`PD20` (no PASID and no
     process-directory tables).
   - QEMU parity runs with `intremap=false` (base 32-byte device contexts),
     `ats=false`, `g-stage=false`, and `hpm-counters=0`. Recorded oracle deltas: QEMU
     keeps `PD8`, `SV48`/`SV57` (and `SV32`), and `IGS = BOTH` set; the shared guest
     asserts only the common subset fields (version, SV39, PAS 56, DBG).
3. **Register interface.** The 4 KiB MMIO window implements the RISC-V IOMMU 1.0
   register layout for the included subset with QEMU-compatible read/write masks:
   `CAP` (RO), `FCTL` (reset and RO `WSI = 1` because `IGS = 1`; `BE`/`GXL = 0`), `DDTP`
   (`OFF`/`BARE`/`1LVL`/`2LVL`/`3LVL` with QEMU transition rules and sanitized writes),
   `CQB`/`CQH`/`CQT`, `FQB`/`FQH`/`FQT`, `PQB`/`PQH`/`PQT`, `CQCSR`, `FQCSR`, `PQCSR`,
   `IPSR`, `TR_REQ_IOVA`, `TR_REQ_CTL`, `TR_RESPONSE`, and `ICVEC` (avail `0x3333`,
   per-nibble clamp). Queue enables latch base/`LOG2SZ` (`LOG2SZ` clamped to `<= 12`),
   reset head/tail, set `CQON`/`FQON`/`PQON`, and accept W1C error bits; queue head/tail
   direction matches QEMU (guest owns `CQT`/`FQH`/`PQH` while active, hardware owns the
   other side). Page-request queue control is implemented mechanically but never
   produces records because `PRI`/`ATS` are excluded. HPM registers and the
   `0x300..=0xfff` MSI configuration table region are RAZ/WI. Accesses are 4- or 8-byte
   aligned only.
4. **Device directory and translation.** Extended device contexts, MSI page tables,
   process directories, and G-stage tables are not fetched: only 32-byte base contexts
   (`tc`, `iohgatp`, `ta`, `fsc`) are supported. `DDTP.OFF` faults every request with
   `DMA_DISABLED`; `DDTP.BARE` bypasses translation; directory walks check valid/PPN/
   reserved bits and device-ID width (`1LVL`: 7 bits, `2LVL`: 16, `3LVL`: 24). A base
   context is valid when `tc.V = 1`, `tc` reserved bits are zero, `iohgatp.MODE = BARE`,
   `tc.DTF` is accepted, and all of `EN_ATS`/`EN_PRI`/`T2GPA`/`PRPR`/`PDTV`/`DPE`/`GADE`/
   `SADE`/`SXL`/`SBE` are zero; `fsc.MODE` is `BARE` or `SV39` only (other defined ATP
   modes fault `DDT_MISCONFIGURED`, encodings above `SV57` fault `DDT_INVALID`).
   Untagged requests carry `process_id = 0`; `TR_REQ_CTL.PID` must be zero when `PDTV = 0`
   (`TTYPE_BLOCKED` otherwise). S-stage translation implements the Sv39 three-level walk
   (canonical-VA check, `V`/reserved/`R`/`W`/`X`/`U`/`A`/`D` checks, aligned superpages,
   U-only leaf requirement for untagged requests, leaf permissions) and rejects leaf
   `N` (Svnapot) as a reserved attribute; PBMT and hardware A/D updates are out of scope.
   No context or translation caches are kept, so `IODIR`/`IOTINVAL` commands are validated
   and accepted as no-ops; `IOFENCE.C` with `AV = 1` performs the 4-byte physical write.
   Non-RAM physical addresses for DDT/PT/queue/fence accesses fail closed
   (`DDT_LOAD_FAULT` / memory fault bits / `CQMF`).
5. **Command and fault queues.** A `CQT` write drains commands while `CQON` is set and no
   error bit is pending, advancing `CQH` after each accepted command; `IOTINVAL.VMA/GVMA`,
   `IOFENCE.C` (reserved-bit check), `IODIR.INVAL_DDT/PDT` (`DV = 0` on PDT is illegal)
   are accepted, ATS commands and unknown encodings set `CMD_ILL` without advancing
   `CQH`, and clearing W1C error bits reprocesses pending commands. Fault records are
   32-byte `{hdr, 0, iotval, iotval2}` writes into the active fault queue with QEMU cause
   and TTYPE encodings (`DMA_DISABLED 256`, `DDT_LOAD_FAULT 257`, `DDT_INVALID 258`,
   `DDT_MISCONFIGURED 259`, `TTYPE_BLOCKED 260`, S-stage `WR_FAULT_S 15`/`RD_FAULT_S 13`,
   PTE-fetch `WR_FAULT 7`/`RD_FAULT 5`, `UADDR_RD 2`/`UADDR_WR 3`), `DID`, `PV = 0`, and
   `DTF` cause filtering. Head==next sets `FQOF` without writing; a failed record write
   sets `FQMF`. `IPSR` pending bits and `ICVEC` vector selection follow QEMU's notify and
   W1S/W1C update rules; notifications emit one-cycle wired pulses toward APLIC sources
   `36 + vector` (through the M-domain delegation path) and never generate MSI.
6. **PCIe DMA path and fault injection.** When the board has an IOMMU, `PcieHost` adds
   the `iommu-testdev`-compatible endpoint at `00:02.0` (`1b36:0005`, class `0xff`,
   4 KiB 32-bit MMIO BAR0): `DMA_TRIGGERING` (read-to-run), `DMA_GVA_LO/HI`,
   `DMA_GPA_LO/HI`, `DMA_LEN`, `DMA_RESULT`, `DMA_DBELL` (arm/disarm), and `DMA_ATTRS`
   (default non-secure space bit). Reading `DMA_TRIGGERING` queues a translated DMA write
   of `0x12345678` repeated little-endian over `[GVA, GVA+LEN)` through the IOMMU for
   requester `0x0010`, then reads `DMA_GPA` directly from RAM and verifies it; results
   match QEMU (`0` pass, `0xffffffff` idle, `0xfffffffe` busy, `0xdead0001` bad length,
   `0xdead0002` translation/write failure, `0xdead0003` physical read failure,
   `0xdead0004` mismatch, `0xdead0005` not armed, `0xdead0006` inconsistent attrs).
   Translation is per 4 KiB page with leaf permissions; a translation fault stops the
   transfer, records a fault for the request with TTYPE `UADDR_WR`, and yields `TX_FAIL`
   without partial-page writes. Translated writes and physical verification reads target
   board RAM only. Endpoint MSI/MSI-X (PLAT-09) bypasses the IOMMU.
   `TR_REQ_IOVA`/`TR_REQ_CTL` runs the same translation without caching and reports
   `TR_RESPONSE` as QEMU does (success `PPN << 10`; fault `1 | cause << 10`, with QEMU's
   recorded quirk that a failed context fetch reports `DMA_DISABLED << 10`).
7. **DTB and discovery.** The AIA tree emits `/soc/iommu@3010000`
   (`compatible = "riscv,iommu"`, `#iommu-cells = 1`, `reg`, `interrupt-parent = APLIC_S`,
   four `interrupts = <source 1>` entries for sources `0x24..=0x27`, `msi-parent` S IMSIC,
   phandle after the APLIC nodes) only when configured, and adds
   `iommu-map = <0 phandle 0 0x10000>` to the `/soc/pci@` node. `machine::fdt` discovers
   the node before generic device lowering, validates the cells/reg/IRQ shape, the
   APLIC_S parent, contiguous sources, the IMSIC `msi-parent`, and the PCIe `iommu-map`
   cross-link, and rejects duplicate or half-configured IOMMU topologies. Frozen DTBs
   emit neither node nor map and round-trip with `iommu = None`.
8. **Checkpointing and fail-closed restore.** Board identity appends tag 4 followed by
   little-endian `base u64`, `size u64`, and `irq_base u32` only when `board.iommu` is
   set. The devices section appends a version-1 IOMMU payload after PCIe containing the
   `0x300`-byte register file, latched queue masks/addresses, and pending wired-pulse
   vectors; restore validates tag/version, the constant `CAP`/`FCTL` bytes, DDTP mode
   and transition-consistent fields, queue-log bounds and alignment, pulse bounds, and
   trailing bytes. `PcieHost` keeps version-1 state for boards without the DMA endpoint;
   IOMMU boards append endpoint state (command/BAR words, DMA registers, armed flag,
   pending request) and fail closed on a version/board mismatch. Frozen board identities
   and checkpoint bytes stay unchanged.
9. **Evidence and oracle scope.** Unit tests cover capabilities, masks, DDTP transitions,
   queue enable/disable/overflow, register-reset behavior, Sv39 walk/faults, context
   validation/DTF filtering, TR debug, IRQ pulses, DMA endpoint state, and state tamper;
   the machine test drives the opt-in board through the bus (DDTP/CQ/FQ/PQ setup, translated
   DMA success, BARE bypass, unmapped fault record, TR debug, and device-section delta
   against the frozen PCIe board), while unit machine tests cover board validation, DTB
   node shape, FDT round-trip/half topology rejection, and board-identity tag 4; CLI tests
   cover opt-in selection without changing AIA defaults. A hermetic guest runs the same
   program on simIR `virt-aia-pcie-iommu` and QEMU 11.1.3
   `-M virt,aia=aplic-imsic,iommu-sys=on` with the narrowed globals and
   `-device iommu-testdev,addr=2.0`: reset registers, queue setup, CAP subset fields,
   `FCTL.WSI` write, ICVEC clamp, DDTP transitions, positive DMA and TR translation,
   fault-queue records for disabled/invalid-context/unmapped/read-only/blocked cases,
   command queue invalidation/fence/illegal command, fault-queue overflow, and `IPSR`
   management. A simIR-only guest checks the full exact `CAP` and excluded-bit zeroing,
   and traps on `virt-aia-pcie`; the shared guest also verifies mid-run checkpoint save
   and resume on the opt-in board.
10. **Recorded exclusions.** PASID/PDT/SVA, ATS/PRI/page requests, MSI remapping/MRIF,
    HPM counters, G-stage/nested translation, 64 KiB NAPOT, PBMT, hardware A/D updates,
    Sv48/Sv57, non-RAM table/queue targets, MSI-based IOMMU notification, and Linux
    driver integration are outside this issue. QEMU oracle deltas (CAP superset bits,
    `IGS = BOTH` vs `WSI`, QEMU's hardcoded `DMA_DISABLED` in `TR_RESPONSE` after context
    fetch failure, and the absent MSI table) are recorded rather than emulated. ACS/AER/
    PCIe 6.0 and Server Platform compliance claims stay with PLAT-02 follow-ups.

## Alternatives

- **Implement QEMU's full capability set (ATS, MSI remap, G-stage, PASID, HPM):** rejected
  for this slice; each is a separate large surface (nested walks, MSI page tables and
  MRIF, process directories, counters) and would make a minimal host-bridge claim
  unverifiable.
- **Use `riscv-iommu-pci` as the opt-in shape:** rejected; a PCI-class IOMMU changes the
  GPEX ECAM device map and PLAT-09 endpoint enumeration, while the platform device
  matches QEMU's `iommu-sys=on` DTB shape and keeps PCIe config/maps frozen.
- **Attach the DMA engine to the existing `00:01.0` endpoint:** rejected; PLAT-09 pins the
  `pci-testdev` config/json and checkpoint bytes, so the DMA endpoint is a distinct
  device only present on the IOMMU board.
- **Cache translations like QEMU:** rejected; with HPM excluded an internal cache is not
  observable except through stale-entry behavior, and walking on every request keeps
  invalidation commands simple and deterministic.
- **Let translated DMA target devices or MMIO:** rejected; the minimal path targets board
  RAM and fails closed elsewhere, avoiding device re-entrancy from DMA completions.

## Consequences

- Users select `--board virt-aia-pcie-iommu` with `--profile aia`; default boards, DTBs,
  profiles, and workload pins are unchanged. `PLAT-02` IOM rows move from a blanket gap to
  covered subset/partial dispositions with the exclusions above.
- The IOMMU contracts (base DC format, Sv39-only translation, WSI-only notification,
  fault-cause encodings, checkpoint layout) are pinned by tests and the closure record;
  extending toward PASID/ATS/G-stage/MSI remap or a Linux IOMMU gate opens a new
  issue/ADR on top of this contract rather than changing the existing boards.
- Documents updated: this ADR, [ISSUES.md](../ISSUES.md), [TODO.md](../../TODO.md),
  [ISA.md](../ISA.md), [board-machine.md](../dev/board-machine.md),
  [cli-config-testing.md](../dev/cli-config-testing.md), [README.md](../../README.md),
  [docs/README.md](../README.md), the PLAT-02 assessment, ADR index, and the operation
  log.
