# 0069 — ISA-13 AME (Ztt) v0.6 opt-in pilot profile

Date: 2026-12-30. Status: accepted as the ISA-13 implementation contract. This is an
opt-in pilot only: no frozen profile bitmask, board, DTB, QEMU 11.2.0 oracle, asset pin,
or default CLI path changes. It implements the gated direction fixed by
[ADR 0062](0062-isa12-c950-mme-ame-feasibility.md) and leaves VME/Zvt excluded.

## Profile and enablement

- New profile name `ame` (`--profile ame`): the frozen base breadth
  `rv64imafdc_zicsr_zifencei_zba_zbb_zbs` plus the appended `Extension::Ame` bit (bit 43).
  Every earlier profile bitmask and its checkpoint payload remain unchanged.
- `mstatus.MS[1:0]` is the pilot state-enable field at bits 26:25 (`0x0600_0000`), matching
  the pinned QEMU `ame-0.6` definition. Values: Off=0, Initial=1, Clean=2, Dirty=3. The
  field is writable only when the profile contains `Extension::Ame`; it reads/shadow-mirrors
  through `sstatus`. `MS` Off makes every AME instruction and AME CSR illegal. AME
  instructions that modify state change applicable Initial/Clean fields to Dirty, and
  Dirty sets the status `SD` bit. Writing `mstatus`/`sstatus` to set MS Off while the
  backend is owned raises illegal instruction.
- `ame.acquire` requires MS non-Off and a valid descriptor; wait modes TRY (0) and
  BOUNDED_WAIT (1, timeout class 0..3 or 0xF) are accepted and reserved encodings return
  BAD_DESC without state change. The pilot backend is single-hart exclusive, so valid
  requests are GRANTED immediately (no BUSY state), an owner re-request is GRANTED without
  resetting state, and a new grant resets context state and sets MS to Initial.
  `ame.release` sets ownership off, unbinds/resets state, and sets MS to Initial; a
  non-owner release is a no-op preserving MS.
- AME CSRs are gated by the `ame` profile and use the provisional user-custom addresses
  probed from QEMU `ame-0.6` and the v0.6 table: `amestatus` 0x800, `amestype` 0x810,
  `amefflags` 0x811, `amexsat` 0x812, `amenlen` 0xcc0, `ameudsz` 0xcc1, `ameown` 0xcc3.
  Capability/own CSRs are readable without ownership; writable AME context CSRs and
  `amestatus` require MS enabled plus ownership; all writes to `ameown`/capability CSRs
  raise illegal. `amestatus.UN` clears when software writes 0 (write 1 leaves it set);
  `amefflags` holds five sticky FP flags; `amexsat.SAT` is sticky and cleared/set by write.

## Pilot subset and state

- Parameters: `AME_NELEM=256` (N=16), `AME_UNIT_DATATYPE_SIZE=8`, 16 M/Md registers, one
  Acc/Ad register. Matrix register groups are contiguous M registers (group size = datatype
  bits / 8, base register aligned to group size, group span within 16). Element order in a
  group is row-major; row/column-major `mls`/`mss` convert between memory order and
  row-major internal order. `amenlen=16`, `ameudsz=8`.
- Datatypes: standard signed/unsigned INT8 and INT32 with sign/saturation fields; standard
  IEEE FP16, BF16, FP32 with inf+denorm flags and rounding codes 0..4 (RNE/RTZ/RDN/RUP/RMM;
  RNO and other codes unsupported). Custom, reserved-mask, unsupported sizes (4/16/64/128
  integers, FP64, FP8), and other formats return unsupported through `amestatus.UN`.
- Instructions (19): `ame.acquire`, `ame.release`, `agettyp`, `asettyp`, `mgettyp`,
  `msettyp`, `mzero.2d.acc`, `mzero.2d.m`, `mmov.m.a`, `mmov.a.m`, `mmov.m.m`,
  `mmulacc.2d`, `mmulacc.ew`, `mls.rm`, `mls.cm`, `mls.1r`, `mss.rm`, `mss.cm`, `mss.1r`.
  Encodings are opcode 0x2b, funct3=0, R3 funct7=0x4a (mmulacc.2d)/0x0e (mmulacc.ew),
  R2 bank0 funct7=0x51 xfunct5 in {0x00..0x03,0x16..0x1e}, R2 bank1 funct7=0x52 xfunct5=0x09
  plus fixed `ame.release` 0xa4a0002b, R1 funct7=0x53 selector 0/1 for mzero acc/m. They
  match the pinned AME v0.6 encoding table, LLVM `ame0p6` `RISCVInstrInfoAME.td`, and QEMU
  `ame-0.6` `ztt.decode`; unlisted encodings remain illegal.
- Integer `mmulacc.2d`/`mmulacc.ew`: INT8 signed sources and signed INT32 accumulator;
  matmul folds C += sum(A*B) over 16, elementwise folds C[i] += A[i]*B[i]. Unsigned or
  mismatched descriptors set UN without writing the destination. Saturation clamps to
  INT32 and sets `amexsat`.
- FP `mmulacc.2d`/`mmulacc.ew`: FP16/BF16/FP32 source pair (descriptors equal) with FP32
  accumulator; products and accumulation use the shared `isa::fp` soft-float binary32 FMA
  with the accumulator rounding code, FP16/BF16 inputs convert exactly to binary32, and
  raised flags OR into `amefflags`. Accumulation is sequential FMA in row-major order.
  FP8/TF32/FP16-or-BF16 accumulators are unsupported (`UN`).
- Moves/zero/type config: `msettyp`/`asettyp` validate register index before state, write
  the descriptor and clear the required group/accumulator bits for supported datatypes;
  `mzero` clears elements of the typed group/accumulator; `mmov` requires supported
  matching descriptors and aligned groups. `mgettyp`/`agettyp` zero-extend the 32-bit
  descriptor into the GPR `rd`; read-only ops do not mark MS dirty.
- Memory: square transfers use 256 elements with element width from the descriptor
  (INT8=1, FP16/BF16=2, INT32/FP32=4 bytes). The base address must be aligned to element
  width; misalignment raises load/store address-misaligned. Memory accesses are byte
  accesses in program order (RVWMO-compatible, in-order single hart); a mid-transfer fault
  may leave earlier bytes of that transfer committed (pilot limitation). `mls.1r`/`mss.1r`
  move 256 bytes to/from one arbitrary M register without a typed descriptor.
- Exceptions: all encoded register indices and group alignment/span are checked before
  state changes (illegal instruction); unsupported datatypes/type pairs set `amestatus.UN`
  and leave destinations unchanged; traps are precise for register-only operations.

## Checkpoint, state and frozen boundary

- AME state (16×256-byte M registers, 1024-byte Acc0, 16 Md words, 1 Ad word, ownership,
  amestype/amefflags/amexsat/amestatus) is appended to the hart checkpoint only when the
  profile contains `Extension::Ame` (5196 bytes). Decoding validates tags, flag masks,
  lengths, trailing bytes and rejects MS bits on profiles without `Extension::Ame`.
  Unsupported tags/masks return `InvalidAmeState`, so stale or cross-profile checkpoints
  fail closed. Split/resume at a mid-kernel checkpoint produces byte-identical final
  checkpoints and outputs in the end-to-end test.
- Frozen profiles, boards, DTBs, QEMU 11.2.0 pins, and existing checkpoint payloads do not
  change. AME code is unsafe-free and kept behind the profile bit; VME/Zvt, C950-only
  encodings, AMU multi-hart sharing, and the rest of the 138-instruction draft stay out.
