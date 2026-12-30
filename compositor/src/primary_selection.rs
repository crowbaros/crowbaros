//! The primary selection: `zwp_primary_selection_device_manager_v1`, what a
//! person selects and pastes with the middle button.
//!
//! Every client is offered it, under the clipboard's rules (see
//! `data_device.rs`). It works between the shell and every app, as on any
//! desktop: there is one primary selection, and the client that holds the
//! keyboard is offered it, as it gains the keyboard and when the selection
//! changes.

use std::borrow::Cow;

use fulcrum_wire::{
    NewId, ObjectId,
    protocol::primary_selection_unstable_v1::{
        zwp_primary_selection_device_manager_v1, zwp_primary_selection_device_v1, zwp_primary_selection_offer_v1,
        zwp_primary_selection_source_v1,
    },
};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    data_device::{CLIENT_MIME_BYTES, SOURCE_MIME_TYPES},
    model::{
        agent_input::{FocusHolder, Selection},
        ids::{ClientId, PrimaryOfferId, PrimarySourceId},
        primary_selection::PrimarySource,
    },
};

/// The `zwp_primary_selection_device_manager_v1` version Fulcrum offers.
pub(crate) const PRIMARY_SELECTION_VERSION: u32 = 1;

impl State {
    pub(crate) fn primary_manager_request(
        &mut self,
        client_id: ClientId,
        version: u32,
        request: zwp_primary_selection_device_manager_v1::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            zwp_primary_selection_device_manager_v1::Request::CreateSource { id } => {
                self.primary.next += 1;
                let source = self.primary.next;
                self.create_primary_object(
                    client_id,
                    id,
                    zwp_primary_selection_source_v1::NAME,
                    version,
                    ObjectKind::PrimarySource(source),
                )?;
                self.primary.sources.insert(
                    source,
                    PrimarySource {
                        client: client_id,
                        object: id.0,
                        mime_types: Vec::new(),
                    },
                );
            }
            zwp_primary_selection_device_manager_v1::Request::GetDevice { id, .. } => {
                self.create_primary_object(
                    client_id,
                    id,
                    zwp_primary_selection_device_v1::NAME,
                    version,
                    ObjectKind::PrimaryDevice,
                )?;
                if let Some(agent_thread) = self.agent_selection_holder_for_client(client_id) {
                    let src = self.agent_thread(&agent_thread).and_then(|t| t.primary);
                    self.offer_specific_primary_on(client_id, id.0, src);
                } else if self.keyboard_client() == Some(client_id) {
                    self.offer_primary_on(client_id, id.0);
                    self.person_holds_selection_for(client_id);
                }
            }
            zwp_primary_selection_device_manager_v1::Request::Destroy => {}
        }
        Ok(())
    }

    fn create_primary_object(
        &mut self,
        client_id: ClientId,
        id: NewId,
        interface: &'static str,
        version: u32,
        kind: ObjectKind,
    ) -> Result<(), ProtocolError> {
        let info = fulcrum_wire::protocol::interface(interface);
        let client = self.dispatching_client(client_id);
        client.create(id, Cow::Borrowed(interface), info, version, kind)
    }

    pub(crate) fn primary_source_request(
        &mut self,
        client_id: ClientId,
        source: PrimarySourceId,
        request: zwp_primary_selection_source_v1::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            zwp_primary_selection_source_v1::Request::Offer { mime_type } => {
                let held = self.mime_bytes_held(client_id) + self.primary_mime_bytes_held(client_id);
                let Some(data) = self.primary.sources.get_mut(&source) else {
                    return Ok(());
                };
                if data.mime_types.contains(&mime_type) {
                    return Ok(());
                }
                if data.mime_types.len() >= SOURCE_MIME_TYPES || held + mime_type.len() > CLIENT_MIME_BYTES {
                    return Err(ProtocolError {
                        object: 1,
                        code: fulcrum_wire::protocol::wayland::wl_display::error::NO_MEMORY,
                        message: format!(
                            "a source may offer {SOURCE_MIME_TYPES} MIME types, and a client's sources \
                             {CLIENT_MIME_BYTES} bytes of them"
                        ),
                    });
                }
                data.mime_types.push(mime_type);
            }
            zwp_primary_selection_source_v1::Request::Destroy => self.forget_primary_source(source),
        }
        Ok(())
    }

    pub(crate) fn primary_device_request(
        &mut self,
        client_id: ClientId,
        request: zwp_primary_selection_device_v1::Request,
    ) {
        let zwp_primary_selection_device_v1::Request::SetSelection { source, serial } = request else {
            return;
        };
        let new = source.and_then(|source| self.primary_source_of(client_id, source));
        if let Some(bridge) = self.agent_input.pending_bridge_write(client_id, serial) {
            if let Some((_, Some(old))) = bridge.primary.replace((serial, new))
                && Some(old) != new
            {
                self.cancel_primary_source(old);
            }
            return;
        }
        match self.selection_writer(client_id, serial, Selection::Primary) {
            Some(FocusHolder::Agent(thread)) => {
                self.set_agent_primary_selection(&thread, new);
                return;
            }
            None => {
                if let Some(source) = new {
                    self.cancel_primary_source(source);
                }
                if let Some(thread) = self.agent_selection_holder_for_client(client_id) {
                    let current = self.agent_thread(&thread).and_then(|state| state.primary);
                    self.offer_primary_source_to_client(client_id, current);
                } else if self.keyboard_client() == Some(client_id) {
                    self.offer_primary_selection(client_id);
                    self.person_holds_selection_for(client_id);
                }
                return;
            }
            Some(FocusHolder::Human) => {}
        }
        let old = std::mem::replace(&mut self.primary.selection, new);
        if let Some(old) = old.filter(|old| Some(*old) != new) {
            self.cancel_primary_source(old);
        }
        if let Some(client_id) = self.keyboard_client()
            && self.agent_selection_holder_for_client(client_id).is_none()
        {
            self.offer_primary_selection(client_id);
            self.person_holds_selection_for(client_id);
        }
    }

    fn primary_source_of(&self, client_id: ClientId, object: ObjectId) -> Option<PrimarySourceId> {
        match self.client(client_id)?.objects.get(&object.0)?.kind {
            ObjectKind::PrimarySource(source) => Some(source),
            _ => None,
        }
    }

    pub(crate) fn primary_offer_request(
        &mut self,
        offer: PrimaryOfferId,
        request: zwp_primary_selection_offer_v1::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            zwp_primary_selection_offer_v1::Request::Receive { mime_type, fd } => {
                let Some((receiver, source)) = self.primary.offers.get(&offer).copied() else {
                    return Ok(());
                };
                let Some(data) = self.primary.sources.get(&source) else {
                    return Ok(());
                };
                if !crate::selection::visible_type(data.client, receiver, &mime_type)
                    || !data.mime_types.contains(&mime_type)
                {
                    return Ok(());
                }
                let (client_id, object) = (data.client, data.object);
                // Check fd reserve before passing the descriptor on to the source client (`data_device.rs`).
                self.may_hold_descriptor(receiver).map_err(|over| ProtocolError {
                    object: 1,
                    code: fulcrum_wire::protocol::wayland::wl_display::error::NO_MEMORY,
                    message: format!("no paste: {over}"),
                })?;
                if let Some(client) = self.client_mut(client_id) {
                    client.send(object, zwp_primary_selection_source_v1::Event::Send { mime_type, fd });
                }
            }
            zwp_primary_selection_offer_v1::Request::Destroy => self.forget_primary_offer(offer),
        }
        Ok(())
    }

    /// Lets go of a source, when it is destroyed or its client is gone. If
    /// it was the primary selection there is none, and the client with the
    /// keyboard hears so.
    pub(crate) fn forget_primary_source(&mut self, source: PrimarySourceId) {
        if self.primary.sources.remove(&source).is_none() {
            return;
        }
        self.forget_agent_primary_source(source);
        if self.primary.selection == Some(source) {
            self.primary.selection = None;
            if let Some(client_id) = self.keyboard_client()
                && self.agent_selection_holder_for_client(client_id).is_none()
            {
                self.offer_primary_selection(client_id);
                self.person_holds_selection_for(client_id);
            }
        }
    }

    pub(crate) fn forget_primary_offer(&mut self, offer: PrimaryOfferId) {
        self.primary.offers.remove(&offer);
    }

    /// Returns `(client_id, object_id, mime)` when `client_id` currently owns
    /// the person's primary selection and offers UTF-8 text.
    pub(crate) fn primary_selection_for_client(&self, client_id: ClientId) -> Option<(ClientId, u32, String)> {
        let source_id = self.primary.selection?;
        let data = self.primary.sources.get(&source_id)?;
        if data.client != client_id {
            return None;
        }
        let mime = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"]
            .into_iter()
            .find(|mime| data.mime_types.iter().any(|m| m == mime))?;
        Some((data.client, data.object, mime.to_string()))
    }
}
