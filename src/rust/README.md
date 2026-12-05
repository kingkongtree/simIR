# sim skeleton

## 快速开始

```bash
source scripts/env.sh
./scripts/install-env.sh
./scripts/bootstrap.sh
sim/target/debug/simctl decode temps/rv64gc-cross.bin --base 0x80200000
sim/target/debug/simctl decode temps/rv64gc-cross.bin --base 0x80200000 --blocks
sim/target/debug/simctl decode temps/rv64gc-cross.bin --base 0x80200000 --text
sim/target/debug/simctl decode temps/rv64gc-cross.bin --base 0x80200000 --blocks --diagnostics
sim/target/debug/simctl decode temps/rv64gc-cross.bin --base 0x80200000 --limit 32
CODE_BYTES=32 ./scripts/golden-decode.sh temps/rv64gc-cross.bin 0x80200000
./scripts/check-w1.sh    # build + golden + limit + W1.5 全量验收
```

## Git 与 lab patch

`sim/` 是独立 git 仓库（`target/` 已忽略）。W1.5 的基线/90% 提交：

```text
w15-prework       W1.5 pre-work baseline
w15-phase2-90     W1.5 Phase 2 90% (BlockId/end_pc/ir_version/diagnostics)
w15-10-tests      W1.5 10% A+B #[test] scaffold (7 ignored UT)
```

代码走读 patch：

```bash
cd sim
git diff w15-prework w15-phase2-90 --stat
git diff w15-prework w15-phase2-90
# 或看已生成的 patch
less patches/w15-phase2-90.patch
```

10% 测试脚手架：

```bash
git checkout w15-10-scaffold
cargo test -p sim-core -- --ignored   # 7 个 ignored UT（实现前会失败）
git apply --check patches/w15-10-tests.patch
```

重新生成：

```bash
./scripts/make-patch.sh w15-prework w15-phase2-90
git diff w15-phase2-90 w15-10-tests > patches/w15-10-tests.patch
```

注意：patch 只含 `sim/` 源码；`scripts/`、`learn/`、`docs/` 在仓库外。

## 当前范围

- W1：raw binary -> LLVM MC decode -> JSON（pc/raw/len/mnemonic/operands）
- W1 Phase 2：`--limit N`（字节语义；0=全文件）
- W1.5：basic block IR（Block/Exit/fallthrough）+ 文本 simIR
  - `--blocks` 输出 `{ir_version, blocks:[{id,pc,end_pc,ops,exit,fallthrough}]}`
  - `--diagnostics` 把 CFG 诊断 JSON 打到 stderr
- 不做：解释器、ELF loader、MLIR C++、SystemC

## 构建来源

`simctl` 在运行时定位仓库根（可执行文件祖先 -> cwd 祖先 -> 编译期路径），
可用 `SIM_ROOT` / `SIM_OBJCOPY` / `SIM_LLVM_OBJDUMP` 覆盖。
如果 `sim/target` 是从别的工作区复制来的，先：

```bash
cd sim && cargo clean -p sim-core -p sim-ctl && cargo build -p sim-ctl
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
sim/
  sim-core/   decode / ir / 后续 functional
  sim-ctl/    CLI（simctl）
```

## 下一步

W2：ELF loader + 最小解释器 + QEMU 逐指令对拍。