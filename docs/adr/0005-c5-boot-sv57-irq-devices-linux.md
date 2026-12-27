# ADR 0005 — C5-BOOT: Sv57, asynchronous interrupts, fabric devices, boot and UP Linux

**Status:** Implemented and pushed (C5-BOOT, 2026-12-20, `6b9c89fb`)
**Supersedes:** none. Extends ADRs 0003 and 0004 and the frozen C4/C5 decisions.
**Superseded in part by:** [0013](0013-real-tlb-translation-cache.md) — the "has no TLB /
sfence.vma is an ordering no-op" statements and the rejected alternative "Adding a TLB in
C5-BOOT", which the owner later requested as a modelled feature. The rest stands as written.

## Context

C4 delivered U/S, synchronous medeleg, Sv39+Sv48, PMP and the synchronous trap matrix, while
C5-BOOT was scoped to Sv57, asynchronous interrupts/timers/PLIC/ACLINT/mideleg, boot/ABI/DTB/SBI,
UART/RTC and a single-hart Linux boot gate. C5-BOOT also had to settle the four open items in
ISSUES I-049. The owner directive (2026-12-20) was "go C5-BOOT"; the recommendations in PLAN/
board-machine were adopted and recorded in I-049.

Frozen oracle: testkit::ORACLE_CPU (H, Sstc, Svadu, Zicbom/Zicboz, Zicntr, Zihpm, Zicbop,
Zihint*, Zawrs, Zfa, Zbc, Svvptc, Sdtrig off; A/F/D/C/Zba/Zbb/Zbs/Zicsr/Zifencei on; QEMU
11.1.3). The reference boot assets are OpenSBI v1.9 fw_dynamic.bin, Linux 6.6 Image66 and the
TH1520 Buildroot initrd; they stay external via SIM_LINUX_* or CLI paths and are never committed.

## Decisions

1. **Boot stack (I-049).** Use real OpenSBI v1.9 fw_dynamic.bin, not a built-in SBI, so Linux
   runs against the same firmware as the QEMU oracle. The boot loader implements the
   fw_dynamic_info v2 ABI: magic OSBI (0x4942534f), version 2, next_addr = kernel entry
   (0x80200000), next_mode = S (1), options 0, boot_hart 0; hart starts at firmware entry in
   M-mode with a0 = 0, a1 = DTB base, a2 = fw_dynamic_info address. No MROM reset vector is
   modelled; the info page is reserved immediately below the kernel.
2. **Boot layout.** QEMU virt placement: firmware at RAM base 0x80000000; kernel at
   RAM base + 2 MiB; initrd at kernel_base + min(ram/2, 512 MiB); DTB at align_down(ram_end -
   dtb_size, 2 MiB); a 4 KiB fw_dynamic_info page immediately below the kernel. Layout is
   validated against the board and exact asset sizes (fit, alignment, no overlap) before any
   load; 1 GiB matches QEMU's L2 placement (fw 0x80000000, kernel 0x80200000, initrd
   0xa0200000, DTB 0xbfe00000). The 128 MiB board works with initrd 0x84200000 and DTB
   0x87e00000.
3. **Deterministic DTB.** The DTB is generated from BoardSpec plus BootLayout and bootargs
   (machine::dtb), never copied from QEMU. It contains root, memory, one CPU with cpu-intc and
   cpu-map, chosen (bootargs, stdout-path, linux,initrd-start/end), aliases, and a soc with
   NS16550A UART, sifive_test/syscon, Goldfish RTC, PLIC (95 sources, M/S contexts) and CLINT;
   root poweroff/reboot syscon nodes are included. QEMU-only PCIe, virtio-mmio, fw_cfg, flash,
   PMU and rng-seed nodes are omitted. The tree is byte-deterministic (FNV golden in dtb
   tests), carries the frozen ISA list (rv64imafdc_zicsr_zifencei_zba_zbb_zbs) and
   mmu-type = riscv,sv57. QEMU with -dtb accepts the same tree (it still patches chosen
   bootargs/initrd); simIR builds chosen itself and passes the DTB in a1.
4. **Sv57.** satp WARL now accepts mode 10 in addition to Bare/Sv39/Sv48. The walker is generic
   over 3/4/5 levels; Sv57 canonical VAs require bits 63..57 to equal bit 56; superpage
   alignment and reserved PTE bits 63..54 are checked at every level. 4 KiB, 2 MiB and 1 GiB
   leaves are supported; the Linux early mapping exercises 2 MiB P4D/PUD/PMD leaves and Sv57
   root tables. satp mode 10 is accepted like QEMU.
5. **Interrupt CSR contract (frozen oracle masks).** mideleg write mask 0x666 (storage bits
   for H/VS, S bits 1/5/9 meaningful); mie write mask 0xffff_ffff_ffff_0aaa; mip software write
   mask 0x666 with hardware MSIP/MTIP/MEIP/SEIP ORed on read; menvcfg write mask 0xf1;
   mcountinhibit 0x5 and mcounteren/scounteren 0x7 (unchanged). sie reads mie & mideleg and
   writes only delegated bits; sip reads mip & mideleg and writes only delegated SSIP. Hardware
   lines are sampled from the Bus at each step boundary into mip_hw; software bits live in
   mip_sw. Reset allows MTIP to read set when mtimecmp = mtime = 0 (QEMU mip=0x80).
6. **Async trap delivery.** Before fetch, take an enabled pending interrupt. QEMU 11.1.3
   with the frozen profile (H off, AIA off) chooses in two groups: all non-delegated
   (M-level) pending bits first, lowest cause first, then all delegated (S-level) pending
   bits, lowest cause first; it does not use the privileged spec's MEI > MSI > MTI > SEI >
   SSI > STI order and does not interleave the groups. Probes: S-mode with mideleg=0x222,
   SIE=1 and delegated SSIP(1)+M-level MSIP(3) -> MSI(3) first; delegated SEIP(9)+M-level
   MEIP(11) -> MEI(11) first; within a group the lowest cause wins (undelegated STIP+MTIP ->
   STIP(5), SSIP+MSIP -> SSIP(1), delegated STIP+SEIP -> STIP(5)). simIR follows this two-group
   rule; the deliberate QEMU-vs-spec divergence is tested and recorded here. Only bits 1/5/9
   can be delegated (mideleg mask 0x666). A delegated bit is S-level (enabled below S or in
   S with sstatus.SIE=1; never taken in M). An undelegated bit, including bits 1/5/9 when
   mideleg is clear, is M-level (enabled below M or in M with mstatus.MIE=1), matching QEMU.
   Cause = (1<<63)|code; vectored tvec (MODE=1) targets BASE+4*code, direct mode and sync
   exceptions use BASE; mideleg S-level traps save to S (SPP/SPIE/SCAUSE/STVAL/SEPC),
   M-level to M. A taken interrupt emits a Trap event with no fetch; WFI stays a NOP (C4
   contract). Linux uses delegated S timer/PLIC interrupts; c5/irq_devices covers M
   timer/MSI/PLIC/UART plus undelegated STIP/SSIP priority; hart UTs cover delegated S-mode
   entry/vectoring and mixed M-level-vs-S-level group priority.
7. **Fabric devices.** New std-only fabric crate with ACLINT (MSWI at +0x0, mtimecmp at +0x4000,
   mtime at +0xbff8, 4/8-byte, 10 MHz), PLIC (95 sources, 2 contexts, priority/pending/enable/
   threshold/claim=complete at 0x200004+ctx*0x1000, level gateway, cached meip/seip), UART8250
   (8-bit 16550 registers, DLAB, IER/IIR/LSR/MCR/SCR, captured TX, RX queue, THRI/RDA IRQ) and
   Goldfish RTC (ns time, alarm/IRQ, 4-byte regs). BoardSpec gains Aclint/Plic/Uart8250/
   GoldfishRtc specs (one each, validated); qemu-virt and qemu-virt-1g presets include the full
   QEMU-virt set (TestExit, RTC, ACLINT, PLIC, UART), bare stays RAM-only. machine::Memory
   routes MMIO to fabric, maps FabricError to BusError, pushes UART/RTC levels into the PLIC,
   advances the deterministic clock (1 tick = 100 ns per step attempt) and exposes IrqLines.
   PLIC set_level is a no-op when the input level is unchanged, so the per-step sync is cheap;
   refresh/claim scans run only on level/enable/threshold changes. PLIC priority is stored as
   32 bits (QEMU uses 3; Linux writes 1, OpenSBI 0, so boot is equivalent). Claim/complete
   currently track one global claimed bitmap rather than per-context ownership (single-hart
   boot/OpenSBI+Linux never complete another context's source); C5-SMP will make it per-context.
   Known QEMU divergence: pending is derived as level & !claimed, so complete() with the level
   still asserted re-pends immediately, whereas QEMU clears pending on claim and only re-arms
   on a new level edge. This is deliberately stronger (no lost interrupts); the 8250 driver
   clears IER.THRI when TX drains, so boot does not storm. RTC reset time is 0 ns (1970 epoch;
   QEMU reports host time); no boot marker depends on it. UART capture buffers are bounded
   (MAX_TX_CAPTURE 1 MiB, MAX_RX_QUEUE 64 KiB; later bytes dropped, prefix kept) so a guest
   cannot grow host memory without bound. The UART is not a full FIFO/line-status 16550;
   Linux 8250 and OpenSBI paths are covered. Test-exit reads return 0 only when the whole
   access stays in the finisher page.
   API note: `hart::Bus::read` takes `&mut self` since C5-BOOT because device reads have side
   effects (PLIC claim, UART RBR pop, RTC latch); RAM-only buses ignore the mutability. This
   changes a public trait signature for out-of-tree `Bus` implementations.
8. **Boot CLI and run loop.** simctl boot linux --bios F --kernel F --initrd F [--append S]
   [--board qemu-virt-1g] [--max-steps N] [--stop-marker S] loads external assets, generates
   the DTB, builds BootMachine, runs until the stop marker, a forbidden kernel-failure marker,
   test-exit or the step budget. Assets must be regular files no larger than the board RAM
   (checked via metadata before reading and re-checked after, failing with exit code 2).
   Serial output is captured from the UART and printed after the run; BootMachine keeps its
   marker-scan and emitted-output cursors across `run` calls, so each chunk returns only new
   output and never rescans/clones the full buffer. boot 0 = stop marker, 1 = forbidden/failed
   exit, 2 = budget/usage. boot smp is rejected (C5-SMP); --harts must be 1. The simulator
   never reads host time in this path.
9. **Time policy.** The platform clock advances 1 ACLINT/RTC tick (100 ns) per step attempt for
   boot; this matches the 10 MHz timebase and keeps the 100 Hz Linux timer at 100k steps per
   tick, close to QEMU's wall-time cadence. Boot tests must not raise this to 100 ticks/step:
   the resulting 1000-step timer interval causes a timer/timekeeping storm and stalls Linux
   (observed; see ISSUES I-054). The timebase/tick rate is data on Memory and not an env switch.
10. **Linux boot gate.** QEMU L2/L3 stay as in C5-BOARD and now also pass the generated DTB
   via -dtb. C5-BOOT adds an ignored simIR UP Linux gate on qemu-virt-1g that boots the
   same kernel/firmware with the generated DTB and asserts the same OpenSBI/Linux markers,
   including /1048576K available and Run /init as init process; logs are cached under
   gitignored evidence/log/linux-boot keyed by test executable + assets + DTB. Cold runs
   are background and budgeted; the gate is not in default check. QEMU remains the oracle;
   simIR boot is claimed only from the gate's actual output.
   The simIR gate uses a tiny initramfs built from source at test time (tests/linux/init.c:
   a static /init that writes SIMIR_LINUX_INIT_OK and stays alive; newc cpio, no checked-in
   binary) and stops at that marker after Run /init. Its cache key covers the source, the
   compiler/linker identity (path, size, mtime) and the exact compile/link flags. A QEMU
   minimal-init gate (tag init-minimal) boots the same firmware/kernel/DTB/initramfs in
   ~2.1 s, so both engines are differential on the same minimal asset. QEMU L2/L3 still
   prove the full Buildroot rootfs.
   Reason: full-rootfs unpack is interpreter-bound on simIR: gzip inflate was still running
   at 150M steps, and even the uncompressed 24,222,720 B cpio (gzip -dc of rootfs.cpio.gz)
   was still in shmem_write_end at 150M steps. A full-rootfs simIR gate is therefore not part
   of C5-BOOT (I-055); the minimal initramfs exercises firmware/kernel/DTB/console/devices/
   init handoff without it. External assets remain SIM_LINUX_FW/KERNEL (and INITRD for the
   full QEMU L2/L3 gates); the minimal cpio is built from tests/linux/init.c by the test.
11. **W|X erratum.** C4 rejected W|X leaf PTEs as reserved. That was an over-restriction:
   the spec reserves only W=1,R=0 (W without R, including W|X without R); R|W|X is legal.
   Linux maps early PAGE_KERNEL_EXEC = R|W|X and QEMU allows it, so C4 could not boot Linux.
   C5-BOOT allows R|W|X; the mmu UT (including V|W|X-without-R fault) and mmu_wx guest prove
   QEMU parity; ADR 0004/STATUS/trackers carry the erratum. Priv builders keep R|X code and
   R|W data separate for clarity, not because R|W|X is illegal.
12. **misa B bit.** C3/C4 advertised B in misa while the frozen QEMU oracle reports rv64imafdc
   (B clear, Zba/Zbb/Zbs still present). OpenSBI derives its Base ISA boot banner from misa;
   C5-BOOT clears the B bit so simIR reports rv64imafdc, matching QEMU/OpenSBI markers; the
   B-extension instructions remain gated by the profile's Zba/Zbb/Zbs bits.
13. **Scope boundaries.** C5-BOOT is single-hart; C5-SMP owns multi-hart/IPI/HSM/PLIC contexts,
   C5-PLATFORM owns optional devices (PCIe, virtio, fw_cfg, flash), checkpoint/CLI extras and
   the Sv57/H extension work; H CSRs/modes/two-stage walks stay H-track (hook types only).
   Sv57 was required here because the frozen oracle and Linux 6.6 select Sv57.

## QEMU/OpenSBI observations recorded during bring-up

- QEMU with -dtb loads the external tree, skips finalize_fdt, still patches chosen bootargs
  (-append) and linux,initrd-start/end (-initrd), packs it and relocates it to align_down(
  ram_end - size, 2 MiB) = 0xbfe00000 for 1 GiB. Our generated DTB booted QEMU + OpenSBI v1.9
  + Linux 6.6 to Run /init (cold 3.8-4.3 s), and a longer run reached Buildroot login and
  /proc/cpuinfo showing isa rv64imafdc_zicsr_zifencei_zba_zbb_zbs and mmu sv57.
- OpenSBI prints Boot HART Base ISA rv64imafdc, ISA Extensions f,d, Priv Version v1.12, PMP
  16/2/54, MIDELEG 0x222 and MEDELEG 0x4b109; our simIR boot reproduces these markers and
  Domain0 Region00..07 (same firmware/heap layout, firmware size 321 KB).
- Linux reads rdtime/time in S-mode even with zicntr=false; the illegal CSR traps to M and
  OpenSBI emulates TIME (mcounteren.TM=1, scounteren=0x02). This is why the frozen profile's
  illegal CSR behavior must remain (do not add a time CSR in C5).
- QEMU caches translations; tests and Linux issue sfence.vma after PTE rewrites. simIR still
  has no TLB (C4 decision); sfence.vma is an ordering no-op. Linux early boot writes Sv57
  tables and switches satp; the no-TLB walker follows them directly.
- UART: OpenSBI uses 8-bit polling; Linux 8250 uses 8-bit readb/writeb (8250_of sets
  UPF_FIXED_TYPE). No 32-bit UART accesses are required.
- PLIC: Linux maps 95 interrupts with 1 handler for 2 contexts; context 1 (S external, CPU
  IRQ 9) is chained. OpenSBI uses ACLINT MSWI/MTIMER and M-level external/timer/SBI paths.
- Timer/time policy matters: 1 tick/step boots past timekeeping/console; 100 ticks/step
  (1000-step 100 Hz timer) stalls Linux in timekeeping/irq handling (I-054).
- Full-rootfs unpack is interpreter-bound: gzip inflate was still active at 150M steps,
  and even an uncompressed 24 MB cpio was in shmem_write_end at 150M steps. QEMU boots
  the full rootfs in ~2.5 s (cpio) / ~4.2 s (gzip); QEMU minimal-init ~2.1 s. This is
  interpreter throughput, not a timer/device hang (I-055).

## Evidence (filled at close)

- Rust UTs: 249 (fabric 65, isa 44, ir 18, hart 58, timing 18, machine 35, testkit 3, simctl 8)
  + 4 default integration tests + 4 ignored Linux gates (QEMU L2, optional L3, QEMU
  minimal-init, simIR minimal-init); machine also has one ignored DTB-emission helper test.
  scripts/check.sh runs fmt/clippy/tests/KB; see STATUS for the close record.
- Guest differential: 31 binaries (30 pass + 1 expected negative): C4 28 + mmu_sv57, mmu_wx,
  c5/irq_devices; ACLINT/PLIC/UART and undelegated priority pass on QEMU + simIR.
- QEMU: full-rootfs L2 with generated DTB 4225 ms (gz, digest a0e0263277f2c967) / 2534 ms
  (uncompressed cpio, digest 3d1dd4b4ff1c65b2); minimal-init gate 2084 ms (digest
  65a0487795063332); all reach Run /init with the profile/OpenSBI/Linux markers.
- simIR: cold UP minimal-init gate digest 04c9468fad4b191f reached 158,463,660 steps,
  33,578 traps, 339.2 s wall; serial 13,337 B; Linux Run /init at 12.18 s simulated and
  SIMIR_LINUX_INIT_OK; cached rerun instant. The full-rootfs simIR unpack is interpreter-
  bound and is not claimed (gzip still inflating and 24 MB cpio still in shmem_write_end at
  150M steps). Logs are gitignored under evidence/log/linux-boot/.
- KB: docs/chunks/eval refreshed by scripts/check.sh (41 eval questions); no checked-in
  logs/binaries.

## Alternatives considered

- Built-in minimal SBI instead of OpenSBI: smaller, but divergence from QEMU's firmware, SBI
  extensions (PMU/HSM/RFENCE/TIME), PMP/domain setup and 8250/PLIC drivers would be reimplemented
  and untested against the oracle; rejected.
- Passing QEMU's DTBs or a checked-in DTB: hides board/device mismatch and violates the
  deterministic-source policy; rejected. Generated DTB is validated against QEMU boot.
- Adding a TLB in C5-BOOT: would speed Linux boot, but C4 explicitly has no TLB and TLB
  semantics (ASID/global/sfence, PMP/SATP invalidation) are architectural work beyond this
  boot slice; deferred (host-acceleration issue tracking or a later C5/perf cycle after profiling).
- Boot-time fast paths (DMI/JIT): still tracked as host acceleration and deferred; the
  canonical interpreter is the boot engine.

## Consequences

- C5-BOOT adds the fabric crate and boot/dtb modules; machine now carries device wiring and
  the boot run loop. C4 behavior is preserved except the documented W|X and misa-B corrections.
- Boot tests are expensive on simIR (cold 1 GiB boot is minutes in the canonical interpreter);
  they are ignored/background/cached, with evidence logs in gitignored paths. QEMU remains the
  4 s oracle; simIR gate claims only what its actual output proves.
- C5-SMP/C5-PLATFORM/H-track can build on fabric/IRQ abstractions; PLIC is currently fixed to
  95 sources / 2 contexts / 1 hart and RTC/ACLINT to one hart.
