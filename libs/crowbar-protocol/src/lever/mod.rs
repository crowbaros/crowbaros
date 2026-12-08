// SPDX-License-Identifier: MIT
//! Strongly typed wire contract for Lever's surface, person, and tool sockets,
//! plus shared desktop context structs, drawer placement, and pure formatting helpers.

mod desktop;
mod harness;
mod messages;
mod serde_helpers;
mod thread;
mod words;

#[cfg(test)]
mod tests;

pub use desktop::*;
pub use harness::*;
pub use messages::*;
pub use thread::*;
pub use words::*;
