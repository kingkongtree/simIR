# ADR 0002 — C3 ISA breadth: A, F/D, C/RVC, B (2026-12-19)

Status: accepted, owner reviewed and pushed as 812d1fe3. Context: PLAN's C3 is "ISA
breadth"; C2 left A/F/D/C/B, FS/frm/flags, and negative/trap guests as the next correctness
risks. Constraints: typed bytes-in/typed-out core, one Hart step over Bus, no unsafe/no
host-float dependence in core, QEMU oracle, guest binaries as evidence, no release/perf
claims, one coherent commit per capability.

## Decisions
1. **A (LR/SC/AMO):** reservation is (addr,width,value); SC is cmpxchg-like: it succeeds only
   when the reservation matches and memory still holds the reserved value. This matches
   QEMU 11.1.3 and makes failed SC visible as rd=1 with no Store event. aq/rl bits are
   decoded and accepted, then canonicalized to 0 (ordering semantics is C4); no fence
   ordering claim in C3. Misaligned LR -> cause 4, SC/AMO -> cause 6, tval=address; AMO emits
   Load then Store events for the timing model.
2. **F/D:** all arithmetic/compare/classify/move/conversion/load/store ops are typed and
   share one pure-Rust softfloat module (`isa::fp`, no host float outside tests, no unsafe)
   rather than delegating to LLVM/compiler-rt or host libm. This keeps results deterministic
   and auditable and supports all five rounding modes and exact FMA. RISC-V fflags bit order
   differs from the module's flag constants; hart translates at accrual (NX=1, UF=2, OF=4,
   DZ=8, NV=16). F-register boundaries NaN-box/unbox per spec; an unboxed f32 operand is
   canonical qNaN. mstatus.FS=0 makes FP instructions and FP-CSR accesses illegal; FS is
   marked Dirty on FP writes/flag updates. frm reserved dynamic values trap illegal.
3. **C/RVC:** own 16-bit decoder expands to canonical 32-bit `Instruction` with
   `RawInsn::half`; all lengths flow from raw length, never from a hardcoded 4. Fetch uses
   halfword parcels; a 32-bit instruction at pc%4==2 that crosses a page reports the upper
   parcel fault (tval=pc+2, mepc=pc); a 16-bit instruction at page end does not prefetch the
   next page. mepc alignment mask is `~1` with C and `~3` without; IALIGN=32 profile keeps
   the C1 behavior and rejects 16-bit encodings. Reserved/HINT handling follows QEMU/spec.
4. **B:** Zba/Zbb/Zbs are separate profile extensions; each B op maps to exactly one
   required_extension (no B umbrella gate). misa's B bit is derived when all three are
   present. Unimplemented B subextensions remain illegal.
5. **Profile/oracle:** one coordinated profile
   `rv64imafdc_zicsr_zifencei_zba_zbb_zbs` is used by the CLI default and QEMU
   (`-cpu rv64,zicsr=true,zifencei=true,a=true,f=true,d=true,c=true,zba=true,zbb=true,zbs=true`;
   historical C3 oracle, superseded by the frozen C4/C5 `testkit::ORACLE_CPU`).
   C1/C2 timing guests pin `.option norvc`; C2 timing rows must remain bit-identical.
6. **IR/timing compatibility:** RegSet widens to u64 (X low, F high; f0 normal, x0 excluded);
   rs3 feeds effects for FMA; CFG contiguity uses variable raw lengths; timing trap
   fallthrough uses fetch width; failed SC has zero data events; AMO is Load+Store.
7. **Not in C3:** aq/rl ordering, multi-hart atomics, S/U/MMU/PMP, interrupts, board/machine
   extensibility (typed BoardSpec later delivered as the C5-BOARD), host-acceleration
   fast paths (deferred; track/HOST-ACCEL.md), generated ISA tables / LLVM MC cross-check
   (deferred). QEMU parity remains exit-code
   parity; FP/RVC edge coverage is a mix of guests, hart UTs, and the softfloat worker's
   QEMU differential.

## Consequences
- Positive: one typed execution path covers A/F/D/C/B; guests and UTs make gating explicit;
  C1/C2 evidence and timing data stay valid; softfloat is self-contained and testable.
- Costs/risks: fp.rs is larger than a typical isa module (~2.9k lines with docs/tests);
  C3 was reviewed/pushed; RVC straddle is unit-tested (guest layout makes QEMU parity
  awkward); aq/rl is a documented gap; F/D edge correctness relies on differential tests, not
  proof; profiling/DMI and board refactors remain open.
