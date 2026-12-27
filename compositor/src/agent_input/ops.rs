use super::*;
use crate::{
    State,
    model::{
        agent_input::{FocusHolder, GlideFinish, PacedAction, PacedTarget, VirtualKey, WindowOp},
        agent_ops::AgentOpReplyTarget,
        ids::{parse_window_id, window_id},
    },
};

impl State {
    pub(crate) fn agent_window_op(
        &mut self,
        reply: AgentOpReplyTarget,
        thread: &str,
        window_id: &str,
        wait_ms: u64,
        op: WindowOp,
    ) {
        match parse_window_id(window_id).and_then(|window| self.window_to_ask_about(thread, window)) {
            Some(surface) => {
                let target = PacedTarget {
                    reply,
                    thread: thread.to_string(),
                    surface,
                    wait_ms,
                };
                self.schedule_paced_op(target, PROGRAM_WAIT, PacedAction::AwaitProgram(op));
                self.ask_program_first(surface);
            }
            None => self.run_window_op(reply, thread, window_id, wait_ms, op),
        }
    }

    fn run_window_op(&mut self, reply: AgentOpReplyTarget, thread: &str, window_id: &str, wait_ms: u64, op: WindowOp) {
        let on_window = AgentWindowOp {
            reply,
            thread,
            window_id,
            wait_ms,
        };
        let result = match op {
            WindowOp::PointerMove { at: (x, y) } => {
                self.agent_input_pointer_move_op(reply, thread, window_id, x, y, wait_ms)
            }
            WindowOp::PointerButton { button, pressed } => {
                self.agent_input_pointer_button_op(reply, thread, window_id, button, pressed, wait_ms)
            }
            WindowOp::Click { at, button, count } => self.agent_input_click_op(on_window, at, button, count),
            WindowOp::Drag { from, to, button } => self.agent_input_drag_op(on_window, from, to, button),
            WindowOp::Scroll { at, dx, dy } => self.agent_input_scroll_op(on_window, at, dx, dy),
            WindowOp::Key(key) => self.agent_input_key_op(reply, thread, window_id, &key, wait_ms),
            WindowOp::Text(text) => self.agent_input_text_op(reply, thread, window_id, &text, wait_ms),
            WindowOp::Wait => self.agent_input_wait_op(reply, thread, window_id, wait_ms),
        };
        if let Some(result) = result {
            self.finish_agent_op(reply, result.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
        }
    }

    pub(crate) fn agent_input_program_told(&mut self, client: ClientId) {
        let mut told = self.agent_input.paced_ids_where(|p| {
            p.awaits_program()
                && self
                    .surface(p.target.surface)
                    .is_some_and(|surface| surface.client == client)
        });
        told.sort_unstable();
        for id in told {
            let Some(pending) = self.agent_input.take_paced(id) else {
                continue;
            };
            self.cancel_timer(pending.timer);
            let PacedAction::AwaitProgram(op) = pending.action else {
                continue;
            };
            let PacedTarget {
                reply,
                thread,
                surface,
                wait_ms,
            } = pending.target;
            if !matches!(op, WindowOp::Wait) && self.agent_input.has_pending_paced_for_thread(&thread) {
                self.finish_agent_op(reply, Err(BUSY));
                continue;
            }
            self.while_just_told(&thread, surface, |state| {
                state.run_window_op(reply, &thread, &window_id(surface), wait_ms, op);
            });
        }
    }

    pub(crate) fn agent_input_pointer_move_op(
        &mut self,
        reply: AgentOpReplyTarget,
        thread: &str,
        window_id: &str,
        x: i32,
        y: i32,
        wait_ms: u64,
    ) -> Option<Result<bool, (&'static str, String)>> {
        if wait_ms > MAX_WAIT_MS {
            return Some(Err(("invalid_request", format!("wait_ms must be 0..={MAX_WAIT_MS}"))));
        }
        let target = match self.validate_authorized_window(thread, window_id, &[(x, y)], true) {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        if self.objects_of(target.client_id, false).is_empty() {
            return Some(Err((
                "unavailable",
                "target window client has not bound wl_pointer".into(),
            )));
        }
        self.claim_window_owner(target.surface, thread);
        if !self.should_pace_window(target.surface) {
            let _ = self.send_agent_pointer_move(thread, &target, (x, y));
            return self.finish_or_wait_input(reply, thread, target.surface, wait_ms, true);
        }
        let start = self.glide_start_for(thread, target.surface, target.rect, (x, y));
        let points = glide_points(start, (x, y), GLIDE_SPEED_PX_PER_SEC, GLIDE_MIN_MS, GLIDE_MAX_MS, 0);
        if points.len() <= 1 {
            let _ = self.send_agent_pointer_move(thread, &target, (x, y));
            return self.finish_or_wait_input(reply, thread, target.surface, wait_ms, true);
        }
        let _ = self.send_agent_pointer_move(thread, &target, start);
        self.schedule_paced_op(
            PacedTarget {
                reply,
                thread: thread.to_string(),
                surface: target.surface,
                wait_ms,
            },
            PACE_TICK,
            PacedAction::PointerGlide {
                points,
                index: 0,
                finish: GlideFinish::MoveOnly,
            },
        );
        None
    }

    pub(crate) fn agent_input_pointer_button_op(
        &mut self,
        reply: AgentOpReplyTarget,
        thread: &str,
        window_id: &str,
        button: u32,
        pressed: bool,
        wait_ms: u64,
    ) -> Option<Result<bool, (&'static str, String)>> {
        if wait_ms > MAX_WAIT_MS {
            return Some(Err(("invalid_request", format!("wait_ms must be 0..={MAX_WAIT_MS}"))));
        }
        let target = match self.validate_authorized_window(thread, window_id, &[], true) {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        if self.objects_of(target.client_id, false).is_empty() {
            return Some(Err((
                "unavailable",
                "target window client has not bound wl_pointer".into(),
            )));
        }
        let existing_pos = self
            .agent_input
            .thread(thread)
            .filter(|st| st.pointer_window == Some(target.surface))
            .and_then(|st| st.pointer_pos);
        let pos = existing_pos.unwrap_or((target.rect.width / 2, target.rect.height / 2));
        let auth = self.authorize_window_use(thread, target.surface);
        if let Err(e) = self.validate_authorized_point(target.surface, target.rect, &auth, pos) {
            return Some(Err(e));
        }
        self.claim_window_owner(target.surface, thread);
        let (hit_surface, _) = self.send_agent_pointer_move(thread, &target, pos);
        if pressed {
            let serial = self.send_agent_pointer_button(thread, target.client_id, button, true);
            self.agent_input
                .record_thread_button_press(thread, target.surface, hit_surface, button, serial);
        } else {
            self.agent_input
                .record_thread_button_release(thread, target.surface, button);
            let had_dnd = self
                .agent_input
                .thread(thread)
                .is_some_and(|st| st.active_drag.is_some());
            if had_dnd {
                self.drop_agent_drag(thread);
            } else {
                self.send_agent_pointer_button(thread, target.client_id, button, false);
            }
        }
        self.finish_or_wait_input(reply, thread, target.surface, wait_ms, true)
    }

    pub(crate) fn agent_input_click_op(
        &mut self,
        op: AgentWindowOp<'_>,
        (x, y): (i32, i32),
        button: u32,
        count: u32,
    ) -> Option<Result<bool, (&'static str, String)>> {
        let AgentWindowOp {
            reply,
            thread,
            window_id,
            wait_ms,
        } = op;
        if !(1..=3).contains(&count) {
            return Some(Err(("invalid_request", "count must be 1, 2, or 3".into())));
        }
        if wait_ms > MAX_WAIT_MS {
            return Some(Err(("invalid_request", format!("wait_ms must be 0..={MAX_WAIT_MS}"))));
        }
        let target = match self.validate_authorized_window(thread, window_id, &[(x, y)], true) {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        if self.objects_of(target.client_id, false).is_empty() {
            return Some(Err((
                "unavailable",
                "target window client has not bound wl_pointer".into(),
            )));
        }
        self.claim_window_owner(target.surface, thread);
        if !self.should_pace_window(target.surface) {
            let _ = self.send_agent_pointer_move(thread, &target, (x, y));
            for _ in 0..count {
                self.send_agent_pointer_button(thread, target.client_id, button, true);
                self.send_agent_pointer_button(thread, target.client_id, button, false);
            }
            return self.finish_or_wait_input(reply, thread, target.surface, wait_ms, true);
        }
        let paced = PacedTarget {
            reply,
            thread: thread.to_string(),
            surface: target.surface,
            wait_ms,
        };
        let start = self.glide_start_for(thread, target.surface, target.rect, (x, y));
        let points = glide_points(start, (x, y), GLIDE_SPEED_PX_PER_SEC, GLIDE_MIN_MS, GLIDE_MAX_MS, 0);
        if points.len() <= 1 {
            let _ = self.send_agent_pointer_move(thread, &target, (x, y));
            self.send_agent_pointer_button(thread, target.client_id, button, true);
            self.send_agent_pointer_button(thread, target.client_id, button, false);
            if count > 1 {
                self.schedule_paced_op(
                    paced,
                    MULTI_CLICK_INTERVAL,
                    PacedAction::MultiClick {
                        dest: (x, y),
                        button,
                        remaining: count - 1,
                    },
                );
                return None;
            }
            return self.finish_or_wait_input(reply, thread, target.surface, wait_ms, true);
        }
        let _ = self.send_agent_pointer_move(thread, &target, start);
        self.schedule_paced_op(
            paced,
            PACE_TICK,
            PacedAction::PointerGlide {
                points,
                index: 0,
                finish: GlideFinish::Click { button, count },
            },
        );
        None
    }

    pub(crate) fn agent_input_drag_op(
        &mut self,
        op: AgentWindowOp<'_>,
        (fx, fy): (i32, i32),
        (tx, ty): (i32, i32),
        button: u32,
    ) -> Option<Result<bool, (&'static str, String)>> {
        let AgentWindowOp {
            reply,
            thread,
            window_id,
            wait_ms,
        } = op;
        if wait_ms > MAX_WAIT_MS {
            return Some(Err(("invalid_request", format!("wait_ms must be 0..={MAX_WAIT_MS}"))));
        }
        let target = match self.validate_authorized_window(thread, window_id, &[(fx, fy), (tx, ty)], true) {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        if self.objects_of(target.client_id, false).is_empty() {
            return Some(Err((
                "unavailable",
                "target window client has not bound wl_pointer".into(),
            )));
        }
        self.claim_window_owner(target.surface, thread);
        let paced = PacedTarget {
            reply,
            thread: thread.to_string(),
            surface: target.surface,
            wait_ms,
        };
        let pace = self.should_pace_window(target.surface);
        if !pace {
            return self.start_paced_drag_after_arrive(paced, &target, button, (fx, fy), (tx, ty), false);
        }
        let start = self.glide_start_for(thread, target.surface, target.rect, (fx, fy));
        let lead_points = glide_points(start, (fx, fy), GLIDE_SPEED_PX_PER_SEC, GLIDE_MIN_MS, GLIDE_MAX_MS, 0);
        if lead_points.len() <= 1 {
            return self.start_paced_drag_after_arrive(paced, &target, button, (fx, fy), (tx, ty), true);
        }
        let _ = self.send_agent_pointer_move(thread, &target, start);
        self.schedule_paced_op(
            paced,
            PACE_TICK,
            PacedAction::PointerGlide {
                points: lead_points,
                index: 0,
                finish: GlideFinish::StartDrag {
                    button,
                    from: (fx, fy),
                    to: (tx, ty),
                },
            },
        );
        None
    }

    pub(crate) fn agent_input_scroll_op(
        &mut self,
        op: AgentWindowOp<'_>,
        (x, y): (i32, i32),
        dx: i32,
        dy: i32,
    ) -> Option<Result<bool, (&'static str, String)>> {
        let AgentWindowOp {
            reply,
            thread,
            window_id,
            wait_ms,
        } = op;
        if !(-100..=100).contains(&dx) {
            return Some(Err(("invalid_request", "dx must be an integer in -100..=100".into())));
        }
        if !(-100..=100).contains(&dy) {
            return Some(Err(("invalid_request", "dy must be an integer in -100..=100".into())));
        }
        if dx == 0 && dy == 0 {
            return Some(Err(("invalid_request", "scroll requires non-zero dx or dy".into())));
        }
        if wait_ms > MAX_WAIT_MS {
            return Some(Err(("invalid_request", format!("wait_ms must be 0..={MAX_WAIT_MS}"))));
        }
        let target = match self.validate_authorized_window(thread, window_id, &[(x, y)], true) {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        if self.objects_of(target.client_id, false).is_empty() {
            return Some(Err((
                "unavailable",
                "target window client has not bound wl_pointer".into(),
            )));
        }
        self.claim_window_owner(target.surface, thread);
        if !self.should_pace_window(target.surface) {
            let _ = self.send_agent_pointer_move(thread, &target, (x, y));
            self.send_agent_pointer_scroll(target.client_id, dx, dy);
            return self.finish_or_wait_input(reply, thread, target.surface, wait_ms, true);
        }
        let start = self.glide_start_for(thread, target.surface, target.rect, (x, y));
        let points = glide_points(start, (x, y), GLIDE_SPEED_PX_PER_SEC, GLIDE_MIN_MS, GLIDE_MAX_MS, 0);
        if points.len() <= 1 {
            let _ = self.send_agent_pointer_move(thread, &target, (x, y));
            self.send_agent_pointer_scroll(target.client_id, dx, dy);
            return self.finish_or_wait_input(reply, thread, target.surface, wait_ms, true);
        }
        let _ = self.send_agent_pointer_move(thread, &target, start);
        self.schedule_paced_op(
            PacedTarget {
                reply,
                thread: thread.to_string(),
                surface: target.surface,
                wait_ms,
            },
            PACE_TICK,
            PacedAction::PointerGlide {
                points,
                index: 0,
                finish: GlideFinish::Scroll { dx, dy },
            },
        );
        None
    }

    pub(crate) fn agent_input_key_op(
        &mut self,
        reply: AgentOpReplyTarget,
        thread: &str,
        window_id: &str,
        key_spec: &str,
        wait_ms: u64,
    ) -> Option<Result<bool, (&'static str, String)>> {
        if key_spec.trim().is_empty() || key_spec.len() > 128 {
            return Some(Err((
                "invalid_request",
                "key must be a non-empty string (at most 128 bytes)".into(),
            )));
        }
        if wait_ms > MAX_WAIT_MS {
            return Some(Err(("invalid_request", format!("wait_ms must be 0..={MAX_WAIT_MS}"))));
        }
        let target = match self.validate_authorized_window(thread, window_id, &[], true) {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        if self.objects_of(target.client_id, true).is_empty() {
            return Some(Err((
                "unavailable",
                "target window client has not bound wl_keyboard".into(),
            )));
        }
        let (modifiers, main_evdev) = match self.resolve_key_chord(thread, key_spec) {
            Ok(parsed) => parsed,
            Err(err) => return Some(Err(("invalid_request", err))),
        };
        self.claim_window_owner(target.surface, thread);
        self.ensure_agent_keyboard_focus(thread, target.client_id, target.surface);
        for &m in &modifiers {
            self.send_agent_evdev_key(thread, target.client_id, m, true);
        }
        if let Some(evdev) = main_evdev {
            self.send_agent_evdev_key(thread, target.client_id, evdev, true);
            self.send_agent_evdev_key(thread, target.client_id, evdev, false);
        }
        for &m in modifiers.iter().rev() {
            self.send_agent_evdev_key(thread, target.client_id, m, false);
        }
        self.finish_or_wait_input(reply, thread, target.surface, wait_ms, true)
    }

    pub(crate) fn agent_input_text_op(
        &mut self,
        reply: AgentOpReplyTarget,
        thread: &str,
        window_id: &str,
        text: &str,
        wait_ms: u64,
    ) -> Option<Result<bool, (&'static str, String)>> {
        if text.is_empty() {
            return Some(Err(("invalid_request", "text must not be empty".into())));
        }
        if text.len() > MAX_INPUT_TEXT_BYTES {
            return Some(Err((
                "invalid_request",
                format!("text exceeds {MAX_INPUT_TEXT_BYTES} bytes"),
            )));
        }
        if wait_ms > MAX_WAIT_MS {
            return Some(Err(("invalid_request", format!("wait_ms must be 0..={MAX_WAIT_MS}"))));
        }
        let target = match self.validate_authorized_window(thread, window_id, &[], true) {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        let keyboard_count = self.objects_of(target.client_id, true).len();
        if keyboard_count == 0 {
            return Some(Err((
                "unavailable",
                "target window client has not bound wl_keyboard".into(),
            )));
        }
        let mut strokes: Vec<KeyStroke> = Vec::with_capacity(text.len());
        let caps_locked = {
            let Some(kb) = self.ensure_agent_keyboard(thread) else {
                return Some(Err(("unavailable", "no keymap available".into())));
            };
            for ch in text.chars() {
                let Some(stroke) = kb.lookup_char(ch) else {
                    return Some(Err((
                        "invalid_request",
                        format!("character {ch:?} is not available in the active keyboard layout"),
                    )));
                };
                strokes.push(stroke);
            }
            (kb.modifiers().locked & XKB_MOD_LOCK_BIT) != 0
        };
        let pace = self.should_pace_window(target.surface);
        let (chunk_size, interval) = typing_pace_for(strokes.len());
        let initial_len = if pace {
            chunk_size.min(strokes.len())
        } else {
            strokes.len()
        };
        let initial_batch = &strokes[..initial_len];
        if !self.check_client_key_budget(target.client_id, keyboard_count, initial_batch, caps_locked) {
            return Some(Err((
                "unavailable",
                "target window client is busy and has not finished reading prior events".into(),
            )));
        }
        self.claim_window_owner(target.surface, thread);
        self.ensure_agent_keyboard_focus(thread, target.client_id, target.surface);
        if caps_locked {
            self.send_agent_evdev_key(thread, target.client_id, KEY_CAPSLOCK, true);
            self.send_agent_evdev_key(thread, target.client_id, KEY_CAPSLOCK, false);
        }
        if !pace || initial_len >= strokes.len() {
            for stroke in strokes {
                self.send_agent_stroke(thread, target.client_id, stroke);
            }
            return self.finish_or_wait_input(reply, thread, target.surface, wait_ms, true);
        }
        for &stroke in &strokes[..initial_len] {
            self.send_agent_stroke(thread, target.client_id, stroke);
        }
        self.schedule_paced_op(
            PacedTarget {
                reply,
                thread: thread.to_string(),
                surface: target.surface,
                wait_ms,
            },
            interval,
            PacedAction::TypeText {
                strokes,
                index: initial_len,
                chunk_size,
                interval,
            },
        );
        None
    }

    pub(crate) fn agent_input_wait_op(
        &mut self,
        reply: AgentOpReplyTarget,
        thread: &str,
        window_id: &str,
        wait_ms: u64,
    ) -> Option<Result<bool, (&'static str, String)>> {
        if wait_ms > MAX_WAIT_MS {
            return Some(Err(("invalid_request", format!("wait_ms must be 0..={MAX_WAIT_MS}"))));
        }
        let target = match self.validate_authorized_window(thread, window_id, &[], false) {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        self.finish_or_wait_input(reply, thread, target.surface, wait_ms, false)
    }

    /// Gives `window_id` the thread's Agent's keyboard (#541): the window a
    /// thread's virtual keyboards type into, and the one a virtual pointer
    /// made with no output moves within. Held to every rule the input ops
    /// are. The person's keyboard does not move.
    pub(crate) fn agent_input_give_keyboard_op(
        &mut self,
        thread: &str,
        window_id: &str,
    ) -> Result<bool, (&'static str, String)> {
        let target = self.validate_authorized_window(thread, window_id, &[], true)?;
        if self.objects_of(target.client_id, true).is_empty() {
            return Err(("unavailable", "target window client has not bound wl_keyboard".into()));
        }
        self.claim_window_owner(target.surface, thread);
        // Defer wire keyboard focus until the first key so a human-focused sibling window keeps focus until then.
        self.set_agent_keyboard_window(thread, target.surface);
        Ok(false)
    }

    /// Gives `surface` the thread's Agent's keyboard. Keys its virtual
    /// keyboards hold down in another window are let go there first, since
    /// their release will go to this one.
    pub(crate) fn set_agent_keyboard_window(&mut self, thread: &str, surface: SurfaceId) {
        let elsewhere: Vec<SurfaceId> = self.agent_input.thread(thread).map_or_default(|st| {
            st.held_keys
                .iter()
                .map(|&(window, _)| window)
                .filter(|&window| window != surface)
                .collect()
        });
        for window in elsewhere {
            self.release_held_agent_keys(thread, Some(window));
        }
        self.agent_input.set_thread_keyboard_window(thread, Some(surface));
        self.captures.request_reconcile();
    }

    pub(crate) fn agent_keyboard_in_no_window(&mut self, thread: &str) {
        let Some(window) = self.agent_input.thread(thread).and_then(|st| st.keyboard_window) else {
            return;
        };
        self.release_held_agent_keys(thread, Some(window));
        self.agent_input.set_thread_keyboard_window(thread, None);
        self.captures.request_reconcile();
    }

    /// Ends the glides of these virtual event queues, when their thread's
    /// socket closes.
    pub(crate) fn cancel_virtual_paced_ops(&mut self, queues: &[u64]) {
        self.cancel_pending_paced_ops(
            |p| matches!(p.target.reply, AgentOpReplyTarget::Virtual { queue } if queues.contains(&queue)),
            "unavailable",
            "thread socket is closed",
        );
    }

    /// Lets go of one key a thread's virtual keyboard holds in a window, when
    /// its release was refused.
    pub(crate) fn force_release_agent_key(&mut self, thread: &str, window: SurfaceId, key: u32) {
        let held = self.agent_input.force_release_thread_key(thread, window, key);
        let Some(client_id) = self.surface(window).map(|s| s.client) else {
            return;
        };
        if held
            && self
                .agent_input
                .client_has_agent_keyboard_focus(client_id, window, thread)
        {
            self.send_raw_agent_key(thread, client_id, key, false);
        }
    }

    /// Lets go of one button the thread's Agent's pointer holds in a window,
    /// when its release was refused.
    pub(crate) fn force_release_agent_button(&mut self, thread: &str, window: SurfaceId, button: u32) {
        if !self.agent_input.force_release_thread_button(thread, window, button) {
            return;
        }
        let dragging = self
            .agent_input
            .thread(thread)
            .is_some_and(|st| st.active_drag.as_ref().is_some_and(|drag| drag.window == window));
        if dragging {
            // A refused release on an active DnD drag cancels the drag.
            self.cancel_agent_drag(thread);
            return;
        }
        let Some(client_id) = self.surface(window).map(|s| s.client) else {
            return;
        };
        // Only send release if the thread's pointer is still in `window`; leaving already released it, and releasing elsewhere would hit another window.
        let still_in = self
            .agent_input
            .pointer_focus(client_id)
            .is_some_and(|(surface, holder)| {
                let root = self.root_of(*surface);
                self.toplevel_of(root).unwrap_or(root) == window
                    && matches!(holder, FocusHolder::Agent(t) if t == thread)
            });
        if still_in {
            self.send_agent_pointer_button(thread, client_id, button, false);
        }
    }

    /// Lets go of every key and button the thread's Agent's pointer holds
    /// down, in every window.
    pub(crate) fn release_everything_agent_holds(&mut self, thread: &str) {
        self.release_held_agent_keys(thread, None);
        let buttons: Vec<(SurfaceId, u32)> = self
            .agent_input
            .thread(thread)
            .map_or_default(|st| st.held_buttons.clone());
        for (window, button) in buttons {
            self.force_release_agent_button(thread, window, button);
        }
        self.cancel_agent_drag(thread);
        self.agent_input.set_thread_drag_press(thread, None);
    }

    /// One key, or one change of modifiers, from a thread's virtual keyboard
    /// into `window_id` (#541), read in that keyboard's own keymap. Held to
    /// every rule the input ops are, and never one of Fulcrum's bindings: it
    /// goes to the window or nowhere.
    pub(crate) fn agent_input_virtual_key_op(
        &mut self,
        thread: &str,
        window_id: &str,
        key: &VirtualKey,
    ) -> Result<bool, (&'static str, String)> {
        let target = self.validate_authorized_window(thread, window_id, &[], true)?;
        if self.objects_of(target.client_id, true).is_empty() {
            return Err(("unavailable", "target window client has not bound wl_keyboard".into()));
        }
        if let Some((evdev, false)) = key.key {
            let held = self
                .agent_input
                .thread(thread)
                .is_some_and(|st| st.held_keys.contains(&(target.surface, evdev)));
            if !held {
                return Err(("invalid_request", "that key is not held in this window".into()));
            }
        }
        let sends_keymap = self.agent_input.client_keymap_id(target.client_id) != Some(key.keymap.id);
        let keyboards = self.objects_of(target.client_id, true).len();
        if sends_keymap && self.may_hold_descriptors(target.client_id, keyboards).is_err() {
            return Err((
                "unavailable",
                "target window client has not read the descriptors it was sent".into(),
            ));
        }
        self.claim_window_owner(target.surface, thread);
        self.ensure_agent_keyboard_focus_with(
            thread,
            target.client_id,
            target.surface,
            Some(&key.keymap),
            key.modifiers,
        );
        match key.key {
            Some((evdev, pressed)) => {
                // Re-send device modifiers before each key so a dropped modifier update heals on the next key.
                let serial = self.next_serial();
                self.agent_input.record_serial(serial, thread);
                self.send_keyboard_modifiers(target.client_id, serial, key.modifiers);
                self.send_raw_agent_key(thread, target.client_id, evdev, pressed);
                self.agent_input
                    .record_thread_key_state(thread, target.surface, evdev, pressed);
            }
            None => {
                let serial = self.next_serial();
                self.agent_input.record_serial(serial, thread);
                self.send_keyboard_modifiers(target.client_id, serial, key.modifiers);
            }
        }
        Ok(false)
    }
}
