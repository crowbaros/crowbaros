//! How a window fills its output: floating, maximized, fullscreen, or
//! snapped to a half.
//!
//! A window leaves floating at the client's request or by one of the
//! compositor's keys, and the compositor tells it the size its mode gives it
//! and moves it there. Leaving a mode puts it back where it floated, at the
//! size it had. A maximized or snapped window fills the room the shell's
//! layers leave, inside its frame; a fullscreen window fills its output,
//! and its frame is drawn inside the output's edge.

use crate::{
    State,
    model::{ids::SurfaceId, modes::Mode},
};

impl State {
    fn tiled_peers(&self, surface: SurfaceId) -> Vec<SurfaceId> {
        let workspace = self.workspace_of(surface);
        let output = self.output_for_toplevel(surface);
        self.window_stack()
            .iter()
            .filter(|w| {
                Some(w.workspace) == workspace
                    && matches!(w.mode, Mode::Left | Mode::Right)
                    && self.output_of_window(w.surface) == output
            })
            .map(|w| w.surface)
            .collect()
    }

    pub(crate) fn resize_split(&mut self, surface: SurfaceId, rect: crate::geometry::Rect, dx: i32) {
        use crate::model::scene::FRAME_WIDTH;
        let Some((area, _)) = self.toplevel_area(surface) else {
            return;
        };
        let start = if self.mode_of(surface) == Mode::Left {
            rect.x + rect.width + FRAME_WIDTH
        } else {
            rect.x - FRAME_WIDTH
        };
        let peers = self.tiled_peers(surface);
        let mut low = 2 * FRAME_WIDTH + 1;
        let mut high = area.width - low;
        for &id in &peers {
            let Some(xdg) = self.xdg_surface(id) else { continue };
            let min = xdg.toplevel.min_size.0.max(1).saturating_add(2 * FRAME_WIDTH);
            let max = match xdg.toplevel.max_size.0 {
                0 => area.width,
                n => n.saturating_add(2 * FRAME_WIDTH),
            };
            if self.mode_of(id) == Mode::Left {
                low = low.max(min);
                high = high.min(max);
            } else {
                low = low.max(area.width - max);
                high = high.min(area.width - min);
            }
        }
        if high < low {
            return;
        }
        let split = (start - area.x + dx).clamp(low, high);
        for id in peers {
            let Some(w) = self.window_mut(id) else { continue };
            w.split = Some((split, area.width));
            let mode = w.mode;
            let Some(next) = self.toplevel_mode_rect(id, mode) else {
                continue;
            };
            let Some(w) = self.window_mut(id) else { continue };
            if w.fitted != Some(next) {
                w.location = (next.x, next.y);
                w.fitted = Some(next);
                self.configure(id);
                self.queue_redraw_for(id);
            }
        }
    }

    /// Puts a mapped window into a mode, and tells it.
    pub(crate) fn set_mode(&mut self, surface: SurfaceId, mode: Mode) {
        if self.toplevel_area(surface).is_none() {
            return;
        }
        if matches!(mode, Mode::Left | Mode::Right) {
            let peers = self.tiled_peers(surface);
            let split = self
                .window_stack()
                .iter()
                .find(|w| peers.contains(&w.surface))
                .and_then(|w| w.split);
            if let Some(w) = self.window_mut(surface) {
                w.split = split;
            }
        }
        let target = self.toplevel_mode_rect(surface, mode);
        let current = self
            .window_stack()
            .iter()
            .find(|window| window.surface == surface)
            .map(|window| (window.mode, self.window_rect(window)));
        let Some((old, rect)) = current else {
            return;
        };
        if old == mode {
            return;
        }
        let before = self.outputs_showing(surface);
        let Some(window) = self.window_mut(surface) else {
            return;
        };
        if old == Mode::Floating {
            window.floating = Some(rect);
        }
        window.resize_anchor = None;
        window.mode = mode;
        window.fitted = target;
        match target {
            Some(target) => window.location = (target.x, target.y),
            None => {
                if let Some(floating) = window.floating {
                    window.location = (floating.x, floating.y);
                    window.restore = Some((floating.width, floating.height));
                }
            }
        }
        crate::log::debug!("window mode surface={surface} mode={mode:?}");
        self.configure(surface);
        self.update_outputs_of(surface);
        for output in before {
            self.queue_redraw(output);
        }
        self.queue_redraw_for(surface);
    }

    /// After an output, or the room its layers leave, changed: each window in
    /// a mode on it is moved and told its size again.
    pub(crate) fn refit_windows(&mut self, output: u64) {
        let fitted: Vec<(SurfaceId, Mode)> = self
            .window_stack()
            .iter()
            .filter(|window| window.mode != Mode::Floating && !window.minimized)
            .filter(|window| !crate::agent_workspaces::is_agent_workspace(window.workspace))
            .map(|window| (window.surface, window.mode))
            .collect();
        for (surface, mode) in fitted {
            if self.output_of_window(surface) != Some(output) {
                continue;
            }
            let Some(rect) = self.toplevel_mode_rect(surface, mode) else {
                continue;
            };
            let Some(window) = self.window_mut(surface) else {
                continue;
            };
            if window.fitted == Some(rect) {
                continue;
            }
            window.fitted = Some(rect);
            window.location = (rect.x, rect.y);
            self.configure(surface);
            self.queue_redraw_for(surface);
        }
    }

    /// One of the compositor's keys asks the window with the keyboard to
    /// take a mode, or to leave it if it is in it already.
    pub(crate) fn toggle_mode(&mut self, mode: Mode) {
        let Some(window) = self.focused_window() else {
            return;
        };
        let next = if self.mode_of(window) == mode {
            Mode::Floating
        } else {
            mode
        };
        self.set_mode(window, next);
    }
}
