# simIR — learning-first RISC-V simulator (reset 2026-12-17)

Correctness first, typed design, guest-binary evidence, few docs, no release pressure.
**Current state: C3 and the C5 board slice pushed; next is C4 (original privilege/MMU/PMP plan).**
C3 (812d1fe3) added A, F/D (FS/frm/flags + pure-Rust softfloat), C/RVC (page-straddle fetch,
IALIGN=16) and B (Zba/Zbb/Zbs exact gating). The **C5 board slice** (delivered early, reviewed
and pushed 2026-12-20) removes QEMU-virt hardcoding from machine: typed `BoardSpec` presets
(`qemu-virt`, `qemu-virt-1g`, `bare`), board RAM/test-exit injection, zero-fill RAM, CLI
`--board`, a bare-metal board probe, and tiered Linux boot gates on QEMU 11.1.3 (cache +
early stop + background; L2 `Run /init` ~3.5 s, optional Buildroot ~14.4 s). **C4 is the
original plan** (S/U, delegation, Sv39/48/57, PMP enforcement, aq/rl ordering, H hooks).
**Linux boot is gated on C5**: the QEMU conformance gate exists now; simIR itself still
cannot boot Linux (C4 gives S/U, MMU, PMP; C5 gives timers/UART/PLIC/DTB/SBI), so the
Linux tests
are explicitly a QEMU board-conformance oracle, not a simIR Linux claim. All fast paths
(DMI-style direct memory, JIT, fast fetch/memory, ...) are tracked as **host acceleration**
in [track/HOST-ACCEL.md](track/HOST-ACCEL.md) and deferred. 132 Rust UTs + 18 guest binaries
+ 4 integration tests (2 Linux-boot gates ignored) match QEMU 11.1.3; fmt/clippy/tests/KB
clean. Learn the code in [learn/code/](learn/code/README.md); timing data in
[track/PERF.md](track/PERF.md); board/Linux design in
[docs/architecture/board-machine.md](docs/architecture/board-machine.md). Not a beta, no
release/tag, no performance/security/Linux-boot claims for simIR.

Start here:
1. [PLAN.md](PLAN.md) — one-page plan, reviewed decisions, cycles, working rules.
2. [STATUS.md](STATUS.md) — current cycle, next C4, open risks.
3. [learn/code/README.md](learn/code/README.md) — guided code reading + exercises (code is
   learning material; source and guest tests are indexed in the KB/RAG).
4. [track/](track/) — feature, ISA, issue, coverage, perf and host-acceleration trackers.
5. [docs/README.md](docs/README.md) — architecture, future tracks, four audience interfaces.
6. [learn/README.md](learn/README.md) — roadmap, reading list, notes, knowledge base.

Quick start:
~~~
source scripts/env.sh          # toolchain locations only (cargo, clang, lld, qemu)
scripts/build.sh --release     # -> target/release/simctl
scripts/test.sh                # Rust UTs + 18 guests vs QEMU + timing/Linux-fit integration
scripts/check.sh               # fmt + clippy -D warnings + tests + KB ingest/tests/eval
scripts/kb.sh ingest           # rebuild code+doc index (index.sqlite gitignored)
scripts/kb.sh query "how does trap entry update mstatus" --limit 5
scripts/kb.sh query "decode_system csr funct3" --kind code --crate isa
scripts/kb.sh query "how does the timing model handle load-use stalls" --kind code --crate timing
target/release/simctl --help   # run, timing, version
~~~
Workspace: src/rust (isa, ir, hart, timing, machine, testkit, simctl). The C5 board slice
adds `machine::board::BoardSpec`, board memory/test-exit injection, `--board`, the board
probe guest, and tiered QEMU Linux boot tests (external assets via
`SIM_LINUX_FW/KERNEL/INITRD`; run gates in the background, see
docs/architecture/board-machine.md). Linux boot is a C5 gate; C4 is S/U/MMU/PMP. All fast
paths are tracked as host acceleration (track/HOST-ACCEL.md), deferred. Guest sources:
tests/guest. Code
walkthroughs: learn/code/. Docs: docs/architecture. Old evidence-heavy tree and legacy core are
in git history only (61c708eb, 796a6b4c); drafts go to ignored .stage/. Decisions (2026-12-17):
12 h/week; B/PMP in scope (B C3, PMP enforcement C4); no OOO rush; LLVM/MLIR beyond oracle but
never CPU execution IR; ARMv9/RISC-V security/H and AI/NPU/cosim pre-embedded as interfaces and
staged tracks; internal binary + human-readable text render.
