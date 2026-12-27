//! What an op of the Agent's hears back, and the stop: `done` or `refused`
//! on a `crowbar_agent_op_v1` object, a virtual event's queue let go on, and
//! `stop` to every thread's socket.
//!
//! The Agent's input answers through here, and so do the requests that
//! reach it. Nothing here calls the Agent's input or what asks it for an op.

use std::time::Instant;

use fulcrum_wire::protocol::crowbar_agent_v1::{crowbar_agent_op_v1, crowbar_agent_ops_v1};

use crate::{
    State,
    event_loop::TimerKey,
    model::{
        agent_ops::AgentOpReplyTarget,
        ids::{SurfaceId, parse_window_id},
        virtual_input::VirtualEvent,
    },
};

fn op_reason_code(code: &str) -> u32 {
    use crowbar_agent_op_v1::reason;
    match code {
        "not_shared" => reason::NOT_SHARED,
        "person_only" => reason::PERSON_ONLY,
        "stepped_in" => reason::STEPPED_IN,
        "in_use" => reason::IN_USE,
        "locked" => reason::LOCKED,
        "stopped" => reason::STOPPED,
        "not_found" => reason::NOT_FOUND,
        "not_visible" => reason::NOT_VISIBLE,
        "invalid_request" => reason::INVALID_REQUEST,
        "busy" => reason::BUSY,
        _ => reason::UNAVAILABLE,
    }
}

impl State {
    /// Sends the final `done` or `refused` result for an Agent input/wait op.
    pub(crate) fn finish_agent_op(&mut self, target: AgentOpReplyTarget, result: Result<bool, (&str, &str)>) {
        match target {
            AgentOpReplyTarget::Virtual { queue } => self.virtual_op_finished(queue, result.is_ok()),
            AgentOpReplyTarget::Wayland { client_id, object_id } => {
                let Some(client) = self.client_mut(client_id) else {
                    return;
                };
                if !client.objects.contains_key(&object_id) {
                    return;
                }
                match result {
                    Ok(drawn) => {
                        client.send(
                            object_id,
                            crowbar_agent_op_v1::Event::Done {
                                drawn: u32::from(drawn),
                            },
                        );
                    }
                    Err((code, msg)) => {
                        client.send(
                            object_id,
                            crowbar_agent_op_v1::Event::Refused {
                                reason: op_reason_code(code),
                                message: msg.to_string(),
                            },
                        );
                    }
                }
            }
        }
    }

    /// A virtual event's op that was in flight has answered.
    fn virtual_op_finished(&mut self, id: u64, done: bool) {
        if !done {
            self.virtual_input.note_dropped(1);
        }
        let Some(queue) = self.virtual_input.queue_mut(id) else {
            return;
        };
        let refused_glide = queue.gliding && !done;
        queue.gliding = false;
        if refused_glide {
            // Leave the pointer in no window if a glide fails partway so later clicks cannot hit the intermediate target.
            let thread = queue.thread.clone();
            let from = self.agent_thread(&thread).and_then(|st| st.pointer_window);
            self.virtual_pointer_in_no_window(&thread, from);
        }
        self.virtual_queue_goes_on(id);
    }

    pub(crate) fn virtual_queues_look_again(&mut self, ended: impl Fn(&Self, &str, SurfaceId) -> bool) {
        for (id, thread, window) in self.virtual_input.queues_asking() {
            if !ended(self, &thread, window) {
                continue;
            }
            let timer = self.virtual_input.queue_mut(id).and_then(|queue| {
                queue.asks_about = None;
                queue.timer.take()
            });
            if let Some(timer) = timer {
                self.cancel_timer(timer);
            }
            self.virtual_queue_goes_on(id);
        }
    }

    pub(crate) fn drop_virtual_events(&mut self, why: (&str, &str)) -> Vec<String> {
        let dropped: Vec<_> = self
            .virtual_input
            .queues_mut()
            .map(|queue| (queue.thread.clone(), std::mem::take(&mut queue.events)))
            .collect();
        let mut keyboards_not_given = Vec::new();
        for (thread, events) in dropped {
            self.virtual_input.note_dropped(events.len() as u64);
            if events.iter().any(|event| matches!(event, VirtualEvent::Motion(_))) {
                let from = self.agent_thread(&thread).and_then(|st| st.pointer_window);
                self.virtual_pointer_in_no_window(&thread, from);
            }
            for event in &events {
                if self.is_keyboard_elsewhere(&thread, event) {
                    keyboards_not_given.push(thread.clone());
                }
                if let VirtualEvent::GiveKeyboard { reply: Some(reply), .. } = event {
                    self.finish_agent_op(*reply, Err(why));
                }
            }
        }
        self.virtual_queues_look_again(|_, _, _| true);
        keyboards_not_given
    }

    pub(crate) fn is_keyboard_elsewhere(&self, thread: &str, given: &VirtualEvent) -> bool {
        let VirtualEvent::GiveKeyboard { window, .. } = given else {
            return false;
        };
        self.agent_thread(thread)
            .and_then(|st| st.keyboard_window)
            .is_some_and(|has_it| parse_window_id(window) != Some(has_it))
    }

    fn virtual_queue_goes_on(&mut self, id: u64) {
        let Some(queue) = self.virtual_input.queue_mut(id) else {
            return;
        };
        queue.waiting = false;
        if queue.timer.is_none() && !queue.events.is_empty() {
            // Schedule the next event via timer to avoid re-entering completion callbacks.
            queue.waiting = true;
            let timer = self.set_timer(Instant::now(), TimerKey::VirtualInput(id));
            if let Some(queue) = self.virtual_input.queue_mut(id) {
                queue.timer = Some(timer);
            }
        }
    }

    /// Emits `crowbar_agent_ops_v1.stop(active)` to every bound ops object.
    pub(crate) fn notify_agent_stop(&mut self, active: bool) {
        let targets = self.agent_ops.ops_watchers();
        let active = u32::from(active);
        for (client_id, object_id) in targets {
            if let Some(client) = self.client_mut(client_id) {
                client.send(object_id, crowbar_agent_ops_v1::Event::Stop { active });
            }
        }
    }
}
