//! The draws that are due, run once a turn, and the wait after each.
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
    event_loop::TimerKey,
    model::{ids::SurfaceId, redraw::Redraw},
    redraw::OFFSCREEN_REFRESH_MHZ,
    state::Drawn,
};

impl State {
    /// Runs the draws queued in this turn. The event loop calls it once a
    /// turn, after every event was handled.
    pub(crate) fn run_due_draws(&mut self) {
        // A thread's ask follows the Agent's surface before anything draws.
        self.ask_track_agent_surface();
        for number in self.redraws.take_due() {
            self.draw(number);
        }
    }

    fn draw(&mut self, number: u64) {
        if self
            .outputs()
            .iter()
            .find(|output| output.number == number)
            .map(|output| output.redraw)
            != Some(Redraw::Queued)
        {
            return;
        }
        let draw_start = crate::timing::start();
        let drawn = match self.backend.take() {
            Some(mut backend) => {
                let drawn = backend.draw(self, number);
                self.backend = Some(backend);
                drawn
            }
            None => Drawn::Nothing,
        };
        if drawn != Drawn::Nothing {
            crate::timing::record_draw(draw_start);
        }
        self.redraws.pass_ran();
        if drawn != Drawn::Nothing {
            self.redraws.frame_drawn();
            crate::log::debug!("frame drawn on output {number}, {} in all", self.redraws.frames_drawn());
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
            self.set_timer(Instant::now() + frame, TimerKey::FrameWait(number, draw));
        }
        let shown = self.send_frames(number);
        self.wait_for_presentation(number, &shown);
        if drawn != Drawn::Nothing {
            self.note_first_draws(number, &shown);
        }
        if drawn != Drawn::Flip {
            // No display will say when the frame was shown, either.
            self.present(number, crate::presentation::Shown::now());
        }
        if drawn == Drawn::Sent {
            self.ask_frame_presented(number);
        }
    }

    /// A backend says the display showed the frame it was sent.
    pub fn frame_shown(&mut self, number: u64) {
        self.frame_shown_at(number, crate::presentation::Shown::now());
    }

    /// A backend says the flip in flight will never reach the display, as when
    /// another virtual terminal takes over. Advances the output's lock wait,
    /// discards waiting presentation feedback, and drops queued first-frame
    /// entries without logging them so they log once a real frame shows them.
    pub fn frame_cancelled(&mut self, number: u64) {
        if let Some(output) = self.outputs.iter_mut().find(|output| output.number == number)
            && let Some(draw) = output.flipping.take()
        {
            output.presented = draw;
        }
        self.discard_output_presentation(number);
        self.forget_output_first_draws(number);
        self.wait_over(number, None);
    }

    /// A backend says the display showed the frame it was sent, and when.
    pub(crate) fn frame_shown_at(&mut self, number: u64, shown: crate::presentation::Shown) {
        if shown.flags != 0 {
            crate::timing::record_flip(number, shown.seconds, shown.nanoseconds);
        }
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
                // Defer redraw to end of turn so we do not draw re-entrantly while backend events run.
                output.redraw = Redraw::Queued;
                self.redraws.queue(number);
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
            .window_stack()
            .iter()
            .filter(|window| self.workspace_on_output(number) == window.workspace && !window.minimized)
            .map(|window| window.surface)
            .chain(self.layer_surfaces())
            .filter(|surface| self.surface(*surface).and_then(|s| s.entered.first()) == Some(&number))
            .collect();
        let mut every = Vec::new();
        let pointer_here = self
            .outputs()
            .iter()
            .find(|output| output.number == number)
            .is_some_and(|output| {
                output
                    .rect()
                    .contains(self.pointer_at().0 as i32, self.pointer_at().1 as i32)
            });
        let cursor = self.cursor_surface().filter(|_| pointer_here);
        let icon = self.drag_icon().filter(|_| pointer_here);
        let agent_icons = self.agent_drag_icons_on_output(number);
        for root in shown.into_iter().chain(cursor).chain(icon).chain(agent_icons) {
            for surface in self.surfaces_of_window(root) {
                every.push(surface);
                let Some(state) = self.find_surface_mut(surface) else {
                    continue;
                };
                let callbacks = std::mem::take(&mut state.current.frames);
                let client = state.client;
                if let Some(client) = self.client_mut(client) {
                    for callback in callbacks {
                        client.send(callback, wl_callback::Event::Done { callback_data: time });
                        client.destroy(callback);
                    }
                }
            }
        }
        every
    }

    /// Runs every off-screen workspace frame pass queued in this turn.
    pub(crate) fn run_due_offscreen_draws(&mut self) {
        for workspace in self.redraws.take_offscreen_due() {
            self.draw_offscreen(workspace);
        }
    }

    fn draw_offscreen(&mut self, workspace: u32) {
        if !self.offscreen_allowed(workspace) {
            self.clear_offscreen_workspace(workspace);
            return;
        }
        if self.redraws.offscreen(workspace) != Some(Redraw::Queued) {
            return;
        }
        let active_windows: Vec<SurfaceId> = self
            .window_stack()
            .iter()
            .filter(|w| w.workspace == workspace)
            .map(|w| w.surface)
            .collect();
        let mut driven = Vec::new();
        for surface in active_windows {
            let one_shot = self.redraws.take_nudge(surface);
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
                let Some(state) = self.find_surface_mut(surface) else {
                    continue;
                };
                let callbacks = std::mem::take(&mut state.current.frames);
                let client = state.client;
                if let Some(client) = self.client_mut(client) {
                    for callback in callbacks {
                        client.send(callback, wl_callback::Event::Done { callback_data: time });
                        client.destroy(callback);
                    }
                }
            }
        }
        self.present_offscreen(&every, crate::presentation::Shown::now(), OFFSCREEN_REFRESH_MHZ);
        let draw_seq = self.redraws.offscreen_pass_ran();
        let frame = Duration::from_secs_f64(1_000.0 / f64::from(OFFSCREEN_REFRESH_MHZ));
        if let Some(old_timer) = self.redraws.take_offscreen_timer(workspace) {
            self.cancel_timer(old_timer);
        }
        let timer = self.set_timer(
            Instant::now() + frame,
            TimerKey::OffscreenFrameWait(workspace, draw_seq),
        );
        self.redraws.offscreen_waits(workspace, draw_seq, timer);
    }

    /// One off-screen frame time elapsed on `workspace`: runs another pass only
    /// if something active on that workspace changed meanwhile, else goes idle.
    pub(crate) fn offscreen_wait_over(&mut self, workspace: u32, timer_of_draw: u64) {
        if !self.offscreen_allowed(workspace) {
            self.clear_offscreen_workspace(workspace);
            return;
        }
        let has_active = self.window_stack().iter().any(|w| {
            w.workspace == workspace
                && (self.is_window_offscreen_active(w.surface) || self.redraws.nudged_once(w.surface))
        });
        self.redraws.offscreen_wait_over(workspace, timer_of_draw, has_active);
    }
}
