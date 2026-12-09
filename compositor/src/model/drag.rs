use crate::model::ids::{ClientId, OfferId, SourceId, SurfaceId};

#[derive(Debug)]
pub(crate) struct Drag {
    pub(crate) client: ClientId,
    pub(crate) origin: SurfaceId,
    pub(crate) source: Option<SourceId>,
    pub(crate) icon: Option<SurfaceId>,
    pub(crate) target: Option<Target>,
}

/// Active `wl_data_device` drag owned by an Agent thread, completely separate
/// from the person's seat drag (`self.data.drag`) and scoped to one authorized
/// target window (ADR 0046).
#[derive(Debug)]
pub(crate) struct AgentDrag {
    pub(crate) client: ClientId,
    pub(crate) origin: SurfaceId,
    pub(crate) window: SurfaceId,
    pub(crate) source: Option<SourceId>,
    pub(crate) icon: Option<SurfaceId>,
    pub(crate) target: Option<Target>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Target {
    pub(crate) surface: SurfaceId,
    pub(crate) client: ClientId,
    pub(crate) device: u32,
    pub(crate) offer: Option<OfferId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Hover,
    Left,
    Dropped,
    Ask,
    Finished,
}

#[derive(Debug)]
pub(crate) struct DragOffer {
    pub(crate) phase: Phase,
    pub(crate) accepted: bool,
    pub(crate) action: u32,
}

impl DragOffer {
    pub(crate) fn can_receive(&self) -> bool {
        matches!(self.phase, Phase::Hover | Phase::Dropped | Phase::Ask)
    }

    pub(crate) fn finished(&self) -> bool {
        self.phase == Phase::Finished
    }
}
