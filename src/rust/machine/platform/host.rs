// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Cold-injected host data-plane backends (ADR 0008).
//!
//! `HostPlan` pairs a route selector with an owned `VirtioBackend` supplied by the caller
//! (simctl connects a vhost-user socket; tests inject the loopback slave). The machine
//! consumes the plan once during construction: selectors resolve to device slot indices
//! and never appear on the execution path. The kernel only forwards batched control-plane
//! edges and polls completion; guest RAM access stays syscall-free.

use fabric::{RouteSelector, VirtioBackend};

/// One host backend bound to the frontend matched by `selector`. The selector must equal
/// a `BackendSpec::VhostUser` binding's selector in the same construction (validated
/// fail-closed by the machine layer).
pub struct HostBinding {
    pub selector: RouteSelector,
    pub backend: Box<dyn VirtioBackend>,
}

/// Explicit opt-in host plan; the default is empty (pure canonical execution).
#[derive(Default)]
pub struct HostPlan {
    pub bindings: Vec<HostBinding>,
}
