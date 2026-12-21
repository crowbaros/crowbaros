//! xdg-activation: the window that answers the person's launch comes to them.
//!
//! Only the token in the reply to the shell's `launching` activates a window,
//! once, within [`crate::model::launches::LAUNCH_AGE`]. A client that asks
//! for a token is given one that activates nothing.

use std::{borrow::Cow, time::Instant};

use fulcrum_wire::protocol::xdg_activation_v1::{xdg_activation_token_v1, xdg_activation_v1};

use crate::{
    State,
    agent_workspaces::is_agent_workspace,
    client::{ObjectKind, ProtocolError},
    log,
    model::ids::{ClientId, SurfaceId, random_handle, window_id},
};

/// The `xdg_activation_v1` version Fulcrum offers.
pub(crate) const XDG_ACTIVATION_VERSION: u32 = 1;

impl State {
    /// The shell is about to start an app for the person: the token that
    /// lets the app's window come to them.
    pub(crate) fn announce_launch(&mut self) -> Result<String, String> {
        let token = random_handle().map_err(|error| format!("no random bytes for a token: {error}"))?;
        self.note_launching();
        self.launches_mut().announce(token.clone(), Instant::now());
        Ok(token)
    }

    pub(crate) fn activation_request(
        &mut self,
        client_id: ClientId,
        request: xdg_activation_v1::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            xdg_activation_v1::Request::Destroy => Ok(()),
            xdg_activation_v1::Request::GetActivationToken { id } => self.dispatching_client(client_id).create(
                id,
                Cow::Borrowed(xdg_activation_token_v1::NAME),
                Some(&xdg_activation_token_v1::INFO),
                1,
                ObjectKind::ActivationToken { committed: false },
            ),
            xdg_activation_v1::Request::Activate { token, surface } => {
                let surface = self.checked_surface(client_id, surface);
                self.answer_launch(&token, surface);
                Ok(())
            }
        }
    }

    /// Spends the token of the person's launch on the window that answers it.
    /// Whether the token stood for a launch.
    pub(crate) fn answer_launch(&mut self, token: &str, surface: SurfaceId) -> bool {
        let Some(announced) = self.launches_mut().answer(token, Instant::now()) else {
            return false;
        };
        if self.workspace_of(surface).is_some() {
            self.bring_launched_window(surface);
        } else {
            self.launches_mut().open_with(surface, announced);
        }
        true
    }

    pub(crate) fn activation_token_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        request: xdg_activation_token_v1::Request,
    ) -> Result<(), ProtocolError> {
        if matches!(request, xdg_activation_token_v1::Request::Destroy) {
            return Ok(());
        }
        let client = self.dispatching_client(client_id);
        let Some(ObjectKind::ActivationToken { committed }) =
            client.objects.get_mut(&object).map(|object| &mut object.kind)
        else {
            return Ok(());
        };
        if *committed {
            return Err(ProtocolError {
                object,
                code: xdg_activation_token_v1::error::ALREADY_USED,
                message: "the token was already committed".into(),
            });
        }
        if matches!(request, xdg_activation_token_v1::Request::Commit) {
            *committed = true;
            let token = random_handle().unwrap_or_default();
            client.send(object, xdg_activation_token_v1::Event::Done { token });
        }
        Ok(())
    }

    /// Marks a thread's new window as one the person opens from a window they
    /// are using, as with Ctrl+N: they hold the app with a key or a button of
    /// their own. Not where it may be an Agent's: one pressed something in
    /// the app a moment before, or a thread is starting an app, which may
    /// hand its start to this one. It opens for them if they are still there
    /// when it maps ([`State::follows_the_person`]).
    pub(crate) fn note_window_the_person_opens(&mut self, surface: SurfaceId) {
        let client = self.live_surface(surface).client;
        if self.thread_of_surface_client(surface).is_some()
            && self.is_toplevel(surface)
            && self.is_beside_the_persons_window(surface)
            && !self.an_app_is_starting()
            && self.is_held_by_human_alone(client)
        {
            self.launches_mut().follow(surface, Instant::now());
        }
    }

    /// Brings the window that answered the person's launch to them, and
    /// gives it the keyboard, or while the desktop is locked, their
    /// attention. One they can already see stays where it is. A visit to an
    /// Agent's workspace on the window's display ends. With no display, the
    /// window stays where it is.
    pub(crate) fn bring_launched_window(&mut self, surface: SurfaceId) {
        let Some(output) = self.output_for_new_window() else {
            return;
        };
        log::info!("windows: {} comes to the person", window_id(surface));
        self.unminimize_window(surface);
        if let Some(from) = self.workspace_of(surface)
            && is_agent_workspace(from)
            && !self.window_is_in_view(surface)
        {
            self.bring_from_agent_workspace(surface, from, output);
        }
        if let Some(workspace) = self.workspace_of(surface)
            && let Some(output) = self.output_of_window(surface)
            && workspace == self.workspace()
            && is_agent_workspace(self.workspace_on_output(output))
        {
            self.end_agent_workspace_visit();
        }
        if self.locked() {
            self.raise(surface);
        } else {
            self.focus_window(surface);
        }
        let focused = self.keyboard_focus_surface().map(|focus| self.root_of(focus)) == Some(surface);
        if let Some(window) = self.window_mut(surface) {
            window.attention = !focused;
        }
    }
}
