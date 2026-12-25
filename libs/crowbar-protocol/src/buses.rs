// SPDX-License-Identifier: MIT
//! The names on the person's buses that more than one program spells, so
//! each has one spelling. Base's launcher starts the accessibility bus and
//! Lever asks the session bus where it is.

/// The name AT-SPI's bus launcher takes on the person's session bus. It is
/// also the interface there whose `GetAddress` gives the accessibility bus's
/// address.
pub const ACCESSIBILITY_BUS: &str = "org.a11y.Bus";

/// The object AT-SPI's bus launcher serves under [`ACCESSIBILITY_BUS`].
pub const ACCESSIBILITY_BUS_PATH: &str = "/org/a11y/bus";
