use std::{collections::VecDeque, time::Instant};

use super::{BUTTONS, MAX_QUEUED_VIRTUAL_EVENTS, Ran, VIRTUAL_KEY_PACE, VirtualDeviceId};
use crate::{
    State,
    agent_input::AgentWindowOp,
    event_loop::TimerKey,
    log,
    model::{
        agent_ops::AgentOpReplyTarget,
        ids::{SurfaceId, window_id},
        virtual_input::{PointerAt, Queue, VirtualEvent},
    },
};

impl State {
    /// Puts an event in its thread's queue, and runs the queue. Returns
    /// whether it was queued.
    pub(super) fn enqueue_virtual(&mut self, thread_socket: u64, event: VirtualEvent) -> bool {
        let Some(thread) = self.thread_id_for_socket(thread_socket).map(str::to_string) else {
            self.virtual_input.dropped += 1;
            self.refuse_give_keyboard(&event, "unavailable", "thread socket is closed");
            return false;
        };
        self.enqueue_for_thread(thread, event)
    }

    /// `give_keyboard` and a wlr handle's `activate`: they go in the thread's
    /// queue, so keys sent before them still go where they were aimed.
    pub(crate) fn give_keyboard_in_order(&mut self, thread: &str, window: &str, reply: Option<AgentOpReplyTarget>) {
        let _ = self.enqueue_for_thread(
            thread.to_string(),
            VirtualEvent::GiveKeyboard {
                window: window.to_string(),
                reply,
            },
        );
    }

    fn refuse_give_keyboard(&mut self, event: &VirtualEvent, code: &str, message: &str) {
        if let VirtualEvent::GiveKeyboard { reply: Some(reply), .. } = event {
            self.finish_agent_op(*reply, Err((code, message)));
        }
    }

    fn enqueue_for_thread(&mut self, thread: String, event: VirtualEvent) -> bool {
        let id = match self.virtual_input.queues.iter().find(|(_, q)| q.thread == thread) {
            Some((id, _)) => *id,
            None => self.virtual_input.next(),
        };
        let queue = self.virtual_input.queues.entry(id).or_insert_with(|| Queue {
            thread,
            events: VecDeque::new(),
            waiting: false,
            gliding: false,
            pointer_lost: false,
            timer: None,
        });
        // A motion that has not run yet is passed by the next.
        let event = match (queue.events.back(), event) {
            (Some(VirtualEvent::Motion(before)), VirtualEvent::Motion(next)) => match before.then(next) {
                Some(both) => {
                    queue.events.pop_back();
                    VirtualEvent::Motion(both)
                }
                None => VirtualEvent::Motion(next),
            },
            (_, event) => event,
        };
        if queue.pointer_lost
            && matches!(
                event,
                VirtualEvent::Button { pressed: true, .. } | VirtualEvent::Scroll { .. }
            )
        {
            self.virtual_input.dropped += 1;
            return false;
        }
        if queue.events.len() >= MAX_QUEUED_VIRTUAL_EVENTS && !event.is_release() {
            if matches!(event, VirtualEvent::Motion(_)) {
                queue.pointer_lost = true;
            }
            self.virtual_input.dropped += 1;
            self.refuse_give_keyboard(&event, "busy", "too many virtual events are waiting");
            return false;
        }
        // Clear `pointer_lost` only on absolute moves since relative deltas remain offset by dropped moves.
        if matches!(
            event,
            VirtualEvent::Motion(PointerAt::Desktop(..) | PointerAt::WindowAt(..))
        ) {
            queue.pointer_lost = false;
        }
        queue.events.push_back(event);
        self.run_virtual_queue(id);
        true
    }

    /// Runs a thread's queue until it is empty, an op is in flight, or the
    /// pace holds the next key.
    fn run_virtual_queue(&mut self, id: u64) {
        loop {
            let Some(queue) = self.virtual_input.queues.get_mut(&id) else {
                return;
            };
            if queue.waiting {
                return;
            }
            let Some(event) = queue.events.pop_front() else {
                // Keep empty queues while `pointer_lost` is set until an absolute move or socket close.
                if !queue.pointer_lost {
                    self.virtual_input.queues.remove(&id);
                }
                return;
            };
            let thread = queue.thread.clone();
            let motion = matches!(event, VirtualEvent::Motion(_));
            match self.run_virtual_event(id, &thread, event) {
                Ran::InFlight => {
                    if let Some(queue) = self.virtual_input.queues.get_mut(&id) {
                        queue.waiting = true;
                        queue.gliding = motion;
                    }
                    return;
                }
                Ran::Done(None) => {}
                Ran::Done(Some(delay)) => {
                    let timer = self
                        .event_loop
                        .set_timer(Instant::now() + delay, TimerKey::VirtualInput(id));
                    if let Some(queue) = self.virtual_input.queues.get_mut(&id) {
                        queue.waiting = true;
                        queue.timer = Some(timer);
                    }
                    return;
                }
            }
        }
    }

    /// A virtual event's op that was in flight has answered.
    pub(crate) fn virtual_op_finished(&mut self, id: u64, done: bool) {
        if !done {
            self.virtual_input.dropped += 1;
        }
        let Some(queue) = self.virtual_input.queues.get_mut(&id) else {
            return;
        };
        let refused_glide = queue.gliding && !done;
        queue.gliding = false;
        if refused_glide {
            // Leave the pointer in no window if a glide fails partway so later clicks cannot hit the intermediate target.
            let thread = queue.thread.clone();
            let from = self.agent_input.threads.get(&thread).and_then(|st| st.pointer_window);
            self.virtual_pointer_in_no_window(&thread, from);
        }
        let Some(queue) = self.virtual_input.queues.get_mut(&id) else {
            return;
        };
        queue.waiting = false;
        if queue.timer.is_none() && !queue.events.is_empty() {
            // Schedule the next event via timer to avoid re-entering completion callbacks.
            queue.waiting = true;
            queue.timer = Some(self.event_loop.set_timer(Instant::now(), TimerKey::VirtualInput(id)));
        }
    }

    pub(crate) fn virtual_input_timer(&mut self, id: u64) {
        if let Some(queue) = self.virtual_input.queues.get_mut(&id) {
            queue.timer = None;
            queue.waiting = false;
        }
        self.run_virtual_queue(id);
    }

    /// Runs one event through the Agent's pointer. A refusal drops it.
    fn run_virtual_event(&mut self, queue: u64, thread: &str, event: VirtualEvent) -> Ran {
        let reply = AgentOpReplyTarget::Virtual { queue };
        // Serialize one op at a time per thread, except releases which only undo prior input.
        if !event.is_release()
            && self
                .agent_input
                .pending_paced
                .values()
                .any(|p| p.target.thread == thread)
        {
            if matches!(event, VirtualEvent::Motion(_))
                && let Some(queue) = self.virtual_input.queues.get_mut(&queue)
            {
                // Mark pointer position lost when a motion is dropped so subsequent presses/scrolls wait for an absolute move.
                queue.pointer_lost = true;
            }
            self.refuse_give_keyboard(
                &event,
                "busy",
                "another paced input op is already in flight for this thread",
            );
            return self.virtual_dropped("busy", "another paced op is in flight for this thread");
        }
        let st = self.agent_input.threads.get(thread);
        let pointer_window = st.and_then(|st| st.pointer_window);
        let pointer_pos = st.and_then(|st| st.pointer_pos);
        let keyboard_window = st.and_then(|st| st.keyboard_window);
        let grabbed = st.and_then(|st| st.held_buttons.first().map(|&(window, _)| window));
        let result = match event {
            VirtualEvent::GiveKeyboard { window, reply } => {
                let result = self.agent_input_give_keyboard_op(thread, &window);
                if let Some(reply) = reply {
                    self.finish_agent_op(reply, result.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
                Some(result)
            }
            VirtualEvent::Key(key) => {
                let Some(window) = keyboard_window else {
                    return self.virtual_dropped("not_found", "no window has the thread's Agent's keyboard");
                };
                let pressed = matches!(key.key, Some((_, true)));
                let result = self.agent_input_virtual_key_op(thread, &window_id(window), &key);
                // Force-release agent keys even if the op is refused so keys cannot stay stuck.
                if let (Some((evdev, false)), Err(_)) = (key.key, &result) {
                    self.force_release_agent_key(thread, window, evdev);
                }
                if pressed && result.is_ok() && self.should_pace_window(window) {
                    return Ran::Done(Some(VIRTUAL_KEY_PACE));
                }
                Some(result)
            }
            VirtualEvent::Motion(at @ (PointerAt::WindowBy(..) | PointerAt::WindowAt(..))) => {
                // Keep pointer motion inside the grabbed window while a button is held.
                let in_window = match grabbed {
                    Some(window) => self
                        .windows
                        .iter()
                        .find(|w| w.surface == window)
                        .map(|w| self.window_rect(w))
                        .filter(|rect| rect.width > 0 && rect.height > 0)
                        .map(|rect| (window, (rect.width, rect.height))),
                    None => self.virtual_keyboard_window(thread),
                };
                let Some((window, (width, height))) = in_window else {
                    self.virtual_pointer_in_no_window(thread, pointer_window);
                    return self.virtual_dropped("not_found", "no window has the thread's Agent's keyboard");
                };
                let (x, y) = match at {
                    PointerAt::WindowAt(fx, fy) => (fx * f64::from(width), fy * f64::from(height)),
                    PointerAt::WindowBy(dx, dy) => {
                        let (x, y) = pointer_pos
                            .filter(|_| pointer_window == Some(window))
                            .map_or((f64::from(width) / 2.0, f64::from(height) / 2.0), |(x, y)| {
                                (f64::from(x), f64::from(y))
                            });
                        (x + dx, y + dy)
                    }
                    PointerAt::Desktop(..) => unreachable!("matched above"),
                };
                let (x, y) = (clamp_into(x, 0, width), clamp_into(y, 0, height));
                self.leave_virtual_pointer(thread, pointer_window, Some(window));
                let result = self.agent_input_pointer_move_op(reply, thread, &window_id(window), x as i32, y as i32, 0);
                if matches!(result, Some(Err(_))) {
                    self.virtual_pointer_in_no_window(thread, pointer_window);
                }
                result
            }
            VirtualEvent::Motion(PointerAt::Desktop(x, y)) => {
                let target = grabbed.or_else(|| self.virtual_window_at((x, y)));
                self.leave_virtual_pointer(thread, pointer_window, target);
                let Some(window) = target else {
                    self.virtual_pointer_in_no_window(thread, pointer_window);
                    return self.virtual_dropped("not_found", "no window of an app is there");
                };
                let Some(rect) = self
                    .windows
                    .iter()
                    .find(|w| w.surface == window)
                    .map(|w| self.window_rect(w))
                else {
                    return self.virtual_dropped("not_found", "window closed");
                };
                let mut local = ((x.floor() as i32) - rect.x, (y.floor() as i32) - rect.y);
                if grabbed.is_some() {
                    // Clamp grabbed drag coordinates to window bounds to match implicit pointer grab behavior.
                    local = (
                        local.0.clamp(0, (rect.width - 1).max(0)),
                        local.1.clamp(0, (rect.height - 1).max(0)),
                    );
                }
                let result = self.agent_input_pointer_move_op(reply, thread, &window_id(window), local.0, local.1, 0);
                // Reset pointer window on a refused move so subsequent clicks do not hit the stale window.
                if matches!(result, Some(Err(_))) {
                    self.virtual_pointer_in_no_window(thread, pointer_window);
                }
                result
            }
            VirtualEvent::Button { button, pressed } => {
                let pressed_in = self
                    .agent_input
                    .threads
                    .get(thread)
                    .and_then(|st| st.held_buttons.iter().find(|&&(_, held)| held == button))
                    .map(|&(window, _)| window);
                let target = if pressed { pointer_window } else { pressed_in };
                let Some(window) = target else {
                    return self.virtual_dropped("not_found", "the Agent's pointer is in no window");
                };
                if !BUTTONS.contains(&button) {
                    return self.virtual_dropped("invalid_request", "not a pointer button");
                }
                let held = st_holds_button(self, thread, window, button);
                if !pressed && !held {
                    return self.virtual_dropped("invalid_request", "that button is not held");
                }
                let result = self.agent_input_pointer_button_op(reply, thread, &window_id(window), button, pressed, 0);
                if !pressed && matches!(result, Some(Err(_))) {
                    self.force_release_agent_button(thread, window, button);
                }
                if pressed && matches!(result, Some(Ok(_))) {
                    // Transfer agent keyboard focus to the pressed window, matching human click-to-focus.
                    self.set_agent_keyboard_window(thread, window);
                }
                result
            }
            VirtualEvent::Scroll { dx, dy } => {
                let (Some(window), Some(pos)) = (pointer_window, pointer_pos) else {
                    return self.virtual_dropped("not_found", "the Agent's pointer is in no window");
                };
                self.agent_input_scroll_op(
                    AgentWindowOp {
                        reply,
                        thread,
                        window_id: &window_id(window),
                        wait_ms: 0,
                    },
                    pos,
                    dx,
                    dy,
                )
            }
        };
        match result {
            None => Ran::InFlight,
            Some(Ok(_)) => Ran::Done(None),
            Some(Err((code, message))) => self.virtual_dropped(code, &message),
        }
    }

    /// The Agent's pointer is in no window, and its drawn pointer goes.
    fn virtual_pointer_in_no_window(&mut self, thread: &str, from: Option<SurfaceId>) {
        // Suppress pointer leave while a button pressed in that window remains held for its release.
        let held_there = from.is_some_and(|window| st_holds_any_button(self, thread, window));
        if !held_there {
            self.leave_virtual_pointer(thread, from, None);
        }
        if let Some(st) = self.agent_input.threads.get_mut(thread) {
            st.pointer_window = None;
            st.pointer_pos = None;
        }
        if from.is_some_and(|from| self.window_is_shown(from)) {
            self.queue_redraw_all();
        }
    }

    /// A thread's socket is closing: what waits in its queue is dropped, and
    /// every key and button it holds down is let go while the thread can
    /// still be named.
    pub(crate) fn virtual_input_socket_closing(&mut self, thread_socket: u64) {
        let Some(thread) = self.thread_id_for_socket(thread_socket).map(str::to_string) else {
            return;
        };
        let others_serve_thread = self
            .thread_sockets
            .sockets
            .values()
            .any(|sock| sock.id != thread_socket && sock.thread_id == thread);
        if others_serve_thread {
            // When other sockets serve the thread, release only devices owned by this disconnecting socket.
            let keyboards: Vec<VirtualDeviceId> = self
                .virtual_input
                .keyboards
                .iter()
                .filter(|(_, k)| k.thread_socket == thread_socket)
                .map(|(id, _)| *id)
                .collect();
            for device in keyboards {
                self.forget_virtual_keyboard(device);
            }
            let pointers: Vec<VirtualDeviceId> = self
                .virtual_input
                .pointers
                .iter()
                .filter(|(_, p)| p.thread_socket == thread_socket)
                .map(|(id, _)| *id)
                .collect();
            for device in pointers {
                self.forget_virtual_pointer(device);
            }
            return;
        }
        self.virtual_input
            .keyboards
            .retain(|_, k| k.thread_socket != thread_socket);
        self.virtual_input
            .pointers
            .retain(|_, p| p.thread_socket != thread_socket);
        let queues: Vec<u64> = self
            .virtual_input
            .queues
            .iter()
            .filter(|(_, q)| q.thread == thread)
            .map(|(id, _)| *id)
            .collect();
        for id in &queues {
            if let Some(queue) = self.virtual_input.queues.remove(id) {
                if let Some(timer) = queue.timer {
                    self.event_loop.cancel_timer(timer);
                }
                self.virtual_input.dropped += queue.events.len() as u64;
                for event in &queue.events {
                    self.refuse_give_keyboard(event, "unavailable", "thread socket is closed");
                }
            }
        }
        self.cancel_virtual_paced_ops(&queues);
        self.release_everything_agent_holds(&thread);
    }

    /// A `give_keyboard` whose answer is no longer wanted: its op was
    /// destroyed, or its client went. It is taken from the queue and does
    /// nothing.
    pub(crate) fn forget_queued_give_keyboard(&mut self, wanted: impl Fn(&AgentOpReplyTarget) -> bool) {
        for queue in self.virtual_input.queues.values_mut() {
            queue.events.retain(
                |event| !matches!(event, VirtualEvent::GiveKeyboard { reply: Some(reply), .. } if wanted(reply)),
            );
        }
    }

    /// The descriptors the virtual keyboards' keymaps hold, each counted once.
    pub(crate) fn virtual_keymap_descriptors(&self) -> usize {
        let mut ids: Vec<u64> = self
            .virtual_input
            .keyboards
            .values()
            .filter_map(|k| k.keymap.as_ref().map(|keymap| keymap.id))
            .chain(self.agent_input.client_keymap.values().map(|keymap| keymap.id))
            .chain(self.virtual_input.queues.values().flat_map(|q| {
                q.events.iter().filter_map(|event| match event {
                    VirtualEvent::Key(key) => Some(key.keymap.id),
                    _ => None,
                })
            }))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids.len()
    }

    fn virtual_dropped(&mut self, code: &str, message: &str) -> Ran {
        self.virtual_input.dropped += 1;
        log::debug!("a virtual input event was dropped: {code}: {message}");
        Ran::Done(None)
    }

    /// The window of an app under a point on the desktop, on the workspace
    /// showing there. `None` over the bar, the Agent's surface, an ask, the
    /// lock screen, or nothing.
    fn virtual_window_at(&self, (x, y): (f64, f64)) -> Option<SurfaceId> {
        let (hit, _) = self.surface_under(x, y)?;
        let root = self.root_of(hit);
        if self.layers.iter().any(|l| l.surface == root) || self.is_agent_surface_root(hit) || self.is_lock_screen(root)
        {
            return None;
        }
        let toplevel = self.toplevel_of(root).unwrap_or(root);
        self.windows
            .iter()
            .any(|w| w.surface == toplevel && !self.is_agent_window(toplevel))
            .then_some(toplevel)
    }

    /// The Agent's pointer leaves the window it was in when a virtual pointer
    /// takes it to another, or to none.
    fn leave_virtual_pointer(&mut self, thread: &str, from: Option<SurfaceId>, to: Option<SurfaceId>) {
        let Some(from) = from.filter(|from| Some(*from) != to) else {
            return;
        };
        let Some(client_id) = self.surfaces.get(&from).map(|s| s.client) else {
            return;
        };
        let held_by_thread = self
            .agent_input
            .client_pointer_focus
            .get(&client_id)
            .is_some_and(|(surface, holder)| {
                let root = self.root_of(*surface);
                self.toplevel_of(root).unwrap_or(root) == from
                    && matches!(holder, crate::model::agent_input::FocusHolder::Agent(t) if t == thread)
            });
        if held_by_thread {
            self.leave_client_pointer(client_id);
        }
    }
}

fn st_holds_any_button(state: &State, thread: &str, window: SurfaceId) -> bool {
    state
        .agent_input
        .threads
        .get(thread)
        .is_some_and(|st| st.held_buttons.iter().any(|&(held, _)| held == window))
}

fn st_holds_button(state: &State, thread: &str, window: SurfaceId, button: u32) -> bool {
    state
        .agent_input
        .threads
        .get(thread)
        .is_some_and(|st| st.held_buttons.contains(&(window, button)))
}

/// `value` held within `[start, start + length)`.
pub(super) fn clamp_into(value: f64, start: i32, length: i32) -> f64 {
    let low = f64::from(start);
    let high = f64::from(start) + f64::from(length.max(1)) - 1.0;
    value.clamp(low, high)
}
