// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! QEMU sifive_test compatible test-exit encoding for the guest test contract.
//!
//! Word written at the board's TestExit base: low 16 bits status, high 16 bits code. QEMU 11.1.3 uses
//! the high-16 code as its process exit status for FINISHER_PASS (0x5555) and FINISHER_FAIL
//! (0x3333), ignores unknown statuses, and treats 0x7777 as reset. With
//! -action panic=exit-failure a fail/panic with code 0 exits 1 instead of pausing.
//!
//! The cross-engine guest contract is deliberately narrow: 0x00005555 (pass, exit 0) and
//! 0x00013333 (fail, exit 1). Other words are outside the contract: QEMU may exit with the
//! high-16 code or ignore an unknown status; simIR records only pass/fail statuses (unknown
//! statuses are ignored like QEMU), returns the high-16 code in RunResult, and simctl keeps
//! its stable CLI taxonomy (0 pass, 1 guest fail, 2 usage/ELF/no-exit) while printing code=N.
//! Extending the protocol (e.g. reset/timed-out codes) requires pinning QEMU parity first.

const FINISHER_PASS: u32 = 0x5555;
const FINISHER_FAIL: u32 = 0x3333;

/// True for statuses the platform recognises (0x5555 pass, 0x3333 fail).
pub const fn is_test_exit(value: u32) -> bool {
    matches!(value & 0xffff, FINISHER_PASS | FINISHER_FAIL)
}

/// Map a recognised test-exit word to its guest exit code; None for unknown/reset statuses.
///
/// Fail with code 0 maps to 1: this matches QEMU with -action panic=exit-failure, which is
/// how the harness runs it. Pass/fail with a non-zero high-16 code returns that code; such
/// words are outside the narrow guest contract (see module docs).
pub const fn test_exit_code(value: u32) -> Option<u32> {
    let status = value & 0xffff;
    let code = (value >> 16) & 0xffff;
    match status {
        FINISHER_PASS => Some(code),
        FINISHER_FAIL => {
            if code == 0 {
                Some(1)
            } else {
                Some(code)
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contract_words_and_qemu_high_code_semantics() {
        assert_eq!(test_exit_code(0x0000_5555), Some(0));
        assert_eq!(test_exit_code(0x0001_3333), Some(1));
        // QEMU uses high-16 as process status for pass/fail; simIR returns it as guest code.
        assert_eq!(test_exit_code(0x0002_3333), Some(2));
        assert_eq!(test_exit_code(0x0001_5555), Some(1));
        // Fail with code 0 exits 1 under -action panic=exit-failure (harness flag).
        assert_eq!(test_exit_code(0x0000_3333), Some(1));
        // Unknown statuses (and reset 0x7777) are ignored by QEMU and by simIR.
        assert_eq!(test_exit_code(0x0000_1234), None);
        assert_eq!(test_exit_code(0x0000_7777), None);
    }
}
