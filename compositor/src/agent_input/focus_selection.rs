use super::*;
use crate::{
    State,
    geometry::Rect,
    model::ids::{ClientId, SurfaceId},
};

impl State {
    /// Returns whether `root` is currently an active Agent drag icon over a
    /// window on the visible workspace.
    pub(crate) fn is_visible_agent_drag_icon(&self, root: SurfaceId) -> bool {
        self.agent_drag_window_for_icon(root)
            .is_some_and(|window| self.window_is_shown(window))
    }

    /// Returns active Agent drag icon surfaces shown on `output` so their
    /// frame callbacks are answered alongside the window they ride over.
    pub(crate) fn agent_drag_icons_on_output(&self, output: u64) -> Vec<SurfaceId> {
        self.agent_input
            .threads
            .values()
            .filter_map(|st| {
                let drag = st.active_drag.as_ref()?;
                let icon = drag.icon?;
                let on_output = self
                    .windows
                    .iter()
                    .find(|w| w.surface == drag.window && self.window_is_shown(w.surface))
                    .is_some_and(|_| self.output_of_window(drag.window) == Some(output));
                on_output.then_some(icon)
            })
            .collect()
    }

    /// Returns active Agent drag icon surfaces belonging to windows on a hidden
    /// `workspace` so off-screen frame passes answer their callbacks too.
    pub(crate) fn agent_drag_icons_on_workspace(&self, workspace: u32) -> Vec<SurfaceId> {
        self.agent_input
            .threads
            .values()
            .filter_map(|st| {
                let drag = st.active_drag.as_ref()?;
                let icon = drag.icon?;
                (self.workspace_of(drag.window) == Some(workspace)).then_some(icon)
            })
            .collect()
    }

    pub(super) fn claim_window_owner(&mut self, surface: SurfaceId, thread: &str) {
        let prev = self.agent_input.window_owner.insert(surface, thread.to_string());
        if self.window_is_shown(surface) {
            if prev.as_deref() != Some(thread) {
                self.queue_redraw_all();
            }
        } else {
            self.activate_offscreen_window(surface);
        }
    }

    /// Whether `surface` should pace Agent input so the person can follow along.
    /// Returns `false` when the window is off the visible workspace or fully
    /// covered by other mapped windows on screen (out of sight => full speed).
    pub(crate) fn should_pace_window(&self, surface: SurfaceId) -> bool {
        !self.locked() && self.is_window_visibly_on_screen(surface) && !self.is_window_fully_covered(surface)
    }

    /// Whether the lock holds `thread`'s input in `surface`: in every window
    /// but the ones the thread opened, whose work goes on while the desktop
    /// is locked (ADR 0046).
    pub(crate) fn locked_for(&self, thread: &str, surface: SurfaceId) -> bool {
        self.locked() && !self.thread_owns_window(thread, surface)
    }

    /// Returns `true` when every visible on-screen pixel of `surface` is
    /// covered by mapped windows stacked above it on the active workspace.
    pub(crate) fn is_window_fully_covered(&self, surface: SurfaceId) -> bool {
        let showing: Vec<&crate::model::windows::Window> = self
            .windows
            .iter()
            .filter(|w| self.window_is_shown(w.surface))
            .collect();
        let Some(pos) = showing.iter().position(|w| w.surface == surface) else {
            return true;
        };
        let rect = self.window_rect(showing[pos]);
        if rect.width <= 0 || rect.height <= 0 {
            return true;
        }
        let mut remaining: Vec<Rect> = self
            .outputs()
            .iter()
            .filter_map(|o| {
                let clipped = rect.intersection(&o.rect());
                (!clipped.is_empty()).then_some(clipped)
            })
            .collect();
        if remaining.is_empty() {
            return true;
        }
        // Match `logical_scene` paint order: every window after `pos` in `showing` paints above `showing[pos]`.
        for cover in &showing[pos + 1..] {
            if !self.surface(cover.surface).is_some_and(|s| s.current.content.is_some()) {
                continue;
            }
            let cover_rect = self.window_rect(cover);
            if cover_rect.is_empty() {
                continue;
            }
            let mut next = Vec::with_capacity(remaining.len());
            for piece in remaining {
                subtract_rect(piece, cover_rect, &mut next);
            }
            remaining = next;
            if remaining.is_empty() {
                return true;
            }
            if remaining.len() > 64 {
                // Keep rectangle subtraction bounded on pathological stacks.
                return false;
            }
        }
        remaining.is_empty()
    }

    /// Overrides the human-input hold quiet period (for tests).
    pub fn set_human_hold_duration(&mut self, duration: Duration) {
        self.agent_input.human_hold_duration = duration;
    }

    /// Gives every client with a window titled `title` the peer process ID
    /// `pid` (for tests: in-process test clients all share the test's own
    /// PID, which Fulcrum groups by connection instead).
    pub fn set_peer_pid_of_window(&mut self, title: &str, pid: u32) {
        let clients: Vec<ClientId> = self
            .windows
            .iter()
            .filter(|w| {
                self.xdg_surface(w.surface)
                    .is_some_and(|xdg| xdg.toplevel.title == title)
            })
            .filter_map(|w| self.surface(w.surface).map(|s| s.client))
            .collect();
        for id in clients {
            if let Some(client) = self.client_mut(id) {
                client.pid = Some(pid);
            }
        }
    }
}

/// Subtracts `cover` from `piece`, appending up to four non-overlapping
/// remaining sub-rectangles to `out`.
pub(super) fn subtract_rect(piece: Rect, cover: Rect, out: &mut Vec<Rect>) {
    let inter = piece.intersection(&cover);
    if inter.is_empty() {
        out.push(piece);
        return;
    }
    let px2 = piece.x.saturating_add(piece.width);
    let py2 = piece.y.saturating_add(piece.height);
    let ix2 = inter.x.saturating_add(inter.width);
    let iy2 = inter.y.saturating_add(inter.height);
    if inter.y > piece.y {
        out.push(Rect::new(piece.x, piece.y, piece.width, inter.y - piece.y));
    }
    if iy2 < py2 {
        out.push(Rect::new(piece.x, iy2, piece.width, py2 - iy2));
    }
    if inter.x > piece.x {
        out.push(Rect::new(piece.x, inter.y, inter.x - piece.x, inter.height));
    }
    if ix2 < px2 {
        out.push(Rect::new(ix2, inter.y, px2 - ix2, inter.height));
    }
}
