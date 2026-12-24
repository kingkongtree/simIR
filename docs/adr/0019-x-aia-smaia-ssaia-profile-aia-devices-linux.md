# 0019 — X-AIA: Smaia/Ssaia profile, AIA CSRs, IMSIC/APLIC devices and S-mode AIA Linux boot

Date: 2026-12-23 (first X-track stage of [0014](0014-h-aia-x-t-phasing.md), re-phased by
[0018](0018-community-follow-strategy-and-rephasing.md); paired in the same iteration with
T-UART-PARITY / I-062, Commit A).
Status: accepted and implemented in the working tree on top of `e2967e94` (ADR 0018).
Supersedes the "X-AIA next / X-CMO conditional" notes in
[0015](0015-x1-oracle-profile-sstc-zicntr-zihpm.md)/[0017](0017-x2-svadu-profile.md) for the
new `aia` profile only: the frozen `c5`/`x1`/`x2` profiles, `testkit::ORACLE_CPU`,
`tests/guest`, `simctl/tests/linux_boot.rs`, the default `qemu-virt` board/DTB bytes and all
existing gate semantics stay untouched.

## Context
Linux 7.3 LTS (latest active mainline LTS, ADR 0018) boots on the frozen C5 board through
SBI with a PLIC-only external interrupt path. The AIA (Advanced Interrupt Architecture)
replaces that path with S-mode indirect CSRs (`miselect`/`mireg`/`mtopei`/`mtopi` and the
S-mode equivalents `siselect`/`sireg`/`stopei`/`stopi`) backed by an IMSIC per hart and an
APLIC root/child domain tree; OpenSBI and Linux probe `smaia`/`ssaia` and the DTB
`riscv,imsic`/`riscv,aplic` nodes to install the S-mode AIA drivers. The next H-track stages
(H-STAGE2/H-VIRT-IRQ) reuse the same IMSIC/APLIC state and guest interrupt files, so the
no-H S-mode AIA slice must be a vertical, independently gated stage.

QEMU 11.1.3 `-machine virt,aia=aplic-imsic` with the frozen C4/C5 CPU cannot be the oracle
for this stage: the frozen `ORACLE_CPU` has `smaia`/`ssaia` off, and the frozen-oracle rule
(ADR 0014 §2) forbids changing it. AIA therefore adds another independent profile and its
own test files, exactly like X1/X2.

## Decision
1. **New profile, appended bits only.** `Extension::Smaia` = bit 15 and `Extension::Ssaia` =
   bit 16 are appended after X2's bit 14; earlier profiles keep their exact `bits()`
   (`c5` 0x0eff, `x1` 0x3fff, `x2` 0x7fff) and `from_bits` rejects bit >= 17 (at X-AIA;
   H-STAGE2, ADR 0020, raises the bound to bit >= 18 when it appends `H`). New profile
   `Profile::rv64imafdc_zicsr_zifencei_zba_zbb_zbs_sstc_zicntr_zihpm_svadu_smaia_ssaia()`
   (bits `0x1ffff`, x2 plus Smaia/Ssaia). CLI: `--profile c5|x1|x2|aia` on
   `run`/`boot`/`debug gdb`/`timing`, default `c5`. `--profile aia` selects the AIA board
   preset when `--board` is omitted: `qemu-virt-aia` (128 MiB) for `run`/`timing`/`debug gdb`
   and `qemu-virt-aia-1g` (1 GiB) for `boot`, mirroring `qemu-virt`/`qemu-virt-1g`.
2. **AIA CSRs are profile-gated and indirect.** `isa::metadata::csr` registers `miselect`
   (0x350), `mireg` (0x351), `mtopei` (0x35c), `mtopi` (0xfb0), `siselect` (0x150), `sireg`
   (0x151), `stopei` (0x15c), `stopi` (0xdb0) only for Smaia/Ssaia; frozen `lookup` and
   X1/X2 closed lookups still reject them. AIA CSR instructions use QEMU's raw
   `(new_val, wr_mask)` read-modify-write contract (`HartState::aia_rmw`, dispatched from
   `exec.rs`): the returned value is the pre-write view and only masked bits change.
   `miselect`/`siselect` keep 9 bits (`0x1ff`); selectors 0x30..0x3f select the 64-byte
   `miprio`/`siprio` tables (even selectors are 8 interrupt priorities per RV64 lane, odd
   selectors are illegal, slot 0/1/2/... keep the QEMU default table and external slot
   reset); selectors 0x70..0xff go to the IMSIC via `mireg`/`sireg`, and the
   `mtopei`/`stopei` path uses the internal IMSIC pseudo-selector 0x200 (`miselect`
   itself is only 9 bits, so 0x200 cannot be selected into `mireg`). `mtopi`/`stopi` ignore writes
   (`csrw` does not trap, matching QEMU); the `mtopei`/`stopei` instruction path delegates
   reads and claims (masked writes) to the IMSIC (`AiaOutcome::Imsic`), direct
   `HartState::csr_read`/`csr_write` calls on MTOPEI/STOPEI fail closed with `Illegal` (no
   bus), and a missing IMSIC fails closed.
   `miprio`/`siprio` reset to QEMU's `default_iprio[64]`; with AIA enabled pending-interrupt
   selection follows `riscv_cpu_pending_to_irq` priority order (external M line 11 priority
   16, S line 9 priority 19, lowest priority value wins, then lowest cause) instead of the
   frozen lowest-cause rule. XIE/XEIP delivery is the IMSIC external line.
3. **IMSIC device** (`devices/interrupt/imsic.rs`): one 4 KiB MMIO page per hart per
   privilege level (M 0x2400_0000, S 0x2800_0000; 256 IDs / `num-ids = 0xff`). State per
   page: `eidelivery` (bit 0), `eithreshold` (11 bits, `0x7ff` — QEMU
   `IMSIC_TOPEI_IID_MASK`), `eie`/`eip` 64-bit lanes at even `iselect` offsets on RV64
   (bit 0 of word 0 is read-only zero; lane/width handling follows QEMU). Indirect CSRs
   are served by `Imsic::rmw` with the raw read-modify-write contract; `topei` returns the
   lowest-identity enabled+pending interrupt when `threshold != 0 && id <= num_irqs`,
   writes with `wr_mask != 0` claim it (clear pending), and the external line is high while
   `eidelivery` is set and `topei` is nonzero. MMIO reads return zero; an aligned 4-byte
   write to offset 0 of a page delivers MSI identity `value` (1..=255) as pending.
   `num-ids` geometry is validated as `0x7f..=0x7ff` with the low 7 bits all ones (QEMU
   asserts `num_ids <= IMSIC_TOPEI_IID_MASK`).
4. **APLIC device** (`devices/interrupt/aplic.rs`): QEMU `virt` topology with an M-level
   domain at 0x0c00_0000 and a child S-level domain at 0x0d00_0000, both MSI delivery
   (`aia=aplic-imsic`), 96 sources and 3 priority bits (geometry validated 1..=1023 sources,
   1..=8 priority bits, at most one child). Registers follow `riscv_aplic.c`: `domaincfg`
   (read-only depth/MSI bits `0x8000_0000 | DM`, writable `IE` bit 8), `sourcecfg[1..]`
   with delegation bit `D` (bit 10) + child index or source mode (inactive/detach/edge/
   level), `setip`/`clrip`/`setie`/`clrie` bitfields and the `*num` one-shots
   (`setienum`/`clrienum`/`setipnum`/`clripnum`, plus `setipnum_le`/`setipnum_be`),
   `target[1..]`, `genmsi`, M/S `xmsicfgaddr[L]` with the `H.L` lock (M cacheable
   `0x9f77_ffff`, S `0x0070_0fff`, S registers only with an M child), and wired-mode IDC
   registers (`idelivery`/`iforce`/`ithreshold`/`topi`/`claimi`/`completei`). MSI-mode
   enabled+pending sources and `genmsi` queue a message to the IMSIC page encoded by the
   M-level MSI configuration (`msi_address`, including QEMU's S-domain offset quirk);
   delegated sources forward their input to the child. MSI and child requests are queued
   on the device and drained by the machine (`Memory::sync_aia`, bounded rounds) after MMIO
   accesses, ticks and input-level changes, so devices never reach the fabric directly.
5. **Board, DTB and fabric routing.** New presets `qemu-virt-aia` (128 MiB) and
   `qemu-virt-aia-1g` (1 GiB) place the M/S IMSIC and M/S APLIC devices, keep ACLINT,
   UART, RTC and test-exit, and wire UART (source 10) / RTC (source 11) to the APLIC.
   Validation rejects AIA devices under a non-Smaia/Ssaia profile (`AiaRequiresProfile`),
   a PLIC with Smaia/Ssaia (`PlicForbiddenWithAia`), mixed PLIC+AIA boards, invalid
   controller geometry (`InvalidDeviceGeometry`), an S-level APLIC without an M-level root
   or an M-level APLIC with `children` but no S-level child (`InvalidDeviceGeometry`), and
   a Smaia/Ssaia profile with no IMSIC at all (`AiaRequiresImsic`). The DTB for an AIA board encodes
   `/soc/interrupt-controller@c000000` (M APLIC, `riscv,children`/`riscv,delegation`),
   `@d000000` (S APLIC, `msi-parent` = S IMSIC), `@28000000` (S IMSIC, `riscv,num-ids`,
   `msi-controller`, `interrupts-extended` to CPU external line 9) and `@24000000` (M IMSIC,
   line 11) with compatible `qemu,aplic`/`riscv,aplic` and `qemu,imsics`/`riscv,imsics`;
   platform devices use 2-cell APLIC specifiers on the S domain. `riscv,isa-extensions`
   appends `smaia`/`ssaia` (plus `sstc`/`zicntr`/`zihpm`/`svadu` already from X1/X2) only
   for the `aia` profile; PLIC boards (including the default `qemu-virt` and X1/X2 boards)
   keep byte-identical DTBs, pinned by UTs. FDT/board-from-DTB round-trips carry the AIA
   nodes and reject PLIC/AIA mixtures.
6. **Checkpoint/state binding.** `HartState` appends `miselect`/`siselect` (u16) and the
   64-byte `miprio`/`siprio` tables only when the profile has Smaia/Ssaia (1226-byte
   payload unchanged for c5/x1/x2; AIA payload 1358 bytes) with validation of selector and
   priority bytes (fail closed). IMSIC/APLIC implement the device state codec
   (`eidelivery`/`eithreshold`/`eistate`; APLIC config/state/target tables). The board
   identity in the checkpoint appends IMSIC `num_ids`/`mmode` and APLIC geometry only for
   AIA devices; `STATE_ABI` stays 2 and the profile section binds checkpoints fail-closed
   (`c5`/`x1` reject an `aia` checkpoint with exit 2 `cannot restore`).
7. **T-UART-PARITY (I-062, Commit A).** `Uart8250::read`/`write`/`peek` now reproduce QEMU
   11.1.3 `serial-mm` multi-byte accesses: widths 1/2/4/8 are accepted and split into
   naturally aligned pieces (`ctz(width | addr | 8)`, largest power of two <= 8), each
   piece accesses only the register at the piece's first offset (read byte zero-extended,
   write `value & 0xff` lane), bytes after the first in a piece read as zero and are
   dropped, and a piece starting at or past offset 8 faults with `BadAccess` after earlier
   pieces took effect (e.g. `sh` at offset 7 writes SCR then faults). Other widths
   (`0/3/5/6/7/16`) are `BadAccess`. This closes I-062; existing single-byte behavior is
   unchanged.
8. **Evidence and tests, no frozen edits.**
   - `tests/guest-aia/{aia.h,aia_probe.c,aia_checkpoint.c}` and
     `simctl/tests/aia_guest.rs`: self-contained `ORACLE_AIA_CPU` (derived from the frozen
     `ORACLE_CPU` with `sstc=true,svadu=true,zicntr=true,zihpm=true,smaia=true,ssaia=true`)
     and `-machine virt,aia=aplic-imsic`; `aia_probe` covers IMSIC CSR/IPI/APLIC
     enable-claim-complete/MSI/interrupt trap, `aia_checkpoint` covers split/resume at step
     600 with byte-identical final checkpoints and fail-closed restore under old
     `qemu-virt`/`c5` and `x1`. QEMU and simIR must agree on exit status and UART output.
   - `tests/guest-uart-parity/uart_parity.c` and `simctl/tests/uart_parity_guest.rs`:
     QEMU 11.1.3 vs `simctl run --board qemu-virt` parity for wide/lane UART accesses.
   - `simctl/tests/aia_linux_boot.rs`: new ignored/cached gate booting OpenSBI v1.9 +
     Linux 7.3 LTS + the minimal initramfs (`tests/linux/init.c`) with the AIA 1 GiB DTB on
     QEMU (`-machine virt,aia=aplic-imsic`, `ORACLE_AIA_CPU`) and simIR, requiring
     `Platform IPI Device : aia-imsic`, the Linux AIA driver markers (`riscv-intc ... using
     AIA`, `riscv-imsic ... providing IPIs using interrupt 1`, per-CPU IDs 255,
     `riscv-aplic ... 96 interrupts forwarded to MSI`), `Run /init as init process` and
     `SIMIR_LINUX_INIT_OK`, and forbidding PLIC fallback (`PLIC`, `riscv,plic0`,
     `sifive,plic`) plus `LINUX_FORBIDDEN`; logs are content-digest cached under
     `evidence/log/aia/` with atomic publish. Rust UTs in `isa/metadata/{profile,csr}.rs`,
     `hart/arch/{csr,state}.rs`, `hart/execution/exec.rs`, `devices/interrupt/{imsic,aplic}.rs`,
     `devices/serial/uart8250.rs`, `devices/model/{native,registry}.rs`,
     `machine/load/{dtb,fdt,boot}.rs`, `machine/platform/{board,memory}.rs`,
     `machine/state/checkpoint.rs` and `simctl/frontend/cli.rs` pin the rules and frozen
     invariance.

## Cross-check against QEMU 11.1.3 (vendor source + runtime probes)
- CSR/IMSIC (`target/riscv/cpu_bits.h`, `target/riscv/tcg/csr.c`,
  `hw/intc/riscv_imsic.c`): selectors/priority tables and `rmw_xiselect`/`rmw_xireg_aia`/
  `rmw_xtopei` raw-mask semantics; `IMSIC_TOPEI_IID_MASK = 0x7ff`
  (`cpu_bits.h:1059`) used both for `eithreshold` writes (`riscv_imsic.c:132`
  `wr_mask &= IMSIC_MAX_ID`) and the guest-count assert (`riscv_imsic.c:512`). The guest
  differential found simIR's initial 12-bit `eithreshold`/`num-ids` (`0xfff`) disagreeing
  with QEMU; the device, board validation and guest expectation were corrected to `0x7ff`.
- APLIC (`hw/intc/riscv_aplic.c`): register map/masks, delegation `D` bit (writing
  `sourcecfg = 0x7fff_ffff` with D set delegates to an invalid child instead of setting a
  source mode; guest writes `0xffff_fbff` and reads back `7`), MSI address computation and
  the M→S→IMSIC delivery path; UART/RTC sources 10/11.
- UART (`hw/char/serial.c` `serial_mm_ops` + `int_ld/st_mmio_*` piece splitting), verified
  by the guest differential (`evidence/log/aia/uart-parity-qemu.out`).
- Linux 7.3 LTS + OpenSBI v1.9 on QEMU 11.1.3 with the generated AIA DTB
  (`evidence/log/aia/aia-linux-qemu-f086a20aaca19fd7.log`, digest `f086a20aaca19fd7`,
  4,322 ms, metadata `.txt` records QEMU/KVM/exact markers and CPU extras): OpenSBI prints
  `Platform IPI Device : aia-imsic` and
  `Boot HART ISA Extensions : smaia,sstc,zicntr,zihpm,svadu,f,d`; Linux prints the
  riscv-intc/riscv-imsic/riscv-aplic markers and reaches `SIMIR_LINUX_INIT_OK` with no
  PLIC strings anywhere in the log.
- simIR AIA gate (`cargo test -p simctl --test aia_linux_boot --release -- --ignored
  --nocapture`, 2026-12-24 final-code rerun): the same OpenSBI v1.9 + Linux 7.3 LTS +
  5,416-byte initramfs and 2,993-byte AIA DTB on `qemu-virt-aia-1g` (`profile_bits=0x1ffff`,
  harts=1) reached `SIMIR_LINUX_INIT_OK` after **1,560,785,664 steps / 45,924 traps /
  1,537,511 ms** (test wall 1,538.60 s; digest `d7a68242dd7b4156`, metadata
  `evidence/log/aia/aia-linux-simir-d7a68242dd7b4156.txt`, log 13,072 bytes / 216 lines):
  all 9 `REQUIRED` markers present and no `PLIC`/`riscv,plic0`/`sifive,plic` or
  `LINUX_FORBIDDEN` string. The QEMU run was a cache hit (`f086a20aaca19fd7`, 4,322 ms).
  Linux 7.3 `trace_eval_init` (`trace_event_update_all` in a workqueue) spans ~50M ->
  ~1.55B steps, i.e. the bulk of the boot at ~1.0M steps/s, so the gate budget is 3B steps
  / 3600 s.

## X-CMO evaluation (7.3 LTS)
Linux 7.3 LTS does **not** require CMO for the X-AIA milestone. The AIA oracle keeps
`zicbom=false,zicboz=false,zicbop=false`, the DTB advertises no CMO extension, and both
QEMU and simIR boot to `Run /init` + `SIMIR_LINUX_INIT_OK`; Linux only enables CMO
drivers when the ISA extension is present. **X-CMO stays conditional/deferred** to It6
(add `Zicbom`/`Zicboz`/`Zicbop` extension bits only when a concrete consumer needs them);
no CMO profile or code is added now.

## Alternatives rejected
- **Enable Smaia/Ssaia in the frozen `ORACLE_CPU`/C5 board.** Destroys the frozen C4/C5
  oracle and gate baseline (ADR 0014 §2); new profile/board/tests keep it byte-identical.
- **Model only the S-level IMSIC and keep PLIC for devices.** Linux 7.3 + OpenSBI expect
  the IMSIC/APLIC pair (`aia-imsic`, MSI delivery); a PLIC fallback would hide exactly the
  path the milestone must prove and is forbidden by the gate.
- **Allow PLIC and AIA on one board.** Ambiguous DTB/IRQ routing and QEMU does not offer a
  mixed `virt` mode; rejected with `MixedIrqControllers`/`PlicForbiddenWithAia`.
- **Serve AIA CSRs as ordinary read/write state.** QEMU's `csrrw`/`csrrs`/`csrrc` masks
  and IMSIC claim-on-write (`topei` with `wr_mask != 0`) differ from plain CSR writes;
  the raw RMW path is required for guest parity and checkpoint restore.
- **Let the APLIC reach the IMSIC through the fabric directly.** Devices cannot access
  other devices; queued MSI/child requests drained by the machine preserve layering and
  deterministic ordering.
- **Keep rejecting multi-byte UART accesses.** Contradicts QEMU `serial-mm`, which Linux
  and guests use for MMIO accesses; I-062 asked for parity.
- **Add CMO now for 7.3 LTS.** Not needed by the boot evidence; deferred as above.

## Consequences
- `Extension` bits 15/16 are taken (`aia` = `0x1ffff`); bit 17 is the first unknown.
  `c5`/`x1`/`x2` bitmasks, DTB bytes, checkpoints and CLI behavior are unchanged.
- `qemu-virt-aia` / `qemu-virt-aia-1g`, `--profile aia`, IMSIC/APLIC devices, AIA CSR and
  DTB paths exist for standalone use and for the H-track (`H-VIRT-IRQ` adds guest files
  and H-mode CSRs; no H code is added here).
- I-062 (T-UART-PARITY) is fixed; UART wide/lane behavior now matches QEMU 11.1.3.
- Evidence (gitignored): `evidence/log/aia/` — `aia-linux-qemu-f086a20aaca19fd7.log/.txt`
  (QEMU 4,322 ms) and `aia-linux-simir-d7a68242dd7b4156.log/.txt` (simIR 1,560,785,664
  steps / 45,924 traps / 1,537,511 ms; 9/9 markers, no PLIC), `aia-linux-gate-run6.log`,
  `aia-virt.dts/.dtb`, `uart-parity-qemu.out`, build logs; `scripts/check.sh` final log
  `evidence/log/aia/check-final.log` with updated counts in STATUS/COVERAGE.
- No performance claim; the canonical interpreter cost is recorded as measured in the
  gate metadata, not as a speedup.
