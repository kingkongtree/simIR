# Glossary (plain language)

Add every new term here the first time it appears in docs. Release-facing terms only; no
internal codenames.

| Term | Meaning in this project |
|---|---|
| ISA extension | Modular architectural contract named by RISC-V (M, A, F, D, C, Zba/Zbb/Zbs, Zicsr, Zifencei, Zicntr, Zihpm, Sstc, Svadu, Smaia/Ssaia, H, Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh, Zbc/Zicond/Zihintpause/Zihintntl/Zimop/Zacas, Svpbmt/Svinval/Svade/Svvptc). Only official-stage Ratified specs can become release contracts; contracts are defined in [ISA.md](ISA.md) and uncovered specs in [ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages). |
| Official specification stage | RISC-V International specification lifecycle label: Draft and Development, Stable, Frozen, or Ratified; source pinned in [cli-config-testing.md §6](dev/cli-config-testing.md#6-pinned-upstream-assets-and-references). Only Ratified is eligible for a simIR contract. |
| Draft and Development | Official stage where structure and content remain subject to change; monitored via the [upstream source register](dev/upstream-sync.md), never claimed by a release contract. |
| Stable | Official stage where core structure is settled and changes are limited in scope; monitored only. |
| Frozen | Official stage where changes need a high threshold and normally require a follow-on extension; not eligible for a release claim. |
| Ratified | Official stage where no changes are allowed without a follow-on extension; the only stage eligible for an ISA contract, profile bit, checkpoint ABI, or oracle claim. |
| ISA completeness matrix | Official-manual-to-release status map (covered / uncovered) in [ISA.md §7](ISA.md#7-isa-completeness-and-specification-stages); uncovered specs are tracked in [ISSUES.md](ISSUES.md). |
| ISA contract status | Covered (已覆盖) or uncovered (未覆盖) in [ISA.md §7.2](ISA.md#72-covered-and-uncovered-contracts); uncovered specs are tracked in [ISSUES.md](ISSUES.md). |
| Runtime profile | Named ISA composition (`base`, `sstc`, `svadu`, `aia`, `hypervisor`, `hypervisor-aia`, `rvv`, `rvv-fp`, `crypto`, `unpriv`, `sv`) selected by `--profile`. Membership is defined in [ISA.md §5](ISA.md#5-runtime-profiles). |
| Feature ID | Hierarchical implementation identifier written as `domain.feature` or `domain.feature.subfeature` in [dev/architecture.md §12](dev/architecture.md#12-feature-map). |
| ISA | Instruction Set Architecture: the architectural contract (instructions, registers, privileged behaviour). |
| Extension | A named add-on to the base ISA (M multiply, A atomics, F/D floating point, C compressed, B bitmanip, ...). |
| CSR | Control and Status Register: privileged state accessed by Zicsr instructions. |
| Privilege mode | M (machine/firmware), S (supervisor/OS), U (user). |
| Trap | Synchronous exception or asynchronous interrupt that transfers control to a handler. |
| Delegation | Deciding whether an S/U trap goes to S-mode (medeleg/mideleg) or M-mode. |
| MMU / Sv39/48/57 | Page-table translation for 39/48/57-bit virtual addresses. |
| PMP | Physical Memory Protection: PMP entries restricting physical access. |
| RVC / C | Compressed 16-bit instructions that expand to canonical instructions. |
| Decoder / encoder | bytes -> typed Instruction / typed Instruction -> bytes. |
| IR | Intermediate representation: typed program structure (blocks/CFG/ops) used for analysis, display and timing. |
| Instruction-level IR | `IrInst`: decoded ISA instruction + pc + typed effects; no SSA or second execution semantics. |
| Effects | Structural summary of an instruction: register reads/writes, CSR operand access, memory read/write and control kind. |
| Event schema | Typed observation records (Access/Commit/Trap) emitted by a hart step for trace/timing consumers. |
| Commit / access / trap event | Retired-instruction record / successful memory access record / trap-entry record, ordered per step sequence number. |
| EventSink / EventTrace | Observer interface and in-memory collector for typed events; optional and read-only. |
| Memory attributes | Access properties (cacheable/shareable/device/secure) supplied by the platform (e.g., test-exit is device). |
| Domain tag | Event identity: execution domain kind, privilege and optional ASID/VMID/DMA IDs; `DomainTag::hart` leaves `asid`/`vmid`/`dma_id` unset, and `DomainTag::accelerator(dma_id)` tags accelerator DMA/commit events. |
| Accelerator domain | Separate deterministic execution domain (`accel` crate) with its own command queue, local memory and DMA; never a CPU hart ISA extension. |
| `virt-accel` | Opt-in board preset adding the NPU mailbox window at `0x0010_2000` to `virt`; selected with `--board virt-accel` or config `board = virt-accel`. |
| SIMT domain | Separate deterministic GPU execution domain (`simt` crate, ADR 0039): one 8-lane lockstep warp over a fixed kernel set, device-local shared memory and two-phase DMA; never a CPU hart ISA extension. |
| `virt-simt` | Opt-in board preset adding the SIMT mailbox window at `0x0010_3000` to `virt`; selected with `--board virt-simt` or config `board = virt-simt`; `virt-simt-1g` is the 1 GiB RAM variant used by real Linux SIMT/SIMD boot gates. |
| SIMT shared memory | Device-local `fabric::Tcm` region for warp operands/results with explicit accelerator/DMA ownership; not CPU-addressable system RAM. |
| TCM (ITCM/DTCM) | Device-local accelerator memory (`fabric::Tcm`) backed by sparse fabric RAM with explicit accelerator/DMA ownership; not CPU-addressable system RAM. |
| Command queue / timeline-fence | Bounded accelerator command FIFO with issued/completed/fence counters and deterministic fence targets. |
| Matrix tile (`Tile`/`TileConfig`) | One of 16 accelerator tile registers (`mt0..mt15`) with `ElemType::{I8,Bf16,Fp32}`, `1..=32` rows/cols and raw little-endian storage; supports 2D DTCM streaming, GEMM accumulate and transpose. |
| Soft-float RNE | Integer-only IEEE round-to-nearest-even implementation used for deterministic FP32/BF16 accelerator arithmetic (no host floating point). |
| ExecutionDomain | Trait pre-embedding execution-domain identity (hart now, accelerators later) for event producers. |
| CFG | Control-flow graph: basic blocks and their branch edges. |
| Step | One fetch + decode + execute + commit/trap unit in the core. |
| Precise exception | A fault leaves architectural state as if the faulting instruction did not execute. |
| Pipeline | Staged execution model (IF/ID/EX/MEM/WB) used by the timing model. |
| Hazard / forwarding / stall | Data/structural conflicts; bypassing results; delaying issue. |
| Load-use hazard | A load immediately followed by a consumer of its result; one bubble with forwarding in the timing model. |
| Branch resolution stage | Where a branch/jump redirect is decided (ID or EX); costs 1 or 2 redirect bubbles per taken transfer. |
| LRU | Least-recently-used cache replacement; each cache set evicts its oldest accessed line. |
| Write-back / write-allocate | Store policy: a store miss allocates a line and dirty evictions write back (counted without stalling). |
| Working set | Set of addresses/lines repeatedly touched by a loop; compare its size with cache capacity to reason about hits. |
| Trace-driven timing | Running the timing model over a recorded typed event trace, separate from functional execution. |
| ROB / OOO | Reorder buffer / out-of-order issue; timing-only vocabulary (`simir timing --queue` local model), never the functional core. |
| IPC / CPI | Instructions per cycle / cycles per instruction (timing model metrics). |
| AMAT | Average memory access time = hit time + miss rate x miss penalty. |
| Real Time Factor (RTF) | Host wall time divided by guest-visible simulated time (`steps x ticks x 100 ns`); RTF > 1 means slower than real time. Simulator cost metric, not a model result. |
| MIPS (simulator cost) | Retired million instructions per host second, using `insts = steps - traps`; aggregate over harts unless noted "per hart". |
| Step factor | Machine dispatches per retired instruction (`steps / insts`, >= 1); the excess is traps. |
| Dispatch | One hart step inside `SmpMachine`; a guest-visible hart step costs N dispatches over N harts. |
| Cache | Timing model of fast/slow memory levels; does not change functional memory. |
| Guest binary | A small RISC-V ELF built from source for testing ISA/feature behaviour. |
| Bare-metal | Guest runs without an OS, on our board model or QEMU. |
| Oracle / differential | Independent reference (QEMU, Spike, Sail) compared against simIR. |
| Checkpoint | Serialized architectural+device state with an exact compatibility gate. |
| HSM | Hart State Management (OpenSBI/SBI mechanism to start harts). |
| SMP | Symmetric multiprocessing: multiple harts sharing memory and interrupts. |
| PLIC / CLINT / UART / RTC | QEMU-virt interrupt controller, timer/IPI block, serial port, real-time clock devices. |
| FDT/DTB | Flattened Device Tree (binary): hardware description passed to Linux. |
| Artifact ID | Deterministic identity of a simulator build (source digest + version + profile). |
| Config | Typed runtime configuration from one flat `key=value` `--config FILE`; precedence CLI > file > defaults; not environment variables. |
| KB / RAG | Knowledge base / retrieval-augmented generation over our docs and notes. |
| Raw bytes / RawInsn | Fetched instruction encoding kept inside Instruction for identity, trap tval, RVC length and future binary IR/checkpoint. |
| Typed binary IR | Internal compact representation of decoded instructions/IR (no text): typed Instruction plus IR/CFG/events. |
| Text render | Human-readable LLVM-IR-style output generated from typed IR/instructions for debug/visualisation; never parsed back. |
| LLVM MC / TableGen | LLVM assembler/disassembler/table tools used for build-time tables, cross-check and oracles; not execution. |
| MLIR | Multi-level IR framework; possible export/dialect for timing/AI, not the CPU execution IR. |
| LLVM ORC / Cranelift | Optional host JIT backends for a later jit crate; preserve exact traps/checkpoint. |
| H / AIA | RISC-V hypervisor extension (HS/VS, two-stage, HFENCE, virtual interrupts) + Advanced Interrupt Architecture (IMSIC/APLIC); RISC-V's counterpart to ARM EL2, not EL2. |
| AIA profile / Smaia / Ssaia | Opt-in `aia` profile enabling AIA CSRs: `miselect`/`mireg`, `siselect`/`sireg`, `mtopi`/`stopi`, `mireg`/`sireg` indirect state, external-interrupt identity registers; not in the default `base` profile. |
| IMSIC | Incoming Message-Signaled Interrupt Controller: per-hart set of interrupt files (M + S) selecting/eoi registers; APLIC forwards wired interrupts as MSIs to `SETIP`/`SETIE`. |
| APLIC | Advanced Platform-Level Interrupt Controller: wired interrupt sources, per-domain (M/S) control, delegation/forwarding to IMSIC MSI or direct delivery; replaces PLIC on the `aia` board. |
| HS / VS mode | Hypervisor-extended supervisor mode (runs the host/guest OS) and virtual supervisor mode (runs the guest OS); the H extension adds `hstatus`, `hedeleg`/`hideleg`/`hie`/`hip`/`hvip`, `vs*` CSRs and bank switching between HS and VS views. |
| Two-stage / G-stage | Guest virtual address -> guest physical address (VS-stage walk via `vsatp`/`satp`, Sv39/48/57) -> host physical address (G-stage walk via `hgatp`, Sv39x4/48x4/57x4); VS PTE reads/writes also pass through G-stage. |
| `hgatp` / `vsatp` | Hypervisor guest address translation and protection register (VMID + G-stage root PPN + mode) and virtual supervisor `satp` (active VS-stage root under V=1). |
| `henvcfg.ADUE` / `menvcfg.ADUE` | Hardware A/D update enable bits: `henvcfg.ADUE` gates VS-stage A/D updates (needs `menvcfg.ADUE` too), `menvcfg.ADUE` gates G-stage A/D updates; ADUE=0 faults without write-back. |
| HFENCE.VVMA / HFENCE.GVMA | Hypervisor fences: invalidate VS-stage TLB entries for the current VMID (optionally by GVA/ASID), or G-stage entries by GPA/VMID (rs2=x0 all VMIDs); `SFENCE.VMA` under V=1 targets VS entries. |
| ROB local timing model | Deterministic analytic timing-only model for decoupled queueing and ROB latency (ADR 0026): `simir timing --queue` adds command/uop queues, reservation stations and a reorder buffer report with occupancy peaks and stall counters. The functional hart stays synchronous and precise; issue is in order and retirement is one command per cycle. |
| GEM5 reference harness | Env-located pinned GEM5 SE comparison (`tools/gem5/gem5_harness.py`) that adapts a simIR event trace into a replay ELF and reports IPC/stall/cache deltas with provenance; skips cleanly when no GEM5 binary is found. |
| `RvvCoreMini` / `CoreMini` / `VmeCoreMini` | Coral NPU configuration variants. The accelerator direction targets `RvvCoreMini` first with stable RVV 1.0. `CoreMini` is the fallback and experimental `VmeCoreMini`/`Zvt` is later. |
| `hypervisor` profile | Opt-in `--profile hypervisor` (`Extension::H` bit 17, profile bits `0x27fff`, non-AIA PLIC board) delivering HS/VS CSRs and traps, two-stage translation, HFENCE, G-stage A/D and H checkpoints (ADR 0020); at GEILEN=0, so no guest interrupt files (those live on `hypervisor-aia`). |
| `hypervisor-aia` profile | Opt-in `--profile hypervisor-aia` = AIA + H (bits `0x3ffff`, ADR 0021): H+AIA CSRs (`hvien`/`hvictl`/`hviprio1/2`/`vsiselect`/`vsireg`/`vstopei`/`vstopi`), `hstatus.VGEIN`, `hgeie`/`hgeip`, derived VSEIP/VSTIP, `virt-hypervisor-aia` boards and S-level IMSIC guest interrupt files. |
| `rvv` profile | Opt-in `--profile rvv` = Svadu + Zve64x (bit 18, bits `0x47fff`, ADR 0025): RVV 1.0 integer vector subset at VLEN=128/ELEN=64 with vector CSRs, `mstatus.VS` gating and vector checkpoints. |
| `rvv-fp` profile | Opt-in `--profile rvv-fp` = `rvv` + full V (bit 19, bits `0xc7fff`, ADR 0035): full V vector floating point at VLEN=128/ELEN=64 for SEW=32/64 using the deterministic integer-only softfloat reference; no `Zvfh`/FP16. |
| `crypto` profile | Opt-in `--profile crypto` = `base` + scalar cryptography Zbkb/Zbkc/Zbkx/Zknd/Zkne/Zknh/Zksed/Zksh (bits 20..27, bits `0xff00_eff`, ADR 0047): RV64 subset of Cryptography Extensions Volume I v1.0.1 with AES-64, SHA-2, SM3, SM4 and bitmanip forms; functional semantics only. |
| VGEIN / guest interrupt file | Virtual guest external interrupt number (6-bit `hstatus.VGEIN`, `hgeie`/`hgeip` GEILEN-bounded) selecting an S-level IMSIC guest interrupt file (pages 1..=guests per hart, stride `0x1000 << guest-index-bits`, up to 7 guests) for VS-level external interrupts (`hypervisor-aia`, ADR 0021). |
| KVM host boot gate | Ignored/cached Linux 7.3 LTS `CONFIG_KVM=y` gate (ADR 0022): a raw-syscall PID 1 init drives `/dev/kvm` (`KVM_CREATE_VM`/`KVM_CREATE_VCPU`/`KVM_SET_USER_MEMORY_REGION`/`KVM_SET_ONE_REG`/`KVM_RUN`) and enters a flat VS guest whose UART byte stores return as `KVM_EXIT_MMIO`; marker level only (no guest OS/SBI/interrupts). |
| ARMv9 / EL2 / CCA / RME | ARM architecture references: hypervisor, Confidential Computing Architecture/Realm Management Extension, TEE; used for concepts only. |
| CMO | RISC-V cache-management operations (Zicbom/Zicboz/Zicbop); explicit, unlike implicit hardware coherence. |
| Coherence | Platform-level guarantee that stores become visible in a defined order; functional model uses RVWMO + CMO + platform trait; cache timing separate. |
| PMP / ePMP / IOPMP | RISC-V physical memory protection (hart), enhanced PMP, I/O PMP (DMA/device isolation). |
| Smmtt / CoVE / AP-TEE | RISC-V confidential-computing/TEE direction (supervisor memory management/translation, confidential VM/TEE); evolving specs, no early claims. |
| TLM / AMBA PV | Transaction-level modeling (SystemC) / Arm Programmers' View bus modeling; cosim adapter boundary. |
| Fast Models / LISA | Arm Fast Models (licensed PV/timed models) / Synopsys LISA ADL toolchain; external, adapters only, never core IR. |
| Verilator / RVFI | Open-source RTL simulator / RISC-V Formal Interface trace port; used for lockstep cosim, not formal proof. |
| Formal / DV | Formal verification (riscv-formal/SymbiYosys on RTL, Sail spec) / design verification (upstream, random, differential). |
| NPU / GPU / SIMT | Specialized accelerator domains (matrix/local memories; warps/lanes/shared memory); modeled in accel, not as hart ISA. |
| IREE / HAL | MLIR-based compiler/runtime (HAL backend) used as AI front-end; we provide target/backend model and timing. |
| Coral NPU / Zve32x / Zvt / EQueue | RISC-V-based NPU example (RV32+vector+matrix, ITCM/DTCM, command queues/EQueue timing); accelerator target. |
| NEMU / AME (XSAI) / rvt | OpenXiangShan RV64 full-system emulator; Reference model: matrix/tensor = AME (`CONFIG_RV_AME`, XSAI Attached Matrix Extension proposal 14) + internal tensor `rvt` (`CONFIG_CUSTOM_TENSOR`); RVV VLEN=128 C model; explicit x86_64 AVX2/SSE2 host SIMD mapping (matrix transpose) with runtime `__builtin_cpu_supports` dispatch + scalar fallback. Not ARM Realm Management Extension. |
| EQueue / timing IR | Scheduling/timing graph idea (ops, deps, resources, latency); separate typed timing IR/dialect, not functional IR. |
| SMT / hyperthreading | Microarchitectural sharing of one pipeline by multiple threads; timing-only, not guest-visible harts. |
| Cosim | Co-simulation with external RTL/fast models via TLM/socket/RVFI adapters; tests/evidence, not core dependency. |
| Host acceleration / JIT / host SIMD | Optional translation or runtime-probed bit-exact integer SIMD kernels (L2 `semantic` `hostsimd`, scalar fallback); interpreter canonical; exact traps/checkpoint/events required. |
