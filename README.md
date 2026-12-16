# simIR

> **当前状态（2026-12-16）：closed technical beta 准备中 — 不是 release/tag。**
> 当前测试范围、beta 就绪度与 P0 清单见 [docs/beta/README.md](docs/beta/README.md)；
> 端用户指南 [docs/beta/USER-GUIDE.md](docs/beta/USER-GUIDE.md)、维护者构建/代码走读
> [docs/beta/MAINTAINER-GUIDE.md](docs/beta/MAINTAINER-GUIDE.md)、重构计划
> [docs/beta/REFACTOR-PLAN.md](docs/beta/REFACTOR-PLAN.md)。当前范围：RV64 QEMU-virt；
> Linux SMP / U-mode / H8 / D1 root ECAM / checkpoint v8（P1）；RV32、H、F14/F18-A、
> virtio-pci、checkpoint P2 等未覆盖。M-3/M-4 frozen 记录保持历史、未 re-pin。
> 已知问题与规避：[docs/beta/KNOWN-ISSUES.md](docs/beta/KNOWN-ISSUES.md)。
> Beta 分发模式：**external kit**（[docs/beta/BETA-KIT.md](docs/beta/BETA-KIT.md)）；`scripts/build-simctl.sh`、`scripts/run_tests.py fast|smoke|full`、`scripts/make-beta-kit.sh`、`scripts/quickstart.sh`；T12/B3/B4 法律审查未关闭，外发前需填 contact 并获 Lead/T12 签核。
> Pinned beta artifact（P0 CLI）：`.m4-ws2/artifacts/ws2-p0-beta-18cb2853`，sha256 `18cb2853…`，artifact_id `1238a2648bf66e5e`；旧 A/B `ws2-g5-v8-*` 为 pre-beta artifact（`cli_beta` 预期 fail）。
> **Closed beta kickoff APPROVED 2026-12-16（owner）**；contact：`kingkongtree@icloud.com`；中文文档：[docs/beta/zh-CN/README.md](docs/beta/zh-CN/README.md)。GitHub remote（SHA-256 镜像）转换说明见 [docs/beta/SHA256-MIRROR.md](docs/beta/SHA256-MIRROR.md)。
>
> **历史内容（F1/F2 课程阶段）：** 下面 README 主体与 `learn/` 是早期课程/阶段记录，
> 不代表当前 beta 状态；当前状态以上面 beta 文档与 `docs/features/` 为准。

旧 FVP Workbench 在 `../fvp/`；nightly 资产在 `assets/nightly/`；
课程按 feature 组织：`learn/features/INDEX.md`。

## 顶层布局

```text
src/rust/        Rust workspace（sim-core / sim-ctl）
src/py/          Python 工具（stats/CFG/RAG）
src/web/         stats 静态/动态 HTML 模板
scripts/         lab bash 胶水
learn/           feature / lab / review / metrics / RAG
learn/features/  F1/F2 索引 + manifest
temps/           工具链 + scratch
logs/            当前 sim 日志
docs/adr/        ADR 0001–0007
patches/         F1.3/F1.4 patch + feature 映射
assets/nightly/  从 ../fvp 导入的 nightly 资产 + manifest
../fvp/          归档的 FVP Workbench
vendor/          xpack-riscv 符号链接
```

## 快速开始

```bash
source scripts/env.sh
./scripts/bootstrap.sh
./scripts/check-f1.sh
./scripts/manual-f1.sh
```

- F1 验收：`./scripts/check-f1.sh`
- 手动 + 可视化：`./scripts/manual-f1.sh`
  - `temps/manual-w15/stats.html` / `stats-static.html`
  - `temps/manual-w15/cfg.html`
- F2 核心：`./scripts/check-f2.sh`
- RAG：`./scripts/rag-ingest.sh`

## Git（仅本地）

本项目只有**本地 Git 仓库**（根在 `projects/simir`），不配置 remote、不 push。
只有 `main` 分支；历史已重写到 `src/rust/` 前缀。

feature tags：`f2`、`f1.1-decode`、`f1.2-limit`、`f1.3-block`、`f1.4-stats`、`f1.5-viz`；  
历史 tags：`w15-prework`、`w15-phase2-90`、`w15-10-tests`、`w15-10`、`w15`；
monorepo tag：`monorepo-v1`。

```bash
git log --oneline --decorate
```

## 仓库内容

- 跟踪：`src/rust`、`src/py`、`src/web`、`scripts`、`learn`、`docs/adr`、`patches`
- 排除：`assets/`、`temps/`、`logs/`、`src/rust/target/`
- Nightly 是 workspace 顶层独立目录，不属于本仓库。

## Nightly 资产

- `assets/nightly/targets/`：QEMU Image/ramdisk、RISC-V ELF、C910/C925 rootfs、FIT
- `assets/nightly/golden/`：RDN2 sealed/release
- `assets/nightly/simulators/`：QEMU 二进制
- `assets/nightly/reports/`：nightly report / acceptance
- 清单：`assets/nightly/manifest.json`

## 下一课

F1 已完成；F2 已进入 phase2-90；剩余 ir split/timing/QEMU cosim：M2 Q&A → Decoder trait + ir 拆分 +
Exit/DomainEvent → Top v0 + ELF + RV64I interpreter 已落地核心。见 `learn/features/F2-core.md`。

## License / 许可证

simIR 采用 Apache License 2.0 授权，版权为 Copyright 2026 simIR contributors。

- 许可证全文：[LICENSE](LICENSE)
- 项目声明：[NOTICE](NOTICE)
- 发布范围与第三方声明（D-LIC-3=1+2+3）：
  - [docs/agent/RELEASE-ARTIFACT-SCOPE.md](docs/agent/RELEASE-ARTIFACT-SCOPE.md) — simIR、Option C guest、golden Linux/OpenSBI/QEMU 的 notice/source-offer 清单
  - [docs/agent/optionc-notices/THIRD-PARTY-NOTICES.md](docs/agent/optionc-notices/THIRD-PARTY-NOTICES.md)
  - [docs/agent/optionc-notices/RUST-DEPENDENCIES.md](docs/agent/optionc-notices/RUST-DEPENDENCIES.md)
  - [docs/agent/optionc-notices/HOST-RUNTIME-INVENTORY.md](docs/agent/optionc-notices/HOST-RUNTIME-INVENTORY.md) — simctl/QEMU 动态宿主库（当前不随包分发）
- golden Linux Image 与 QEMU 为 GPLv2，分发时需按 RELEASE-ARTIFACT-SCOPE 提供对应源码/源码要约；OpenSBI 为 BSD-2-Clause（保留版权/许可声明）；详见上述清单。
- 发布负责人（release owner）：Lead；如后续成立法律实体，版权声明可由 Lead 更新。

当前尚未发布 release/tag；本节仅说明许可证与声明文件位置，不构成发布声明。
