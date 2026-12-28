# Board/machine: BoardSpec, device core, Linux boot gates

The hart sees only the Bus trait; board policy lives in `machine::board`, `Memory`, the
`fabric` contracts and the `devices` models; boot placement, DTB and the fw_dynamic ABI live
in `machine::boot` and `machine::dtb`.
- Decisions: ADR 0003 (board), 0005 (boot/Linux), 0006 (SMP), 0007 (platform seams),
  0008 (host acceleration), 0019 (AIA), 0020 (two-stage translation), 0021 (AIA×H virtual
  interrupts), 0022 (Linux KVM host gate), 0036 (deterministic NPU accelerator domain).
- Read first: [platform/board.rs](../../src/rust/machine/platform/board.rs),
  [platform/memory.rs](../../src/rust/machine/platform/memory.rs),
  [runtime/machine.rs](../../src/rust/machine/runtime/machine.rs),
  [linux_boot.rs](../../src/rust/simctl/tests/workloads_linux.rs),
  [virt.S](../../tests/linux/workloads).
- Hart/runtime semantics: [core-system-runtime.md](core-system-runtime.md); adding a
  peripheral or backend: [extension-seams.md](extension-seams.md).

## 1. BoardSpec (data, validated)
Modules: [machine/platform/board.rs](../../src/rust/machine/platform/board.rs),
[devices/native.rs](../../src/rust/devices/model/native.rs).

Source: [`BoardSpec`](../../src/rust/machine/platform/board.rs) and
[`DeviceSpec`](../../src/rust/devices/model/native.rs), field bodies abbreviated.
```rust
pub struct MemRegion { pub base: u64, pub size: u64 }
// devices::native::DeviceSpec (board/DTB construction contract)
pub enum DeviceSpec {
    TestExit { base, size }, Aclint { base, size }, Plic { base, size, ndev },
    Uart8250 { base, size }, GoldfishRtc { base, size },
    FwCfg { base, size }, VirtioMmio { base, size },            // platform devices, ADR 0007
    Imsic { base, size, num_ids, mmode, guests },                // AIA; guests ADR 0021
    Aplic { base, size, num_sources, iprio_bits, msimode, mmode, children },
}
pub struct AccelBoardSpec { pub base: u64, pub size: u64, pub tcm_bytes: u64 }
pub struct BoardSpec {
    pub name: &'static str,
    pub ram: Vec<MemRegion>,
    pub devices: Vec<DeviceSpec>,
    pub device_paths: Vec<String>,      // DT node paths, parallel to devices
    pub console_path: Option<String>,   // /chosen stdout-path data
    pub timebase_hz: u64,
    pub irq_wires: Vec<IrqWire>,        // device base -> PLIC source
    pub default_profile: Profile,
    pub accel: Option<AccelBoardSpec>,  // optional NPU mailbox/TCM geometry (ADR 0036)
    pub harts: u32,                     // 1..=MAX_HARTS (8), presets default to 1
}
```
- Presets: `virt` (default; RAM 0x8000_0000..0x8800_0000; TestExit 0x0010_0000, RTC
  0x0010_1000, ACLINT 0x0200_0000, PLIC 0x0c00_0000, UART 0x1000_0000), `virt-256m`
  (RAM 256 MiB, same devices; Zephyr gate against QEMU `-m 256`), `virt-1g`
  (RAM 1 GiB, same devices; Linux boot), `virt-full` (adds fw_cfg @0x1010_0000/0x18 +
  eight virtio-mmio slots @0x1000_1000..0x1000_8000, PLIC sources 1..=8; slots start empty,
  the CLI binds blk images cold), `virt-aia` / `virt-aia-1g` (ADR 0019: same
  ACLINT/UART/RTC/test-exit but M/S IMSIC @0x2400_0000/0x2800_0000 and M/S APLIC
  @0x0c00_0000/0x0d00_0000 (96 sources, 3 priority bits, MSI delivery, M domain with an S
  child), UART/RTC wires on the APLIC; default profile `aia`), `virt-hypervisor-aia` /
  `virt-hypervisor-aia-1g` (AIA with one S guest interrupt file per hart: `guest-index-bits = 1`, S window `harts * 0x2000`, default profile `hypervisor-aia`), `virt-hypervisor-aia-geilen7` /
  `virt-hypervisor-aia-geilen7-1g` (opt-in GEILEN=7: `guest-index-bits = 3`, seven S guest files per hart, S window `harts * 0x8000`, profile `hypervisor-aia`), `virt-accel` (`virt` plus
  `AccelBoardSpec` base `0x0010_2000`, size `0x1000`, 4 KiB TCMs; ADR 0036), `virt-simt` (`virt` plus `SimtBoardSpec` base `0x0010_3000`, 4 KiB shared memory; ADR 0039), `virt-simt-1g` (same with 1 GiB RAM for real Linux SIMT/SIMD boot gates), `bare` (RAM only).
  `BoardSpec::by_name` resolves the registry; `names()` feeds CLI help; `with_harts(n)`
  rejects outside 1..=8 (`BoardError::InvalidHarts`).
- `validate()` fails closed: harts, non-empty RAM, zero/overflow/overlap, device 4-byte
  alignment/size, device/RAM and device/device overlap (`DeviceOverflow` checked from raw
  `base+size` before alignment), at most one TestExit. The AIA rules add
  `AiaRequiresProfile`,
  `AiaRequiresImsic`, `PlicForbiddenWithAia`, `MixedIrqControllers`, `DuplicateDevice`
  (IMSIC/APLIC roles), `DeviceOverlapDevice`, `InvalidDeviceGeometry` (accelerator
  geometry/TCM/overlap; IMSIC `num-ids`
  0x7f..=0x7ff with low 7 bits ones, `guests` restricted to `2^k - 1` — 0, 1, 3, 7 — so
  `riscv,guest-index-bits` round-trips exactly, with M-level requiring `guests == 0`;
  APLIC 1..=1023 sources, 1..=8 priority bits, <= 1
  child, M children require an S-level child and an S-level APLIC an M-level root).
- Adjacent RAM regions are contiguous for an access; gaps are not bridged. A new board is
  preset data plus a guest linker layout; ISA/hart/IR/timing do not change.
- TestExit is an MMIO device, not RAM. Device-window atomics follow QEMU 11.2.0: LR/SC/AMO
  on a device window retire via the device read/write path while unmapped holes fault
  (LR cause 5, AMO cause 7), pinned by
  [interrupts/irq_devices.c](../../tests/linux/workloads) section 6. Bare-metal
  parity uses RAM + TestExit (probe addresses the 0x0010_2000 hole).

## 2. Platform kernel: construction pipeline, FDT, RAM, clocks
Modules: [machine/load/fdt.rs](../../src/rust/machine/load/fdt.rs),
[fabric/device/route.rs](../../src/rust/fabric/device/route.rs),
[fabric/memory/ram.rs](../../src/rust/fabric/memory/ram.rs),
[machine/platform/memory.rs](../../src/rust/machine/platform/memory.rs).
Ownership follows four independent axes — abstraction layers, crate ownership, replacement
seams, and the class of model a component belongs to. The default functional path is L0
(upstream-visible contract) + L1 (small kernel) + L2 (native functional models); timing is a
read-only L3 observer; no L4 adapter is selected by default.
| Crate | Owns | Must not own |
|---|---|---|
| `fabric` | `Device`, MMIO/window errors, byte/blob/virtio capabilities, DMA/effect contracts, `RamStore`, typed backend/route plans | concrete device state machines, host I/O, compatible parsing |
| `devices` | ACLINT/PLIC/UART/RTC/test-exit/fw_cfg/virtio/IMSIC/APLIC models, compatible registry, typed node projection, native construction | board topology policy, CLI, external transports |
| `machine` | FDT input, `BoardSpec` validation, RAM/device/IRQ wiring, static window table, clock/step runtime | device register behaviour, backend protocol implementations |
| `simctl` | typed CLI and process exits; `inspect dtb`, `run --dtb --backend --serial-in` | FDT/device semantics (delegated to machine/fdt) |
Dependency direction `dialect <- platform-ir <- fabric <- devices/devir <- machine`;
hart/ISA never depend on platform types. All platform crates forbid unsafe, zero
third-party dependencies.
Source: [`Memory::from_dtb`](../../src/rust/machine/platform/memory.rs),
[`board_from_dtb`](../../src/rust/machine/load/fdt.rs).
```text
BoardSpec preset ───────────────┐
                                ├─ validate -> bind/lower -> Memory -> execute
external DTB -> parse -> BoardSpec┘
```
- `machine::fdt::board_from_dtb` is the external input boundary; `Memory::new` uses a
  default `BackendPlan`, `Memory::with_backends` makes bindings explicit, and
  `Memory::from_dtb[_with_backends]` uses exactly the same lowering path. Construction
  produces a sorted `DeviceSlot` table with numeric base/end and a `DeviceModel` enum
  (Native, or explicitly-selected lowered IR), singleton indices (ACLINT/PLIC/console
  UART), numeric `IrqRoute` entries and the sparse-or-shared `RamStore`. Execution never
  reparses a compatible, node path, alias, selector or route string: MMIO uses
  `partition_point` on sorted windows plus static enum dispatch.
- FDT parsing accepts flattened version 17 and rejects malformed headers, reservation
  maps, tokens, UTF-8, duplicate nodes/properties, excessive depth/nodes, truncated
  cells; phandles and interrupt references validate before discovery. Only nodes with
  implemented Linux/QEMU-compatible bindings become devices; an enabled MMIO node with an
  unknown compatible fails closed rather than producing a partial machine. Discovery
  extracts `reg`, interrupt parent/source, `riscv,ndev`, hart IDs, `timebase-frequency`;
  ACLINT/PLIC `interrupts-extended` sequences check per-hart M/S routing. Console is data,
  not a hardcoded address: `/chosen/stdout-path` (options after `:` ignored), else
  `/aliases/serial0`; the path must name an enabled UART. Generated boards carry the same
  console path; the DTB writer stays canonical for boot.
- PLIC register semantics mirror QEMU's guest-error fallback: width/alignment errors fault,
  but unimplemented offsets inside the aperture read 0 and ignore writes (Zephyr writes
  enable word 3 because its devicetree advertises 1024 sources); only accesses outside the
  aperture are unmapped. This keeps the PLIC model byte-compatible with the frozen Linux
  gate and the Zephyr gate.
- `fabric::Device` is the uniform boundary: MMIO plus optional IRQ level, input level,
  tick, effect and two-phase `take_dma`/`complete_dma` (the device releases its borrow
  before the kernel touches RAM; no blocking or locks in the step loop). Byte streams use
  `BytePort` with bounded `CaptureHandle` or `NullBackend`; the default UART captures,
  explicit `serial0` bindings may select null; `Memory::uart_output`/`take_uart_output` is
  the facade either way. `BackendPlan` resolves node-path/alias bindings only during
  construction; unmatched selector, conflicting binding, non-byte target or unsupported
  backend is a typed error; route plans lower to canonical backend slots; host routes
  fail closed; there is no env switch or hidden fallback.
- `RamStore` owns RAM backing (no second private page map in `Memory`). Sparse allocates
  4 KiB pages on write, reads unallocated as zero; shared is one validated contiguous
  page-aligned allocation with identical semantics (equivalence UTs cover in-page,
  cross-page, invalid geometry). Sparse, heap-shared and memfd-backed stores are
  byte-equivalent (`sparse_heap_shared_and_memfd_backed_ram_are_byte_equivalent`).
  Ordinary guest fetch/load/store uses the RAM page fast path — never a syscall or ioctl.
- Clocks/IRQ stay bounded: canonical order tick/poll boundary -> PLIC refresh -> hart
  step; one default tick = 100 ns at the 10 MHz timebase; only clocked ACLINT/RTC advance.
  PLIC inputs are written only when a sampled source changes (cached route levels make
  this edge-driven). `KernelStats` records clock ticks, device ticks and actual PLIC
  input writes as bounded-work evidence, not thresholds. Whole-range prechecks, bad
  accesses, fetch rejection, RTC/UART read side effects and cross-hart reservation
  invalidation remain Memory responsibilities.

## 3. Machine, memory and boot
Modules: [machine/runtime/machine.rs](../../src/rust/machine/runtime/machine.rs),
[machine/platform/memory.rs](../../src/rust/machine/platform/memory.rs),
[machine/load/boot.rs](../../src/rust/machine/load/boot.rs),
[machine/runtime/exit.rs](../../src/rust/machine/runtime/exit.rs).
- `Machine::new(elf, &board)` is the one-hart path using `board.default_profile`;
  `with_profile` is the explicit test override; `SmpMachine::new` runs N harts over one
  `Memory` (deterministic round-robin, one platform tick per dispatch; scheduling
  semantics: [core-system-runtime.md](core-system-runtime.md) §5). `MachineError::{Board,Elf}` separates config vs
  image errors.
- `Memory::new(&board)`: sparse pages, board RAM, typed/fabric devices, deterministic
  clock/IRQ lines; outside RAM/devices = Unmapped; unallocated in-RAM reads return 0 (QEMU
  zero-RAM parity, needed for BSS/kernel). TestExit reads 0; one 4-byte pass/fail write at
  its base terminates; other device writes are BadAccess (simIR is stricter than QEMU for
  non-base writes; parity guests use only the base write). `memory_attrs` marks devices.
  `Memory::tick` advances ACLINT/RTC and syncs IRQ: PLIC boards into hart `IrqLines`
  (MSIP/MTIP/MEIP/SEIP); AIA boards through `Memory::sync_aia` (bounded rounds draining
  APLIC child/MSI requests into IMSIC pages, then external lines into MEIP/SEIP, §7).
  `Bus::read` takes `&mut self` because device reads can have side effects.
- **Server Platform v1.0 assessment (PLAT-02):** the Server Platform v1.0 and Server SoC
  v1.0 rule matrix against this board family is published in the
  [PLAT-02 assessment](../audits/2026-12-28-plat02-server-platform-assessment.md) and
  [ADR 0050](../adr/0050-server-platform-v1-assessment-and-exclusion.md): AIA/S-mode IMSIC
  255-ID file, APLIC S-domain MSI/`genmsi`, Sv48/Svadu, Sstc, CMO, H/RVV, 8250 wire IRQs, and
  opt-in GEILEN=7 (`virt-hypervisor-aia-geilen7`/`-1g`, PLAT-08 closed), opt-in `debug` (Sdtrig/Sdext, ISA-10 closed, ADR 0052), the minimal PCIe ECAM/MMIO/MSI subsystem (`virt-aia-pcie`/`-1g`, PLAT-09 closed, ADR 0053, §12), and the minimal RISC-V IOMMU host-bridge subset (`virt-aia-pcie-iommu`, PLAT-10 closed, ADR 0054, §12) are covered pieces; IOMMU extensions (PASID/SVA, ATS, MSI remapping, G-stage, HPM, Sv48/57), UEFI/ACPI/BRS-I, 100 MHz/1 ns timebase, TPM/RoT, RAS/QoS/manageability are gaps. No server platform compliance claim or profile alias is added without golden evidence;
  both oracle-backed server-gap follow-ups (`PLAT-09`, `PLAT-10`) are closed;
  RVA23S64 composition and the Sdtrig/Sdext subset are recorded exclusions (ADR 0051, [ISA-11 audit](../audits/2026-12-28-isa11-rva23s64-composition-audit.md); ADR 0052, [ISA-10 closure](../audits/2026-12-28-isa10-sdtrig-sdext-closure.md)), not open profiles or presets.
- `machine::boot` owns BootLayout (firmware 0x8000_0000, info page 0x801f_f000, kernel
  0x8020_0000, initrd kernel+min(ram/2,512MiB), DTB ram_end-2MiB aligned_down 2 MiB),
  fw_dynamic_info v2, `BootMachine::new/run/step/output`, `prepare_boot*`; boot errors are
  typed (Layout/Fit/Board/Machine). `machine::dtb` generates the DTB from
  BoardSpec+BootLayout+bootargs (full node list:
  [core-system-runtime.md §7](core-system-runtime.md)). AIA boards
  encode the M/S APLIC + M/S IMSIC nodes (`qemu,aplic`/`riscv,aplic`,
  `qemu,imsics`/`riscv,imsics`, 2-cell APLIC specifiers on the S domain) and append
  `smaia`/`ssaia` to `riscv,isa-extensions` only for profile `aia` (and `aia` + `hypervisor` for
  `hypervisor-aia`); `hypervisor-aia` DTBs add `riscv,guest-index-bits` and the widened S IMSIC window only
  when guest files exist, so the `aia` DTBs stay byte-identical; hypervisor profiles append `h`
  after `svadu` (`rv64imafdch_...`) and `--profile hypervisor` deliberately keeps the non-AIA PLIC
  board unless `--board` is given; the `rvv` profile appends `zve32x` then `zve64x`
  (`Zve64x` implies `Zve32x`); `rvv-fp` appends `v` after `c` plus
  `zve32f`/`zve32x`/`zve64f`/`zve64d`/`zve64x`; the frozen and per-profile DTBs stay
  byte-identical;
  `machine::fdt::board_from_dtb` round-trips AIA nodes, reads `riscv,guest-index-bits`
  0..=3 on S-level IMSICs (`guests = 2^bits - 1`, M-level rejected; board validation
  restricts `guests` to `2^k - 1` — 0, 1, 3, 7 — so the count round-trips exactly), picks
  `hypervisor-aia` as the default profile when the CPU advertises both AIA and `h`, and rejects
  PLIC/AIA mixtures.
  `Machine::from_boot` loads firmware/kernel/initrd/DTB/info and starts in M at the
  firmware entry (a0=0, a1=DTB, a2=info; N>1: every hart a0=hartid, boot_hart=0);
  `step_with_observer` calls `Memory::tick` before each hart step.
- [runtime/exit.rs](../../src/rust/machine/runtime/exit.rs) owns only the sifive_test
  status/code contract; the address comes from the
  board. CLI: `simir run|timing <elf> [--board virt|virt-256m|virt-1g|virt-full|
  virt-aia|virt-aia-1g|virt-hypervisor-aia|virt-hypervisor-aia-1g|virt-hypervisor-aia-geilen7|virt-hypervisor-aia-geilen7-1g|bare] [--harts N]
  [--profile base|sstc|svadu|aia|hypervisor|hypervisor-aia|rvv|rvv-fp]`,
  `simir boot linux|smp --bios F --kernel F ...` (`run`/`boot linux` default 1 hart,
  `boot smp` default 2); `--profile aia` without `--board` selects
  `virt-aia`/`virt-aia-1g` and `--profile hypervisor-aia` selects
  `virt-hypervisor-aia`/`virt-hypervisor-aia-1g` (run/boot mapping), mirroring virt. Checkpoint/
  `debug gdb` flags: [core-system-runtime.md](core-system-runtime.md) §8/§9. The platform CLI
  adds `run --dtb FILE`
  (replaces the preset; exclusive with --board/--harts), `--backend SEL=SPEC`
  (canonical-blk:<image> / vhost-user-blk:<socket>, cold fail-closed binding),
  `--serial-in FILE` (UART RX preload), `--stop-marker S` (successful stop on a console
  marker for guests that never write the finisher), `inspect dtb <file>` (verify +
  discovery summary, no execution); `boot` keeps its layout-generated DTB and rejects
  `--dtb`. No `SIMIR_*` runtime switches anywhere.

## 4. Frozen oracle profile and test surfaces
Modules: [workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs),
[tests/linux/workloads/init.c](../../tests/linux/workloads/init.c), and
[tests/linux/workloads.manifest](../../tests/linux/workloads.manifest).
The QEMU oracle CPU string is frozen in the workload gate and never edited silently:

Source: [workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs), verbatim.
```text
rv64,h=false,sstc=false,svadu=false,zicbom=false,zicboz=false,zicntr=false,zihpm=false,zicbop=false,zihintntl=false,zihintpause=false,zawrs=false,zfa=false,zbc=false,svvptc=false,sdtrig=false,zba=true,zbb=true,zbs=true,zicsr=true,zifencei=true,a=true,f=true,d=true,c=true
```
- QEMU `rv64` defaults report `rv64imafdch` with Sstc/Svadu/CMO/Zicntr/Zihpm/Zfa/Zbc/
  Svvptc/Sdtrig on; the frozen profile turns those off and keeps A/F/D/C/Zba/Zbb/Zbs/
  Zicsr/Zifencei. Kept defaults: PMP 16 entries / 2-bit granularity / 54 address bits,
  priv v1.12, Sv39/Sv48/Sv57 available. Consequences: A/D follows `svadu=false`; Linux
  uses SBI TIME + ACLINT (no Sstc); no CMO/Zicntr/Zihpm; counter policy matches
  `zicntr=false`. Re-enabling an extension requires a reviewed profile change and
  a rerun of both gates — which is why `sstc`/`svadu`/`aia`/`hypervisor` exist as *separate* opt-in
  profiles (`--profile ...`, per-profile `ORACLE_*_CPU`); the frozen base DTB and
  oracle stay byte-identical.
- L2/L3 gates assert OpenSBI markers `Base ISA : rv64imafdc`, `ISA Extensions : f,d`,
  `PMP Count : 16`, `PMP Granularity : 2 bits`, `PMP Address Bits : 54`, `Priv Version :
  v1.12`; drift fails the gate.
- **Legacy bare-metal guest suites were removed**; ISA/device/accelerator/SIMT behaviour
  is covered by Rust UTs and the unified Linux workload gate (`base`, `llama2-int8`,
  `isp-conv`, `crypto`, `kvm-guest`). Historical references to 41 guest binaries and
  [tests/linux/workloads](../../tests/linux/workloads) (TestExit reads zero, RAM
  round-trip, precise 5/7 faults at the 0x0010_2000 hole and past RAM end). Rust UTs cover
  BoardSpec validation/overflow/adjacency, custom boards, zero-fill RAM, bounds precision,
  Machine entry/segment fit, profile override, CLI parsing. Guest suites: `priv/` 13
  (incl. s_irq_vectored/mmu_sv57/mmu_wx), [interrupts/irq_devices.c](../../tests/linux/workloads), `smp/` 4 +
  [common/smp_probe.c](../../tests/linux/workloads) (built
  `-DSMP_HARTS=8`; harness details: [core-system-runtime.md](core-system-runtime.md) §10),
  `platform/` 2
  (devices_ext, virtio_blk on virt-full), per-profile `tests/linux/workloads-{sstc,svadu,aia,hypervisor,hypervisor-aia}`
  plus `tests/linux/workloads/` (2 vector guests, [rvv_guest.rs](../../src/rust/simctl/tests/workloads_linux.rs)),
  `tests/linux/workloads/` (4 vector FP guests, [rvv_fp_guest.rs](../../src/rust/simctl/tests/workloads_linux.rs)) and
  `guest-uart-parity`. Adding a guest: [cli-config-testing.md](cli-config-testing.md).
- **Zephyr RTOS gate (real assets, QEMU oracle)** —
  [simctl/tests/workloads_zephyr.rs](../../src/rust/simctl/tests/workloads_zephyr.rs)
  boots upstream v4.4.3 debug-stripped hello/shell/2-core SMP Pi ELFs from
  `SIM_ZEPHYR_ASSETS` through `run --stop-marker` on `virt-256m`, pins image digests,
  steps/traps/pc, and compares console markers with QEMU 11.2.0 (`-bios none -m 256`);
  the builder is [scripts/build-zephyr-workloads.sh](../../scripts/build-zephyr-workloads.sh).
  Zephyr runs in M-mode with its compiled-in devicetree, so no OpenSBI, DTB injection or
  finisher contract is involved; details are in
  [cli-config-testing.md §3](cli-config-testing.md#3-workload-gate-architecture).
- **Linux workload gate (real assets, QEMU oracle)** —
  [simctl/tests/workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs);
  assets via `SIM_LINUX_FW/KERNEL/WORKLOAD_ROOTFS`, never committed (OpenSBI v1.9
  fw_dynamic.bin, Linux 7.3 LTS Image, freestanding ext4 rootfs, QEMU 11.2.0). The
  unified manifest [tests/linux/workloads.manifest](../../tests/linux/workloads.manifest)
  covers base, llama2-int8, isp-conv, crypto, and kvm-guest; setup is
  [scripts/setup-toolchain.sh](../../scripts/setup-toolchain.sh). Which gates exist now:
  [cli-config-testing.md §3](cli-config-testing.md#3-workload-gate-architecture).
  - **L0 default (no boot, ms):** verifies the real 1 GiB placement (firmware/kernel/
    initrd/DTB fit, pairwise non-overlap, virt-128M rejects it) and QEMU args derive
    `-m`/assets from the board. A real Linux boot is NOT run here.
  - **L2 init gate (ignored; ~4.2 s):** one OpenSBI+Linux+initrd boot on QEMU `-m 1024`
    stopped at `Run /init as init process`, plus the profile markers, `Firmware Base :
    0x80000000`, `Domain0 Next Address : 0x0000000080200000`, `Linux version `,
    `/1048576K available`; forbidden: Kernel panic, Unable to mount root, Oops, Unable to
    handle kernel, No working init found, VFS: Cannot open root device, Failed to execute
    /init. L1 markers are a subset of L2; one boot backs one cache file.
  - **L3 userspace (ignored/optional; ~15.9 s):** same boot plus `Welcome to Buildroot`;
    distinct cache tag `userspace`.
  - **simIR minimal-init UP/SMP gates (ignored/background/cached):** both engines boot a
    ~5 KB initramfs built at test time from
    [tests/linux/workloads/init.c](../../tests/linux/workloads/init.c) (static /init writes
    `SIMIR_LINUX_INIT_OK` and stays alive; no checked-in binary) with the same generated
    DTB, so the differential is exact (matching QEMU gates, tags `init-minimal` /
    `init-minimal-smp`, ~2.1-2.2 s). The simIR gate (`linux_boot_simir_init_handoff`,
    `..._smp`) boots virt-1g in-process through `BootMachine` (never host time; 1
    tick = 100 ns per step — 100 ticks/step makes Linux stall in timekeeping),
    asserts all profile markers plus, for SMP, `Platform HART Count : 2` and `smp: Brought
    up 1 node, 2 CPUs`, and is step/wall budgeted (SMP: 600M steps / 1800 s; one guest
    step costs N dispatches, so SMP budgets exceed N x UP). Cold runs are minutes; cached
    reruns instant. Full-rootfs simIR unpack is interpreter-bound and not claimed.
    Observed evidence: UP 158,463,660 steps / 33,578 traps; SMP 440,314,451 / 149,817;
    the ADR 0013 TLB made both byte-identical at 2.90-3.17x speed
    (tables: [boot-baselines.md](../performance/boot-baselines.md)).
  - **Cache discipline:** keys are FNV-1a over tag + QEMU binary contents/version + full
    command + asset contents (simIR: exe + assets + board/DTB + harts, salt `simir-init`/
    `simir-init-smp`, distinct stems); temp file + atomic rename; failed logs use
    `.failed-<pid>.log`. A cached log with all required and no forbidden markers passes
    without booting; a cached forbidden marker re-boots. Metadata records paths, sizes,
    digests, QEMU version, SHA-256 when available. Logs: gitignored
    `evidence/log/linux-boot/`. Changing
    [workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs) or
    [linux_boot.rs](../../src/rust/simctl/tests/workloads_linux.rs) invalidates that gate's
    cached digest; each Linux gate keeps its own test file and cache key
    ([cli-config-testing.md](cli-config-testing.md)).
  - Run pattern
    (Source: [scripts/env.sh](../../scripts/env.sh) plus the
    `SIM_LINUX_*` reads in [workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs)):
    ```bash
    cd src/rust && source ../../scripts/env.sh
    FVP=../../../fvp   # projects/fvp, seen from src/rust (the test cwd)
    SIM_LINUX_FW=$FVP/vendor/guest/fw_dynamic.bin \
    SIM_LINUX_KERNEL=$FVP/vendor/guest/Image66 \
    SIM_LINUX_INITRD=$FVP/vendor/buildroot-th1520/thead_9xx_compat_5.10_glibc_br_defconfig/images/rootfs.cpio.gz \
    cargo test -p simctl --test linux_boot --release -- --ignored --nocapture linux_boot_qemu_init_handoff
    ```

## 5. Platform device semantics (virt-full)
Modules: [devices/boot/fw_cfg.rs](../../src/rust/devices/boot/fw_cfg.rs),
[devices/storage/virtio_mmio.rs](../../src/rust/devices/storage/virtio_mmio.rs),
[devices/storage/virtio_blk.rs](../../src/rust/devices/storage/virtio_blk.rs).
Semantics pinned against QEMU 11.2.0 probes and source (gitignored `evidence/log/`;
ADR 0007) — model register behaviour from probes, never assumptions.
- **fw_cfg** (`qemu,fw-cfg-mmio`, 0x18 bytes): data port +0x00 byte-stream read (1..8
  bytes, zero-fill past item end/unknown keys); selector +0x08 is a 2-byte **big-endian**
  write; the region is **write-only** — CPU reads fault on QEMU (the qtest zero read-back
  is an artifact). DMA +0x10 reads the "QEMU CFG" signature; BE address writes (8-byte or
  split 4+4) trigger the 16-byte BE FWCfgDmaAccess transfer. Control bits per
  qemu_fw_cfg.h: ERROR=0x01 READ=0x02 SKIP=0x04 SELECT=0x08 WRITE=0x10 (an early revision
  swapped SKIP/SELECT/WRITE; the differential guest caught it). READ zero-fills when
  invalid/past-end; WRITE to read-only items sets ERROR; control written back BE32. Fixed
  deterministic item set; guest DMA lengths bounded by `MAX_DMA_LEN` (fail-closed ERROR);
  all DMA through the two-phase pump.
- **virtio-mmio v2** (`virtio,mmio`, eight slots, PLIC sources 1..=8): QEMU needs
  `-global virtio-mmio.force-legacy=false` (magic 0x74726976, version 2, vendor 0x554d4551).
  Slots start empty; `--backend <slot>=canonical-blk:<image>` (512-byte multiple) binds a
  canonical virtio-blk device cold. Transport subset: reset/status/VERSION_1 negotiation,
  queue select/num/desc/avail/used/ready/notify, InterruptStatus/ACK, split-ring processing,
  config-space capacity; queue DMA through the same bounded pump. QEMU attaches virtio-blk
  at slot 7 while simIR binds slot 0, so the differential guest scans all eight slots and
  derives the PLIC source from the slot index.
- **Differential guests:**
  [tests/linux/workloads](../../tests/linux/workloads) (items/DMA + empty slots),
  [virtio_blk.c](../../tests/linux/workloads) (IN/OUT/IN, used len 513/1/513, status byte, PLIC cause-11
  claim/complete + InterruptACK per completion); the harness writes the 8-sector image
  (byte = (sector*7+13)&0xff) per run. Both parity bugs (fw_cfg selector/DMA bits) were
  caught by differential, not UTs alone.
- **Not modeled:** PCIe, pflash, virtio-net/virtio-fs. No host/cosim path is canonical; the IR frontend
  covers only test-exit/syscon slices
  ([extension-seams.md](extension-seams.md) §2).

## 6. Host acceleration seam (ADR 0008)
Modules: [vhost/lib.rs](../../src/rust/vhost/lib.rs),
[vhost/host/master.rs](../../src/rust/vhost/host/master.rs),
[simctl/tests/vhost_user_qsd.rs](../../src/rust/vhost/lib.rs).
All fast paths are outside the board/machine feature boundary and are listed as
limitations in [ISA.md §6](../ISA.md#6-not-included-in-this-release-and-known-limitations). The
vhost-user-blk path is partial-passthrough **mechanism verification, not a
performance claim** — the canonical interpreter stays the semantic reference and default.
Extension steps and rules: [extension-seams.md](extension-seams.md) §3; implementation shape:
[core-system-runtime.md](core-system-runtime.md) +
[ISA.md §6](../ISA.md#6-not-included-in-this-release-and-known-limitations). Key invariants here:
- `vhost` leaf crate owns host I/O (`unsafe` only in `vhost::linux`; GET_CONFIG must carry
  the full 12+size window — libvhost-user echoes hdr.size as the reply length, pinned
  against qemu-storage-daemon 10.2.1).
- `machine::HostPlan`/`HostBinding` + `Memory::with_host_plan` validate fail-closed
  (host backend pairs 1:1 with a VhostUser binding; shared backing requires one). MMIO
  edges flush batched `HostEvents` (reset/features/queue/kick); each tick polls the call
  eventfd once per host backend; errors break the device until guest reset; an empty
  HostPlan leaves the canonical tick untouched.
- Evidence: loopback-vs-canonical full-sequence byte parity UT; ignored qsd e2e (guest
  PASS steps=7474 traps=3, image write-back checked; gitignored `evidence/log/`).
  Limits: single queue, split vring only; config space is a read-only snapshot.
  DMI-style direct memory and JIT are not included. They require a measured profile, an
  ADR, and equivalent guest/event/trap evidence.

## 7. AIA board specifics (ADR 0019)
Profile/CSR core: [core-system-runtime.md](core-system-runtime.md).
Modules: [devices/interrupt/imsic.rs](../../src/rust/devices/interrupt/imsic.rs),
[devices/interrupt/aplic.rs](../../src/rust/devices/interrupt/aplic.rs),
[devices/serial/uart8250.rs](../../src/rust/devices/serial/uart8250.rs).
- Board presets and DTB nodes: §1, §3. `--profile aia` selects them automatically.
- **IMSIC**: one 4 KiB page per hart per privilege (256 IDs
  / `num-ids 0xff`); `eidelivery`, 11-bit `eithreshold` (`0x7ff` = QEMU
  `IMSIC_TOPEI_IID_MASK`), `eie`/`eip` 64-bit lanes at even `iselect`; `topei` returns the
  lowest enabled+pending ID when threshold is set and `id <= num_irqs`, a write claims it;
  the external line is high while `eidelivery` is set and `topei` is nonzero; an aligned
  4-byte MMIO write at page offset 0 delivers MSI ID `value` (1..=255). With `guests > 0`
  the S-level IMSIC has `1 + guests` pages per hart at stride `0x1000 << guest_bits`
  (`guest_bits = ceil(log2(guests + 1))`, `MAX_GUESTS = 7`); the MSI write targets the
  addressed page, stride holes past the last guest file are `BadAccess`, guest pages drive
  `guest_lines(hart)` (the `hgeip` mask), and `rmw_with(hart, privilege, virt, vgein, isel,
  new_val, wr_mask)` serves guest file `vgein` while `virt` is set (the device codec appends
  a guest-geometry byte only when `guests != 0`).
- **APLIC**: M domain with S child, 96 sources, 3 priority
  bits, MSI delivery; `domaincfg`, `sourcecfg` with delegation bit D (bit 10),
  `setip/clrip/setie/clrie` + `*num` one-shots, `target`, `genmsi`, M/S `xmsicfgaddr[L]`
  with `H.L` lock masks (`0x9f77_ffff`/`0x0070_0fff`; S registers only with an M child),
  wired-mode IDC registers. Queued MSI/child requests drain through `Memory::sync_aia`
  after MMIO accesses, ticks and level changes — devices never reach the fabric directly.
- **UART 16550 access parity:**
  [devices/serial/uart8250.rs](../../src/rust/devices/serial/uart8250.rs)
  accepts widths 1/2/4/8, splitting into
  naturally aligned pieces (`ctz(offset | remaining | 8).min(3)`), each touching only the
  register at its first offset (read zero-extended, write `value & 0xff` lane); a piece at/
  past offset 8 faults `BadAccess` after earlier pieces took effect. Pinned by
  [tests/linux/workloads](../../tests/linux/workloads) vs QEMU
  ([uart_parity_guest.rs](../../src/rust/simctl/tests/workloads_linux.rs)).
- Checkpoint: AIA appends `miselect`/`siselect` + 64-byte priority tables only when
  Smaia/Ssaia (payload 1358 B; base/sstc/svadu stay 1226 B); board identity appends IMSIC
  `num_ids`/`mmode` + APLIC geometry only for AIA devices; cross-profile restore fails
  closed (exit 2).
- Linux gate: [simctl/tests/aia_linux_boot.rs](../../src/rust/simctl/tests/workloads_linux.rs)
  (ignored/cached QEMU + simIR; OpenSBI v1.9
  + Linux 7.3 LTS + minimal initramfs on the 1 GiB AIA DTB) requires `Platform IPI Device
  : aia-imsic`, `riscv-intc ... using AIA`, `riscv-imsic ... providing IPIs using
  interrupt 1`, per-CPU IDs 255, `riscv-aplic ... 96 interrupts forwarded to MSI`,
  `Run /init`, `SIMIR_LINUX_INIT_OK`; forbids `PLIC`/`riscv,plic0`/`sifive,plic`. Logs
  content-digest cached under gitignored `evidence/log/aia/`; numbers in ADR 0019.

## 8. Two-stage (H) board-visible specifics (ADR 0020)
Core: [core-system-runtime.md](core-system-runtime.md) §3-§4.
Modules: [simctl/tests/hypervisor_guest.rs](../../src/rust/simctl/tests/workloads_linux.rs),
[tests/linux/workloads/](../../tests/linux/workloads/).
- `Extension::H` bit 17; `--profile hypervisor` = bits `0x27fff` (svadu+H, not AIA); keeps the non-AIA
  `virt` board by default; only hypervisor profiles append `h` to the DTB ISA string.
- Checkpoint: H fields + `virtual_enabled` append V byte + 27 u64 = 217 B, plus the 8-byte
  `senvcfg` section added by ADR 0022 (H payload **1451 B**), decode validates
  satp/vsatp/hgatp modes and `senvcfg` mask, cross-profile restore rejects.
- The H oracle string lives only in
  [simctl/tests/hypervisor_guest.rs](../../src/rust/simctl/tests/workloads_linux.rs) (`ORACLE_HYPERVISOR_CPU`), never in
  [workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs).
  Tests: [tests/linux/workloads/](../../tests/linux/workloads/) 4 guests + checkpoint split/resume at step
  14500; QEMU probes and final log in gitignored `evidence/log/`.
- **AIA×H guest interrupt files (ADR 0021):** `--profile hypervisor-aia` = `aia` + H (bits
  `0x3ffff`; earlier bitmasks unchanged, `from_bits` rejects bit >= 18); default boards
  `virt-hypervisor-aia` / `virt-hypervisor-aia-1g` carry `riscv,guest-index-bits = 1` and one S
  guest interrupt file per hart; opt-in `virt-hypervisor-aia-geilen7` / `-1g` carry
  `riscv,guest-index-bits = 3` and seven S guest files per hart (S window `harts * 0x8000`).
  `BoardSpec::s_imsic_geilen()` derives GEILEN from the S-level IMSIC guest count; `Machine`/`SmpMachine`/`BootMachine` and GDB restore inject it with `Hart::set_geilen` (derived, never
  serialized); `Memory::sync_aia` writes `hgeip` from `guest_lines(hart)`; `Bus::imsic_rmw` takes `virt`/`vgein`; `IrqLines` carries `hgeip`.
- Checkpoint: for `H && Ssaia` an H-AIA section adds 106 B (`vsiselect` u16,
  `hvictl`/`hvien`/`hvip`/`vsie`/`hgeip` u64 LE, 64-byte `hviprio`), and hypervisor profiles also
  append the 8-byte `senvcfg` word (ADR 0022), so the `hypervisor-aia` payload is **1689 B**
  (`base`/`sstc`/`svadu` 1226 and `aia` 1358 B unchanged, `hypervisor` 1451 B); decode fails closed on
  `vsiselect > 0x1ff`, mask violations, `InvalidSenvcfg` and non-writable `hviprio`
  slots; cross-profile restore exits 2.
- Oracle/tests: `ORACLE_HYPERVISOR_AIA_CPU` lives in
  [simctl/tests/workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs) (QEMU
  `aia-guests=1`; `geilen7_kvm_guest_boot_matches_qemu` uses `aia-guests=7` and pins `7 guest
  external interrupts`/`guest-index-bits: 3`);
  guest suites [tests/linux/workloads/](../../tests/linux/workloads/) (2 guests: probe +
  checkpoint split/resume at step 600, cross-profile restore refused under all five older
  profiles). The ignored/cached Linux gate (OpenSBI v1.9 + Linux 7.3 LTS + minimal
  initramfs) requires 11 markers including `Platform IPI Device : aia-imsic`,
  `riscv-intc: 64 local interrupts mapped using AIA`, `kvm [1]: hypervisor extension
  available`, `kvm [1]: AIA available with 1 guest external interrupts`, `riscv-imsic ...
  guest-index-bits: 1`, per-CPU IDs 255, `riscv-aplic ... 96 interrupts forwarded to
  MSI`, `Run /init`, `SIMIR_LINUX_INIT_OK`, and forbids PLIC markers; logs cached under
  gitignored `evidence/log/hypervisor-aia/` (the cache namespace follows the renamed gate;
  entries from the earlier gate name are not reused).
- **Linux `CONFIG_KVM=y` host gate (ADR 0022):** the ignored/cached gate
  [simctl/tests/workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs) boots OpenSBI v1.9
  + Linux 7.3 LTS (`CONFIG_KVM=y`, `CONFIG_KVM_MMIO=y`, `CONFIG_VIRTUALIZATION=y`) on the
  same `virt-hypervisor-aia-1g` board with an initramfs built at test time from
  [tests/linux/workloads/kvm_init.c](../../tests/linux/workloads/kvm_init.c) as `/init` and the flat VS guest
  [tests/linux/workloads/kvm_guest.S](../../tests/linux/workloads/kvm_guest.S) as `/guest.bin`. `/init` uses raw
  riscv64 syscalls (`mknodat` `/dev/kvm` 10:232, `openat`, `KVM_GET_API_VERSION` == 12,
  `KVM_CREATE_VM`, `KVM_CREATE_VCPU`, `KVM_GET_VCPU_MMAP_SIZE`, `mmap` of `kvm_run`,
  `mmap` of 64 KiB guest RAM, read `/guest.bin`, `KVM_SET_USER_MEMORY_REGION` slot 0 at GPA
  `0x8000_0000`, `KVM_SET_ONE_REG` `KVM_REG_RISCV_CORE_PC` = `0x8000_0000`, then `KVM_RUN`
  up to 256 exits). Every exit must be `KVM_EXIT_MMIO` with `is_write`,
  `phys_addr == 0x1000_0000`, `len == 1`; the byte is forwarded to stdout and compared
  with `SIMIR_KVM_GUEST_ENTRY_OK\n`, then `SIMIR_KVM_HOST_DONE` is printed and PID 1 spins;
  failures print `SIMIR_KVM_HOST_FAIL stage=<s> rc=<dec>`. The VS guest (`.option norvc`, no
  stack) loads marker bytes and `sb`s each to the 8250 window `0x1000_0000`; the store is
  outside the memslot, so it faults in G-stage, Linux decodes the transformed `htinst`,
  copies `t1` into `run->mmio` and returns `KVM_EXIT_MMIO` (no `HLV`/`HLVX`, no SBI, no
  interrupts, no guest OS). Markers: the 11 hypervisor-aia markers plus `SIMIR_KVM_GUEST_ENTRY_OK`
  and `SIMIR_KVM_HOST_DONE`; `SIMIR_KVM_HOST_FAIL` and the PLIC markers are forbidden.
  Logs and metadata are content-digest cached under gitignored `evidence/log/h-kvm/`;
  numbers in ADR 0022. The KVM host swap path also exercises the shared HS/VS S-mode
  `senvcfg` CSR (mask 0xf1, no banked `vsenvcfg`; ADR 0022).
- **KVM host completeness gates (HOST-01):** two additional ignored/cached initrd entries
  `kvm-rtos` (harts=1) and `kvm-rtos-smp` (harts=2) in
  [workloads_linux.rs](../../src/rust/simctl/tests/workloads_linux.rs) boot the same
  Linux 7.3 `CONFIG_KVM=y` host with `/init` built by
  [initrd.py](../../tools/workloads/initrd.py) from
  [kvm_rtos_init.c](../../tests/linux/workloads/kvm_rtos_init.c) and the flat VS guest OS
  runtime [kvm_rtos_guest.S](../../tests/linux/workloads/kvm_rtos_guest.S) packed as
  `/data/kvm-guest.bin`. The guest installs a VS trap vector and `sie = SSIE|STIE`,
  exercises SBI BASE (`get_spec_version`/`get_impl_id`/`probe_extension` over TIME/IPI/
  RFENCE/HSM/SRST), SBI TIME (`set_timer` arm/re-arm/disarm), four Sstc-driven VS timer
  interrupts and one SBI IPI VS software interrupt, issues SBI RFENCE `remote_fence_i`,
  and prints deterministic `SIMIR_KVM_GUEST_SBI_OK`/`SIMIR_KVM_GUEST_TICKS` (checksum)
  lines through the 8250 MMIO exit path before `SIMIR_KVM_GUEST_RTOS_OK`; the host prints
  `SIMIR_KVM_HOST_DONE` and fails closed via `SIMIR_KVM_HOST_FAIL` plus kernel poweroff.
  QEMU 11.2.0 (`-M virt,aia=aplic-imsic,aia-guests=1`, the hypervisor-aia oracle CPU,
  `-smp 1`) matches markers and checksum. The gate also pauses each KVM initrd entry with
  `--checkpoint-at` inside the VS timer loop, resumes, and requires paused+resumed stdout
  equal to the uninterrupted run plus byte-identical final checkpoints. The frozen
  `kvm-guest`/`kvm-smp` ext4 rootfs pins stay unchanged. Limits: the guest is a
  freestanding OS-like runtime (no full guest userspace, bare VS-stage without Sv39 page
  tables), one vCPU per guest (second-vCPU guest preemption remains `HOST-03`), no
  WFI/SBI DBCN/console/HSM start/PMU/STA/FWFT/legacy calls; evidence in the
  [HOST-01 closure](../audits/2026-12-28-host01-kvm-completeness.md). Remaining H limits
  are listed in [ISA.md §6](../ISA.md#6-not-included-in-this-release-and-known-limitations).

## 9. CPU vector profiles (ADR 0025, ADR 0035)
Core: [core-system-runtime.md](core-system-runtime.md) §1-§2 and [isa-ir.md](isa-ir.md) §2-§4.
Modules: [simctl/tests/rvv_guest.rs](../../src/rust/simctl/tests/workloads_linux.rs),
[tests/linux/workloads/](../../tests/linux/workloads/),
[simctl/tests/rvv_fp_guest.rs](../../src/rust/simctl/tests/workloads_linux.rs),
[tests/linux/workloads/](../../tests/linux/workloads/).
- `Extension::Zve64x` bit 18; `--profile rvv` = svadu + Zve64x (bits `0x47fff`), keeps the default non-AIA `virt` board, and advertises `zve32x`/`zve64x` in the DTB ISA list.
- RVV 1.0 integer subset at VLEN=128, ELEN=64 (Zve64x): vector CSRs, `mstatus.VS` gating, integer/fixed-point/mask/permute/reduction ops, unit/strided/indexed/segment/mask/whole and fault-only-first memory ops with precise `vstart` traps. Vector FP and full V are outside this profile.
- Checkpoint: the `rvv` section appends 32 x 16 B vector registers plus 6 u64 CSR words (560 B total; `harts` state 1786 B) with fail-closed `InvalidRvv*` decode and `mstatus.VS` bits; `STATE_ABI` stays 2 and earlier profile payloads stay unchanged.
- Oracle/tests: `ORACLE_RVV_CPU` (frozen base plus `zve64x=true,vlen=128,elen=64`) lives in
  [simctl/tests/rvv_guest.rs](../../src/rust/simctl/tests/workloads_linux.rs); the 2 guests
  ([rvv.c](../../tests/linux/workloads), [checkpoint.c](../../tests/linux/workloads))
  run against QEMU 11.2.0 and simIR, with checkpoint split/resume at step 100
  byte-identical to the uninterrupted run and cross-profile restore refused.
  Probe evidence is in gitignored `evidence/log/x-rvv/`.

## 10. Accelerator board specifics (ADR 0036)
Core: [core-system-runtime.md](core-system-runtime.md) §6/§8 and [isa-ir.md](isa-ir.md) §6.
Modules: [accel/lib.rs](../../src/rust/accel/lib.rs),
[fabric/memory/tcm.rs](../../src/rust/fabric/memory/tcm.rs),
[machine/platform/memory.rs](../../src/rust/machine/platform/memory.rs),
[machine/tests/accel.rs](../../src/rust/machine/tests/accel.rs),
[tests/linux/workloads](../../tests/linux/workloads).
- `BoardSpec::virt_accel()` (`--board virt-accel`, config `board = virt-accel`) is the deterministic NPU accelerator domain on `virt-accel`: it adds a non-DTB NPU mailbox window at `0x0010_2000` (4 KiB, minimum `0x68` bytes) with 4 KiB ITCM/DTCM and an 8-entry command queue; the board profile, DTB, CPU map and existing board presets are unchanged. Matrix registers `0x48..0x64` and command kinds 5–8 (`MatLoad`/`MatStore`/`MatMul`/`MatTranspose`) are additive on the same window.
- Each machine dispatch advances the device by one cooperative quantum before the hart
  step; the same tick services two-phase DMA. Shared-RAM DMA events and synthetic
  per-command commit events carry `DomainTag::accelerator(0)`; trace prefixes
  `domain=accel:0`, while RVFI and CPU timing skip non-Hart domains.
- The canonical `npu_mac8` workload (`DmaIn a/b`, `VecMac Mac 8 lanes`, `DmaOut`, `Fence`)
  yields `[10,22,36,52,70,90,112,136]` and FNV-1a checksum `0x6ccdd99519dfc92d`; TCM/DMA
  events and checkpoint state are verified by the guest [npu_mac.c](../../tests/linux/workloads) and golden model.
- Checkpoint board identity appends accelerator geometry only for boards with `accel`;
  accelerator state is a versioned payload (`ACCEL_STATE_VERSION=2`, including 16 matrix
  tiles) inside the devices section, and restore fails closed on v1/corrupt state and
  cross-board/cross-profile attempts.
- Oracle: QEMU has no model for this simIR-specific accelerator, so evidence is the Rust
  golden model, the self-checking guest and an optional env-located Tier-1 probe
  in [machine/tests/accel.rs](../../src/rust/machine/tests/accel.rs); no external probe is
  maintained.
## 11. SIMT board specifics (ADR 0039)
Core: [core-system-runtime.md](core-system-runtime.md) §6/§8 and [isa-ir.md](isa-ir.md) §6. Modules: [simt/lib.rs](../../src/rust/simt/lib.rs), [machine/tests/simt.rs](../../src/rust/machine/tests/simt.rs).
- `BoardSpec::virt_simt()` adds the ACC-04 SIMT window at `0x0010_3000` (4 KiB, 4 KiB shared memory, one 8-lane warp; `DomainTag::accelerator(1)`, `SIMT_STATE_VERSION=1`); `virt-simt-1g` adds 1 GiB RAM.
- Canonical `simt_warp8` (`vec_mac` + `dot_reduce`) yields 9 words ending 492 and FNV-1a `0xf64dc49795f803a6`; the golden model is shared with [simt/lib.rs](../../src/rust/simt/lib.rs) and [machine/tests/simt.rs](../../src/rust/machine/tests/simt.rs). Real Linux SIMT/SIMD coverage is the `simt`/`simd` initrd gate in [ISA.md §8](../../docs/ISA.md#8-workload-coverage-and-uncovered-items), and baseline rows are in [baseline.md](../../docs/performance/baseline.md).
## 12. PCIe board specifics (ADR 0053)
- `BoardSpec::virt_aia_pcie()`/`-1g`: `virt-aia` plus GPEX ECAM `0x3000_0000`/`0x1000_0000`, MMIO32 `0x4000_0000`/`0x4000_0000`, MMIO64 `0x4_0000_0000`/`0x4_0000_0000`, PIO `0x0300_0000`/`0x1_0000`; host bridge `00:00.0` (`1b36:0008`) and endpoint `00:01.0` (`1b36:0005`: pci-testdev BAR0/BAR1 byte protocol plus simIR MSI/MSI-X capabilities and BAR2 table/PBA/doorbell); DTB `/soc/pci@30000000` (`pci-host-ecam-generic`, ranges/bus-range, 16-entry interrupt-map to APLIC_S `0x20..=0x23`, `msi-parent` S IMSIC), from_dtb round-trip, checkpoint tag 3 + endpoint state; frozen boards/DTBs unchanged.
- Evidence: [pcie.rs](../../src/rust/devices/pcie.rs), [plat09_pcie.rs](../../src/rust/simctl/tests/plat09_pcie.rs) shared QEMU 11.2.0 `-device pci-testdev` enumeration/BAR/PIO guest and MSI/MSI-X guest, [plat09_pcie_linux.rs](../../src/rust/simctl/tests/plat09_pcie_linux.rs) Linux initrd gate; ACS/AER/ATS/PASID/IOMMU excluded ([ADR 0053](../../docs/adr/0053-pcie-minimal-subsystem.md)).
- IOMMU (ADR 0054, PLAT-10): `virt-aia-pcie-iommu` adds platform `riscv,iommu` at `0x0301_0000`/`0x1000` (DTB node + PCIe `iommu-map`, APLIC_S wires 36..=39), `iommu-testdev` `00:02.0` DMA endpoint, untagged Sv39 subset, base DC, CQ/FQ/PQ, TR debug, tag-4 identity and fail-closed state; evidence [iommu.rs](../../src/rust/devices/iommu.rs), [plat10_iommu.rs](../../src/rust/simctl/tests/plat10_iommu.rs) QEMU 11.2.0 `iommu-sys=on` parity and checkpoint resume; PASID/SVA, ATS/PRI, MSI remapping/MRIF, HPM, G-stage, NAPOT/PBMT, Sv48/57, MSI notification and Linux driver integration excluded ([ADR 0054](../../docs/adr/0054-riscv-iommu-minimal-host-bridge-subset.md)).
