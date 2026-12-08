// SPDX-License-Identifier: MIT
//! The modules on a cycle of calls between the `impl` blocks of a type they
//! share. `cargo run -p xtask -- knots` prints this file from the code.

/// A module directory of a workspace crate, a type with `impl` blocks in two
/// or more of the modules directly inside it, and one of those modules
/// whose `impl` blocks of the type are on a cycle of calls with another
/// module's, each spelled `self.method(…)`, `Self::method(…)`, or
/// `Type::method(…)`. A module not here may not join such a cycle, and one
/// that has left every cycle must leave, which
/// `cargo run -p xtask -- knots --prune` does.
pub(crate) const SHARED_STRUCT_KNOTS: &[(&str, &str, &str)] = &[
    ("compositor/src", "State", "agent"),
    ("compositor/src", "State", "agent_input"),
    ("compositor/src", "State", "agent_ops"),
    ("compositor/src", "State", "agent_workspaces"),
    ("compositor/src", "State", "ask"),
    ("compositor/src", "State", "capture"),
    ("compositor/src", "State", "drag"),
    ("compositor/src", "State", "redraw"),
    ("compositor/src", "State", "scene"),
    ("compositor/src", "State", "seat"),
    ("compositor/src", "State", "shares"),
    ("compositor/src", "State", "virtual_input"),
    ("compositor/src", "State", "windows"),
    ("compositor/src", "State", "workspaces"),
    ("compositor/src/agent_input", "State", "lifecycle"),
    ("compositor/src/agent_input", "State", "pacing"),
    ("compositor/src/agent_input", "State", "wire_delivery"),
    ("compositor/src/ask", "State", "authority"),
    ("compositor/src/ask", "State", "lifecycle"),
    ("compositor/src/ask", "State", "render"),
    ("compositor/src/ask", "State", "socket"),
    ("compositor/src/capture", "State", "frame"),
    ("compositor/src/capture", "State", "protocol"),
    ("compositor/src/capture", "State", "reconcile"),
    ("compositor/src/surface", "State", "commit"),
    ("compositor/src/surface", "State", "subsurface"),
    ("compositor/src/virtual_input", "State", "protocol"),
    ("compositor/src/virtual_input", "State", "queue"),
    ("lever/src/acp", "AcpHarness", "responses"),
    ("lever/src/acp", "AcpHarness", "updates"),
    ("lever/src/service", "Service", "later"),
    ("lever/src/service", "Service", "ops"),
    ("lever/src/service", "Service", "queue"),
    ("lever/src/service", "Service", "shares"),
    ("lever/src/service", "Service", "slots"),
    ("lever/src/service", "Service", "turns"),
    ("lever/src/service", "Service", "waits"),
];
