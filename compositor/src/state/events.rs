//! Events to the shell: a message to each of its control connections, with
//! no reply. Also what the unlock authority is asked and has told: the
//! person's password for an identity check, and which clients run a program
//! whose windows only the person may use.

use crate::{
    State,
    json::quote,
    log,
    model::{
        control::{ControlConnection, PreviewStatus, WorkspacePreview},
        ids::{ClientId, SurfaceId},
        windows::Window,
        xdg::ProgramKnown,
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

    pub(crate) fn window_blocks_preview(&self, window: &Window, preview: &WorkspacePreview) -> bool {
        window.thread.as_ref() != Some(&preview.thread)
            || self.is_agent_window(window.surface)
            || self.only_the_person_uses(window.surface)
    }

    pub(crate) fn check_workspace_preview_window(&mut self, surface: SurfaceId) {
        self.update_workspace_previews(|state, preview| {
            if state
                .preview_windows(preview.workspace)
                .any(|window| window.surface == surface && state.window_blocks_preview(window, preview))
            {
                PreviewStatus::Unavailable
            } else {
                preview.status
            }
        });
    }

    pub(crate) fn end_workspace_previews_where(&mut self, end: impl Fn(&WorkspacePreview) -> bool) {
        self.update_workspace_previews(|_, preview| {
            if end(preview) {
                PreviewStatus::Ended
            } else {
                preview.status
            }
        });
    }

    pub(crate) fn update_workspace_previews(&mut self, status: impl Fn(&Self, &WorkspacePreview) -> PreviewStatus) {
        let changes: Vec<_> = self
            .controls
            .previews()
            .filter_map(|(id, preview)| {
                let next = status(self, preview);
                (next != preview.status).then_some((id, preview.number, next))
            })
            .collect();
        for (id, number, next) in changes {
            let Some(connection) = self.controls.connection_mut(id) else {
                continue;
            };
            let event = match next {
                PreviewStatus::Ended | PreviewStatus::Unavailable => {
                    connection.close_preview(number);
                    let unavailable = next == PreviewStatus::Unavailable;
                    format!(r#"{{"event":"workspace_preview_ended","preview":{number},"unavailable":{unavailable}}}"#)
                }
                PreviewStatus::Visible | PreviewStatus::Paused => {
                    let Some(preview) = connection.previews.iter_mut().find(|p| p.number == number) else {
                        continue;
                    };
                    preview.status = next;
                    let visible = next == PreviewStatus::Visible;
                    format!(r#"{{"event":"workspace_preview_visibility","preview":{number},"visible":{visible}}}"#)
                }
            };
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

    pub(crate) fn is_program_told(&self, window: SurfaceId) -> bool {
        !self.controls.has_authority()
            || self
                .xdg_surface(window)
                .is_some_and(|xdg| xdg.program == ProgramKnown::Told)
    }

    pub(crate) fn ask_program_of(&mut self, client: ClientId) {
        if !self.controls.programs().is_person_only(client) {
            self.controls.programs_mut().ask_about(client);
            self.ask_next_program();
        }
    }

    pub(crate) fn authority_tells_programs(&mut self, connection: u64) {
        self.controls.programs_mut().has_teller(connection);
        self.ask_next_program();
    }

    pub(crate) fn program_told(&mut self, connection: u64, person_only: bool) -> Result<Option<ClientId>, String> {
        let programs = self.controls.programs_mut();
        let client = programs.take_asked(connection).ok_or("no program was asked about")?;
        let is_the_persons = person_only && self.client(client).is_some();
        if is_the_persons {
            log::info!("client {client}: only the person may use its windows");
            self.controls.programs_mut().keep_for_the_person(client);
        } else {
            self.program_goes_from(client, ProgramKnown::Asked, ProgramKnown::Told);
        }
        self.ask_next_program();
        Ok(is_the_persons.then_some(client))
    }

    fn program_goes_from(&mut self, client: ClientId, from: ProgramKnown, to: ProgramKnown) {
        for window in self.toplevels_of(client) {
            if let Some(xdg) = self.find_xdg_mut(window)
                && xdg.program == from
            {
                xdg.program = to;
            }
        }
    }

    pub(crate) fn forget_program(&mut self, client: ClientId) {
        self.controls.programs_mut().forget(client);
    }

    fn ask_next_program(&mut self) {
        while let Some((teller, asked)) = self.controls.programs_mut().next_question() {
            if let Some(client) = self.client(asked) {
                let pid = client.pid.unwrap_or(0);
                self.program_goes_from(asked, ProgramKnown::NotAsked, ProgramKnown::Asked);
                self.answer_authority(teller, &format!(r#"{{"reply":"process","pid":{pid}}}"#));
                return;
            }
            self.controls.programs_mut().take_asked(teller);
        }
    }

    /// Lets go of a control connection, and of the clipboard history if it
    /// kept it.
    pub(crate) fn close_control(&mut self, id: u64) {
        self.clipboard.owner_gone(&mut self.event_loop, id);
        self.controls.programs_mut().teller_gone(id);
        self.controls.close(&mut self.event_loop, id);
    }
}
