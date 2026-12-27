//! Events to the shell: a message to each of its control connections, with
//! no reply. Also what the unlock authority is asked and has told: the
//! person's password for an identity check, and which clients run a program
//! whose windows only the person may use.

use crate::{
    State,
    json::quote,
    log,
    model::{
        control::ControlConnection,
        ids::{ClientId, SurfaceId},
    },
};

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

    pub(crate) fn only_the_person_uses(&self, window: SurfaceId) -> bool {
        self.surface(window)
            .is_some_and(|surface| self.controls.programs().is_person_only(surface.client))
    }

    pub(crate) fn objects_an_agent_reaches(&self, client: ClientId, keyboard: bool) -> Vec<u32> {
        if self.controls.programs().is_person_only(client) {
            Vec::new()
        } else {
            self.objects_of(client, keyboard)
        }
    }

    pub(crate) fn must_ask_its_program(&self, thread: &str, window: SurfaceId) -> bool {
        self.controls.has_authority()
            && !self.only_the_person_uses(window)
            && self.window_owner(window).is_none_or(|owner| owner != thread)
            && !self.controls.programs().is_just_told(thread, window)
    }

    pub(crate) fn ask_program_of_new_client(&mut self, client: ClientId) {
        if self.controls.has_authority() {
            self.controls.programs_mut().ask_last(client);
            self.ask_next_program();
        }
    }

    pub(crate) fn ask_program_first(&mut self, window: SurfaceId) {
        if let Some(client) = self.surface(window).map(|surface| surface.client) {
            self.controls.programs_mut().ask_first(client);
            self.ask_next_program();
        }
    }

    pub(crate) fn authority_tells_programs(&mut self, connection: u64) {
        self.controls.programs_mut().take_teller(connection);
        self.ask_next_program();
    }

    pub(crate) fn program_told(&mut self, connection: u64, person_only: bool) -> Result<Option<ClientId>, String> {
        let programs = self.controls.programs_mut();
        let client = programs.take_asked(connection).ok_or("no program was asked about")?;
        let asked_again = programs.is_waiting(client);
        if person_only && self.client(client).is_some() {
            log::info!("client {client}: only the person may use its windows");
            self.controls.programs_mut().keep_for_the_person(client);
        }
        self.ask_next_program();
        Ok((person_only || !asked_again).then_some(client))
    }

    pub(crate) fn while_just_told(&mut self, thread: &str, window: SurfaceId, act: impl FnOnce(&mut Self)) {
        self.controls
            .programs_mut()
            .set_just_told(Some((thread.to_string(), window)));
        act(self);
        self.controls.programs_mut().set_just_told(None);
    }

    pub(crate) fn forget_program(&mut self, client: ClientId) {
        self.controls.programs_mut().forget(client);
    }

    fn ask_next_program(&mut self) {
        if let Some((teller, client)) = self.controls.programs_mut().next_question() {
            let pid = self.client(client).and_then(|client| client.pid).unwrap_or(0);
            self.answer_authority(teller, &format!(r#"{{"reply":"process","pid":{pid}}}"#));
        }
    }

    /// Lets go of a control connection, and of the clipboard history if it
    /// kept it.
    pub(crate) fn close_control(&mut self, id: u64) {
        self.clipboard.owner_gone(&mut self.event_loop, id);
        self.controls.close(&mut self.event_loop, id);
    }
}
