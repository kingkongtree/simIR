# simIR — learning-first RISC-V simulator (reset 2026-12-17)

Correctness first, typed design, guest-binary evidence, few docs, no release pressure.
**Current state: C5-BOOT implemented 2026-12-20 (owner review pending; local commit on C4 194b1e1a); C4 (194b1e1a), C3 (812d1fe3) and C5-BOARD are pushed; next is C5-SMP.**
C5-BOOT adds Sv57, asynchronous interrupts/timers (ACLINT), PLIC, UART8250, Goldfish RTC,
mideleg, a new fabric crate, real OpenSBI v1.9 fw_dynamic boot with a deterministic DTB
generated from BoardSpec+BootLayout (no checked-in DTB/binary), syscon/test-exit, simctl boot,
and a UP Linux gate: QEMU L2/L3 boot the generated DTB via -dtb with the full Buildroot
rootfs (~4.2 s gz / 2.5 s cpio); the simIR UP gate and a matching QEMU gate boot a ~5 KB
initramfs built from tests/linux/init.c to Run /init + SIMIR_LINUX_INIT_OK with the profile
markers (/1048576K available). Cold simIR boot remains minutes in the canonical interpreter
(no TLB/JIT; full-rootfs unpack is interpreter-bound, I-055), so it is ignored, cached and
background and never a default check; QEMU remains the fast oracle.
See [ADR 0005](docs/adr/0005-c5-boot-sv57-irq-devices-linux.md), [STATUS.md](STATUS.md) and
[PLAN.md](PLAN.md).
The C4 deliverable (pushed 194b1e1a) is U/S privilege, synchronous medeleg, the CSR privilege
matrix, sret/mret, Sv39+Sv48 with hardware A/D updates, PMP enforcement, aq/rl + fences,
H hook types only, and privilege/MMU/PMP guests; see ADR 0004 and tests/guest/priv/.
The **C5-BOARD** slice (pushed 2026-12-20) removed QEMU-virt hardcoding: typed BoardSpec
presets (qemu-virt, qemu-virt-1g, bare), board RAM/test-exit injection, zero-fill RAM, CLI
--board, a bare-metal board probe, and tiered Linux boot gates (cache + early stop + background).
**C5 is split into named sub-milestones:** C5-BOARD (done), **C5-BOOT** (implemented, review
pending), **C5-SMP** (next), **C5-PLATFORM**. All fast paths (DMI-style direct memory, JIT,
fast fetch/memory, ...) remain **host acceleration** in [track/HOST-ACCEL.md](track/HOST-ACCEL.md)
and are deferred; the C4/C5 QEMU oracle is frozen to testkit::ORACLE_CPU (H and QEMU-default
extras off; PMP 16/2-bit/54, priv v1.12; guest + Linux markers enforce it). Rust UTs: 245 + 4
default integration tests + 4 ignored Linux gates; guest differential: 31 binaries (30 pass + 1
expected negative) vs QEMU 11.1.3; fmt/clippy/tests/KB run by scripts/check.sh. Learn the code in
[learn/code/](learn/code/README.md); timing data in [track/PERF.md](track/PERF.md); board/boot/
Linux design in [docs/architecture/board-machine.md](docs/architecture/board-machine.md).
Not a beta, no release/tag, no performance/security claims.
Start here:
1. [PLAN.md](PLAN.md) — one-page plan, reviewed decisions, cycles, working rules.
2. [STATUS.md](STATUS.md) — current cycle (C5-BOOT implemented, review pending), open risks.
3. [learn/code/README.md](learn/code/README.md) — guided code reading + exercises (code is
   learning material; source and guest tests are indexed in the KB/RAG).
4. [track/](track/) — feature, ISA, issue, coverage, perf and host-acceleration trackers.
5. [docs/README.md](docs/README.md) — architecture, future tracks, four audience interfaces.
6. [learn/README.md](learn/README.md) — roadmap, reading list, notes, knowledge base.

Quick start:
~~~
source scripts/env.sh          # toolchain locations only (cargo, clang, lld, qemu)
scripts/build.sh --release     # -> target/release/simctl
scripts/test.sh                # Rust UTs + 31 guests vs QEMU + timing/Linux-fit integration
scripts/check.sh               # fmt + clippy -D warnings + tests + KB ingest/tests/eval
scripts/kb.sh ingest           # rebuild code+doc index (index.sqlite gitignored)
scripts/kb.sh query "how does trap entry update mstatus" --limit 5
scripts/kb.sh query "decode_system csr funct3" --kind code --crate isa
scripts/kb.sh query "how does the timing model handle load-use stalls" --kind code --crate timing
target/release/simctl --help   # run, timing, version
~~~
Workspace: src/rust (isa, ir, hart, timing, machine, testkit, simctl). The C5-BOARD
adds `machine::board::BoardSpec`, board memory/test-exit injection, `--board`, the board
probe guest, and tiered QEMU Linux boot tests (external assets via
`SIM_LINUX_FW/KERNEL/INITRD`; run gates in the background, see
docs/architecture/board-machine.md). Linux boot is a C5-BOOT gate; C4 is
S/U + Sv39+Sv48 + PMP; C5 adds Sv57. All fast paths are tracked as host acceleration
(track/HOST-ACCEL.md), deferred. Guest sources: tests/guest. Code
walkthroughs: learn/code/. Docs: docs/architecture. Old evidence-heavy tree and legacy core are
in git history only (61c708eb, 796a6b4c); drafts go to ignored .stage/. Decisions (2026-12-17):
12 h/week; B/PMP in scope (B C3, PMP enforcement C4); no OOO rush; LLVM/MLIR beyond oracle but
never CPU execution IR; ARMv9/RISC-V security/H and AI/NPU/cosim pre-embedded as interfaces and
staged tracks; internal binary + human-readable text render.
