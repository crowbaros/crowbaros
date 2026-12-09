//! Events to the shell: a message to each of its control connections, with
//! no reply.

use crate::{State, json::quote, model::control::ControlConnection};

impl State {
    /// Sends an event to every shell control connection that has stated the
    /// version: a message with no reply. The unlock authority hears none.
    pub(crate) fn control_event(&mut self, name: &str) {
        self.send_control_event(format!("{{\"event\":{}}}", quote(name)));
    }

    /// The same, for an event that carries fields: `fields` is the rest of
    /// its object, as JSON.
    pub(crate) fn control_event_with(&mut self, name: &str, fields: &str) {
        self.send_control_event(format!("{{\"event\":{},{fields}}}", quote(name)));
    }

    fn send_control_event(&mut self, event: String) {
        for id in self.controls.ids_where(ControlConnection::hears_events) {
            self.controls.queue(id, &event);
            if !self.controls.flush(&mut self.event_loop, id) {
                self.close_control(id);
            }
        }
    }

    /// Lets go of a control connection, and of the clipboard history if it
    /// kept it.
    pub(crate) fn close_control(&mut self, id: u64) {
        self.clipboard.owner_gone(&mut self.event_loop, id);
        self.controls.close(&mut self.event_loop, id);
    }
}
