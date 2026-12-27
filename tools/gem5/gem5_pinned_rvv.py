# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Pinned GEM5 SE RVV reference configuration for TIM-05 (RiscvO3CPU + VLEN=128).

Pinned for gem5 v26.0.0.0 (RISC-V SE, classic caches, out-of-order CPU, vector ISA):
  - core: RiscvO3CPU with RiscvISA profile RVA23S64, VLEN=128, ELEN=64
  - clock: 1 GHz
  - caches: private L1I 32 KiB / L1D 32 KiB (8-way, 64 B lines), private L2 256 KiB
    (4-way), gem5 classic cache defaults
  - memory: single-channel DDR3-1600, 2 GiB
  - execution bound: simulator.schedule_max_insts(N)

This is a separate provenance identity from `gem5_pinned.py` (timing-simple) and
`gem5_pinned_o3.py` (scalar O3). GEM5 vector execution is a measured reference model,
not a cycle oracle; the harness hashes this file into the provenance record.
"""

import argparse
import os

from m5.objects import RiscvISA, RiscvO3CPU

from gem5.components.boards.simple_board import SimpleBoard
from gem5.components.cachehierarchies.classic.private_l1_private_l2_cache_hierarchy import (
    PrivateL1PrivateL2CacheHierarchy,
)
from gem5.components.memory.single_channel import SingleChannelDDR3_1600
from gem5.components.processors.base_cpu_core import BaseCPUCore
from gem5.components.processors.base_cpu_processor import BaseCPUProcessor
from gem5.isas import ISA
from gem5.resources.resource import BinaryResource
from gem5.simulate.simulator import Simulator

PINNED = {
    "gem5_schema": "simir-gem5-pinned-config-v1",
    "cpu": "RiscvO3CPU",
    "isa_profile": "RVA23S64",
    "vlen": 128,
    "elen": 64,
    "clock": "1GHz",
    "l1i": "32KiB,8-way",
    "l1d": "32KiB,8-way",
    "l2": "256KiB,4-way",
    "memory": "SingleChannelDDR3_1600,2GiB",
}


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--elf", required=True)
    parser.add_argument("--max-insts", type=int, required=True)
    parser.add_argument("--stats", required=True)
    parser.add_argument("--outdir", required=True)
    args = parser.parse_args()

    cache_hierarchy = PrivateL1PrivateL2CacheHierarchy(
        l1d_size="32KiB", l1i_size="32KiB", l2_size="256KiB"
    )
    memory = SingleChannelDDR3_1600(size="2GiB")
    core = RiscvO3CPU(
        cpu_id=0,
        isa=[RiscvISA(riscv_profile="RVA23S64", vlen=128, elen=64)],
    )
    processor = BaseCPUProcessor(
        cores=[BaseCPUCore(core=core, isa=ISA.RISCV)],
        clk_freq=PINNED["clock"],
    )
    board = SimpleBoard(
        clk_freq=PINNED["clock"],
        processor=processor,
        memory=memory,
        cache_hierarchy=cache_hierarchy,
    )
    board.set_se_binary_workload(BinaryResource(local_path=args.elf))
    os.makedirs(args.outdir, exist_ok=True)
    simulator = Simulator(board=board, outdir=args.outdir)
    simulator.add_text_stats_output(args.stats)
    simulator.schedule_max_insts(args.max_insts)
    print(f"[gem5-pinned-rvv] {PINNED} elf={args.elf} max_insts={args.max_insts}")
    simulator.run()
    return 0


if __name__ in ("__main__", "__m5_main__"):
    main()
