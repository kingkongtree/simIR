# R2 deferred re-evaluation after the Zephyr gate (2026-12-28)

Scope: re-check the 17 R2 Deferred issues after `PLAT-03` closed
([Zephyr gate closure](2026-12-28-plat03-zephyr-gate.md)) and refresh [ISSUES.md](../ISSUES.md)
and [TODO.md](../../TODO.md). This record is append-only; the live register and plan remain
the source of truth.

## Basis and method

- Inspected inputs: Zephyr v4.4.3 checkout and SDK 1.0.1 assets used by the new gate;
  staged Linux 7.3 assets and the staged Linux 7.4 tarball; frozen QEMU 11.1.3 oracle and
  staged QEMU 11.2.0 reference tarball; LLVM 21.1.8 tooling; the gate's DTB/profile/QEMU
  constraints.
- Each Deferred row was checked against its trigger, dependency, and current asset or
  consumer availability. A trigger is met only by a concrete, current requirement or
  pinned asset; no row is closed or retired in this review.

## Decisions

- **PLAT-01 promoted to Open (R2).** The Zephyr gate supplied a concrete board requirement:
  the upstream `qemu_riscv64` image links 256 MiB RAM with stacks at `0x8fff_xxxx`, while
  the default 128 MiB `virt` preset faults and the gate must use the 1 GiB `virt-1g`
  preset against a QEMU `-m 256` oracle. The first concrete preset is a 256 MiB `virt`
  board with the same device map, letting the gate match `-m 256` exactly. Effort is
  narrowed from 3 to 2 (one preset plus gate switch/evidence); score is 2.80. Other
  devices and presets stay demand-driven.
- **COV-13 remains Deferred but is the next ready candidate.** The initrd/file plumbing
  and frozen pins already exist; only a pinned real-data dataset digest is missing. It can
  start as soon as a public-domain dataset is selected and pinned; no dataset is staged
  today.
- **PLAT-07 watchlist update only.** The RTOS row now maps to the covered Zephyr gate
  (`PLAT-03` closed); other RTOS entries stay watch-only and no direction met its
  spin-off trigger. The watchlist stays Deferred.
- **Other 15 rows stay Deferred with unchanged triggers.** Zephyr is an M-mode bare RTOS
  using only rv64imafdc + Zicsr/Zifencei, PMP, PLIC, ACLINT, UART, and timer paths, so it
  creates no new ISA breadth, CMO, security, KVM guest-OS, distro-rootfs, vendor-BSP, or
  dataset consumer.

## Per-issue re-evaluation (17 Deferred items before review)

| Issue | Trigger check after PLAT-03 | Verdict | Field changes |
|---|---|---|---|
| COV-12 | no consumer/distro-rootfs image; Zephyr shell is not a Linux rootfs | Deferred | none |
| COV-13 | no pinned real dataset; file-backed plumbing exists | Deferred | note candidate readiness |
| ISA-01 | Zephyr uses no CMO extension; no CMO consumer | Deferred | none |
| ISA-02 | no threat model/first ADR | Deferred | none |
| ISA-06 | Zephyr needs only covered rv64imafdc + Zicsr/Zifencei | Deferred | none |
| ISA-07 | no accelerator ISA contract or manual revision | Deferred | none |
| ISA-08 | Zephyr exercises covered PMP/PLIC/CLINT/UART only | Deferred | none |
| ISA-09 | LLVM 21 and staged QEMU 11.2.0 still lack Zibi; no consumer | Deferred | none |
| HOST-01 | Zephyr is M-mode bare RTOS, not a KVM guest-OS scenario | Deferred | none |
| HOST-02 | HOST-01 K1 not accepted; Linux 7.4 staged, 7.5 absent | Deferred | none |
| HOST-03 | HOST-02 deferred; preemption fix not pinned | Deferred | none |
| PLAT-01 | concrete 256 MiB `virt` preset requirement from Zephyr layout | **Open** | Status Open; Trigger met note; E 3→2; score 2.55→2.80 |
| PLAT-02 | no server-class consumer; PLAT-01 P1 not accepted | Deferred | none |
| PLAT-04 | no pinned OpenHarmony image/build recipe | Deferred | none |
| PLAT-05 | RVA23 breadth incomplete; no A3 gate/image | Deferred | none |
| PLAT-06 | no official QNX RISC-V BSP or licensed image | Deferred | none |
| PLAT-07 | watchlist re-check; RTOS row covered by Zephyr; no spin-off trigger | Deferred | Review note updated |

## Resulting plan

- **R2 rows (17):** `PLAT-01` is Open (score 2.80) as the next R2 item; 16 rows remain
  trigger-gated Deferred (`HOST-02`, `ISA-09`, `COV-13`, `PLAT-07`, `ISA-06`, `ISA-08`,
  `HOST-01`, `ISA-01`, `HOST-03`, `PLAT-04`, `PLAT-02`, `COV-12`, `ISA-07`, `PLAT-05`,
  `PLAT-06`, `ISA-02`). `PLAT-03` is covered and removed from the list.
- **Other lanes unchanged:** R3 keeps `DV-01` Open plus 7 Deferred rows; Continuous keeps
  `PROC-01`, `TOOL-02`, `PROC-02` Open plus `TOOL-01` Deferred.
- **TODO/ISSUES updates:** `PLAT-03` removed from the index/table and added to covered
  capabilities; `PLAT-01` reopened with its concrete preset trigger, effort 2, score 2.80,
  and sorted into the R2 table; prose links the closure and this record.
- **Validation:** docs gate and `scripts/check.sh` pass after the register/TODO edits; no
  profile, DTB, oracle, rootfs, or existing workload asset changed.
