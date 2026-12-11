//! Where frames go.
//!
//! The compositor asks a backend to draw an output only after something on
//! that output changed (see `redraw.rs`). A backend draws and says what
//! became of the frame.

#[cfg(any(test, feature = "test-support"))]
pub mod headless;
#[cfg(feature = "nested")]
pub mod nested;
pub mod session;
pub mod tty;
pub mod uevent;
#[cfg(any(test, feature = "test-support"))]
pub mod vblank;

pub use crate::state::{Backend, Drawn};
pub use crate::xcursor::{POINTER_COLOUR, POINTER_SIZE};
