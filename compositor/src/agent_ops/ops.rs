use std::borrow::Cow;

use fulcrum_wire::protocol::crowbar_agent_v1::{
    crowbar_agent_clipboard_read_v1, crowbar_agent_op_v1, crowbar_agent_ops_v1,
};

use super::{MAX_PENDING_WAYLAND_OPS_PER_CLIENT, op_reason_code, protocol_button_to_evdev};
use crate::{
    State,
    agent_input::AgentWindowOp,
    client::{ObjectKind, ProtocolError},
    model::{agent_ops::AgentOpReplyTarget, ids::ClientId},
};

impl State {
    /// Sends the final `done` or `refused` result for an Agent input/wait op.
    pub(crate) fn finish_agent_op(&mut self, target: AgentOpReplyTarget, result: Result<bool, (&str, &str)>) {
        match target {
            AgentOpReplyTarget::Virtual { queue } => self.virtual_op_finished(queue, result.is_ok()),
            AgentOpReplyTarget::Wayland { client_id, object_id } => {
                let Some(client) = self.clients.get_mut(&client_id) else {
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

    fn count_pending_wayland_ops_for_client(&self, client_id: ClientId) -> usize {
        let paced = self
            .agent_input
            .pending_paced
            .values()
            .filter(
                |p| matches!(p.target.reply, AgentOpReplyTarget::Wayland { client_id: cid, .. } if cid == client_id),
            )
            .count();
        let waits = self
            .agent_input
            .pending_waits
            .values()
            .filter(|p| matches!(p.reply, AgentOpReplyTarget::Wayland { client_id: cid, .. } if cid == client_id))
            .count();
        paced + waits
    }

    fn create_agent_op_object(
        &mut self,
        client_id: ClientId,
        ops_object: u32,
        id: fulcrum_wire::NewId,
    ) -> Result<AgentOpReplyTarget, ProtocolError> {
        let version = self
            .clients
            .get(&client_id)
            .and_then(|c| c.objects.get(&ops_object))
            .map_or(1, |o| o.version);
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.create(
                id,
                Cow::Borrowed(crowbar_agent_op_v1::NAME),
                Some(&crowbar_agent_op_v1::INFO),
                version,
                ObjectKind::AgentOp,
            )?;
        }
        Ok(AgentOpReplyTarget::Wayland {
            client_id,
            object_id: id.0,
        })
    }

    fn check_wayland_op_budget(&mut self, target: AgentOpReplyTarget, thread: &str, is_wait: bool) -> bool {
        let AgentOpReplyTarget::Wayland { client_id, .. } = target else {
            return true;
        };
        if self.count_pending_wayland_ops_for_client(client_id) >= MAX_PENDING_WAYLAND_OPS_PER_CLIENT {
            self.finish_agent_op(target, Err(("busy", "too many pending Agent ops on this client")));
            return false;
        }
        if !is_wait
            && self
                .agent_input
                .pending_paced
                .values()
                .any(|p| p.target.thread == thread)
        {
            self.finish_agent_op(
                target,
                Err(("busy", "another paced input op is already in flight for this thread")),
            );
            return false;
        }
        true
    }

    /// Handles requests on `crowbar_agent_ops_v1`.
    pub(crate) fn agent_ops_request(
        &mut self,
        client_id: ClientId,
        object_id: u32,
        request: crowbar_agent_ops_v1::Request,
    ) -> Result<(), ProtocolError> {
        let thread = self.thread_id_for_client(client_id);
        match request {
            crowbar_agent_ops_v1::Request::Destroy => {
                self.agent_ops.ops_watchers.remove(&(client_id, object_id));
                self.agent_ops
                    .reported_holds
                    .retain(|&(cid, oid, _)| !(cid == client_id && oid == object_id));
            }
            crowbar_agent_ops_v1::Request::PointerMove {
                id,
                window_id,
                x,
                y,
                wait_ms,
            } => {
                let target = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                if !self.check_wayland_op_budget(target, &thread, false) {
                    return Ok(());
                }
                if let Some(res) =
                    self.agent_input_pointer_move_op(target, &thread, &window_id, x, y, u64::from(wait_ms))
                {
                    self.finish_agent_op(target, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
            crowbar_agent_ops_v1::Request::PointerButton {
                id,
                window_id,
                button,
                state,
                wait_ms,
            } => {
                let target = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                if !self.check_wayland_op_budget(target, &thread, false) {
                    return Ok(());
                }
                let evdev_button = match protocol_button_to_evdev(button) {
                    Ok(b) => b,
                    Err(msg) => {
                        self.finish_agent_op(target, Err(("invalid_request", msg)));
                        return Ok(());
                    }
                };
                let pressed = match state {
                    crowbar_agent_ops_v1::button_state::RELEASED => false,
                    crowbar_agent_ops_v1::button_state::PRESSED => true,
                    _ => {
                        self.finish_agent_op(
                            target,
                            Err(("invalid_request", "state must be released (0) or pressed (1)")),
                        );
                        return Ok(());
                    }
                };
                if let Some(res) = self.agent_input_pointer_button_op(
                    target,
                    &thread,
                    &window_id,
                    evdev_button,
                    pressed,
                    u64::from(wait_ms),
                ) {
                    self.finish_agent_op(target, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
            crowbar_agent_ops_v1::Request::Click {
                id,
                window_id,
                x,
                y,
                button,
                count,
                wait_ms,
            } => {
                let target = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                if !self.check_wayland_op_budget(target, &thread, false) {
                    return Ok(());
                }
                let evdev_button = match protocol_button_to_evdev(button) {
                    Ok(b) => b,
                    Err(msg) => {
                        self.finish_agent_op(target, Err(("invalid_request", msg)));
                        return Ok(());
                    }
                };
                if let Some(res) = self.agent_input_click_op(
                    AgentWindowOp {
                        reply: target,
                        thread: &thread,
                        window_id: &window_id,
                        wait_ms: u64::from(wait_ms),
                    },
                    (x, y),
                    evdev_button,
                    count,
                ) {
                    self.finish_agent_op(target, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
            crowbar_agent_ops_v1::Request::Drag {
                id,
                window_id,
                from_x,
                from_y,
                to_x,
                to_y,
                button,
                wait_ms,
            } => {
                let target = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                if !self.check_wayland_op_budget(target, &thread, false) {
                    return Ok(());
                }
                let evdev_button = match protocol_button_to_evdev(button) {
                    Ok(b) => b,
                    Err(msg) => {
                        self.finish_agent_op(target, Err(("invalid_request", msg)));
                        return Ok(());
                    }
                };
                if let Some(res) = self.agent_input_drag_op(
                    AgentWindowOp {
                        reply: target,
                        thread: &thread,
                        window_id: &window_id,
                        wait_ms: u64::from(wait_ms),
                    },
                    (from_x, from_y),
                    (to_x, to_y),
                    evdev_button,
                ) {
                    self.finish_agent_op(target, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
            crowbar_agent_ops_v1::Request::Scroll {
                id,
                window_id,
                x,
                y,
                dx,
                dy,
                wait_ms,
            } => {
                let target = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                if !self.check_wayland_op_budget(target, &thread, false) {
                    return Ok(());
                }
                if let Some(res) = self.agent_input_scroll_op(
                    AgentWindowOp {
                        reply: target,
                        thread: &thread,
                        window_id: &window_id,
                        wait_ms: u64::from(wait_ms),
                    },
                    (x, y),
                    dx,
                    dy,
                ) {
                    self.finish_agent_op(target, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
            crowbar_agent_ops_v1::Request::Key {
                id,
                window_id,
                key,
                wait_ms,
            } => {
                let target = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                if !self.check_wayland_op_budget(target, &thread, false) {
                    return Ok(());
                }
                if let Some(res) = self.agent_input_key_op(target, &thread, &window_id, &key, u64::from(wait_ms)) {
                    self.finish_agent_op(target, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
            crowbar_agent_ops_v1::Request::Text {
                id,
                window_id,
                text,
                wait_ms,
            } => {
                let target = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                if !self.check_wayland_op_budget(target, &thread, false) {
                    return Ok(());
                }
                if let Some(res) = self.agent_input_text_op(target, &thread, &window_id, &text, u64::from(wait_ms)) {
                    self.finish_agent_op(target, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
            crowbar_agent_ops_v1::Request::Wait { id, window_id, wait_ms } => {
                let target = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                if !self.check_wayland_op_budget(target, &thread, true) {
                    return Ok(());
                }
                if let Some(res) = self.agent_input_wait_op(target, &thread, &window_id, u64::from(wait_ms)) {
                    self.finish_agent_op(target, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
            crowbar_agent_ops_v1::Request::ReadClipboard {
                id,
                kind,
                source,
                token,
            } => {
                let (version, active_reads) = self
                    .clients
                    .get(&client_id)
                    .map(|c| {
                        let ver = c.objects.get(&object_id).map_or(1, |o| o.version);
                        let reads = c
                            .objects
                            .values()
                            .filter(|o| matches!(o.kind, ObjectKind::AgentClipboardRead))
                            .count();
                        (ver, reads)
                    })
                    .unwrap_or((1, 0));
                if let Some(client) = self.clients.get_mut(&client_id) {
                    client.create(
                        id,
                        Cow::Borrowed(crowbar_agent_clipboard_read_v1::NAME),
                        Some(&crowbar_agent_clipboard_read_v1::INFO),
                        version,
                        ObjectKind::AgentClipboardRead,
                    )?;
                }
                if active_reads >= crate::limits::CLIENT_AGENT_CLIPBOARD_READS {
                    self.send_clipboard_refused(
                        client_id,
                        id.0,
                        crowbar_agent_clipboard_read_v1::reason::BUSY,
                        "too many active clipboard reads",
                    );
                    return Ok(());
                }
                self.handle_wayland_read_clipboard(client_id, id.0, thread, kind, source, token);
            }
            crowbar_agent_ops_v1::Request::GiveKeyboard { id, window_id } => {
                let target = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                self.give_keyboard_in_order(&thread, &window_id, Some(target));
            }
            crowbar_agent_ops_v1::Request::ReadTree { id, window_id } => {
                let version = self
                    .clients
                    .get(&client_id)
                    .and_then(|c| c.objects.get(&object_id))
                    .map_or(1, |o| o.version);
                self.read_tree(client_id, id, version, thread, &window_id)?;
            }
        }
        Ok(())
    }

    /// Handles requests on `crowbar_agent_op_v1` (cancels any in-flight op on `destroy`).
    pub(crate) fn agent_op_request(
        &mut self,
        client_id: ClientId,
        object_id: u32,
        request: crowbar_agent_op_v1::Request,
    ) {
        match request {
            crowbar_agent_op_v1::Request::Destroy => {
                self.cancel_wayland_op(client_id, object_id);
            }
        }
    }

    /// Handles requests on `crowbar_agent_clipboard_read_v1`.
    pub(crate) fn agent_clipboard_read_request(&mut self, request: crowbar_agent_clipboard_read_v1::Request) {
        match request {
            crowbar_agent_clipboard_read_v1::Request::Destroy => {}
        }
    }

    /// Cleans up all `crowbar_agent_context_v1`, `crowbar_agent_ops_v1`, and
    /// in-flight `crowbar_agent_op_v1` state owned by `client_id` on disconnect.
    pub(crate) fn forget_client_agent_ops(&mut self, client_id: ClientId) {
        self.agent_ops.context_watchers.retain(|&(cid, _), _| cid != client_id);
        self.agent_ops.ops_watchers.retain(|&(cid, _), _| cid != client_id);
        self.agent_ops.reported_holds.retain(|&(cid, _, _)| cid != client_id);
        self.cancel_wayland_ops_for_client(client_id);
    }
}
