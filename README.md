# simIR — learning-first RISC-V simulator (reset 2026-12-17)

Correctness first, typed design, guest-binary evidence, few docs, no release pressure.
**Current state: C5-PLATFORM checkpoint + GDB RSP leaf implemented in one local commit (not pushed; ADR 0011/0012) on C6-PLATFORM `28df3df4` (pushed 2026-12-22 on C5-SMP `fdbfa4bc`; C5-BOOT 6b9c89fb, C4 194b1e1a, C3 812d1fe3, C5-BOARD pushed). Tier 1 remaining: V-lite (I-008) -> I-062 UART parity; config file/global flags/`check doctor` remain planned. C2 cosim bridge/adapters are Tier 4 demand-gated.**
C5-PLATFORM (ADR 0011/0012) adds an own fail-closed checkpoint container (`machine::checkpoint`,
hand-written SHA-256, 8 ordered sections, build artifact + ELF image binding, derived state
excluded, transactional restore, I-061 reservation seam fixed) with per-device codecs and
`simctl run --checkpoint-in/--checkpoint-out/--checkpoint-at` + `simctl ckpt read|verify`,
plus a zero-dependency GDB RSP wire codec & single-client loopback leaf server
(`simctl debug gdb`, same `Hart::step`, address-tracked breakpoints, RAM-only memory access)
tested against real `gdb-multiarch 17.1`. Boot-loaded machines refuse checkpoint
(`ImageUnavailable`); GDB has no ELF/DWARF symbols. 376 Rust UTs + 1 ignored helper, 29 default
integration tests, 15 ignored; 37-guest differential unchanged. See [ADR 0011](docs/adr/0011-checkpoint-container.md)
and [ADR 0012](docs/adr/0012-gdb-rsp-leaf.md).
C6-PLATFORM (ADR 0007) delivers ARCH, DEVICE-CORE, DEVICE-IR and DEVICE-EXT (pushed):
concrete device models live in `devices` (fabric keeps contracts/RamStore/route plans),
Memory lowers windows/IRQ routes at construction, an opt-in verified/lowered DeviceIr
teaching frontend is pinned equivalent to native test-exit, and DEVICE-EXT adds fw_cfg,
virtio-mmio v2 + canonical blk, the `qemu-virt-full` board, `inspect dtb` and
`run --dtb/--backend/--serial-in` with 2 platform differential guests. Default DTB goldens
and Linux behaviour are unchanged; no host/cosim path is canonical. See
[ADR 0007](docs/adr/0007-c6-platform-kernel-device-seams.md).
C5-SMP makes the hart count board data (`1..=8`) and adds a deterministic round-robin
`SmpMachine` (one hart step + one platform tick per dispatch; `Machine` stays one-hart),
per-hart ACLINT MSWI/MTIMECMP, PLIC `2*h` contexts with single-owner claim/complete,
cross-hart LR/SC reservation invalidation in Memory, a multi-CPU DTB/cpu-map (the N=1 DTB is
byte-identical to C5-BOOT), `--harts`/`boot smp`, an N-hart SMP guest harness (default 2
harts, 1..=8 via `SMP_HARTS`) with 4 guests vs QEMU `-smp 2` plus an 8-hart harness probe,
and ignored/cached QEMU/simIR minimal-init SMP Linux gates (extra markers
`Platform HART Count : 2` and `smp: Brought up 1 node, 2 CPUs`). Real OpenSBI v1.9 HSM runs
unchanged; there is no SMT or host-thread scheduler. Cold simIR Linux boot remains minutes in
the canonical interpreter (no TLB/JIT; full-rootfs unpack is interpreter-bound, I-055), so it
is ignored, cached and background and never a default check; QEMU remains the fast oracle.
See [ADR 0006](docs/adr/0006-c5-smp-multi-hart.md), [STATUS.md](STATUS.md) and
[PLAN.md](PLAN.md).
C5-BOOT (pushed 6b9c89fb) adds Sv57, asynchronous interrupts/timers (ACLINT), PLIC, UART8250,
Goldfish RTC, mideleg, the fabric crate, real OpenSBI v1.9 fw_dynamic boot with a
deterministic DTB generated from BoardSpec+BootLayout (no checked-in DTB/binary),
syscon/test-exit, simctl boot, and UP Linux gates: QEMU L2/L3 boot the generated DTB via
`-dtb` with the full Buildroot rootfs, and QEMU/simIR minimal-init gates boot an ~5 KB
initramfs built from tests/linux/init.c to Run /init + SIMIR_LINUX_INIT_OK; see
[ADR 0005](docs/adr/0005-c5-boot-sv57-irq-devices-linux.md).
The C4 deliverable (pushed 194b1e1a) is U/S privilege, synchronous medeleg, the CSR privilege
matrix, sret/mret, Sv39+Sv48 with hardware A/D updates, PMP enforcement, aq/rl + fences,
H hook types only, and privilege/MMU/PMP guests; see ADR 0004 and tests/guest/priv/.
The **C5-BOARD** slice (pushed 2026-12-20) removed QEMU-virt hardcoding: typed BoardSpec
presets (qemu-virt, qemu-virt-1g, bare), board RAM/test-exit injection, zero-fill RAM, CLI
--board, a bare-metal board probe, and tiered Linux boot gates (cache + early stop + background).
**C5 is split into named sub-milestones:** C5-BOARD (done), **C5-BOOT** (pushed),
**C5-SMP** (pushed 2026-12-21), **C5-PLATFORM** (checkpoint + GDB RSP leaf, local commit;
ADR 0011/0012). All fast paths (DMI-style
direct memory, JIT, fast fetch/memory, ...) remain **host acceleration** in
[track/HOST-ACCEL.md](track/HOST-ACCEL.md) and are deferred; the C4/C5 QEMU oracle is frozen
to testkit::ORACLE_CPU (H and QEMU-default extras off; PMP 16/2-bit/54, priv v1.12; guest +
Linux markers enforce it). Rust UTs: 376 + 1 ignored machine helper + 29 default integration
tests + 15 ignored tests (6 Linux gates + 1 DTB helper + 6 perf measurements: 2
microbenchmark + 4 phased Linux boot + 1 qsd e2e + 1 chardev probe); guest differential: 37 binaries
(36 pass + 1 expected negative) vs QEMU 11.1.3; KB eval 62/62; fmt/clippy/tests/KB run by
scripts/check.sh. Learn
the code in [learn/code/](learn/code/README.md); timing data and simulator cost KPIs (RTF,
MIPS, step factor, SMP hart-count and phased full-Linux-boot scaling) in
[track/PERF.md](track/PERF.md);
board/boot/Linux/SMP design in
[docs/architecture/board-machine.md](docs/architecture/board-machine.md).
Not a beta, no release/tag, no performance/security claims.
Start here:
1. [PLAN.md](PLAN.md) — one-page plan, reviewed decisions, cycles, working rules.
2. [STATUS.md](STATUS.md) — current cycle (C5-PLATFORM checkpoint/GDB local commit; C6-PLATFORM pushed; direction verdict: continue; Tier 1 remaining = V-lite/I-062), open risks.
3. [learn/code/README.md](learn/code/README.md) — guided code reading + exercises (code is
   learning material; source and guest tests are indexed in the KB/RAG).
4. [track/](track/) — feature, ISA, issue, coverage, perf and host-acceleration trackers.
5. [docs/README.md](docs/README.md) — architecture, future tracks, five audience interfaces.
6. [learn/README.md](learn/README.md) — roadmap, reading list, notes, knowledge base.

Quick start:
~~~
source scripts/env.sh          # toolchain locations only (cargo, clang, lld, qemu)
scripts/build.sh --release     # -> target/release/simctl
scripts/test.sh                # Rust UTs + 37 guests vs QEMU + timing/Linux-fit integration
scripts/check.sh               # fmt + clippy -D warnings + tests + KB ingest/tests/eval
scripts/kb.sh ingest           # rebuild code+doc index (index.sqlite gitignored)
scripts/kb.sh query "how does trap entry update mstatus" --limit 5
scripts/kb.sh query "decode_system csr funct3" --kind code --crate isa
scripts/kb.sh query "how does the timing model handle load-use stalls" --kind code --crate timing
target/release/simctl --help   # run, timing, boot, inspect, ckpt, debug gdb, version
~~~
Workspace: src/rust (isa, ir, hart, fabric, timing, machine, testkit, simctl). C5-BOARD adds
`machine::board::BoardSpec`, board memory/device injection and `--board`; C5-BOOT adds the
fabric crate (ACLINT/PLIC/UART/RTC/syscon), `machine::boot`/`dtb` and `simctl boot`;
C5-SMP adds `BoardSpec::harts`/`with_harts`, `SmpMachine`, per-hart devices/reservations,
`--harts` and `boot smp`; C5-PLATFORM adds `machine::checkpoint`/`sha256`/`identity`,
`devices::codec`, `simctl::rsp`/`gdb` and `run --checkpoint-*`/`ckpt`/`debug gdb`.
Linux boot gates use external assets via `SIM_LINUX_FW/KERNEL`
(+`INITRD` for full L2/L3); run ignored gates in the background, see
docs/architecture/board-machine.md. All fast paths are tracked as host acceleration
(track/HOST-ACCEL.md), deferred. Guest sources: tests/guest. Code walkthroughs: learn/code/.
Docs: docs/architecture. Old evidence-heavy tree and legacy core are in git history only
(61c708eb, 796a6b4c); drafts go to ignored .stage/. Decisions (2026-12-17): 12 h/week; B/PMP
in scope (B C3, PMP enforcement C4); no OOO rush; LLVM/MLIR beyond oracle but never CPU
execution IR; ARMv9/RISC-V security/H and AI/NPU/cosim pre-embedded as interfaces and staged
tracks; internal binary + human-readable text render.
