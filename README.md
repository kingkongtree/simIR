# simIR — learning-first RISC-V simulator (reset 2026-12-17)

Correctness first, typed design, guest-binary evidence, few docs, no release pressure.
**Current state: C5-PLATFORM checkpoint + GDB RSP leaf pushed 2026-12-22 as `14ccb8e4` (ADR 0011/0012); C6-PLATFORM `28df3df4` (C5-SMP `fdbfa4bc`; C5-BOOT 6b9c89fb, C4 194b1e1a, C3 812d1fe3, C5-BOARD pushed). X1 (real per-hart TLB ADR 0013, X1 profile Sstc/Zicntr/Zihpm **X-TIME** ADR 0015, GDB ELF symbols ADR 0016, four-track phasing ADR 0014) is committed `0ce95c4a`; X2 Svadu (**X-SVADU**, ADR 0017) is committed `46c26ade`: opt-in `--profile x2` adds `Extension::Svadu` (bit 14, bits `0x7fff`; frozen c5 `0x0eff` and X1 `0x3fff` unchanged), `menvcfg.ADUE` (bit 61, reset ADUE when Svadu, mask `0xa000_0000_0000_00f1`), `resolve_leaf` gating hardware A/D on ADUE (ADUE=0 + missing A or store missing D -> page fault without write-back, even on the debug read-only walk), DTB `svadu` for X2 only, STATE_ABI stays 2, 2 new X2 guests vs QEMU `ORACLE_X2_CPU` + checkpoint split/resume gate; frozen oracle/testkit/linux_boot unchanged. Working tree on top of `e2967e94` implements **X-AIA** (ADR 0019) and fixes I-062 (**T-UART-PARITY**): opt-in `--profile aia` appends `Extension::Smaia` (bit 15) / `Extension::Ssaia` (bit 16) (bits `0x1ffff`; c5 `0x0eff`/X1 `0x3fff`/X2 `0x7fff` unchanged), AIA indirect CSRs (`miselect/mireg/mtopei/mtopi`, `siselect/sireg/stopei/stopi`) with QEMU raw RMW + `miprio`/`siprio`, IMSIC (M/S interrupt files) and APLIC (M/S domains, MSI to IMSIC) devices, `qemu-virt-aia`/`qemu-virt-aia-1g` boards + AIA DTB (`riscv,imsics`/`riscv,aplic`, no PLIC), profile-bound checkpoints (AIA payload 1358 B, STATE_ABI 2), AIA guests + split/resume checkpoint differential vs QEMU 11.1.3 `-M virt,aia=aplic-imsic` with `ORACLE_AIA_CPU`, UART8250 QEMU multi-byte/lane parity (I-062 fixed), and a new ignored/cached Linux 7.3 LTS + OpenSBI v1.9 AIA gate (QEMU + simIR, generated AIA DTB, no PLIC markers); frozen `ORACLE_CPU`/testkit/tests/guest/linux_boot/default `qemu-virt` untouched (ADR 0018 stays committed `e2967e94`: community-follow strategy — mainline = latest active Linux LTS 7.3, reference = latest QEMU 11.2.0/11.1.4/master + dev/forked, frozen oracle QEMU 11.1.3; recorded in learn/REFERENCES.md + learn/papers/reference.md). The same working tree also implements **H-STAGE2** (ADR 0020): opt-in `--profile h` appends `Extension::H` (bit 17, bits `0x27fff`; c5/x1/x2/aia unchanged, no Smaia/Ssaia), 26 H/VS CSRs with QEMU's raw RMW and `VirtualInstruction` rules, `h_enter_trap`/`swap_hypervisor_regs` HS/VS bank switching, two-stage VS+G-stage translation (Sv39x4/48x4/57x4) with `henvcfg.ADUE`-gated VS A/D and `menvcfg.ADUE`-gated G-stage A/D, stage/VMID/space-tagged TLB + `HFENCE.VVMA/GVMA`, profile-bound H checkpoints (H payload 1443 B, STATE_ABI 2), DTB `h` extension only for H profiles, `tests/guest-h/` 4 self-checking guests + `h_guest.rs` differential vs QEMU 11.1.3 `ORACLE_H_CPU` (including checkpoint split/resume); frozen c5/x1/x2/aia/DTBs/oracles/gates unchanged. Tier 1 is complete; H-STAGE2 is in the working tree; next is **H-VIRT-IRQ / H-KVM-BOOT**; **X-CMO** conditional; A-track **A-CORAL-SPIKE / A-CORAL-IMPL / A-GPU**; T-track **T-RVFI-TRACE / T-TIMING-TEXT / T-MC-XCHECK / T-CONFIG-DOCTOR / T-RTL-LOCKSTEP / T-FORMAL / T-COSIM-BRIDGE / T-DEVICES-EXT / T-FFI**. C2 cosim bridge/adapters are Tier 4 demand-gated. Working tree also carries the NEMU A-track reference/plan assessment (OpenXiangShan/NEMU master `cfa950f2`: AME/XSAI matrix + rvt tensor + RVV/x86_64 host-SIMD mapping; patterns only, no code/dependency; A-track names/tiers unchanged; host SIMD fast paths stay HOST-ACCEL Tier 5; I-071).**
Real TLB (ADR 0013): every hart owns a private 64-set x 4-way translation cache that stores only
walk results (leaf PTE, its physical address, its shift) and never a permission/PMP/A-D verdict,
so SUM/MXR/MPRV, privilege, the required access, the final PMP check and the A/D write-back
re-run on every hit. Invalidation: `satp` in the tag, a bus epoch bumped by any store to a watched
page-table page (an unfenced PTE rewrite is never served stale), `sfence.vma` scoped by rs1
address / rs2 ASID, a PMP rule write, and a cold checkpoint restore. The cache is derived state on
`Hart` (not `State`, never serialized, no ABI change); the uncached walker stays as a
`#[cfg(test)]` golden model with a 6000-step randomized differential test, and the ignored
`simctl/tests/tlb_stats.rs` reports 0.9998/0.9999 hit rates on the real UP/SMP Linux boots.
See [ADR 0013](docs/adr/0013-real-tlb-translation-cache.md) and `track/PERF.md`.
C5-PLATFORM/D0 (ADR 0011/0012) is an own fail-closed checkpoint container (`machine::checkpoint`,
hand-written SHA-256, format v2 with 9 ordered sections `board boot devices harts memory meta
profile ram scheduler`, ELF or boot-asset identity binding, derived state excluded,
transactional restore, I-061 reservation seam fixed) with per-device codecs,
`simctl run/boot --checkpoint-in/--checkpoint-out/--checkpoint-at` (cumulative step pause;
boot identity = 160-byte asset descriptor + SHA-256) and `simctl ckpt read|verify`, plus a
zero-dependency GDB RSP wire codec & single-client loopback leaf server (`simctl debug gdb
[--checkpoint-in/out]`, same `Hart::step`): 84 registers + target.xml, debug CSR read/write,
virtual memory via read-only `debug_translate`, read-only MMIO peeks, trap signals/stop
reasons with `monitor traps|phys|virt`, RAM-only writes, address-tracked breakpoints, SMP
all-stop with real `qC` and `vCont` subset; tested against real `gdb-multiarch 17.1`. GDB
ELF symbols (ADR 0016, zero-dependency `elfsym.rs`): `.symtab`/`.dynsym` + `.strtab` and a
minimal DWARF 4/5 `.debug_line`, `--symbols FILE` layering, monitor `sym|syms|break|line`,
`qThreadExtraInfo` `sym=`/`loc=` annotations; still no `.debug_info` variables/types/
expression evaluation. V-lite (`simctl/tests/vlite.rs`) runs env-located upstream
riscv-tests rv64ui/rv64um/rv64ua (86 passed) and a 16-program controlled random differential
vs QEMU, with env-gated Spike/Sail HTIF tool probe (SKIP when absent). 470 passed Rust UTs
(+1 ignored machine helper) + 51 passed default integration tests + 19 ignored tests;
37-guest differential unchanged (plus 4 new `tests/guest-x1/` guests on `--profile x1`,
2 `tests/guest-x2/` guests on `--profile x2`, 2 `tests/guest-aia/` guests on `--profile aia`
and `tests/guest-uart-parity/`), plus 4 new `tests/guest-h/` guests on `--profile h`. KB eval updated for X-AIA ADR 0019 + T-UART-PARITY + H-STAGE2 ADR 0020.
See [ADR 0011](docs/adr/0011-checkpoint-container.md),
[ADR 0012](docs/adr/0012-gdb-rsp-leaf.md) and
[ADR 0016](docs/adr/0016-gdb-elf-symbols.md).
X1 profile (ADR 0015): opt-in `--profile x1` adds Sstc + Zicntr + Zihpm on top of the frozen
c5 oracle (`rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm`, bits 12/13 appended,
c5 stays `0x0eff`): `isa::csr::lookup_profile` (cycle/time/instret, hpmcounter3..18,
mhpmcounter3..18, mhpmevent3..31, stimecmp), `State` profile/stimecmp/sampled `time` +
PMU storage words (`STATE_ABI` 2; ABI-1 checkpoints fail closed), `Bus::time()` from ACLINT
`mtime`, derived STIP + `menvcfg.STCE`, DTB `sstc/zicntr/zihpm`, PMU storage-only.
Phasing in [ADR 0014](docs/adr/0014-h-aia-x-t-phasing.md); community-follow strategy and
top-down H/X/A/T re-phasing in [ADR 0018](docs/adr/0018-community-follow-strategy-and-rephasing.md)
(mainline = latest active Linux LTS 7.3, reference = latest QEMU 11.2.0/11.1.4/master and
dev/forked, frozen oracle QEMU 11.1.3 unchanged; recorded in
[learn/REFERENCES.md](learn/REFERENCES.md) and [learn/papers/reference.md](learn/papers/reference.md)).
See [ADR 0015](docs/adr/0015-x1-oracle-profile-sstc-zicntr-zihpm.md).
X2 profile — Svadu (ADR 0017, committed `46c26ade`): opt-in `--profile x2` appends `Extension::Svadu`
(bit 14; `rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu`, bits `0x7fff`;
c5 `0x0eff`/X1 `0x3fff` unchanged). `menvcfg.ADUE` (bit 61, reset ADUE when Svadu, X2 mask
`0xa000_0000_0000_00f1`) gates hardware A/D updates in `resolve_leaf`: ADUE=0 faults without
write-back if A is clear (or a store's D is clear), including the debug read-only walk;
ADUE=1 keeps the frozen behaviour; DTB advertises `svadu` for X2 only; STATE_ABI stays 2
(X2 profile is bound in the profile section, mixed restore fails closed). Pulled ahead of
AIA/H-STAGE2 by owner decision (ADR 0014 addendum; re-phased to X-AIA/H-STAGE2 by ADR 0018);
the H remainder (`henvcfg.ADUE`, two-stage/G-stage A/D) is delivered in H-STAGE2 (ADR 0020). See
[ADR 0017](docs/adr/0017-x2-svadu-profile.md) and
[ADR 0020](docs/adr/0020-h-stage2-profile-hs-vs-two-stage-hfence-gstage-ad.md).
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
the canonical interpreter (no JIT; the real TLB of ADR 0013 cut the cold UP/SMP boots 3.17x/2.90x
with byte-identical logs, and full-rootfs unpack is still interpreter-bound, I-055), so it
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
**C5-SMP** (pushed 2026-12-21), **C5-PLATFORM** (checkpoint + GDB RSP leaf, pushed
`14ccb8e4`; ADR 0011/0012). All fast paths (DMI-style
direct memory, JIT, fast fetch/memory, ...) remain **host acceleration** in
[track/HOST-ACCEL.md](track/HOST-ACCEL.md) and are deferred; the C4/C5 QEMU oracle is frozen
to testkit::ORACLE_CPU (H and QEMU-default extras off; PMP 16/2-bit/54, priv v1.12; guest +
Linux markers enforce it). Rust tests in the current tree (working tree on `e2967e94`: X-AIA,
T-UART-PARITY and H-STAGE2 on top of X2 `46c26ade` and X1 `0ce95c4a`):
470 passed UTs (+1 ignored machine helper) + 51 passed default integration tests + 19
ignored tests (6 Linux gates + 1 X1 Linux gate + 1 AIA Linux gate + 6 perf measurements +
2 tlb_stats + 1 qsd e2e + 1 chardev probe); guest differential:
37 binaries (36 pass + 1 expected negative) vs QEMU 11.1.3 plus 4 X1 guests vs
`ORACLE_X1_CPU`, 2 X2 guests vs `ORACLE_X2_CPU`, 2 AIA guests vs `ORACLE_AIA_CPU`, the
UART parity guest, and 4 H guests vs `ORACLE_H_CPU`; KB eval min 1.0; fmt/clippy/tests/KB run by
scripts/check.sh. Learn
the code in [learn/code/](learn/code/README.md); timing data and simulator cost KPIs (RTF,
MIPS, step factor, SMP hart-count and phased full-Linux-boot scaling) in
[track/PERF.md](track/PERF.md);
board/boot/Linux/SMP design in
[docs/architecture/board-machine.md](docs/architecture/board-machine.md).
Not a beta, no release/tag, no performance/security claims.
Start here:
1. [PLAN.md](PLAN.md) — one-page plan, reviewed decisions, cycles, working rules.
2. [STATUS.md](STATUS.md) — current cycle (working tree X-AIA ADR 0019 + T-UART-PARITY I-062 fixed + H-STAGE2 ADR 0020 on top of committed ADR 0018 `e2967e94`, X-SVADU `46c26ade` / X-TIME `0ce95c4a`, pushed C5-PLATFORM `14ccb8e4` / C6-PLATFORM `28df3df4`; direction verdict: continue; Tier 1 complete; next = H-VIRT-IRQ), open risks.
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
Workspace: src/rust (isa, ir, hart, fabric, timing, machine, testkit, simctl). Each crate
keeps its `.rs` files in a layered module tree directly under the crate directory (no
nested `src/`; Cargo `[lib] path = "lib.rs"` / simctl `[[bin]] path = "main.rs"`). C5-BOARD adds
`machine::board::BoardSpec`, board memory/device injection and `--board`; C5-BOOT adds the
fabric crate (ACLINT/PLIC/UART/RTC/syscon), `machine::boot`/`dtb` and `simctl boot`;
C5-SMP adds `BoardSpec::harts`/`with_harts`, `SmpMachine`, per-hart devices/reservations,
`--harts` and `boot smp`; C5-PLATFORM adds `machine::checkpoint`/`sha256`/`identity`,
`devices::codec`, `simctl::rsp`/`gdb` and `run/boot --checkpoint-*`/`ckpt`/`debug gdb`;
D0 adds `boot` asset identity (format v2), `hart` debug CSR/translate seams, `Memory::debug_read`,
gdb target.xml/84 registers/trap stops/SMP all-stop and `simctl/tests/vlite.rs`.
Linux boot gates use external assets via `SIM_LINUX_FW/KERNEL`
(+`INITRD` for full L2/L3); run ignored gates in the background, see
docs/architecture/board-machine.md. All fast paths are tracked as host acceleration
(track/HOST-ACCEL.md), deferred. Guest sources: tests/guest. Code walkthroughs: learn/code/.
Docs: docs/architecture. Old evidence-heavy tree and legacy core are in git history only
(61c708eb, 796a6b4c); drafts go to ignored .stage/. Decisions (2026-12-17): 12 h/week; B/PMP
in scope (B C3, PMP enforcement C4); no OOO rush; LLVM/MLIR beyond oracle but never CPU
execution IR; ARMv9/RISC-V security/H and AI/NPU/cosim pre-embedded as interfaces and staged
tracks; internal binary + human-readable text render.
