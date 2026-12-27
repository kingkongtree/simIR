# ADR 0006 — C5-SMP: multi-hart machine, per-hart IRQ/PLIC contexts, barriers and SMP Linux

**Status:** Implemented and pushed (C5-SMP, 2026-12-21, final Linux-SMP commit on C5-BOOT
`6b9c89fb`; owner review follow-ups fixed)
**Supersedes:** none. Extends ADRs 0003/0005 and the frozen C4/C5 decisions.

## Context

C5-BOOT delivered one-hart `Machine`/`BootMachine`, Sv57, asynchronous interrupts, ACLINT,
PLIC with two fixed contexts, UART/RTC, the deterministic DTB and an ignored UP Linux gate.
C5-SMP was scoped to multi-hart, HSM/IPI, per-hart PLIC contexts, a deterministic scheduler
and an SMP Linux gate, building on C4 aq/rl and C5-BOOT. The owner directive was to continue
from the pushed C5-BOOT commit (`6b9c89fb`).

The frozen QEMU/OpenSBI oracle and assets are unchanged: `testkit::ORACLE_CPU`, OpenSBI v1.9
`fw_dynamic.bin`, Linux 6.6 `Image66`, the minimal initramfs built from `tests/linux/init.c`,
and QEMU 11.1.3 with `-smp N`. External assets stay external; no binary or DTB is checked in.

## Decisions

1. **Hart count is board data.** `fabric::MAX_HARTS = 8`; `BoardSpec` gains `harts` (default 1
   for all presets), `with_harts(n)` and `BoardError::InvalidHarts` rejecting 0 or > 8.
   `machine::MAX_HARTS` re-exports the fabric bound. DTB `DtbConfig::harts` defaults to 1 and is
   clamped to 1..=MAX_HARTS; CLI validates `--harts` in 1..=8 before building the board.
2. **SmpMachine and deterministic scheduling.** `Machine` stays the one-hart API. `SmpMachine`
   owns N `Hart`s sharing one `Memory` plus a round-robin cursor `next`. Each `step()` ticks the
   platform clock once, dispatches exactly one hart for one step (0,1,..,N-1,0,..), and counts
   steps as dispatches (all hart steps) and traps summed over harts. Any hart writing a
   terminating test-exit value ends the run immediately. Dispatch order is reproducible; no
   host thread, wall clock or SMT is involved. A guest-visible hart step costs N dispatches,
   so the boot gate's step budget is larger than UP by more than N (see evidence).
3. **Bare and boot entry ABIs.** Every bare-metal hart starts in M-mode at the ELF entry with
   `a0 = hartid` and `mhartid` returning its id (previously always 0); `x0` is still zero.
   In boot mode every hart starts in M-mode at the firmware entry with `a0 = hartid`,
   `a1 = DTB base`, `a2 = fw_dynamic_info base`; `fw_dynamic_info.boot_hart` remains 0.
   `BootMachine::new` keeps the one-hart `Machine` path for `harts == 1` (UP behavior and
   evidence unchanged) and uses `SmpMachine` for N > 1. WFI remains a NOP everywhere.
4. **Per-hart ACLINT.** MSWI is per hart at `+4*h` (reset false); MTIMECMP is per hart at
   `+0x4000 + 8*h` (reset 0); mtime is shared at `+0xbff8` (reset 0). `msip(h)`/`mtip(h)`
   drive that hart's `IrqLines`; writing hart h's MSWI/MTIMECMP never changes another hart's
   lines. `Aclint::tick` advances the single mtime.
5. **Per-hart PLIC contexts.** `Plic` is configured with `contexts = 2 * harts`; context
   `2*h` is hart h M-mode external, `2*h+1` is hart h S-mode external, matching QEMU virt.
   Each source has at most one owning context: claiming a source records the owner, only that
   owner's complete is accepted, and other contexts do not see the source as pending while it
   is claimed. `meip(h)`/`seip(h)` reflect only context `2*h`/`2*h+1`. QEMU 11.1.3
   `sifive_plic.c` confirmed the global claimed-bitmap behavior used by the oracle: a claimed
   source is masked from other contexts' pending/claim until completed. Priority/enable/
   threshold registers keep the C5-BOOT layout (`0x200004 + 4*src`, `0x200000 + ctx*0x1000`
   claim/complete via `0x200004 + ctx*0x1000`).
6. **Cross-hart LR/SC reservations.** `Hart::State` stores the reservation as
   `(virtual address, physical address, width, value)`. `Bus` gains `set_reservation`,
   `clear_reservation`, `reservation_valid` (default no-op/true for RAM-only buses). Memory
   records one reservation per hart; any store from any hart to an overlapping physical range
   invalidates it; SC succeeds only when the hart's state reservation matches, Memory still
   holds the reservation, and the current value equals the LR-observed value; SC always
   clears its own reservation. This matches QEMU `trans_rva.c` semantics (LR/SC compare the
   exact address and current value, and an unrelated-address store does not invalidate);
   normal atomics (`amoadd`, etc.) are naturally atomic under cooperative one-step dispatch.
   Device-window atomics (I-060): a QEMU 11.1.3 differential probe showed oracle parity —
   LR/SC/AMO on PLIC/ACLINT/RTC/test-exit/UART windows retire through the device read/write
   path (MTIMECMP LR.D/SC.D/AMOADD.D read back identically on both engines), and only an
   unmapped physical address faults (LR cause 5, AMO cause 7). No `exec.rs` device rejection
   is added (it would diverge from the oracle); `c5/irq_devices.c` section 6 pins the parity.
   QEMU's multi-byte UART access tolerance differs from the 1-byte-only fabric UART and is
   tracked separately as I-062.
7. **DTB with N harts.** `machine::dtb` emits `/cpus/cpu@0..N-1`, each with its own
   `interrupt-controller` and `phandle` (`cpu = 1+2i`, `intc = 2+2i`), a
   `cpu-map/cluster0/core0..N-1` mapping, and a PLIC `interrupts-extended` pair per hart
   (`<intc_i 11>, <intc_i 9>`, M external then S external) plus per-hart CLINT lines
   (`<intc_i 3>, <intc_i 7>`). Derived phandles shift with N: `plic = 1+2N`, `test = 2+2N`.
   N = 1 is byte-for-byte the C5-BOOT DTB (golden digest `0x07ff_1118_81db_b980` unchanged);
   the QEMU `-dtb` SMP gate proves the generated N=2 tree boots OpenSBI/Linux on QEMU too.
8. **CLI.** `simctl run <elf> --harts N` and `simctl boot linux|smp --harts N` accept
   1..=8. `boot linux` defaults to 1 hart; `boot smp` defaults to 2 and is accepted; `--harts`
   overrides both. `timing` remains single-hart. QEMU arguments follow `board.harts`
   (`-smp N`); `run`/`boot` load the ELF or boot images through `SmpMachine` when N > 1.
9. **Testkit and SMP guest harness.** Testkit helpers `guest_harts`, `run_qemu_harts`,
   `run_simctl_harts` select QEMU `-smp 2` and simctl `--harts 2` when the guest path has an
   `smp` component; UP commands stay byte-identical. `tests/guest/common/{smp.h,
   smp_start.S, smp_link.ld}` provide an N-hart harness (`SMP_HARTS` default 2, overridable
   1..=8, >8 compile error): one 4 KiB stack per hart at `_smp_stack_top - hartid*4096` inside
   `[_smp_stacks, _smp_stack_top)` sized `4096 * SMP_HARTS` (I-059 fix), `a0 = mhartid`,
   per-hart result slots, done mask `(1 << SMP_HARTS) - 1`, hart 0 ORs all `SMP_HARTS`
   results, a shared trap handler recording cause/epc per hart, and a per-hart arrival-slot
   barrier `count[SMP_HARTS]` (no shared `local` state). Four guests exercise the SMP contract:
   `smp/boot_barrier.c` (a0/mhartid, shared-memory barrier, amoadd old values 0/1),
   `smp/aclint_hart.c` (MSWI to hart 1 only triggers cause 3 on hart 1; per-hart MTIMECMP
   triggers cause 7 on hart 1 while hart 0 does not trap), `smp/plic_context.c` (hart 1
   context claims UART source 10 first; hart 0 context cannot claim/see it while owned; after
   complete, hart 0 can claim it), and `smp/reservation.c` (hart 1 store invalidates hart 0's
   LR, SC fails and leaves the new value; a fresh LR/SC succeeds; both harts sum 64 amoadds
   each to 128). All four pass on QEMU `-smp 2` and simIR `--harts 2`. The 8-hart regression
   (`guest.rs::smp_guest_runs_with_eight_harts`) builds `common/smp_probe.c` with
   `-DSMP_HARTS=8` (not auto-discovered) and verifies stack bounds/uniqueness (3 KiB
   recursion), the 8-hart barrier, 64 amoadd per hart (sum 512) and the 8-entry result OR on
   QEMU `-smp 8` and simIR `--harts 8`.
10. **Linux SMP gates (ignored/cached/background, not in default check).** The QEMU command
    now derives `-smp` from `board.harts` (harts=1 is unchanged). Two matching gates use
    `BoardSpec::qemu_virt_1g().with_harts(2)` and the same minimal initramfs and generated
    DTB: `linux_boot_qemu_minimal_init_smp` (tag `init-minimal-smp`, 60 s timeout, observed
    ~2.2 s) and `linux_boot_simir_init_handoff_smp` (tag `init-smp`, booted in-process through
    `BootMachine`/`SmpMachine`). Their 15 required markers add
    `Platform HART Count         : 2` and `smp: Brought up 1 node, 2 CPUs` to the UP
    OpenSBI/profile/Linux/Run /init/SIMIR_LINUX_INIT_OK set. simIR gate cache keys use
    FNV-1a over test executable + board name + `BOOT_APPEND` + firmware/kernel/initrd + DTB,
    with an SMP variant salt (`simir-init-smp`) and hart count; the UP key/salt and old
    digests are unaffected in construction (the executable hash still tracks test source).
    Logs live under gitignored `evidence/log/linux-boot/` and are never checked in. Full-rootfs
    simIR SMP is not claimed (interpreter-bound, I-055); the SMP minimal-init gate is the only
    simIR SMP Linux claim and its actual log is authoritative.
11. **Scope boundaries.** C5-SMP delivers multi-hart ACLINT/PLIC/reservations/scheduler, CLI
    `--harts`/`boot smp`, SMP guest differential and minimal-init SMP Linux gates. It does not
    add SMT, host-thread parallelism, a TLB, H extension, optional QEMU-virt devices
    (C5-PLATFORM), or a full-rootfs simIR claim; additional S-mode delegated/vectored guest
    coverage and a full 16550 FIFO remain follow-ups (I-057). OpenSBI HSM is exercised by the
    real firmware in both engines; no runtime HSM workaround or hidden ISA-core branch exists.

## Evidence (filled at close)

- Rust UTs: 263 (fabric 68, hart 58, isa 44, ir 18, machine 45 + 1 ignored DTB helper,
  testkit 3, simctl 9, timing 18) + 9 default integration tests (guest.rs runs the 35-guest
  differential vs QEMU 11.1.3 and the 8-hart SMP harness probe; linux_boot L0/cache 2;
  timing 2; perf accounting and KPI formulas 3) + 13 ignored tests (6 Linux gates + 1 DTB
  helper + 6 perf measurements: 2 microbenchmark + 4 phased Linux boot rows).
- Guest differential: 35 binaries (34 pass + 1 expected negative), including the 4 C5-SMP
  guests (`smp/boot_barrier`, `aclint_hart`, `plic_context`, `reservation`) on QEMU `-smp 2`
  and simctl `--harts 2` with frozen `testkit::ORACLE_CPU`, `c5/irq_devices.c` section 6
  (I-060 device-window atomics parity), and `common/smp_probe.c` built `-DSMP_HARTS=8` by
  `guest.rs::smp_guest_runs_with_eight_harts` on QEMU `-smp 8` and simctl `--harts 8`
  (I-059 stack layout / 8-hart mask and result OR).
- KB: 149 docs / 2360 chunks; KB unit tests 7 + 4; KB eval 45/45 (4 new C5-SMP questions).
- `scripts/check.sh`: PASS (fmt, clippy `-D warnings`, `cargo test --workspace --release`,
  KB ingest/tests/eval); log `evidence/log/c5-smp/check-final.log` (gitignored).
- QEMU SMP minimal-init gate (`linux_boot_qemu_minimal_init_smp`, tag `init-minimal-smp`,
  digest `1ed7c2dd23d3d880`): 2205 ms cold, all 15 markers; log
  `evidence/log/linux-boot/qemu-linux-init-minimal-smp-1ed7c2dd23d3d880.log` (gitignored).
- simIR SMP minimal-init gate (`linux_boot_simir_init_handoff_smp`, tag `init-smp`, 600M
  steps / 1800 s budget, linux_boot test binary sha256
  `269638400dfc292eb0a8762b7e0c4864d3586da6e5eee242f2dfe7b9e560d724`): cold run digest
  `7e0eb71a7739f06b` stopped at `Marker("SIMIR_LINUX_INIT_OK")` after 440,314,451 steps /
  149,817 traps / 810,277 ms, all 15 markers (OpenSBI v1.9 profile rv64imafdc f,d / PMP
  16/2/54 / priv v1.12, Platform HART Count 2, Domain0 HARTs 0x0*,0x1*, Firmware Base
  0x80000000, Domain0 Next Address 0x80200000, Linux 6.6.0, /1048576K available, `smp:
  Brought up 1 node, 2 CPUs`, Run /init at 36.219 s simulated, SIMIR_LINUX_INIT_OK), no
  forbidden marker; serial 13,453 B / 220 lines; log
  `evidence/log/linux-boot/simir-linux-smp-init-7e0eb71a7739f06b.log` (gitignored). Cached
  rerun: `cache=hit`, 0.05 s. The earlier 400M-step placeholder budget stopped at MaxSteps
  with 13/15 markers (only `Run /init` and `SIMIR_LINUX_INIT_OK` missing; failed log
  `simir-linux-smp-init-77e70f45f4f825ef.failed.log`), which set the 600M budget.
- Simulator cost KPIs (`src/rust/simctl/tests/perf.rs`, first cut of E7; tables and limits in
  docs/performance/baseline.md): single-hart interpreter cost 322 ns/dispatch (spin) and 379 ns/dispatch
  (load/store loop) at RTF 3.2 / 3.8, MIPS 3.11 / 2.64 and step factor 1.000000; at a fixed
  500k-dispatch-per-hart budget, 1/2/4/8 harts give steps and instruction ratios of exactly 2.000
  per hart doubling with wall ratios 1.976-2.019, so aggregate MIPS/RTF are flat and per-hart
  MIPS falls as 1/N (cooperative scheduling, no host threads). Derived Linux gate rows: UP RTF
  21.41 / 0.467 MIPS / step factor 1.00021, SMP RTF 18.40 / 0.543 MIPS (0.272 per hart) / step
  factor 1.00034. The ignored rows reproduce in ~6 s; no timing model or guest result changed.
  Phased cold full-boot scaling (`linux_boot_phased_harts_{1,2,4,8}`, `PERF_BOOT`
  firmware/smp_up/kernel/init rows): total steps 158,463,660 / 440,314,451 / 1,889,923,673 /
  3,149,112,025, wall 331 / 805 / 3204 / 4999 s, RTF 20.88 / 18.27 / 16.95 / 15.88, aggregate
  MIPS 0.479 / 0.547 / 0.590 / 0.630 (per-hart 0.479 / 0.274 / 0.147 / 0.079); `smp_up` is
  62% / 52% / 59% of steps at 2/4/8 harts (full phase table in docs/performance/baseline.md).
- No binary, golden log or DTB is checked in; logs/caches are gitignored. Full-rootfs simIR
  SMP is not claimed (interpreter-bound, I-055).

## Alternatives considered

- Running one host thread per hart: non-deterministic interleavings break reproducible
  evidence/checkpoint and would duplicate the step loop; rejected for C5-SMP (future
  host acceleration would stay non-deterministic and opt-in).
- Reading mtime/timers per wall clock or per round instead of per dispatch: makes guest time
  depend on host scheduling; rejected. One tick per step attempt is the C5-BOOT I-054 contract;
  per-dispatch ticks keep it uniform under round-robin.
- A single global PLIC claimed bitmap (C5-BOOT shortcut): would let one hart complete and
  expose another hart's source; rejected in favor of per-context ownership matching QEMU.
- Per-hart private ACLINT MTIMECMP views backed by a single register (single-hart shortcut):
  rejected; QEMU has per-hart MTIMECMP and OpenSBI programs hart 1's comparator directly.
- Invalidating all LR reservations on any store (stronger coherence): diverges from QEMU's
  address-compare LR/SC behavior tested by `smp/reservation.c`; rejected.
- Hiding SMP Linux behind a built-in HSM: would diverge from OpenSBI and duplicate firmware;
  rejected (real OpenSBI v1.9 runs unchanged).

## Consequences

- `Machine` remains the one-hart fast path; `SmpMachine` is the only multi-hart execution
  loop. Hart/Bus APIs gained hartid/hart parameters and reservation hooks; RAM-only tests use
  the default no-op implementations.
- Guest suite grows to 35 binaries (34 pass + 1 expected negative) with 4 SMP guests under a
  dedicated harness; the C4/C5-BOOT guests and timing rows are unchanged.
- Linux boot gates now include both UP and SMP variants, all ignored/cached/background with
  separate cache stems (`simir-linux-init`/`simir-linux-smp-init`) so they cannot race.
- C5-PLATFORM and the H-track can rely on per-hart IRQ/PLIC/ACLINT and reservation hooks;
  remaining gaps are tracked in issue/coverage docs.
- The post-commit code review (owner request) found three follow-ups: the SMP guest harness
  stack table/done mask assumed 2 harts (I-059) and device-window atomics were undecided
  (I-060) — both **fixed in the final C5-SMP commit**: `sp = top - hartid*4096`, `SMP_HARTS`
  override with an 8-hart harness probe, and QEMU-differential parity pinned in
  `irq_devices.c` section 6; the UART multi-byte width gap discovered while probing I-060 is
  recorded as I-062 (open, P3, Linux unaffected). Reservation state lives in two places that
  a checkpoint must persist together (I-061, C5-PLATFORM).
