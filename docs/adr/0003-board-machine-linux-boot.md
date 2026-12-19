# ADR 0003 — Injectable boards and tiered Linux boot tests (2026-12-19)

Status: accepted; implemented, cross-reviewed, owner-reviewed and pushed 2026-12-20 as the
**C5 board slice** (tracked as part of C5, delivered early). Context: C3 kept the QEMU-virt
RAM/test-exit layout hardcoded in machine. The owner accepted the proposal and asked to apply
it with both bare-metal and real Linux boot tests, avoiding long/expensive boots (prefer
background tasks and a local qwen4 subagent where a boot is still needed). Owner decision
(2026-12-20): board slice is C5; C4 remains the original S/U/MMU/PMP plan; Linux boot is gated
on C5; all fast paths are tracked as host acceleration. simIR is M-mode only and cannot boot
Linux yet.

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
   PLIC, fw_cfg etc. are not modeled until C5. Bare-metal parity covers RAM/TestExit only;
   the board probe uses 0x0010_2000 (a hole on QEMU) for outside-board fault checks.
4. **Bare-metal tests.** 18 guest binaries (17 pass + 1 expected negative) on simIR+QEMU,
   including `tests/guest/board/qemu_virt.S`; Machine/memory/board/CLI UTs cover custom
   RAM/TestExit, bare board, zero-fill, overflow, adjacent regions, entry/segment fit,
   custom-board load, profile override, and --board parsing.
5. **Linux boot tests are tiered and cheap by design.** External assets from
   `SIM_LINUX_FW/KERNEL/INITRD` (never committed; evidence uses archived FVP OpenSBI v1.9,
   Linux 6.6.0 Image66 and TH1520 Buildroot initrd; sha256 recorded in metadata).
   - L0 default (no boot): real QEMU virt 1 GiB placement fit (fw 0x8000_0000, kernel
     0x8020_0000, initrd 0xa020_0000, DTB 0xbfe0_0000), non-overlap, qemu-virt-128M rejects
     that placement, real asset-size fit when env assets exist, QEMU arg/-m derivation.
   - L2 init gate (ignored, ~3.5 s observed): single QEMU boot with `-m 1024`, OpenSBI +
     Linux Image + initrd; requires OpenSBI v, Firmware Base 0x80000000, Domain0 Next
     Address 0x80200000, Linux version, /1048576K available and `Run /init as init process`;
     forbids kernel panic/Oops/unable-to-handle/VFS/no-init/failed-init markers; stops at
     init handoff, not Buildroot userspace. This is the "boot Linux" gate. (A separate L1
     early-marker test was removed: L1 is a subset of L2 and one boot/one cache file avoids
     duplicate boots/races.)
   - L3 userspace (ignored, optional/background, ~14.4 s): adds `Welcome to Buildroot`;
     separate cache tag `userspace`.
   - Cache: FNV-1a (non-cryptographic local key; SHA-256 recorded in metadata where available)
     over tag + QEMU binary contents/version + command + asset contents; L2/L3 distinct tags
     and files; temp-file + atomic rename; failed logs separated; cached forbidden marker
     triggers a re-boot. Logs under gitignored `evidence/log/linux-boot/`. Real boots run
     as background jobs; a local qwen4 subagent ran/triaged the optional L3 boot and
     confirmed cache behaviour; its output is input only, Rust marker assertions are the
     gate.
6. **Linux boot is gated on C5 (simIR not claimed yet).** Minimal order: C4 S/U+delegation,
   Sv39, PMP; C5 timer/IPI delivery, 16550 UART, PLIC/CLINT, DTB, SBI and QEMU-virt devices.
   The same BoardSpec/boot layout feed the future simIR gate. The current Linux tests are a
   QEMU board-conformance oracle only; no fake simIR pass is added.
7. **All fast paths are tracked as host acceleration and deferred.** DMI-style direct memory,
   JIT and any future fast fetch/decode/memory/IO path live in `track/HOST-ACCEL.md`, not in
   board/machine/C5. No fast-path code in this change. Re-open only with a measured profile,
   approved design and equivalent guest/event/trap evidence; the `&mut Bus`/direct-slice
   borrow conflict and EventSink/device/timing obligations are the primary constraints.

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
  repeatable/cached, but not a simIR boot claim until C4/C5.
- All fast paths (DMI, JIT, ...) remain deferred host-acceleration items, not implementations.
