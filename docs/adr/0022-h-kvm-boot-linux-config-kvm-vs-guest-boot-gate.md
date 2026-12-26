# 0022 — H-KVM-BOOT: Linux 7.3 LTS `CONFIG_KVM=y` host launching a VS guest boot gate

Date: 2026-12-26 (H-track marker-level end of [0014](0014-h-aia-x-t-phasing.md), re-phased by
[0018](0018-community-follow-strategy-and-rephasing.md); follows H-VIRT-IRQ ADR 0021 and
reuses its `h-virt` profile and boards).
Status: accepted and implemented in `4f15077e` (review follow-ups and gate rerun) on top of `d7ce9f29` on top of `5b194c88`. Frozen `c5`/`x1`/`x2`/`aia`/`h`/`h-virt`
profile bitmasks, `testkit::ORACLE_CPU`, `testkit/lib.rs`, `tests/guest*`,
`simctl/tests/linux_boot.rs`, `simctl/tests/h_virt_linux_boot.rs` and all existing gate
semantics stay untouched; frozen `c5`/`x1`/`x2`/`aia` checkpoint payloads (1226/1358 B)
stay untouched, while `h`/`h-virt` append an 8-byte `senvcfg` section (1451/1689 B).

## Context
H-VIRT-IRQ (ADR 0021) delivered the `h-virt` profile (AIA×H, VGEIN, guest interrupt files,
H-AIA CSRs) and a Linux 7.3 LTS boot gate whose markers cover Linux KVM probing the
hypervisor extension with one guest external interrupt. That gate stops at a minimal S-mode
`/init` printing `SIMIR_LINUX_INIT_OK`: the kernel never acts as a KVM host, never creates a
VM or VCPU and never enters VS mode.

H-KVM-BOOT closes the H-track ladder by booting the same Linux 7.3 LTS image (built with
`CONFIG_KVM=y`, `CONFIG_KVM_MMIO=y`, `CONFIG_VIRTUALIZATION=y`, `CONFIG_DEVTMPFS=y`,
`CONFIG_DEVTMPFS_MOUNT=y`, `CONFIG_RISCV_ISA_V=y`, `# CONFIG_KPROBES is not set` in
`.stage/vendor/linux-7.3/.config`) as the host and having a PID 1 userspace init drive
`/dev/kvm`: create a VM and a VCPU, map a flat guest payload at guest physical
`0x8000_0000`, enter VS mode through `KVM_RUN`, and forward the VS guest's UART bytes from
`KVM_EXIT_MMIO` back to stdout. Marker level only: the VS guest prints one marker line and
spins.

QEMU 11.1.3 `-M virt,aia=aplic-imsic,aia-guests=1` with the `h-virt` oracle CPU is the
oracle; the OpenSBI v1.9 `fw_dynamic.bin` and Linux 7.3 `Image` are the same env-located
assets as the other Linux gates (`SIM_LINUX_FW`/`SIM_LINUX_KERNEL`).

## Decision
1. **Freestanding KVM host init (`tests/linux/kvm_init.c`).** The initramfs has no libc, so
   the init uses raw riscv64 syscalls (write 64, read 63, openat 56, close 57, ioctl 29,
   mmap 222, mknodat 33, mkdirat 34 through one `ecall` helper taking a0..a5/a7; `-EINTR`
   is 4). As PID 1 it `mkdirat("/dev", 0755)` + `mknodat("/dev/kvm", S_IFCHR|0600,
   (10 << 8) | 232)` (the KVM misc device; devtmpfs usually already provides it), opens
   `/dev/kvm` `O_RDWR`, requires `KVM_GET_API_VERSION` (0xAE00) == 12, then
   `KVM_CREATE_VM` (0xAE01), `KVM_CREATE_VCPU` (0xAE41, 0), `KVM_GET_VCPU_MMAP_SIZE`
   (0xAE04), `mmap(MAP_SHARED)` of the `kvm_run` page, an anonymous 64 KiB guest-RAM
   mapping (`MAP_PRIVATE|MAP_ANONYMOUS`, fd -1), reads `/guest.bin` from the initramfs
   (non-empty, <= 64 KiB), registers it with `KVM_SET_USER_MEMORY_REGION` (0x4020AE46,
   slot 0, flags 0, `guest_phys_addr = 0x8000_0000`, page-rounded `memory_size`,
   `userspace_addr`), and sets the VCPU entry with `KVM_SET_ONE_REG` (0x4010AEAC) for
   `KVM_REG_RISCV_CORE_PC` = `0x8030_0000_0200_0000` (`KVM_REG_RISCV 0x8000_... |
   SIZE_U64 0x0030_... | CORE (0x02 << 24) | reg 0`) to `0x8000_0000`. It then loops on
   `KVM_RUN` (0xAE80, at most 256 exits, `-EINTR` retried): every exit must be
   `KVM_EXIT_MMIO` (6) with `is_write`, `phys_addr == 0x1000_0000` and `len == 1`; the byte
   is written to stdout and compared byte-for-byte with `"SIMIR_KVM_GUEST_ENTRY_OK\n"`.
   After the last byte it prints `SIMIR_KVM_HOST_DONE` and spins (PID 1 never exits); any
   failure prints `SIMIR_KVM_HOST_FAIL stage=<s> rc=<dec>` and spins. The `kvm_run` prefix
   mirrors the uapi layout (exit_reason at offset 8, union at 32, `mmio {phys_addr 32,
   data[8] 40, len 48, is_write 52}`) and is accessed `volatile`.
2. **Flat VS guest payload (`tests/linux/kvm_guest.S`).** `.option norvc`, linked at
   `0x8000_0000`, no stack: it walks `"SIMIR_KVM_GUEST_ENTRY_OK\n"` and writes each byte
   with an explicit 1-byte `sb t1, 0(t2)` to the 8250 UART window `0x1000_0000`, then
   spins. That store targets a GPA outside the KVM memslot, so it faults in G-stage
   (VS-stage is Bare) and Linux `kvm_riscv_vcpu_mmio_store` decodes the faulting `SB` from
   `htinst` (KVM fills transformed instructions with bit 0 set when it cannot rely on the
   original encoding), copies guest register `t1` from `kvm_riscv_vcpu_mmio_store`'s
   `GET_RS2` into `run->mmio`, and returns `KVM_EXIT_MMIO`; the next `KVM_RUN` performs
   `mmio_return`, advancing the guest `sepc` by the 4-byte instruction. Because the store
   is a real guest instruction with `htinst` bit0=1, the KVM host path never needs
   `HLV`/`HLVX`/`HSV` or instruction-fetch emulation, i.e. the H-extension surface required
   is exactly the HS/VS banking, `sret`/`swap_hypervisor_regs`, `htinst` transformation and
   two-stage G-stage fault path already implemented in ADR 0020/0021.
3. **Guest ELF -> flat image and initramfs builder (`simctl/tests/h_kvm_boot.rs`).**
   `guest_flat_from_elf` validates an ELF64 little-endian `EM_RISCV` (243) image, copies
   the `PT_LOAD` segments at/above `0x8000_0000` (lld emits an extra ELF-header `PT_LOAD`
   at `0x10000` for a `-Ttext=0x80000000` bare link; it is skipped because the KVM memslot
   only maps the payload), and requires `base == entry == 0x8000_0000` and `<= 64 KiB`.
   `build_kvm_initramfs` compiles `kvm_init.c` (`-Ttext=0x10000 -e _start`, the same flag
   set as `tests/linux/init.c`) and `kvm_guest.S` (`-Ttext=0x80000000`), appends newc cpio
   entries `init` (0100755) and `guest.bin` (0100644) plus the trailer, and keys the
   output on the two source files, compiler/linker identity (path, size, mtime) and the
   flag list (`hkvm-minimal-init-v1`) -> `evidence/log/h-kvm/hkvm-minimal-init-{fnv16}.cpio`.
4. **Gate and evidence.** New ignored/cached `simctl/tests/h_kvm_boot.rs` (default UT
   `h_kvm_linux_gate_oracle_and_board_derivation` + ignored gate
   `h_kvm_linux_vs_guest_matches_qemu`, prints `HKVM_LINUX_GATE`). It uses
   `BoardSpec::qemu_virt_h_virt_1g()` (`profile_bits=0x3ffff`, harts=1, S-level IMSIC with
   one guest file, `riscv,guest-index-bits = 1`), its own copy `oracle_hvirt_cpu()` derived
   from the frozen `testkit::ORACLE_CPU` (never editing `testkit/lib.rs`), and the DTB
   generated by `machine::boot::prepare_boot` for its own initramfs (asserted to contain
   `smaia`/`ssaia`/`h`/`riscv,imsics`/`riscv,aplic`/`riscv,guest-index-bits` and no
   `riscv,plic0`/`sifive,plic`; QEMU `-dtb` does not patch `/chosen/linux,initrd-end`, so
   the DTB must match the 8,960-byte initramfs). QEMU runs
   `-M virt,aia=aplic-imsic,aia-guests=1 -cpu <hvirt cpu> -m 1024 -smp 1 -nographic
   -monitor none -no-reboot -bios <fw> -kernel <Image> -initrd <cpio> -append
   "console=ttyS0 rdinit=/init" -dtb <dtb>`. The 12 `REQUIRED` markers are `OpenSBI v1.9`,
   `Platform IPI Device         : aia-imsic`, `Linux version 7.3`, `riscv-intc: 64 local
   interrupts mapped using AIA`, `kvm [1]: hypervisor extension available`, `kvm [1]: AIA
   available with 1 guest external interrupts`, `riscv-imsic: interrupt-controller@28000000:
   hart-index-bits: 0,  guest-index-bits: 1`, `riscv-imsic: interrupt-controller@28000000:
   per-CPU IDs 255 at base address 0x0000000028000000`, `riscv-aplic
   d000000.interrupt-controller: 96 interrupts forwarded to MSI base 0x0000000028000000`,
   `Run /init as init process`, `SIMIR_KVM_GUEST_ENTRY_OK`, `SIMIR_KVM_HOST_DONE`.
   Forbidden markers are `riscv,plic0`/`sifive,plic`/`PLIC`, `LINUX_FORBIDDEN`, and
   `SIMIR_KVM_HOST_FAIL`. Budgets: 3B steps in 2M-step chunks with a 3600 s wall deadline
   (the boot is the same ~1.56B-step Linux 7.3 `trace_eval_init` workload as the h-virt
   gate plus the tiny KVM host/guest work). Logs and metadata are content-digest cached
   (`hkvm-linux-qemu-v1` / `hkvm-linux-simir-v1` with salt `hkvm-1g-up`) under gitignored
   `evidence/log/h-kvm/` as `hkvm-linux-{qemu,simir}-{digest}.log/.txt` plus the DTB copy.
   The default UT pins the oracle CPU keys, the board's devices/profile, the shared
   source constants (`SIMIR_KVM_GUEST_ENTRY_OK`, `SIMIR_KVM_HOST_DONE`,
   `SIMIR_KVM_HOST_FAIL`, `GUEST_PHYS_BASE 0x80000000`, `UART0_PHYS 0x10000000`,
   `KVM_REG_RISCV_CORE_PC`, `li t2, 0x10000000`, `sb t1, 0(t2)`) and a synthetic ELF64
   flat-extraction round trip. QEMU 11.1.3 calibrates the gate: digest
   `007cf97905847f61`, 4,406 ms, 13,252-byte log, 3,036-byte DTB, 8,960-byte cpio (12
   markers, no forbidden marker). The simIR run on `qemu-virt-h-virt-1g` (harts=1) reaches
   `SIMIR_KVM_HOST_DONE` at 1,565,650,237 steps, 46,857 traps (1,565,603,380 retired
   insts, step factor 1.000030) in 1,881,296 ms (1,881.3 s wall, 1,201.6 ns/dispatch,
   RTF 12.02, 0.832 MIPS): digest `f1131bcd2ee525ca`, 13,281-byte / 220-line log
   (`evidence/log/h-kvm/hkvm-linux-simir-f1131bcd2ee525ca.log`), the same 3,036-byte DTB
   and 8,960-byte cpio. Against the h-virt gate (1,560,938,864 steps, 45,916 traps) the
   KVM host init and VS guest add 4,711,373 dispatches (+0.30%) and 941 traps; the h-virt
   wall time (1,884.3 s) is the same boot class and the gap is host load (both single
   cold runs).
5. **Out of scope / honest limits.** Marker level only: the VS guest uses no SBI services,
   no interrupts, no timers and no page tables, and no guest OS runs inside it; the host
   and guest are single-hart; there is no KVM-host checkpoint; KVM runs with TCG (no
   hardware acceleration); only `pc` is set through `KVM_SET_ONE_REG`; `KVM_EXIT_MMIO` on
   the 8250 window is the only exit kind exercised; `/dev/kvm` assumes the kernel's
   `CONFIG_DEVTMPFS`/`CONFIG_DEVTMPFS_MOUNT` and the 10:232 misc device number; no
   Svvptc/Svnapot/svade and no CMO (I-072); no performance claim (QEMU wall time is a
   different interpreter class, not a same-work comparison).
6. **S-mode `senvcfg` CSR (0x10a) for the KVM host path.** The first simIR run of the gate
   stops in the kernel with an illegal-instruction Oops at `kvm_riscv_vcpu_enter_exit`:
   the HS-mode swap sequence executes `csrrw senvcfg` (after the already-implemented
   `scounteren` swap) and simIR had no `senvcfg` CSR. The core adds
   `csr::SENVCFG = 0x10a` to the isa metadata (S-mode, read-write) and a `State::senvcfg`
   word with QEMU 11.1.3 semantics (`[CSR_SENVCFG]`): one shared storage word for HS and
   VS (no banked `vsenvcfg`), write mask `FIOM|CBIE|CBCFE|CBZE = 0xf1` (SVADU adds no
   `ADUE` bit to `senvcfg` in QEMU 11.1.3), reset 0, M/S readable-writable, U-mode illegal
   (virtual instruction under V=1), and the same behavior on the H-aware CSR path.
   Checkpoint: the 8-byte `senvcfg` word is appended after the existing sections for H
   profiles only (`h` 1443 -> 1451 B, `h-virt` 1681 -> 1689 B; frozen `c5`/`x1`/`x2` 1226 B
   and `aia` 1358 B unchanged, `STATE_ABI` stays 2); decode fails closed with
   `InvalidSenvcfg` on bits outside the mask. UTs: metadata lookup, non-H mask/privilege,
   H HS/VS sharing and U-mode fault classes, H/h-virt checkpoint round-trip and
   fail-closed validation.

## Alternatives rejected
- **Run a purpose-built KVM test or an S-mode guest instead of Linux `/dev/kvm`.** Only the
  real `KVM_CREATE_VM`/`KVM_CREATE_VCPU`/`KVM_SET_USER_MEMORY_REGION`/`KVM_RUN` path in
  `arch/riscv/kvm` proves a Linux KVM host on simIR; a custom harness would not exercise
  the kernel's VS enter/exit sequence (`__kvm_riscv_switch_to`, `sret`, `htinst` decode,
  `mmio_return`).
- **Use a word store or a richer device (virtio/fw_cfg) for the guest marker.** A single
  `sb` to the unmapped UART GPA is the smallest store that produces `KVM_EXIT_MMIO` with
  `len == 1`, needing no device negotiation and no second KVM exit path.
- **Require HTINST fallthrough with `HLV`/`HLVX`.** KVM only reads the guest instruction
  when `htinst` bit0 is 0; a normal guest `SB` produces a transformed `htinst` that KVM
  decodes directly, so the gate does not demand unprivileged hypervisor-load emulation.
- **Reuse `linux_boot.rs`/`h_virt_linux_boot.rs` helpers or the h-virt gate DTB.** Editing
  `testkit/lib.rs` or an existing gate file invalidates its cached Linux-gate digest, and
  the h-virt DTB's `/chosen/linux,initrd-end` does not match the new initramfs (QEMU
  `-dtb` does not patch it), so a self-contained gate file and a `prepare_boot` DTB keep
  every existing gate cache valid.
- **Add a new profile or trap/translation capability for the KVM host path.** The
  host/guest sequence only needs HS/VS banking/traps, two-stage translation and `htinst`,
  all present on `h-virt` since ADR 0020/0021; only the missing S-mode `senvcfg` CSR
  (Decision 6) had to be added, and no new profile or frozen bitmask is introduced.

## Consequences
- No new profile and no bitmask change: `h-virt` keeps `0x3ffff` and every earlier bitmask
  and DTB is unchanged. Core adds only the S-mode `senvcfg` CSR (metadata, `State` field,
  QEMU mask/sharing rules, H-profile checkpoint section): frozen `c5`/`x1`/`x2` (1226 B)
  and `aia` (1358 B) checkpoint payloads stay unchanged; `h`/`h-virt` become 1451/1689 B
  with `STATE_ABI` still 2 and fail-closed `InvalidSenvcfg` decode; non-H checkpoint
  restore resets `senvcfg` to 0 (no non-H gate or guest writes it). Existing gate caches
  (`linux_boot.rs`, `aia_linux_boot.rs`, `h_virt_linux_boot.rs`) keep their digests
  because their test executables, assets and DTBs are untouched.
- New `tests/linux/kvm_init.c`, `tests/linux/kvm_guest.S` and
  `simctl/tests/h_kvm_boot.rs` (one default UT + one ignored/cached gate); no new Cargo
  dependency, no `unsafe`, no `SIMIR_*` switch.
- Default integration tests gain one test and one ignored gate; the gate log and metadata
  live under gitignored `evidence/log/h-kvm/`; the Linux 7.3 boot cost (~1.56B steps,
  ~31.5 min wall) is the same class as the h-virt gate.
- The H-track ladder of ADR 0014/0018 reaches its marker-level end (**H-KVM-BOOT** after
  **X-AIA**, **H-STAGE2**, **H-VIRT-IRQ**); remaining H limits are the I-072 list (no
  Svvptc/Svnapot/svade, GEILEN 7, single-hart gates, marker-level KVM guest, no
  KVM-host checkpoint); **X-CMO** stays conditional.
