//! How a window fills its output: floating, maximized, fullscreen, or
//! snapped to a half (ADR 0020).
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
    /// Puts a mapped window into a mode, and tells it.
    pub(crate) fn set_mode(&mut self, surface: SurfaceId, mode: Mode) {
        if self.toplevel_area(surface).is_none() {
            return;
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
        let Some(window) = self.windows.iter_mut().find(|window| window.surface == surface) else {
            return;
        };
        if old == Mode::Floating {
            window.floating = Some(rect);
        }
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
            .filter(|window| window.mode != Mode::Floating)
            .filter(|window| !crate::agent_workspaces::is_agent_workspace(window.workspace))
            .map(|window| (window.surface, window.mode))
            .collect();
        for (surface, mode) in fitted {
            if self.output_of_window(surface) != Some(output) {
                continue;
            }
            let Some(rect) = self.mode_rect(output, mode) else {
                continue;
            };
            let Some(window) = self.windows.iter_mut().find(|window| window.surface == surface) else {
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
