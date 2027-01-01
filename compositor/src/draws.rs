//! The draws that are due, run once a turn, and the wait after each.
//!
//! On a display that reports paced vertical blanks, changes hold off until an
//! adaptive margin before the next blank so client commits land in the
//! upcoming refresh instead of waiting an extra one. When the deadline has
//! already passed, or on backends that report no paced blank, draws run at the
//! end of the turn. After a draw that sends a frame to the display, the output
//! waits for the display to show the frame, or, on a backend without page
//! flips, for a timer of one frame time. When a draw finds nothing to show,
//! the output returns to `Idle` at once so a real change is not held back,
//! while a single per-output `FrameWait` timer holds any due frame callbacks
//! and presentation feedback until one frame time passes or a real draw
//! answers them first.

use std::time::{Duration, Instant};

use fulcrum_wire::protocol::wayland::wl_callback;

use crate::{
    State,
    event_loop::{TimerId, TimerKey},
    model::{
        ids::{ClientId, SurfaceId},
        redraw::{FlipPacingOutcome, Redraw, monotonic_ns, output_period_ns},
    },
    redraw::OFFSCREEN_REFRESH_MHZ,
    state::Drawn,
};

impl State {
    /// Render-late deadline reached for `number`: queues the draw for the end
    /// of this turn when the timer still matches the active schedule.
    pub(crate) fn draw_deadline(&mut self, number: u64, generation: u64) {
        let Some(timer) = self.redraws.deadline_timer(number, generation) else {
            return;
        };
        if self.timer_is_set(timer) {
            return;
        }
        self.redraws.consume_deadline(number);
        if let Some(output) = self.outputs.iter_mut().find(|output| output.number == number)
            && output.redraw == Redraw::Scheduled
        {
            output.redraw = Redraw::Queued;
            self.redraws.queue(number);
        }
    }

    /// Runs the draws queued in this turn. The event loop calls it once a
    /// turn, after every event was handled.
    pub(crate) fn run_due_draws(&mut self) {
        // A thread's ask follows the Agent's surface before anything draws.
        self.ask_track_agent_surface();
        self.identity_check_track();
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
        let deferred_target = self.redraws.take_queued_target_blank(number);
        let draw_started = Instant::now();
        let draw_start = crate::timing::start();
        let drawn = match self.backend.take() {
            Some(mut backend) => {
                let drawn = backend.draw(self, number);
                self.backend = Some(backend);
                drawn
            }
            None => Drawn::Nothing,
        };
        let draw_elapsed_ns = u64::try_from(draw_started.elapsed().as_nanos()).unwrap_or(u64::MAX);
        let submitted_ns = monotonic_ns();
        if drawn != Drawn::Nothing {
            crate::timing::record_draw(draw_start);
        }
        self.redraws.pass_ran();
        if drawn == Drawn::Nothing {
            let Some(output) = self.outputs.iter_mut().find(|output| output.number == number) else {
                return;
            };
            output.redraw = Redraw::Idle;
            let draw = output.draws;
            let frame = Duration::from_secs_f64(1_000.0 / f64::from(output.refresh.max(1_000)));
            if self.redraws.take_nothing_due(number) {
                self.answer_nothing_callbacks(number);
            } else if !self
                .redraws
                .nothing_timer(number)
                .is_some_and(|id| self.timer_is_set(id))
                && self.output_has_pending_callbacks(number)
            {
                let timer = self.set_timer(Instant::now() + frame, TimerKey::FrameWait(number, draw));
                self.redraws.set_nothing_timer(number, timer);
            }
            return;
        }
        self.redraws.frame_drawn();
        crate::log::debug!("frame drawn on output {number}, {} in all", self.redraws.frames_drawn());
        self.report();
        if let Some(timer) = self.redraws.forget_nothing(number) {
            self.cancel_timer(timer);
        }
        if drawn == Drawn::Sent
            && let Some(timer) = self.redraws.clear_pacing(number, None)
        {
            self.cancel_timer(timer);
        }
        let Some(output) = self.outputs.iter_mut().find(|output| output.number == number) else {
            return;
        };
        output.redraw = Redraw::Waiting { again: false };
        output.draws += 1;
        let draw = output.draws;
        let is_flip = matches!(drawn, Drawn::Flip | Drawn::CursorFlip);
        match drawn {
            Drawn::Flip | Drawn::CursorFlip => {
                output.flipping = Some(draw);
                self.redraws.record_flip_submitted(
                    number,
                    draw_elapsed_ns,
                    submitted_ns,
                    deferred_target,
                    drawn == Drawn::Flip,
                );
            }
            Drawn::Sent => {
                output.flipping = None;
                output.presented = draw;
            }
            Drawn::Nothing => {}
        }
        let frame = Duration::from_secs_f64(1_000.0 / f64::from(output.refresh.max(1_000)));
        if !is_flip {
            // No display will say when this wait is over.
            self.set_timer(Instant::now() + frame, TimerKey::FrameWait(number, draw));
        }
        let shown = self.send_frames(number);
        self.wait_for_presentation(number, &shown);
        self.note_first_draws(number, &shown);
        if !is_flip {
            // No display will say when the frame was shown, either.
            self.present(number, crate::presentation::Shown::now());
        }
        if drawn == Drawn::Sent {
            self.ask_frame_presented(number);
        }
    }

    pub(crate) fn clear_output_redraw(&mut self, number: u64) {
        for timer in self.redraws.forget_output(number) {
            self.cancel_timer(timer);
        }
    }

    pub(crate) fn output_is_paced(&self, number: u64) -> bool {
        self.redraws.output_is_paced(number)
    }

    pub(crate) fn record_gpu_frame_finished(
        &mut self,
        output: Option<u64>,
        draw_started: Instant,
        fence_created: Option<Instant>,
    ) {
        crate::timing::record_gpu_fence_wait(fence_created);
        if let Some(output) = output {
            let total_ns = u64::try_from(draw_started.elapsed().as_nanos()).unwrap_or(u64::MAX);
            self.redraws.update_gpu_draw_duration(output, total_ns);
        }
    }

    fn cancel_pacing_timer_and_promote_scheduled(&mut self, number: u64, timer: Option<TimerId>) {
        if let Some(timer) = timer {
            self.cancel_timer(timer);
        }
        if let Some(output) = self.outputs.iter_mut().find(|output| output.number == number)
            && output.redraw == Redraw::Scheduled
        {
            output.redraw = Redraw::Queued;
            self.redraws.queue(number);
        }
    }

    pub(crate) fn clear_output_pacing_phase(&mut self, number: u64) {
        let timer = self.redraws.clear_pacing_phase(number);
        self.cancel_pacing_timer_and_promote_scheduled(number, timer);
    }

    pub(crate) fn reset_output_pacing(&mut self, number: u64) {
        let flipping = self
            .outputs
            .iter()
            .find(|output| output.number == number)
            .and_then(|output| output.flipping);
        let timer = self.redraws.clear_pacing(number, flipping);
        self.cancel_pacing_timer_and_promote_scheduled(number, timer);
    }

    /// A backend says the display showed the frame it was sent.
    pub fn frame_shown(&mut self, number: u64) {
        self.frame_shown_at(number, crate::presentation::Shown::now(), false);
    }

    /// A backend says the flip in flight will never reach the display, as when
    /// another virtual terminal takes over. Advances the output's lock wait,
    /// discards waiting presentation feedback, and drops queued first-frame
    /// entries without logging them so they log once a real frame shows them.
    pub fn frame_cancelled(&mut self, number: u64) {
        self.clear_output_pacing_phase(number);
        if let Some(output) = self.outputs.iter_mut().find(|output| output.number == number)
            && let Some(draw) = output.flipping.take()
        {
            output.presented = draw;
        }
        self.discard_output_presentation(number);
        self.forget_output_first_draws(number);
        self.wait_over(number, None);
    }

    pub(crate) fn frame_shown_at(&mut self, number: u64, shown: crate::presentation::Shown, pace: bool) {
        if shown.flags != 0 {
            crate::timing::record_flip(number, shown.seconds, shown.nanoseconds);
        }
        let info = self
            .outputs
            .iter()
            .find(|output| output.number == number)
            .map(|output| (output.refresh, output.flipping));
        if let Some((refresh, flipping)) = info {
            let suppressed = self.redraws.take_suppressed_flip_pacing(number, flipping);
            let flip_ns = shown
                .seconds
                .saturating_mul(1_000_000_000)
                .saturating_add(u64::from(shown.nanoseconds));
            if !suppressed && pace && shown.flags != 0 && flip_ns > 0 {
                if let FlipPacingOutcome::Disarmed(timer) =
                    self.redraws
                        .record_flip_completed(number, flip_ns, output_period_ns(refresh), shown.sequence != 0)
                {
                    self.cancel_pacing_timer_and_promote_scheduled(number, timer);
                }
            } else if !suppressed {
                let timer = self.redraws.clear_pacing(number, None);
                self.cancel_pacing_timer_and_promote_scheduled(number, timer);
            }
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

    /// The wait after a draw is over. Schedules another draw if something
    /// changed meanwhile, or answers callbacks held after a draw that changed
    /// nothing.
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
                output.redraw = Redraw::Idle;
                self.queue_redraw(number);
                return;
            }
            Redraw::Waiting { again: false } => {
                output.redraw = Redraw::Idle;
                return;
            }
            Redraw::Idle | Redraw::Scheduled | Redraw::Queued => {}
        }
        let redraw = output.redraw;
        let expired = timer_of_draw.is_some()
            && self
                .redraws
                .nothing_timer(number)
                .is_some_and(|id| !self.timer_is_set(id));
        if !expired {
            return;
        }
        self.redraws.take_nothing_timer(number);
        match redraw {
            Redraw::Idle => self.answer_nothing_callbacks(number),
            Redraw::Scheduled | Redraw::Queued => self.redraws.mark_nothing_due(number),
            Redraw::Waiting { .. } => {}
        }
    }

    fn answer_nothing_callbacks(&mut self, number: u64) {
        let shown = self.send_frames(number);
        self.wait_for_presentation(number, &shown);
        self.present(number, crate::presentation::Shown::now());
    }

    fn shown_surfaces(&self, number: u64) -> Vec<SurfaceId> {
        let roots: Vec<SurfaceId> = self
            .window_stack()
            .iter()
            .filter(|window| self.workspace_on_output(number) == window.workspace && !window.minimized)
            .map(|window| window.surface)
            .chain(self.layer_surfaces())
            .filter(|surface| self.surface(*surface).and_then(|s| s.entered.first()) == Some(&number))
            .chain(self.idle_view(number))
            .collect();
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
        let mut every = Vec::new();
        for root in roots.into_iter().chain(cursor).chain(icon).chain(agent_icons) {
            every.extend(self.surfaces_of_window(root));
        }
        every
    }

    fn output_has_pending_callbacks(&self, number: u64) -> bool {
        self.shown_surfaces(number).into_iter().any(|surface| {
            self.surface(surface)
                .is_some_and(|s| !s.current.frames.is_empty() || !s.current.presentation.is_empty())
        })
    }

    /// Tells the clients shown on an output that a frame was drawn, so each
    /// may draw its next. A window on several outputs hears from the first.
    /// Hidden-workspace windows are never driven by a physical output's draws;
    /// active ones progress through [`State::run_due_offscreen_draws`].
    fn send_frames(&mut self, number: u64) -> Vec<SurfaceId> {
        let every = self.shown_surfaces(number);
        self.answer_frames(&every);
        every
    }

    /// Answers every frame callback that a surface being unmapped waits for,
    /// with those of its subsurfaces and popups and of commits still held.
    /// No draw will, and a client whose driver waits for one before its next
    /// frame would hang when it maps the surface again.
    pub(crate) fn answer_unmapped_frames(&mut self, surface: SurfaceId) {
        let hidden = self.surfaces_of_window(surface);
        self.answer_frames(&hidden);
        for surface in hidden {
            let Some(state) = self.find_surface_mut(surface) else {
                continue;
            };
            let client = state.client;
            let mut waiting = Vec::new();
            if let Some(cached) = state.cached.as_mut() {
                waiting.append(&mut cached.frames);
            }
            if let Some(held) = self.explicit_sync.held.get_mut(&surface) {
                waiting.append(&mut held.state.frames);
            }
            self.answer_callbacks(client, waiting);
        }
    }

    fn answer_frames(&mut self, surfaces: &[SurfaceId]) {
        for &surface in surfaces {
            if let Some(state) = self.find_surface_mut(surface) {
                let (client, callbacks) = (state.client, std::mem::take(&mut state.current.frames));
                self.answer_callbacks(client, callbacks);
            }
        }
    }

    pub(crate) fn answer_callbacks(&mut self, client: ClientId, callbacks: Vec<u32>) {
        let time = self.start_time.elapsed().as_millis() as u32;
        if let Some(client) = self.client_mut(client) {
            for callback in callbacks {
                client.send(callback, wl_callback::Event::Done { callback_data: time });
                client.destroy(callback);
            }
        }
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
        let agent_icons = self.agent_drag_icons_on_workspace(workspace);
        let mut every = Vec::new();
        for root in driven.into_iter().chain(agent_icons) {
            every.extend(self.surfaces_of_window(root));
        }
        self.answer_frames(&every);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::redraw::monotonic_ns, presentation::Shown, state::Backend};

    struct FixedBackend(Drawn);

    impl Backend for FixedBackend {
        fn draw(&mut self, _state: &State, _output: u64) -> Drawn {
            self.0
        }
    }

    fn shown_flip_at(ns: u64, sequence: u32) -> Shown {
        let seconds = u32::try_from(ns / 1_000_000_000).unwrap_or(u32::MAX);
        let microseconds = ((ns % 1_000_000_000) / 1_000) as u32;
        Shown::flip(seconds, microseconds, sequence)
    }

    fn shown_now_flip(sequence: u32) -> Shown {
        shown_flip_at(monotonic_ns(), sequence)
    }

    fn complete_flip(state: &mut State, output: u64, submitted_ns: u64, flip_ns: u64, sequence: u32) {
        state.run_due_draws();
        state.redraws.set_pending_flip_submitted_for_test(output, submitted_ns);
        state.frame_shown_at(output, shown_flip_at(flip_ns, sequence), true);
    }

    #[test]
    fn unpaced_flips_and_zero_sequence_draw_immediately_while_paced_flips_schedule() {
        let mut state = State::new().unwrap();
        let output = state.add_output("TEST-1", (800, 600), 10_000);
        state.set_backend(FixedBackend(Drawn::Flip));
        state.run_due_draws();

        state.frame_shown_at(output, shown_now_flip(0), true);
        state.queue_redraw(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Queued);
        state.run_due_draws();

        state.frame_shown_at(output, shown_now_flip(1), false);
        state.queue_redraw(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Queued);
        state.run_due_draws();

        state.frame_shown_at(output, shown_now_flip(2), true);
        state.queue_redraw(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Scheduled);
        assert!(state.redraws.deadline_timer(output, 1).is_some());

        state.queue_redraw(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Scheduled);
        assert!(state.redraws.deadline_timer(output, 1).is_some());
        assert!(state.redraws.deadline_timer(output, 2).is_none());
    }

    /// The timer's time is bounded by the clocks read around the call, so the
    /// bounds hold however long the call takes.
    #[test]
    fn a_paced_draws_timer_runs_out_at_the_planned_deadline() {
        const ONE_HZ: i32 = 1_000;
        let mut state = State::new().unwrap();
        let output = state.add_output("TEST-1", (800, 600), ONE_HZ);
        state.set_backend(FixedBackend(Drawn::Flip));
        state.run_due_draws();
        state.frame_shown_at(output, shown_now_flip(1), true);

        let before_ns = monotonic_ns();
        let before = Instant::now();
        let (deadline_ns, _) = state
            .redraws
            .plan_deadline(output, output_period_ns(ONE_HZ), before_ns)
            .unwrap();
        state.queue_redraw(output);
        let after_ns = monotonic_ns();

        assert_eq!(state.outputs()[0].redraw, Redraw::Scheduled);
        let timer = state.redraws.deadline_timer(output, 1).unwrap();
        let due = state.event_loop.timer_due_for_test(timer).unwrap();
        let earliest = before + Duration::from_nanos(deadline_ns.saturating_sub(after_ns));
        let latest = before + Duration::from_nanos(deadline_ns - before_ns);
        assert!(due >= earliest, "the timer runs out before the deadline");
        assert!(due <= latest, "the timer runs out after the deadline");
    }

    #[test]
    fn a_draw_that_changes_nothing_leaves_the_output_free_for_the_next_change() {
        let mut state = State::new().unwrap();
        let output = state.add_output("TEST-1", (800, 600), 10_000);
        state.set_backend(FixedBackend(Drawn::Flip));
        state.run_due_draws();
        state.frame_shown_at(output, shown_now_flip(0), true);

        state.set_backend(FixedBackend(Drawn::Nothing));
        state.queue_redraw(output);
        state.run_due_draws();
        assert_eq!(state.outputs()[0].redraw, Redraw::Idle);

        state.set_backend(FixedBackend(Drawn::Flip));
        state.queue_redraw(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Queued);
        state.run_due_draws();
        assert_eq!(state.outputs()[0].redraw, Redraw::Waiting { again: false });
    }

    #[test]
    fn a_refused_fence_commit_redraws_once_even_without_new_damage() {
        let mut state = State::new().unwrap();
        let number = state.add_output("TEST-1", (800, 600), 60_000);
        state.set_backend(FixedBackend(Drawn::Flip));
        state.run_due_draws();
        assert_eq!(state.outputs()[0].redraw, Redraw::Waiting { again: false });
        state.frame_cancelled(number);
        state.schedule_frame_retry(number);
        let timer = state.outputs()[0].frame_retry.unwrap();
        assert!(state.timer_is_set(timer));
        assert_eq!(state.outputs()[0].redraw, Redraw::Idle);
        state.cancel_timer(timer);
        state.retry_frame(number);
        assert_eq!(state.outputs()[0].redraw, Redraw::Queued);
        state.run_due_draws();
        state.frame_cancelled(number);
        state.schedule_frame_retry(number);
        assert_eq!(state.outputs()[0].frame_retry, Some(timer));
        assert!(!state.timer_is_set(timer));
        assert_eq!(state.outputs()[0].redraw, Redraw::Idle);
        state.queue_redraw(number);
        state.run_due_draws();
        state.output_mode_shown(number);
        state.frame_shown(number);
        assert!(state.outputs()[0].frame_retry.is_none());
        state.schedule_frame_retry(number);
        let next = state.outputs()[0].frame_retry.unwrap();
        assert!(state.timer_is_set(next));
        state.remove_output(number);
        assert!(!state.timer_is_set(next));
    }

    #[test]
    fn frame_cancelled_and_mode_change_promote_scheduled_redraw_to_queued() {
        let mut state = State::new().unwrap();
        let output = state.add_output("TEST-1", (800, 600), 10_000);
        state.set_backend(FixedBackend(Drawn::Flip));
        state.run_due_draws();

        state.frame_shown_at(output, shown_now_flip(1), true);
        state.queue_redraw(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Scheduled);
        state.frame_cancelled(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Queued);
        state.run_due_draws();

        state.frame_shown_at(output, shown_now_flip(2), true);
        state.queue_redraw(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Scheduled);
        state.set_output_mode(output, (1280, 720, 12_000), None);
        assert_eq!(state.outputs()[0].redraw, Redraw::Queued);
    }

    #[test]
    fn stale_draw_deadline_generation_is_ignored_after_reschedule() {
        let mut state = State::new().unwrap();
        let output = state.add_output("TEST-1", (800, 600), 10_000);
        state.set_backend(FixedBackend(Drawn::Flip));
        state.run_due_draws();

        state.frame_shown_at(output, shown_now_flip(1), true);
        state.queue_redraw(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Scheduled);
        assert!(state.redraws.deadline_timer(output, 1).is_some());

        state.clear_output_pacing_phase(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Queued);
        state.run_due_draws();
        state.frame_shown_at(output, shown_now_flip(2), true);
        state.queue_redraw(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Scheduled);
        assert!(state.redraws.deadline_timer(output, 2).is_some());

        state.draw_deadline(output, 1);
        assert_eq!(state.outputs()[0].redraw, Redraw::Scheduled);
        assert!(state.redraws.deadline_timer(output, 2).is_some());
    }

    #[test]
    fn old_mode_in_flight_flip_does_not_re_enable_pacing_after_mode_change() {
        let mut state = State::new().unwrap();
        let output = state.add_output("TEST-1", (800, 600), 10_000);
        state.set_backend(FixedBackend(Drawn::Flip));
        state.run_due_draws();
        assert_eq!(state.outputs()[0].flipping, Some(1));

        state.set_output_mode(output, (1280, 720, 12_000), None);
        state.frame_shown_at(output, shown_now_flip(1), true);
        assert_eq!(state.outputs()[0].redraw, Redraw::Queued);
        state.run_due_draws();
        assert_eq!(state.outputs()[0].flipping, Some(2));

        state.frame_shown_at(output, shown_now_flip(2), true);
        state.queue_redraw(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Scheduled);
    }

    #[test]
    fn nothing_timer_expiring_while_scheduled_marks_due_and_finishes_on_nothing_draw() {
        let mut state = State::new().unwrap();
        let output = state.add_output("TEST-1", (800, 600), 10_000);
        state.set_backend(FixedBackend(Drawn::Flip));
        state.run_due_draws();
        state.frame_shown_at(output, shown_now_flip(1), true);

        let draw = state.outputs()[0].draws;
        let expired_timer = state.set_timer(Instant::now(), TimerKey::FrameWait(output, draw));
        state.cancel_timer(expired_timer);
        state.redraws.set_nothing_timer(output, expired_timer);

        state.queue_redraw(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Scheduled);

        state.wait_over(output, Some(draw));
        assert!(state.redraws.nothing_timer(output).is_none());
        assert_eq!(state.outputs()[0].redraw, Redraw::Scheduled);

        state.set_backend(FixedBackend(Drawn::Nothing));
        let deadline_timer = state.redraws.deadline_timer(output, 1).expect("deadline timer");
        state.cancel_timer(deadline_timer);
        state.draw_deadline(output, 1);
        assert_eq!(state.outputs()[0].redraw, Redraw::Queued);
        state.run_due_draws();
        assert_eq!(state.outputs()[0].redraw, Redraw::Idle);
        assert!(state.redraws.nothing_timer(output).is_none());
        assert!(!state.redraws.take_nothing_due(output));
    }

    #[test]
    fn zero_sequence_paced_intervals_engage_render_late_after_confirmation() {
        let mut state = State::new().unwrap();
        let output = state.add_output("TEST-1", (800, 600), 10_000);
        state.set_backend(FixedBackend(Drawn::Flip));
        let period = output_period_ns(10_000);
        let mut t = monotonic_ns().saturating_sub(3 * period);

        complete_flip(&mut state, output, t - 80_000_000, t, 0);
        state.queue_redraw(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Queued);

        for _ in 0..2 {
            t += period;
            complete_flip(&mut state, output, t - 80_000_000, t, 0);
            state.queue_redraw(output);
            assert_eq!(state.outputs()[0].redraw, Redraw::Queued);
        }

        t += period;
        complete_flip(&mut state, output, t - 80_000_000, t, 0);
        state.queue_redraw(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Scheduled);
    }

    #[test]
    fn zero_sequence_unpaced_virtio_intervals_stay_immediate_even_after_idle_gaps() {
        let mut state = State::new().unwrap();
        let output = state.add_output("TEST-1", (800, 600), 10_000);
        state.set_backend(FixedBackend(Drawn::Flip));
        let period = output_period_ns(10_000);
        let mut t = monotonic_ns().saturating_sub(1_600_000_000);

        complete_flip(&mut state, output, t - 2_400_000, t, 0);
        state.queue_redraw(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Queued);

        t += 500_000_000;
        complete_flip(&mut state, output, t - 2_400_000, t, 0);
        state.queue_redraw(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Queued);

        for _ in 0..5 {
            t += 2_400_000;
            complete_flip(&mut state, output, t - 2_400_000, t, 0);
            state.queue_redraw(output);
            assert_eq!(state.outputs()[0].redraw, Redraw::Queued);
        }

        t += 500_000_000;
        complete_flip(&mut state, output, t - 2_400_000, t, 0);
        state.queue_redraw(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Queued);

        for _ in 0..5 {
            t += period;
            complete_flip(&mut state, output, t - 2_400_000, t, 0);
            state.queue_redraw(output);
            assert_eq!(state.outputs()[0].redraw, Redraw::Queued);
        }
    }

    #[test]
    fn zero_sequence_fast_unpaced_flip_disarms_pacing_and_promotes_scheduled() {
        let mut state = State::new().unwrap();
        let output = state.add_output("TEST-1", (800, 600), 10_000);
        state.set_backend(FixedBackend(Drawn::Flip));
        let period = output_period_ns(10_000);
        let mut t = monotonic_ns().saturating_sub(3 * period);

        complete_flip(&mut state, output, t - 80_000_000, t, 0);
        for _ in 0..3 {
            state.queue_redraw(output);
            t += period;
            complete_flip(&mut state, output, t - 80_000_000, t, 0);
        }

        state.queue_redraw(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Scheduled);
        let timer = state.redraws.deadline_timer(output, 1).expect("deadline timer");
        assert!(state.timer_is_set(timer));

        t += 2_400_000;
        state.frame_shown_at(output, shown_flip_at(t, 0), true);
        assert!(!state.timer_is_set(timer));
        assert_eq!(state.outputs()[0].redraw, Redraw::Queued);

        t += period;
        complete_flip(&mut state, output, t - 80_000_000, t, 0);
        state.queue_redraw(output);
        assert_eq!(state.outputs()[0].redraw, Redraw::Queued);
    }

    #[test]
    fn async_gpu_fence_backend_keeps_loop_responsive_and_defers_buffer_release() {
        use std::{
            os::{
                fd::{AsFd, OwnedFd},
                unix::net::UnixStream,
            },
            rc::Rc,
        };

        use fulcrum_wire::socket::Connection;
        use rustix::event::{EventfdFlags, eventfd};

        use crate::{
            client::Client,
            identity::Identity,
            model::{
                shm::{Buffer, Source},
                surface::{Content, Current, GpuContent, Pending, Role, ShownState, Surface},
            },
        };

        let Some(gles) = fulcrum_sys::skip::surfaceless_gles() else {
            return;
        };
        let texture = Rc::new(gles.upload(4, 4, &[0xff10_2030; 16]).unwrap());

        struct AsyncFenceBackend {
            surface: SurfaceId,
            fence: Option<OwnedFd>,
            sampled: Vec<Rc<GpuContent>>,
            committed: bool,
        }

        impl Backend for AsyncFenceBackend {
            fn draw(&mut self, state: &State, _output: u64) -> Drawn {
                if let Some(surface) = state.surface(self.surface)
                    && let Some(Content::Gpu(gpu)) = &surface.current.content
                {
                    self.sampled.push(gpu.clone());
                }
                if let Some(fence) = self.fence.as_ref() {
                    state.watch(fence.as_fd(), 9001).unwrap();
                }
                Drawn::Flip
            }

            fn ready(&mut self, state: &mut State, source: u64) {
                if source != 9001 {
                    return;
                }
                if let Some(fence) = self.fence.take() {
                    state.unwatch(fence.as_fd());
                }
                let sampled = std::mem::take(&mut self.sampled);
                state.release_gpu_content(sampled);
                self.committed = true;
            }
        }

        let mut state = State::new().unwrap();
        let output = state.add_output("TEST-1", (800, 600), 60_000);
        let (server, peer) = UnixStream::pair().unwrap();
        state.clients.insert(1, Client::new(1, server, Identity::App).unwrap());
        let mut peer = Connection::new(peer).unwrap();

        let buffer_id = state.next_resource();
        let wl_buffer_obj = 77u32;
        state.buffers.insert(
            buffer_id,
            Buffer::new(
                1,
                wl_buffer_obj,
                Source::Gpu {
                    texture,
                    fourcc: fulcrum_sys::drm::FORMAT_XRGB8888,
                    modifier: 0,
                    capture_target: None,
                    dmabuf_fds: Vec::new(),
                },
                0,
                (4, 4),
                16,
                crate::image::format::XRGB8888,
            ),
        );
        let content = state.take_content(buffer_id, None, &mut None).unwrap();
        let surface_id = state.next_resource();
        state.surfaces.insert(
            surface_id,
            Surface {
                client: 1,
                object: 11,
                pending: Pending::default(),
                cached: None,
                current: Current {
                    content: Some(content),
                    ..Default::default()
                },
                role: Role::None,
                parent: None,
                stack: vec![surface_id],
                pending_stack: None,
                position: (0, 0),
                pending_position: None,
                sync: true,
                commits: 1,
                entered: vec![output],
                viewport: None,
                fractional_scale: None,
                fractional_sent: 0,
                kde_client_frame: None,
                syncobj: None,
                shown: ShownState::Never,
                first_counted_commit: None,
            },
        );

        let fence = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).unwrap();
        let trigger = fence.try_clone().unwrap();
        state.set_backend(AsyncFenceBackend {
            surface: surface_id,
            fence: Some(fence),
            sampled: Vec::new(),
            committed: false,
        });

        state.run_due_draws();
        assert_eq!(state.outputs()[0].redraw, Redraw::Waiting { again: false });

        let replaced = state.surfaces.get_mut(&surface_id).unwrap().current.content.take();
        state.let_go(replaced);

        let remote = state.remote();
        let handled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mark = handled.clone();
        remote.send(Box::new(move |_| {
            mark.store(true, std::sync::atomic::Ordering::SeqCst);
        }));
        state.turn(Some(Duration::from_millis(20))).unwrap();
        assert!(handled.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(state.buffers[&buffer_id].held, 1);
        assert_eq!(peer.fill().unwrap(), 0);

        rustix::io::write(&trigger, &1u64.to_ne_bytes()).unwrap();
        state.turn(Some(Duration::from_millis(50))).unwrap();
        assert_eq!(state.buffers[&buffer_id].held, 0);
        assert!(peer.fill().unwrap() > 0);
        let msg = peer.next_message().unwrap().expect("wl_buffer.release event");
        assert_eq!(msg.header.object, wl_buffer_obj);
        assert_eq!(msg.header.opcode, 0);
    }
}
