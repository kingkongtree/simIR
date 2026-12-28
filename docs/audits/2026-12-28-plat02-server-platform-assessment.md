# PLAT-02 RISC-V Server Platform v1.0 assessment (2026-12-28)

Scope: closes `PLAT-02` from the [decision triage](2026-12-28-decision-todo-triage.md) under
[ADR 0050](../adr/0050-server-platform-v1-assessment-and-exclusion.md). The result is a
published rule-by-rule gap matrix and a recorded exclusion: **this release does not claim
RISC-V Server Platform Specification v1.0 (ratified 2026-05) compliance and adds no server
board preset, profile alias, DTB, workload, or coverage row.** Basis: Server Platform v1.0
requirements (docs.riscv.org/reference/server-platform/v1.0/) and the Server SoC v1.0
requirements it normatively references (docs.riscv.org/reference/server-soc/v1.0/). Status:
**Covered** = existing evidence, **Partial** = some rules covered with named gap, **Gap** =
absent, **N/A** = optional controller/conditional behavior not implemented and not claimed.

Current baseline: QEMU `virt` parity board (`virt`, `virt-256m`, `virt-1g`, `virt-full`,
`virt-aia*`, `virt-hypervisor-aia*`, opt-in `virt-aia-pcie*` and `virt-aia-pcie-iommu`), OpenSBI v1.9 `fw_dynamic` + Linux 7.3 direct boot,
ACLINT/PLIC or M/S APLIC + M/S IMSIC, 8250 UART, Goldfish RTC, optional virtio-mmio,
checkpoint/dump/observer, and opt-in profiles (`base`, `sstc`, `svadu`, `aia`,
`hypervisor`, `hypervisor-aia`, `rvv`, `rvv-fp`, `crypto`, `unpriv`, `sv`, `cmo`, `debug`).

## Hardware rules — RISC-V harts (RVA)

| Rule | Requirement | Status | Evidence / gap |
|---|---|---|---|
| RVA_010 | RVA23S64 ISA profile | Partial | Pieces exist as separate opt-in profiles (`base`, `sstc`, `svadu`, `aia`, `hypervisor*`, `rvv*`, `crypto`, `unpriv`, `sv`, `cmo`, `debug`); no single RVA23S64 profile and mandatory pieces (see the [ISA-11 audit](2026-12-28-isa11-rva23s64-composition-audit.md)) are absent |
| RVA_020 | Sv48, Sdtrig, Sdext, Zkr, Ssccfg, Ssstrict, Ssaia | Partial | Sv48 covered by Sv39/Sv48/Sv57 MMU tests; Ssaia covered by `aia`/`hypervisor-aia` (IMSIC/APLIC); Sdtrig/Sdext subset covered by the opt-in `debug` profile (ADR 0052; 8 triggers, action=0, filters, `dcsr.step` DM seam); Zkr, Ssccfg, Ssstrict are gaps |
| RVA_030 | Svadu | Covered | `svadu` profile and A/D hardware-update tests (opt-in, not default) |
| RVA_040 | Ssctr (SHOULD; CTR depth 32 if present) | Gap | No CTR/Ssctr model |
| RVA_050 | Same ISA/extensions/choices across SEE harts | Covered | Homogeneous SMP boards (`SmpMachine` shares one board profile; no heterogeneous harts) |
| RVA_060 | Zihpm ≥ 6 hardware performance counters + Zicntr | Partial | `aia`/`sstc` profiles include Zicntr/Zihpm CSR windows, but HPM is a storage model without six hardware event counters |

## Hardware rules — hart SEE / SoC / peripherals

| Rule | Requirement | Status | Evidence / gap |
|---|---|---|---|
| SEE_010 | Single step via `dcsr` step bit | Covered | Opt-in `debug` profile implements `dcsr`/`dpc`/`dscratch0-1`, `dcsr.step` single-step with Debug Mode re-entry cause 4, and EBREAK entry cause 1 behind a Debug Module seam (ADR 0052; [ISA-10 closure](2026-12-28-isa10-sdtrig-sdext-closure.md)); no external Debug Module/transport, GDB RSP frontend stays separate |
| SEE_020 | ≥4 instruction + ≥4 load/store triggers, icount/interrupt/exception triggers, filters | Covered | Opt-in `debug` profile has 8 triggers (each supports mcontrol6 execute/load/store, icount, itrigger, etrigger), privilege and mcontext/scontext filters, action=0 breakpoint exceptions, MIE-gated M-mode staleness, and QEMU 11.1.3 shared mcontrol6 marker parity (ADR 0052); action!=0, chain, tcontrol, NMI, VS/VU/H filters are recorded exclusions |
| HSOC_010 | Comply with Server SoC v1.0 | Gap | Server SoC matrix below; no compliance claim |
| HSOC_020 | Assignable peripherals exposed as PCIe/RCiEP | Partial | Opt-in `virt-aia-pcie`/`-1g` boards expose a GPEX-equivalent host bridge (`00:00.0` `1b36:0008`) and one PCIe endpoint (`00:01.0` `1b36:0005` with MSI/MSI-X) behind DTB `/soc/pci@30000000` (ADR 0053, [PLAT-09 closure](2026-12-28-plat09-pcie-subsystem.md)); UART/RTC/IMSIC/APLIC/fw_cfg/virtio-mmio stay MMIO, and no RCiEP/SID, broad assignable device set, or PCIe ACPI taxonomy is claimed |
| HPER_010 | Fully 16550- or pl011-compatible UART | Partial | 8250-compatible UART model used by Linux/Zephyr; full 16550/pl011 certification is not claimed |
| HPER_020 | Wired-interrupt UART with flow control and 115200 baud | Partial | Wired interrupt through PLIC or APLIC is covered; flow-control and baud modeling are absent |
| HPER_030/040 | USB XHCI 1.2+ (if implemented) | N/A | No USB controller |
| HPER_050/060 | SATA AHCI 1.3.1+ (if implemented) | N/A | No SATA controller |
| HPER_070 | Battery-backed Server Platform RTC | Gap | Goldfish RTC MMIO device exists for virt parity; no battery-backed platform RTC |
| HPER_080 | OS RTC via EFI_GET_TIME/SET_TIME | Gap | No UEFI firmware |
| HPER_090 | TPM 2.0 | Gap | No TPM model |

## Firmware rules (FIRM)

| Rule | Requirement | Status | Evidence / gap |
|---|---|---|---|
| FIRM_010 | BRS-I recipe (UEFI/ACPI OS-A platform) | Gap | OpenSBI `fw_dynamic` + direct kernel/initrd/DTB boot; no UEFI/ACPI firmware |
| FIRM_020 | SBI v3.0 DBTR debug triggers | Gap | Hart Sdtrig/Sdext subset now exists in the opt-in `debug` profile (ADR 0052), but OpenSBI 1.9 provides SBI services only with no SBI v3.0 DBTR/trigger service; the firmware DBTR prerequisite remains separate |
| FIRM_030 | SBI v3.0 SSE if RAS is supported | N/A | Conditional: no RAS service is claimed; SSE not modeled |
| FIRM_040–050 | UEFI configuration/HII infrastructure and disk boot | Gap | No UEFI; boot is fixed firmware+kernel+initrd |
| FIRM_060–080 | UEFI TFTP/network boot, image validation, network apps | Gap | No UEFI/network stack |
| FIRM_090–110 | Option ROMs (RVA20+/x64) and HTTP/HTTPS boot | Gap | No UEFI option-ROM/network path |
| FIRM_120–130 | Boot####/Driver#### variables and ResetSystem notifications | Gap | No UEFI variable/event runtime |
| FIRM_140 | IOMMU described by RIMT ACPI table | Gap | No ACPI/RIMT and no IOMMU |
| FIRM_150–170 | FCFI runtime-services support/signaling/landing pads | N/A | No FCFI or UEFI runtime services |

## Security rules (SEC)

| Rule | Requirement | Status | Evidence / gap |
|---|---|---|---|
| SEC_010–030 | Hardware Root of Trust with security lifecycle and secure identity | Gap | No RoT subsystem/model |
| SEC_040–060 | UEFI Secure Boot, driver signing, physically managed key stores | Gap | No UEFI Secure Boot/runtime; physical/OOB management out of scope |
| SEC_070 | Tamper-resistant UEFI authenticated variables | Gap | No UEFI variables |
| SEC_080–100 | In-band firmware update with signed and validated payloads | Gap | No firmware update path |
| SEC_110 | No bypass of secure boot/authentication | Gap | Follows from the absent secure-boot chain |

## Server SoC v1.0 categories (HSOC_010 decomposition)

| Category | Rules | Status | Evidence / gap |
|---|---|---|---|
| Clocks/timers | CTI_010 (1 ns units, ≥100 MHz update), CTI_020 (always-on `time`) | Partial | ACLINT MTIME exists with a 10 MHz timebase (100 ns per tick) and deterministic simulation time; not 1 ns units or ≥100 MHz; no low-power/idle-state persistence model |
| Interrupt controllers | IIC_010 AIA, IIC_020 MSI external interrupts, IIC_030 S-mode IMSIC file, IIC_040 ≥5 VS files, IIC_050 S ≥255 IDs, IIC_060 VS ≥63 IDs, IIC_070 IMSIC PMAs, IIC_080 APLIC S domain/MSI/`genmsi` | Partial | AIA profiles cover IIC_010/030/050/060 and APLIC S-domain MSI/`genmsi` (IIC_080); PLIC boards still use wire interrupts (IIC_020 only on AIA boards); the opt-in `virt-hypervisor-aia-geilen7`/`-1g` boards cover IIC_040 at GEILEN=7 (`PLAT-08` closure), default boards keep GEILEN=1; IMSIC memory attributes are device-typed but full I/O-ordering PMA semantics are not modeled |
| IOMMU | IOM_010–320 | Partial | Opt-in `virt-aia-pcie-iommu` exposes the QEMU-compatible platform `riscv,iommu` (`0x0301_0000`/`0x1000`, DTB node + PCIe `iommu-map`, APLIC_S wires 36..=39) and `iommu-testdev` `00:02.0` DMA endpoint with untagged Sv39 translation, OFF/BARE/1LVL/2LVL/3LVL DDTP, 32-byte base DC, CQ/FQ/PQ control, fault records, TR debug, and QEMU 11.1.3 `iommu-sys=on` guest parity (ADR 0054, [PLAT-10 closure](2026-12-28-plat10-riscv-iommu.md)); PASID/PDT/SVA, ATS/PRI, MSI remapping/MRIF, HPM, G-stage/nested, NAPOT/PBMT, hardware A/D, Sv48/Sv57, MSI notification, and Linux driver integration remain gaps |
| PCIe subsystem | ECAM (ECM_010–110), MMIO/BAR (MMS_010–080), ACS, address/ID routing (ADR_/IDR_), MSI/MSI-X, integrated devices (SID_), AER | Partial | ECM_010–110 ECAM config enumeration (root bridge + one endpoint, absent-function all-ones), MMS_010–080 32-bit BAR MMIO/PIO apertures, and MSI/MSI-X delivery to M/S IMSIC are covered by the opt-in `virt-aia-pcie`/`-1g` boards with QEMU 11.1.3 GPEX/pci-testdev and Linux 7.3 enumeration evidence (ADR 0053, [PLAT-09 closure](2026-12-28-plat09-pcie-subsystem.md)); ACS, AER, ATS/PASID, address/ID routing beyond bus 0, SID_/RCiEP, 64-bit MSI, and PCIe 6.0 details remain gaps |
| RAS | RAS_010–080 | Gap | Poison handling, RERI error records, counters not modeled |
| QoS | QOS_010–100 | Gap | No CBQRI/srmcfg capacity or bandwidth controls |
| Manageability | MNG_010–030 and Redfish/PLDM/MCTP/BMC guidance | Gap | No BMC/management transport |
| Performance monitoring | SPM_010–060 and IOM HPM | Gap | No cache/memory/PCIe HPM; hart Zihpm is a storage model only |
| Server SoC security | SEC_010–050 (RoT, PCIe IDE, DRAM encryption, TPM interface) | Gap | No RoT/TPM/IDE/memory encryption |

## Selected deltas and recorded exclusion

- **Selected deltas adopted now:** none. Every candidate requires an oracle and
  prerequisite not present:
  1. Single RVA23S64 profile plus missing mandatory extensions and Ssccfg/Ssstrict/
     Sdtrig/Sdext/Zkr (needs an ISA profile ADR, LLVM/QEMU pins, guest matrix update).
  2. Server SoC baseline: 100 MHz/1 ns timebase (`CTI_010`), GEILEN ≥ 5 (`IIC_040`),
     PCIe ECAM/MMIO/MSI (minimal subset covered by ADR 0053), and RISC-V IOMMU (minimal
     subset covered by ADR 0054 / [PLAT-10 closure](2026-12-28-plat10-riscv-iommu.md);
     ACS/AER/ATS/PASID and IOMMU extensions remain outside scope).
  3. Firmware/security: BRS-I UEFI/ACPI, SBI v3 DBTR/SSE, signed firmware update,
     Secure Boot/authenticated variables, RoT/TPM 2.0 (external assets, none pinned).
- **Recorded exclusion:** no `virt-server`/RVA23 server board preset, profile alias, DTB
  change, workload, or coverage feature this release. Frozen boards/DTB bytes, checkpoint
  identities, coverage cells (141/139/152 over 14 workloads × 27 features), and workload
  pins are unchanged. A future preset requires its own issue, pinned asset, and golden
  evidence; server direction signals stay on `PLAT-07`.
- **Dependencies updated:** `PLAT-07` watchlist records `PLAT-02 (assessed)`. No
  code/test/dump changes were needed; this is a planning
  and assessment closure.
- **Follow-up owner decision (2026-12-28):** the oracle-backed server-gap candidates are
  registered Open as `PLAT-08` (AIA GEILEN>=5 board variant; closed by the
  [GEILEN=7 board closure record](2026-12-28-plat08-geilen7-board.md)), `PLAT-09` (PCIe
  ECAM/MMIO/MSI minimal subsystem, closed by the
  [PCIe closure record](2026-12-28-plat09-pcie-subsystem.md)), `PLAT-10` (RISC-V IOMMU
  minimal subset split from `ISA-02`, closed by the
  [IOMMU closure record](2026-12-28-plat10-riscv-iommu.md) with IOM_010–320 at Partial),
  `ISA-10` (Sdtrig/Sdext minimal subset, closed), and
  `ISA-11` (RVA23S64 composition audit, closed); this assessment remains the `PLAT-02`
  exclusion record and its remaining gap rows stay valid until those issues produce golden
  evidence.

## Validation

- `scripts/check-docs.sh` passes after updating ADR 0050, this closure record,
  `docs/adr/README.md`, `docs/README.md`, `docs/dev/board-machine.md`,
  `docs/dev/cli-config-testing.md`, `docs/ISSUES.md`, `TODO.md`, and the operation log.
- `scripts/check.sh` passes unchanged (672 unit / 65 integration / 18 ignored tests, KB eval
  150/150); no source or asset changes were made.

## Limits

- Assessment is against the published Server Platform v1.0 and Server SoC v1.0 rule text;
  it is not a certification test suite and does not replace future compliance testing.
- Only the current QEMU `virt`-parity platform and opt-in profiles were assessed; vendor
  SoCs and external firmware projects (EDK II, U-Boot, OpenSBI extensions, TPM/RoT stacks)
  were not evaluated as assets.
- The gap matrix statuses reflect repository evidence at this commit; any future device,
  profile, firmware, or oracle addition must revisit the affected rows before claiming a
  server preset.
