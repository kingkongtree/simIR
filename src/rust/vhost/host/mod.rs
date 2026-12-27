// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[allow(unsafe_code)]
pub mod linux;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub mod loopback;
pub mod master;
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
pub mod unsupported;
