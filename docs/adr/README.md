# ADRs

Short decisions that constrain future work. Format: context, decision, alternatives,
consequences; one page each; add only when a decision is actually made.

- [0001 — IR/events/timing](0001-ir-events-timing.md) (C2)
- [0002 — C3 ISA breadth: A, F/D, C/RVC, B](0002-c3-isa-breadth.md) (C3, reviewed/pushed)
- [0003 — Injectable boards and tiered Linux boot tests](0003-board-machine-linux-boot.md) (C5-BOARD, reviewed/pushed 2026-12-20; + frozen C4/C5 oracle and C5-BOARD/C5-BOOT/C5-SMP/C5-PLATFORM split, 2026-12-20 second review)
- [0004 — C4 privilege, Sv39+Sv48, PMP and synchronous traps](0004-c4-privilege-mmu-pmp.md) (C4 implementation; oracle quirks; owner review pending)
- [0005 — C5-BOOT: Sv57, asynchronous interrupts, fabric devices, boot and UP Linux](0005-c5-boot-sv57-irq-devices-linux.md) (C5-BOOT implementation; owner review pending)

Architecture drafts live in docs/architecture/. Proposed but not accepted design notes stay
in ignored .stage/ or evidence/log until the owner decides. All fast paths (DMI-style direct
memory, JIT, fast fetch/memory/IO) are tracked as host acceleration in track/HOST-ACCEL.md
and deferred; they are not board/machine features.
