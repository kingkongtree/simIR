# 0024 — T-ISA-EDGE-FIDELITY: typed FENCE fields/atomic ordering, RVC page-straddle guest and RVC/AMO timing rows

Date: 2026-12-26 (T-track edge-fidelity follow-up to [0023](0023-t-verify-tooling-mc-xcheck-trace-golden-config-doctor.md);
closes I-037 and I-039). Frozen profiles, `testkit::ORACLE_CPU`, shared guest harnesses,
checkpoint payloads and existing gate files are untouched; no new Cargo dependency and no
`SIMIR_*` runtime environment switch.

Status: accepted and implemented 2026-12-26 on top of `f10b8cc2`.

## Context
Three verification/ISA fidelity seams remained after T-VERIFY-TOOLING:

1. **FENCE and ordering annotations.** `isa::Instruction` dropped FENCE fm/pred/succ on
   decode and `isa::encode` canonicalized every FENCE to `0x0000_000f`; the MC cross-check
   therefore excluded `fence` and pinned the limitation (`fence_pred_succ_bits_are_not_modeled`).
   LR/SC/AMO aq/rl bits were preserved in raw bits and `Effects.atomic_ordering`, but the
   formatter omitted the ordering suffix, so simIR text could not roundtrip ordered atomics
   through `llvm-mc`.
2. **RVC page-straddle guest oracle (I-037).** Hart unit tests covered 32-bit fetch at
   `pc % 4 == 2`, page-straddle upper-parcel faults and IALIGN=32/16, and the QEMU API profile
   is `c=true`; but no guest binary actually executed a 32-bit instruction starting at page
   offset `0xffe` and spanning the page boundary, then a compressed instruction at
   `pc % 4 == 2`.
3. **RVC/AMO timing experiments (I-039).** The timing model parsed RVC lengths and AMO
   Load+Store events, but the directed experiments were 32-bit ALU/load/branch/cache guests
   only, and the pipeline's load-use hazard classified only pure loads, so an immediately
   consumed AMO result had no dependency stall.

## Decision
1. **Typed FENCE fields and ordering suffix rendering.**
   - Add `FenceSpec { fm, pred, succ }` (`u8` fields validated `< 16`, `from_word`/`new`/`bits`)
     and `Imm::Fence(FenceSpec)` in `isa::syntax::types`; export `FenceSpec`.
   - `decode_misc_mem` rejects nonzero FENCE rd/rs1 (reserved fields) and constructs
     `Instruction { op: Op::Fence, imm: Some(Imm::Fence(FenceSpec::from_word(word))), .. }`.
   - `encode` requires `Some(Imm::Fence(spec))` and no rd/rs1/rs2/rs3/csr, validates
     `fm/pred/succ < 16`, and returns `spec.bits() | 0x0000_000f` (bit layout fm 31:28,
     pred 27:24, succ 23:20), so
     decode/encode preserve any FENCE word. The sampled-word roundtrip test no longer excludes
     `Op::Fence`.
   - `format_instruction` renders `fence` for fm=0/pred=succ=iorw, `fence.tso` for
     fm=8/pred=succ=rw, otherwise `fence <pred>, <succ>` with `iorw` letter order and `0` for
     an empty set (reserved fm values keep their typed fields and encode roundtrip but are
     not claimed to have a canonical assembler spelling). For LR/SC/AMO it appends
     `.aq`, `.rl` or `.aqrl` from `Instruction::atomic_ordering()`, and the MC cross-check
     compares the first token of the rendered text with llvm-mc's canonical mnemonic.
   - Extend `CORPUS_32` to 218 instructions with six fence variants (`fence`, `fence rw, rw`,
     `fence r, w`, `fence w, r`, `fence rw, 0`, `fence.tso`), ordered LR/SC forms and ordered
     AMO W/D forms (RVC corpus stays 38); replace the old limitation test with
     `fence_fields_and_atomic_ordering_are_modeled`. `isa` tests pin fields, reserved-field
     rejection, encoding preservation and formatting.
2. **Guest-level RVC page-straddle oracle (I-037).**
   - Add `tests/guest/isa/c/rvc_page_straddle.S` (auto-discovered; no harness/linker change):
     a dedicated `.text.straddle` section with `.p2align 12`, `test_main` calling a helper
     with link register `s0`, and `.balign 4096` + `.space 4094` placing a `.option norvc`
     32-bit `addi a0, x0, 1` at page offset `0xffe`; the next instruction is `.option rvc`
     `c.jr s0` at page offset `0x002` (`pc % 4 == 2`). The guest self-checks the result and
     uses `s0` so `ra` survives to `ret`.
   - The existing QEMU/simIR guest differential runs it on both engines and requires exit 0;
     ELF symbol layout is verified during development to be page offset `0xffe`.
   - Close I-037; hart unit tests for IALIGN=32/16 and fault tval remain unchanged.
3. **RVC and AMO timing microbenchmarks and AMO hazard (I-039).**
   - Add `tests/guest/timing/rvc_chain.S`: prologue/epilogue pinned `.option norvc`, a
     `.option rvc` loop with 32 dependent `c.addi`, `c.addi` counter and `c.bnez` (34
     two-byte instructions x 200 = 6800 compressed commits, 6816 total instructions).
     Assertions pin 7608 cycles, 3 L1I misses vs 4 for the 32-bit `alu_chain` (a 128-cycle
     cold-miss difference), 404 redirect-blocked cycles, 384 fetch-latency-extra cycles and
     the compressed commit count.
   - Add `tests/guest/timing/amo_chain.S`: 100 `amoadd.d.aqrl` iterations on one 8-byte
     scratch word with the old value immediately consumed by `add`, self-checking the final
     memory word and returned-value sum. Assertions pin 521 instructions, 1313 cycles,
     100 load-use stalls, 228 memory-busy cycles (99 normal 2-cycle RMW holds + 129 for the
     first cold L1D miss), 201 L1D accesses (100 Load+Store AMO pairs + final `ld`), 200 L1D
     hits, 1 L1D miss, 1106 total cache latency cycles, and that all 100 AMO commits carry
     both memory read/write effects and `aq=true,rl=true` ordering.
   - Pipeline hazard fix: an AMO (memory read and write) is treated as a late-value producer
     for the one-cycle load-use stall, like a pure load; add an AMO immediate-consumer unit
     test (distance 1 stalls, distance 2 does not).
   - Update `docs/track/PERF.md` with E6 (RVC layout/fetch) and E7 (AMO RMW) rows and
     renumber the not-modeled wording; `docs/architecture/isa-ir.md` and
     `docs/architecture/timing-perf.md` describe the typed fields, ordering suffix and AMO
     hazard; `simctl/tests/timing.rs` asserts both guests and emits `TIMING_ROW` lines.

## Alternatives rejected
- **Keep canonicalizing FENCE and exclude it from the MC corpus.** Loses architectural
  fm/pred/succ information on decode/encode and leaves `fence.tso` / ordered atomics without
  text roundtrip coverage.
- **Reject reserved fm values at decode.** The typed model preserves raw fields for every
  decoded word; reserved fm is a formatter-spelling limit, not a decode/encode loss.
- **Modify the shared linker script or testkit harness for the straddle guest.** The guest
  supplies its own aligned section and `.space` layout, keeping frozen harnesses and all
  other guest addresses unchanged.
- **Leave AMO immediate consumers unstalled.** The AMO result comes from the memory stage;
  treating the RMW as a load-use producer is the minimal faithful hazard fix and is pinned
  by both a pipeline unit test and the AMO guest.
- **Add external crates, runtime switches or oracle changes.** All work stays in typed
  ISA/timing/guest code and docs; the frozen QEMU profile and harness stay untouched.

## Consequences
- `isa` gains `FenceSpec`/`Imm::Fence`; `Op::Fence` decode/encode/format and all ordered
  atomics preserve and render their fields; `CORPUS_32` is 218 (plus 38 RVC) and F-MC-XCHECK
  no longer carries the fence limitation.
- Three new auto-discovered guests raise the base differential set from 38 to 41 (40 pass +
  1 negative; `isa/` 11, `timing/` 6), all matching QEMU exit parity; I-037 and I-039 close.
- Timing experiments gain E6/E7 rows; AMO immediate-consumer hazard adds load-use stalls
  in the in-order pipeline model (no change to other timing guests, whose traces contain no
  AMOs).
- No change to frozen profiles, oracles, shared guest harnesses, checkpoint layout or
  existing gate caches; no new Cargo dependency or `SIMIR_*` runtime switch.
