use std::{collections::VecDeque, time::Instant};

use super::{BUTTONS, MAX_QUEUED_VIRTUAL_EVENTS, Ran, VIRTUAL_KEY_PACE, VirtualDeviceId};
use crate::{
    State,
    agent_input::{AgentWindowOp, BUSY, PROGRAM_WAIT},
    event_loop::TimerKey,
    log,
    model::{
        agent_input::VirtualKey,
        agent_ops::AgentOpReplyTarget,
        ids::{ClientId, SurfaceId, parse_window_id, window_id},
        virtual_input::{PointerAt, Queue, VirtualEvent},
    },
};

impl State {
    /// Puts an event in its thread's queue, and runs the queue. Returns
    /// whether it was queued.
    pub(super) fn enqueue_virtual(&mut self, thread_socket: u64, event: VirtualEvent) -> bool {
        let Some(thread) = self.thread_id_for_socket(thread_socket).map(str::to_string) else {
            self.virtual_input.note_dropped(1);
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

    fn keyboard_not_given(&mut self, thread: &str, event: &VirtualEvent) {
        if self.is_keyboard_elsewhere(thread, event) {
            self.agent_keyboard_in_no_window(thread);
        }
    }

    fn enqueue_for_thread(&mut self, thread: String, event: VirtualEvent) -> bool {
        let id = match self.virtual_input.queue_of(&thread) {
            Some(id) => id,
            None => self.virtual_input.next(),
        };
        let queue = self.virtual_input.queue_or_insert_with(id, || Queue {
            thread,
            events: VecDeque::new(),
            waiting: false,
            gliding: false,
            pointer_lost: false,
            timer: None,
            asks_about: None,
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
            self.virtual_input.note_dropped(1);
            return false;
        }
        if queue.events.len() >= MAX_QUEUED_VIRTUAL_EVENTS && !event.is_release() {
            if matches!(event, VirtualEvent::Motion(_)) {
                queue.pointer_lost = true;
            }
            self.virtual_input.note_dropped(1);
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
        self.run_virtual_queue(id, None);
        true
    }

    /// Runs a thread's queue until it is empty, an op is in flight, the pace
    /// holds the next key, or the program of the next event's window has to be
    /// asked about first. `not_told` is a window whose program nobody told in
    /// time: its events run now, and are refused.
    fn run_virtual_queue(&mut self, id: u64, not_told: Option<SurfaceId>) {
        loop {
            let Some(queue) = self.virtual_input.queue_mut(id) else {
                return;
            };
            if queue.waiting {
                return;
            }
            if let Some(window) = self.window_to_ask_about_first(id)
                && not_told != Some(window)
            {
                self.wait_for_program(id, window);
                return;
            }
            let Some(queue) = self.virtual_input.queue_mut(id) else {
                return;
            };
            let Some(event) = queue.events.pop_front() else {
                // Keep empty queues while `pointer_lost` is set until an absolute move or socket close.
                if !queue.pointer_lost {
                    self.virtual_input.take_queue(id);
                }
                return;
            };
            let thread = queue.thread.clone();
            let motion = matches!(event, VirtualEvent::Motion(_));
            match self.run_virtual_event(id, &thread, event) {
                Ran::InFlight => {
                    if let Some(queue) = self.virtual_input.queue_mut(id) {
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
                    if let Some(queue) = self.virtual_input.queue_mut(id) {
                        queue.waiting = true;
                        queue.timer = Some(timer);
                    }
                    return;
                }
            }
        }
    }

    pub(crate) fn virtual_input_timer(&mut self, id: u64) {
        let mut not_told = None;
        if let Some(queue) = self.virtual_input.queue_mut(id) {
            queue.timer = None;
            queue.waiting = false;
            not_told = queue.asks_about.take();
        }
        self.run_virtual_queue(id, not_told);
    }

    fn window_to_ask_about_first(&mut self, id: u64) -> Option<SurfaceId> {
        let queue = self.virtual_input.queue(id)?;
        let event = queue.events.front().filter(|event| !event.is_release())?;
        let st = self.agent_input.thread(&queue.thread);
        let window = match event {
            VirtualEvent::GiveKeyboard { window, .. } => parse_window_id(window),
            VirtualEvent::Key(_) => st?.keyboard_window,
            VirtualEvent::Button { .. } | VirtualEvent::Scroll { .. } => st?.pointer_window,
            VirtualEvent::Motion(at) => st
                .and_then(|st| st.held_buttons.first().map(|&(window, _)| window))
                .or_else(|| match *at {
                    PointerAt::Desktop(x, y) => self.virtual_window_at((x, y)),
                    PointerAt::WindowBy(..) | PointerAt::WindowAt(..) => st?.keyboard_window,
                }),
        }?;
        let thread = queue.thread.clone();
        let window = self.window_to_ask_about(&thread, window)?;
        (!self.person_stepped_in_to(&thread, window)).then_some(window)
    }

    fn wait_for_program(&mut self, id: u64, window: SurfaceId) {
        let timer = self
            .event_loop
            .set_timer(Instant::now() + PROGRAM_WAIT, TimerKey::VirtualInput(id));
        if let Some(queue) = self.virtual_input.queue_mut(id) {
            queue.waiting = true;
            queue.timer = Some(timer);
            queue.asks_about = Some(window);
        }
        self.ask_program_first(window);
    }

    pub(crate) fn virtual_input_program_told(&mut self, client: ClientId) {
        for (id, thread, window) in self.virtual_input.queues_asking() {
            if self.surface(window).is_none_or(|surface| surface.client != client) {
                continue;
            }
            if let Some(queue) = self.virtual_input.queue_mut(id) {
                queue.waiting = false;
                queue.asks_about = None;
                if let Some(timer) = queue.timer.take() {
                    self.event_loop.cancel_timer(timer);
                }
            }
            self.while_just_told(&thread, window, |state| state.run_virtual_queue(id, None));
        }
    }

    /// Runs one event through the Agent's pointer. A refusal drops it.
    fn run_virtual_event(&mut self, queue: u64, thread: &str, event: VirtualEvent) -> Ran {
        let reply = AgentOpReplyTarget::Virtual { queue };
        // Serialize one op at a time per thread, except releases which only undo prior input.
        if !event.is_release() && self.agent_input.has_pending_paced_for_thread(thread) {
            if matches!(event, VirtualEvent::Motion(_))
                && let Some(queue) = self.virtual_input.queue_mut(queue)
            {
                // Mark pointer position lost when a motion is dropped so subsequent presses/scrolls wait for an absolute move.
                queue.pointer_lost = true;
            }
            self.refuse_give_keyboard(&event, BUSY.0, BUSY.1);
            self.keyboard_not_given(thread, &event);
            return self.virtual_dropped("busy", "another paced op is in flight for this thread");
        }
        let st = self.agent_input.thread(thread);
        let pointer_window = st.and_then(|st| st.pointer_window);
        let pointer_pos = st.and_then(|st| st.pointer_pos);
        let keyboard_window = st.and_then(|st| st.keyboard_window);
        let grabbed = st.and_then(|st| st.held_buttons.first().map(|&(window, _)| window));
        let result = match event {
            VirtualEvent::GiveKeyboard { ref window, reply } => {
                let result = self.agent_input_give_keyboard_op(thread, window);
                if result.is_err() {
                    self.keyboard_not_given(thread, &event);
                }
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
                        .window_stack()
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
                    .window_stack()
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
                    .thread(thread)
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

    /// A thread's socket is closing: what waits in its queue is dropped, and
    /// every key and button it holds down is let go while the thread can
    /// still be named.
    pub(crate) fn virtual_input_socket_closing(&mut self, thread_socket: u64) {
        let Some(thread) = self.thread_id_for_socket(thread_socket).map(str::to_string) else {
            return;
        };
        let others_serve_thread = self.thread_sockets.another_serves(thread_socket, &thread);
        if others_serve_thread {
            // When other sockets serve the thread, release only devices owned by this disconnecting socket.
            let keyboards = self.virtual_input.keyboards_of_socket(thread_socket);
            for device in keyboards {
                self.forget_virtual_keyboard(device);
            }
            let pointers = self.virtual_input.pointers_of_socket(thread_socket);
            for device in pointers {
                self.forget_virtual_pointer(device);
            }
            return;
        }
        self.virtual_input.forget_devices_of_socket(thread_socket);
        let queues = self.virtual_input.queues_of(&thread);
        for id in &queues {
            if let Some(queue) = self.virtual_input.take_queue(*id) {
                if let Some(timer) = queue.timer {
                    self.event_loop.cancel_timer(timer);
                }
                self.virtual_input.note_dropped(queue.events.len() as u64);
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
        for queue in self.virtual_input.queues_mut() {
            queue.events.retain(
                |event| !matches!(event, VirtualEvent::GiveKeyboard { reply: Some(reply), .. } if wanted(reply)),
            );
        }
    }

    fn virtual_dropped(&mut self, code: &str, message: &str) -> Ran {
        self.virtual_input.note_dropped(1);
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
        self.window_stack()
            .iter()
            .any(|w| w.surface == toplevel && !self.is_agent_window(toplevel))
            .then_some(toplevel)
    }

    /// The window that has the thread's Agent's keyboard, with its size.
    fn virtual_keyboard_window(&self, thread: &str) -> Option<(SurfaceId, (i32, i32))> {
        let surface = self.agent_input.thread(thread)?.keyboard_window?;
        let window = self.window_stack().iter().find(|w| w.surface == surface)?;
        let rect = self.window_rect(window);
        (rect.width > 0 && rect.height > 0).then_some((surface, (rect.width, rect.height)))
    }

    pub(crate) fn forget_virtual_keyboard(&mut self, device: VirtualDeviceId) {
        let Some(keyboard) = self.virtual_input.take_keyboard(device) else {
            return;
        };
        if let Some(keymap) = keyboard.keymap {
            for key in keyboard.pressed {
                self.enqueue_virtual(
                    keyboard.thread_socket,
                    VirtualEvent::Key(VirtualKey {
                        keymap: keymap.clone(),
                        modifiers: keyboard.modifiers,
                        key: Some((key, false)),
                    }),
                );
            }
        }
    }

    pub(crate) fn forget_virtual_pointer(&mut self, device: VirtualDeviceId) {
        let Some(pointer) = self.virtual_input.take_pointer(device) else {
            return;
        };
        for button in pointer.pressed {
            self.enqueue_virtual(pointer.thread_socket, VirtualEvent::Button { button, pressed: false });
        }
    }
}

fn st_holds_button(state: &State, thread: &str, window: SurfaceId, button: u32) -> bool {
    state
        .agent_input
        .thread(thread)
        .is_some_and(|st| st.held_buttons.contains(&(window, button)))
}

/// `value` held within `[start, start + length)`.
pub(super) fn clamp_into(value: f64, start: i32, length: i32) -> f64 {
    let low = f64::from(start);
    let high = f64::from(start) + f64::from(length.max(1)) - 1.0;
    value.clamp(low, high)
}
