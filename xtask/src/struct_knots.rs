// SPDX-License-Identifier: MIT
//! The modules on a cycle of calls of the methods of a type they share.
//! `cargo run -p xtask -- knots` prints this file from the code.

/// A module directory of a workspace crate, a type with `impl` blocks in two
/// or more of the modules directly inside it, and one of those modules that
/// is on a cycle of calls with another: each calls, outside tests, a method
/// the next defines in an `impl` block of the type. A call is spelled
/// `value.method(…)`, `Self::method(…)`, or `Type::method(…)`, where the
/// value is `self` in an `impl` block of the type, or a parameter or a
/// `let` written with the type. A module not here may not join such a
/// cycle, and one that has left every cycle must leave, which
/// `cargo run -p xtask -- knots --prune` does. The directory's own file is
/// a module of its own, named as the file is: `mod`, `lib`, `main`, or, for
/// a file beside its directory, the name the two share.
#[rustfmt::skip]
pub(crate) const SHARED_STRUCT_KNOTS: &[(&str, &str, &str)] = &[
    ("apps/lever-settings/src/state", "LeverSettingsState", "draft"),
    ("apps/lever-settings/src/state", "LeverSettingsState", "mod"),
    ("apps/lever-settings/src/state", "LeverSettingsState", "models"),
    ("apps/lever-settings/src/state", "LeverSettingsState", "wizard"),
    ("apps/shell/src/agent/controller", "AgentController", "actions"),
    ("apps/shell/src/agent/controller", "AgentController", "mod"),
    ("apps/shell/src/agent/controller", "AgentController", "questions"),
    ("apps/shell/src/agent/controller", "AgentController", "reconcile"),
    ("apps/shell/src/agent/controller", "AgentController", "send"),
    ("apps/shell/src/agent/state", "AgentState", "mod"),
    ("apps/shell/src/agent/state", "AgentState", "shares"),
    ("compositor/src/control", "State", "mod"),
    ("compositor/src/control", "State", "requests"),
    ("lever/src/acp", "AcpHarness", "mod"),
    ("lever/src/acp", "AcpHarness", "responses"),
    ("lever/src/acp", "AcpHarness", "updates"),
    ("lever/src/claude", "ClaudeHarness", "events"),
    ("lever/src/claude", "ClaudeHarness", "mod"),
    ("lever/src/service", "Service", "captures"),
    ("lever/src/service", "Service", "catalog"),
    ("lever/src/service", "Service", "discovery"),
    ("lever/src/service", "Service", "events"),
    ("lever/src/service", "Service", "harness_gone"),
    ("lever/src/service", "Service", "instances"),
    ("lever/src/service", "Service", "later"),
    ("lever/src/service", "Service", "lifecycle"),
    ("lever/src/service", "Service", "machine_events"),
    ("lever/src/service", "Service", "mcp_tools"),
    ("lever/src/service", "Service", "mod"),
    ("lever/src/service", "Service", "ops"),
    ("lever/src/service", "Service", "queue"),
    ("lever/src/service", "Service", "requests"),
    ("lever/src/service", "Service", "root_asks"),
    ("lever/src/service", "Service", "shares"),
    ("lever/src/service", "Service", "slots"),
    ("lever/src/service", "Service", "stop"),
    ("lever/src/service", "Service", "subagents"),
    ("lever/src/service", "Service", "terminal"),
    ("lever/src/service", "Service", "titles"),
    ("lever/src/service", "Service", "trees"),
    ("lever/src/service", "Service", "turns"),
    ("lever/src/service", "Service", "waits"),
    ("lever/src/service/shares", "Service", "input"),
    ("lever/src/service/shares", "Service", "mod"),
    ("lever/src/service/waits", "Service", "draw"),
    ("lever/src/service/waits", "Service", "mod"),
];
