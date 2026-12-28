# 0056 — QEMU 11.2.0 oracle delta probe and keep the frozen 11.1.3 oracle

Date: 2026-12-29. Status: accepted; closes DV-04. Planning and probe-tooling only: the
frozen QEMU 11.1.3 marker/checksum oracle, every workload pin, DTB byte, profile, board,
and asset digest stays unchanged. Builds on [ADR 0018](0018-community-follow-strategy-and-rephasing.md)
(11.2.0 as reference only), [ADR 0020](0020-h-stage2-profile-hs-vs-two-stage-hfence-gstage-ad.md),
[ADR 0021](0021-h-virt-irq-aia-h-guest-interrupt-files-hvien.md),
[ADR 0047](0047-scalar-crypto-zk-profile-and-workload.md),
[ADR 0052](0052-sdtrig-sdext-debug-profile.md), and the
[upstream source register](../dev/upstream-sync.md).

## Context

DV-04 asks for a behavioural probe of the staged QEMU 11.2.0 reference against the frozen
QEMU 11.1.3 oracle and an explicit re-pin decision: keep 11.1.3, re-pin, or add a
reference-only fork. The staged tree is the upstream `qemu-11.2.0` source tarball; the
pinned tree is the `qemu-11.1.3` source that built the frozen oracle binary. The delta
inventory covers IMSIC stride, G-stage A/D write permission, Svnapot/PBMT PTE checks,
virtual-instruction handling on svinval, and LCOFI. A 2026-12-28 source check had already
found no required behaviour delta outside the IMSIC refactor; this ADR turns that into
repeatable probes and records the disposition.

## Probes

Probe tooling lives in [tools/dv/qemu_delta_probe.py](../../tools/dv/qemu_delta_probe.py)
with unit tests in [tools/dv/test_qemu_delta_probe.py](../../tools/dv/test_qemu_delta_probe.py)
and an optional gate in [scripts/check-qemu-delta.sh](../../scripts/check-qemu-delta.sh)
(clean SKIP when the source trees are not configured; the default gate stays green). The
probe runs one source comparison row per delta and a frozen-oracle DTB probe for the
IMSIC layout at `aia-guests=1` and `aia-guests=7` with two harts.

| Delta | 11.2.0 reference source | Probe result | Disposition |
|---|---|---|---|
| IMSIC stride | `hw/riscv/aia.c` and `hw/riscv/virt.c` pass explicit `m_imsic_stride`/`s_imsic_stride` into `riscv_create_aia` and map the IMSIC through a container; new overlap assertions (`g_assert(s_imsic_stride >= IMSIC_HART_SIZE(imsic_num_bits(1 + aia_guests)))`) | Stride values are numerically identical for the pinned configurations: M stride `IMSIC_HART_SIZE(0)` and S stride `IMSIC_HART_SIZE(imsic_bits)` with `imsic_bits = ceillog2(1 + aia_guests)`; QEMU 11.1.3 DTB probe: S IMSIC `0x4000` total / `guest_bits=1` at `aia-guests=1`, `0x10000` total / `guest_bits=3` at `aia-guests=7` (matching simIR's `harts * 0x8000` GEILEN>=5 board window) | Keep 11.1.3; container/assertion refactor has no guest-visible register-map change |
| G-stage A/D write permission | none: `get_physical_address` and `riscv_cpu_tlb_fill` in `target/riscv/tcg/cpu_helper.c` are identical between 11.1.3 and 11.2.0 | Source probe reports `source=none`; the existing `kvm-guest`/`kvm-smp` and H/AIA gates remain the 11.1.3 parity evidence | Keep 11.1.3 |
| Svnapot/PBMT PTE checks | none: the `get_physical_address` page-table walk and the `PTE_PBMT`/`PTE_N` checks are identical; only the `cpu_cfg_ext_is_user_set()` signature changed in `cpu.c` | Source probe reports `source=none`; `sv` profile tests and DTB/profile pins are unchanged | Keep 11.1.3 |
| Virtual-instruction on svinval | none: `target/riscv/tcg/insn_trans/trans_svinval.c.inc` is byte-identical between 11.1.3 and 11.2.0 | Source probe reports `source=none`; `trans_privileged.c.inc` changes only touch `Sdext`/`dret`/`ebreak` | Keep 11.1.3 |
| LCOFI | none for LCOFI/scountovf: `overflow`/`scountovf`/`MHPMEVENT_BIT_OF` lines are identical in `tcg/pmu.c` and `tcg/csr.c`; 11.2.0 changes PMU counter read/write accounting and an RV32 counter-read bug | Source probe reports `source=none` with a separate note that PMU counter accounting differs; the frozen `zihpm` gate evidence and pins are unchanged | Keep 11.1.3 |

Additional reference-only observations from the same source inventory (no delta among the
five tracked areas, recorded for the next oracle re-pin review): 11.2.0 adds `Sdtrig`/
`Sdext` CSR/`dret` support and changes `dcsr`/`dpc`/`dscratch` visibility, makes
`menvcfg`/`henvcfg`/`senvcfg` CMO bits (`CBIE`/`CBCFE`/`CBZE`) read-only zero when
`Zicbom`/`Zicboz` are absent, and fixes MISA `C` disable and `jvt` masking. None of these
changes a pinned 11.1.3 gate or profile; they are recorded here as the next re-pin
candidate list.

## Decision

1. **Keep the frozen QEMU 11.1.3 oracle; no re-pin and no reference-only fork.** The
   staged 11.2.0 tree stays reference-only. A future re-pin needs its own ADR and updated
   pins in [cli-config-testing.md §6](../dev/cli-config-testing.md#6-pinned-upstream-assets-and-references)
   and [upstream-sync.md](../dev/upstream-sync.md).
2. **Each delta has a probe and a row in cli-config-testing.md §6.** The table above and
   the §6 delta-probe table are the durable records; `scripts/check-qemu-delta.sh` is the
   repeatable probe with unit-covered parsing and clean skip behavior.
3. **No runtime, profile, board, DTB, workload, or evidence-pin change.** The DV-04 closure
   is probe tooling and documentation only.

## Validation

- Source probe over the staged 11.2.0 tree and pinned 11.1.3 tree reports the five rows
  with `disposition=keep_11_1_3`; the QEMU 11.1.3 DTB probe passes for `aia-guests=1`
  (`guest_bits=1`, size `0x4000`) and `aia-guests=7` (`guest_bits=3`, size `0x10000`).
- `tools/dv/test_qemu_delta_probe.py` passes; the optional gate SKIPs cleanly without
  source trees and passes with them; the full repository gate passes unchanged.
