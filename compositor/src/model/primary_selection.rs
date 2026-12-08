use std::collections::HashMap;

use crate::model::ids::{ClientId, PrimaryOfferId, PrimarySourceId};

#[derive(Debug)]
pub(crate) struct PrimarySource {
    pub(crate) client: ClientId,
    pub(crate) object: u32,
    pub(crate) mime_types: Vec<String>,
}

#[derive(Debug, Default)]
pub(crate) struct PrimarySelections {
    pub(crate) sources: HashMap<PrimarySourceId, PrimarySource>,
    /// The primary selection.
    pub(crate) selection: Option<PrimarySourceId>,
    /// Each offer, and the source it offers.
    pub(crate) offers: HashMap<PrimaryOfferId, (ClientId, PrimarySourceId)>,
    pub(crate) next: u64,
}
