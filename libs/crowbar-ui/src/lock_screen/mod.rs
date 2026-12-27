// SPDX-License-Identifier: MIT
//! The face of the lock screen at any size: where each part is in the four layouts, the ink and the
//! shade that keep the clock readable over any wallpaper, and the parts themselves. The shell adds
//! typing, focus and unlocking to them, and a preview shows [`Face::still`].

mod backing;
mod geometry;
mod parts;
mod person;

pub use backing::Backing;
pub use geometry::{Along, Area, Card, Geometry, Line};
pub use parts::{Entry, Face, MOST_DOTS, Message, Words};
pub use person::person_label;
