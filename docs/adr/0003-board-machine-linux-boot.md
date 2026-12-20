# ADR 0003 — Injectable boards and tiered Linux boot tests (2026-12-19)

Status: accepted; implemented, cross-reviewed, owner-reviewed and pushed 2026-12-20 as the
**C5-BOARD** (tracked as part of C5, delivered early). Context: C3 kept the QEMU-virt
RAM/test-exit layout hardcoded in machine. The owner accepted the proposal and asked to apply
it with both bare-metal and real Linux boot tests, avoiding long/expensive boots (prefer
background tasks and a local qwen4 subagent where a boot is still needed). Owner decisions
(2026-12-20): board slice is C5-BOARD; C4 remains the original plan with C4 = Sv39+Sv48 and
C5 = Sv57; Linux boot is gated on C5-BOOT; all fast paths are tracked as host acceleration.
C4/C5 oracle profile frozen in `testkit::ORACLE_CPU` (H and QEMU-default extras off; PMP
16/2/54, priv v1.12). C5 sub-milestones: C5-BOARD (done), C5-BOOT, C5-SMP, C5-PLATFORM.
As of C5-BOARD, simIR is M-mode only and cannot boot Linux yet (C4 later delivers S/U + Sv39+Sv48 + PMP; C5-BOOT still needed).

## Decisions
1. **Board is data.** `machine::board::BoardSpec { name, ram: Vec<MemRegion>, devices:
   Vec<DeviceSpec>, default_profile }`; `DeviceSpec::TestExit { base, size }` is the only
   typed device (no `Device` trait until a second real device). Presets: `qemu-virt`
   (default; 128 MiB RAM at 0x8000_0000, TestExit 0x0010_0000), `qemu-virt-1g` (1 GiB RAM
   for Linux boot), `bare` (RAM only). Validation fails closed on empty/zero/overflow/
   overlapping RAM, unaligned/zero/overflowing/overlapping devices, and >1 TestExit. Adjacent
   RAM regions are contiguous for an access; gaps are not.
2. **Board-first machine/memory.** `Machine::new(elf, &board)` uses `board.default_profile`;
   `Machine::with_profile(elf, profile, &board)` is the explicit override for tests. Entry and
   every PT_LOAD must fit board RAM. `Memory` owns RAM/devices: outside-RAM accesses trap;
   unallocated in-RAM reads return 0 (QEMU zero-initialised RAM parity; required for BSS/
   kernel reads); TestExit reads 0, accepts one 4-byte pass/fail write at its base, rejects
   other writes/fetches (stricter than QEMU's non-base logging; parity guests use only the
   base 4-byte write); whole-range prechecks keep boundary stores precise. No QEMU-virt
   address remains in memory/exit/machine. CLI `--board` on run/timing; testkit pins QEMU
   `-m 128` and simctl `--board qemu-virt` (guest sources are linked for qemu-virt; other
   boards use dedicated harnesses).
3. **qemu-virt is a RAM+TestExit subset.** QEMU's RTC at 0x0010_1000, UART, CLINT/ACLINT,
   PLIC, fw_cfg etc. are not modeled until C5-BOOT (required there: ACLINT MSWI/MTIMER @10 MHz,
   PLIC, UART8250, Goldfish RTC, syscon/test-exit; PCIe/fw_cfg/pflash/virtio optional in
   C5-PLATFORM). Bare-metal parity covers RAM/TestExit only; the board probe uses 0x0010_2000
   (a hole on QEMU) for outside-board fault checks.
4. **Bare-metal tests.** 18 guest binaries (17 pass + 1 expected negative) on simIR+QEMU
   under the frozen oracle profile, including `tests/guest/board/qemu_virt.S`;
   Machine/memory/board/CLI UTs cover custom RAM/TestExit, bare board, zero-fill, overflow,
   adjacent regions, entry/segment fit, custom-board load, profile override, and --board
   parsing. C4 adds `tests/guest/priv/` (M-mode setup -> S/U with Sv39/Sv48 page tables, PMP,
   mapped test-exit) as part of its exit gate; as of C5-BOARD it does not exist yet (C4 later added 10 guests).
5. **Linux boot tests are tiered and cheap by design.** External assets from
   `SIM_LINUX_FW/KERNEL/INITRD` (never committed; evidence uses archived FVP OpenSBI v1.9,
   Linux 6.6.0 Image66 and TH1520 Buildroot initrd; sha256 recorded in metadata).
   - L0 default (no boot): real QEMU virt 1 GiB placement fit (fw 0x8000_0000, kernel
     0x8020_0000, initrd 0xa020_0000, DTB 0xbfe0_0000), non-overlap, qemu-virt-128M rejects
     that placement, real asset-size fit when env assets exist, QEMU arg/-m derivation.
   - L2 init gate (ignored, ~4.2 s observed): single QEMU boot with `-m 1024`, frozen
     `testkit::ORACLE_CPU`, OpenSBI + Linux Image + initrd; requires OpenSBI v, frozen-profile
     markers (Base ISA rv64imafdc, ISA extensions f,d, PMP 16/2 bits/54, priv v1.12),
     Firmware Base 0x80000000, Domain0 Next Address 0x80200000, Linux version,
     /1048576K available and `Run /init as init process`; forbids kernel
     panic/Oops/unable-to-handle/VFS/no-init/failed-init markers; stops at init handoff, not
     Buildroot userspace. This is the "boot Linux" gate. (A separate L1
     early-marker test was removed: L1 is a subset of L2 and one boot/one cache file avoids
     duplicate boots/races.)
   - L3 userspace (ignored, optional/background, ~15.9 s): adds `Welcome to Buildroot`;
     separate cache tag `userspace`.
   - Cache: FNV-1a (non-cryptographic local key; SHA-256 recorded in metadata where available)
     over tag + QEMU binary contents/version + command + asset contents; L2/L3 distinct tags
     and files; temp-file + atomic rename; failed logs separated; cached forbidden marker
     triggers a re-boot. Logs under gitignored `evidence/log/linux-boot/`. Real boots run
     as background jobs. Frozen-profile L2/L3 rerun (2026-12-20): L2 4207 ms, digest
     7c8cadf127f3a0cc; L3 15891 ms, digest c728478ae6d12669; L2 cache hit 0.19 s. Earlier
     local qwen4 subagent trials remain in evidence/log/qwen4-linux/; qwen output is input
     only, Rust marker assertions are the gate.
6. **Linux boot was gated on C5-BOOT (historical C5-BOARD decision; C5-BOOT now implements the simIR minimal-init gate).** C4 = S/U + delegation,
   Sv39+Sv48, PMP; C5-BOOT = Sv57, raw boot/ABI, ACLINT MSWI/MTIMER @10 MHz, PLIC, UART8250,
   Goldfish RTC, syscon/test-exit, DTB, SBI/OpenSBI, simIR UP Linux gate. C5-SMP (multi-hart/
   HSM/IPI/scheduler/SMP Linux) depends on C4 aq/rl + C5-BOOT; C5-PLATFORM (checkpoint/CLI
   extras/optional QEMU-virt devices) does not block C5-BOOT. C5-BOOT open decisions at
   kickoff: firmware strategy (recommend real OpenSBI for oracle parity), DTB source
   (recommend deterministic DTB matching frozen profile/BoardSpec), required vs optional
   devices, boot step/time/background/qwen4 budget. The same BoardSpec/boot layout feed the
   future simIR gate. The current Linux tests are a QEMU board-conformance oracle only; no
   fake simIR pass is added.
7. **All fast paths are tracked as host acceleration and deferred.** DMI-style direct memory,
   JIT and any future fast fetch/decode/memory/IO path live in `track/HOST-ACCEL.md`, not in
   board/machine/C5. No fast-path code in this change. Re-open only with a measured profile,
   approved design and equivalent guest/event/trap evidence; the `&mut Bus`/direct-slice
   borrow conflict and EventSink/device/timing obligations are the primary constraints.
8. **Frozen C4/C5 oracle profile and milestone split (2026-12-20, second review).**
   `testkit::ORACLE_CPU` is the single guest+Linux CPU string: H off; Sstc/Svadu/Zicbom/
   Zicboz/Zicntr/Zihpm/Zicbop/Zihint*/Zawrs/Zfa/Zbc/Svvptc/Sdtrig off; A/F/D/C/Zba/Zbb/Zbs/
   Zicsr/Zifencei on; QEMU/OpenSBI defaults kept for PMP 16/2-bit/54 and priv v1.12 with
   Sv39/48/57. C4 tests Sv39+Sv48; C5-BOOT adds Sv57 and Linux uses QEMU's default Sv57.
   C4 = synchronous exceptions/`medeleg` + S/U + MMU/PMP + aq/rl + H hooks (types only;
   H-track after C4, virtual IRQ/AIA depends on C5 IRQ); C5 = async interrupts/timers/PLIC/
   ACLINT/`mideleg` + Sv57 + boot/devices/Linux/SMP. C4 exit gate + `tests/guest/priv/`
   harness + IR/events/timing compatibility accepted (see PLAN/STATUS).

## Alternatives rejected
- Trait-based dynamic Board: overkill before a second device/plugin need; adds dispatch and
  lifetime plumbing now.
- FDT/DTS runtime representation: standard and useful later as an importer to BoardSpec, but
  a full FDT + dynamic device/clock/interrupt model is far beyond current evidence.
- Booting Linux on every check: expensive and currently impossible on simIR; tiers + cache +
  early stop + background give real boot evidence without blocking the inner loop.

## Consequences
- A new board is data (RAM/devices/profile) plus guest linker layout; ISA/hart/IR/timing stay
  untouched. Adding real devices requires extending DeviceSpec (or introducing the trait) and
  board tests.
- Bare-metal parity explicitly excludes QEMU's unmodeled devices (RTC/CLINT/PLIC/UART/...).
- Linux boot evidence is real (QEMU 11.1.3, OpenSBI v1.9, Linux 6.6.0, Buildroot rootfs) and
  repeatable/cached under the frozen oracle, but not a simIR boot claim until C5-BOOT. C4/C5
  oracle drift is caught by OpenSBI profile markers; A/D follows `svadu=false`; Linux uses
  SBI TIME (no Sstc); no CMO/Zicntr/Zihpm in the C4/C5 oracle.
- All fast paths (DMI, JIT, ...) remain deferred host-acceleration items, not implementations.
