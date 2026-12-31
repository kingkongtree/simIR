# SpacemiT AI stack reference signals (2026-12-31)

Scope: reference-only review of two public vendor signals for the RISC-V + OpenHarmony +
ONNX + LLM directions: the SpacemiT ONNX Runtime 1.31.1+spacemit.a0 release and the
Firefly SpacemiT AI SDK llama.cpp page with the companion `spacemit-com/llama.cpp`
releases. This record adds no asset, pin, profile, gate, or issue
status/trigger/acceptance change; the live register remains [ISSUES.md](../ISSUES.md).

## Inputs (retrieved 2026-12-31)

- SpacemiT ONNX Runtime release `1.31.1+spacemit.a0` (published 2026-12-14): plain ONNX
  Runtime 1.31.1 matching upstream API/ABI, with no vendor execution provider (the EP is
  released separately); assets for rv64 Linux glibc, rv64 OpenHarmony musl, and x86_64
  Linux reference; the main change fixes an OpenHarmony inference-path deep-recursion
  thread-stack overflow; CPython 3.12-3.14 `linux_riscv64` wheels are on a separate index
  and there is no OpenHarmony wheel.
- Firefly SpacemiT AI SDK llama.cpp guide (page updated 2026-07-22) and
  `spacemit-com/llama.cpp` releases v0.2.1 through v0.2.8 (latest 2026-12-25): GGUF/GGML
  LLM inference on K1/K3 with RVV, IME/IME2, and an optional SMT vision extension through
  ONNX Runtime. Native build flags include `GGML_CPU_RISCV64_SPACEMIT`, `GGML_RVV`,
  `GGML_RV_ZFH`, `GGML_RV_ZVFH`, `GGML_RV_ZICBOP`, `GGML_RV_ZIHINTPAUSE`, and
  `GGML_RV_ZBA`; multimodal adds `GGML_CPU_REPACK`, `LLAMA_SERVER_SMT_VISION`, and
  `SPACEMIT_ORT_DIR`. Every release publishes `riscv64` and `riscv64.ohos` assets.
- Resource contract in the guide: K1 up to 4 threads; K3 has 8 AI cores and up to 8
  concurrent inference threads; core affinity via `SPACEMIT_PERFER_CORE_ID`; TCM occupancy
  and `spacemit-tcm-smi -c` cleanup after abnormal exits; ONNX Runtime EP affinity via
  `SPACEMIT_EP_INTRA_THREAD_AFFINITY`.

## Issue mapping

| Issue | Signal | Disposition |
|---|---|---|
| ISA-06 | Native llama.cpp build enables `Zfh`/`Zvfh`; [ISA.md](../ISA.md) has no `Zvfh` (SEW16 vector FP illegal) and lists Zfh/Zfhmin and Zvfh/Zvfhmin under ISA-06; `Zba`, `Zicbop`, and `Zihintpause` are already covered by the base, cmo, and unpriv profiles. | Candidate consumer signal for Zfh/Zvfh only. It is not a simIR guest or workload requirement; status, trigger, profile, and acceptance stay unchanged until an ADR and decode/execution evidence exist. |
| PLAT-04 | Released rv64 OpenHarmony musl ONNX Runtime library with a thread-stack overflow fix; llama.cpp publishes `riscv64.ohos` assets for v0.2.1-v0.2.8 while the Firefly SDK platform table marks K1/K3 OpenHarmony 5.0 unsupported. | Add to the P1 gap matrix as an OHOS/musl AI-stack support-status discrepancy and a userspace stack-depth constraint for a future standard-system gate. Library assets only: no image, rootfs, or build recipe; trigger unchanged; no gate. |
| COV-15 | llama.cpp/GGUF prior art: text GGUF plus ONNX vision split, Q4_K_M/Q4_0/Q4_1/Q2_K/Q3_K quantizations, complete tokenizer/config/weight layout, K1 up to 4 threads, K3 8 AI cores and an 8-thread cap, TCM state cleanup; official Qwen3/Qwen3.5 models are 0.6B-30B-class. | Prior-art note only, consistent with [ADR 0072](../adr/0072-qwen-deepseek-mcu-model-workloads-and-compiler-feedback-deferral.md) on official Qwen being application-class. No MCU-scale model, bare-metal guest, AME tile packing, feedback loop, golden, or checkpoint split/resume; trigger unchanged. |
| ISA-07, ISA-13, ACCEL-02 | Vendor-private IME/IME2, SMT, TCM, and Spine Runtime on AI cores. | Outside ratified ISA; not an AME oracle and carries no manual or pin. ISA-07 boundary exclusion unchanged; TCM occupancy and reset are conceptual only for ACCEL-02 and change no protocol or evidence. |
| PLAT-07 | SpacemiT AI SDK stack: ONNX Runtime EP, llama.cpp, vLLM, Triton, and ModelZoo over K1/K3 Bianbu/Buildroot. | Vendor-direction watchlist signal only; no spin-off trigger met. |
| ISA-02, ISA-08, ISA-09, HOST-02, HOST-03 | No concrete extension, threat-model, privileged, or KVM delta signal. | No change. |

## Decision

- Record these as reference signals only in the linked issue sections; no status, trigger,
  acceptance, priority, score, profile bit, decoder, CSR, board, DTB, oracle, pin, gate, or
  bundled asset changes.
- Revisit only when a concrete simIR guest or workload requires Zfh/Zvfh, an OpenHarmony
  image or build recipe arrives, or an MCU-scale COV-15 asset path is selected.

## Sources

- SpacemiT ONNX Runtime release — https://github.com/spacemit-com/onnxruntime/releases/tag/1.31.1%2Bspacemit.a0
- Firefly SpacemiT AI SDK llama.cpp guide — https://community.t-firefly.com/en/docs/ai/dev-toolchain/SpacemiT-AI-SDK/compute-stack/ai-compute-stack/llama-cpp
- SpacemiT llama.cpp releases — https://github.com/spacemit-com/llama.cpp/releases
