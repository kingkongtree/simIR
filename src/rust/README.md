# sim skeleton

> **Historical W1 notes** (decode/CFG course work). Current build and code walkthrough:
> [../../docs/beta/MAINTAINER-GUIDE.md](../../docs/beta/MAINTAINER-GUIDE.md); user workflows:
> [../../docs/beta/USER-GUIDE.md](../../docs/beta/USER-GUIDE.md). Verified build (2026-12-16):
> from this directory `CARGO_TARGET_DIR="$WS/.m4-ws2/target" cargo build --release -p sim-ctl`
> after `source ../../scripts/env.sh`; do not use the stale `src/rust/target/release/simctl`.

## 快速开始

```bash
source scripts/env.sh
./scripts/install-env.sh
./scripts/bootstrap.sh
src/rust/target/debug/simctl decode temps/rv64gc-cross.bin --base 0x80200000
src/rust/target/debug/simctl decode temps/rv64gc-cross.bin --base 0x80200000 --blocks
src/rust/target/debug/simctl decode temps/rv64gc-cross.bin --base 0x80200000 --text
src/rust/target/debug/simctl decode temps/rv64gc-cross.bin --base 0x80200000 --blocks --diagnostics
src/rust/target/debug/simctl decode temps/rv64gc-cross.bin --base 0x80200000 --limit 32
CODE_BYTES=32 ./scripts/golden-decode.sh temps/rv64gc-cross.bin 0x80200000
./scripts/check-w1.sh    # build + golden + limit + W1.5 全量验收
./scripts/manual-w15.sh  # 手动测试：blocks/text/stats/dot + stats/CFG 渲染
```

## Git 与 lab patch

`src/rust/` 是独立 git 仓库（`target/` 已忽略）。F1 的 feature tags：

```text
f1.1-decode       decode CLI + golden
f1.2-limit        decode --limit
f1.3-block        Block/Exit IR（90%）
f1.4-stats        --stats / --dot（10%）
f1.5-viz          stats 可视化（Rust 侧收尾）
```

历史周 tags（别名，保留可追溯）：`w15-prework`、`w15-phase2-90`、
`w15-10-tests`、`w15-10`、`w15`。

代码走读 patch：

```bash
cd src/rust
git diff w15-prework w15-phase2-90 --stat
git diff w15-prework w15-phase2-90
# 或看已生成的 patch
less patches/w15-phase2-90.patch
```

10% 的 A+B UT 已在 **main**（不需要新 branch），且已实现：

```bash
cargo test --workspace                 # 20 + 2 passed，无 ignored
less patches/w15-10.patch              # 10% 实现 patch（4 files, +118/-50）
```

重新生成：

```bash
./scripts/make-patch.sh w15-prework w15-phase2-90
git diff 82e8886 w15-10 -- sim-core sim-ctl > patches/w15-10.patch
```

注意：patch 只含 `src/rust/` 源码；`scripts/`、`learn/`、`docs/` 在仓库外。

## 当前范围

- W1：raw binary -> LLVM MC decode -> JSON（pc/raw/len/mnemonic/operands）
- W1 Phase 2：`--limit N`（字节语义；0=全文件）
- W1.5：basic block IR（Block/Exit/fallthrough）+ 文本 simIR
  - `--blocks` 输出 `{ir_version, blocks:[{id,pc,end_pc,ops,exit,fallthrough}]}`
  - `--diagnostics` 把 CFG 诊断 JSON 打到 stderr
  - `--stats` 输出 block/exit 统计（stderr）
  - `--dot` 输出 Graphviz CFG（stdout）
- 不做：解释器、ELF loader、MLIR C++、SystemC

## 构建来源

`simctl` 在运行时定位仓库根（可执行文件祖先 -> cwd 祖先 -> 编译期路径），
可用 `SIM_ROOT` / `SIM_OBJCOPY` / `SIM_LLVM_OBJDUMP` 覆盖。
如果 `src/rust/target` 是从别的工作区复制来的，先：

```bash
cd src/rust && cargo clean -p sim-core -p sim-ctl && cargo build -p sim-ctl
```

## decode feature flags

默认 `--mattr=+m,+a,+c,+f,+d,+zicsr,+zifencei`；
V/Zicond/vendor 扩展用 `--mattr` 追加。漏掉 mattr 会把 M/A/F/D 指令显示为 missing。

## 设计边界

- LLVM MC 是 decode 引擎；GNU objcopy 只负责 raw -> ELF 容器。
- QEMU/GNU objdump 只做 golden oracle。
- simIR 先用 Rust 类型 + 文本 JSON，D2 再决定是否 C++ MLIR dialect。

## 布局

```text
src/rust/
  sim-core/   decode / ir / 后续 functional
  sim-ctl/    CLI（simctl）
```

## 下一步

W2：ELF loader + 最小解释器 + QEMU 逐指令对拍。
## exec 拆分

- exec.rs：RunOpts/RunResult/ELF run loop/base dispatch
- exec_ext.rs：M/A/FP 扩展执行
- timing.rs：linear/wide/latch 模型
- sim-ffi：C++/Rust FFI 微基准

后续新增扩展优先放 exec_ext.rs，不再把 match 堆回 exec_one。

## exec 分层（v2）

- exec.rs：RunOpts/RunResult/run loop/dispatch（318 行）
- exec_isa.rs：IsaProfile + ExecExtension trait
- exec_base.rs：base ISA（199 行）
- exec_csr.rs：CSR（80 行）
- exec_ext.rs：M/A/FP（246 行）

exec_one 不再手写 A/FP/M/CSR 分支链，改为扩展表 dispatch。

## ISA 抽象

- Arch：RiscV64 / Arm64
- Profile：Rva20 / Rva22 / Rva23 / Custom
- Extension：Rv64I/M/A/F/D/C/Zicsr/Zifencei/B/V/H/Zk
- Vendor(String)：后续 XuanTie/TT 等 vendor ext
- NonIsa(String)：debug/trace/IOMMU 等非 ISA 能力
- CSR name/index 定义在 exec_csr.rs，不再散落在 exec.rs

exec_one 只按 IsaProfile 选择已启用 ExecExtension，不写 arch 分支。
Arm64 需要另外实现 Arm64ExecExtension/解码层，不复用 RISC-V Insn。

## exec base 细分

exec_base 已拆为 exec_alu / exec_branch / exec_mem / exec_control；
exec_external 提供 Vendor/NonIsa 的真实执行 hook。

## exec 目录

src/exec/
  mod.rs        dispatch/run
  isa.rs        Arch/Profile/Extension 抽象
  riscv/
    alu.rs
    branch.rs
    mem.rs
    control.rs
    csr.rs
    ext.rs      M/A/FP
    external.rs Vendor/NonIsa hook

后续 arm64/ 与 riscv/ 平级，不再把 ISA 实现散在 sim-core 根目录。
