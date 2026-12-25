//! Events to the shell: a message to each of its control connections, with
//! no reply.

use crate::{State, json::quote, log, model::control::ControlConnection};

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

    pub(crate) fn authority_connected(&self, id: u64) -> bool {
        self.controls.connection(id).is_some()
    }

    pub(crate) fn answer_authority(&mut self, id: u64, message: &str) {
        self.controls.queue(id, message);
        if !self.controls.flush(&mut self.event_loop, id) {
            self.close_control(id);
        }
    }

    pub(crate) fn answer_authority_in_secret(&mut self, id: u64, message: &[u8]) {
        if !self.controls.send_secret(id, message) {
            log::warning!("closed an unlock authority's connection that could not take a password");
            self.close_control(id);
        }
    }

    /// Lets go of a control connection, and of the clipboard history if it
    /// kept it.
    pub(crate) fn close_control(&mut self, id: u64) {
        self.clipboard.owner_gone(&mut self.event_loop, id);
        self.controls.close(&mut self.event_loop, id);
    }
}
