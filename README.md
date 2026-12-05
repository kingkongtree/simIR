# simIR

当前项目：RISC-V simIR 学习/仿真器（W1/W1.5 已完成）。
旧 FVP Workbench（nightly/board/UEFI 过程）已归档到同级的 `../fvp/`，
nightly 的 target/bin/img/golden 资产已导入 `assets/nightly/`。
课程按 feature 组织：`learn/features/INDEX.md`。

## 顶层布局

```text
src/rust/        Rust workspace（sim-core / sim-ctl，独立 git 仓库）
src/py/          Python 工具（decode stats/CFG 渲染、RAG）
src/web/         HTML 模板（静态/动态 stats）
scripts/         当前 lab 的 bash 胶水（bootstrap/check/manual/rag）
learn/           课程、feature、lab、review、metrics、RAG
learn/features/  F1/F2 feature 索引 + manifest
temps/           工具链与 scratch（与源码分开）
logs/            当前 sim 日志（decode-mismatch）
docs/adr/        当前 ADR（0001–0007）
patches/         F1.3/F1.4 patch + feature 映射
assets/nightly/  从 ../fvp 导入的 nightly 资产 + manifest
../fvp/          归档的 FVP Workbench（旧 nightly 过程/结果）
vendor/          xpack-riscv 工具链（指向 ../fvp 的符号链接）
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
  - `temps/manual-w15/stats.html`（动态）
  - `temps/manual-w15/stats-static.html`（静态）
  - `temps/manual-w15/cfg.html`
- RAG：`./scripts/rag-ingest.sh`

## Git

Rust 主项目在 `src/rust/`，只有 `main` 分支：

```bash
cd src/rust
git log --oneline --decorate
```

feature tags：`f1.1-decode`、`f1.2-limit`、`f1.3-block`、`f1.4-stats`、`f1.5-viz`；  
周时间 tags 保留作历史：`w15-prework`、`w15-phase2-90`、`w15-10-tests`、`w15-10`、`w15`。

## Nightly 资产

- `assets/nightly/targets/`：QEMU virt Image/ramdisk、RISC-V ELF、C910/C925 rootfs、FIT
- `assets/nightly/golden/`：RDN2 sealed/release 镜像与 SHA256
- `assets/nightly/simulators/`：QEMU upstream/xuantie/aarch64 二进制
- `assets/nightly/reports/`：nightly report / acceptance / index
- 清单：`assets/nightly/manifest.json`（size + sha256）

## GitHub

本仓库覆盖 simIR 全部源码与课程资产：

- `src/rust/`、`src/py/`、`src/web/`
- `scripts/`、`learn/`、`docs/adr/`、`patches/`

不进入仓库：`assets/`（nightly 大资产）、`temps/`、`logs/`、
`src/rust/target/`。Nightly 是 workspace 顶层独立目录，不属于本仓库。

CI：`.github/workflows/ci.yml` 覆盖 rust（cargo test）、python
（py_compile）、web（模板 sanity）、shell（bash -n）。

添加远端（示例）：

```bash
git remote add origin git@github.com:<you>/simir.git
git push -u origin main --tags
```

## 下一课

F1 已完成；下一 feature F2（W2）：M2 Phase 1 Q&A → Decoder trait + ir 拆分 +
Exit/DomainEvent → Top v0 + ELF + RV64I interpreter。
见 `learn/features/F2-core.md`。
