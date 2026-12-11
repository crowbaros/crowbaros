//! Moving and resizing a window with the pointer.
//!
//! A grab starts when a client asks, by `xdg_toplevel.move` or `resize`
//! while a button is held on its window, or when the person holds Super and
//! presses the left button (move) or the right button (resize) on any
//! window. While it lasts, the pointer drives the window and no client
//! hears it. Letting go of the button ends it.
//!
//! A resize tells the client each new size with the `resizing` state, within
//! the minimum and maximum it set, and keeps the edge it did not grab where
//! it was as the client commits each size.

use fulcrum_wire::protocol::xdg_shell::xdg_toplevel::resize_edge;

use crate::{
    State,
    model::{grabs::Grab, ids::SurfaceId, modes::Mode},
};

const MOVE_DRAG_THRESHOLD: f64 = 4.0;

impl State {
    fn take_pointer_for_grab(&mut self) {
        self.end_pointer_focus();
        // Clear held human window-press gates on grab start since moving/resizing is not working inside the window.
        self.forget_human_button_presses();
    }

    /// Starts moving a window, held by `button`. A window in a mode floats
    /// again once the pointer drags past the move threshold.
    pub(crate) fn start_move(&mut self, window: SurfaceId, button: u32) {
        let pending_float = self.mode_of(window) != Mode::Floating;
        let Some(location) = self
            .window_stack()
            .iter()
            .find(|w| w.surface == window)
            .map(|w| w.location)
        else {
            return;
        };
        self.take_pointer_for_grab();
        self.grab = Some(Grab::Move {
            window,
            button,
            from: self.pointer_at(),
            location,
            pending_float,
        });
    }

    /// Starts resizing a window from `edges`, held by `button`.
    pub(crate) fn start_resize(&mut self, window: SurfaceId, button: u32, edges: u32) {
        if edges == resize_edge::NONE || self.mode_of(window) == Mode::Fullscreen {
            return;
        }
        if self.mode_of(window) != Mode::Floating {
            self.set_mode(window, Mode::Floating);
        }
        let Some(rect) = self
            .window_stack()
            .iter()
            .find(|w| w.surface == window)
            .map(|w| self.window_rect(w))
        else {
            return;
        };
        self.take_pointer_for_grab();
        self.grab = Some(Grab::Resize {
            window,
            button,
            edges,
            from: self.pointer_at(),
            rect,
        });
        self.configure(window);
    }

    /// The edges a Super+right drag resizes: those of the window's quarter
    /// the pointer is in.
    pub(crate) fn nearest_edges(&self, window: SurfaceId) -> u32 {
        let Some(rect) = self
            .window_stack()
            .iter()
            .find(|w| w.surface == window)
            .map(|w| self.window_rect(w))
        else {
            return resize_edge::BOTTOM_RIGHT;
        };
        let (x, y) = self.pointer_at();
        let horizontal = if x < f64::from(rect.x) + f64::from(rect.width) / 2.0 {
            resize_edge::LEFT
        } else {
            resize_edge::RIGHT
        };
        let vertical = if y < f64::from(rect.y) + f64::from(rect.height) / 2.0 {
            resize_edge::TOP
        } else {
            resize_edge::BOTTOM
        };
        horizontal | vertical
    }

    /// The pointer moved during a grab.
    pub(crate) fn grab_motion(&mut self) {
        let Some(grab) = self.grab else {
            return;
        };
        let (x, y) = self.pointer_at();
        match grab {
            Grab::Move {
                window,
                button,
                from,
                mut location,
                pending_float,
            } => {
                if pending_float {
                    if (x - from.0).hypot(y - from.1) < MOVE_DRAG_THRESHOLD {
                        return;
                    }
                    self.set_mode(window, Mode::Floating);
                    let Some(floated_location) = self
                        .window_stack()
                        .iter()
                        .find(|w| w.surface == window)
                        .map(|w| w.location)
                    else {
                        self.grab = None;
                        return;
                    };
                    location = floated_location;
                    self.grab = Some(Grab::Move {
                        window,
                        button,
                        from,
                        location,
                        pending_float: false,
                    });
                }
                let before = self.outputs_showing(window);
                let mut to = (
                    location.0 + (x - from.0).round() as i32,
                    location.1 + (y - from.1).round() as i32,
                );
                // Keep agent-workspace windows clamped within their workspace with titlebar and sides reachable.
                if let Some(area) = self
                    .workspace_of(window)
                    .filter(|workspace| crate::agent_workspaces::is_agent_workspace(*workspace))
                    .and_then(|workspace| self.agent_workspace_rect(workspace))
                {
                    const KEEP: i32 = 48;
                    let width = self.window_geometry(window).width;
                    to.0 = to.0.clamp(area.x - width + KEEP, area.x + area.width - KEEP);
                    to.1 = to.1.clamp(area.y, area.y + area.height - KEEP);
                }
                if let Some(entry) = self.window_mut(window) {
                    entry.location = to;
                }
                self.update_outputs_of(window);
                for output in before {
                    self.queue_redraw(output);
                }
                self.queue_redraw_for(window);
            }
            Grab::Resize {
                window,
                edges,
                from,
                rect,
                ..
            } => {
                let (dx, dy) = ((x - from.0).round() as i32, (y - from.1).round() as i32);
                let mut width = rect.width;
                let mut height = rect.height;
                if edges & resize_edge::LEFT != 0 {
                    width -= dx;
                } else if edges & resize_edge::RIGHT != 0 {
                    width += dx;
                }
                if edges & resize_edge::TOP != 0 {
                    height -= dy;
                } else if edges & resize_edge::BOTTOM != 0 {
                    height += dy;
                }
                let size = self.within_limits(window, (width, height));
                let Some(entry) = self.window_mut(window) else {
                    return;
                };
                if entry.requested != Some(size) {
                    entry.requested = Some(size);
                    self.configure(window);
                }
            }
        }
    }

    /// A size kept within what the client said it can take, and at least
    /// one pixel.
    fn within_limits(&self, window: SurfaceId, (width, height): (i32, i32)) -> (i32, i32) {
        let requests = self.xdg_surface(window).map(|xdg| xdg.toplevel.clone());
        let (min, max) = requests.map_or(((0, 0), (0, 0)), |requests| (requests.min_size, requests.max_size));
        let clamp = |value: i32, min: i32, max: i32| {
            let value = value.max(min).max(1);
            if max > 0 { value.min(max) } else { value }
        };
        (clamp(width, min.0, max.0), clamp(height, min.1, max.1))
    }

    /// A window under a resize grab committed a size: the edges it did not
    /// grab stay where they were.
    pub(crate) fn anchor_resized(&mut self, surface: SurfaceId) {
        let Some(Grab::Resize {
            window, edges, rect, ..
        }) = self.grab
        else {
            return;
        };
        if window != surface {
            return;
        }
        let geometry = self.window_geometry(surface);
        let x = if edges & resize_edge::LEFT != 0 {
            rect.x + rect.width - geometry.width
        } else {
            rect.x
        };
        let y = if edges & resize_edge::TOP != 0 {
            rect.y + rect.height - geometry.height
        } else {
            rect.y
        };
        if let Some(entry) = self.window_mut(surface) {
            entry.location = (x, y);
        }
    }

    /// A button went up. If it held the grab, the grab ends: a resized
    /// window is told its last size without the `resizing` state.
    pub(crate) fn grab_button_released(&mut self, button: u32) -> bool {
        let Some(grab) = self.grab else {
            return false;
        };
        if grab.button() != button {
            return true;
        }
        self.grab = None;
        let window = grab.window();
        if let Grab::Resize { .. } = grab
            && let Some(entry) = self.window_mut(window)
        {
            entry.restore = entry.requested.take();
            self.configure(window);
        }
        self.refresh_pointer_focus();
        true
    }

    pub(crate) fn cancel_grab_for(&mut self, surface: SurfaceId) {
        let Some(grab) = self.grab else {
            return;
        };
        if grab.window() != surface {
            return;
        }
        self.grab = None;
        self.withhold_button(grab.button());
        if let Grab::Resize { .. } = grab
            && let Some(entry) = self.window_mut(surface)
        {
            entry.requested = None;
        }
    }
}
