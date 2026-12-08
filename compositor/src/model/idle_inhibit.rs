use std::collections::HashMap;

use crate::model::ids::{InhibitorId, SurfaceId};

/// Each inhibitor, and the surface it is for.
#[derive(Default)]
pub(crate) struct IdleInhibitors {
    pub(crate) surfaces: HashMap<InhibitorId, SurfaceId>,
}
