# ISA-13 closure: AME (Ztt) v0.6 pilot profile, delta table, and oracle (2026-12-30)

ISA-13 is closed. An opt-in `ame` profile (frozen base + appended `Extension::Ame` bit 43),
19 AME instructions with the pinned v0.6 encodings, AME CSRs/ownership/MS enablement, typed
M/Acc state and a fail-closed checkpoint section are implemented and tested. The official
encoding guest computes the COV-14 `ame_gemm_epilogue_pilot` INT8 GEMM/epilogue and matches
the IREE/NEMU golden bytes (`sha256:6eda6f6a51348a2268a6f9baa1bc68082f2a116878dc2353a3c222d08897e511`),
including checkpoint split/resume at a mid-kernel step. No frozen profile, board, DTB,
QEMU 11.2.0 oracle, or asset pin changes; VME/Zvt stay excluded. The implementation
contract is [ADR 0069](../adr/0069-isa13-ame-ztt-pilot-profile.md).

## Pins and probe evidence

- AME (Ztt) v0.6: `riscv/riscv-attached-matrix-extension` commit
  8d27acdcee7a189aad4e2907412e0c40a9d4b9e2 (CC-BY-4.0, community draft, 138 instructions,
  opcode 0x2b, funct3=0). The pilot subset was taken from the pinned
  `INSTRUCTION_ENCODINGS.md` and semantic adoc definitions; no spec text is copied.
- XuanTie V0.6.0 baseline: `XUANTIE-RV/riscv-matrix-extension-spec` commit
  56d280aaa3641e4b935564f48942467018e498af (Apache-2.0, preview revdate 12/2024). The
  repository publishes no separately versioned "C950 enhanced MME" binary encoding
  addendum, so parity is bounded to the public V0.6.0 baseline and no vendor-only encoding
  is claimed.
- Executed functional reference (COV-14): NEMU checkout cfa950f26cd85780a4ee86ecb83d70ca0d45386e
  (gitee mirror, 2026-08-18, Mulan PSL v2); GitHub master 812c04b88ee5aaaac6bc97e9b86c188bc8b2bd8a
  is the research pin from ADR 0062. Reference-only; no code copied or vendored.
- Source probes (no fork binary built): RuyiSDK LLVM `ame0p6` branch
  6de2070f17efcd683d041aa883c7cb1228d44821 (`RISCVInstrInfoAME.td`, 143 defs) confirms every
  pilot funct7/xfunct5/fixed word; RuyiSDK QEMU `ame-0.6` branch
  6412f1f1cac57f99460cdf689c52c16c62825e0e (`ztt.decode`, `cpu_bits.h`, `ame/datatype.*`)
  confirms encodings, CSR addresses 0x800/0x810-0x812/0xcc0/0xcc1/0xcc3, and
  `MSTATUS_AME_MS=0x0600_0000` (bits 26:25). The local LLVM 21.1.8 and frozen QEMU 11.2.0
  binaries have no AME support, so no AME fork binary execution is claimed.

## Formal delta table

| Aspect | AME (Ztt) v0.6 | XuanTie V0.6.0 baseline | NEMU executed reference | Pilot mapping / classified deviation |
|---|---|---|---|---|
| Encodings and mnemonics (`encodings`) | 138 instructions, opcode 0x2b, funct3=0, R3 funct7 / R2 funct7+xfunct5 / R1 xfunct10 / 1 fixed | Tile-centric mnemonic set (`msettilem/k/n`, `msetcfg`, `mgetcfg`, `mfmacc`/`mmacc`, `mla`/`msa`/`mlct`/`msct`, `mzero`, `mrelease`, `mpack`, `mslide`) with no published binary addendum | `minit`, `msettile*`, `msetcfg`/`mgetcfg`, `mla`/`msa`/`mlct`/`msct`, `mmacc`, `mzero`, `mlib` variants, `macquire`/`mrelease`/`msync`; encodings fixed by NEMU decode, not the Ztt table | 19 Ztt instructions match v0.6, LLVM `ame0p6`, and QEMU `ame-0.6` exactly; NEMU encoding fields differ (for example NEMU `mmacc` uses a different funct3/imm layout) and is mapped semantically only; no C950/exotic binary claim |
| Config / type (`config-type`) | `msettyp`/`mgettyp`, `asettyp`/`agettyp`; descriptor 32-bit with custom/sign/sat/round/reserve/class/size; integer and IEEE FP encodings | Separate tile-shape setters and config registers; a config bitfield enables state | `msetcfg`/`mgetcfg`; `MS`-style config registers and datatype IDs INT8/INT32/FP16/BF16/FP32 among others | `msettyp`/`asettyp` and getters with descriptor parse; INT8/INT32 and FP16/BF16/FP32 accepted; all other sizes/formats return `amestatus.UN` and leave state unchanged |
| Alignment / RVWMO (`alignment-rvwmo`) | v0.6 relaxes memory alignment and orders AME memory under RVWMO | XuanTie tile loads/stores have their own alignment/layout rules | NEMU host-memory helpers use element alignment per access | Pilot requires base aligned to element width (1/2/4 bytes) and raises load/store address-misaligned for violation; memory bytes are accessed in program order on a single in-order hart (RVWMO-compatible); mid-transfer faults can leave earlier bytes of that transfer written (recorded limitation) |
| Rounding / flags (`rounding-flags`) | Integer descriptors carry a rounding field (don't care for exact INT8/INT32); FP descriptors carry 4-bit rounding plus inf/denorm flags; FP flags accrue | Vendor rounding/flags vocabulary (`mfflags`-style sticky flags) | FP operations use explicit rounding modes and sticky `mfflags`; INT8 path exact | FP rounding codes 0..4 map to RNE/RTZ/RDN/RUP/RMM and RNO is unsupported (`UN`); binary32 soft-float FMA raises sticky `amefflags`; INT8 saturation sets sticky `amexsat`; integer rounding bits are ignored |
| AMU ownership / busy (`amu-busy-sharing`) | `ame.acquire` wait modes TRY/BOUNDED_WAIT, descriptor timeout class, status bits GRANTED/BAD_DESC/BUSY; `ame.release`; `MS` Initial/Clean/Dirty | `macquire`/`mrelease`-style acquire/release state with vendor MS fields | `macquire`/`mrelease`/`msyncreset`/`mfence` with `msync` protocol | Single-hart exclusive backend: valid TRY or BOUNDED_WAIT (timeout 0..3 or 0xF) returns GRANTED; reserved encodings return BAD_DESC; BUSY/shared-AMU arbitration is not modeled; acquire is idempotent for the owner; release resets state and sets MS Initial |
| Capability bits and CSRs (`capability-bits`) | `amenlen`, `ameudsz`, `ameown`, `amestype`, `amefflags`, `amexsat`, `amestatus`; capability values fixed by implementation | Vendor config/parameter registers; no fixed public address map for C950 | `mcfg`, `mfflags`, reference model state | `amenlen=16`, `ameudsz=8`, `ameown.OWNED`; QEMU-address probe `0x800/0x810-0x812/0xcc0/0xcc1/0xcc3`; writable context CSRs require owned+MS, capabilities/own readable without ownership; `amestatus.UN` and `amexsat` are sticky/clear-by-write; no vendor capability parity claim |
| C950 enhancement boundary (`c950-boundary`) | Ztt v0.6 is the normative direction | Public preview is the only vendor baseline; C950-only additions are unspecified | NEMU backend is a semantic/vectorization reference | Pilot is Ztt-first; C950-only encodings, vendor-only instructions, and full 138-instruction coverage are excluded; elementwise/2-D vocabulary covers the public fusion direction without vendor-parity claim |
| Excluded domains (`excluded-domains`) | FP8/TF32/FP64, 4/16/64/128-bit integers, full instruction set, shared AMU | Vendor-specific C950 features | NEMU extra scaled MX/NVFP4 and sync features | Excluded; VME/Zvt excluded by ADR 0055/0062 |

## Implementation and legality evidence

- Decode/encode/format: `ame` profile required-extension mapping, appended bit 43 with
  frozen bitmasks unchanged. The 19 pilot instructions are `ame.acquire`, `ame.release`,
  `agettyp`, `asettyp`, `mgettyp`, `msettyp`, `mzero.2d.acc`, `mzero.2d.m`, `mmov.m.a`,
  `mmov.a.m`, `mmov.m.m`, `mmulacc.2d`, `mmulacc.ew`, `mls.rm`, `mls.cm`, `mls.1r`,
  `mss.rm`, `mss.cm`, `mss.1r`; sample words decode, re-encode exact, format, and are
  profile-gated; reserved R1/R2/bank encodings rejected. CSR metadata gates all seven
  addresses behind `Extension::Ame` and keeps the frozen view closed.
- Execute/CSR/state: ownership, BAD_DESC vs GRANTED, idempotent owner acquire, release
  reset, MS Off/Initial/Clean/Dirty transitions, Dirty SD reporting, mstatus/sstatus MS
  shadow and illegal MS-off-while-owned, CSR access legality and write semantics; datatype
  register alignment/span errors, unsupported descriptor `UN` behavior, integer and FP
  matmul/elementwise, moves/zero, and sticky flags. Integer GEMM and elementwise folds and
  FP32/BF16/FP16 (`1.0`/`1.5` exact conversion) expectations are unit covered.
- End-to-end guest: official-encoding RV64 program enables MS, acquires, configures
  INT8/INT32, loads A/B with `mls.rm`, computes `mmulacc.2d`, moves Acc to M, stores with
  `mss.rm`, runs the scalar bias/ReLU/truncate epilogue, and exits; output equals the IREE
  and NEMU golden digest above. A checkpoint taken mid-kernel restores in a fresh machine
  and finishes with byte-identical final checkpoint and output.
- Fail-closed gating: AME instructions trap illegal on the frozen base profile, with the
  `ame` profile when MS is Off, and when MS is enabled but the backend is not owned.
- Checkpoint: AME section is 5196 bytes appended only for `Extension::Ame`; decode rejects
  bad owned/fflags/xsat/status tags, truncation, trailing bytes, cross-profile payloads,
  and MS bits on non-AME profiles. Frozen profile payloads are byte-identical.

## Tests and gates

- `isa` AME tests: 2 metadata tests plus 3 decode/encode/format/gating tests (including
  `mmulacc.ew`); `hart` AME unit tests: 6 (ownership/CSR/MS, datatypes/UN, moves/zero/GEMM,
  FP/elementwise, checkpoint fail-closed, frozen MS rejection); `machine` AME integration
  tests: 2 (golden + checkpoint split/resume; profile/MS/unowned fail-closed).
- `simctl --profile ame` maps to the new profile; existing CLI, workspace, docs gate, and
  self-test suites must stay green before closure is recorded.
