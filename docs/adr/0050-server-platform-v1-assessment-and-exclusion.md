# 0050 — RISC-V Server Platform v1.0 assessment, gap matrix, and recorded exclusion

Date: 2026-12-28. Status: accepted; closes PLAT-02 with a published gap matrix and a
recorded exclusion (no server-platform board preset or profile in this release). Planning
record only: no runtime behavior, `SIMIR_*` switch, Cargo dependency, profile bit, board
preset, DTB byte, or workload pin changes. Builds on the PLAT-01 preset contract and
[ADR 0049](0049-cmo-zicbom-zicboz-zicbop-profile-and-consumer.md).

## Context

The owner approved targeting the **RISC-V Server Platform Specification v1.0** (ratified
2026-05) as the server-class reference consumer on 2026-12-28. PLAT-02 is an assessment:
publish the rule-by-rule gap set against the current `virt` board, firmware path, device
models, and opt-in ISA profiles, then adopt selected deltas with golden evidence or record
an exclusion. It explicitly forbids creating a board preset without golden evidence.

The current platform is QEMU `virt` parity: one or more harts, RAM, OpenSBI v1.9
`fw_dynamic` + Linux 7.3 direct boot, ACLINT MTIME, 8250 UART, PLIC or M/S APLIC + M/S
IMSIC (`aia` / `hypervisor-aia`), Goldfish RTC, optional virtio-mmio and accelerator
domains, checkpoint, dump/observer, and workload gates (Linux initrd/ext4, KVM host, Zephyr).
There is no PCIe root complex, IOMMU, UEFI/ACPI firmware, Sdtrig/Sdext debug module, RoT or
TPM, server management, or RAS/QoS infrastructure, and no QEMU/ATF/hardware oracle models
a Server Platform v1.0 machine. A nominal `server` preset would therefore be an
unenforceable claim, which the issue forbids.

## Decision

1. **Target accepted; compliance claim excluded.** SimIR targets Server Platform v1.0
   interfaces as a *reference consumer* for planning, and records an explicit exclusion:
   this release does not claim Server Platform v1.0 compliance and adds no
   `virt-server`/RVA23 server board preset, profile alias, DTB, or workload row. The frozen
   `virt` family and opt-in ISA profiles stay unchanged.
2. **Gap matrix published.** The full rule-by-rule gap matrix (Hardware RVA_/SEE_/HSOC_/
   HPER_, Firmware FIRM_, Security SEC_, and Server SoC CTI_/IIC_/IOM_/PCIe/RAS/QOS/MNG/
   SPM/SEC_ categories) is published in
   [docs/audits/2026-12-28-plat02-server-platform-assessment.md](../audits/2026-12-28-plat02-server-platform-assessment.md)
   with three statuses: **Covered** (existing evidence), **Partial** (some rules covered,
   with the gap named), and **Gap** (absent), plus **N/A** for optional absent controllers.
3. **What is already covered is named, not promoted.** Ssaia/AIA (S-mode IMSIC file, 255
   interrupt identities, APLIC S-domain MSI + `genmsi` for the AIA boards), Sv48/Svadu,
   Sstc, Zicbom/Zicboz/Zicbop, Zcb/Zicond/hints, vector via `rvv`/`rvv-fp`, H extension
   with guest interrupt files, homogeneous SMP harts, and 8250 UART wire interrupts are
   covered as opt-in profiles/boards; they do not compose into RVA23S64 or a Server
   Platform baseline.
4. **No selected board/profile delta is adopted now.** Every candidate delta lacks a
   golden oracle and/or prerequisite:
   - RVA23S64 single profile (including missing mandatory pieces such as Zcb/Zfh/Zfa/Zjpm
     and Ssccfg/Ssstrict/Sdtrig/Sdext/Zkr): would need an ISA profile ADR and QEMU/LLVM pins.
   - Server SoC baseline: 100 MHz 1 ns timebase (`CTI_010`), GEILEN >= 5 guest files
     (`IIC_040`), RISC-V IOMMU, PCIe ECAM/MMIO/ACS/MSI root complex, RAS/RERI, QoS/CBQRI,
     management, performance monitors; no golden model exists in QEMU 11.1.3.
   - Firmware: BRS-I UEFI/ACPI platform, SBI v3 DBTR/SSE, signed firmware update,
     UEFI Secure Boot/authenticated variables, RoT/TPM 2.0; requires external firmware and
     hardware-trust assets, outside the current OpenSBI `fw_dynamic` + direct-boot path.
   The prerequisite order is recorded in the closure audit; each future delta needs its own
   issue, asset pin, and golden evidence before a preset may be added.
5. **PLAT-02 closes as assessment + recorded exclusion.** PLAT-07 remains the watchlist for
   future server-platform signals and records `PLAT-02 (assessed)`.
   No coverage feature or workload is added because no server workload is executable under
   the current oracle set.

## Alternatives

- **Add a `server` board preset with the current virt devices:** rejected; it would claim
  compliance while lacking PCIe, IOMMU, UEFI/ACPI, RoT/TPM, 100 MHz timebase, and GEILEN
  >= 5, violating the no-preset-without-golden-evidence acceptance rule.
- **Add only a timebase knob or one PCIe stub:** rejected; partial deltas without an oracle
  change behavior without evidence and would break frozen board/DTB identity.
- **Declare compliance from opt-in profile coverage:** rejected; Ssaia/Svadu/CMO/H/RVV
  profiles cover pieces, but no RVA23S64 profile or server firmware/SoC model exists.
- **Keep PLAT-02 open indefinitely:** rejected; the assessment is complete, the exclusion is
  explicit and bounded, and future work is tracked through PLAT-07/ISA-09 triggers.

## Consequences

- PLAT-02 closes with a published gap matrix and a recorded exclusion; no new preset,
  profile, asset, or gate is added, so all frozen boards, DTB bytes, checkpoint identities,
  coverage counts, and workload pins stay unchanged.
- Server Platform v1.0 becomes an explicit documented non-goal for this release; future
  adoption is sequenced by the prerequisite list and requires an oracle before any preset.
- `docs/ISSUES.md`, `TODO.md`, `docs/dev/board-machine.md`, and the audit index point to the
  assessment record; PLAT-07 dependency wording reflects `PLAT-02 (assessed)`.
