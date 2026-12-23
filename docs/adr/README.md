# ADRs

Short decisions that constrain future work. Format: context, decision, alternatives,
consequences; one page each; add only when a decision is actually made.

- [0001 — IR/events/timing](0001-ir-events-timing.md) (C2)
- [0002 — C3 ISA breadth: A, F/D, C/RVC, B](0002-c3-isa-breadth.md) (C3, reviewed/pushed)
- [0003 — Injectable boards and tiered Linux boot tests](0003-board-machine-linux-boot.md) (C5-BOARD, reviewed/pushed 2026-12-20; + frozen C4/C5 oracle and C5-BOARD/C5-BOOT/C5-SMP/C5-PLATFORM split, 2026-12-20 second review)
- [0004 — C4 privilege, Sv39+Sv48, PMP and synchronous traps](0004-c4-privilege-mmu-pmp.md) (C4, reviewed/pushed 194b1e1a)
- [0005 — C5-BOOT: Sv57, asynchronous interrupts, fabric devices, boot and UP Linux](0005-c5-boot-sv57-irq-devices-linux.md) (C5-BOOT, pushed 6b9c89fb)
- [0006 — C5-SMP: multi-hart machine, per-hart IRQ/PLIC contexts, barriers and SMP Linux](0006-c5-smp-multi-hart.md) (C5-SMP, pushed 2026-12-21 as the final Linux-SMP commit on C5-BOOT)
- [0007 — C6-PLATFORM: kernel-centred layers, device libraries and external seams](0007-c6-platform-kernel-device-seams.md) (C6-ARCH accepted with probe evidence; DEVICE-CORE/IR/EXT pushed 2026-12-22)
- [0008 — C6-HOSTACCEL: vhost-user leaf dependency strategy and shared-RAM seam](0008-c6-hostaccel-vhost-leaf.md) (accepted 2026-12-22 after dependency probe; candidate B, self-written subset; implemented same day)
- [0009 — C6-COSIM: probe-gated cosim-proto dialect and the QEMU chardev adapter probe](0009-c6-cosim-probe-gated.md) (C6-COSIM probe phase implemented 2026-12-22; probe PASSED on QEMU 11.1.3; C2 bridge/adapters deferred, probe-unlocked)
- [0010 — External dependency tiers and dialect-first extension policy](0010-dependency-tiers-dialect-first.md) (accepted 2026-12-22: deferred-plan re-evaluation, Tier 1-5 re-ranking in future-tracks.md §9.4)
- [0011 — C5-PLATFORM checkpoint container: versioned, fail-closed, transactional](0011-checkpoint-container.md) (Tier 1 F-CKPT implemented 2026-12-22, pushed `14ccb8e4`; I-061 resolved; v2 committed `0ce95c4a` adds boot asset identity + cumulative `boot --checkpoint-at N`)
- [0012 — GDB stub as a zero-dependency RSP leaf in simctl](0012-gdb-rsp-leaf.md) (Tier 1 F-GDB implemented 2026-12-22, pushed `14ccb8e4`; real gdb-multiarch 17.1 probe; D0 committed `0ce95c4a` adds target.xml/CSR/virtual memory/MMIO peek/traps/vCont/qC)
- [0013 — Real TLB: an architecturally invisible translation cache](0013-real-tlb-translation-cache.md) (H-track preparation, implemented 2026-12-22; supersedes the "no TLB" decisions in 0004 §4 and 0005; per-hart 64x4 cache of walk results only, five-rule invalidation, derived state never serialized, uncached walker kept as golden model)
- [0014 — H/AIA/X-track phasing: one vertical stage at a time on a frozen oracle](0014-h-aia-x-t-phasing.md) (accepted 2026-12-23: X1 -> GDB symbols -> AIA -> H1+T2 -> H2 -> H3 marker-level; X2 after H1; frozen oracle/profile untouched; 2026-12-23 addendum pulls X2 ahead; re-phased names per 0018: X-AIA -> H-STAGE2 -> H-VIRT-IRQ -> H-KVM-BOOT, X-CMO conditional)
- [0015 — X1 oracle profile: Sstc + Zicntr + Zihpm (**X-TIME**)](0015-x1-oracle-profile-sstc-zicntr-zihpm.md) (implemented 2026-12-23, committed `0ce95c4a`: new profile bits 12/13, `--profile c5|x1`, profile-gated CSRs, State profile + stimecmp/time + PMU storage, STATE_ABI 2, bus time sampling, STIP derivation, DTB extensions; frozen c5 unchanged)
- [0016 — GDB ELF symbols: zero-dependency `.symtab` + minimal `.debug_line`](0016-gdb-elf-symbols.md) (implemented 2026-12-23, committed `0ce95c4a`: `simctl/debugger/elfsym.rs`, `monitor sym|syms|break|line`, `--symbols` layering, qThreadExtraInfo annotations; no `.debug_info`/expressions/watchpoints)
- [0017 — X2 oracle profile: Svadu and `menvcfg.ADUE`-gated hardware A/D updates (**X-SVADU**)](0017-x2-svadu-profile.md) (implemented 2026-12-23, committed `46c26ade`, pulled ahead of AIA/H1 by owner decision: bit 14 `Extension::Svadu`, X2 bits `0x7fff`, `menvcfg.ADUE` bit 61 + reset, `resolve_leaf` ADUE gate/fault without write-back, DTB `svadu`, `--profile c5|x1|x2`, guest differential + checkpoint split/resume; frozen c5/X1 unchanged)
- [0018 — Community-follow strategy and top-down re-phasing of H/X/A/T tracks](0018-community-follow-strategy-and-rephasing.md) (accepted 2026-12-23, docs-only: assess a milestone's community state first; latest active LTS mainline (Linux 7.3), latest dev/forked reference (QEMU 11.2.0/11.1.4/master, Linux 7.4/linux-next/forks, OpenSBI v1.9), frozen QEMU 11.1.3 oracle unchanged; meaningful names X-AIA / H-STAGE2 / H-VIRT-IRQ / H-KVM-BOOT, T-track and A-track names; recorded in learn/REFERENCES.md + learn/papers/reference.md)

Architecture drafts live in docs/architecture/. Proposed but not accepted design notes stay
in ignored .stage/ or evidence/log until the owner decides. All fast paths (DMI-style direct
memory, JIT, fast fetch/memory/IO) are tracked as host acceleration in track/HOST-ACCEL.md
and deferred; they are not board/machine features.
