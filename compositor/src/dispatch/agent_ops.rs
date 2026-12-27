//! Requests on `crowbar_agent_ops_v1`: each op reaches the Agent's input,
//! its virtual keyboard, or a window's tree.

use std::borrow::Cow;

use fulcrum_wire::{
    NewId,
    protocol::crowbar_agent_v1::{crowbar_agent_clipboard_read_v1, crowbar_agent_ops_v1},
};

use crate::{
    State,
    agent_ops::protocol_button_to_evdev,
    client::{ObjectKind, ProtocolError},
    model::{agent_input::WindowOp, ids::ClientId},
    shares::AskedRecording,
};

impl State {
    fn window_op(
        &mut self,
        (client_id, ops_object, thread): (ClientId, u32, Option<&str>),
        id: NewId,
        window_id: &str,
        wait_ms: u32,
        op: Result<WindowOp, &'static str>,
    ) -> Result<(), ProtocolError> {
        let target = self.create_agent_op_object(client_id, ops_object, id)?;
        let Some(thread) = thread else {
            self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
            return Ok(());
        };
        if !self.check_wayland_op_budget(target, thread, matches!(op, Ok(WindowOp::Wait))) {
            return Ok(());
        }
        match op {
            Ok(op) => self.agent_window_op(target, thread, window_id, u64::from(wait_ms), op),
            Err(message) => self.finish_agent_op(target, Err(("invalid_request", message))),
        }
        Ok(())
    }

    /// Handles requests on `crowbar_agent_ops_v1`.
    pub(crate) fn agent_ops_request(
        &mut self,
        client_id: ClientId,
        object_id: u32,
        request: crowbar_agent_ops_v1::Request,
    ) -> Result<(), ProtocolError> {
        let thread = self.thread_id_for_client(client_id);
        let asker = (client_id, object_id, thread.as_deref());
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
            } => self.window_op(asker, id, &window_id, wait_ms, Ok(WindowOp::PointerMove { at: (x, y) }))?,
            crowbar_agent_ops_v1::Request::PointerButton {
                id,
                window_id,
                button,
                state,
                wait_ms,
            } => {
                let op = protocol_button_to_evdev(button).and_then(|button| match state {
                    crowbar_agent_ops_v1::button_state::RELEASED => {
                        Ok(WindowOp::PointerButton { button, pressed: false })
                    }
                    crowbar_agent_ops_v1::button_state::PRESSED => {
                        Ok(WindowOp::PointerButton { button, pressed: true })
                    }
                    _ => Err("state must be released (0) or pressed (1)"),
                });
                self.window_op(asker, id, &window_id, wait_ms, op)?;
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
                let op = protocol_button_to_evdev(button).map(|button| WindowOp::Click {
                    at: (x, y),
                    button,
                    count,
                });
                self.window_op(asker, id, &window_id, wait_ms, op)?;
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
                let op = protocol_button_to_evdev(button).map(|button| WindowOp::Drag {
                    from: (from_x, from_y),
                    to: (to_x, to_y),
                    button,
                });
                self.window_op(asker, id, &window_id, wait_ms, op)?;
            }
            crowbar_agent_ops_v1::Request::Scroll {
                id,
                window_id,
                x,
                y,
                dx,
                dy,
                wait_ms,
            } => self.window_op(
                asker,
                id,
                &window_id,
                wait_ms,
                Ok(WindowOp::Scroll { at: (x, y), dx, dy }),
            )?,
            crowbar_agent_ops_v1::Request::Key {
                id,
                window_id,
                key,
                wait_ms,
            } => self.window_op(asker, id, &window_id, wait_ms, Ok(WindowOp::Key(key)))?,
            crowbar_agent_ops_v1::Request::Text {
                id,
                window_id,
                text,
                wait_ms,
            } => self.window_op(asker, id, &window_id, wait_ms, Ok(WindowOp::Text(text)))?,
            crowbar_agent_ops_v1::Request::Wait { id, window_id, wait_ms } => {
                self.window_op(asker, id, &window_id, wait_ms, Ok(WindowOp::Wait))?;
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
