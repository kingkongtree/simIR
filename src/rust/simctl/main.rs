// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! simir - thin CLI entrypoint over the `simctl` library crate.

use std::process::ExitCode;

fn main() -> ExitCode {
    simctl::app::run()
}
