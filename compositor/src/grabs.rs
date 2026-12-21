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
    model::{
        frame::Part, grabs::Grab, ids::SurfaceId, modes::Mode, window_placement::content_origin, windows::ResizeAnchor,
    },
    windows::clamp_location,
};

const MOVE_DRAG_THRESHOLD: f64 = 4.0;

impl State {
    pub(crate) fn start_frame_grab(&mut self, window: SurfaceId, button: u32, part: Part) {
        match part {
            Part::Move => self.start_move(window, button),
            Part::Resize(edges) if self.mode_of(window) == Mode::Floating => self.start_resize(window, button, edges),
            Part::Resize(edges) => {
                let Some(rect) = self
                    .window_stack()
                    .iter()
                    .find(|w| w.surface == window)
                    .and_then(|w| w.fitted)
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
            _ => {
                self.take_pointer_for_grab();
                self.grab = Some(Grab::Control { window, button, part });
            }
        }
    }

    fn take_pointer_for_grab(&mut self) {
        self.end_pointer_focus();
        // Clear held human window-press gates on grab start since moving/resizing is not working inside the window.
        self.forget_human_button_presses();
    }

    /// Starts moving a window, held by `button`. A window in a mode floats
    /// again once the pointer drags past the move threshold.
    pub(crate) fn start_move(&mut self, window: SurfaceId, button: u32) {
        if let Some(w) = self.window_mut(window) {
            w.resize_anchor = None;
        }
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
        if let Some(w) = self.window_mut(window) {
            w.resize_anchor = None;
        }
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
            Grab::Control { .. } => {}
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
                    let Some(entry) = self.window_stack().iter().find(|w| w.surface == window) else {
                        self.grab = None;
                        return;
                    };
                    let fitted = entry.tile().unwrap_or_else(|| self.window_rect(entry));
                    if let Some(floating) = entry.floating {
                        location = if from.1 < f64::from(fitted.y) {
                            let fraction = (from.0 - f64::from(fitted.x)) / f64::from(fitted.width.max(1));
                            let offset = (fraction * f64::from(floating.width)).floor() as i32;
                            (from.0.floor() as i32 - offset, fitted.y)
                        } else {
                            (floating.x, floating.y)
                        };
                    }
                    self.set_mode(window, Mode::Floating);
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
                    to.1 =
                        to.1.clamp(area.y + self.bar_height(window), area.y + area.height - KEEP);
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
                if matches!(self.mode_of(window), Mode::Left | Mode::Right) {
                    self.resize_split(window, rect, dx);
                    return;
                }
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
        if self.mode_of(surface) != Mode::Floating {
            return;
        }
        let (edges, rect) = match self.grab {
            Some(Grab::Resize {
                window, edges, rect, ..
            }) if window == surface => (edges, rect),
            _ => {
                let (serial, edges, rect) = match self.window_mut(surface).and_then(|w| w.resize_anchor) {
                    None => return,
                    Some(ResizeAnchor::Opening {
                        output,
                        placement,
                        stagger,
                    }) => {
                        let area = self.usable_area(output);
                        if area.is_empty() {
                            self.fit_moved_window(surface);
                            return;
                        }
                        let bounds = self.content_bounds(surface, self.placement_bounds(output));
                        let frame = placement.resolve(area);
                        let desired = content_origin((frame.x, frame.y), self.bar_height(surface));
                        let geometry = self.window_geometry(surface);
                        let size = (geometry.width, geometry.height);
                        let base = clamp_location(desired, size, bounds);
                        let slot = (base.0.saturating_add(stagger.0), base.1.saturating_add(stagger.1));
                        let pending = self.xdg_surface(surface).is_some_and(|xdg| !xdg.sent.is_empty());
                        if let Some(window) = self.window_mut(surface) {
                            window.location = clamp_location(slot, size, bounds);
                            if !pending {
                                window.resize_anchor = None;
                            }
                        }
                        return;
                    }
                    Some(ResizeAnchor::Drag { serial, edges, rect }) => (serial, edges, rect),
                };
                if self.xdg_surface(surface).is_some_and(|xdg| !xdg.sent.contains(&serial))
                    && let Some(w) = self.window_mut(surface)
                {
                    w.resize_anchor = None;
                }
                (edges, rect)
            }
        };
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
    pub(crate) fn grab_button_released(&mut self, button: u32) -> Option<(SurfaceId, Part)> {
        let grab = self.grab?;
        if grab.button() != button {
            return None;
        }
        self.grab = None;
        let window = grab.window();
        if let Grab::Control { part, .. } = grab
            && self.frame_under_pointer() == Some((window, part))
        {
            return Some((window, part));
        }
        if let Grab::Resize { edges, rect, .. } = grab
            && let Some(entry) = self.window_mut(window)
        {
            let anchor = entry.requested.is_some() && edges & (resize_edge::LEFT | resize_edge::TOP) != 0;
            entry.restore = entry.requested.take();
            self.configure(window);
            if anchor
                && let Some(&serial) = self.xdg_surface(window).and_then(|x| x.sent.last())
                && let Some(w) = self.window_mut(window)
            {
                w.resize_anchor = Some(ResizeAnchor::Drag { serial, edges, rect });
            }
        }
        self.refresh_pointer_focus();
        self.queue_redraw_all();
        None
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
