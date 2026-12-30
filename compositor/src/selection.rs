//! What the two selections are made of on the wire: offering a source to a
//! client, sending it, and cancelling it. The clipboard's and the primary
//! selection's requests, a drag, and the Agent's own selections all use
//! these, and nothing here calls any of them.

use std::borrow::Cow;

use fulcrum_wire::{
    NewId, ObjectId,
    protocol::{
        primary_selection_unstable_v1::{
            zwp_primary_selection_device_v1, zwp_primary_selection_offer_v1, zwp_primary_selection_source_v1,
        },
        wayland::{wl_data_device, wl_data_offer, wl_data_source},
    },
};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    model::{
        data_device::{CLIENT_OFFERS, Offer},
        drag::DragOffer,
        ids::{ClientId, OfferId, PrimarySourceId, SourceId},
    },
};

pub(crate) fn visible_type(owner: ClientId, receiver: ClientId, mime: &str) -> bool {
    owner == receiver || !gpui_source_marker(mime)
}

fn gpui_source_marker(mime: &str) -> bool {
    let Some((client, source)) = mime
        .strip_prefix("application/x-gpui-")
        .and_then(|id| id.split_once('-'))
    else {
        return false;
    };
    [client, source]
        .into_iter()
        .all(|part| part.len() == 32 && part.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

fn offered_types(owner: ClientId, receiver: ClientId, types: &[String]) -> Vec<String> {
    types
        .iter()
        .filter(|mime| visible_type(owner, receiver, mime))
        .cloned()
        .collect()
}

impl State {
    /// The client whose surface has the keyboard.
    pub(crate) fn keyboard_client(&self) -> Option<ClientId> {
        self.keyboard_focus_surface()
            .and_then(|focus| self.surface(focus))
            .map(|surface| surface.client)
    }

    /// The bytes of MIME types a client's data sources hold.
    pub(crate) fn mime_bytes_held(&self, client_id: ClientId) -> usize {
        self.data.mime_bytes_held(client_id)
    }

    /// A new offer of a source, introduced on a data device with the MIME
    /// types the source offers.
    pub(crate) fn make_offer(
        &mut self,
        client_id: ClientId,
        device: u32,
        source: SourceId,
        drag: Option<DragOffer>,
    ) -> Option<(OfferId, u32)> {
        if self.data.offer_count_for(client_id) >= CLIENT_OFFERS {
            return None;
        }
        let data = self.data.source(source)?;
        let mime_types = offered_types(data.client, client_id, &data.mime_types);
        let client = self.clients.get_mut(&client_id)?;
        let version = client.objects.get(&device)?.version;
        let offer = self.data.allocate_offer_id();
        let id = client
            .create_server_object(
                Cow::Borrowed(wl_data_offer::NAME),
                Some(&wl_data_offer::INFO),
                version,
                ObjectKind::DataOffer(offer),
            )
            .ok()?;
        client.send(device, wl_data_device::Event::DataOffer { id: NewId(id) });
        for mime_type in mime_types {
            client.send(id, wl_data_offer::Event::Offer { mime_type });
        }
        self.data.insert_offer(
            offer,
            Offer {
                client: client_id,
                version,
                source,
                drag,
            },
        );
        Some((offer, id))
    }

    pub(crate) fn send_source(&mut self, source: SourceId, since: u32, event: wl_data_source::Event) {
        let Some(data) = self.data.source(source) else {
            return;
        };
        if data.version >= since
            && let Some(client) = self.clients.get_mut(&data.client)
        {
            client.send(data.object, event);
        }
    }

    /// The source an argument names, marked as used.
    pub(crate) fn use_source(
        &mut self,
        client_id: ClientId,
        device: u32,
        object: ObjectId,
    ) -> Result<SourceId, ProtocolError> {
        let source = match self
            .clients
            .get(&client_id)
            .and_then(|client| client.objects.get(&object.0))
        {
            Some(found) => match found.kind {
                ObjectKind::DataSource(source) => source,
                _ => unreachable!("the dispatch checked the argument's interface"),
            },
            None => unreachable!("the dispatch checked the argument exists"),
        };
        let Some(newly_used) = self.data.mark_source_used(source) else {
            unreachable!("a source object has its source");
        };
        if !newly_used {
            return Err(ProtocolError {
                object: device,
                code: wl_data_device::error::USED_SOURCE,
                message: format!("wl_data_source#{} was already used", object.0),
            });
        }
        Ok(source)
    }

    pub(crate) fn has_clipboard_source(&self, source: SourceId) -> bool {
        self.data.has_source(source)
    }

    pub(crate) fn has_primary_source(&self, source: PrimarySourceId) -> bool {
        self.primary.sources.contains_key(&source)
    }

    /// Tells a source's client it is no longer the selection, or that its
    /// drag is over.
    pub(crate) fn cancel_source(&mut self, source: SourceId) {
        self.send_source(source, 1, wl_data_source::Event::Cancelled);
    }

    pub(crate) fn offer_specific_source_on(&mut self, client_id: ClientId, device: u32, source: Option<SourceId>) {
        let offer = source.and_then(|source| self.make_offer(client_id, device, source, None));
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.send(
                device,
                wl_data_device::Event::Selection {
                    id: offer.map(|(_, object)| ObjectId(object)),
                },
            );
        }
    }

    /// Offers `source` (or `None` to clear the selection offer) on each of
    /// `client_id`'s data devices.
    pub(crate) fn offer_source_to_client(&mut self, client_id: ClientId, source: Option<SourceId>) {
        let source = source.filter(|source| self.data.has_source(*source));
        let devices: Vec<u32> = self.clients.get(&client_id).map_or(Vec::new(), |client| {
            client
                .objects
                .iter()
                .filter(|(_, object)| matches!(object.kind, ObjectKind::DataDevice))
                .map(|(id, _)| *id)
                .collect()
        });
        for device in devices {
            self.offer_specific_source_on(client_id, device, source);
        }
    }

    /// Offers a client the person's selection, or none, on each of its data
    /// devices: as it gains the keyboard, and when the selection changes
    /// while it holds it.
    pub(crate) fn offer_selection(&mut self, client_id: ClientId) {
        let source = self
            .data
            .live_selection()
            .filter(|_| self.human_selection_available(client_id));
        self.offer_source_to_client(client_id, source);
    }

    pub(crate) fn offer_selection_on(&mut self, client_id: ClientId, device: u32) {
        let source = self
            .data
            .live_selection()
            .filter(|_| self.human_selection_available(client_id));
        self.offer_specific_source_on(client_id, device, source);
    }

    /// The bytes of MIME types a client's primary selection sources hold,
    /// counted with its data sources' against one budget.
    pub(crate) fn primary_mime_bytes_held(&self, client_id: ClientId) -> usize {
        self.primary
            .sources
            .values()
            .filter(|source| source.client == client_id)
            .flat_map(|source| source.mime_types.iter().map(String::len))
            .sum()
    }

    pub(crate) fn make_primary_offer(
        &mut self,
        client_id: ClientId,
        device: u32,
        source: PrimarySourceId,
    ) -> Option<u32> {
        let data = self.primary.sources.get(&source)?;
        let mime_types = offered_types(data.client, client_id, &data.mime_types);
        let client = self.clients.get_mut(&client_id)?;
        self.primary.next += 1;
        let offer = self.primary.next;
        let id = client
            .create_server_object(
                Cow::Borrowed(zwp_primary_selection_offer_v1::NAME),
                Some(&zwp_primary_selection_offer_v1::INFO),
                1,
                ObjectKind::PrimaryOffer(offer),
            )
            .ok()?;
        client.send(
            device,
            zwp_primary_selection_device_v1::Event::DataOffer { offer: NewId(id) },
        );
        for mime_type in mime_types {
            client.send(id, zwp_primary_selection_offer_v1::Event::Offer { mime_type });
        }
        self.primary.offers.insert(offer, (client_id, source));
        Some(id)
    }

    pub(crate) fn cancel_primary_source(&mut self, source: PrimarySourceId) {
        let Some(data) = self.primary.sources.get(&source) else {
            return;
        };
        if let Some(client) = self.clients.get_mut(&data.client) {
            client.send(data.object, zwp_primary_selection_source_v1::Event::Cancelled);
        }
    }

    pub(crate) fn offer_specific_primary_on(
        &mut self,
        client_id: ClientId,
        device: u32,
        source: Option<PrimarySourceId>,
    ) {
        let held = self
            .primary
            .offers
            .values()
            .filter(|(client, _)| *client == client_id)
            .count();
        let offer = match source {
            Some(source) if held < CLIENT_OFFERS => self.make_primary_offer(client_id, device, source),
            _ => None,
        };
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.send(
                device,
                zwp_primary_selection_device_v1::Event::Selection {
                    id: offer.map(ObjectId),
                },
            );
        }
    }

    /// Offers `source` (or `None` to clear) on each of `client_id`'s primary
    /// selection devices.
    pub(crate) fn offer_primary_source_to_client(&mut self, client_id: ClientId, source: Option<PrimarySourceId>) {
        let source = source.filter(|source| self.primary.sources.contains_key(source));
        let devices: Vec<u32> = self.clients.get(&client_id).map_or(Vec::new(), |client| {
            client
                .objects
                .iter()
                .filter(|(_, object)| matches!(object.kind, ObjectKind::PrimaryDevice))
                .map(|(id, _)| *id)
                .collect()
        });
        for device in devices {
            self.offer_specific_primary_on(client_id, device, source);
        }
    }

    /// Offers a client the person's primary selection, or none, on each of its
    /// primary selection devices.
    pub(crate) fn offer_primary_selection(&mut self, client_id: ClientId) {
        let source = self
            .primary
            .selection
            .filter(|source| self.primary.sources.contains_key(source) && self.human_selection_available(client_id));
        self.offer_primary_source_to_client(client_id, source);
    }

    pub(crate) fn offer_primary_on(&mut self, client_id: ClientId, device: u32) {
        let source = self
            .primary
            .selection
            .filter(|source| self.primary.sources.contains_key(source) && self.human_selection_available(client_id));
        self.offer_specific_primary_on(client_id, device, source);
    }
}
