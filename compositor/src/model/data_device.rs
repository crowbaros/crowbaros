use std::collections::HashMap;

use fulcrum_wire::protocol::wayland::wl_data_device_manager::dnd_action;

use crate::model::{
    drag::{Drag, DragOffer, Phase, Target},
    ids::{ClientId, OfferId, SourceId, SurfaceId},
};

#[derive(Debug)]
pub(crate) struct DataSource {
    pub client: ClientId,
    pub object: u32,
    pub version: u32,
    pub mime_types: Vec<String>,
    pub actions: Option<u32>,
    /// It was given to a selection or a drag, and may not be given again.
    pub used: bool,
}

/// An offer belongs to a single destination.
#[derive(Debug)]
pub(crate) struct Offer {
    pub client: ClientId,
    pub version: u32,
    pub source: SourceId,
    pub drag: Option<DragOffer>,
}

/// Outcome of accepting a MIME type on a drag offer.
pub(crate) enum DragAcceptResult {
    Ignored,
    Finished,
    Accepted {
        source: SourceId,
        mime_type: Option<String>,
    },
}

/// Outcome of finishing a drag offer.
pub(crate) enum DragFinishResult {
    Missing,
    Invalid,
    Finished {
        resolved_ask: bool,
        action: u32,
        source: SourceId,
    },
}

#[derive(Debug, Default)]
pub(crate) struct DataDevices {
    sources: HashMap<SourceId, DataSource>,
    next_source: u64,
    /// The selection: the source a client set last.
    selection: Option<SourceId>,
    offers: HashMap<OfferId, Offer>,
    next_offer: u64,
    drag: Option<Drag>,
}

impl DataDevices {
    /// Allocates the next data source identifier.
    pub(crate) fn allocate_source_id(&mut self) -> SourceId {
        self.next_source += 1;
        SourceId(self.next_source)
    }

    /// Registers a newly created data source.
    pub(crate) fn insert_source(&mut self, id: SourceId, source: DataSource) {
        self.sources.insert(id, source);
    }

    /// Looks up a data source.
    pub(crate) fn source(&self, id: SourceId) -> Option<&DataSource> {
        self.sources.get(&id)
    }

    /// Whether a data source exists.
    pub(crate) fn has_source(&self, id: SourceId) -> bool {
        self.sources.contains_key(&id)
    }

    /// Removes and returns a data source.
    pub(crate) fn remove_source(&mut self, id: SourceId) -> Option<DataSource> {
        self.sources.remove(&id)
    }

    /// Total bytes of MIME types held by a client's data sources.
    pub(crate) fn mime_bytes_held(&self, client_id: ClientId) -> usize {
        self.sources
            .values()
            .filter(|source| source.client == client_id)
            .flat_map(|source| source.mime_types.iter().map(String::len))
            .sum()
    }

    /// Adds a MIME type to a source if not already present and within limits.
    /// Returns `false` if adding it would exceed `max_types` or `max_bytes`.
    pub(crate) fn offer_mime_type(
        &mut self,
        source: SourceId,
        mime_type: String,
        max_types: usize,
        held_bytes: usize,
        max_bytes: usize,
    ) -> bool {
        let Some(data) = self.sources.get_mut(&source) else {
            return true;
        };
        if data.mime_types.contains(&mime_type) {
            return true;
        }
        if data.mime_types.len() >= max_types || held_bytes + mime_type.len() > max_bytes {
            return false;
        }
        data.mime_types.push(mime_type);
        true
    }

    /// Sets drag-and-drop actions on a source.
    pub(crate) fn set_source_actions(&mut self, source: SourceId, actions: u32) {
        if let Some(data) = self.sources.get_mut(&source) {
            data.actions = Some(actions);
        }
    }

    /// Marks a source as used. Returns `Some(true)` if newly marked,
    /// `Some(false)` if it was already used, or `None` if missing.
    pub(crate) fn mark_source_used(&mut self, source: SourceId) -> Option<bool> {
        let data = self.sources.get_mut(&source)?;
        if data.used {
            return Some(false);
        }
        data.used = true;
        Some(true)
    }

    /// The current clipboard selection source ID, if any.
    pub(crate) fn selection(&self) -> Option<SourceId> {
        self.selection
    }

    /// The current clipboard selection source ID, only if that source is still live.
    pub(crate) fn live_selection(&self) -> Option<SourceId> {
        self.selection.filter(|source| self.sources.contains_key(source))
    }

    /// The current clipboard selection's data source, if any.
    pub(crate) fn selection_source(&self) -> Option<&DataSource> {
        self.selection.and_then(|id| self.sources.get(&id))
    }

    /// Replaces the clipboard selection and returns the previous one.
    pub(crate) fn replace_selection(&mut self, new: Option<SourceId>) -> Option<SourceId> {
        std::mem::replace(&mut self.selection, new)
    }

    /// Clears the clipboard selection if it matches `source`, returning whether it matched.
    pub(crate) fn clear_selection_if(&mut self, source: SourceId) -> bool {
        if self.selection == Some(source) {
            self.selection = None;
            true
        } else {
            false
        }
    }

    /// How many offers `client_id` currently holds.
    pub(crate) fn offer_count_for(&self, client_id: ClientId) -> usize {
        self.offers.values().filter(|offer| offer.client == client_id).count()
    }

    /// Allocates the next data offer identifier.
    pub(crate) fn allocate_offer_id(&mut self) -> OfferId {
        self.next_offer += 1;
        OfferId(self.next_offer)
    }

    /// Registers a newly created data offer.
    pub(crate) fn insert_offer(&mut self, id: OfferId, offer: Offer) {
        self.offers.insert(id, offer);
    }

    /// Looks up a data offer.
    pub(crate) fn offer(&self, id: OfferId) -> Option<&Offer> {
        self.offers.get(&id)
    }

    /// Removes and returns a data offer.
    pub(crate) fn remove_offer(&mut self, id: OfferId) -> Option<Offer> {
        self.offers.remove(&id)
    }

    /// Marks a drag offer as left and returns its source and previously selected action.
    pub(crate) fn leave_drag_offer(&mut self, id: OfferId) -> Option<(SourceId, u32)> {
        let offer = self.offers.get_mut(&id)?;
        let drag = offer.drag.as_mut()?;
        drag.phase = Phase::Left;
        Some((offer.source, drag.action))
    }

    /// Transitions a drag offer to `Ask` or `Dropped` if its state allows a drop.
    pub(crate) fn drop_drag_offer(&mut self, id: OfferId) -> bool {
        let Some(offer) = self.offers.get_mut(&id) else {
            return false;
        };
        let Some(offer_drag) = offer.drag.as_mut() else {
            return false;
        };
        if offer_drag.action == 0 || (offer.version >= 3 && !offer_drag.accepted) {
            return false;
        }
        offer_drag.phase = if offer_drag.action == dnd_action::ASK {
            Phase::Ask
        } else {
            Phase::Dropped
        };
        true
    }

    /// Records a destination's MIME acceptance on a drag offer.
    pub(crate) fn accept_drag_offer(&mut self, id: OfferId, mime: Option<String>) -> DragAcceptResult {
        let Some(offer) = self.offers.get_mut(&id) else {
            return DragAcceptResult::Ignored;
        };
        let Some(drag) = offer.drag.as_mut() else {
            return DragAcceptResult::Ignored;
        };
        if drag.phase == Phase::Finished {
            return DragAcceptResult::Finished;
        }
        if !matches!(drag.phase, Phase::Hover | Phase::Ask) {
            return DragAcceptResult::Ignored;
        }
        let source = offer.source;
        let Some(data) = self.sources.get(&source) else {
            return DragAcceptResult::Ignored;
        };
        let mime_type = mime.filter(|mime| data.mime_types.contains(mime));
        drag.accepted = mime_type.is_some();
        DragAcceptResult::Accepted { source, mime_type }
    }

    /// Updates the chosen action on a drag offer.
    pub(crate) fn set_drag_offer_action(&mut self, id: OfferId, action: u32) {
        if let Some(offer) = self.offers.get_mut(&id)
            && let Some(drag) = offer.drag.as_mut()
        {
            drag.action = action;
        }
    }

    /// Finishes an accepted dropped drag offer.
    pub(crate) fn finish_drag_offer(&mut self, id: OfferId) -> DragFinishResult {
        let Some(offer) = self.offers.get_mut(&id) else {
            return DragFinishResult::Missing;
        };
        let Some(drag) = offer.drag.as_mut().filter(|drag| {
            matches!(drag.phase, Phase::Dropped | Phase::Ask)
                && drag.accepted
                && matches!(drag.action, dnd_action::COPY | dnd_action::MOVE)
        }) else {
            return DragFinishResult::Invalid;
        };
        let (resolved_ask, action, source) = (drag.phase == Phase::Ask, drag.action, offer.source);
        drag.phase = Phase::Finished;
        DragFinishResult::Finished {
            resolved_ask,
            action,
            source,
        }
    }

    /// Whether a person-seat drag is currently active.
    pub(crate) fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// The active person-seat drag, if any.
    pub(crate) fn drag(&self) -> Option<&Drag> {
        self.drag.as_ref()
    }

    /// The client that started the active person-seat drag, if any.
    pub(crate) fn drag_client(&self) -> Option<ClientId> {
        self.drag.as_ref().map(|drag| drag.client)
    }

    /// The icon surface of the active person-seat drag, if any.
    pub(crate) fn drag_icon(&self) -> Option<SurfaceId> {
        self.drag.as_ref()?.icon
    }

    /// Whether the active person-seat drag uses `source`.
    pub(crate) fn drag_uses_source(&self, source: SourceId) -> bool {
        self.drag.as_ref().is_some_and(|drag| drag.source == Some(source))
    }

    /// Begins a person-seat drag.
    pub(crate) fn start_drag(&mut self, drag: Drag) {
        self.drag = Some(drag);
    }

    /// Updates the current hover target of the active person-seat drag.
    pub(crate) fn set_drag_target(&mut self, target: Option<Target>) {
        if let Some(drag) = self.drag.as_mut() {
            drag.target = target;
        }
    }

    /// Takes and clears the active person-seat drag.
    pub(crate) fn take_drag(&mut self) -> Option<Drag> {
        self.drag.take()
    }

    /// Clears and returns the active drag's target if it belongs to `(client, device)`.
    pub(crate) fn take_drag_target_for_device(&mut self, client: ClientId, device: u32) -> Option<Target> {
        let drag = self.drag.as_mut()?;
        let target = drag
            .target
            .filter(|target| target.client == client && target.device == device)?;
        drag.target = None;
        Some(target)
    }

    /// Clears the active drag's icon if it is `surface`, returning whether it was cleared.
    pub(crate) fn clear_drag_icon_if(&mut self, surface: SurfaceId) -> bool {
        if let Some(drag) = self.drag.as_mut()
            && drag.icon == Some(surface)
        {
            drag.icon = None;
            true
        } else {
            false
        }
    }
}

/// Offers one client may hold at once. Past them it is offered nothing more
/// until it destroys some: a client that never does holds only its own.
pub const CLIENT_OFFERS: usize = 256;
