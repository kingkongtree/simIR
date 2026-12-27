// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! L2 semantic-equivalent IR/dialect fusion leaf.
//!
//! Observation events carry a typed `Effects` summary for each retired instruction. The
//! canonical path classifies that summary from the decoded instruction every time a commit
//! event is built. Under the L2 semantic tier the hart may keep this small direct-mapped
//! fusion cache: the fused record is keyed by the raw instruction encoding and returns the
//! exact same `Effects` value as [`crate::effects`]. It is derived host state only, never
//! serialized, and event order/schema/checkpoint bytes remain unchanged.

use isa::{Instruction, RawInsn};

use crate::Effects;

/// Number of direct-mapped fusion slots. A power of two keeps indexing a mask.
pub const FUSION_CACHE_SLOTS: usize = 256;

#[derive(Debug, Clone, Copy)]
struct FusedSlot {
    key: RawInsn,
    effects: Effects,
}

/// Derived cache fusing raw encoding -> IR effects for observed execution.
#[derive(Debug, Clone)]
pub struct EffectsFusionCache {
    slots: [Option<FusedSlot>; FUSION_CACHE_SLOTS],
}

impl Default for EffectsFusionCache {
    fn default() -> Self {
        Self::new()
    }
}

impl EffectsFusionCache {
    pub const fn new() -> Self {
        Self {
            slots: [None; FUSION_CACHE_SLOTS],
        }
    }

    /// Return the fused effects for `instruction`, computing and caching on a miss.
    #[inline]
    pub fn effects(&mut self, instruction: &Instruction) -> Effects {
        let key = instruction.raw;
        let hash = (key.bits as usize) ^ ((key.bits as usize) >> 8) ^ (usize::from(key.len) << 4);
        let index = hash & (FUSION_CACHE_SLOTS - 1);
        if let Some(slot) = self.slots[index]
            && slot.key == key
        {
            return slot.effects;
        }
        let effects = crate::effects(instruction);
        self.slots[index] = Some(FusedSlot { key, effects });
        effects
    }

    pub fn clear(&mut self) {
        self.slots = [None; FUSION_CACHE_SLOTS];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fused_effects_match_the_canonical_lift() {
        let mut cache = EffectsFusionCache::new();
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut decoded = 0usize;
        for _ in 0..20_000 {
            state ^= state << 7;
            state ^= state >> 9;
            let word = (state & 0xffff_ffff) as u32;
            let Ok(instruction) = isa::decode(word) else {
                continue;
            };
            decoded += 1;
            let expected = crate::effects(&instruction);
            assert_eq!(cache.effects(&instruction), expected);
            assert_eq!(cache.effects(&instruction), expected);
        }
        assert!(decoded > 1000, "decoder produced too few instructions");
        cache.clear();
        let addi = isa::decode(0x0010_0093).unwrap();
        assert_eq!(cache.effects(&addi), crate::effects(&addi));
    }
}
