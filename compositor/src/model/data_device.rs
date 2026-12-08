use std::collections::HashMap;

use crate::model::{
    drag::{Drag, DragOffer},
    ids::{ClientId, OfferId, SourceId},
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

#[derive(Debug, Default)]
pub(crate) struct DataDevices {
    pub sources: HashMap<SourceId, DataSource>,
    pub(crate) next_source: u64,
    /// The selection: the source a client set last.
    pub selection: Option<SourceId>,
    pub offers: HashMap<OfferId, Offer>,
    pub(crate) next_offer: u64,
    pub drag: Option<Drag>,
}

/// Offers one client may hold at once. Past them it is offered nothing more
/// until it destroys some: a client that never does holds only its own.
pub const CLIENT_OFFERS: usize = 256;
