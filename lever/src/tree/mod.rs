//! The tree of a window's controls (#530): Lever's bridge from the
//! accessibility bus to Fulcrum, and its reads of a tree for the tree tool.

pub mod bridge;
pub mod dbus;
pub mod read;
pub mod vocab;
pub mod worker;

#[cfg(test)]
mod contract;
