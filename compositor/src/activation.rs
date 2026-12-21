//! xdg-activation: the window that answers the person's launch comes to them.
//!
//! An app that runs already is often handed a launch by the process the
//! launch started, and answers it with a window it has or a new one. That
//! process may be a thread's, whose windows open in its Agent's workspace.
//! So Fulcrum gives the shell a token for each launch it announces
//! (`launching`), the launcher puts the token in the app's environment, and
//! the app passes it to whichever process answers. The window that process
//! activates with the token is the one the person asked for: it comes to
//! their workspace, on the display the pointer is on, and takes the
//! keyboard. One in a workspace on view stays where it is, and one on
//! another of the nine is shown there. It stays the thread's where a thread
//! opened it, and no other window moves but its dialogs and the windows it
//! belongs to.
//!
//! A token works once, within [`crate::model::launches::LAUNCH_AGE`]. Only
//! the shell's announcement makes one that works. A client that asks for a
//! token is given one, as the protocol has it, that activates nothing, so
//! neither an app nor a thread can move the person's keyboard with it.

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
        self.note_launching();
        let token = random_handle().map_err(|error| format!("no random bytes for a token: {error}"))?;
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
                if let Some(announced) = self.launches_mut().answer(&token, Instant::now()) {
                    if self.workspace_of(surface).is_some() {
                        self.bring_launched_window(surface);
                    } else {
                        self.launches_mut().open_with(surface, announced);
                    }
                }
                Ok(())
            }
        }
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

    /// Brings the window that answered the person's launch to them, and
    /// gives it the keyboard.
    pub(crate) fn bring_launched_window(&mut self, surface: SurfaceId) {
        log::info!("windows: {} answers the person's launch", window_id(surface));
        if let Some(from) = self.workspace_of(surface)
            && is_agent_workspace(from)
            && !self.workspace_is_showing(from)
        {
            let to = self.workspace();
            self.carry_to_new_window_output(surface, from, to);
            self.move_to_workspace(surface, to);
        }
        self.focus_window(surface);
    }
}
