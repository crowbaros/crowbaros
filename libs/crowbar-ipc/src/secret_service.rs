// SPDX-License-Identifier: MIT
//! Freedesktop Secret Service D-Bus names shared by Base's unlock helper and
//! Lever (ADR 0041).

/// Bus name of the Freedesktop Secret Service.
pub const BUS_NAME: &str = "org.freedesktop.secrets";
/// `org.freedesktop.Secret.Collection` D-Bus interface.
pub const COLLECTION_INTERFACE: &str = "org.freedesktop.Secret.Collection";
/// Object path of the login collection on the session bus.
pub const LOGIN_COLLECTION_PATH: &str = "/org/freedesktop/secrets/collection/login";
/// Boolean property reporting whether a Secret Service collection or item is locked.
pub const LOCKED_PROPERTY: &str = "Locked";
