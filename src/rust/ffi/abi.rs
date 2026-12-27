// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! C ABI implementation (PERF-05 A3). Every entry point validates pointers, catches panics
//! and exposes only opaque handles plus the fixed versioned result/status structs.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;

use machine::{BoardSpec, Machine};

pub const SIMIR_ABI_VERSION: u32 = 1;

pub const SIMIR_OK: i32 = 0;
pub const SIMIR_ERR_NULL: i32 = -1;
pub const SIMIR_ERR_ARG: i32 = -2;
pub const SIMIR_ERR_LOAD: i32 = -3;
pub const SIMIR_ERR_CHECKPOINT: i32 = -4;
pub const SIMIR_ERR_PANIC: i32 = -5;
pub const SIMIR_ERR_BUFFER: i32 = -6;
pub const SIMIR_ERR_BOARD: i32 = -7;

/// Fixed ABI result for one machine run; `exit_code = -1` means no test-exit observed.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimirRunResult {
    pub exit_code: i32,
    pub steps: u64,
    pub traps: u64,
}

/// Opaque embedding handle; C callers only see `SimirMachine *`.
pub struct SimirMachine {
    inner: Machine,
}

fn guard<T>(f: impl FnOnce() -> Result<T, i32>) -> Result<T, i32> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(Err(SIMIR_ERR_PANIC))
}

fn board_by_name(name: &[u8]) -> Option<BoardSpec> {
    match name {
        b"virt" => Some(BoardSpec::virt()),
        b"virt-1g" => Some(BoardSpec::virt_1g()),
        b"virt-full" => Some(BoardSpec::virt_full()),
        _ => None,
    }
}

/// Return the stable C ABI version (currently `1`).
#[unsafe(no_mangle)]
pub extern "C" fn simir_abi_version() -> u32 {
    SIMIR_ABI_VERSION
}

/// # Safety
/// `board_name` must point to `board_name_len` readable bytes, `elf` to `elf_len` readable
/// bytes, and `out` to a writable `SimirMachine *` slot.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn simir_machine_new(
    board_name: *const u8,
    board_name_len: usize,
    elf: *const u8,
    elf_len: usize,
    harts: u32,
    out: *mut *mut SimirMachine,
) -> i32 {
    if board_name.is_null() || elf.is_null() || out.is_null() {
        return SIMIR_ERR_NULL;
    }
    if elf_len == 0 || harts == 0 {
        return SIMIR_ERR_ARG;
    }
    let result = guard(|| {
        let name = unsafe { std::slice::from_raw_parts(board_name, board_name_len) };
        let elf_bytes = unsafe { std::slice::from_raw_parts(elf, elf_len) };
        let Some(board) = board_by_name(name) else {
            return Err(SIMIR_ERR_BOARD);
        };
        let board = board.with_harts(harts);
        let machine = Machine::new(elf_bytes, &board).map_err(|_| SIMIR_ERR_LOAD)?;
        Ok(Box::into_raw(Box::new(SimirMachine { inner: machine })))
    });
    match result {
        Ok(handle) => {
            unsafe { out.write(handle) };
            SIMIR_OK
        }
        Err(code) => code,
    }
}

/// # Safety
/// `machine` must be null or a pointer returned by [`simir_machine_new`] that has not been
/// freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn simir_machine_free(machine: *mut SimirMachine) {
    if !machine.is_null() {
        drop(unsafe { Box::from_raw(machine) });
    }
}

/// # Safety
/// `machine` must be a live handle from [`simir_machine_new`] and `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn simir_machine_run(
    machine: *mut SimirMachine,
    max_steps: u64,
    out: *mut SimirRunResult,
) -> i32 {
    if machine.is_null() || out.is_null() {
        return SIMIR_ERR_NULL;
    }
    let result = guard(|| {
        let machine = unsafe { &mut *machine };
        let result = machine.inner.run(max_steps);
        Ok(SimirRunResult {
            exit_code: result.exit.map_or(-1, |code| code as i32),
            steps: result.steps,
            traps: result.traps,
        })
    });
    match result {
        Ok(result) => {
            unsafe { out.write(result) };
            SIMIR_OK
        }
        Err(code) => code,
    }
}

/// # Safety
/// `machine` must be a live handle, `out_len` must be writable, and when `buffer` is
/// non-null it must point to `capacity` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn simir_machine_checkpoint_save(
    machine: *mut SimirMachine,
    buffer: *mut u8,
    capacity: usize,
    out_len: *mut usize,
) -> i32 {
    if machine.is_null() || out_len.is_null() {
        return SIMIR_ERR_NULL;
    }
    let result = guard(|| {
        let machine = unsafe { &*machine };
        let bytes = machine
            .inner
            .save_checkpoint()
            .map_err(|_| SIMIR_ERR_CHECKPOINT)?;
        Ok(bytes)
    });
    let Ok(bytes) = result else {
        return result.unwrap_err();
    };
    unsafe { out_len.write(bytes.len()) };
    if !bytes.is_empty() && (buffer.is_null() || capacity < bytes.len()) {
        return SIMIR_ERR_BUFFER;
    }
    if !bytes.is_empty() {
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, bytes.len()) };
    }
    SIMIR_OK
}

/// # Safety
/// `machine` must be a live handle and `data` must point to `len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn simir_machine_checkpoint_restore(
    machine: *mut SimirMachine,
    data: *const u8,
    len: usize,
) -> i32 {
    if machine.is_null() || data.is_null() {
        return SIMIR_ERR_NULL;
    }
    let result = guard(|| {
        let machine = unsafe { &mut *machine };
        let bytes = unsafe { std::slice::from_raw_parts(data, len) };
        machine
            .inner
            .restore_checkpoint(bytes)
            .map_err(|_| SIMIR_ERR_CHECKPOINT)
    });
    match result {
        Ok(()) => SIMIR_OK,
        Err(code) => code,
    }
}
