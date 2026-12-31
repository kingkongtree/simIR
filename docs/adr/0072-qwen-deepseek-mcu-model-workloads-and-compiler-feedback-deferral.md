# 0072 — Qwen/DeepSeek MCU-class complete-model and compiler/feedback infrastructure deferral

Date: 2026-12-31. Status: accepted as assessment and deferral. No profile bit, decoder,
CSR, board, DTB, checkpoint layout, frozen oracle, toolchain pin, weight asset, gate, or
runtime change. Implements the assessment requested after
[ADR 0071](0071-v06-ame-rvv-model-workloads-and-host-fp-kernels.md).

## Scope

The assessment covered four questions: whether a larger Qwen/DeepSeek-family transformer
can run on real `llama.cpp` inside simIR; whether AME plus host SIMD gives a larger
speedup on that workload; whether an IREE feedback loop can improve cross-compiler output
enough to speed the simulation; and whether host RVV SIMD, host SIMT, or Guest SMP Linux
should be used for llama.cpp layers. The owner accepted a complete-infrastructure and
complete-weights direction at MCU scale with hour-scale simulation time, then approved
deferring the work until the external ecosystem and simulation references mature.

## Findings

### Model scale and complete-weight boundary

- Official Qwen and DeepSeek small checkpoints are embedded-Linux scale, not MCU scale:
  Qwen2.5-0.5B-Instruct, Qwen3-0.6B, and DeepSeek-R1-Distill-Qwen-1.5B retain hundreds
  of megabytes to about a gigabyte at INT8 or 4-bit quantization and require a large
  vocabulary embedding and output head.
- A genuinely MCU-class complete model needs a complete tokenizer, configuration, and
  trained or distilled Qwen/DeepSeek-style tiny weights with a reduced vocabulary, or a
  non-Qwen tiny model such as TinyStories or llama2.c. Such a model is not an official
  Qwen or DeepSeek checkpoint and must carry its own training recipe, license, and SHA
  pin.
- A full Qwen4-class forward pass in a full-system instruction-level simulator is not a
  practical acceptance target: Linux boot alone is about 29 s in the current baseline,
  BERT128 takes 36.9 s for 4,416 AME tiles, and YOLOv8n takes 70.7 s; hundreds of
  megabytes of weights, guest MMU traffic, dequantization, and single-token memory-bound
  GEMV dominate wall time. Prefill with 16 or more tokens can use AME 16x16 tiles, while
  M=1 decode is better served by RVV or INT8 GEMV.

### Prior art and simulator/compiler infrastructure

- **IREE:** a compiler and runtime with host golden execution, linalg fusion, data
  tiling, and RV64+V code generation through LLVM. It is not a full-system simulator,
  has no Linux boot/device/checkpoint/oracle layer, and upstream IREE has no AME backend.
  The separate-project `iree-ame` effort currently covers metadata and ADR 0064 bundle
  export, not full AME lowering.
- **Coral NPU:** `google-coral/coralnpu-compiler` is an IREE compiler-plugin target
  precedent with a companion NPU software and RTL/verification stack. It is not a
  general full-system simulator and provides no AME or C950 backend.
- **XuanTie C950/MME:** the closest functional stack combines RuyiSDK LLVM `AME`/`ame0p6`
  forks, a QEMU `ame-0.6` fork, a NEMU `CONFIG_RV_AME=y` functional backend with
  vectorized INT8/FP matrix kernels, `AME-operator`, and PyTorch/TileLang/Triton
  operator tooling. These components are loosely coupled, the QEMU fork is not the frozen
  oracle, NEMU is a functional ISA simulator rather than a unified deterministic
  full-system/checkpoint/feedback platform, and the C950 enhanced MME binary addendum is
  not public. License and compatibility boundaries remain those of ADR 0062 and ADR 0063.
- **gem5 and RVME:** performance-exploration simulators for matrix-engine architecture
  research, not production end-to-end LLM infrastructure.
- **simIR:** ADR 0061, ADR 0063, ADR 0064, ADR 0065, ADR 0066, ADR 0067, ADR 0068,
  ADR 0069, ADR 0070, and ADR 0071 already provide the neutral matrix IR, offline
  trace/feedback contracts, trace-driven accelerator device engine, AME pilot profile,
  NEMU-referenced host kernel, and real-Linux BERT/YOLOv8n AME+RVV guests. The missing
  pieces are official stable AME compiler/simulator practice and a complete weight asset.

### Complete infrastructure required if reopened

1. Model layer: complete tokenizer, configuration, weights, quantization scales, license
   record, SHA pin, GGUF/ONNX/MLIR conversion, and AME 16x16 tile weight packing.
2. Compiler layer: MLIR/linalg lowering to AME INT8/FP32 plus RVV epilogues, static
   shapes, operator fusion, INT8 quantization, and a real AME lowering path rather than
   the current metadata-only exporter.
3. Simulation layer: a bare-metal MCU-scale guest for the complete model and an optional
   embedded-Linux small official-weight tier, with deterministic output, counters, and
   checkpoint split/resume for hour-scale runs.
4. Golden layer: IREE or PyTorch host golden, tolerance policy, and differential checks
   against an independent functional emulator where one exists.
5. Feedback layer: `simir.feedback/0.1` reports of guest steps, traps, AME tile
   utilization, RVV operations, host SIMD hits, and memory traffic, fed back into
   compiler tiling, fusion, packing, quantization, and prefill/decode selection.

### Acceleration conclusions

- AME plus host SIMD scales better as GEMM share grows, but the immediate missing host
  path is AME INT8-to-INT32 acceleration using the existing `hostsimd` INT8 kernel;
  weight prepacking and guest data movement become the next bottlenecks.
- Blanket per-instruction host SIMD for RVV is not worthwhile at VLEN=128 with 4-lane
  e32 operations; the earlier FP32 experiment was neutral or slower because of call and
  MXCSR/flag overhead. Only targeted INT8/INT32 dots, hot RVV loops, or block/loop
  fusion justify host RVV SIMD.
- IREE feedback is feasible as an offline profile, recompile, and replay loop, but it
  optimizes generated guest steps and memory traffic; it does not remove Linux boot cost
  and cannot generate AME instructions without an actual AME lowering backend.
- Guest SMP is deterministic cooperative round-robin on one host execution context and
  does not give wall-clock speedup (ADR 0060). `virt-simt` is a modeled accelerator
  device, not host SIMD, and llama.cpp does not map layers onto it automatically.

## Decision

1. **Defer the Qwen/DeepSeek MCU-class complete-model workload and compiler/feedback
   infrastructure.** The AME specification is still a draft community effort, no stable
   official AME compiler/simulator ecosystem or suitable simulation reference is
   available, and a licensed complete MCU-scale Qwen/DeepSeek-style tokenizer and weight
   asset is not mature enough to commit to.
2. **Keep the existing v0.6 implementation unchanged.** The AME pilot profile, BERT and
   YOLOv8n real-Linux guests, host FP32 tile kernel, offline trace/feedback contracts,
   accelerator device engine, and all frozen pins and oracles remain as released.
3. **Record a Deferred watch issue `COV-15` in [docs/ISSUES.md](../ISSUES.md).** Its
   trigger is an official stable AME (Ztt/MME) specification with a maintained compiler
   and simulator ecosystem, a licensed complete MCU-scale Qwen/DeepSeek-style
   tokenizer/weight asset or owner-approved reproducible training recipe with golden,
   and sufficient community practice to bound scope.
4. **If the trigger fires**, reopen with a complete MCU-scale Qwen/DeepSeek-style
   decoder: complete tokenizer and weights, bare-metal AME INT8/FP32 plus RVV plus
   hostsimd, AME INT8 host AVX2 kernel, compiler/IR lowering and feedback loop, golden
   comparison, counters, and checkpointed hour-scale simulation. Official small Qwen
   weights remain an optional embedded-Linux tier outside the MCU claim.

## Alternatives rejected

- Running full Qwen4 or an unmodified `llama.cpp` as the acceptance workload in
  full-system simulation.
- Treating the C950 LLVM/QEMU/NEMU forks as a stable official oracle or claiming C950
  binary parity without the unpublished enhanced MME addendum and a closed delta table.
- Vendoring IREE, MLIR, NEMU, QEMU, C950, or unlicensed `nexus-am-ame` code into a simIR
  core crate or runtime.
- Claiming wall-clock acceleration from Guest SMP or host SIMT without evidence.
- Using official Qwen or DeepSeek weights without per-model license and asset pin.

## Consequences

- This ADR closes as assessment and deferral; no code, asset, profile, board, DTB,
  oracle, toolchain pin, or gate changes occur.
- The issue register gains one Deferred watch item (`COV-15`); related prior work
  (`COV-14`, `ISA-13`, `PERF-16`, `ACCEL-02`, `TOOL-05`) stays covered and unchanged.
- Any future Qwen/DeepSeek MCU workload or AME compiler/feedback proposal must start from
  the `COV-15` trigger and this ADR's five-layer infrastructure boundary.


## Amendment — 2026-12-31

The owner reopened the direction and accepted a self-trained or distilled
Qwen/DeepSeek-style MCU-scale tiny model with llama2.c-like weights and complete
tokenizer/weight assets. The original deferral remains the record for official large
Qwen/DeepSeek weights, official stable AME compiler/simulator practice, and any full
Qwen4 claim; COV-15 is now Open for the self-trained/distilled MCU tier. The owner also
reopened PLAT-04, HOST-02, HOST-03, ISA-02, ISA-06, ISA-08, and ISA-09 in the same issue
register update.

## Reference signals — 2026-12-31

The SpacemiT AI stack (llama.cpp on K1/K3 with GGUF/text plus ONNX vision split, Q4
quantizations, RVV/IME/IME2 with TCM and AI-core limits, and ONNX Runtime 1.31.1+spacemit.a0
with an OpenHarmony musl build) was reviewed as prior art for the reopened MCU direction.
Official Qwen3/Qwen3.5 models remain 0.6B-30B application-class, consistent with the
embedded-Linux-scale finding above; the stack provides no MCU-scale weight asset,
bare-metal guest, AME tile packing, feedback loop, or golden. No trigger, acceptance,
profile, or asset change follows; details in
[the reference-signals record](../audits/2026-12-31-spacemit-ai-stack-reference-signals.md).
