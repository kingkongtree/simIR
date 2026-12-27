# Core, system, runtime: hart, privilege, MMU/TLB, devices, boot, checkpoint, GDB

- Crates: [hart](../../src/rust/hart/lib.rs), [machine](../../src/rust/machine/lib.rs),
  [fabric](../../src/rust/fabric/lib.rs), [devices](../../src/rust/devices/lib.rs), the
  runtime half of [simctl](../../src/rust/simctl/main.rs).
- Decisions: ADR 0004 (privilege/MMU/PMP), 0005 (boot + Linux), 0006 (SMP), 0011 (checkpoint),
  0012/0016 (GDB), 0013 (TLB), 0015/0017/0019/0020/0021 (profiles).
- Gap list: [docs/ISA.md](../ISA.md).
- Scope: this file is the design and the read/modify guide; the IR/events/timing side is
  [isa-ir.md](isa-ir.md), the board descriptor and Linux-gate text is
  [board-machine.md](board-machine.md).

## 1. Hart step: one call, end to end
- Modules: [lib.rs](../../src/rust/hart/lib.rs) ->
  [memory/bus.rs](../../src/rust/hart/memory/bus.rs) ->
  [arch/trap.rs](../../src/rust/hart/arch/trap.rs) ->
  [arch/state.rs](../../src/rust/hart/arch/state.rs) ->
  [arch/csr.rs](../../src/rust/hart/arch/csr.rs) ->
  [execution/hart.rs](../../src/rust/hart/execution/hart.rs) ->
  [execution/observe.rs](../../src/rust/hart/execution/observe.rs) ->
  [execution/exec.rs](../../src/rust/hart/execution/exec.rs)
- The hart is the only place that decides retire vs trap.

Source: [`Hart::step`](../../src/rust/hart/execution/hart.rs),
[`Exec`](../../src/rust/hart/execution/exec.rs),
[`State::enter_trap`](../../src/rust/hart/arch/csr.rs).
```
Hart::step(&mut bus) -> StepOutcome
  pc = state.pc
  fetch parcels through fetch_parcel (MMU walk + PMP; 16-bit granularity, a 32-bit
    instruction at pc%4==2 may straddle a page; upper-parcel fault ->
    InstructionAccess tval=pc+2, mepc=pc)
  decode -> profile check (Profile::allows; illegal, tval = raw encoding)
  execute: data accesses through translate_data/read_data/write_data (or exec_atomic)
  Exec::Next(next)  -> state.pc = next; tick(true); Retired
  Exec::Trap(trap)  -> State::enter_trap (medeleg delegation); tick(false); Trapped
```
Why the order matters: fetch faults are reported before decode; decode/profile faults
before any state change; execute returns a trap without touching pc/trap CSRs; only step
commits pc and counters. This keeps traps precise (mepc = faulting instruction PC, no
partial write). `step_observed` is the same flow with an active Observation emitting
Fetch -> data access -> Commit/Trap events ([isa-ir.md §6](isa-ir.md)); the plain path
constructs no events. WFI stays a NOP; interrupts are checked before fetch (§6).
- `State` is plain data: pc, x[32], f[32], mode, misa, mstatus, fcsr, mtvec/stvec
  and the S/M/H CSR set, mepc/mcause/mtval, mscratch, mcountinhibit, cycle/instret,
  reservation (VA, PA, width, value), epc_mask (IALIGN: ~1 with C, ~3 without), hartid,
  and profile-gated fields (`sstc` time/PMU/stimecmp, `aia` select/priority tables, `hypervisor`
  fields, `hypervisor-aia` H-AIA state: `hgeip`/`hvien`/`hvip`/`hvictl`/`vsie`/`vsiselect`/
  `hviprio`/`geilen`, and `rvv`/`rvv-fp` vector state: 32 x 16 B registers plus
  `vl`/`vtype`/`vstart`/`vxrm`/`vxsat`).
  read_x/write_x enforce x0=0. No host clock, randomness, env, paths or device knowledge in
  hart; time is an explicit input (`Bus::time()`, sampled at the step boundary).
- `tick(retired)`: cycle increments unless mcountinhibit.CY; instret only on retired
  instructions unless mcountinhibit.IR; trap attempts increment cycle only.
- The `Bus` trait stays small: `fetch_half`, `read`, `write`, `memory_attrs`,
  `irq_lines(hart)`, `time()`, `set_reservation`, `write_pte`. `BusError {Unmapped,
  BadAccess}` maps to access faults; machine implements it, future fabric extensions do not
  change execute.

## 2. Execute families and error mapping
Modules: [execution/exec.rs](../../src/rust/hart/execution/exec.rs),
[arch/trap.rs](../../src/rust/hart/arch/trap.rs),
[isa/syntax/decode.rs](../../src/rust/isa/syntax/decode.rs).
execute() takes typed Instruction + pc + &mut Bus, returns Exec (Next/Trap); it never
touches memory except through Bus, and faults return before destination writes.
- Integer upper/immediate/register ops (wrapping, 32-bit ops mask 5 and sext32); control
  (jal/jalr/branches); loads/stores by LoadKind width+extension; M div/rem with RISC-V edge
  cases (div-by-0 = -1, INT_MIN/-1 = INT_MIN); A LR/SC/AMO (reservation match + cmpxchg-like
  SC, old-value sign-extension, AMO emits Load then Store events); F/D via isa::fp with
  NaN-boxing (unboxed f32 operand reads canonical qNaN) and FS gating; B pure wrapping ops;
  CSR (read old with existence/priv check, conditional write — no write when csrrs/c rs1=x0
  or csrrsi/ci zimm=0 — then rd = old; any CsrError -> illegal trap tval = raw); fence/wfi
  no-op; ecall/ebreak/mret/sret.
- Vector (`rvv`/`rvv-fp` profiles): `mstatus.VS` gates vector CSRs/instructions; typed
  `VectorInsn` dispatch in [execution/vector.rs](../../src/rust/hart/execution/vector.rs)
  covers `vset*`, integer/fixed-point/mask/permute/reduction ops, and unit/strided/
  indexed/segment/fault-only-first memory ops. Element accesses go through the same
  read/write path (typed Access events), traps are precise with `vstart` committed, and
  commits are ordinary Commit events with vector effects. `rvv-fp` adds full V FP
  execution via integer-only scalar helpers in
  [vector_fp.rs](../../src/rust/isa/extensions/vector_fp.rs) (see
  [vector/vector_fp.rs](../../src/rust/hart/execution/vector/vector_fp.rs)), with FS/VS
  gating, dynamic `frm` validation, fflags accrual and NaN-boxed scalar moves.
- Trap mapping: 0 fetch pc misaligned (IALIGN=32 only); 1 instruction access (incl. RVC
  upper parcel, tval=pc or pc+2); 2 illegal (reserved encoding, profile disallows, FS=0
  FP/FP-CSR, bad CSR); 3 breakpoint (tval=pc); 4/6 LR vs SC/AMO misaligned; 5/7 load/store
  access; 8/9/11 ecall U/S/M; 12/13/15 page faults (MMU); 20/21/23 instruction/load/store
  *guest-page* faults (G-stage, H); 22 virtual instruction (H). Alignment faults win over
  page faults for LR/SC/AMO at an unmapped misaligned VA
  ([trap_matrix.c](../../tests/linux/workloads) pins this).
- Invariants to preserve: no rd write before fault; trap entry ordering; x0; PC commit only
  in step; profile gating after decode; no platform knowledge/timing in hart; events are
  optional and read-only. When a behaviour feels wrong, compare the same ELF on QEMU with
  the exact flags in [tests/linux/workloads](../../tests/linux/workloads) before touching
  exec.

## 3. Privilege lattice, traps and delegation
Modules: [arch/csr.rs](../../src/rust/hart/arch/csr.rs),
[arch/state.rs](../../src/rust/hart/arch/state.rs),
[isa/metadata/csr.rs](../../src/rust/isa/metadata/csr.rs).
U < S < M. `State::enter_trap`
([arch/csr.rs](../../src/rust/hart/arch/csr.rs)): read target (mtvec/stvec) and delegation
(medeleg only when the source is U/S and the cause bit is set; M never delegates); save
source mode in MPP/SPP, old MIE/SIE in MPIE/SPIE, clear MIE/SIE, set mepc/sepc,
mcause/scause, mtval/stval, mode=target, pc=base (sync exceptions always use BASE & !3;
vectored mode applies BASE+4*code for interrupts). Trap entry does NOT clear MPRV (spec;
the guest harness must). Return: mret legal only in M; sret in M and S (TSR blocks in S);
both restore MIE/SIE and target privilege and clear MPRV when the target is not M.
- H extension adds HS/VS views. With V=1 the active privilege is VS: `vs*` CSRs
  (`vsstatus`, `vstvec`, `vsepc`, `vscause`, `vstval`, `vsatp`, `vsie`/`vstip`/`vssip`)
  shadow the S-mode state and `hstatus` carries `SPV`/`SPVP`/`GVA`/`VTVM`/`VTW`/`VTSR`.
  `hedeleg`/`hideleg` delegate exceptions/interrupts from VS to VS; undelogated traps
  route to HS (`stvec`/`scause`/`stval` with `hstatus` update). Trap entry records
  `htval` (GPA for guest faults, shifted right by 2) and `htinst`, sets the VS or HS
  target vector and swaps the bank; `mret`/`sret` restore V and the saved privilege.
  G-stage faults use causes 20/21/23; guest CSR/counter accesses raise
  `VirtualInstruction` (cause 22). Pending virtual interrupts come from `mip`/`hideleg`
  (`h_pending_interrupt`), including the derived VS timer interrupt; with `hypervisor-aia` they
  also include `hvip & hvien & !hideleg & vsie` and the selected guest file line
  (`vs_pending_mask`/`vsirq_pending`), and a VS-mode `hvictl.VTI` makes S interrupt CSR
  accesses fault even on read.
- H-AIA (ADR 0021, `hypervisor-aia`): `hstatus.VGEIN` (6-bit) selects an IMSIC guest interrupt
  file; `hvien`/`hvip`/`hvictl`/`hviprio1/2`/`hgeie`/`hgeip` and the VS indirect CSRs
  (`vsiselect` 0x250, `vsireg` 0x251, `vstopei` 0x25c, read-only `vstopi` 0xeb0) are
  gated on `H && (Smaia||Ssaia)` / `H && Ssaia` and absent on `hypervisor`; `stopi`/`mtopi` are
  read-only. Raw `(new_val, wr_mask)` RMW returns an `AiaOutcome` (`Done`, `Imsic{virt,
  vgein}` or `Vstopi`) that [exec.rs](../../src/rust/hart/execution/exec.rs) dispatches to `Bus::imsic_rmw` (guest file) or the
  local `VSTOPI` path (`h_aia_vstopi_value`, VTI injection then TOPEI/IPRIOM/default
  priority); `h_aia_xlate_vs` maps VS-mode `SISELECT`/`SIREG`/`STOPEI` to the VS forms;
  errors are `VirtualInstruction` when V=1 and virt/VTI make the register inaccessible,
  else `IllegalInstruction`. `sgeip_bit` = `hgeie & hgeip`.
- mstatus: MIE/SIE/MPIE/SPIE/MPP/SPP/FS/MPRV/SUM/MXR/TVM/TW/TSR; FS states 0..3 with SD
  read-derived; writing fflags/frm/fcsr sets FS=Dirty; FS=0 makes FP and FP-CSR access
  illegal. misa is WARL (write accepted, value fixed; B derived only from Zba+Zbb+Zbs).
- CSR gating lives in hart, not the decoder:
  - existence via `isa::csr::lookup` (frozen `base` table) or `lookup_profile` (`sstc`/`svadu`/
    `aia`/`hypervisor`/`hypervisor-aia` appends);
  - privilege predicates follow QEMU: counters readable in M, in S with the mcounteren bit,
    in U with mcounteren + scounteren; TVM blocks satp/sfence.vma in S; TW blocks wfi;
    debug CSR reads bypass count predicates but keep RO/WARL;
  - unknown/RO/priv violations return CsrError -> illegal trap; no silent no-ops.
- MPRV/SUM/MXR are guest-tested through effective privilege
  ([mmu_perms.c](../../tests/linux/workloads)): MPRV=1/MPP=S/U
  data accesses translate with that effective mode; SUM=0 faults on U=1 pages; MXR=1 lets a
  load from an X-only page succeed while stores still fault.

## 4. MMU, PMP and the real TLB
Modules: [memory/mmu.rs](../../src/rust/hart/memory/mmu.rs),
[memory/tlb.rs](../../src/rust/hart/memory/tlb.rs),
[memory/pmp.rs](../../src/rust/hart/memory/pmp.rs).
- Translation:
  - modes Sv39/Sv48/Sv57; checked walk; canonical VA; PTE reserved bits; superpages;
  - R|W|X leaf PTEs are legal — only V|W|X without R is reserved
    (pinned by [mmu_wx.c](../../tests/linux/workloads));
  - page-table reads/writes are S-mode-privilege physical accesses subject to PMP; a failed
    PTE write -> page fault, a failed PTE read -> access fault (QEMU parity);
  - satp modes: Bare/Sv39/48/57; an unsupported mode -> illegal.
- Hardware A/D:
  - `base`/`sstc`: always update (QEMU svadu=false behaviour);
  - `svadu` (ADR 0017): `menvcfg.ADUE` gates it in `resolve_leaf` — ADUE=0 with a missing A
    (or a store missing D) -> PageFault (12/13/15, tval=VA) without write-back; the check
    runs before `update_ad` and before the debug read-only walk exemption;
  - `hypervisor` (ADR 0020): `henvcfg.ADUE` + `menvcfg.ADUE` gate VS-stage A/D; `menvcfg.ADUE` alone
    gates G-stage;
  - `sv` (ADR 0048): `menvcfg.ADUE` is read-only zero and hardware A/D is off with Svade;
    Svpbmt PBMTE gates leaf PTE PBMT (two-stage VS additionally needs `henvcfg.PBMTE`);
    Svvptc needs no fence after an invalid-to-valid PTE; `sinval.vma` shares SFENCE.VMA
    invalidation while the two Svinval ordering fences do not drop TLB entries.
- Two-stage translation (`hypervisor` profile, ADR 0020):
  - VS-stage Sv39/48/57 rooted at `vsatp` under V=1 (else `satp`), then G-stage
    Sv39x4/48x4/57x4 rooted at `hgatp` (VMID, 11-bit root index);
  - every VS PTE access translates through G-stage;
  - `MmuFault {two_stage, indirect, guest_phys}` maps G-stage faults to 20/21/23 with
    `htval = PTE_GPA >> 2` and `htinst = 0x3000` (indirect); direct VS faults are 12/13/15
    with htval=0;
  - background MPRV+MPV walks use vsatp + hgatp.
- TLB (ADR 0013): per-hart 64-set x 4-way, Fibonacci-hashed, caching only
  the *walk result* (leaf PTE value, PTE's physical address, leaf shift) — never a verdict.
  SUM/MXR, U-bit, access kind, final PMP check and A/D gating re-run on every hit through
  the same `resolve_leaf`, so nothing needs an invalidation hook. Invalidation: (1) a store
  to any watched page-table page bumps a bus epoch (stricter than QEMU: unfenced PTE
  rewrites are never served stale); (2) capacity (a level-L leaf ignores low L*9 VPN bits,
  one probe set per possible leaf level); (3) `SFENCE.VMA` scoped by rs1/rs2 (x0 = all);
  (4) a PMP rule write; (5) checkpoint restore (derived state, never serialized).
  `Bus::write_pte` deliberately does not bump the epoch and refreshes every slot holding
  that PTE address. H widens the tag to `TlbStage {Host, Guest, GStage}` + space/ASID/VMID;
  V=1 SFENCE.VMA targets VS entries; `HFENCE.VVMA` scopes current VMID by GVA/ASID;
  `HFENCE.GVMA` by GPA/VMID (rs2=x0 = all). Evidence: uncached walker kept as a
  `#[cfg(test)]` golden model + 6000-step randomized differential (bit-identical results
  and memory image); Linux gates replay byte-identical serial logs at 2.90-3.17x speed.
- PMP: frozen oracle geometry 16 entries, 2-bit granularity, 54 address
  bits. TOR/NA4/NAPOT, first-match, default deny for S/U, partial-overlap deny (an 8-byte
  access overlapping a stricter entry fails even if a later entry would allow), locked
  entries trap M writes (store) but allow M loads, MPRV and page-walk checks. PMP-vs-PTE
  priority: both must allow.

## 5. Machine, memory and the harness boundary
Modules: [machine/runtime/machine.rs](../../src/rust/machine/runtime/machine.rs),
[machine/platform/memory.rs](../../src/rust/machine/platform/memory.rs),
[machine/load/elf.rs](../../src/rust/machine/load/elf.rs).
- `Machine` { hart, memory, board, profile, steps, traps } runs one ELF; `SmpMachine` owns
  N harts (1..=MAX_HARTS=8) sharing one `Memory` with a deterministic cooperative
  round-robin: each dispatch ticks the platform clock once, runs one hart step, counts
  steps as dispatches and sums traps; any hart's terminating test-exit ends the run. No
  host threads, wall clock or SMT — the same program always interleaves identically.
  `BootMachine` keeps `Machine` for 1 hart and `SmpMachine` for N>1; boot harts start at
  the firmware entry (a0=hartid, a1=DTB, a2=fw_dynamic_info), bare harts at the ELF entry
  with a0=mhartid. `timing` stays single-hart.
- Memory: sparse `BTreeMap<page_base, 4 KiB page>`,
  unallocated in-RAM reads return 0 (QEMU zero-RAM parity, needed for BSS/kernel);
  accesses outside board RAM -> Unmapped; widths 1/2/4/8 LE, ordinary unaligned byte-wise;
  `memory_attrs` marks devices device, everything else RAM. TestExit (from BoardSpec):
  one 4-byte write at base records 0x5555 pass / 0x3333 fail (high-16 = code); unknown
  statuses ignored like QEMU; any other write (including RAM-crossing stores) is BadAccess
  before modifying RAM; fetches rejected.
- Cross-hart LR/SC: every store (normal/AMO/SC) invalidates any hart reservation
  whose physical range overlaps the written range; SC succeeds only when the hart's own
  reservation matches, the Memory slot is still valid and the current value equals the
  LR-observed value (QEMU `trans_rva.c` parity); a store to an unrelated address does not
  invalidate. Device-window atomics retire through the device path; unmapped LR faults
  cause 5, AMO cause 7.
- ELF loader: ELF64 LE EM_RISCV; PT_LOAD only (paddr if non-zero else
  vaddr), zero-fill BSS; typed `ElfError`, no relocations/dynamic linking/symbols.
- Exit/error policy: recoverable guest faults are Traps; host/config/IO failures are typed
  runtime errors; invariant violations are bugs to fix; no panics reachable from
  guest/CLI paths. simctl CLI exit codes: 0 pass, 1 guest fail, 2 usage/ELF/config/restore
  failure, 5 timing internal.

## 6. Devices, interrupts and time (fabric + devices)
Modules: [fabric/device/route.rs](../../src/rust/fabric/device/route.rs),
[devices/interrupt/](../../src/rust/devices/interrupt/mod.rs),
[devices/serial/uart8250.rs](../../src/rust/devices/serial/uart8250.rs),
[devices/timer/goldfish_rtc.rs](../../src/rust/devices/timer/goldfish_rtc.rs),
[hart/arch/csr.rs](../../src/rust/hart/arch/csr.rs).
The hart has no device knowledge. `Bus::irq_lines(hart)` returns four levels
(msip, mtip, meip, seip); `machine::Memory` computes them after `tick` runs before each
dispatch (1 tick = 100 ns in boot; the boot clock must stay 1 tick/step or Linux stalls in
timekeeping). Time is data on Memory, never host time or an env switch.
- ACLINT: per-hart MSWI at `+4*h`, per-hart MTIMECMP at `+0x4000+8*h`, shared mtime at
  `+0xbff8`, 10 MHz; reads side-effect-free.
- PLIC: `Plic::new(sources, 2*harts)`; context `2*h` is hart h M, `2*h+1` S. Level-gated
  sources; claim returns the highest-priority pending enabled source above threshold and
  records a single owner; while owned it is not pending/claimable elsewhere; only the
  owner's complete releases it (re-pending while the level is high).
- UART8250: 8-bit 16550 registers (DLAB/IER/IIR/LSR/MCR/SCR), TX captured into Memory's
  serial buffer, RX queue, THRI/RDA levels; 1/2/4/8-byte accesses match the QEMU
  `serial-mm` piece/lane rules (ADR 0019). Goldfish RTC: ns counter,
  alarm/IRQ, 4-byte regs.
- CSR interrupt contract:
  - mideleg mask 0x666; mie write mask 0xffff_ffff_ffff_0aaa;
  - `mip` = software bits OR hardware lines; sie/sip are views under mideleg;
  - `pending_interrupt` follows QEMU 11.1.3 ordering: all non-delegated (M-level) bits
    first, then delegated (S-level), lowest cause within each group; M-level enabled by
    mstatus.MIE below M, S-level by sstatus.SIE below S or in S;
  - a taken interrupt emits a Trap event with no fetch, cause = (1<<63)|code, vectored tvec
    BASE+4*code.
- Accelerator domain (ADR 0036, ADR 0037): on `virt-accel`, `Memory` owns an optional
  accelerator slot at `0x0010_2000` backed by `accel::NpuDevice` (mailbox registers,
  bounded command queue, ITCM/DTCM via `fabric::Tcm`, 8-lane integer MAC, plus additive
  matrix tile registers/commands: 16 `mt` tiles, INT8/BF16/FP32 soft-float GEMM,
  transpose, 2D DTCM streaming). Each dispatch calls one device quantum before the hart
  step and the same tick pumps two-phase DMA; accelerator events drain to the observer
  before the hart step. MMIO is 4-byte only; non-RAM TCMs are not CPU-addressable; faults
  latch an error code until reset/W1C. L2 `semantic` enables runtime-probed `hostsimd`
  integer kernels for `VecMac` and INT8 `MatMul` (ADR 0038) with scalar fallback; the
  derived backend is not checkpoint state and leaves events/traces unchanged.
- SIMT domain (ADR 0039): on `virt-simt`, `Memory` owns an optional SIMT slot at
  `0x0010_3000` backed by `simt::SimtDevice` (mailbox registers, bounded command queue,
  one 8-lane lockstep warp over fixed `vec_mac`/`dot_reduce` kernels, device-local shared
  memory via `fabric::Tcm`, two-phase DMA). Each dispatch calls one device quantum before
  the hart step and the same tick pumps two-phase DMA; SIMT events drain before the hart
  step under `DomainTag::accelerator(1)`. MMIO is 4-byte only; shared memory is not
  CPU-addressable; faults latch an error code until reset/W1C.
- Timer and interrupt-file extensions:
  - `sstc`: derived STIP (`sstc && menvcfg.STCE && time >= stimecmp`) — masked off M-mode mip
    while STCE=1, cleared when STCE falls;
  - AIA (ADR 0019): IMSIC (per-hart M/S 4 KiB pages, eidelivery/eithreshold/eie/eip, MSI
    write at page offset 0, topei claim-on-write) and APLIC (M domain + S child, MSI
    delivery, delegation, `xmsicfgaddr` lock); external interrupt priority M=16/S=19, lowest
    value then lowest cause;
  - `hypervisor-aia` (ADR 0021): the S-level IMSIC grows `1 + guests` pages per hart; guest pages
    drive `hgeip` lines (`GuestLines`/`guest_lines`) that feed `sgeip_bit` and derived
    VSEIP; `Bus::imsic_rmw` takes `virt`/`vgein` and serves the selected guest file;
    `IrqLines` carries `hgeip`.

## 7. Boot path (machine/load)
Modules: [machine/load/boot.rs](../../src/rust/machine/load/boot.rs),
[machine/load/dtb.rs](../../src/rust/machine/load/dtb.rs),
[machine/load/fdt.rs](../../src/rust/machine/load/fdt.rs).
Assets are external, never committed (fw_dynamic.bin OpenSBI v1.9, Linux Image, initrd;
env `SIM_LINUX_FW/KERNEL/INITRD`). `prepare_boot` validates and computes
`BootLayout::virt` (firmware at RAM base, fw_dynamic_info page below the kernel,
kernel +0x200000, initrd at kernel + min(ram/2, 512 MiB), DTB at align_down(ram_end -
dtb_size, 2 MiB)); fit/overlap/alignment/overflow fail closed (`BootError`).
The DTB builder builds a deterministic
FDT v17 from BoardSpec+BootLayout+bootargs
(root/memory/cpu@0..N-1 + cpu-intc + cpu-map/chosen/soc nodes); N=1 is byte-identical to
the single-hart tree, tests pin the FNV golden, QEMU accepts the same tree via -dtb.
`BootMachine::new` loads firmware/kernel/initrd/DTB/48-byte fw_dynamic_info (version 2,
magic OSBI, next_addr=kernel, next_mode=S), hart starts in M at the firmware entry with
a0=0, a1=DTB, a2=info; no MROM reset vector is modelled. OpenSBI runs (banner, PMP, timer)
and enters S at the kernel; Linux unpacks initramfs and prints Run /init — the gate stops
there (L2 boot-conformance, not userspace). `BootMachine::run` returns serial output +
typed `BootStop {Marker, Forbidden, Exit, MaxSteps, Checkpoint}` and scans serial
incrementally only when new bytes arrive. Gate rules and cache discipline:
[board-machine.md](board-machine.md) + [cli-config-testing.md](cli-config-testing.md).

## 8. Checkpoint container (machine::checkpoint, ADR 0011)
Modules: [machine/state/checkpoint.rs](../../src/rust/machine/state/checkpoint.rs),
[machine/build.rs](../../src/rust/machine/build.rs),
[simctl/tests/checkpoint_cli.rs](../../src/rust/simctl/tests/checkpoint_cli.rs).
All integers LE. 140-byte header (magic `SIMIRCHK`; FORMAT_VERSION 2; STATE_ABI 2 since
ADR 0015; DEVICE_ABI 1; flags/reserved must be 0; exactly 9 sections; payload length;
32-byte build artifact id; 32-byte image identity digest; 32-byte payload SHA-256) +
sections in canonical key order `board boot devices harts memory meta profile ram
scheduler`, each framed `key_len + key + codec_version + len + data`. `parse` rejects
before touching any state: truncation, magic, version/ABI, nonzero flags, section
count/length/checksum, missing/unknown/out-of-order sections, trailing bytes. Hand-written
SHA-256 keeps core crates zero-dependency.
- Identity binding: build artifact id comes from
  [machine/build.rs](../../src/rust/machine/build.rs) (hashes manifests,
  lockfile, every source file in canonical order) — a checkpoint from another build fails
  closed (`ArtifactMismatch`); `simir --version` prints profile/artifact/source for
  diagnostics; no runtime env override. `boot` section: ELF machines store `[0] + sha256
  (ELF)`; boot-loaded machines store `[1] + 160-byte descriptor` (per-asset len+sha256 over
  firmware/kernel/initrd/DTB), header digest = `SHA-256("simir-boot-v1\0" || descriptor)`;
  mismatch = `BootMismatch`; bootargs are layout-derived.
- What is serialized: harts (count + `State::encode_checkpoint`, validated against
  profile/hartid); devices (per-model typed codec, product state only); memory (clock
  policy, kernel stats, per-hart bus reservation table); ram (allocated 4 KiB pages only);
  scheduler (kind, steps, traps, next_hart; kind must match, cursor < harts); board;
  profile (legacy 4-byte low word, or 8 bytes when an appended profile sets bits above 31;
  mismatch = `ProfileMismatch`, ADR 0048). Derived state is never serialized: PLIC
  cached outputs/routes recomputed on restore without emitting input writes, registration
  tables rebuilt, RAM holes read 0; the TLB is derived and restores cold. Host-backed
  devices, shared RAM backings and IR frontends refuse (`Unsupported`). H adds a V byte +
  27 u64 (217 B) and the shared S-mode `senvcfg` word (8 B, ADR 0022), so the H payload is
  1451 B (base/sstc/svadu 1226 B, AIA 1358 B) with satp/vsatp/hgatp mode and `senvcfg` mask
  validation; for `H && Ssaia` an H-AIA section appends 106 B (`vsiselect` u16,
  `hvictl`/`hvien`/`hvip`/`vsie`/`hgeip` u64 LE, 64-byte `hviprio`), making the `hypervisor-aia`
  payload 1689 B with fail-closed `InvalidAiaSelect`/`InvalidHInterrupt`/
  `InvalidAiaPriority`/`InvalidSenvcfg` decode (`geilen` stays derived); profile binding
  refuses cross-profile restore (exit 2). The `rvv` profile appends 512 B of vector
  registers plus 6 u64 CSR words (48 B; payload 1786 B) with fail-closed `InvalidRvv*`
  decode and `mstatus.VS` bits; `rvv-fp` reuses that section (scalar FP state is already in
  base hart state) and `rvv`/`rvv-fp` checkpoints reject each other; earlier profile
  payloads stay unchanged. Boards with an accelerator append one length-prefixed versioned
  (`ACCEL_STATE_VERSION=2`) payload inside the devices section (device count includes it
  only then) carrying queue, timeline, staging/error/done, counters, both TCM snapshots and
  matrix tile state; container layout and `STATE_ABI` stay unchanged, old board bytes stay
  identical, and v1/corrupt/cross-board/profile restore fails closed. Boards with a SIMT
  domain append one length-prefixed (`SIMT_STATE_VERSION=1`) payload after the accelerator
  payload, carrying queue, timeline, staging/error/done, counters and the shared-memory TCM
  snapshot; corrupt/cross-board/profile restore fails closed.
- Both the architectural reservation (harts) and the bus table (memory) are saved
  and cross-checked (`ReservationMismatch`): bus Some requires a matching CPU (pa, width);
  bus Some + CPU None rejects; bus None + CPU Some is accepted (a remote store may clear
  only the bus table).
- Restore is transactional: decode/validate everything, build a `PreparedMemory`, commit
  only when every check passes; a failed restore leaves registers, devices, RAM,
  reservations and counters untouched (pinned by the checkpoint UTs).
- CLI: `run|boot --checkpoint-in/--checkpoint-out/--checkpoint-at N`; `--checkpoint-at` is
  an absolute cumulative step count (pause at N saves and exits 0; already-past restores
  pause immediately); `ckpt read|verify`. Acceptance gate
  [simctl/tests/checkpoint_cli.rs](../../src/rust/simctl/tests/checkpoint_cli.rs):
  paused+resumed final checkpoint byte-identical to an uninterrupted run, single-hart and
  2-hart SMP (cursor pinned mid-cycle), boot pause/resume; no QEMU savevm oracle. Real
  Linux checkpoint-at-150M -> resume evidence: gitignored `evidence/log/`.

## 9. GDB RSP leaf (simctl/debugger, ADR 0012/0016)
Modules: [simctl/debugger/rsp.rs](../../src/rust/simctl/debugger/rsp.rs),
[simctl/debugger/gdb.rs](../../src/rust/simctl/debugger/gdb.rs),
[simctl/debugger/elfsym.rs](../../src/rust/simctl/debugger/elfsym.rs).
`simctl::rsp` owns only the wire format (zero deps, fail-closed): `$escaped#xx` frames;
checksum over the escaped wire bytes; RLE `*<count>` (32..=126, never after a `}` escape);
`MAX_PACKET 0x1000`; every rejection a named `RspError`. `simctl::gdb` binds 127.0.0.1
(default 1234, `--port 0` ephemeral), serves one client, and drives the same
`Machine`/`SmpMachine`/`Hart::step` — no second execution engine; `serve` returns the
Target so `debug gdb --checkpoint-in/--checkpoint-out` restores before serving and saves
after the session.
- Registers: 84 (33 core + 51 CSR) as 64-bit LE hex; `G` validates every CSR write on a
  cloned State (all-or-nothing; RO echoes tolerated as no-op) then commits; CSR access via
  `debug_csr_read/write` which bypass privilege/FP/TVM gating but preserve RO/WARL.
  Target description `qXfer:features:read:target.xml` declares riscv:rv64 +
  riscv.cpu/riscv.csr feature sets.
- Memory: `m`/`M` <= 1024 B (`E14` beyond); default virtual mode translates in 4-byte
  aligned pieces through a read-only walk (no A/D write-back); reads peek RAM plus
  inspection-safe MMIO (ACLINT/PLIC/UART/RTC); test-exit/fw_cfg/virtio/IR frontends fail
  closed; `M` is RAM-only, probes every chunk before writing, and invalidates overlapping
  reservations like a guest store. `qRcmd` `monitor phys|virt` switches mode.
- Execution/stops: `s`/`S` step the selected hart (`SmpMachine::step_hart`, cursor
  untouched); `c`/`vCont` continue round-robin (or a pinned hart), pre-checking tracked
  breakpoints, polling the socket every 256 steps for Ctrl-C/EOF; `Z0/z0` software
  breakpoints are address-tracked and never patch guest memory (crossing one in SMP
  requires z0/s/Z0). All-stop model: every stop names the thread
  `T{sig:02x}thread:{tid:x};`; `trap_signal` maps interrupt -> SIGINT, illegal -> SIGILL,
  ecall/break -> SIGTRAP, page faults -> SIGSEGV, access/misaligned -> SIGBUS; `monitor
  traps off` lets the guest handle traps. `X` unsupported; unknown -> empty; malformed ->
  E01; bad frame -> `-`.
- ELF symbols (ADR 0016): the zero-dep reader parses `.symtab` (fallback
  `.dynsym`) + `.strtab` and a minimal DWARF 4/5 `.debug_line` (fail-closed caps; no
  `.debug_info`). `debug gdb <elf>` auto-loads the target symbols; repeatable `--symbols`
  layers later-wins. Monitor `sym/syms/break/line`; `qThreadExtraInfo` annotates
  sym/location. Capability evidence is the auto-detected real-client probe
  (`gdb-multiarch` etc., SKIP when absent); loopback tests are self-compatibility only.

## 10. Unified Linux workload gate
Modules: [simctl/tests/workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs),
[scripts/build-workload-rootfs.sh](../../scripts/build-workload-rootfs.sh),
[scripts/setup-toolchain.sh](../../scripts/setup-toolchain.sh),
[tests/linux/workloads/](../../tests/linux/workloads/), and
[tests/linux/workloads.manifest](../../tests/linux/workloads.manifest).

The maintained real-Linux
evidence is the unified workload gate: [build-workload-rootfs.sh](../../scripts/build-workload-rootfs.sh)
compiles freestanding static workloads with clang/LLD (raw syscalls, local
`memcpy`/`memset`, no libc/glibc sysroot/libgcc) into a deterministic 32 MiB ext4 image;
`simir boot --workload NAME` resolves a manifest section and the ignored gate pins
steps/traps/checksums while comparing stop markers and checksum lines against the frozen
QEMU 11.1.3 oracle (`-snapshot`). [setup-toolchain.sh](../../scripts/setup-toolchain.sh)
verifies the same-host tools/assets and writes `.stage/workload-env.sh`.

- ISA/device/accelerator/SIMT behaviour is covered by Rust unit/integration tests; there
  are no per-profile guest suites, upstream riscv-tests/Spike/Sail differentials, or
  Linux 6.x assets in the tree.
- The KVM workload runs a freestanding host init that opens `/dev/kvm`, creates a VM/VCPU
  and enters a flat VS guest via `KVM_RUN`/`KVM_EXIT_MMIO`; it is a marker-level gate.
- The gate cache lives under `evidence/log/workloads/<digest>/` keyed by asset content
  digests. Do not change workload sources or the rootfs builder without re-pinning the gate
  and refreshing the baseline captures.

## 11. Extension guide
- Where a change goes:
  - step semantics -> [execution/exec.rs](../../src/rust/hart/execution/exec.rs) + Rust UTs;
  - vector semantics -> [execution/vector.rs](../../src/rust/hart/execution/vector.rs),
    [execution/vector/vector_fp.rs](../../src/rust/hart/execution/vector/vector_fp.rs) +
    [tests/linux/workloads/](../../tests/linux/workloads/), [tests/linux/workloads/](../../tests/linux/workloads/);
  - CSR/privilege -> [arch/csr.rs](../../src/rust/hart/arch/csr.rs) + csr_priv guests + a QEMU probe log;
  - translation/TLB -> [memory/mmu.rs](../../src/rust/hart/memory/mmu.rs),
    [memory/tlb.rs](../../src/rust/hart/memory/tlb.rs) + the golden-model differential;
  - devices -> [fabric/device/route.rs](../../src/rust/fabric/device/route.rs) +
    [devices](../../src/rust/devices/lib.rs) + registry/DTB
    ([extension-seams.md](extension-seams.md));
  - boot layout -> [machine/load/boot.rs](../../src/rust/machine/load/boot.rs),
    [machine/load/dtb.rs](../../src/rust/machine/load/dtb.rs) golden tests;
  - checkpoint -> [machine/state/checkpoint.rs](../../src/rust/machine/state/checkpoint.rs)
    codec + container UTs + [checkpoint_cli.rs](../../src/rust/simctl/tests/checkpoint_cli.rs)
    equivalence;
  - GDB -> [rsp.rs](../../src/rust/simctl/debugger/rsp.rs) codec +
    [gdb.rs](../../src/rust/simctl/debugger/gdb.rs) tests + the real-client probe.
- Never: edit frozen QEMU oracle CPU flags without re-pinning the workload gate cache; add host
  time/env/device knowledge to hart;
  serialize derived state; add profile behaviour to the frozen base path (append a bit +
  gate on `profile.contains`); take timing reads in execution paths.
- Debug a failing gate: simir stderr (steps/traps/pc); inspect mcause/mtval/mepc/mstatus
  at the trap; llvm-objdump the ELF (tooling only); compare the same ELF on QEMU with the
  pinned flags; add a tiny-Bus unit test for the pure piece.
