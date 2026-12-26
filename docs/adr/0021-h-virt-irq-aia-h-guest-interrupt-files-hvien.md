# 0021 — H-VIRT-IRQ: AIA×H `h-virt` profile, VGEIN/guest interrupt files, `hvien`/`hvictl`/`hviprio` and H-AIA CSR paths

Date: 2026-12-26 (H-track stage of [0014](0014-h-aia-x-t-phasing.md), re-phased by
[0018](0018-community-follow-strategy-and-rephasing.md); follows H-STAGE2 ADR 0020 and
reuses the X-AIA IMSIC/APLIC devices of ADR 0019).
Status: accepted and implemented in `1a4208ea` on top of `fb5ad189`. Frozen `c5`/`x1`/`x2`/`aia`/`h` profile
bitmasks, `testkit::ORACLE_CPU`, `testkit/lib.rs`, `tests/guest`, `simctl/tests/linux_boot.rs`
and all existing gate semantics and payload lengths stay untouched.

## Context
H-STAGE2 (ADR 0020) delivered the `h` profile with H/VS privilege, two-stage translation,
HFENCE and an H checkpoint section, but deliberately at GEILEN=0: `hgeie` read-only zero,
`hgeip` reads zero, no guest interrupt files and no AIA×H combination. X-AIA (ADR 0019)
delivered the S-level IMSIC host page (one 4 KiB page per hart), the APLIC and the `aia`
profile. The next vertical stage is the AIA×H path a hypervisor and a KVM host use:
guest interrupt files selected by `hstatus.VGEIN`, `hvien`/`hvip`/`hviprio1/2`/`hvictl`,
the VS-level indirect CSRs (`vsiselect`/`vsireg`/`vstopei`/`vstopi`), the S-level IMSIC
guest-file window and the DTB `riscv,guest-index-bits` property, plus a Linux 7.3 LTS boot
gate whose markers cover Linux KVM probing the hypervisor extension with one guest
external interrupt.

QEMU 11.1.3 `-machine virt,aia=aplic-imsic,aia-guests=1` with the `h-virt` oracle CPU is
the oracle. Probes in gitignored `evidence/log/h-virt-probe/` (`boot-haia-g1.log`,
`haia-g1.dts`, `probe-hvirt.sh`) pin the guest file 1 page at `0x2800_1000` (stride
`0x2000`, `guest-index-bits = 1`), the `hviprio1/2` reset values, the `hvien`/`hvictl` WARL
masks, the `VSTOPI`/`VSTOPEI` encoding and the Linux KVM/AIA markers.

## Decision
1. **New cumulative profile `h-virt`.** `Extension::H` stays bit 17; the new profile is
   `aia` + H: `Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia_h()`
   with bits **`0x3ffff`** (all of bits 0..17); `from_bits` rejects bit >= 18 and every
   earlier bitmask (`c5` 0x0eff, `x1` 0x3fff, `x2` 0x7fff, `aia` 0x1ffff, `h` 0x27fff) is
   unchanged. CLI `--profile c5|x1|x2|aia|h|h-virt` on `run`/`timing`/`boot`/`debug gdb`
   (default `c5`); `--profile h-virt` without `--board` selects `qemu-virt-h-virt`
   (`boot`: `qemu-virt-h-virt-1g`), two new BoardSpec presets that are the AIA presets with
   one supervisor guest interrupt file per hart (`AiaConfig::imsic_s_guest_bits = 1`) and
   `smaia`/`ssaia`/`h` in the DTB extension list. The oracle strings live only in the new
   test files: `ORACLE_H_VIRT_CPU` in `simctl/tests/h_virt_guest.rs` and
   `oracle_hvirt_cpu()` in `simctl/tests/h_virt_linux_boot.rs`, both derived from the
   frozen `testkit::ORACLE_CPU` (never edited in `testkit/lib.rs`).
2. **H-AIA CSRs and QEMU raw RMW/VI rules.** `isa::metadata::csr` registers 8 H-AIA CSRs
   in `lookup_profile`: `hvien` 0x608, `hvictl` 0x609, `hviprio1` 0x646, `hviprio2` 0x647,
   `vstopei` 0x25c, `vstopi` 0xeb0 (read-only) gated on `H && Ssaia`;
   `vsiselect` 0x250, `vsireg` 0x251 gated on `H && (Smaia || Ssaia)`. Because the `h`
   profile is non-AIA, all eight are absent there. `stopi` (0xdb0) and `mtopi` (0xfb0)
   encode bits[11:10]=3, so QEMU treats them as read-only; the metadata now marks them
   `read_only: true` (writes raise illegal instruction instead of being dropped), while a
   pure read (`csrrs rd, stopi/mtopi, x0`) stays legal and a write-intent form with a zero
   source still traps, matching QEMU's encoding-level `riscv_csrrw_check` (the same rule is
   applied on the non-H AIA path, so `aia_probe`'s MTOPI reads keep passing).
   `hart/arch/csr.rs` implements the QEMU 11.1.3 contract on a raw
   `(new_val, wr_mask)` RMW path (`h_csr_rmw`/`h_csr_op`, returning an `AiaOutcome` that
   `exec.rs` dispatches to the bus IMSIC or the local `VSTOPI` path):
   - WARL/reset: `hvien` writable bits `LOCAL_INTERRUPTS` (`~0xffff`); `hvip` writable
     `VS_MODE_INTERRUPTS | LOCAL_INTERRUPTS` (`0x444 | ~0xffff`); `hvictl` valid mask
     `(1<<30)|(0xfff<<16)|(1<<8)|0xff` (VTI/IID/IPRIO/IPRIOM/EIID); `hviprio1/2` reset to
     `0xffffff0015001400` / `0x05080b0e1b1e2124` with QEMU's rdzero slots forced to zero
     (writable guest slots bits 1, 5 and 13..23); `hstatus.VGEIN` is a 6-bit field;
     `vsiselect` is 9 bits (0..=0x1ff); `hgeie`/`hgeip` are limited to GEILEN bits
     (bit 0 always 0).
   - Raw interrupt views: `h_rmw_hvien64`, `h_rmw_sie64`/`h_rmw_sip64`,
     `h_hvip_alias`/`h_hvip_read` (HVIP/VSIP alias of `mip` and `hvip` storage with QEMU's
     alias/nalias masks), `sgeip_bit` (`hgeie & hgeip`), `vs_pending_mask`/`vsirq_pending`
     (`(all_pending & mideleg & hideleg) | (hvip & hvien & !hideleg & vsie)`),
     `mip_derived_vs`/`mip_value_h` (derived VSEIP from the selected guest file line and
     VSTIP from `vstimecmp`/`htimedelta`), and `h_sie_read`/`h_sip_read` (a VS-mode access
     with `hvictl.VTI` faults even on read). The `hvictl.VTI` check on `stimecmp` follows
     QEMU's `write_stimecmp`, which `riscv_csrrw_do64` calls only for a non-zero write
     mask: a `csrrs`/`csrrc` whose non-`x0` source is zero reads `vstimecmp` without
     trapping, while a non-zero mask (and `csrrw`/`csrw`) raises virtual instruction.
   - Indirect AIA paths: `h_aia_xlate_vs` maps VS-mode `SISELECT`/`SIREG`/`STOPEI` to
     `VSISELECT`/`VSIREG`/`VSTOPEI`; `h_aia_xireg_rmw` serves `iprio` selectors 0x30..0x3f
     locally and IMSIC selectors 0x70..0xff/0x200 through the bus; error mapping follows
     QEMU (`VirtualInstruction` cause 22 when V=1 targets a guest indirect register or
     `vgein`/VTI makes the register inaccessible, else `IllegalInstruction`); `h_aia_vstopi_value`
     reproduces QEMU's `read_vstopi`: VTI injection (`hvictl.IID`/`IPRIO`) first, then the
     selected guest file's TOPEI priority (identity + priority with the `0x100`/`0x10000`
     layout), IPRIOM vs default priority tables, and the interrupt identity/priority
     selection.
3. **IMSIC guest interrupt files and board plumbing.** `devices/interrupt/imsic.rs`
   generalizes the S-level IMSIC: `1 + guests` pages per hart (page 0 host, pages
   1..=guests guest files) with per-hart stride `0x1000 << guest_bits(guests)` where
   `guest_bits(g) = ceil(log2(g + 1))`; `MAX_GUESTS = 7` (QEMU
   `VIRT_IRQCHIP_MAX_GUESTS`); an M-level IMSIC rejects `guests != 0`; the MSI write at
   page offset 0 targets the addressed page; stride holes past the guest files are unmapped
   (`BadAccess`); guest pages drive `guest_lines(hart)` (the `hgeip` mask, bit 0 zero); and
   `rmw_with(hart, privilege, virt, vgein, isel, new_val, wr_mask)` serves guest file
   `vgein` while `virt` is set (`vgein == 0` or `> guests` is rejected) instead of the host
   page. The device codec appends a guest-geometry byte only when `guests != 0`, so the
   existing AIA boards' device bytes stay identical. `DeviceSpec::Imsic` gains `guests`;
   `NativeDevice`/`Memory` expose `guest_lines(hart)`; `Bus::imsic_rmw` and `IrqLines` gain
   `virt`/`vgein` and `hgeip`. `BoardSpec::s_imsic_geilen()` derives GEILEN from the
   board's S-level IMSIC guest count and `Machine`/`SmpMachine`/`BootMachine`/GDB inject it
   via `Hart::set_geilen` at construction and after checkpoint restore (GEILEN is platform
   state, never serialized). The DTB writer emits `riscv,guest-index-bits` and the enlarged
   S-level window (`harts * (imsic_hart_size << guest_bits)`) only when `guest_bits != 0`;
   the FDT reader accepts `riscv,guest-index-bits` 0..=3 on an S-level IMSIC (external DTBs
   pack guest files tightly: `guests = 2^bits - 1`), rejects it on M-level IMSICs, and
   `BoardSpec::validate` restricts IMSIC `guests` to `2^k - 1` (0, 1, 3, 7) so a guest count
   cannot silently reinterpret across the DT round trip; `BoardSpec::from_dtb` selects the
   `h-virt` default profile when the CPU advertises both AIA and `h`.
4. **State/checkpoint.** `State` stores the H-AIA state (`hgeip`, `hvien`, `hvip`,
   `hvictl`, `vsie`, `vsiselect`, `hviprio[64]`, `geilen`; `geilen` is derived and never
   serialized). For `H && Ssaia` profiles `encode_checkpoint` appends **106 bytes**
   (`vsiselect` u16, `hvictl`/`hvien`/`hvip`/`vsie`/`hgeip` u64 LE, 64-byte `hviprio`), so
   an `h-virt` payload is **1681 bytes** (`1226 base + 132 AIA + 217 H + 106 H-AIA`); the
   `c5`/`x1`/`x2` 1226, `aia` 1358 and `h` 1443 byte payloads are unchanged and
   `STATE_ABI` stays 2. Decode fails closed with `InvalidAiaSelect` (`vsiselect > 0x1ff`),
   `InvalidHInterrupt` (`hvictl`/`hvien`/`hvip`/`vsie`/`hgeip` mask violations),
   `InvalidAiaPriority("hviprio slot")` (non-zero rdzero/non-writable slot), `Truncated` and
   `TrailingBytes`; cross-profile restore under `qemu-virt`/`c5`, `x1`, `x2`,
   `qemu-virt-aia`/`aia` and `qemu-virt`/`h` exits 2 (`cannot restore`).
5. **Tests and evidence.**
   - New `tests/guest-h-virt/{hvirt.h,hvirt_probe.c,hvirt_checkpoint.c}` built on the
     unchanged `tests/guest-h/{h_harness.S,h_link.ld}` layout (M->HS boot, `h_m_hook`,
     `h_enter_vs`, H/VS CSRs by number, frozen toolchain march plus `_h`). Driven by
     `simctl/tests/h_virt_guest.rs` against QEMU 11.1.3
     `-machine virt,aia=aplic-imsic,aia-guests=1` with `ORACLE_H_VIRT_CPU` and
     `simctl run --board qemu-virt-h-virt --profile h-virt`:
     `hvirt_probe` (reset/WARL of `hvien`/`hvictl`/`hviprio1/2`/`hstatus.VGEIN`/`hgeie`,
     guest file 1 through `vsiselect`/`vsireg` and the VS aliases, MSI injection into the
     guest page -> `hgeip` -> SGEIP/VSEIP, `VSTOPI`/`VSTOPEI`, `hvip/hvien/vsie` injection,
     `hvictl.VTI` read faults, virtual-instruction/illegal-instruction matrix, priority
     fallback) and `hvirt_checkpoint` (VS prints `A`->`B` across a deterministic spin loop,
     HS re-checks the H-AIA state and prints `C`, checkpoint at step 600 with the guest file
     pending and `hvictl`/`hviprio`/`vsiselect` live, resume stdout `ABC` with a
     byte-identical final checkpoint, fail-closed restore under all five older profiles).
   - Rust UTs: `isa/metadata/{profile,csr}.rs` (h-virt bits/from_bits, CSR gates, read-only
     STOPI/MTOPI/VSTOPI), `hart/arch/{csr,state}.rs` (reset/WARL, raw RMW/views, iprio/TOPEI
     dispatch and bus dispatch, `vstopi` priority, 1681-byte checkpoint round-trip and
     fail-closed tails), `devices/interrupt/imsic.rs` (stride layout, virt gating, unmapped
     holes, codec geometry), `machine/platform/{board,memory}.rs` (preset, `s_imsic_geilen`,
     guest lines -> `hgeip`, virt `rmw`), `machine/load/{boot,dtb}.rs` (`guest-index-bits`
     round-trip and 2-hart window) and `simctl/frontend/cli.rs` (`--profile h-virt` for all
     commands, default boards).
   - Linux gate: new ignored/cached `simctl/tests/h_virt_linux_boot.rs` booting OpenSBI
     v1.9 + Linux 7.3 LTS + the minimal initramfs on `qemu-virt-h-virt-1g` under QEMU
     (`-M virt,aia=aplic-imsic,aia-guests=1`) and simIR (`BootMachine`, chunked, step/wall
     budget) requiring `OpenSBI v1.9`, `Platform IPI Device : aia-imsic`, `Linux version
     7.3`, `riscv-intc: 64 local interrupts mapped using AIA`, `kvm [1]: hypervisor
     extension available`, `kvm [1]: AIA available with 1 guest external interrupts`,
     `riscv-imsic ... hart-index-bits: 0,  guest-index-bits: 1`, per-CPU IDs 255, `riscv-aplic
     ... 96 interrupts forwarded to MSI`, `Run /init`, `SIMIR_LINUX_INIT_OK`, and forbidding
     PLIC markers. Logs and metadata are content-digest cached under gitignored
     `evidence/log/h-virt/`. QEMU 11.1.3 with the generated 3,036-byte DTB
     (`evidence/log/h-virt/hvirt-linux-qemu-2bb8a7f053ea92e9.log`, digest
     `2bb8a7f053ea92e9`, 4,342 ms, 13,226-byte log) prints the riscv-intc / riscv-imsic
     (`guest-index-bits: 1`, per-CPU IDs 255) / riscv-aplic markers and the two KVM lines
     and reaches `SIMIR_LINUX_INIT_OK` with no PLIC string. The final-code simIR run on
     `qemu-virt-h-virt-1g` (`profile_bits=0x3ffff`, harts=1, 5,416-byte initrd) reached
     `SIMIR_LINUX_INIT_OK` after **1,560,938,864 steps / 45,916 traps / 1,884,294 ms**
     (test wall 1,889.86 s; digest `e84c3533c071aeeb`, metadata
     `hvirt-linux-simir-e84c3533c071aeeb.txt`, log 13,255 bytes / 219 lines): all 11
     `REQUIRED` markers present and no `PLIC`/`riscv,plic0`/`sifive,plic` or
     `LINUX_FORBIDDEN` string. Two cold runs reproduced the same steps/traps and an
     identical log. Linux 7.3 `trace_eval_init` spans ~50M -> ~1.55B steps (~0.83-1.0M
     steps/s), so the gate budget is 3B steps / 3600 s.
   - Cross-check against QEMU 11.1.3 source: `target/riscv/tcg/csr.c` (`read_vstopi`,
     `rmw_hvien64`/`rmw_hvip64`, `read/write_hvipriox`, AIA xireg/xtopei VM trap rules,
     `riscv_csrrw_do64`/`write_stimecmp`/`sstc` for the `hvictl.VTI` write-mask rule),
     `target/riscv/cpu_helper.c` (`riscv_cpu_vsirq_pending`, `pending_to_irq` defaults),
     `hw/intc/riscv_imsic.c` (`riscv_imsic_write`, guest pages/stride),
     `hw/riscv/virt.c` (`aia-guests`, `guest-index-bits`) and `hw/intc/riscv_aplic.c`,
     matching the probe records.
6. **Out of scope / honest limits.** No Linux `CONFIG_KVM=y` host boot gate (that is
   H-KVM-BOOT); no Svvptc/Svnapot/svade, no CMO; GEILEN capped at QEMU's 7 guest files; the
   h-virt Linux gate is single-hart (multi-hart IMSIC guest windows are UT-covered only);
   QEMU 11.2.0 reference fixes are not adopted into the frozen 11.1.3 oracle; no performance
   claim.

## Alternatives rejected
- **Enable guest interrupt files on the existing `aia` profile or an `aia-h` bit.** Would
  change frozen AIA board/DTB/IMSIC/device bytes and every AIA gate digest; `h-virt` as a
  new cumulative profile keeps them byte-identical.
- **Put `h-virt` behind runtime switches on `h`.** QEMU's AIA×H oracle needs the combined
  CPU string and `aia-guests=1`; a typed profile plus boards keeps the `h` oracle
  (non-AIA, GEILEN=0) untouched.
- **Store `hgeip` as CSR state written by HS.** QEMU derives `hgeip` from the IMSIC guest
  lines; deriving it from `Memory::irq_lines` keeps one source of truth for pending state
  and lets checkpoint restore recompute lines.
- **Serialize GEILEN in the checkpoint.** GEILEN is a platform fact of the board's S-level
  IMSIC; the board section already binds it and decode starts from 0 before the machine
  re-injects it, so a mismatched board fails closed instead of silently reinterpreting.
- **Bump `STATE_ABI` or rewrite existing H/AIA payloads.** Appending the 106-byte section
  only for `H && Ssaia` keeps every earlier payload length and gate digest intact while
  cross-profile restore still fails closed.

## Consequences
- Bits 0..17 are fully allocated (`h-virt` = `0x3ffff`); bit 18 is the first unknown.
  Frozen c5/x1/x2/aia/h bitmasks, DTBs, checkpoints and CLI defaults are unchanged.
- `isa/metadata/{csr,profile}.rs`, `hart/arch/{csr,state}.rs`, `hart/execution/{exec,hart}.rs`,
  `hart/memory/bus.rs`, `devices/interrupt/imsic.rs`, `devices/model/{native,registry}.rs`,
  `machine/platform/{board,memory}.rs`, `machine/load/{boot,dtb,fdt}.rs`,
  `machine/runtime/machine.rs`, `machine/state/checkpoint.rs` and `simctl/frontend/cli.rs`
  gain profile-gated H-AIA paths; all are gated on `H && Ssaia`/`h-virt`, so non-h-virt
  behaviour and digests stay identical.
- New `tests/guest-h-virt/` + `simctl/tests/h_virt_guest.rs` +
  `simctl/tests/h_virt_linux_boot.rs`; no new Cargo dependency, no `unsafe`, no `SIMIR_*`
  switch.
- Next H stage is **H-KVM-BOOT** (Linux 7.3 LTS `CONFIG_KVM=y` host launching a VS guest,
  marker level only); **X-CMO** stays conditional.
