//! The tree of a window's controls (ADR 0047, #530): Lever's bridge from the
//! accessibility bus to Fulcrum, and its reads of a tree for the tree tool.

pub mod bridge;
pub mod dbus;
pub mod driver;
pub(crate) mod read;
pub mod vocab;
pub(crate) mod worker;
