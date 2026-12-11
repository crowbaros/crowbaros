use crate::{geometry::Rect, model::ids::SurfaceId};

/// What the pointer is doing to a window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Grab {
    Control {
        window: SurfaceId,
        button: u32,
        part: crate::model::frame::Part,
    },
    Move {
        window: SurfaceId,
        button: u32,
        /// Where the pointer and the window were when it started.
        from: (f64, f64),
        location: (i32, i32),
        /// True while waiting for pointer motion past the drag threshold
        /// before floating a non-floating window.
        pending_float: bool,
    },
    Resize {
        window: SurfaceId,
        button: u32,
        /// Which edges move: `xdg_toplevel.resize_edge`.
        edges: u32,
        from: (f64, f64),
        /// The window's geometry on the desktop when it started.
        rect: Rect,
    },
}

impl Grab {
    pub(crate) fn window(&self) -> SurfaceId {
        match self {
            Grab::Control { window, .. } | Grab::Move { window, .. } | Grab::Resize { window, .. } => *window,
        }
    }

    pub(crate) fn button(&self) -> u32 {
        match self {
            Grab::Control { button, .. } | Grab::Move { button, .. } | Grab::Resize { button, .. } => *button,
        }
    }
}
