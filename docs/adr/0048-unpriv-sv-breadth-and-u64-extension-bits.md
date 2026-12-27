# 0048 — Unprivileged and supervisor-system ISA breadth, u64 extension bits, and RVA23.1/RVB23.1 + Zibi intake

Date: 2026-12-28. Status: accepted; closes ISA-03, ISA-04, and ISA-05 on top of
[ADR 0046](0046-r2-scope-vector-timing-exploratory-tests-and-linux-gates.md) and
[ADR 0047](0047-scalar-crypto-zk-profile-and-workload.md). No runtime inference, new Cargo
dependency, or `SIMIR_*` switch is added.

## Context

The R5 ISA breadth register tracked three open items: remaining unprivileged extensions
(ISA-03), remaining privileged/system extensions (ISA-04), and the RVA23.1/RVB23.1 profile
revision plus Zibi intake (ISA-05). The frozen `base` profile and all existing profile
bitmasks, DTB `riscv,isa` strings, checkpoint identities, and QEMU oracle strings must stay
unchanged. The 32-bit `ExtensionSet` bitmask also exhausted its headroom (bits 0..31), so
any appended profile needs a compatible widening rather than a new layout.

## Decision

1. **Widen extension bits to u64 with legacy-compatible serialization.** `ExtensionSet`
   and `Profile::bits()` become `u64`; bit assignments 0..27 stay unchanged and the frozen
   `base` bits remain `0x0eff`. Checkpoint profile fields and the board profile field keep
   the legacy 4-byte little-endian low word whenever bits above 31 are zero, and append one
   high 32-bit word only when an appended profile sets a bit above 31. `ProfileMismatch`
   carries `u64` expected/found values and formats legacy values identically.
2. **ISA-03 accepted subset — appended `unpriv` profile.** Append `Extension` bits 28..33:
   `Zbc`, `Zicond`, `Zihintpause`, `Zihintntl`, `Zimop`, `Zacas`. The named constructor
   `rv64imafdc_zicsr_zifencei_zba_zbb_zbs_zbc_zicond_zihintpause_zihintntl_zimop_zacas()`
   (bits `0x3_f000_0eff`) is selected by `--profile unpriv` and leaves `base` and every
   earlier profile bitmask, DTB string, and oracle string unchanged. Implemented RV64 ops:
   `clmulr`, `clmul`/`clmulh` (shared with Zbkc through `Zbkc || Zbc`), `czero.eqz`/
   `czero.nez`, `pause` (the `fence w, 0` encoding), `ntl.p1/pall/s1/all` (encoded as
   `add x0, x0, rs` hints allowed by every profile), `mop.r.n`/`mop.rr.n` (write zero to
   rd), and `amocas.w/d/q` (aq/rl preserved, `.w` sign-extends the old value, `.q`
   requires even register pairs and performs a 16-byte compare-swap). With Zbkb/Zbkc/Zbkx
   in `crypto`, B 1.0.0 is complete; no vector, compressed, FP16, or RV32 groups are added.
3. **ISA-04 accepted subset — appended `sv` profile.** Append `Extension` bits 34..37:
   `Svpbmt`, `Svinval`, `Svade`, `Svvptc`. `--profile sv` selects
   `rv64imafdc_zicsr_zifencei_zba_zbb_zbs_svpbmt_svinval_svade_svvptc()` (bits
   `0x3c_0000_0eff`). `menvcfg`/`henvcfg` expose PBMTE only with Svpbmt; PTE bits 60:59 are
   PBMT (non-leaf PBMT and PBMT=3 fault, and a two-stage VS walk also requires
   `henvcfg.PBMTE` while G-stage uses `menvcfg` only); Svade makes `menvcfg.ADUE` read-only
   zero and faults missing A/D bits without write-back; Svinval adds `sinval.vma`,
   `sfence.w.inval`, and `sfence.inval.ir` on the SFENCE.VMA privilege, virtual-instruction,
   and guest-delegation path; Svvptc needs no fence for an invalid-to-valid PTE. GDB RSP
   stays a debug frontend, not the Debug specification, and debug triggers remain out.
4. **ISA-05 intake and dispositions.** RVA23.1/RVB23.1 (ratified 2026-10-20) add no
   mandatory-group delta against the current RVA23U64 target; they add five optional
   extensions: Svrsw60t59b (PTE bits 60:59), Smdbltrp/Ssdbltrp, Smcdeleg/Ssccfg,
   Ssctr/Sscsrind, and Ssqosid. Zibi (ratified 2026-12-03) adds `beqi`/`bnei` with the
   immediate carried in the rs2 field. Dispositions: the mandatory profile intake is a
   matrix update in [ISA.md](../ISA.md) §7.3; the optional additions and Zibi are a
   matrix update in §7.4 plus this ADR proposal, with execution deferred to ISA-09 because
   the pinned LLVM 21 assembler and QEMU 11.1.3 oracle do not accept the encodings. Frozen
   profiles and oracle strings stay unchanged.
5. **Residual split.** ISA-03/04/05 close and their remaining breadth moves to four
   Deferred issues with explicit triggers: ISA-06 (remaining unprivileged groups), ISA-07
   (accelerator ISA domains `Zve`/`Zvt` and Coral NPU matrix/tensor), ISA-08 (remaining
   privileged/system groups and debug triggers), and ISA-09 (RVA23.1/RVB23.1 optional
   extensions and Zibi follow-up). `GAP-10` re-points to ISA-06 and `GAP-12` to ISA-08.

## Alternatives

- **Reuse existing profiles or widen `base`:** rejected; frozen bitmasks, DTB bytes,
  checkpoint identity, and oracle strings are pinned, and phase-scoped profiles keep each
  accepted subset explicit.
- **Keep a 32-bit bitmask and reuse reserved bits:** rejected; no reserved bits remain
  and silent bit reuse would break checkpoint compatibility; the 4-byte low-word rule
  keeps legacy checkpoints byte-identical.
- **Implement all remaining unprivileged/privileged breadth at once, including RV32 and
  Zibi:** rejected; the repository is RV64 only, and Zibi/RVA23.1 optional encodings have
  no pinned assembler or oracle support yet.
- **Treat GDB RSP as the Debug specification or add debug triggers:** rejected; GDB RSP
  remains a debug frontend and triggers stay under ISA-08.
- **Claim Svvptc or Svade effects beyond the documented fence/A-D contracts:** rejected;
  only the functional PTE/AD/fence rules above are evidenced.

## Consequences

- ISA-03/ISA-04/ISA-05 close with `unpriv`/`sv` profiles, typed decode/execute/effects
  paths, DTB advertisement, CLI/config acceptance, LLVM-MC corpus groups, and QEMU-free
  Rust guest/MMU/CSR/checkpoint evidence; remaining ISA breadth is tracked by
  ISA-06..ISA-09 with `PLAT-05`/`PLAT-07` dependencies moved to ISA-09 and `ISA-02` to
  ISA-08.
- Existing profiles and old checkpoints load unchanged; `unpriv`/`sv` profiles are opt-in
  and bind checkpoint identity through their extended profile words.
- No Linux workload or QEMU asset changes are part of this closure; workload coverage
  cells (`122` real / `85` formal / `105` none) stay unchanged and only the gap-issue
  mapping updates.
