//! The data device: `wl_data_device_manager`, its sources, each seat's data
//! device, and the offers it makes.
//!
//! Every client is offered it. Copy, paste, and drag and drop
//! work between the shell and every app, as on any desktop: there is one
//! selection, offered to the client that holds the keyboard, as it gains it
//! and when the selection changes. A drag can drop on any client. The
//! person's act moves the data.

use std::borrow::Cow;

use fulcrum_wire::{
    NewId,
    protocol::wayland::{wl_data_device, wl_data_device_manager, wl_data_source},
};

use fulcrum_wire::protocol::wayland::wl_data_offer;

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    drag::{DragStart, EVERY_ACTION},
    model::{
        agent_input::{FocusHolder, Selection},
        data_device::DataSource,
        drag::{AgentDrag, Drag, DragOffer},
        ids::{ClientId, OfferId, SourceId},
        surface::Role,
    },
};

pub use crate::model::data_device::CLIENT_OFFERS;

/// The `wl_data_device_manager` version Fulcrum offers.
pub const DATA_DEVICE_MANAGER_VERSION: u32 = 3;
/// MIME types one source may offer.
pub const SOURCE_MIME_TYPES: usize = 64;
/// Bytes of MIME types one client's sources may hold in all.
pub const CLIENT_MIME_BYTES: usize = 64 * 1024;

impl State {
    pub(crate) fn data_device_manager_request(
        &mut self,
        client_id: ClientId,
        version: u32,
        request: wl_data_device_manager::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            wl_data_device_manager::Request::CreateDataSource { id } => {
                let source = self.data.allocate_source_id();
                self.create_data_object(
                    client_id,
                    id,
                    wl_data_source::NAME,
                    version,
                    ObjectKind::DataSource(source),
                )?;
                self.data.insert_source(
                    source,
                    DataSource {
                        client: client_id,
                        object: id.0,
                        version,
                        mime_types: Vec::new(),
                        actions: None,
                        used: false,
                    },
                );
            }
            wl_data_device_manager::Request::GetDataDevice { id, .. } => {
                self.create_data_object(client_id, id, wl_data_device::NAME, version, ObjectKind::DataDevice)?;
                // Deliver matching selection on creation without exposing human clipboard while an agent holds selection or wire focus.
                if let Some(agent_thread) = self.agent_selection_holder_for_client(client_id) {
                    let src = self.agent_thread(&agent_thread).and_then(|t| t.clipboard);
                    self.offer_specific_source_on(client_id, id.0, src);
                } else if self.keyboard_client() == Some(client_id) {
                    self.offer_selection_on(client_id, id.0);
                    self.person_holds_selection_for(client_id);
                }
            }
            // A destructor, from a version Fulcrum does not offer.
            wl_data_device_manager::Request::Release => {}
        }
        Ok(())
    }

    fn create_data_object(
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

    pub(crate) fn data_source_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        source: SourceId,
        request: wl_data_source::Request,
    ) -> Result<(), ProtocolError> {
        let fail = |code, message: String| ProtocolError { object, code, message };
        match request {
            wl_data_source::Request::Offer { mime_type } => {
                let held = self.mime_bytes_held(client_id) + self.primary_mime_bytes_held(client_id);
                if !self
                    .data
                    .offer_mime_type(source, mime_type, SOURCE_MIME_TYPES, held, CLIENT_MIME_BYTES)
                {
                    return Err(ProtocolError {
                        object: 1,
                        code: fulcrum_wire::protocol::wayland::wl_display::error::NO_MEMORY,
                        message: format!(
                            "a source may offer {SOURCE_MIME_TYPES} MIME types, and a client's sources \
                             {CLIENT_MIME_BYTES} bytes of them"
                        ),
                    });
                }
            }
            wl_data_source::Request::Destroy => self.forget_source(source),
            wl_data_source::Request::SetActions { dnd_actions } => {
                let Some(data) = self.data.source(source) else {
                    return Ok(());
                };
                if dnd_actions & !EVERY_ACTION != 0 {
                    return Err(fail(
                        wl_data_source::error::INVALID_ACTION_MASK,
                        format!("{dnd_actions:#x} is not a set of drag-and-drop actions"),
                    ));
                }
                if data.actions.is_some() {
                    return Err(fail(
                        wl_data_source::error::INVALID_ACTION_MASK,
                        "the actions of a source are set once".into(),
                    ));
                }
                if data.used {
                    return Err(fail(
                        wl_data_source::error::INVALID_SOURCE,
                        "the actions of a source are set before it is used".into(),
                    ));
                }
                self.data.set_source_actions(source, dnd_actions);
            }
        }
        Ok(())
    }

    pub(crate) fn data_device_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        request: wl_data_device::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            wl_data_device::Request::SetSelection { source, serial } => {
                let new = match source {
                    Some(source) => {
                        let source = self.use_source(client_id, object, source)?;
                        if let Some(data) = self.data.source(source)
                            && data.actions.is_some()
                        {
                            return Err(ProtocolError {
                                object: data.object,
                                code: wl_data_source::error::INVALID_SOURCE,
                                message: "a source with drag actions cannot be a selection".into(),
                            });
                        }
                        Some(source)
                    }
                    None => None,
                };
                if let Some(bridge) = self.agent_input.pending_bridge_write(client_id, serial) {
                    if let Some((_, Some(old))) = bridge.clipboard.replace((serial, new))
                        && Some(old) != new
                    {
                        self.cancel_source(old);
                    }
                    return Ok(());
                }
                match self.selection_writer(client_id, serial, Selection::Clipboard) {
                    Some(FocusHolder::Agent(thread)) => {
                        self.set_agent_clipboard(&thread, new);
                        return Ok(());
                    }
                    None => {
                        if let Some(source) = new {
                            self.cancel_source(source);
                        }
                        if let Some(thread) = self.agent_selection_holder_for_client(client_id) {
                            let current = self.agent_thread(&thread).and_then(|state| state.clipboard);
                            self.offer_source_to_client(client_id, current);
                        } else if self.keyboard_client() == Some(client_id) {
                            self.offer_selection(client_id);
                            self.person_holds_selection_for(client_id);
                        }
                        return Ok(());
                    }
                    Some(FocusHolder::Human) => {}
                }
                let old = self.data.replace_selection(new);
                if let Some(old) = old.filter(|old| Some(*old) != new) {
                    self.cancel_source(old);
                }
                self.capture_clipboard();
                self.offer_selection_to_keyboard();
            }
            wl_data_device::Request::StartDrag {
                source,
                origin,
                icon,
                serial,
            } => {
                self.start_drag(
                    client_id,
                    object,
                    DragStart {
                        source,
                        origin,
                        icon,
                        serial,
                    },
                )?;
            }
            wl_data_device::Request::Release => self.drag_device_released(client_id, object),
        }
        Ok(())
    }

    /// Lets go of a source, when it is destroyed or its client is gone. If
    /// it was the selection there is none, and the client with the keyboard
    /// hears so.
    pub(crate) fn forget_source(&mut self, source: SourceId) {
        if self.data.remove_source(source).is_none() {
            return;
        }
        self.drag_source_destroyed(source);
        self.forget_agent_clipboard_source(source);
        if self.data.clear_selection_if(source) {
            self.cancel_clipboard_capture();
            self.offer_selection_to_keyboard();
        }
    }

    /// The selection changed: the client with the keyboard, if one has it
    /// (and is not currently held by an Agent thread), is offered the new one.
    fn offer_selection_to_keyboard(&mut self) {
        if let Some(client_id) = self.keyboard_client()
            && self.agent_selection_holder_for_client(client_id).is_none()
        {
            self.offer_selection(client_id);
            self.person_holds_selection_for(client_id);
        }
    }

    pub(crate) fn data_offer_request(
        &mut self,
        object: u32,
        offer: OfferId,
        request: wl_data_offer::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            wl_data_offer::Request::Receive { mime_type, fd } => {
                // Drop `fd` without error when the offer is gone so the reader sees EOF.
                let Some(offer) = self.data.offer(offer) else {
                    return Ok(());
                };
                if offer.drag.as_ref().is_some_and(DragOffer::finished) {
                    return Err(ProtocolError {
                        object,
                        code: wl_data_offer::error::INVALID_OFFER,
                        message: "the drop has finished".into(),
                    });
                }
                if offer.drag.as_ref().is_some_and(|drag| !drag.can_receive()) {
                    return Ok(());
                }
                let Some(data) = self.data.source(offer.source) else {
                    return Ok(());
                };
                if !crate::selection::visible_type(data.client, offer.client, &mime_type)
                    || !data.mime_types.contains(&mime_type)
                {
                    return Ok(());
                }
                let (client_id, source_object) = (data.client, data.object);
                // Check fd reserve against the source client because the transferred fd remains queued on it.
                self.may_hold_descriptor(offer.client).map_err(|over| ProtocolError {
                    object: 1,
                    code: fulcrum_wire::protocol::wayland::wl_display::error::NO_MEMORY,
                    message: format!("no paste: {over}"),
                })?;
                if let Some(client) = self.client_mut(client_id) {
                    client.send(source_object, wl_data_source::Event::Send { mime_type, fd });
                }
            }
            wl_data_offer::Request::Destroy => self.forget_offer(offer),
            wl_data_offer::Request::Accept { mime_type, .. } => self.drag_accept(object, offer, mime_type)?,
            wl_data_offer::Request::Finish => self.drag_finish(object, offer)?,
            wl_data_offer::Request::SetActions {
                dnd_actions,
                preferred_action,
            } => {
                self.drag_actions(object, offer, dnd_actions, preferred_action)?;
            }
        }
        Ok(())
    }

    /// Lets go of an offer, when it is destroyed or its client is gone.
    pub(crate) fn forget_offer(&mut self, offer: OfferId) {
        if let Some(removed) = self.data.remove_offer(offer) {
            self.drag_offer_destroyed(removed);
        }
    }

    fn start_drag(&mut self, client: ClientId, device: u32, request: DragStart) -> Result<(), ProtocolError> {
        let origin = self.checked_surface(client, request.origin);
        let icon = request.icon.map(|icon| self.checked_surface(client, icon));
        if let Some(icon) = icon
            && !matches!(self.live_surface(icon).role, Role::None | Role::DragIcon)
        {
            return Err(ProtocolError {
                object: device,
                code: wl_data_device::error::ROLE,
                message: "the drag icon already has another role".into(),
            });
        }
        let source = request
            .source
            .map(|id| self.use_source(client, device, id))
            .transpose()?;
        let starts_human = self.client(client).is_some()
            && !self.locked()
            && !self.data.is_dragging()
            && self.grab.is_none()
            && self.has_drag_press(origin, request.serial);
        if starts_human {
            if let Some(icon) = icon {
                self.assign_drag_icon(icon);
            }
            self.leave_pointer_focus();
            self.data.start_drag(Drag {
                client,
                origin,
                source,
                icon,
                target: None,
            });
            self.refresh_pointer_focus();
            self.queue_redraw_all();
            return Ok(());
        }
        let agent_match =
            if self.client(client).is_some() && !self.locked() && !self.data.is_dragging() && self.grab.is_none() {
                let root = self.root_of(origin);
                let toplevel = self.toplevel_of(root).unwrap_or(root);
                self.agent_input
                    .find_drag_start_thread(origin, request.serial, toplevel)
                    .map(|thread| (thread, toplevel))
            } else {
                None
            };
        if let Some((thread, window)) = agent_match {
            if let Some(icon) = icon {
                self.assign_drag_icon(icon);
            }
            self.leave_client_pointer(client);
            self.agent_input.start_thread_drag(
                &thread,
                AgentDrag {
                    client,
                    origin,
                    window,
                    source,
                    icon,
                    target: None,
                },
            );
            let pos = self.agent_input.thread(&thread).and_then(|st| st.pointer_pos);
            if let Some(local) = pos {
                let time = self.start_time.elapsed().as_millis() as u32;
                self.agent_drag_motion(&thread, time, local);
            }
            if self.window_is_shown(window) {
                self.queue_redraw_all();
            }
            return Ok(());
        }
        if let Some(source) = source {
            self.send_source(source, 3, wl_data_source::Event::Cancelled);
        }
        Ok(())
    }
}
