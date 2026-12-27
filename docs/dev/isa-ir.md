# ISA model, decoder, IR, events and timing

- Crates: [isa](../../src/rust/isa/lib.rs), [ir](../../src/rust/ir/lib.rs), the observation
  half of [hart](../../src/rust/hart/lib.rs), [timing](../../src/rust/timing/lib.rs).
- Decisions: ADR 0001 (IR/events/timing), ADR 0002 (FP and bitmanip breadth),
  ADR 0015/0017/0019/0020/0021 (profiles).
- Gap list: [docs/ISA.md](../ISA.md); timing data:
  [performance/option-matrix.md](../performance/option-matrix.md)
- Scope: this file covers the design and extension points of these crates.

## 1. Why our own decoder
The execution path is a typed decoder: bytes -> Instruction with typed operands, not
llvm-objdump/LLVM text (mnemonic + operand strings):
- **Execution path:** our typed decoder; extension/profile legality is explicit and RVC
  expands in one place.
- **LLVM MC / objdump:** oracle and disassembly tool only (harness/tools); never semantics.
- **Guest binaries:** primary correctness evidence; QEMU/Spike/Sail differential.

Benefits: no temp files/processes; deterministic; coverage can enumerate encodings; IR can
be lifted cleanly.

## 2. Typed ISA model (isa)
Modules: [syntax/types.rs](../../src/rust/isa/syntax/types.rs),
[metadata/csr.rs](../../src/rust/isa/metadata/csr.rs),
[metadata/profile.rs](../../src/rust/isa/metadata/profile.rs).

Source: [`isa::syntax::types`](../../src/rust/isa/syntax/types.rs), field names abbreviated.
```
RawInsn { bits: u32, len: 2|4 }       // bytes as fetched; len=2 for expanded RVC
Reg { X(u8), F(u8) }                  // validated 0..31; x0 = Reg::ZERO; f0 is a normal F reg
Imm { I(i64), S(i64), B(i64), U(i64), J(i64), Shamt(u32), Zimm(u8), Rm(u8), Fence(FenceSpec) }
FenceSpec { fm: u8, pred: u8, succ: u8 }  // FENCE fields (bits 31:28/27:24/23:20), each < 16
CsrAddr(u16 0..=0x0fff)               // validated; numeric address is truth
Op { Lui, Auipc, Jal, ..., Remuw }    // one variant per architectural operation
Instruction { raw, op, rd, rs1, rs2, rs3, imm, csr }   // optional fields; rs3 for FMA
```
Design notes:
- **Op encodes semantics, not text.** Group by execution family (Int, MulDiv, Branch, Load,
  Store, Atomic, Fp, Csr, System, Fence...), one variant per operation. Pseudo-instructions
  (li/mv/ret/...) are assembler concerns; the decoder emits canonical operations. Mnemonics
  exist only in `Op::mnemonic` for formatting/tests.
- **Operands are typed; validation at construction.** Reg/CsrAddr cannot hold out-of-range
  values; a malformed encoding is a `DecodeError` -> illegal-instruction Trap (cause 2,
  tval = raw encoding), not a string parse error. I/S/B/U/J/Shamt/Zimm cannot be confused.
- **Raw bytes stay attached.** Illegal-instruction tval is the raw encoding (16-bit for a
  reserved compressed parcel, 32-bit zero-extended otherwise); RawInsn length drives pc
  advance/mepc masks; checkpoint/trace can identify the original encoding. RVC expands at
  decode to the canonical Instruction with raw.len = 2; compressed aliases become the same
  Op. 32-bit pc alignment and 2-byte parcel fetch belong to hart/MMU, not the decoder.
- **Extension legality at decode boundaries.** decode is pure and does **not** check
  extensions; `Profile::allows` is applied by Hart after decode, so gating is a single
  explicit rule and never splits across layers. Unsupported = Trap cause 2; no handler
  "silently ignores". "Decoded" != "enabled": the decoder knows encodings, the profile
  decides legality.
- **CSR model:** metadata in
  [isa/metadata/csr.rs](../../src/rust/isa/metadata/csr.rs) (addr/name/min_priv/read_only);
  state/WARL/privilege/RO enforcement in
  [hart/arch/csr.rs](../../src/rust/hart/arch/csr.rs). CSR names are presentation;
  numeric addresses are truth. CSRs not present in the model -> illegal instruction, never
  a host error.
- **Extension/profile:** Extension set (I,M,A,F,D,C,Zicsr,Zifencei,Zicntr,B=Zba+Zbb+Zbs,
  Sstc,Zihpm,Svadu,Smaia,Ssaia,H,Zve64x,V,Zbkb,Zbkc,Zbkx,Zknd,Zkne,Zknh,Zksed,Zksh,
  Zbc,Zicond,Zihintpause,Zihintntl,Zimop,Zacas,Svpbmt,Svinval,Svade,Svvptc, ...);
  Profile = named set; misa derived from profile (not hand-written); DTB ISA validation uses
  the same table.
  - Profiles are strictly append-only bit sets; the frozen `base` bits `0x0eff` never change.
    Each profile has a named `Profile::rv64imafdc_...()` constructor selected by
    `simir --profile`; `from_bits` rejects bits above the top allocated extension.
    - `sstc` = base + Sstc + Zihpm (`0x3fff`, ADR 0015)
    - `svadu` = sstc + Svadu (`0x7fff`, ADR 0017)
    - `aia` = svadu + Smaia + Ssaia (`0x1ffff`, ADR 0019)
    - `hypervisor` = svadu + H (`0x27fff`; not AIA, ADR 0020)
    - `hypervisor-aia` = aia + H (`0x3ffff`, ADR 0021; all bits 0..17)
    - `rvv` = svadu + Zve64x (`0x47fff`, ADR 0025; appended bit 18)
    - `rvv-fp` = rvv + V (`0xc7fff`, ADR 0035; appended bit 19)
    - `crypto` = base + Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh (`0xff00_eff`, ADR 0047;
      appended bits 20..27; `aes64ks1i`/`aes64ks2` allowed under `Zknd || Zkne`)
    - `unpriv` = base + Zbc/Zicond/Zihintpause/Zihintntl/Zimop/Zacas (`0x3_f000_0eff`, ADR 0048;
      appended bits 28..33; `clmul`/`clmulh` allowed under `Zbkc || Zbc`)
    - `sv` = base + Svpbmt/Svinval/Svade/Svvptc (`0x3c_0000_0eff`, ADR 0048; appended
      bits 34..37)
    - `Profile::bits()` is `u64`; checkpoint profile fields encode the legacy 4-byte low
      word when bits above 31 are clear and append one high word otherwise (ADR 0048).
- **B scope:** B 1.0.0 = Zba+Zbb+Zbs (`base`) + Zbc (`unpriv`) + Zbkb/Zbkc/Zbkx
  (`crypto`); each Op carries exactly one required subextension (no B umbrella decode
  branch, no RVA20 leak); the misa B bit is derived only when Zba/Zbb/Zbs are present.

## 3. Decoder structure and implementation strategy
Modules: [syntax/fields.rs](../../src/rust/isa/syntax/fields.rs),
[syntax/decode.rs](../../src/rust/isa/syntax/decode.rs),
[syntax/encode.rs](../../src/rust/isa/syntax/encode.rs),
[syntax/format.rs](../../src/rust/isa/syntax/format.rs),
[extensions/rvc.rs](../../src/rust/isa/extensions/rvc.rs),
[extensions/fp.rs](../../src/rust/isa/extensions/fp.rs),
[extensions/vector/mod.rs](../../src/rust/isa/extensions/vector/mod.rs),
[extensions/vector/table.rs](../../src/rust/isa/extensions/vector/table.rs),
[extensions/vector/format.rs](../../src/rust/isa/extensions/vector/format.rs),
[extensions/vector_fp.rs](../../src/rust/isa/extensions/vector_fp.rs).
Hand-written, table-like match by opcode family
([syntax/fields.rs](../../src/rust/isa/syntax/fields.rs) +
[syntax/decode.rs](../../src/rust/isa/syntax/decode.rs)) —
the standing choice; a generated machine-readable table and LLVM MC cross-check are open
follow-ups (encodings were cross-checked with clang/objdump and QEMU instead). One source
of truth for decode/encode/format/extension ownership; deterministic; no build-time network
dependency.

Top-level `decode(word)` extracts the fixed RISC-V fields once (`struct Fields`), then
dispatches by opcode to one small function per family:
| Opcode | Family | Function | Notes |
|---|---|---|---|
| 0x37/0x17 | U | inline | Lui/Auipc, Imm::U |
| 0x6f/0x67 | J/I | Jal / decode_jalr | jalr funct3 must be 0 |
| 0x63 | B | decode_branch | funct3 table 0,1,4,5,6,7; 2,3 reserved |
| 0x03 | Load | decode_load | 0..6; funct3=7 reserved |
| 0x23 | Store | decode_store | 0..3 only |
| 0x13 | OP-IMM | decode_op_imm | shifts check funct7/funct6 and shamt |
| 0x33 | OP | decode_op | funct7=0/0x20 regular; funct7=0x01 M |
| 0x1b | OP-IMM-32 | decode_op_imm_32 | slliw/srliw/sraiw; shamt 5 bits |
| 0x3b | OP-32 | decode_op_32 | addw/...; M-32; Zbb rolw/rorw/roriw, zext.h |
| 0x0f | MISC-MEM | decode_misc_mem | fence retains fm/pred/succ in Imm::Fence and requires rd=rs1=0; fence.i requires rd=rs1=imm=0 |
| 0x2f | AMO | decode_atomic | LR/SC/AMO funct5 (incl. Zacas amocas.w/d/q); aq/rl bits preserved in raw bits and exposed via atomic_ordering() |
| 0x07/0x27 | LOAD-FP/STORE-FP | decode_fload/decode_fstore | W/D only; FLW writes NaN-boxed f32 |
| 0x43/0x47/0x4b/0x4f | FMA | decode_fma | rs3 from bits 31:27 |
| 0x53 | OP-FP | decode_op_fp | arithmetic, sqrt, sgnj, min/max, compare, fclass, moves, conversions |
| 0x73 | SYSTEM | decode_system | ecall/ebreak/sret/mret/wfi; sfence.vma/hfence.* and Svinval fences; CSR six funct3s |

[fields.rs](../../src/rust/isa/syntax/fields.rs) owns bit layouts and sign extension in one
place (imm_i/s/b/u/j, reg_field;
encoder mirrors them). Helpers build Instruction with exactly the operands the format has;
reserved bits/funct values return `DecodeError` with a reason. The decoder never panics on
guest bytes (property test samples 100k pseudo-random words).

[extensions/rvc.rs](../../src/rust/isa/extensions/rvc.rs):
`decode_compressed(parcel: u16) -> Option<Instruction>` decodes RV64C +
C.FLD/C.FSD and expands to canonical 32-bit ops; reserved forms (c.addi4spn nzuimm=0,
c.addi16sp nzimm=0, c.lui nzimm=0, c.jr x0, c.addiw rd=0) return None; HINTs execute as
NOPs per QEMU/spec. C.JALR links pc+2; C.JR/C.JALR clear bit 0. Exhaustive 65536-parcel
decode/encodability test + clang vectors.

[extensions/fp.rs](../../src/rust/isa/extensions/fp.rs): pure-Rust IEEE-754 module (no
host float outside tests, no unsafe):
inputs/outputs are raw bit patterns, every op returns `Fp<T> { value, flags }`; all five
rounding modes, tininess after rounding, canonical qNaN, FMA exactness, conversion
saturation. Flag constants NX=1,DZ=2,OF=4,UF=8,NV=16 are translated to architectural fflags
order by hart (ADR 0002).

The encoder is not an assembler: no labels, no pseudo-instructions;
FENCE fields are preserved (type, operand shape and reserved fields validated), and atomic
aq/rl bits are preserved. The formatter renders canonical assembly-like text (presentation
only, no parser): `fence` / `fence.tso` / `fence <pred>, <succ>` from `Imm::Fence` with
`iorw` letter order and `0` for an empty set, plus `.aq`/`.rl`/`.aqrl` suffixes on LR/SC/AMO
from `atomic_ordering()`; reserved fm values keep their typed raw fields but have no
canonical assembler spelling.

## 4. CSR profile gating in hart
Modules: [isa/metadata/profile.rs](../../src/rust/isa/metadata/profile.rs),
[hart/arch/csr.rs](../../src/rust/hart/arch/csr.rs).
`csr::lookup` is the frozen `base` table; profile-gated CSRs go through `csr::lookup_profile`:
- `sstc` (ADR 0015): counters and comparator only.
  - `cycle`/`time`/`instret`, `hpmcounter3..18`, `mhpmcounter3..18`, `mhpmevent3..31`,
    `stimecmp`.
- `svadu` (ADR 0017): hardware A/D.
  - `menvcfg.ADUE` (bit 61, mask `0xa000_0000_0000_00f1`, reset ADUE for Svadu profiles);
  - A/D gating in `resolve_leaf`: ADUE=0 + missing A, or store missing D -> `PageFault`
    without write-back.
- `sv` (ADR 0048): `menvcfg`/`henvcfg` PBMTE is writable only with Svpbmt; with Svade
  (and without Svadu) `menvcfg.ADUE` is read-only zero and hardware A/D is off;
  `henvcfg.PBMTE` follows the connected `menvcfg` mask. MMU PBMT/N PTE validation,
  two-stage PBMTE gating, Svinval fence legality, and Svvptc follow
  [ISA.md §4](../ISA.md#4-privileged-extensions).
- `aia` (ADR 0019): indirect and priority CSRs, Smaia/Ssaia only.
  - `miselect/mireg/mtopei/mtopi` and `siselect/sireg/stopei/stopi`.
  - QEMU's raw `(new_val, wr_mask)` RMW contract (`HartState::aia_rmw`).
  - Indirect selectors 0x30..0x3f map `miprio`/`siprio`; 0x70..0xff delegate to the hart
    IMSIC; pending-interrupt selection uses QEMU's priority order.
- H extension (ADR 0020): 26 H/VS CSRs, hypervisor profiles only.
  - `CsrError::VirtualInstruction` (trap cause 22); QEMU check order/predicates
    (TVM/VTVM/VTW/VTSR/counter/Sstc); `HartState::h_raw_op` RMW.
  - Derived `STIP`/`VSTIP` with `htimedelta`; HS/VS bank swap.
  - `h_enter_trap` delegation/`htval`/`htinst`/`GVA` rules; `HfenceVvma`/`HfenceGvma`.
- `hypervisor-aia` (ADR 0021): H-AIA CSRs and guest interrupt files, `hypervisor-aia` profile only.
  - `H && (Smaia||Ssaia)`: `vsiselect` 0x250, `vsireg` 0x251;
    `H && Ssaia`: `vstopei` 0x25c, `hvien` 0x608, `hvictl` 0x609, `hviprio1` 0x646,
    `hviprio2` 0x647 and read-only `vstopi` 0xeb0 (all absent on `hypervisor`); `stopi` 0xdb0 and
    `mtopi` 0xfb0 are read-only.
  - `h_csr_rmw` returns `AiaOutcome::{Done, Imsic{virt, vgein}, Vstopi}`;
    [exec.rs](../../src/rust/hart/execution/exec.rs) dispatches virt IMSIC RMW to
    `Bus::imsic_rmw` and `VSTOPI` locally; VS-mode aliases
    (`SISELECT`/`SIREG`/`STOPEI` -> VS forms) and the VI-vs-illegal error map.
  - `hstatus.VGEIN` (6-bit), `hviprio` reset/WARL tables, `hgeie`/`hgeip` GEILEN-bounded;
    `vs_pending_mask`/`vsirq_pending`, derived VSEIP/VSTIP, `hvictl.VTI` read faults.
Full semantics: [core-system-runtime.md](core-system-runtime.md) and ADR 0019/0020/0021.
- `Zve64x` (ADR 0025): vector CSRs and execution, `rvv` profile only.
  - CSRs `vstart` 0x008, `vxsat` 0x009, `vxrm` 0x00a, `vcsr` 0x00f and read-only `vl`
    0xc20, `vtype` 0xc21, `vlenb` 0xc22 (16); `mstatus.VS` gates vector state and `SD`
    derives from VS/FS/XS; `vtype.vill` disables vector instructions without trapping.
  - `vsetvli`/`vsetivli`/`vsetvl` plus typed `VectorInsn` arithmetic, mask, permute,
    reduction, fixed-point and memory ops; tail/mask-agnostic lanes stay undisturbed and
    vector memory ops commit precise `vstart` traps (QEMU 11.1.3 pinned).
- `V` vector FP (ADR 0035): `rvv-fp` profile only; typed FP `VectorInsn` variants and
  pure scalar `vector_fp` reference helpers (integer-only softfloat) cover single-width
  f32/f64 arithmetic/FMA/compare/unary/merge/move/slide/scalar moves/reductions, widening
  f32->f64 ops/FMA/reductions and conversions, and integer<->FP conversions. Vector FP
  requires `Extension::V`, `mstatus.FS != Off` and `mstatus.VS != Off`; dynamic `frm < 5`
  is validated on every vector FP instruction; SEW16 FP is illegal (no `Zvfh`).
- Scalar cryptography (ADR 0047): `crypto` profile only; `Profile::allows` special-cases
  `aes64ks1i`/`aes64ks2` under `Zknd || Zkne`; execution lives in
  [execution/crypto.rs](../../src/rust/hart/execution/crypto.rs) (no Zkt timing claim).
- Unprivileged baseline hints (ADR 0048): `pause` and the NTL `add x0, x0, rs` HINT
  encodings decode and retire without state change in every profile; the other
  `unpriv` ops (`clmulr`, `czero.*`, `mop.r/rr`, `amocas.w/d/q`) are profile-gated.

## 5. Typed IR (ir)
Modules: [graph/effects.rs](../../src/rust/ir/graph/effects.rs),
[graph/cfg.rs](../../src/rust/ir/graph/cfg.rs),
[text/render.rs](../../src/rust/ir/text/render.rs).
Purpose: analysis, visualisation, and input to timing models. NOT a second
execution semantics: there is no IR interpreter, no SSA/dataflow, no MLIR/LLVM export.
- **Two layers stay separate:** ISA `Instruction` is the semantic vocabulary; `IrInst { pc,
  instruction, effects }` is the lift used only for analysis/rendering/events. Lift is
  total for legal instructions.
- **Effects:** `RegSet` is a 64-bit set: X bits 0..31 (x0 excluded: reads
  constant zero, writes dropped) and F bits 32..63 (f0 is a normal F register). rs3 (FMA) is
  a read. `Effects` records register reads/writes, CSR operand read and conditional write
  (csrrw/csrrwi always write; csrrs/csrrc write unless rs1 is x0; csrrsi/csrrci write unless
  zimm is 0; CSRRW/CSRRWI with rd=x0 suppress the old-CSR read and its side effects), memory
  read/write, raw aq/rl `atomic_ordering`, and a typed `Control` (branch/jump/indirect-jump/
  return/trap/wait). Effects are a structural summary, not semantics: implicit system side
  effects (trap entry, mret) are not expanded. `Op::Sret` is a terminator with
  `Control::Return`; `Op::SfenceVma` is sequential.
- **CFG:** `Cfg::from_region(&[(pc, Instruction)])` requires a strictly
  contiguous region; contiguity uses each instruction's raw length (2 or 4), so RVC regions
  lift cleanly. Leaders are the entry, instructions after a terminator, and in-region static
  branch/jal targets. Blocks end at terminators or before a leader. Edges are typed
  `Taken`/`NotTaken`/`Fallthrough`/`Indirect`/`Return`/`Trap`; jalr/mret/trap targets are
  dynamic; static targets outside the region stay as addresses without a block.
  `Empty`/`NotContiguous` are typed errors, pinned by UTs.
- **Render:** deterministic LLVM-IR-style text (block labels, instruction
  lines from `format_instruction`, effect comments, edge lines with absolute targets).
  Presentation only, never parsed; an exact pinned render test guards the format.

## 6. Event schema and optional observation
Modules: [ir/schema/event.rs](../../src/rust/ir/schema/event.rs),
[hart/execution/observe.rs](../../src/rust/hart/execution/observe.rs),
[timing/lib.rs](../../src/rust/timing/lib.rs).

Source: [`Hart::step_observed`](../../src/rust/hart/execution/hart.rs),
[`Observation`](../../src/rust/hart/execution/observe.rs),
[`timing::simulate`](../../src/rust/timing/model/pipeline.rs).
```
Hart::step / step_observed(&mut bus, optional sink)
  fetch via Bus (attrs from bus.memory_attrs)
  decode -> Instruction -> profile check
  execute (typed semantics; load/store via Bus)
  retire: CommitEvent  |  trap: TrapEvent
        | optional EventSink (EventTrace collector, timing reader, ...)
        v
  timing::simulate(&EventTrace, &TimingConfig)
```
- Every event carries `seq` (one hart step attempt). A step emits optional successful
  `AccessEvent`s (Fetch first, then Load/Store), followed by exactly one `CommitEvent`
  (pc, instruction, next_pc, effects, domain) or `TrapEvent` (cause/tval/epc/next_pc). A
  failed access is represented by its trap, not an access event.
- `AccessEvent` carries `MemoryAttrs` (cacheable/shareable/device/secure) and a `DomainTag`
  (privilege + optional ASID/VMID/DMA IDs, `DomainKind` Hart/Accelerator). The hart emits
  effective-privilege/VA/translated-attr events for MPRV data accesses; TrapEvents record
  target next_pc. The `ExecutionDomain` trait pre-embeds the accelerator domain contract
  without changing the envelope.
- Accelerator events (ADR 0036) reuse the same envelope under `DomainTag::accelerator(0)`:
  shared-RAM DMA loads/stores are `AccessEvent`s and each completed command emits a
  synthetic `CommitEvent` (`Op::Fence`, descriptor `0xacc0_0000 | kind << 8 | id`) with
  accelerator-local sequence numbers; matrix `MatLoad`/`MatStore` also emit device-attributed
  `AccessEvent`s for DTCM streaming (command kinds 5–8). Trace rendering keeps Hart lines
  unchanged and adds `domain=accel:<dma_id>` only for non-Hart events; RVFI rendering and
  the CPU timing parser ignore non-Hart domains, so CPU traces/timing stay unchanged.
- The event schema lives in `ir` so that hart depends on isa+ir for event types/effects
  while timing consumes ir EventTrace without depending on hart (ADR 0001).
- An inactive `Observation` costs nothing: the plain `step`/`run` path constructs no events
  and changes no functional state. `step_observed`/`run_observed` return the same outcome
  and architectural state; observation only adds typing, ordering and sequence numbers.
  `Bus::memory_attrs` lets Memory mark the test-exit page as device, everything else RAM.
  The ir crate never executes, never mutates state and never reads the host clock.

## 7. Timing model (timing)
Modules: [timing/schema/config.rs](../../src/rust/timing/schema/config.rs),
[timing/model/cache.rs](../../src/rust/timing/model/cache.rs),
[timing/model/memory.rs](../../src/rust/timing/model/memory.rs),
[timing/model/pipeline.rs](../../src/rust/timing/model/pipeline.rs),
[timing/model/queue.rs](../../src/rust/timing/model/queue.rs),
[timing/schema/report.rs](../../src/rust/timing/schema/report.rs),
[timing/schema/cache_dialect.rs](../../src/rust/timing/schema/cache_dialect.rs),
[timing/schema/candidate.rs](../../src/rust/timing/schema/candidate.rs).
Companion data: [option-matrix.md](../performance/option-matrix.md),
[memory-timing.md](../performance/memory-timing.md),
[cache-timing.md](../performance/cache-timing.md), [dse-loop.md](../performance/dse-loop.md),
[baseline.md](../performance/baseline.md); decisions: ADR 0001, ADR 0026, ADR 0044, ADR 0045.
- **Observer boundaries:** functional execution never depends on timing; guest-visible time
  (CLINT/RTC) belongs to the functional model, not this model. The model consumes typed
  commit/access events (or typed IR) from the core/runtime; removing or changing timing
  cannot change guest results, checkpoint state, or test outputs. Trace-driven mode is a
  pure function of the typed trace: no text parsing and no host time in model math.
- **Config:** `TimingConfig { pipeline: { forwarding, branch_resolution }, memory:
  { l1i, l1d, l2, l3, memory_latency_cycles }, queue: Option<QueueConfig>, hazards:
  Option<HazardConfig>, tlb: Option<TlbConfig>, contention: Option<ContentionConfig> }`.
  Validation rejects zero sets/ways/latency, non-power-of-two or tiny lines, huge resource
  requests, and invalid queue parameters: capacities 1..=1024 entries, issue width 1..=16,
  class latency 1..=100000 cycles, throughput 1..=16 issues per cycle, uops 1..=64, memory
  hook 0..=1000000 cycles. Hazard validation bounds the posted store buffer (0..=64),
  requires a buffer for forwarding, and bounds memory ports (0..=8); TLB entries are
  1..=1024, page bytes a power of two in 4096..=1073741824, walk latency 1..=100000
  cycles; contention harts are 1..=8 and shared ports 1..=16. Each cache level validates
  tag/data latencies 1..=100000, response latency 0..=100000, prefetcher degree 1..=64 and
  distance 0..=64 with page bytes a power of two in 4096..=1073741824 (degree/distance 0
  when kind is none), MSHRs 0..=1024 (0 = unlimited), targets 1..=64 when MSHRs > 0,
  memory channels 1..=16, and memory bus bytes a power of two 1..=64. Defaults (32 KiB
  8-way L1I/L1D, 256 KiB L2, 2 MiB L3, 64 B lines, latencies 1/8/20, memory 100,
  single channel 8-byte bus) are model parameters, not hardware claims; `queue`,
  `hazards`, `tlb`, and `contention` default to `None`, cache latencies default to
  symmetric tag/data with zero response latency, replacement defaults to LRU, prefetch
  to none, write allocate on, writeback clean off, MSHRs unlimited, so the 5-stage report
  alone is the default row.
- **Memory-system layer:** `MemorySystem` wraps the cache hierarchy with the optional TLB
  and contention rules; both the 5-stage and queue models consume it. With the default
  `None` fields it is a pass-through and all existing rows stay byte-identical.
  - **TLB/page-walk:** fully-associative LRU over one page size; a cacheable access whose
    page misses charges `walk_latency_cycles` and fills the entry. Device/non-cacheable
    accesses bypass. `TlbReport` counts accesses, hits, misses, walks, and walk cycles;
    the cache report stays cache-only.
  - **Multi-hart contention:** an analytic shared-port rule for identical harts: an access
    that misses L1 pays `ceil(harts / shared_ports) - 1` extra times its cache latency on
    the shared portion; L1 hits pay none. `ContentionReport` counts harts, shared ports,
    shared accesses, and contention cycles. It is not a cycle-level SMP simulation.
- **Single-hart hazards (5-stage pipeline):** active only when `TimingConfig::hazards` is
  set. `store_buffer_entries > 0` posts cacheable plain stores into a FIFO buffer: the
  store completes MEM in one cycle, its cache access drains in the background at the FIFO
  head (one cycle of service progress per cycle), a full buffer holds the store in MEM
  and counts `store_buffer_full`, and remaining entries flush after the last retirement so
  the cache report stays complete without extending the reported cycle count.
  `store_forwarding` serves a plain load from the youngest buffered store whose byte range
  covers the load address (one MEM cycle, no cache probe, counted as `store_forwarded`).
  `memory_ports = 1` models a single shared memory port: a cycle holding a data-access
  MEM lookup blocks a new fetch start (`structural_hazard`); other accesses keep the
  default pipeline. `HazardReport` carries the four counters; the queue sub-model does not
  apply the hazard config.
- **Cache hierarchy:** each level is sets x ways with tag/valid/dirty/last_used/fifo_order;
  `probe` counts demand accesses and updates LRU (or keeps FIFO insertion order), `install`
  fills and counts evictions/writebacks. Device/non-cacheable accesses bypass and cost one
  cycle. Dirty writebacks count but do not stall. Extended dimensions (ADR 0044, all
  default-off so prior rows stay byte-identical): hit latency is `tag + data` with
  `sequential_access` else `max(tag, data)`; a miss adds `response_latency`;
  `replacement = fifo` evicts the oldest inserted line; `write_allocate = false` skips the
  L1D fill on a store miss (write-no-allocate on instruction or unified levels is rejected
  at admission, and `--no-write-allocate` sets L1D only); `writeback_clean` also counts
  clean evictions; `next-line`
  prefetch fills `degree` consecutive lines and `stride` prefetch confirms a repeated line
  index delta and fills `degree` targets starting `distance` skipped strides ahead, both
  stopping at `page_bytes` and gated by `on_miss`/`on_read`/`on_write`/`on_data`/`on_inst`;
  prefetch fills count in `prefetches` and never as demand accesses. MSHR bounds are
  accounted in the memory layer: a missed level with `mshrs > 0` holds one target slot for
  the miss latency and a later miss reserves the earliest freeing slot up to
  `mshrs * tgts_per_mshr` targets, charging wait cycles into `mshr_wait_cycles`. Memory
  channels and bus bytes scale effective shared memory ports in the contention rule.
- **Cache-hierarchy dialect:** `CacheHierarchyIr`
  ([cache_dialect.rs](../../src/rust/timing/schema/cache_dialect.rs)) names these
  dimensions in simIR vocabulary (`timing-cache-hierarchy` 1.0) with a typed admission
  step into the timing configuration and the pinned 1:1 `GEM5_CLASSIC_DIMENSIONS` mapping
  record (modeled vs rejected-at-admission per GEM5 classic-cache parameter). Unmodeled
  values (write-through, `mostly_excl`, random/tree-PLRU/weighted-LRU replacement, other
  prefetcher classes or queued/virtual prefetch controls, `demand_mshr_reserve`,
  `write_buffers`, `write_allocator`, `compressor`, `partitioning_manager`, warmup/miss
  diagnostics, custom address ranges, unsupported topologies) fail admission with a typed
  rejection naming the dimension rather than being ignored.
- **Pipeline:** a cycle loop over parsed trace steps, not an interpreter. Trace parsing
  groups events by `seq` and fails closed on ordering/duplication/shape violations (rules:
  trap fallthrough derived from fetch width; failed SC may have zero data events;
  successful SC has one Store; AMO must be Load+Store). Per cycle: MEM consumes cached
  latency and holds the front end; ID hazards compare reads against in-flight producers
  (forwarding: load-use stalls, including an AMO's immediate rd consumer treated as a
  late-value memory producer; without: operand waits until WB); taken control
  transfers block fetch until resolution (traps resolve in EX); fetch starts when unblocked;
  WB retires. Commit records must equal retired steps or the model returns a typed error.
- **Decoupled queue and ROB local model:** runs only when `TimingConfig::queue` is set and
  reports in `TimingReport::queue`; the 5-stage fields are identical with and without it.
  Structures are the command queue (CQ, commands), uop queue (UQ, uops), reservation
  stations (RS, uops), and reorder buffer (ROB, commands; one entry allocated at CQ intake,
  released by in-order retirement of one command per cycle). Each cycle: issued uops count
  down and complete; the completed ROB head retires; the oldest unissued RS uop issues in
  order subject to issue width and per-class throughput; UQ dispatches into RS in order;
  the CQ head expands into class uops (at most issue width per cycle); a single-outstanding
  fetch charges I-cache latency. With `scoreboard` on, a uop waits until every X/F register
  it reads has its youngest older writer completed (same-cycle completion is visible).
  Class defaults: alu, load, store, atomic, control, system one uop at latency 1; mul/div
  and float latency 4; vector latency 4 with 4 uops. The final uop of a command with data
  accesses adds the cache-hierarchy access latency plus `memory_latency_hook`. A redirecting
  control command holds fetch until it retires, then for the pipeline's redirect penalty
  (ID 1, EX 2 cycles); a trap step drains the ROB, charges its fetch latency, and holds
  fetch for the two-cycle EX trap penalty plus that latency allowance. Vector register
  operands are outside `RegSet` and not scoreboarded; accelerator-domain events are ignored
  by the CPU parser. The report carries cycles, commands, uops, traps, commit cycles, the
  queue model's own cache report, occupancy peaks (CQ/UQ/RS/ROB), and stall counters
  (`command_queue_full`, `rob_full`, `uop_queue_full`, `reservation_full`, `issue_busy`,
  `scoreboard_wait`, `throughput_wait`, `redirect_blocked`, `memory_busy`,
  `fetch_latency_extra`).
- **CLI:** `simir timing <elf>` runs Machine with an EventTrace, simulates, prints
  timing/stall/cache lines; exit codes match `run` (5 = timing internal error). `--queue`
  enables the decoupled sub-model with `--cq-depth`, `--uq-depth`, `--rs-depth`,
  `--rob-depth`, `--issue-width`, `--no-scoreboard`, and `--memory-hook` (queue knobs
  require `--queue`); `--store-buffer N`, `--store-forwarding` (requires a buffer), and
  `--memory-ports N` configure single-hart hazards; `--tlb` with `--tlb-entries`,
  `--tlb-page-bytes`, and `--tlb-walk-latency` configures translation; `--multihart N`
  with `--shared-ports N` configures multi-hart contention; `--l1-sequential`/
  `--l2-sequential`/`--l3-sequential`, `--l*-response-latency C`, `--l*-prefetch
  none|next-line|stride` with `--prefetch-degree/--prefetch-distance/--prefetch-on-miss/
  --no-prefetch-on-inst`, `--replacement lru|fifo`, `--no-write-allocate`,
  `--writeback-clean`, `--l*-mshrs N` with `--mshr-targets N`, and `--memory-channels N`/
  `--memory-bus-bytes B`, per-level tag/data latency, ways, MSHR targets, and prefetch
  page-bytes configure the cache-dimension extensions (dependent knobs fail closed;
  `--l2-*`/`--l3-*` require enabled levels). `--timing-profile NAME` selects a static named
  preset (`default` or one of the admitted profiles); non-default requires accuracy
  `timing` and is mutually exclusive with individual timing-model flags. `--print-config` reports the enabled
  toggles and resolved parameters; default `--print-config` and default report lines stay
  unchanged. When enabled the report adds `queue:`, `queue-stalls:`, `queue-occupancy:`,
  and `queue-cache:` (plus `queue-cache-model:`, `queue-tlb:`, `queue-contention:` when
  configured) after the 5-stage lines, and `cache-model:`, `tlb:`, `contention:`, and
  `hazards:` lines when those models are enabled.
- **Guest microbenchmarks and timing evidence:** tiny timing microbenchmarks (bare-metal
  guests `spin`, `mem_loop`, `working_set`, `wfi_idle`, plus memory-system guests
  `store_load`, `tlb_scan`, and branch-free `load_stream`) are generated by
  [option_matrix.py](../../tools/perf/option_matrix.py); its `timing` mode records the
  5-stage and queue columns in [option-matrix.md](../performance/option-matrix.md), the
  memory-system rows in [memory-timing.md](../performance/memory-timing.md), and the
  cache-dimension rows in [cache-timing.md](../performance/cache-timing.md).
  The env-located GEM5 comparison harness is [gem5_harness.py](../../tools/gem5/gem5_harness.py)
  with the pinned configuration [gem5_pinned.py](../../tools/gem5/gem5_pinned.py); it
  skips cleanly when GEM5 is absent and emits delta-only reference rows with provenance
  recorded in [gem5-reference.md](../performance/gem5-reference.md).
  Validation: analytic UTs with hand-derived queue cycles (two-command row, issue width and
  throughput bounds, scoreboard chain, branch redirect penalty, trap drain, memory hook,
  bounded-queue backpressure), memory-system UTs (store-buffer drain/forwarding/backpressure,
  single-port fetch blocking, TLB LRU walk latency, shared-port contention), cache-dimension
  UTs (FIFO vs LRU order, sequential/response latency, next-line/stride prefetch and page
  stop, write-no-allocate/writeback-clean, MSHR slot serialization), dialect UTs (envelope,
  duplicate/range errors, admission rejection per unmodeled dimension, mapping coverage),
  trace determinism, and default-config identity. Cycle numbers come from the model only;
  QEMU is not a cycle oracle and GEM5 is a reference model, not a cycle oracle.
- **Offline calibration and op-graph dialect:** [calibration.py](../../tools/calib/calibration.py)
  builds deterministic JSONL rows keyed by trace/config hashes from pinned GEM5 reports,
  scores them with exact rational arithmetic and a static provenance record, and fails
  closed unless replay produces an identical score document;
  [opgraph.py](../../tools/calib/opgraph.py) projects an optional Tier 3 IREE export into
  the typed `timing-opgraph` dialect ([opgraph.rs](../../src/rust/timing/schema/opgraph.rs))
  and skips cleanly without data. All records carry `runtime_inference: false`;
  [offline-calibration.md](../performance/offline-calibration.md) pins the schemas, rows,
  and limits.
- **Typed candidates, timing profiles, and DSE loop:** `CandidateIr`
  ([candidate.rs](../../src/rust/timing/schema/candidate.rs)) validates typed pipeline,
  queue, cache-hierarchy dialect, hazard, TLB, and contention parameters and admits to a
  `TimingConfig`; unmodeled cache dimensions fail with a typed `CandidateError` naming the
  dimension. Named static presets (`default`, `prefetch-nextline`, `prefetch-stride-4`,
  `pinned-gem5-classic`) resolve through `timing::profile`; `default` equals
  `TimingConfig::default`, non-default profiles require accuracy `timing`, and their rows
  are pinned in [dse-loop.md](../performance/dse-loop.md) with admitted provenance (ADR
  0045). [dse.py](../../tools/dse/dse.py) runs the offline loop (`features`, exact-rational
  surrogate `score`/`replay`, staged grid plus active-neighbor `search` with parallel
  exact simIR replay archive/Pareto/mapping, measured-row-only `admit`, and env-located
  `plugin` with clean SKIP). Surrogate predictions never admit candidates or become
  evidence; the `RiscvO3CPU` pinned preset is a separate GEM5 reference provenance
  identity; no runtime inference, plugin ABI, or default-gate dependency is introduced.

## 8. Invariants, honest limits and pitfalls
- Timing is an observer: no functional state change, deterministic for a fixed
  trace/config. Do not add timing reads to hart/machine execution; do not duplicate ISA
  semantics in timing; do not parse rendered text.
- Model limits ([option-matrix.md](../performance/option-matrix.md), ADR 0001): single
  issue, in-order, no speculation/branch prediction, traps simplified to an EX redirect,
  unaligned line-crossing accesses use the start address, M ops one EX cycle. The default
  pipeline still has no store-load forwarding, memory-port structural hazard, or TLB-walk
  cost; those exist only in the optional hazard/TLB/contention models and their limits are
  scoped there: the store buffer drains FIFO through one port with no MSHR or prefetch,
  the TLB is fully associative over one page size with a fixed walk latency, and multi-hart
  contention is the analytic shared-port rule for identical harts, not cycle-level SMP
  interleaving or coherence. Cache-dimension extensions are local analytic rules: there is
  no prefetch queue latency, coalescing, compression, partitioning, exclusive hierarchy,
  or random replacement state; unmodeled GEM5 settings are rejected at dialect admission
  (ADR 0044). The functional model has a real TLB since ADR 0013; the timing TLB is an
  independent observer.
- Decoupled model limits (ADR 0026): issue is in order inside the reservation stations, so
  a blocked uop holds younger uops behind it; retirement is one command per cycle; the
  scoreboard covers X/F registers only (vector registers are outside `RegSet`); control
  flow follows the executed trace and charges a fixed redirect penalty; no branch
  prediction, speculation, store-load forwarding, memory-port or coherence contention; the
  model is a local analytic timing model, not an out-of-order hardware claim.
- Decoder pitfalls seen in practice: slli uses funct6=0 + 6-bit shamt, slliw funct7=0 +
  5-bit; srai checks upper bits, not just funct3; S/B/J immediate bit scrambling is easy to
  get wrong — when a layout feels wrong, write the expected word from the spec/objdump into
  a test first, then fix
  [fields.rs](../../src/rust/isa/syntax/fields.rs); never patch the decoder to compensate for
  a field bug;
  CSR immediate ops encode zimm in the rs1 field (no register read); FENCE rd/rs1 are
  reserved and must be zero while fm/pred/succ live in Imm::Fence; do not add strings to
  Op semantics — add a formatter arm; `DecodeError.reason` is for developers, not guests.

## 9. Extension guide
- ISA modules:
  [syntax/types.rs](../../src/rust/isa/syntax/types.rs) ->
  [syntax/fields.rs](../../src/rust/isa/syntax/fields.rs) ->
  [syntax/decode.rs](../../src/rust/isa/syntax/decode.rs) ->
  [syntax/encode.rs](../../src/rust/isa/syntax/encode.rs) ->
  [syntax/format.rs](../../src/rust/isa/syntax/format.rs) ->
  [extensions/rvc.rs](../../src/rust/isa/extensions/rvc.rs) ->
  [extensions/fp.rs](../../src/rust/isa/extensions/fp.rs) ->
  [metadata/csr.rs](../../src/rust/isa/metadata/csr.rs) ->
  [metadata/profile.rs](../../src/rust/isa/metadata/profile.rs) -> the isa tests.
- IR/event/timing modules:
  [graph/effects.rs](../../src/rust/ir/graph/effects.rs) ->
  [graph/cfg.rs](../../src/rust/ir/graph/cfg.rs) ->
  [text/render.rs](../../src/rust/ir/text/render.rs) ->
  [schema/event.rs](../../src/rust/ir/schema/event.rs) ->
  [hart/execution/observe.rs](../../src/rust/hart/execution/observe.rs) ->
  [timing/schema/config.rs](../../src/rust/timing/schema/config.rs) ->
  [timing/model/cache.rs](../../src/rust/timing/model/cache.rs) ->
  [timing/model/memory.rs](../../src/rust/timing/model/memory.rs) ->
  [timing/model/pipeline.rs](../../src/rust/timing/model/pipeline.rs) ->
  [timing/model/queue.rs](../../src/rust/timing/model/queue.rs) -> the timing tests.

When adding an instruction:
1. Add Op variant + mnemonic (+ required_extension and is_terminator if relevant).
2. Add field layout/decoder helper; reject reserved combinations explicitly.
3. Add encoder arm + roundtrip test; formatter arm + test.
4. Add semantics in [hart/execution/exec.rs](../../src/rust/hart/execution/exec.rs) + trap
   causes; add a guest test; run the QEMU differential.
5. Update [docs/ISA.md](../ISA.md) and this file/KB in the same change.

Verification strategy: UTs pin fields/decode/encode/format/CSR/profile and the 100k-word
no-panic fuzz + 200k sampled roundtrip; RVC has the exhaustive parcel test; fp has
directed/host-random/QEMU differential tests. UTs do NOT prove architectural semantics —
guest/QEMU differential does. Linux boot gates
([simctl/tests/linux_boot.rs](../../src/rust/simctl/tests/workloads_linux.rs)) do not enter
the timing model.

KB queries:

Source: [scripts/kb.sh](../../scripts/kb.sh) query usage against the indexed isa/ir/hart/timing
crates.
```
scripts/kb.sh query "immediate extraction sign extension S B J" --crate isa
scripts/kb.sh query "profile allows required_extension" --crate isa
scripts/kb.sh query "instruction effects register memory control" --crate ir
scripts/kb.sh query "commit access trap event observer" --crate hart
scripts/kb.sh query "load-use forwarding branch resolution pipeline" --crate timing
```
