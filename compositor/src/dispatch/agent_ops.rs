//! Requests on `crowbar_agent_ops_v1`: each op reaches the Agent's input,
//! its virtual keyboard, or a window's tree.

use std::borrow::Cow;

use fulcrum_wire::protocol::crowbar_agent_v1::{crowbar_agent_clipboard_read_v1, crowbar_agent_ops_v1};

use crate::{
    State,
    agent_input::AgentWindowOp,
    agent_ops::protocol_button_to_evdev,
    client::{ObjectKind, ProtocolError},
    model::{ids::ClientId, trees::TreeAct},
    shares::AskedRecording,
};

impl State {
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
                self.agent_ops.forget_ops((client_id, object_id));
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
                let (version, active_reads) = self.client(client_id).map_or((1, 0), |c| {
                    let ver = c.objects.get(&object_id).map_or(1, |o| o.version);
                    let reads = c
                        .objects
                        .values()
                        .filter(|o| matches!(o.kind, ObjectKind::AgentClipboardRead))
                        .count();
                    (ver, reads)
                });
                if let Some(client) = self.client_mut(client_id) {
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
            crowbar_agent_ops_v1::Request::Record {
                id,
                window_id,
                display,
                desktop_sound,
                seconds,
                microphone,
                microphone_name,
                microphone_description,
            } => {
                let (version, pid) = self.client(client_id).map_or((1, None), |client| {
                    let version = client.objects.get(&object_id).map_or(1, |ops| ops.version);
                    (version, client.pid)
                });
                let asked = AskedRecording {
                    thread,
                    from_lever: self.is_levers_process(pid),
                    window: window_id,
                    display,
                    desktop_sound,
                    seconds,
                    microphone: [microphone, microphone_name, microphone_description],
                };
                self.thread_asks_to_record(client_id, id, version, asked)?;
            }
            crowbar_agent_ops_v1::Request::ActOnTree {
                id,
                window_id,
                revision,
                command,
                node,
                action,
                wait_ms,
            } => {
                let reply = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(reply, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                if self.check_wayland_op_budget(reply, &thread, false) {
                    let op = AgentWindowOp {
                        reply,
                        thread: &thread,
                        window_id: &window_id,
                        wait_ms: wait_ms.into(),
                    };
                    if let Err((code, message)) = self.agent_tree_act(
                        op,
                        TreeAct {
                            revision,
                            command,
                            node,
                            action,
                        },
                    ) {
                        self.finish_agent_op(reply, Err((code, &message)));
                    }
                }
            }
            crowbar_agent_ops_v1::Request::ReadTree { id, window_id } => {
                let version = self
                    .client(client_id)
                    .and_then(|c| c.objects.get(&object_id))
                    .map_or(1, |o| o.version);
                self.read_tree(client_id, id, version, thread, &window_id)?;
            }
        }
        Ok(())
    }
}
