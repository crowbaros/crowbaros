use std::time::{Duration, Instant};

use fulcrum_sys::xkb::KeyStroke;

use super::*;
use crate::{
    State,
    event_loop::TimerKey,
    model::{
        agent_input::{GlideFinish, PacedAction, PacedTarget, PendingInputWait, PendingPacedOp},
        agent_ops::AgentOpReplyTarget,
        ids::SurfaceId,
        trees::{Receiver, TreeAct, TreeTarget},
    },
};

const NO_LONGER_SHARED: &str = "window is no longer shared for use with this thread";
const UNKNOWN_RESULT: &str = "The app did not confirm the action. Check the result before trying again.";

impl State {
    /// Finishes an input op: either returns immediately or defers the reply
    /// until `surface` commits a frame (or `wait_ms` expires).
    pub(super) fn finish_or_wait_input(
        &mut self,
        reply: AgentOpReplyTarget,
        thread: &str,
        surface: SurfaceId,
        wait_ms: u64,
        is_input: bool,
    ) -> Option<Result<bool, (&'static str, String)>> {
        if wait_ms == 0 {
            return Some(self.build_input_done_result(thread, surface, false, is_input));
        }
        let wait_id = self.agent_input.allocate_wait_id();
        let timer = self.set_timer(
            Instant::now() + Duration::from_millis(wait_ms),
            TimerKey::AgentInputWait(wait_id),
        );
        self.agent_input.insert_wait(
            wait_id,
            PendingInputWait {
                reply,
                thread: thread.to_string(),
                surface,
                is_input,
                timer,
            },
        );
        if !self.window_is_shown(surface) {
            self.activate_offscreen_window(surface);
        }
        None
    }

    fn build_input_done_result(
        &mut self,
        thread: &str,
        surface: SurfaceId,
        drawn: bool,
        is_input: bool,
    ) -> Result<bool, (&'static str, String)> {
        if self.locked_for(thread, surface) {
            return Err(("locked", "the desktop is locked".into()));
        }
        if self.agent_input.is_stopped() {
            return Err(("stopped", "the person stopped the Agent's hands".into()));
        }
        if is_input
            && let Some(pkey) = self.app_surface_process_key(surface)
            && self.is_process_held_by_human(pkey)
        {
            return Err(("stepped_in", "the person stepped in to this window".into()));
        }
        let Some(window) = self
            .windows
            .iter()
            .find(|w| w.surface == surface && !self.is_agent_window(w.surface))
        else {
            return Err(("not_found", "window closed".into()));
        };
        let rect = self.window_rect(window);
        if rect.width <= 0 || rect.height <= 0 {
            return Err(("not_visible", "window has no visible area".into()));
        }
        if self.authorize_op(thread, surface, is_input) == UseAuthorization::Denied {
            let (code, message) = self.why_denied(surface, NO_LONGER_SHARED);
            return Err((code, message.into()));
        }
        Ok(drawn)
    }

    /// Called when any surface commits a buffer; wakes any Agent input op
    /// waiting for that window to draw.
    pub(crate) fn agent_input_surface_committed(&mut self, surface: SurfaceId) {
        let root = self.root_of(surface);
        let toplevel = self.toplevel_of(root).unwrap_or(root);
        self.agent_input.note_tree_draw(toplevel);
        let ready = self.agent_input.wait_ids_where(|p| p.surface == toplevel);
        for id in ready {
            if let Some(pending) = self.agent_input.take_wait(id) {
                self.cancel_timer(pending.timer);
                let result = self.build_input_done_result(&pending.thread, pending.surface, true, pending.is_input);
                self.deactivate_offscreen_window_if_inactive(pending.surface);
                self.finish_agent_op(
                    pending.reply,
                    result.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())),
                );
            }
        }
    }

    /// Event loop timer callback when a wait-for-draw input op times out.
    pub(crate) fn agent_input_wait_timeout(&mut self, wait_id: u64) {
        let Some(pending) = self.agent_input.take_wait(wait_id) else {
            return;
        };
        let result = self.build_input_done_result(&pending.thread, pending.surface, false, pending.is_input);
        self.deactivate_offscreen_window_if_inactive(pending.surface);
        self.finish_agent_op(
            pending.reply,
            result.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())),
        );
    }

    pub(super) fn cancel_pending_input_waits(
        &mut self,
        pred: impl Fn(&PendingInputWait) -> bool,
        code: &str,
        message: &str,
    ) {
        let ids = self.agent_input.wait_ids_where(pred);
        for id in ids {
            if let Some(pending) = self.agent_input.take_wait(id) {
                self.cancel_timer(pending.timer);
                self.deactivate_offscreen_window_if_inactive(pending.surface);
                self.finish_agent_op(pending.reply, Err((code, message)));
            }
        }
    }

    fn finish_agent_drag_release(
        &mut self,
        thread: &str,
        target: &AuthorizedWindow,
        grabbed_surface: SurfaceId,
        grabbed_origin: (i32, i32),
        button: u32,
    ) {
        self.agent_input.set_thread_drag_press(thread, None);
        let had_dnd = self
            .agent_input
            .thread(thread)
            .is_some_and(|st| st.active_drag.is_some());
        if had_dnd {
            self.drop_agent_drag(thread);
        } else {
            let local = self
                .agent_input
                .thread(thread)
                .and_then(|st| st.pointer_pos)
                .unwrap_or((0, 0));
            let desktop = (target.rect.x + local.0, target.rect.y + local.1);
            let fx = Fixed::from_f64(f64::from(desktop.0 - grabbed_origin.0));
            let fy = Fixed::from_f64(f64::from(desktop.1 - grabbed_origin.1));
            if self.ensure_agent_grabbed_pointer_focus(thread, target.client_id, grabbed_surface, fx, fy) {
                self.send_agent_pointer_button(thread, target.client_id, button, false);
            }
        }
    }

    pub(super) fn cancel_pending_paced_ops(
        &mut self,
        pred: impl Fn(&PendingPacedOp) -> bool,
        code: &str,
        message: &str,
    ) {
        let ids = self.agent_input.paced_ids_where(pred);
        for id in ids {
            if let Some(pending) = self.agent_input.take_paced(id) {
                self.abort_paced_op(pending, Some((code, message)));
            }
        }
    }

    pub(super) fn abort_paced_op(&mut self, pending: PendingPacedOp, reply: Option<(&str, &str)>) {
        self.cancel_timer(pending.timer);
        if let PacedAction::Drag {
            button,
            grabbed_surface,
            grabbed_offset,
            ..
        } = pending.action
        {
            self.agent_input.set_thread_drag_press(&pending.target.thread, None);
            let had_dnd = self
                .agent_input
                .thread(&pending.target.thread)
                .is_some_and(|st| st.active_drag.is_some());
            if had_dnd {
                self.cancel_agent_drag(&pending.target.thread);
            } else if !self.only_the_person_uses(pending.target.surface)
                && let Some(client_id) = self.surface(pending.target.surface).map(|s| s.client)
                && self.client(client_id).is_some()
            {
                let local = self
                    .agent_input
                    .thread(&pending.target.thread)
                    .and_then(|st| st.pointer_pos)
                    .unwrap_or((0, 0));
                let fx = Fixed::from_f64(f64::from(local.0 - grabbed_offset.0));
                let fy = Fixed::from_f64(f64::from(local.1 - grabbed_offset.1));
                if self.ensure_agent_grabbed_pointer_focus(&pending.target.thread, client_id, grabbed_surface, fx, fy) {
                    self.send_agent_pointer_button(&pending.target.thread, client_id, button, false);
                }
            }
        }
        match (reply, pending.target.reply) {
            (Some((code, message)), _) => self.finish_agent_op(pending.target.reply, Err((code, message))),
            // A virtual event's queue waits on its op, so it hears every end.
            (None, AgentOpReplyTarget::Virtual { .. }) => {
                self.finish_agent_op(pending.target.reply, Err(("unavailable", "the op was cancelled")));
            }
            (None, AgentOpReplyTarget::Wayland { .. }) => {}
        }
    }

    pub(super) fn schedule_paced_op(&mut self, target: PacedTarget, delay: Duration, action: PacedAction) {
        let id = self.agent_input.allocate_pace_id();
        let timer = self.set_timer(Instant::now() + delay, TimerKey::AgentInputPace(id));
        self.agent_input
            .insert_paced(id, PendingPacedOp { target, timer, action });
    }

    pub(super) fn check_client_key_budget(
        &self,
        client_id: ClientId,
        keyboard_count: usize,
        strokes: &[KeyStroke],
        caps_locked: bool,
    ) -> bool {
        let estimated_events: usize = strokes
            .iter()
            .map(|s| 2 + usize::from(s.shift) * 2 + usize::from(s.level3) * 2)
            .sum::<usize>()
            + if caps_locked { 2 } else { 0 }
            + 4;
        let estimated_bytes = estimated_events
            .saturating_mul(BYTES_PER_KEY_EVENT)
            .saturating_mul(keyboard_count);
        !self
            .client(client_id)
            .is_some_and(|c| c.conn.waiting().saturating_add(estimated_bytes) > fulcrum_wire::socket::MAX_BYTES_OUT)
    }

    pub(super) fn glide_start_for(&self, thread: &str, surface: SurfaceId, rect: Rect, dest: (i32, i32)) -> (i32, i32) {
        let clamp = |(x, y): (i32, i32)| {
            (
                x.clamp(0, rect.width.saturating_sub(1)),
                y.clamp(0, rect.height.saturating_sub(1)),
            )
        };
        if let Some(st) = self.agent_input.thread(thread)
            && st.pointer_window == Some(surface)
            && let Some(prev) = st.pointer_pos
        {
            return clamp(prev);
        }
        let center = (rect.width / 2, rect.height / 2);
        let dist = f64::hypot(f64::from(dest.0 - center.0), f64::from(dest.1 - center.1));
        if dist >= 24.0 {
            return clamp(center);
        }
        // Start first click with a short lead-in so the Agent pointer glides visibly onto the target.
        let offset_x = if dest.0 >= 64 { dest.0 - 64 } else { dest.0 + 64 };
        let offset_y = if dest.1 >= 48 { dest.1 - 48 } else { dest.1 + 48 };
        clamp((offset_x, offset_y))
    }

    fn revalidate_paced_target(
        &mut self,
        paced: &PacedTarget,
    ) -> Result<(AuthorizedWindow, UseAuthorization), (&'static str, &'static str)> {
        if self.locked_for(&paced.thread, paced.surface) {
            return Err(("locked", "the desktop is locked"));
        }
        if self.agent_input.is_stopped() {
            return Err(("stopped", "the person stopped the Agent's hands"));
        }
        let Some(window) = self
            .windows
            .iter()
            .find(|w| w.surface == paced.surface && !self.is_agent_window(w.surface))
        else {
            return Err(("not_found", "window closed"));
        };
        let rect = self.window_rect(window);
        if rect.width <= 0 || rect.height <= 0 {
            return Err(("not_visible", "window has no visible area"));
        }
        let auth = self.authorize_window_use(&paced.thread, paced.surface);
        if auth == UseAuthorization::Denied {
            return Err(self.why_denied(paced.surface, NO_LONGER_SHARED));
        }
        if !self.is_program_told(paced.surface) {
            return Err(PROGRAM_NOT_TOLD);
        }
        let Some(client_id) = self.surface(paced.surface).map(|s| s.client) else {
            return Err(("not_found", "window client is gone"));
        };
        let pkey = self.process_key_for_client(client_id);
        if self.is_process_held_by_human(pkey) {
            return Err(("stepped_in", "the person stepped in to this window"));
        }
        if !self.agent_input.is_window_owned_by(paced.surface, &paced.thread) {
            return Err(("in_use", "another thread is currently using this window"));
        }
        Ok((
            AuthorizedWindow {
                surface: paced.surface,
                client_id,
                rect,
            },
            auth,
        ))
    }

    fn finish_paced_op(&mut self, paced: &PacedTarget) {
        if let Some(res) = self.finish_or_wait_input(paced.reply, &paced.thread, paced.surface, paced.wait_ms, true) {
            self.finish_agent_op(paced.reply, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
        }
    }

    pub(super) fn start_paced_drag_after_arrive(
        &mut self,
        paced: PacedTarget,
        target: &AuthorizedWindow,
        button: u32,
        from: (i32, i32),
        to: (i32, i32),
        pace: bool,
    ) -> Option<Result<bool, (&'static str, String)>> {
        let (grabbed_surface, grabbed_origin) = self.send_agent_pointer_move(&paced.thread, target, from);
        let grabbed_offset = (grabbed_origin.0 - target.rect.x, grabbed_origin.1 - target.rect.y);
        let press_serial = self.send_agent_pointer_button(&paced.thread, target.client_id, button, true);
        self.agent_input
            .set_thread_drag_press(&paced.thread, Some((grabbed_surface, press_serial)));
        // Hold briefly after press so clients can start a `wl_data_device.start_drag` grab even on unpaced hidden windows.
        let points = if pace {
            glide_points(
                from,
                to,
                DRAG_SPEED_PX_PER_SEC,
                DRAG_MIN_MS,
                DRAG_MAX_MS,
                DRAG_STEPS as usize,
            )
        } else {
            (1..=DRAG_STEPS)
                .map(|step| {
                    let ix = from.0
                        + (((i64::from(to.0) - i64::from(from.0)) * i64::from(step)) / i64::from(DRAG_STEPS)) as i32;
                    let iy = from.1
                        + (((i64::from(to.1) - i64::from(from.1)) * i64::from(step)) / i64::from(DRAG_STEPS)) as i32;
                    (ix, iy)
                })
                .collect()
        };
        self.schedule_paced_op(
            paced,
            DRAG_HOLD_BEFORE_MOVE,
            PacedAction::Drag {
                button,
                grabbed_surface,
                grabbed_offset,
                points,
                index: 0,
            },
        );
        None
    }

    pub(super) fn arrive_at_tree(
        &mut self,
        paced: PacedTarget,
        window: &AuthorizedWindow,
        act: TreeAct,
        target: TreeTarget,
    ) {
        self.send_agent_pointer_move(&paced.thread, window, target.point);
        let delay = if self.should_pace_window(window.surface) {
            PACE_TICK
        } else {
            Duration::ZERO
        };
        self.schedule_paced_op(paced, delay, PacedAction::TreeArrived(act, target));
    }

    fn dispatch_tree_act(&mut self, paced: PacedTarget, act: TreeAct, target: TreeTarget, prepared: Option<u32>) {
        let result = (|| {
            let (window, auth) = self
                .revalidate_paced_target(&paced)
                .map_err(|(code, msg)| (code, msg.to_string()))?;
            let current = self.locate_tree_act(window.surface, window.rect, &act)?;
            if current != target {
                return Err((
                    "invalid_request",
                    "The target moved. Read the window's tree again.".to_string(),
                ));
            }
            self.validate_authorized_point(window.surface, window.rect, &auth, target.point)?;
            let serial = prepared.unwrap_or_else(|| self.next_serial());
            self.send_tree_act(window.surface, target, &act, serial, prepared.is_some())?;
            Ok(serial)
        })();
        match result {
            Ok(serial) => {
                let prepare = prepared.is_none() && matches!(target.receiver, Receiver::Bridge(..));
                self.schedule_paced_op(
                    paced,
                    Duration::from_secs(if prepare { 5 } else { 2 }),
                    PacedAction::TreeReply {
                        serial,
                        receiver: target.receiver,
                        preparing: prepare.then_some((act, target)),
                        drawn: false,
                    },
                );
            }
            Err((code, message)) => self.finish_agent_op(paced.reply, Err((code, &message))),
        }
    }

    pub(crate) fn tree_act_reply(&mut self, receiver: Receiver, serial: u32, accepted: Option<u32>) {
        let Some(pending) = self.agent_input.take_tree_reply(receiver, serial, accepted.is_none()) else {
            return;
        };
        self.cancel_timer(pending.timer);
        let PacedAction::TreeReply { preparing, drawn, .. } = pending.action else {
            return;
        };
        let paced = pending.target;
        match (accepted, preparing) {
            (None, Some((act, target))) => self.dispatch_tree_act(paced, act, target, Some(serial)),
            (Some(1), None) if drawn => {
                let result = self.build_input_done_result(&paced.thread, paced.surface, true, true);
                self.finish_agent_op(paced.reply, result.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
            }
            (Some(1), None) => self.finish_paced_op(&paced),
            (Some(0), _) => self.finish_agent_op(
                paced.reply,
                Err((
                    "invalid_request",
                    "The app refused the action. Read the window's tree again.",
                )),
            ),
            _ => self.finish_agent_op(paced.reply, Err(("unavailable", UNKNOWN_RESULT))),
        }
    }

    fn complete_glide_finish(
        &mut self,
        paced: PacedTarget,
        target: &AuthorizedWindow,
        auth: &UseAuthorization,
        dest: (i32, i32),
        finish: GlideFinish,
        pace: bool,
    ) {
        match finish {
            GlideFinish::Tree(act, tree_target) => {
                if let Err((code, msg)) = self.validate_authorized_point(target.surface, target.rect, auth, dest) {
                    self.finish_agent_op(paced.reply, Err((code, &msg)));
                    return;
                }
                self.arrive_at_tree(paced, target, act, tree_target);
            }
            GlideFinish::MoveOnly => {
                if let Err((code, msg)) = self.validate_authorized_point(target.surface, target.rect, auth, dest) {
                    self.finish_agent_op(paced.reply, Err((code, &msg)));
                    return;
                }
                let _ = self.send_agent_pointer_move(&paced.thread, target, dest);
                self.finish_paced_op(&paced);
            }
            GlideFinish::Click { button, count } => {
                if let Err((code, msg)) = self.validate_authorized_point(target.surface, target.rect, auth, dest) {
                    self.finish_agent_op(paced.reply, Err((code, &msg)));
                    return;
                }
                let _ = self.send_agent_pointer_move(&paced.thread, target, dest);
                if !pace || count <= 1 {
                    for _ in 0..count {
                        self.send_agent_pointer_button(&paced.thread, target.client_id, button, true);
                        self.send_agent_pointer_button(&paced.thread, target.client_id, button, false);
                    }
                    self.finish_paced_op(&paced);
                } else {
                    self.send_agent_pointer_button(&paced.thread, target.client_id, button, true);
                    self.send_agent_pointer_button(&paced.thread, target.client_id, button, false);
                    self.schedule_paced_op(
                        paced,
                        MULTI_CLICK_INTERVAL,
                        PacedAction::MultiClick {
                            dest,
                            button,
                            remaining: count - 1,
                        },
                    );
                }
            }
            GlideFinish::Scroll { dx, dy } => {
                if let Err((code, msg)) = self.validate_authorized_point(target.surface, target.rect, auth, dest) {
                    self.finish_agent_op(paced.reply, Err((code, &msg)));
                    return;
                }
                let _ = self.send_agent_pointer_move(&paced.thread, target, dest);
                self.send_agent_pointer_scroll(target.client_id, dx, dy);
                self.finish_paced_op(&paced);
            }
            GlideFinish::StartDrag { button, from, to } => {
                if let Err((code, msg)) = self
                    .validate_authorized_point(target.surface, target.rect, auth, from)
                    .and_then(|()| self.validate_authorized_point(target.surface, target.rect, auth, to))
                {
                    self.finish_agent_op(paced.reply, Err((code, &msg)));
                    return;
                }
                let reply = paced.reply;
                if let Some(res) = self.start_paced_drag_after_arrive(paced, target, button, from, to, pace) {
                    self.finish_agent_op(reply, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
        }
    }

    /// Event loop timer callback advancing one step of an in-flight paced Agent
    /// input op, or finishing it immediately if the window moved out of sight.
    pub(crate) fn agent_input_pace_tick(&mut self, pace_id: u64) {
        #[cfg(any(test, feature = "test-support"))]
        if self.agent_input.keep_tick_for_tests(pace_id) {
            return;
        }
        self.run_agent_pace_tick(pace_id);
    }

    /// Holds every paced step of the Agent's input from now on, or runs the
    /// steps held and lets the pace go on.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn hold_agent_pace_for_tests(&mut self, hold: bool) {
        for pace_id in self.agent_input.hold_ticks_for_tests(hold) {
            self.run_agent_pace_tick(pace_id);
        }
    }

    /// Runs the paced steps held now, each once, and says whether there were
    /// any.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn step_agent_pace_for_tests(&mut self) -> bool {
        let held = self.agent_input.hold_ticks_for_tests(true);
        for &pace_id in &held {
            self.run_agent_pace_tick(pace_id);
        }
        !held.is_empty()
    }

    fn run_agent_pace_tick(&mut self, pace_id: u64) {
        let Some(mut pending) = self.agent_input.take_paced(pace_id) else {
            return;
        };
        let (target, auth) = match self.revalidate_paced_target(&pending.target) {
            Ok(ok) => ok,
            Err((code, msg)) => {
                let surface = pending.target.surface;
                self.abort_paced_op(pending, Some((code, msg)));
                if code == "not_shared" || code == PERSON_ONLY.0 {
                    self.release_window_ownership(surface);
                }
                return;
            }
        };
        let still_paced = self.should_pace_window(pending.target.surface);
        let clamp = |(x, y): (i32, i32)| {
            (
                x.clamp(0, target.rect.width.saturating_sub(1)),
                y.clamp(0, target.rect.height.saturating_sub(1)),
            )
        };
        match &mut pending.action {
            PacedAction::TreeArrived(..) => {
                if let PacedAction::TreeArrived(act, target) = pending.action {
                    self.dispatch_tree_act(pending.target, act, target, None);
                }
            }
            PacedAction::TreeReply { preparing, .. } => {
                let message = if preparing.is_some() {
                    "The app took too long to check the control."
                } else {
                    UNKNOWN_RESULT
                };
                self.finish_agent_op(pending.target.reply, Err(("unavailable", message)));
            }
            PacedAction::PointerGlide { points, index, .. } => {
                if !still_paced {
                    // Finish immediately if the window was covered or hidden mid-glide.
                    if let PacedAction::PointerGlide { points, finish, .. } = pending.action
                        && let Some(&dest) = points.last()
                    {
                        self.complete_glide_finish(pending.target, &target, &auth, dest, finish, false);
                    }
                    return;
                }
                // Clamp only intermediate steps; `complete_glide_finish` validates the unclamped final `dest`.
                if *index + 1 < points.len() {
                    let pt = clamp(points[*index]);
                    *index += 1;
                    let _ = self.send_agent_pointer_move(&pending.target.thread, &target, pt);
                    self.schedule_paced_op(pending.target, PACE_TICK, pending.action);
                    return;
                }
                if let PacedAction::PointerGlide { points, finish, .. } = pending.action
                    && let Some(&dest) = points.last()
                {
                    self.complete_glide_finish(pending.target, &target, &auth, dest, finish, true);
                }
            }
            PacedAction::MultiClick {
                dest,
                button,
                remaining,
            } => {
                let pt = *dest;
                if let Err((code, msg)) = self.validate_authorized_point(target.surface, target.rect, &auth, pt) {
                    self.abort_paced_op(pending, Some((code, &msg)));
                    return;
                }
                // Restore Agent pointer focus in case the person's pointer moved onto/off this client between clicks.
                let _ = self.send_agent_pointer_move(&pending.target.thread, &target, pt);
                let btn = *button;
                if !still_paced {
                    for _ in 0..*remaining {
                        self.send_agent_pointer_button(&pending.target.thread, target.client_id, btn, true);
                        self.send_agent_pointer_button(&pending.target.thread, target.client_id, btn, false);
                    }
                    self.finish_paced_op(&pending.target);
                    return;
                }
                self.send_agent_pointer_button(&pending.target.thread, target.client_id, btn, true);
                self.send_agent_pointer_button(&pending.target.thread, target.client_id, btn, false);
                *remaining = remaining.saturating_sub(1);
                if *remaining > 0 {
                    self.schedule_paced_op(pending.target, MULTI_CLICK_INTERVAL, pending.action);
                } else {
                    self.finish_paced_op(&pending.target);
                }
            }
            PacedAction::Drag {
                button,
                grabbed_surface,
                grabbed_offset,
                points,
                index,
            } => {
                let btn = *button;
                let grabbed = *grabbed_surface;
                let origin = (
                    target.rect.x.saturating_add(grabbed_offset.0),
                    target.rect.y.saturating_add(grabbed_offset.1),
                );
                if !still_paced {
                    for &pt in &points[*index..] {
                        if let Err((code, msg)) = self.validate_authorized_point(target.surface, target.rect, &auth, pt)
                        {
                            self.abort_paced_op(pending, Some((code, &msg)));
                            return;
                        }
                        self.send_agent_drag_motion(&pending.target.thread, &target, grabbed, origin, pt);
                    }
                    self.finish_agent_drag_release(&pending.target.thread, &target, grabbed, origin, btn);
                    self.finish_paced_op(&pending.target);
                    return;
                }
                if *index < points.len() {
                    let pt = points[*index];
                    if let Err((code, msg)) = self.validate_authorized_point(target.surface, target.rect, &auth, pt) {
                        self.abort_paced_op(pending, Some((code, &msg)));
                        return;
                    }
                    *index += 1;
                    self.send_agent_drag_motion(&pending.target.thread, &target, grabbed, origin, pt);
                }
                if *index < points.len() {
                    self.schedule_paced_op(pending.target, PACE_TICK, pending.action);
                } else {
                    self.finish_agent_drag_release(&pending.target.thread, &target, grabbed, origin, btn);
                    self.finish_paced_op(&pending.target);
                }
            }
            PacedAction::TypeText {
                strokes,
                index,
                chunk_size,
                interval,
            } => {
                let keyboard_count = self.objects_of(target.client_id, true).len();
                if keyboard_count == 0 {
                    self.abort_paced_op(
                        pending,
                        Some(("unavailable", "target window client has no wl_keyboard")),
                    );
                    return;
                }
                self.ensure_agent_keyboard_focus(&pending.target.thread, target.client_id, target.surface);
                let batch = if !still_paced {
                    &strokes[*index..]
                } else if *index < strokes.len() {
                    let end = (*index + (*chunk_size).max(1)).min(strokes.len());
                    &strokes[*index..end]
                } else {
                    &[]
                };
                if !self.check_client_key_budget(target.client_id, keyboard_count, batch, false) {
                    self.abort_paced_op(
                        pending,
                        Some((
                            "unavailable",
                            "target window client is busy and has not finished reading prior events",
                        )),
                    );
                    return;
                }
                for &stroke in batch {
                    self.send_agent_stroke(&pending.target.thread, target.client_id, stroke);
                }
                *index += batch.len();
                if !still_paced || *index >= strokes.len() {
                    self.finish_paced_op(&pending.target);
                } else {
                    let next_delay = *interval;
                    self.schedule_paced_op(pending.target, next_delay, pending.action);
                }
            }
        }
    }

    /// Whether `surface` should pace Agent input so the person can follow along.
    /// Returns `false` when the window is off the visible workspace or fully
    /// covered by other mapped windows on screen (out of sight => full speed).
    pub(crate) fn should_pace_window(&self, surface: SurfaceId) -> bool {
        !self.locked() && self.is_window_visibly_on_screen(surface) && !self.is_window_fully_covered(surface)
    }
}

/// Computes `(chunk_size, interval)` for a visible-workspace `input_text`
/// burst: nominally 1 char every 25 ms (40 chars/s), smoothly scaled down above
/// 401 chars and batched in small chunks above 2,001 chars so total pacing time
/// is strictly capped at 10 seconds even up to `MAX_INPUT_TEXT_BYTES`.
pub(super) fn typing_pace_for(char_count: usize) -> (usize, Duration) {
    if char_count <= 1 {
        return (1, Duration::ZERO);
    }
    let gaps = (char_count - 1) as u64;
    if gaps.saturating_mul(TEXT_PACE_CHAR_MS) <= TEXT_PACE_MAX_TOTAL_MS {
        return (1, Duration::from_millis(TEXT_PACE_CHAR_MS));
    }
    let max_gaps = (TEXT_PACE_MAX_TOTAL_MS / TEXT_PACE_MIN_CHAR_MS).max(1);
    let chunk_size = if gaps <= max_gaps {
        1
    } else {
        char_count.div_ceil((max_gaps + 1) as usize)
    };
    let chunks = char_count.div_ceil(chunk_size);
    if chunks <= 1 {
        return (chunk_size, Duration::ZERO);
    }
    let chunk_gaps = (chunks - 1) as u64;
    let ms = (TEXT_PACE_MAX_TOTAL_MS / chunk_gaps).clamp(TEXT_PACE_MIN_CHAR_MS, TEXT_PACE_CHAR_MS);
    (chunk_size, Duration::from_millis(ms))
}

/// Computes smoothstep-eased intermediate points from `from` to `to` at `~60 Hz`.
/// Returns a single-element `[to]` when `min_steps == 0` and the move is shorter
/// than [`GLIDE_MIN_DISTANCE_PX`].
pub(super) fn glide_points(
    from: (i32, i32),
    to: (i32, i32),
    speed_px_s: f64,
    min_ms: u64,
    max_ms: u64,
    min_steps: usize,
) -> Vec<(i32, i32)> {
    let dx = f64::from(to.0 - from.0);
    let dy = f64::from(to.1 - from.1);
    let dist = dx.hypot(dy);
    if min_steps == 0 && dist < GLIDE_MIN_DISTANCE_PX {
        return vec![to];
    }
    let ms = ((dist / speed_px_s) * 1000.0).round() as u64;
    let clamped_ms = ms.clamp(min_ms, max_ms);
    let steps = ((clamped_ms as f64 / PACE_TICK.as_millis() as f64).round() as usize)
        .max(min_steps)
        .max(2);
    let mut pts = Vec::with_capacity(steps);
    for i in 1..=steps {
        if i == steps {
            pts.push(to);
        } else {
            let u = i as f64 / steps as f64;
            let t = u * u * (3.0 - 2.0 * u);
            let px = (f64::from(from.0) + dx * t).round() as i32;
            let py = (f64::from(from.1) + dy * t).round() as i32;
            pts.push((px, py));
        }
    }
    pts
}

#[cfg(kani)]
mod proofs {
    use super::*;

    /// Contract: typing on screen never takes more than ten seconds between
    /// its first and its last character, keeps 25 ms between characters up to
    /// 401 of them, and never spaces a longer burst by less than 5 ms or more
    /// than 25 ms. A single character has no wait.
    /// Domain: every count of characters up to 65,535, above the 2,048 bytes
    /// one `input_text` may hold.
    /// Assumptions / bounds: None; full domain of `u16`.
    #[kani::proof]
    fn typing_pace_stays_within_ten_seconds() {
        let count = usize::from(kani::any::<u16>());
        let (chunk, interval) = typing_pace_for(count);
        if count <= 1 {
            assert!(chunk == 1 && interval == Duration::ZERO);
            return;
        }
        assert!(chunk >= 1);
        assert!(interval >= Duration::from_millis(5) && interval <= Duration::from_millis(25));
        assert!(interval.as_millis() * (count.div_ceil(chunk) as u128 - 1) <= 10_000);
        if count <= 401 {
            assert!(chunk == 1 && interval == Duration::from_millis(25));
        }
    }
}
