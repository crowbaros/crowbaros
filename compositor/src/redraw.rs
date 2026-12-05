//! Drawing only when something changed.
//!
//! A still desktop draws no frames and wakes on no timer (ADR 0020). Whatever
//! changes what an output shows calls [`State::queue_redraw`]. Nothing else
//! starts a draw.
//!
//! After a draw the output waits for one frame time before it draws again:
//! for the display to show the frame, or, when nothing went to the display,
//! for a timer of the same length. A client that commits every time it is
//! told a frame was drawn is therefore held to the display's rate, whether or
//! not its commits change anything. The timer runs once and is not set again
//! until the next change. This is the baseline's design, kept as it was.

use std::time::{Duration, Instant};

use fulcrum_wire::protocol::wayland::wl_callback;

use crate::{
    State,
    backend::Drawn,
    event_loop::{TimerId, TimerKey},
    surface::SurfaceId,
};

/// Frame-callback pacing rate for active off-screen workspaces, in millihertz.
/// Independent of any physical display so hidden workspaces (and monitorless
/// Agent workspaces, ADR 0053) progress without spinning.
pub(crate) const OFFSCREEN_REFRESH_MHZ: i32 = 60_000;

/// Where an output is in drawing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Redraw {
    /// Nothing changed since the last frame. Nothing is scheduled.
    #[default]
    Idle,
    /// Something changed, and a draw runs at the end of this turn of the
    /// loop.
    Queued,
    /// A draw ran less than one frame time ago. `again` says something has
    /// changed since.
    Waiting { again: bool },
}

/// Off-screen frame-progression state for one hidden workspace.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct OffscreenRedraw {
    pub(crate) redraw: Redraw,
    /// Monotonic draw sequence from `State::offscreen_draws` matching the
    /// active `OffscreenFrameWait` timer, if any.
    pub(crate) draw_seq: u64,
    /// Active `OffscreenFrameWait` timer handle, cancelled whenever this
    /// workspace entry is cleared or replaced.
    pub(crate) timer: Option<TimerId>,
}

impl State {
    /// Something that this output shows has changed.
    pub fn queue_redraw(&mut self, number: u64) {
        let Some(output) = self.outputs.iter_mut().find(|output| output.number == number) else {
            return;
        };
        match output.redraw {
            Redraw::Idle => {
                output.redraw = Redraw::Queued;
                self.draws_due.push(number);
            }
            Redraw::Queued => {}
            Redraw::Waiting { .. } => output.redraw = Redraw::Waiting { again: true },
        }
    }

    pub fn queue_redraw_all(&mut self) {
        let numbers: Vec<u64> = self.outputs.iter().map(|output| output.number).collect();
        for number in numbers {
            self.queue_redraw(number);
        }
    }

    /// A surface changed: queues the outputs that showed its window or layer
    /// before, and the ones that show it now. Hidden workspaces never wake
    /// physical displays; if the Agent is actively using or waiting on the
    /// window, its hidden workspace queues an off-screen frame pass instead.
    pub(crate) fn queue_redraw_for(&mut self, surface: SurfaceId) {
        let root = self.root_of(surface);
        if self.cursor_surface() == Some(root) || self.drag_icon() == Some(root) {
            // An image that follows the person's pointer changed.
            self.queue_redraw_all();
            return;
        }
        if let Some(drag_window) = self.agent_drag_window_for_icon(root) {
            if let Some(workspace) = self.workspace_of(drag_window) {
                if self.workspace_is_showing(workspace) {
                    self.queue_redraw_all();
                } else if self.is_window_offscreen_active(drag_window) {
                    self.queue_offscreen_redraw(workspace);
                }
            }
            return;
        }
        let toplevel = self.toplevel_of(root).unwrap_or(root);
        if let Some(workspace) = self.workspace_of(toplevel)
            && (!self.workspace_is_showing(workspace) || self.is_window_offscreen_active(toplevel))
        {
            if self.xdg.get(&root).is_some_and(|xdg| xdg.mapped) {
                self.update_outputs_of(root);
            }
            if self.is_window_offscreen_active(toplevel) {
                self.queue_offscreen_redraw(workspace);
            }
            return;
        }
        let before = self
            .surfaces
            .get(&root)
            .map(|surface| surface.entered.clone())
            .unwrap_or_default();
        if self.xdg.get(&root).is_some_and(|xdg| xdg.mapped) || self.layer_rect(root).is_some() {
            self.update_outputs_of(root);
        }
        let now = self
            .surfaces
            .get(&root)
            .map(|surface| surface.entered.clone())
            .unwrap_or_default();
        for output in before.into_iter().chain(now) {
            self.queue_redraw(output);
        }
    }

    /// Runs the draws queued in this turn. The event loop calls it once a
    /// turn, after every event was handled.
    pub(crate) fn run_due_draws(&mut self) {
        // A thread's ask follows the Agent's surface before anything draws.
        self.ask_track_agent_surface();
        for number in std::mem::take(&mut self.draws_due) {
            self.draw(number);
        }
    }

    fn draw(&mut self, number: u64) {
        if self
            .outputs
            .iter()
            .find(|output| output.number == number)
            .map(|output| output.redraw)
            != Some(Redraw::Queued)
        {
            return;
        }
        let drawn = match self.backend.take() {
            Some(mut backend) => {
                let drawn = backend.draw(self, number);
                self.backend = Some(backend);
                drawn
            }
            None => Drawn::Nothing,
        };
        self.draw_passes += 1;
        if drawn != Drawn::Nothing {
            self.frames_drawn += 1;
            crate::log::debug!("frame drawn on output {number}, {} in all", self.frames_drawn);
            self.report();
        }
        let Some(output) = self.outputs.iter_mut().find(|output| output.number == number) else {
            return;
        };
        output.redraw = Redraw::Waiting { again: false };
        output.draws += 1;
        let draw = output.draws;
        match drawn {
            Drawn::Flip => output.flipping = Some(draw),
            Drawn::Sent => {
                output.flipping = None;
                output.presented = draw;
            }
            Drawn::Nothing => {}
        }
        let frame = Duration::from_secs_f64(1_000.0 / f64::from(output.refresh.max(1_000)));
        if drawn != Drawn::Flip {
            // No display will say when this wait is over.
            self.event_loop
                .set_timer(Instant::now() + frame, TimerKey::FrameWait(number, draw));
        }
        let shown = self.send_frames(number);
        self.wait_for_presentation(number, &shown);
        if drawn != Drawn::Flip {
            // No display will say when the frame was shown, either.
            self.present(number, crate::presentation::Shown::now());
        }
        if drawn == Drawn::Sent {
            self.ask_frame_presented(number);
        }
    }

    /// A backend says the display showed the frame it was sent, or that it
    /// never will, as after the session was paused.
    pub fn frame_shown(&mut self, number: u64) {
        self.frame_shown_at(number, crate::presentation::Shown::now());
    }

    /// A backend says the display showed the frame it was sent, and when.
    pub fn frame_shown_at(&mut self, number: u64, shown: crate::presentation::Shown) {
        if let Some(output) = self.outputs.iter_mut().find(|output| output.number == number)
            && let Some(draw) = output.flipping.take()
        {
            output.presented = draw;
            self.ask_frame_presented(number);
        }
        self.present(number, shown);
        self.wait_over(number, None);
    }

    /// The wait after a draw is over. Draws again if something changed
    /// meanwhile.
    pub(crate) fn wait_over(&mut self, number: u64, timer_of_draw: Option<u64>) {
        let Some(output) = self.outputs.iter_mut().find(|output| output.number == number) else {
            return;
        };
        if timer_of_draw.is_some_and(|draw| draw != output.draws) {
            return;
        }
        match output.redraw {
            Redraw::Waiting { again: true } => {
                // At the end of the turn, when the backend is free to draw:
                // this may run while the backend handles its own events.
                output.redraw = Redraw::Queued;
                self.draws_due.push(number);
            }
            Redraw::Waiting { again: false } => output.redraw = Redraw::Idle,
            Redraw::Idle | Redraw::Queued => {}
        }
    }

    /// Tells the clients shown on an output that a frame was drawn, so each
    /// may draw its next. A window on several outputs hears from the first.
    /// Hidden-workspace windows are never driven by a physical output's draws;
    /// active ones progress through [`State::run_due_offscreen_draws`].
    fn send_frames(&mut self, number: u64) -> Vec<SurfaceId> {
        let time = self.start_time.elapsed().as_millis() as u32;
        let shown: Vec<SurfaceId> = self
            .windows
            .iter()
            .filter(|window| self.workspace_on_output(number) == window.workspace)
            .map(|window| window.surface)
            .chain(self.layer_surfaces())
            .filter(|surface| self.surfaces.get(surface).and_then(|s| s.entered.first()) == Some(&number))
            .collect();
        let mut every = Vec::new();
        let pointer_here = self
            .outputs
            .iter()
            .find(|output| output.number == number)
            .is_some_and(|output| output.rect().contains(self.pointer.0 as i32, self.pointer.1 as i32));
        let cursor = self.cursor_surface().filter(|_| pointer_here);
        let icon = self.drag_icon().filter(|_| pointer_here);
        let agent_icons = self.agent_drag_icons_on_output(number);
        for root in shown.into_iter().chain(cursor).chain(icon).chain(agent_icons) {
            for surface in self.surfaces_of_window(root) {
                every.push(surface);
                let Some(state) = self.surfaces.get_mut(&surface) else {
                    continue;
                };
                let callbacks = std::mem::take(&mut state.current.frames);
                let client = state.client;
                if let Some(client) = self.clients.get_mut(&client) {
                    for callback in callbacks {
                        client.send(callback, wl_callback::Event::Done { callback_data: time });
                        client.destroy(callback);
                    }
                }
            }
        }
        every
    }

    /// Cancels any pending off-screen frame-wait timer and removes off-screen
    /// redraw state for `workspace`.
    pub(crate) fn clear_offscreen_workspace(&mut self, workspace: u32) {
        if let Some(entry) = self.offscreen_redraw.remove(&workspace)
            && let Some(timer) = entry.timer
        {
            self.event_loop.cancel_timer(timer);
        }
        self.offscreen_draws_due.retain(|&ws| ws != workspace);
    }

    /// Cancels all pending off-screen frame-wait timers and clears all
    /// off-screen redraw state.
    pub(crate) fn clear_all_offscreen_redraws(&mut self) {
        let entries = std::mem::take(&mut self.offscreen_redraw);
        for (_, entry) in entries {
            if let Some(timer) = entry.timer {
                self.event_loop.cancel_timer(timer);
            }
        }
        self.offscreen_draws_due.clear();
        self.offscreen_one_shot.clear();
    }

    /// Whether a workspace's windows may progress off screen: a hidden one
    /// while the desktop is unlocked, and while it is locked, any that holds
    /// a thread's own window, whose work goes on (ADR 0046).
    fn offscreen_allowed(&self, workspace: u32) -> bool {
        if self.locked() {
            return self
                .windows
                .iter()
                .any(|window| window.workspace == workspace && window.thread.is_some());
        }
        !self.workspace_is_showing(workspace)
            || self.windows.iter().any(|window| {
                window.workspace == workspace
                    && (self.is_window_offscreen_active(window.surface)
                        || (self.offscreen_one_shot.contains(&window.surface) && !self.window_is_shown(window.surface)))
            })
    }

    /// Queues an off-screen frame pass for a hidden workspace that has active
    /// Agent capture or input. Never wakes a physical display.
    pub(crate) fn queue_offscreen_redraw(&mut self, workspace: u32) {
        if !self.offscreen_allowed(workspace) {
            return;
        }
        let entry = self.offscreen_redraw.entry(workspace).or_default();
        match entry.redraw {
            Redraw::Idle => {
                entry.redraw = Redraw::Queued;
                self.offscreen_draws_due.push(workspace);
            }
            Redraw::Queued => {}
            Redraw::Waiting { .. } => entry.redraw = Redraw::Waiting { again: true },
        }
    }

    /// Runs every off-screen workspace frame pass queued in this turn.
    pub(crate) fn run_due_offscreen_draws(&mut self) {
        for workspace in std::mem::take(&mut self.offscreen_draws_due) {
            self.draw_offscreen(workspace);
        }
    }

    fn draw_offscreen(&mut self, workspace: u32) {
        if !self.offscreen_allowed(workspace) {
            self.clear_offscreen_workspace(workspace);
            return;
        }
        if self.offscreen_redraw.get(&workspace).map(|o| o.redraw) != Some(Redraw::Queued) {
            return;
        }
        let active_windows: Vec<SurfaceId> = self
            .windows
            .iter()
            .filter(|w| w.workspace == workspace)
            .map(|w| w.surface)
            .collect();
        let mut driven = Vec::new();
        for surface in active_windows {
            let one_shot = self.offscreen_one_shot.remove(&surface);
            if self.is_window_offscreen_active(surface) || one_shot {
                driven.push(surface);
            }
        }
        if driven.is_empty() {
            self.clear_offscreen_workspace(workspace);
            return;
        }
        let time = self.start_time.elapsed().as_millis() as u32;
        let agent_icons = self.agent_drag_icons_on_workspace(workspace);
        let mut every = Vec::new();
        for root in driven.into_iter().chain(agent_icons) {
            for surface in self.surfaces_of_window(root) {
                every.push(surface);
                let Some(state) = self.surfaces.get_mut(&surface) else {
                    continue;
                };
                let callbacks = std::mem::take(&mut state.current.frames);
                let client = state.client;
                if let Some(client) = self.clients.get_mut(&client) {
                    for callback in callbacks {
                        client.send(callback, wl_callback::Event::Done { callback_data: time });
                        client.destroy(callback);
                    }
                }
            }
        }
        self.present_offscreen(&every, crate::presentation::Shown::now(), OFFSCREEN_REFRESH_MHZ);
        self.offscreen_draws += 1;
        let draw_seq = self.offscreen_draws;
        let frame = Duration::from_secs_f64(1_000.0 / f64::from(OFFSCREEN_REFRESH_MHZ));
        if let Some(old_timer) = self.offscreen_redraw.get_mut(&workspace).and_then(|e| e.timer.take()) {
            self.event_loop.cancel_timer(old_timer);
        }
        let timer = self.event_loop.set_timer(
            Instant::now() + frame,
            TimerKey::OffscreenFrameWait(workspace, draw_seq),
        );
        let entry = self.offscreen_redraw.entry(workspace).or_default();
        entry.redraw = Redraw::Waiting { again: false };
        entry.draw_seq = draw_seq;
        entry.timer = Some(timer);
    }

    /// One off-screen frame time elapsed on `workspace`: runs another pass only
    /// if something active on that workspace changed meanwhile, else goes idle.
    pub(crate) fn offscreen_wait_over(&mut self, workspace: u32, timer_of_draw: u64) {
        if !self.offscreen_allowed(workspace) {
            self.clear_offscreen_workspace(workspace);
            return;
        }
        let has_active = self.windows.iter().any(|w| {
            w.workspace == workspace
                && (self.is_window_offscreen_active(w.surface) || self.offscreen_one_shot.contains(&w.surface))
        });
        let Some(entry) = self.offscreen_redraw.get_mut(&workspace) else {
            return;
        };
        if entry.draw_seq != timer_of_draw {
            return;
        }
        entry.timer = None;
        match entry.redraw {
            Redraw::Waiting { again: true } if has_active => {
                entry.redraw = Redraw::Queued;
                self.offscreen_draws_due.push(workspace);
            }
            Redraw::Waiting { .. } => {
                self.offscreen_redraw.remove(&workspace);
            }
            Redraw::Idle | Redraw::Queued => {}
        }
    }

    /// Frames that reached a display, and times the compositor looked for
    /// something to draw. On a still desktop neither moves.
    pub fn drawing(&self) -> (u64, u64) {
        (self.frames_drawn, self.draw_passes)
    }

    /// Off-screen workspace frame passes that have run (for tests).
    #[doc(hidden)]
    pub fn offscreen_draws(&self) -> u64 {
        self.offscreen_draws
    }
}
