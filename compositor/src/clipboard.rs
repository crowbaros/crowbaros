//! Bounded, volatile history for the shell alone (ADR 0039).
use crate::State;
use fulcrum_wire::protocol::wayland::wl_data_source;
use rustix::pipe::{PipeFlags, pipe_with};

impl State {
    pub(crate) fn clipboard_start(&mut self, owner: u64) {
        self.clipboard.start(&mut self.event_loop, owner);
    }
    pub(crate) fn clipboard_history(&self) -> String {
        self.clipboard.history_reply()
    }
    pub(crate) fn clear_clipboard_history(&mut self) {
        self.clipboard.clear_history(&mut self.event_loop);
    }
    pub(crate) fn cancel_clipboard_capture(&mut self) {
        self.clipboard.cancel_capture(&mut self.event_loop);
    }
    pub(crate) fn clipboard_timeout(&mut self, generation: u64) {
        self.clipboard.timeout(&mut self.event_loop, generation);
    }
    pub(crate) fn capture_clipboard(&mut self) {
        self.cancel_clipboard_capture();
        if self.locked() || !self.clipboard.has_owner() {
            return;
        }
        let Some(source) = self.data.selection.and_then(|id| self.data.sources.get(&id)) else {
            return;
        };
        let Some(mime) = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"]
            .into_iter()
            .find(|mime| source.mime_types.iter().any(|m| m == mime))
        else {
            return;
        };
        let (client_id, object) = (source.client, source.object);
        if self.may_hold_descriptor(client_id).is_err() {
            return;
        }
        let Ok((read, write)) = pipe_with(PipeFlags::CLOEXEC) else {
            return;
        };
        // Only our end is nonblocking: clients may write with ordinary I/O.
        if rustix::fs::fcntl_setfl(&read, rustix::fs::OFlags::NONBLOCK).is_err() {
            return;
        }
        if !self.clipboard.begin_capture(&mut self.event_loop, read) {
            return;
        }
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.send(
                object,
                wl_data_source::Event::Send {
                    mime_type: mime.into(),
                    fd: write,
                },
            );
        }
    }
    pub(crate) fn clipboard_ready(&mut self) {
        let Some(bytes) = self.clipboard.read_capture(&mut self.event_loop) else {
            return;
        };
        if !self.locked()
            && let Ok(text) = String::from_utf8(bytes)
        {
            self.clipboard.remember(text);
            self.control_event("clipboard_changed");
        }
    }
}
