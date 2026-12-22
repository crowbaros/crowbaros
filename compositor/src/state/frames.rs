//! When a window's frame changes.
//!
//! A frame can reach outputs its client's surface is not on, so a change to
//! one queues every output. One that shows nothing new costs a comparison of
//! its scene and draws nothing. A client's commit that leaves its frame alone
//! queues only the outputs its surface is on (`redraw.rs`).

use super::State;
use crate::{
    geometry::Rect,
    model::{ids::SurfaceId, modes::Mode},
};

/// Where a window's frame is drawn, its titlebar's height and its mode.
pub(crate) type ShownFrame = (Rect, i32, Mode);

impl State {
    /// A window's frame, or none where no output is to show it: it is
    /// minimized, on a hidden workspace, or behind the lock.
    pub(crate) fn shown_frame(&self, surface: SurfaceId) -> Option<ShownFrame> {
        let window = self.window_stack().iter().find(|window| window.surface == surface)?;
        (!self.locked() && !window.minimized && self.workspace_is_showing(window.workspace)).then(|| {
            let rect = window.tile().unwrap_or_else(|| self.window_rect(window));
            (rect, self.bar_height(surface), window.mode)
        })
    }

    /// A window's frame changed, or whose the window is, which those below
    /// it share.
    pub(crate) fn queue_redraw_for_frame(&mut self, surface: SurfaceId) {
        let shown = self.window_stack().iter().any(|window| {
            self.is_ancestor_or_self(surface, window.surface) && self.shown_frame(window.surface).is_some()
        });
        if shown {
            self.queue_redraw_all();
        }
    }

    /// Something happened that may have moved a window's frame from `before`.
    pub(crate) fn queue_redraw_if_reframed(&mut self, surface: SurfaceId, before: Option<ShownFrame>) {
        if self.shown_frame(surface) != before {
            self.queue_redraw_all();
        }
    }
}
