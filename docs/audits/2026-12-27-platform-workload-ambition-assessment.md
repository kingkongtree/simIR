# Platform workload ambition assessment (2026-12-27)

Scope: exploratory ambition assessment for new platform-direction target workloads —
AOSP Android, OpenHarmony, QNX 8, Zephyr RTOS — plus the adjacent directions the RISC-V
community and vendors are pursuing. This is an append-only assessment record; it makes no
release claim and adds no gate. Every open item it recommends is registered in
[ISSUES.md](../ISSUES.md) as `PLAT-03` through `PLAT-07` and mirrored in
[TODO.md](../../TODO.md).

## 1. Baseline and evidence rules

- Current platform baseline: the `virt` board family (ACLINT, PLIC, AIA IMSIC/APLIC,
  UART8250, RTC, fw_cfg, virtio-mmio, virtio-blk), runtime profiles (`sstc`, `svadu`,
  `aia`, `hypervisor`, `hypervisor-aia`, `rvv`, `rvv-fp`), deterministic SMP,
  checkpoints and GDB, and the unified Linux 7.x + OpenSBI v1.9 marker gate against the
  frozen QEMU 11.1.3 oracle. PCIe, pflash, virtio-net, and virtio-fs are not modeled;
  there is no display/GPU device model, no ACPI/UEFI boot path, and CMO, IOMMU and
  security extensions are out of release (see [ISA.md §6](../ISA.md#6-not-included-in-this-release-and-known-limitations)).
- Asset rule ([ADR 0010](../adr/0010-dependency-tiers-dialect-first.md)): third-party
  images and root filesystems stay env-located external assets and are never committed;
  proprietary images (for example QNX) are never fetched, bundled, or used in CI.
- Golden rule: a target that maps to a QEMU machine can use the frozen oracle; a vendor
  SoC or board that has no QEMU model cannot claim golden parity and needs either external
  board evidence or a recorded limitation.

Ambition ladder used below (each rung needs its own evidence row; a higher rung never
inherits lower claims):

| Level | Meaning |
|---|---|
| A0 | Watch only: documented signal and trigger; no gate. |
| A1 | Marker gate: one image boots to a single console or marker string. |
| A2 | RTOS gate: kernel boot, deterministic SMP, and one driver or subsystem path. |
| A3 | Rich-OS gate: Linux-class image boots to a userland service or shell with storage and networking. |
| A4 | Ecosystem target: application stack, graphics/audio/security, conformance-style workloads. |

## 2. Ecosystem signals (retrieved 2026-12-27)

| Target | Current state | License and asset posture |
|---|---|---|
| Zephyr RTOS | Upstream RISC-V support covers PMP, MMU, user mode, several ISA extensions, semihosting, and SMP on QEMU virtualized and hardware boards (BeagleV-Fire, PolarFire SoC Icicle). | Apache-2.0; source-buildable; QEMU riscv32/riscv64 boards upstream. |
| OpenHarmony | RISC-V port since release 3.2; 70+ third-party libraries and 130+ subsystem components across 8 major releases; MCU-class to multi-core application-class boards; OpenHarmony 6.0 listed for Milk-V Jupiter2 (RVA23) and vendor boards. | Apache-2.0 source; heavy build; separate lightweight (LiteOS-M) and Linux-based standard-system shapes. |
| AOSP Android | Android 17 v1.0 developer build on RVA23 hardware (SpacemiT K3 Pico-ITX, Alibaba T-Head A210 EVB), android-mainline 7.1 kernel, U-Boot + OpenSBI boot, RISE RP024 with BayLibre; earlier SpacemiT K1 port. Explicitly developer-only, not production or certified. | AOSP is open source; vendor board images are external assets; Android targets the RVA23 profile. |
| QNX 8 | QNX SDP 8.0.x release notes list x86_64 and AArch64 target hardware only; no official RISC-V BSP. Community QNX-inspired projects (QRV, QSOE) run on RISC-V but are not QNX products. | Proprietary; licensed evaluation images cannot be bundled or downloaded by CI. |
| Community and vendor directions | RVA23 is the 2026 alignment line for Linux, Android, and distributions (Ubuntu 26.04 on K3, Bianbu, Fedora, openSUSE, OpenKylin, Deepin); RISC-V Server Platform v1.0 ratified in 2026 with UEFI and ACPI; Xen RISC-V active (SSTC timing, device-tree domain building; not production); FreeBSD riscv64 is Tier 2; vendor silicon includes SpacemiT K1/K3/V100, Alibaba A210, Milk-V Jupiter2 (RVA23, RVV, hypervisor 1.0, AIA, IOMMU), Sophgo SG2042, SiFive P550 class, Microchip PolarFire SoC, BeagleV-Fire, Espressif RISC-V MCUs, and Infineon automotive MCU plans. | Mixed open-source and proprietary; board/SoC targets have no QEMU model. |

## 3. Ambition matrix and provisional scoring

Scoring reuses the TODO formula: `Score = 0.45 × P + 0.30 × (6 − R) + 0.25 × (6 − E)`,
where `P` is strategic priority (P0=5 … P3=2), `R` is asset/legal/evidence risk, and `E`
is effort (1 best, 5 highest). Scores are planning estimates, not commitments.

| Candidate | Issue | Ambition | Main gap set | P | R | E | Score | Verdict |
|---|---|---|---|---:|---:|---:|---:|---|
| Zephyr RTOS | PLAT-03 | A2 (stretch shell/sample paths) | board memory map/DTB, env-located image build, SMP/driver gate wiring | 3 | 2 | 2 | 3.55 | First RTOS target |
| Community/vendor watchlist | PLAT-07 | A0–A1 watch | no shared evidence policy for vendor boards; profile gaps | 2 | 3 | 2 | 2.80 | Continuous watch |
| OpenHarmony | PLAT-04 | A2 lightweight → A3 standard system | HDF/device matrix, large rootfs, QEMU virt vs vendor-board evidence | 3 | 4 | 4 | 2.45 | Second wave |
| AOSP Android | PLAT-05 | A4 long horizon | RVA23 profile gaps, boot chain, graphics/net/input devices, no QEMU golden model | 3 | 5 | 5 | 1.90 | Long-horizon study |
| QNX 8 | PLAT-06 | A0 watch | no official RISC-V BSP; proprietary licensed images | 2 | 5 | 4 | 1.70 | Hold until vendor BSP |

## 4. Per-target gap and route

### 4.1 Zephyr RTOS (PLAT-03)

- Ambition: A2 gate on the `virt` board — kernel boot, deterministic SMP, shell and one
  sample/driver path; marker and console evidence.
- Reuses: `virt` devices (ACLINT timer, PLIC, UART8250, AIA), PMP/MMU, SMP machine, the
  OpenSBI path where the board uses SBI services, and the Linux gate harness patterns.
- Gaps: board memory-map/DTB agreement with simIR's `virt` layout; env-located Zephyr
  image build pin; optional semihosting; no new ISA claim until the build flags are
  recorded against existing profiles.
- Route: P1 env-located asset pin and build note → P2 marker gate → P3 SMP plus shell or
  sample gate → P4 evidence row or recorded limitation.
- Trigger: an RTOS or embedded consumer, or R2 workload headroom after the Linux
  backlog. Recommended first non-Linux target: smallest gap on a QEMU-verifiable board.

### 4.2 OpenHarmony (PLAT-04)

- Ambition: evaluate both shapes separately — lightweight MCU-class entry (A2-like marker
  or RTOS gate) first, Linux-based standard system (A3 rich-OS gate) second.
- Reuses: the Linux 7.x + OpenSBI boot chain and virtio storage/network models for the
  standard-system route; the device registry for the lightweight route.
- Gaps: hardware-driver framework (HDF) and device matrix; a large env-located rootfs;
  OpenHarmony RISC-V support is demonstrated on vendor boards (Milk-V Jupiter2,
  SpacemiT K1/K3 class) rather than QEMU virt; no golden model for those boards.
- Route: P1 asset and build assessment → P2 lightweight marker gate or recorded
  exclusion → P3 standard-system boot gate on an env-located rootfs → P4 evidence and
  limitations. Dependency: PLAT-01 device presets; standard-system route also waits on
  full distro-rootfs evidence (COV-12).
- Trigger: a concrete device/consumer target plus a pinned image or build recipe.

### 4.3 AOSP Android (PLAT-05)

- Ambition: A4 long-horizon target — marker-class headless boot study first, shell and
  services later, conformance or certified claims explicitly out of scope.
- Reuses: `rvv`/`rvv-fp` profiles, SMP, checkpoints, and the 5-level page-table support;
  the boot chain model follows U-Boot + OpenSBI + android-mainline image placement.
- Gaps: RVA23 profile completeness (mandatory profile extensions beyond the current
  release contract, tracked by ISA-01, ISA-03, ISA-04, ISA-05); PCIe, virtio-net,
  virtio-gpu/input, and display-class devices are absent or excluded; no QEMU 11.1.3
  model for the RVA23 vendor boards, so only simIR marker evidence with recorded
  limitations or external board evidence is possible; large external images.
- Route: P1 profile and device gap matrix → P2 boot-chain inventory and image placement
  → P3 marker or shell gate, or a recorded exclusion. Dependency: ISA-05 profile
  refresh, PLAT-01 device presets, COV-12 distro-rootfs evidence.
- Trigger: RVA23 profile and device routes land, an A3 rich-OS gate exists, and a
  concrete consumer supplies an env-located image.

### 4.4 QNX 8 (PLAT-06)

- Ambition: A0 watch only. QNX SDP 8.0.x release notes name x86_64 and AArch64 target
  hardware only; there is no official RISC-V BSP and no redistributable evaluation image.
- Signal: community QNX-inspired systems on RISC-V (QRV, QSOE) show microkernel/POSIX
  RTOS demand, but they are not QNX products and do not imply vendor support.
- Route: P1 vendor BSP and license check → P2 licensed evaluation scope → P3 marker gate
  or recorded exclusion. No download, bundling, or CI fetch of proprietary images.
- Trigger: an official QNX SDP RISC-V BSP plus a properly licensed evaluation image
  supplied by the owner.

### 4.5 Community and vendor watchlist (PLAT-07)

| Direction | Signal | Mapping | Action |
|---|---|---|---|
| RVA23 distribution class | Ubuntu 26.04 on K3, Bianbu, Fedora, openSUSE, OpenKylin, Deepin, OpenHarmony 6.0 on Jupiter2 | ISA-05, Linux workload gates, COV-12 | Keep profile deltas linked; open a rootfs gate only on a consumer trigger |
| Server Platform v1.0 and UEFI/ACPI | Ratified 2026 with UEFI and ACPI | PLAT-02 | Gap matrix only; no board preset without golden evidence |
| FreeBSD, Xen, OP-TEE | FreeBSD riscv64 is Tier 2; Xen RISC-V is active but not production | Watch entry | Open only with a concrete consumer and pinned target |
| RTOS family (FreeRTOS, NuttX, RT-Thread) | Broad RISC-V support across vendors | PLAT-03 pattern | One RTOS gate first; do not duplicate a gate per RTOS |
| Vendor silicon and verticals | SpacemiT K1/K3/V100, Alibaba A210, Milk-V Jupiter2, Sophgo SG2042, SiFive P550 class, PolarFire SoC, BeagleV-Fire, Espressif MCUs, Infineon automotive MCU plans | Watch entry | No QEMU model: external board evidence or recorded limitation only |
| Vector and AI libraries | RISE vector-library work (OpenCV, PyTorch) | COV-01, COV-10 | Track under workload coverage, not as a platform issue |

Trigger for this issue: a concrete consumer, a legal asset path, and a golden or
recorded-limitation evidence route; then spin off a dedicated issue.

## 5. Ranked recommendation

1. `PLAT-03` Zephyr RTOS — open first when the platform lane unblocks; the only candidate
   that is QEMU-verifiable, Apache-2.0, and small-gap today.
2. `PLAT-07` watchlist — keep current at every R2 review; absorb RVA23 and vendor
   signals without opening gates.
3. `PLAT-04` OpenHarmony — second wave; lightweight shape first, standard system after
   device presets and a distro-rootfs route exist.
4. `PLAT-05` AOSP Android — long-horizon ambition; starts only after RVA23 profile and
   device prerequisites, then marker/shell only.
5. `PLAT-06` QNX 8 — hold; revisit only on an official RISC-V BSP with a licensed image.

Evidence posture for all five: no bundled third-party assets, no proprietary downloads,
no release or conformance claim beyond a recorded gate. The assessment deliberately
keeps vendor-board targets watch-only until a non-QEMU evidence policy is accepted.

## 6. Sources

- RISE: Android 17 available on RVA23 with RISE — https://riseproject.dev/2026/10/20/android-17-available-on-rva23-with-rise/
- BayLibre: Android 17 comes to RISC-V — https://baylibre.com/blog/android-17-comes-to-risc-v/
- Zephyr: RISC-V support status — https://docs.zephyrproject.org/latest/hardware/arch/risc-v.html
- QNX SDP 8.0.4 release notes (target hardware) — https://myqnx.com/developers/docs/relnotes8.0/com.qnx.doc.release_notes/topic/8.0.4_prod_release_notes/8.0.4_rn.html
- QNX-inspired RISC-V systems: QSOE — https://qsoe.net/ ; QRV summary — https://nowletus.com/news/qrv-operating-system-qnx-on-risc-v-now2078.html
- OpenHarmony and RISC-V: OpenAtom Foundation — https://openatom.org/journalism/detail/IOnDPO9Uc2ML ; Milk-V Jupiter2 — https://milkv.io/jupiter2
- RISC-V state of the union 2026 (servers, RVA23) — https://riscv-europe.org/summit/2026/media/proceedings/2026-06-10-RISC-V-Summit-Europe-09h00-ASANOVI%c4%86-slides.pdf
- Xen 4.22 release (RISC-V progress) — https://xenproject.org/blog/xen-4-22-release/
- FreeBSD platforms (riscv64 Tier 2) — https://www.freebsd.org/platforms/

## 7. Tracking

Open items are registered as `PLAT-03` through `PLAT-07` in
[ISSUES.md](../ISSUES.md#plat-03), mirrored in [TODO.md](../../TODO.md), and summarized
as a release limitation in [ISA.md §6](../ISA.md#6-not-included-in-this-release-and-known-limitations).
This record adds no code, assets, or gates; re-evaluation follows the
[ISSUES.md maintenance rule](../ISSUES.md#maintenance-rule).
