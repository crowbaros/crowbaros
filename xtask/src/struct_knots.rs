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
/// `cargo run -p xtask -- knots --prune` does.
#[rustfmt::skip]
pub(crate) const SHARED_STRUCT_KNOTS: &[(&str, &str, &str)] = &[
    ("compositor/src", "State", "agent_input"),
    ("compositor/src", "State", "agent_ops"),
    ("compositor/src", "State", "virtual_input"),
    ("lever/src/service", "Service", "later"),
    ("lever/src/service", "Service", "ops"),
    ("lever/src/service", "Service", "queue"),
    ("lever/src/service", "Service", "shares"),
    ("lever/src/service", "Service", "slots"),
    ("lever/src/service", "Service", "turns"),
    ("lever/src/service", "Service", "waits"),
];
