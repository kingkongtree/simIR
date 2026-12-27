// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed instruction-level CFG lifting.
//!
//! `Cfg::from_region` lifts a contiguous decoded instruction region (increasing PC, any
//! instruction length) into basic blocks. Blocks end at control-transfer terminators and at
//! static branch/jump targets; edges carry typed kinds (taken, not-taken, fallthrough,
//! indirect, return, trap). Static targets outside the lifted region are kept as addresses
//! with no block here; callers can look them up with `block_id_at`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use isa::{Imm, Instruction};

use crate::effects::{self, Control, Effects};

/// Index of a basic block in a `Cfg`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId(pub usize);

impl BlockId {
    pub const fn index(self) -> usize {
        self.0
    }
}

/// Why a basic block transfers control to its successor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeKind {
    /// Sequential fallthrough at the end of a non-branching block (or wfi).
    Fallthrough,
    /// Conditional branch taken edge, or the direct target of jal.
    Taken,
    /// Conditional branch not-taken edge.
    NotTaken,
    /// Target computed from a register (jalr); no static target.
    Indirect,
    /// Trap handler target from mret/ecall/ebreak; not statically known.
    Trap,
    /// Return from trap (mret/sret) to mepc/sepc; target not statically known.
    Return,
}

impl EdgeKind {
    pub const fn name(self) -> &'static str {
        match self {
            EdgeKind::Fallthrough => "fallthrough",
            EdgeKind::Taken => "taken",
            EdgeKind::NotTaken => "not-taken",
            EdgeKind::Indirect => "indirect",
            EdgeKind::Trap => "trap",
            EdgeKind::Return => "return",
        }
    }
}

/// One CFG edge. `target` is `None` for dynamic targets (indirect/return/trap).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    pub kind: EdgeKind,
    pub target: Option<u64>,
}

/// A lifted instruction with its typed effects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrInst {
    pub pc: u64,
    pub instruction: Instruction,
    pub effects: Effects,
}

impl IrInst {
    pub fn lift(pc: u64, instruction: Instruction) -> Self {
        let effects = effects::effects(&instruction);
        Self {
            pc,
            instruction,
            effects,
        }
    }
}

/// Lift one decoded instruction into the typed IR (total over legal instructions).
pub fn lift(pc: u64, instruction: Instruction) -> IrInst {
    IrInst::lift(pc, instruction)
}

/// A single-entry basic block ending at a terminator or just before another block's leader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BasicBlock {
    pub id: BlockId,
    pub start_pc: u64,
    pub instructions: Vec<IrInst>,
    pub edges: Vec<Edge>,
}

impl BasicBlock {
    /// PC just after the last instruction in this block (using its raw length).
    pub fn end_pc(&self) -> u64 {
        self.instructions.last().map_or(self.start_pc, |last| {
            last.pc.wrapping_add(u64::from(last.instruction.raw.len))
        })
    }
}

/// A typed CFG for a decoded instruction region.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cfg {
    blocks: Vec<BasicBlock>,
}

/// Errors from CFG lifting. Malformed guest encodings are the ISA decoder's concern; these
/// errors are about the caller-supplied instruction region.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CfgError {
    Empty,
    NotContiguous { expected: u64, found: u64 },
}

impl fmt::Display for CfgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CfgError::Empty => write!(f, "cannot build a CFG from an empty instruction region"),
            CfgError::NotContiguous { expected, found } => write!(
                f,
                "instruction region is not contiguous: expected pc 0x{expected:x}, found 0x{found:x}"
            ),
        }
    }
}

impl std::error::Error for CfgError {}

impl Cfg {
    /// Lift a contiguous region of decoded instructions (ascending PC, no gaps) into a CFG.
    ///
    /// The first instruction is the entry block. Leaders are the entry, every instruction
    /// after a terminator, and every in-region static branch/jump target. Control transfer
    /// edges are derived only from the typed IR/instruction immediates: jalr/mret/traps are
    /// dynamic (no static target) because their targets depend on runtime state.
    pub fn from_region(instructions: &[(u64, Instruction)]) -> Result<Self, CfgError> {
        let Some((first_pc, _)) = instructions.first() else {
            return Err(CfgError::Empty);
        };
        for pair in instructions.windows(2) {
            let expected = pair[0].0.wrapping_add(u64::from(pair[0].1.raw.len));
            if pair[1].0 != expected {
                return Err(CfgError::NotContiguous {
                    expected,
                    found: pair[1].0,
                });
            }
        }

        let index: BTreeMap<u64, usize> = instructions
            .iter()
            .enumerate()
            .map(|(i, (pc, _))| (*pc, i))
            .collect();
        let mut leaders = BTreeSet::new();
        leaders.insert(*first_pc);
        for (i, (pc, ins)) in instructions.iter().enumerate() {
            let control = effects::effects(ins).control;
            if control.is_terminator() && i + 1 < instructions.len() {
                leaders.insert(instructions[i + 1].0);
            }
            let target = match control {
                Control::Branch => branch_target(*pc, ins),
                Control::Jump => jump_target(*pc, ins),
                _ => None,
            };
            if let Some(target) = target
                && index.contains_key(&target)
            {
                leaders.insert(target);
            }
        }

        let mut blocks = Vec::new();
        let mut cursor = 0usize;
        while cursor < instructions.len() {
            let start_pc = instructions[cursor].0;
            let mut insts = Vec::new();
            loop {
                let (pc, ins) = &instructions[cursor];
                let control = effects::effects(ins).control;
                insts.push(lift(*pc, ins.clone()));
                let last = cursor + 1 == instructions.len();
                let next_is_leader = !last && leaders.contains(&instructions[cursor + 1].0);
                cursor += 1;
                if control.is_terminator() || last || next_is_leader {
                    break;
                }
            }
            let id = BlockId(blocks.len());
            blocks.push(finish_block(id, start_pc, insts));
        }
        Ok(Self { blocks })
    }

    pub fn blocks(&self) -> &[BasicBlock] {
        &self.blocks
    }

    pub fn entry(&self) -> Option<BlockId> {
        (!self.blocks.is_empty()).then_some(BlockId(0))
    }

    pub fn block_at(&self, pc: u64) -> Option<&BasicBlock> {
        self.blocks.iter().find(|block| block.start_pc == pc)
    }

    pub fn block_id_at(&self, pc: u64) -> Option<BlockId> {
        self.block_at(pc).map(|block| block.id)
    }

    /// Deterministic LLVM-IR-style text rendering (presentation only).
    pub fn render(&self) -> String {
        crate::render::render_cfg(self)
    }
}

fn finish_block(id: BlockId, start_pc: u64, instructions: Vec<IrInst>) -> BasicBlock {
    let mut edges = Vec::new();
    if let Some(last) = instructions.last() {
        let next_pc = last.pc.wrapping_add(u64::from(last.instruction.raw.len));
        match last.effects.control {
            Control::Branch => {
                if let Some(target) = branch_target(last.pc, &last.instruction) {
                    edges.push(Edge {
                        kind: EdgeKind::Taken,
                        target: Some(target),
                    });
                }
                edges.push(Edge {
                    kind: EdgeKind::NotTaken,
                    target: Some(next_pc),
                });
            }
            Control::Jump => {
                if let Some(target) = jump_target(last.pc, &last.instruction) {
                    edges.push(Edge {
                        kind: EdgeKind::Taken,
                        target: Some(target),
                    });
                }
            }
            Control::IndirectJump => edges.push(Edge {
                kind: EdgeKind::Indirect,
                target: None,
            }),
            Control::Return => edges.push(Edge {
                kind: EdgeKind::Return,
                target: None,
            }),
            Control::Trap => edges.push(Edge {
                kind: EdgeKind::Trap,
                target: None,
            }),
            Control::Wait | Control::None => edges.push(Edge {
                kind: EdgeKind::Fallthrough,
                target: Some(next_pc),
            }),
        }
    }
    BasicBlock {
        id,
        start_pc,
        instructions,
        edges,
    }
}

fn branch_target(pc: u64, ins: &Instruction) -> Option<u64> {
    let imm = ins.imm.and_then(Imm::as_i64)?;
    Some(pc.wrapping_add(imm as u64))
}

fn jump_target(pc: u64, ins: &Instruction) -> Option<u64> {
    let imm = ins.imm.and_then(Imm::as_i64)?;
    Some(pc.wrapping_add(imm as u64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use isa::{Imm, Op, RawInsn, Reg};

    fn reg(index: u8) -> Reg {
        Reg::new(index).unwrap()
    }

    fn ins(
        op: Op,
        rd: Option<Reg>,
        rs1: Option<Reg>,
        rs2: Option<Reg>,
        imm: Option<Imm>,
    ) -> Instruction {
        Instruction {
            raw: RawInsn::word(0),
            op,
            rd,
            rs1,
            rs2,
            rs3: None,
            imm,
            csr: None,
        }
    }

    fn addi(rd: u8, rs1: u8) -> Instruction {
        ins(
            Op::Addi,
            Some(reg(rd)),
            Some(reg(rs1)),
            None,
            Some(Imm::I(1)),
        )
    }

    #[test]
    fn cfg_splits_at_targets_and_terminators() {
        let program = vec![
            (0x1000, addi(2, 1)),
            (
                0x1004,
                ins(Op::Beq, None, Some(reg(1)), Some(reg(3)), Some(Imm::B(8))),
            ),
            (0x1008, addi(4, 1)),
            (0x100c, ins(Op::Jal, None, None, None, Some(Imm::J(-8)))),
            (0x1010, ins(Op::Ecall, None, None, None, None)),
        ];
        let cfg = Cfg::from_region(&program).unwrap();
        // 0x1004 is both a jump target (from 0x100c) and the fallthrough of 0x1000, so it
        // starts its own block.
        let starts: Vec<u64> = cfg.blocks().iter().map(|b| b.start_pc).collect();
        assert_eq!(starts, vec![0x1000, 0x1004, 0x1008, 0x100c, 0x1010]);
        assert_eq!(cfg.entry(), Some(BlockId(0)));

        let b0 = &cfg.blocks()[0];
        assert_eq!(
            b0.instructions.iter().map(|i| i.pc).collect::<Vec<_>>(),
            vec![0x1000]
        );
        assert_eq!(
            b0.edges,
            vec![Edge {
                kind: EdgeKind::Fallthrough,
                target: Some(0x1004)
            }]
        );
        assert_eq!(b0.end_pc(), 0x1004);

        let b1 = &cfg.blocks()[1];
        assert_eq!(
            b1.instructions.iter().map(|i| i.pc).collect::<Vec<_>>(),
            vec![0x1004]
        );
        assert_eq!(
            b1.edges,
            vec![
                Edge {
                    kind: EdgeKind::Taken,
                    target: Some(0x100c)
                },
                Edge {
                    kind: EdgeKind::NotTaken,
                    target: Some(0x1008)
                },
            ]
        );

        let b2 = &cfg.blocks()[2];
        assert_eq!(
            b2.edges,
            vec![Edge {
                kind: EdgeKind::Fallthrough,
                target: Some(0x100c)
            }]
        );
        let b3 = &cfg.blocks()[3];
        assert_eq!(
            b3.edges,
            vec![Edge {
                kind: EdgeKind::Taken,
                target: Some(0x1004)
            }]
        );
        let b4 = &cfg.blocks()[4];
        assert_eq!(
            b4.edges,
            vec![Edge {
                kind: EdgeKind::Trap,
                target: None
            }]
        );
        assert_eq!(cfg.block_id_at(0x100c), Some(BlockId(3)));
        assert_eq!(cfg.block_id_at(0x2000), None);
    }

    #[test]
    fn dynamic_control_edges_have_no_static_target() {
        let program = vec![
            (
                0x2000,
                ins(Op::Jalr, None, Some(reg(1)), None, Some(Imm::I(0))),
            ),
            (0x2004, ins(Op::Mret, None, None, None, None)),
            (0x2008, ins(Op::Wfi, None, None, None, None)),
            (0x200c, addi(2, 1)),
        ];
        let cfg = Cfg::from_region(&program).unwrap();
        assert_eq!(cfg.blocks().len(), 4);
        assert_eq!(
            cfg.blocks()[0].edges,
            vec![Edge {
                kind: EdgeKind::Indirect,
                target: None
            }]
        );
        assert_eq!(
            cfg.blocks()[1].edges,
            vec![Edge {
                kind: EdgeKind::Return,
                target: None
            }]
        );
        assert_eq!(
            cfg.blocks()[2].edges,
            vec![Edge {
                kind: EdgeKind::Fallthrough,
                target: Some(0x200c)
            }]
        );
        assert_eq!(
            cfg.blocks()[3].edges,
            vec![Edge {
                kind: EdgeKind::Fallthrough,
                target: Some(0x2010)
            }]
        );
    }

    #[test]
    fn static_targets_outside_region_are_kept_as_addresses() {
        let program = vec![(0x3000, ins(Op::Jal, None, None, None, Some(Imm::J(0x40))))];
        let cfg = Cfg::from_region(&program).unwrap();
        assert_eq!(
            cfg.blocks()[0].edges,
            vec![Edge {
                kind: EdgeKind::Taken,
                target: Some(0x3040)
            }]
        );
        assert_eq!(cfg.block_id_at(0x3040), None);
    }

    #[test]
    fn rejects_empty_and_noncontiguous_regions() {
        assert_eq!(Cfg::from_region(&[]), Err(CfgError::Empty));
        let program = vec![(0x1000, addi(2, 1)), (0x1008, addi(3, 1))];
        assert_eq!(
            Cfg::from_region(&program),
            Err(CfgError::NotContiguous {
                expected: 0x1004,
                found: 0x1008
            })
        );
    }

    #[test]
    fn render_is_pinned_and_deterministic() {
        let program = vec![
            (0x80000000, addi(2, 1)),
            (
                0x80000004,
                ins(Op::Beq, None, Some(reg(1)), Some(reg(3)), Some(Imm::B(8))),
            ),
            (0x80000008, addi(4, 1)),
            (
                0x8000000c,
                ins(Op::Jalr, Some(reg(1)), Some(reg(2)), None, Some(Imm::I(0))),
            ),
        ];
        let cfg = Cfg::from_region(&program).unwrap();
        let text = cfg.render();
        assert_eq!(text, cfg.render(), "rendering must be deterministic");
        let expected = concat!(
            "; simIR IR v1 (typed instruction-level IR; render only, never parsed)\n",
            "block @0x80000000:\n",
            "  0x80000000: addi sp, ra, 1  ; use=[x1] def=[x2]\n",
            "  0x80000004: beq ra, gp, 0x8  ; use=[x1,x3] control=branch\n",
            "  -> taken @0x8000000c\n",
            "  -> not-taken @0x80000008\n",
            "block @0x80000008:\n",
            "  0x80000008: addi tp, ra, 1  ; use=[x1] def=[x4]\n",
            "  -> fallthrough @0x8000000c\n",
            "block @0x8000000c:\n",
            "  0x8000000c: jalr ra, 0(sp)  ; use=[x2] def=[x1] control=indirect-jump\n",
            "  -> indirect *\n",
        );
        assert_eq!(text, expected);
    }

    #[test]
    fn lifts_compressed_region_with_variable_lengths() {
        use isa::decode_compressed;
        // c.addi a0, 1 (2B) ; addi a0, a0, 2 (4B) ; c.j -2 (2B)
        let c1 = decode_compressed(0x0505).unwrap();
        let addi = ins(
            Op::Addi,
            Some(reg(10)),
            Some(reg(10)),
            None,
            Some(Imm::I(2)),
        );
        let cj = decode_compressed(0xa001).unwrap(); // c.j -2 -> target 0x1006
        let region = vec![(0x1000u64, c1), (0x1002, addi.clone()), (0x1006, cj)];
        let cfg = Cfg::from_region(&region).expect("compressed region");
        assert_eq!(cfg.blocks().len(), 2);
        assert_eq!(cfg.blocks()[0].start_pc, 0x1000);
        assert_eq!(cfg.blocks()[0].end_pc(), 0x1006);
        assert_eq!(cfg.blocks()[0].instructions.len(), 2);
        assert_eq!(cfg.blocks()[1].start_pc, 0x1006);
        assert_eq!(
            cfg.blocks()[1].edges,
            vec![Edge {
                kind: EdgeKind::Taken,
                target: Some(0x1006)
            }]
        );
        // A region whose next start does not match the variable instruction length fails closed.
        let bad = vec![
            (0x1000u64, decode_compressed(0x0505).unwrap()),
            (0x1004, addi),
        ];
        assert_eq!(
            Cfg::from_region(&bad),
            Err(CfgError::NotContiguous {
                expected: 0x1002,
                found: 0x1004
            })
        );
    }

    #[test]
    fn sret_is_a_return_terminator_and_sfence_is_sequential() {
        let program = vec![
            (0x3000, ins(Op::Sret, None, None, None, None)),
            (
                0x3004,
                ins(Op::SfenceVma, None, Some(reg(1)), Some(reg(2)), None),
            ),
            (0x3008, addi(2, 1)),
        ];
        let cfg = Cfg::from_region(&program).unwrap();
        assert_eq!(cfg.blocks().len(), 2);
        assert_eq!(
            cfg.blocks()[0].edges,
            vec![Edge {
                kind: EdgeKind::Return,
                target: None
            }]
        );
        assert_eq!(cfg.blocks()[0].end_pc(), 0x3004);
        assert_eq!(
            cfg.blocks()[1].edges,
            vec![Edge {
                kind: EdgeKind::Fallthrough,
                target: Some(0x300c)
            }]
        );
        assert_eq!(cfg.blocks()[1].start_pc, 0x3004);
    }
}
