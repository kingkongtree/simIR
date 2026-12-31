# simIR — 类型化、确定性的 RISC-V 全系统模拟器

[English](README.md) | 简体中文

simIR 是一款面向 ISA、平台、时序与加速器工程的类型化、确定性 RISC-V 全系统模拟器。它能启动真实 Linux 与 Zephyr 客户机，为每项能力提供可执行契约，并与冻结 oracle 逐项比对——所有结论都可复现。

## 项目特色

- **以证据为第一原则** — ISA、平台、时序和加速器能力都有可执行测试与固定的 oracle 证据；门禁失败即关闭，覆盖范围与限制完整记录在 [docs/ISA.md](docs/ISA.md)。
- **确定性与强类型设计** — 单一 Rust workspace、零第三方 crate；IR、事件、设备与配置全部类型化；支持可复现 checkpoint 与离线 Rust 1.88+（edition 2024）构建。
- **双轴加速模型** — `--accuracy timing|events|state` 与 `--speed reference|semantic|relaxed|native`（速度档位受门禁约束）组合，并支持按叶子开关微调；非法组合 fail-closed，兼容配置下客户机可见结果保持一致。
- **全栈平台覆盖** — virt 兼容平台、AIA/IMSIC/APLIC、PCIe、RISC-V IOMMU、Hypervisor、Supervisor 计时与计数器、RVV 向量、标量密码学、缓存管理与调试触发器，由固定的 Linux 7.3（OpenSBI v1.9）与 Zephyr v4.4.3 工作负载端到端验证。
- **确定性加速器域** — 可选的 NPU 域（`virt-accel`：mailbox、ITCM/DTCM、两阶段 DMA、`mt0..mt15` 矩阵 tile，支持 INT8/BF16/FP32 GEMM）与 GPU SIMT 域（`virt-simt`：8-lane 锁步 warp、`vec_mac`/`dot_reduce` kernel、共享内存 TCM），均具备类型化事件、golden checksum 与 checkpoint 拆分/恢复。
- **矩阵与 Transformer 模型工作负载** — 可选的 `ame`/`rvv-fp-ame` profile 在真实 Linux 用户态运行 YOLOv8n（64×64）与 4 层 BERT 编码器，GEMM 走 AME FP32 16×16 tile，LayerNorm/GELU/softmax/搬运走 RVV 向量指令；客户机输出与原生 IREE 3.14 golden 对齐，semantic 档 `hostsimd` 叶子用 AVX2+FMA 加速 AME FP32 并通过标量一致性测试。
- **面向商用友好** — Apache License 2.0，允许商用、修改和闭源分发（遵守 notice 与商标条款）。

## 支持的 ISA、扩展与 Profile

### ISA 与扩展组

| 领域 | 支持的契约 |
|---|---|
| 基础架构 | RV64I、M、A、F、D、C；Zba/Zbb/Zbs；Zicsr/Zifencei；M/S/U 特权级；Sv39/Sv48/Sv57；PMP |
| 监督计时与计数器 | Sstc、Zicntr、Zihpm |
| 内存与地址翻译 | Svadu；Svpbmt、Svinval、Svade、Svvptc（`sv`） |
| 中断与虚拟化 | Smaia、Ssaia；H；带 AIA 虚拟中断的 H |
| 向量 | Zve64x（RVV 1.0 整数子集，VLEN=128）；V（向量浮点，VLEN=128、ELEN=64）与 Zvfh |
| 标量密码学 | Zbkb、Zbkc、Zbkx、Zknd、Zkne、Zknh、Zksed、Zksh（`crypto`） |
| 非特权广度 | Zbc、Zicond、Zihintpause、Zihintntl、Zimop、Zacas（`unpriv`） |
| 缓存管理与调试 | Zicbom、Zicboz、Zicbop（`cmo`）；Sdtrig、Sdext（`debug`） |
| 矩阵试点 | AME（Ztt）v0.6 子集：INT8/FP32 16×16 tile、类型化描述符、`mls`/`mss`/`mmulacc`、AME CSR；opt-in `ame` 与 `rvv-fp-ame`（ADR 0069/0071） |

### 运行时 Profile

Profile 是通过 `--profile` 选择的 ISA 组合，并绑定到 checkpoint 身份；默认值为 `base`。完整组合、扩展依赖与规范阶段见 [docs/ISA.md §5](docs/ISA.md#5-runtime-profiles)。

| Profile | 在 `base` 之上的组合 |
|---|---|
| `base` | 冻结基线（RV64IMAFDC + Zba/Zbb/Zbs + Zicsr/Zifencei，M/S/U，Sv39/Sv48/Sv57，PMP） |
| `sstc` | Sstc、Zicntr、Zihpm |
| `svadu` | `sstc` + Svadu |
| `aia` | `svadu` + Smaia、Ssaia |
| `hypervisor` | `svadu` + H |
| `hypervisor-aia` | `hypervisor` + Smaia、Ssaia |
| `rvv` | `svadu` + Zve64x |
| `rvv-fp` | `rvv` + V |
| `ame` | `base` + AME（Ztt）v0.6 试点子集 |
| `rvv-fp-ame` | `rvv-fp` + AME（Ztt）v0.6 试点子集 |
| `crypto` | 标量密码学扩展组 |
| `unpriv` | Zbc、Zicond、Zihintpause、Zihintntl、Zimop、Zacas |
| `sv` | Svpbmt、Svinval、Svade、Svvptc |
| `cmo` | Zicbom、Zicboz、Zicbop |
| `debug` | Sdtrig、Sdext |

## 平台、设备与可观测性

- **板级平台：** `virt`、`virt-256m`、`virt-1g`、`virt-full`、`virt-aia`（及 `-1g`、`-pcie`、`-pcie-1g`、`-pcie-iommu`）、`virt-hypervisor-aia`（及 `-1g`、`-geilen7`、`-geilen7-1g`）、`virt-accel`、`virt-simt`、`virt-simt-1g` 与 `bare`。
- **设备：** ACLINT、PLIC、IMSIC/APLIC、UART8250、RTC、fw_cfg、virtio-mmio、virtio-blk、PCIe ECAM/主桥（MSI/MSI-X）、RISC-V IOMMU，以及 NPU/SIMT 加速器域。
- **可观测性：** 确定性时序模型（流水线、缓存、TLB/页表遍历、队列/ROB）、类型化事件日志、RVFI 风格 trace 导出、可过滤 `--dump` IR/dialect 日志、checkpoint 恢复与 GDB RSP 叶子接口。
- **接口：** 仅长选项的类型化 CLI、扁平 `key=value` 配置、`--print-config`、只读 `simir doctor`、`--accel-list`，以及 `--accuracy`/`--speed` 双轴加速。详见 [docs/dev/cli-config-testing.md §1](docs/dev/cli-config-testing.md#1-frontend-and-configuration-architecture) 与 [docs/dev/board-machine.md](docs/dev/board-machine.md)。

## 完整验证集、Oracle 与质量门禁

| 领域 | 证据 |
|---|---|
| Rust 测试集 | 823 个测试（748 unit、74 integration、1 doctest；21 个 opt-in ignored） |
| Linux 工作负载 | 17 个 manifest 工作负载（ext4 rootfs、确定性 initramfs、KVM/SMP、全配置 Debian trixie rootfs）：markers、checksums、steps、traps 与 checkpoint 字节与冻结的 QEMU 11.2.0 oracle 一致 |
| Zephyr RTOS | v4.4.3 `hello`、`shell` 与双核 `smp-pi` 镜像：摘要、steps/traps/pc 与 QEMU 11.2.0 marker 对齐 |
| AME/RVV 模型客户机 | Opt-in `rvv-fp-ame` 真实 Linux 客户机：YOLOv8n 64×64（16,553 次 AME FP32 `mmulacc` tile、100,288 次 RVV 操作）与 4 层 BERT128（4,416 次 AME tile、440,384 次 RVV 操作）；均与原生 IREE 3.14 host golden 对齐（max_abs 1.43e-4 与 5.36e-7） |
| Oracle 对齐 | QEMU 11.2.0 冻结 oracle：IMSIC DTB 与源码 delta 探针；AIA/GEILEN、Sdtrig、PCIe、IOMMU 等 hermetic 客户机与 QEMU 11.2.0 对齐 |
| Sail/Spike 与 RVVTS | Sail 2026-12-28-63268e3 默认参考与 Spike 1.1.1-dev 兜底：150 项上游差分（149 match、1 项已分类 `sail_vs_spike` 偏差）；RVVTS VLEN=128 子集 10/10 与 simIR、Sail、Spike 一致 |
| 随机与形式化 | 种子随机差分 vs QEMU 16/16；有界操作数/shamt 形式化网格 1,668 例 |
| 知识库 | 154 题索引检索 100%；hybrid 改写基准 19/19（lexical 基线 74%） |
| 仓库门禁 | `scripts/check.sh` 串联格式化、clippy、文档门禁与自测、单元/集成测试、知识库 ingest/eval，以及可选环境门控的 DV/QEMU/MSRV 门禁；固定资产与证据规则见 [docs/dev/cli-config-testing.md §6–§7](docs/dev/cli-config-testing.md#6-pinned-upstream-assets-and-references) |

## 加速与性能指标

以下数据都是同一主机上 3 次重复的受控测量，属于同机验证指标而非跨主机绝对性能声明。兼容配置下客户机 steps、traps 与 checksums 保持一致。

| 场景 | 配置 | 实测效果 |
|---|---|---|
| 计算型裸机客户机（2M dispatches） | `--accuracy timing --speed semantic` 对比 `reference+timing` | `spin`、`mem_loop`、`working_set`、`wfi_idle` 提速 1.22×–1.38× |
| 空闲较多客户机 | `--accuracy state --speed relaxed` | `wfi_idle` 快进最高 25.4×（0.936 s → 0.037 s）；非空闲客户机 1.25×–1.31× |
| 真实 Linux 启动（16 个默认工作负载，4 配置 × 3 次） | `reference+timing`、`semantic+timing`、`native+state` | 13 个非 SMP 负载上 `native+state` 最快（1.031×–1.088× reference；`base` 33.735 s → 31.182 s，`kvm-guest` 33.493 s → 31.996 s）；SMP 负载仍以 reference 最快；steps/traps/checksums 一致 |
| 选项一致性 | 168 次 `run` + 252 次 `timing` + 210 次 `boot` | 配置一致性 100%，客户机计数器零漂移 |
| 时序模型敏感度 | `--branch-resolve id`、`--l1-latency 2` | 分支密集的 `spin` 建模周期降低 25.0% 或翻倍 |
| Host AVX2+FMA AME FP32 tile kernel | 10 万裸机 tile，标量对比 semantic `hostsimd` | 25.45 s → 0.180 s（约 141×）；tile 值与 flags 的标量/主机一致性在固定测试中校验 |
| 真实 Linux 模型客户机（`rvv-fp-ame`） | AME 前标量客户机对比 AME+RVV 客户机 | YOLOv8n 64×64：871M → 240M steps（减少 3.63×）、148.53 s → 70.66 s（2.10× 加速）、相对 IREE golden max_abs 1.43e-4；BERT128：163.0M steps、36.96 s、max_abs 5.36e-7 |

完整基线、启动维度、选项矩阵与选型建议见 [docs/performance/](docs/performance/README.md)。

## 快速开始

```text
source scripts/env.sh          # 仅做工具发现（cargo、clang、lld、qemu）
scripts/setup-toolchain.sh     # 校验工具/资产并生成 .stage/workload-env.sh
scripts/build.sh --release     # -> target/release/simir
scripts/test.sh                # Rust 单元测试与 hermetic 集成测试
scripts/check.sh               # fmt、clippy、文档门禁、测试、知识库 ingest/eval
scripts/kb.sh ingest           # 重建代码与文档索引
scripts/kb.sh query "how does trap entry update mstatus" --limit 5
target/release/simir --help
target/release/simir mcp --profile user --workspace .            # 本地 stdio MCP：受限工具/资源
target/release/simir mcp --profile developer --workspace .       # 额外原始 trace 查询与 GDB 动作
target/release/simir mcp --profile maintainer --workspace .      # 额外仓库内 design/lowering/oracle 工具
```

MCP 是 Agent/用户的主要界面：支持 `initialize`、`tools/list`、`tools/call`、
`resources/list|templates|read`、`prompts/list|get`，以及有界分页/游标/错误、离线会话产物与
单 hart ELF 实时控制（pause/resume/step/checkpoint/restore/dump）。`maintainer` 是本地开源角色
profile（非付费权益）；商业价值留在可选托管服务，并受显式同意与审计门控。

GitHub Releases 提供静态链接的 x86_64 Linux `simir` 可执行文件（musl）、`SHA256SUMS`、CycloneDX SBOM，以及包含完整受控源码树与 `Cargo.lock` 的源码包。workspace 不依赖任何第三方 crate，源码包可在 Rust 1.88 或更高版本（edition 2024）下离线构建。

## 详细文档

详细文档均为英文，入口见 [docs/README.md](docs/README.md)。

- [docs/ISA.md](docs/ISA.md) — ISA 契约、profile、规范阶段、覆盖矩阵与已知限制。
- [docs/performance/](docs/performance/README.md) — 性能指南、基线、启动维度、选项矩阵、参考行与选型指南。
- [docs/dev/README.md](docs/dev/README.md) — 架构、数据/控制流、特性映射、IR 与方言、设备扩展边界与二次开发指南。
- [docs/dev/cli-config-testing.md](docs/dev/cli-config-testing.md) — CLI/配置规则、测试框架、证据规则与固定上游资产。
- [docs/ISSUES.md](docs/ISSUES.md) — 覆盖范围与 issue 登记；[docs/BASELINES.md](docs/BASELINES.md) — 基线定义；[docs/adr/](docs/adr/README.md) — 决策记录；[docs/DOCS.md](docs/DOCS.md) — 文档规范；[docs/GLOSSARY.md](docs/GLOSSARY.md) — 术语表；[TODO.md](TODO.md) — issue 级执行计划。

## 目录结构

- `src/rust` — workspace crate：`isa`、`ir`、`hart`、`fabric`、`devices`、`timing`、`machine`、`accel`、`platform-ir`、`devir`、`dialect`、`vhost`、`cosim-proto`、`simt`、`hostsimd`、`ffi` 与 `simctl`（二进制 `simir`）。
- `tests/linux/workloads/` 与 `tests/linux/workloads.manifest` — freestanding Linux 工作负载、启动框架、KVM host init 与 manifest 条目。
- `docs/` — 参考文档、开发者指南、性能数据与 ADR；`tools/` — 知识库、DV 探针、性能、标定、DSE 与 GEM5 工具。

## 许可证

[Apache License 2.0](LICENSE)：允许商用、修改与闭源分发，不附加额外条款；署名与 NOTICE 要求见 [NOTICE](NOTICE)，商标使用见 [TRADEMARK.md](TRADEMARK.md)。
