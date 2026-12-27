use fulcrum_wire::protocol::xdg_shell::xdg_positioner;

use crate::{
    geometry::Rect,
    model::{
        ids::{ClientId, SurfaceId},
        modes::Mode,
    },
};

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Positioner {
    pub(crate) size: Option<(i32, i32)>,
    pub(crate) anchor_rect: Option<Rect>,
    pub(crate) anchor: u32,
    pub(crate) gravity: u32,
    pub(crate) offset: (i32, i32),
}

impl Positioner {
    /// Where a popup goes, relative to its parent's window geometry: the
    /// anchor point on the anchor rectangle, then the popup laid out from
    /// it in the gravity's direction, then the offset.
    pub(crate) fn place(&self) -> Option<Rect> {
        let (width, height) = self.size?;
        let anchor = self.anchor_rect?;
        use xdg_positioner::{anchor as a, gravity as g};
        let x = match self.anchor {
            a::LEFT | a::TOP_LEFT | a::BOTTOM_LEFT => anchor.x,
            a::RIGHT | a::TOP_RIGHT | a::BOTTOM_RIGHT => anchor.x + anchor.width,
            _ => anchor.x + anchor.width / 2,
        };
        let y = match self.anchor {
            a::TOP | a::TOP_LEFT | a::TOP_RIGHT => anchor.y,
            a::BOTTOM | a::BOTTOM_LEFT | a::BOTTOM_RIGHT => anchor.y + anchor.height,
            _ => anchor.y + anchor.height / 2,
        };
        let x = match self.gravity {
            g::LEFT | g::TOP_LEFT | g::BOTTOM_LEFT => x - width,
            g::RIGHT | g::TOP_RIGHT | g::BOTTOM_RIGHT => x,
            _ => x - width / 2,
        };
        let y = match self.gravity {
            g::TOP | g::TOP_LEFT | g::TOP_RIGHT => y - height,
            g::BOTTOM | g::BOTTOM_LEFT | g::BOTTOM_RIGHT => y,
            _ => y - height / 2,
        };
        Some(Rect::new(x + self.offset.0, y + self.offset.1, width, height))
    }
}

/// The role an `xdg_surface` was given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum XdgRole {
    None,
    Toplevel {
        object: u32,
    },
    /// `parent` is the parent's surface; `at` is relative to the parent's
    /// window geometry.
    Popup {
        object: u32,
        parent: Option<SurfaceId>,
        at: Rect,
    },
}

/// What a toplevel asked for.
#[derive(Clone, Debug, Default)]
pub struct ToplevelRequests {
    pub title: String,
    pub app_id: String,
    pub parent: Option<SurfaceId>,
    pub min_size: (i32, i32),
    pub max_size: (i32, i32),
    pub maximized: bool,
    pub fullscreen: bool,
    pub(crate) idle_output: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ProgramKnown {
    NotAsked,
    Asked,
    Told,
}

pub(crate) struct XdgSurface {
    pub client: ClientId,
    pub object: u32,
    /// The `xdg_wm_base` it was made from.
    pub wm_base: u32,
    pub role: XdgRole,
    pub toplevel: ToplevelRequests,
    pub(crate) decoration: Option<u32>,
    pub(crate) client_frame: bool,
    pub(crate) drop_frame: bool,
    pub(crate) configure_decoration: bool,
    pub(crate) pending_geometry: Option<Rect>,
    pub geometry: Option<Rect>,
    /// Serials sent and not yet acknowledged.
    pub(crate) sent: Vec<u32>,
    /// The client acknowledged a configure since its first commit.
    pub(crate) configured: bool,
    /// The first commit, with no buffer, has happened.
    pub(crate) initial_commit: bool,
    /// Whether the last toplevel configure included `ACTIVATED`.
    pub(crate) sent_activated: Option<bool>,
    /// The window mode sent in the last toplevel configure.
    pub(crate) sent_mode: Option<Mode>,
    /// The size sent in the last toplevel configure.
    pub(crate) sent_size: Option<(i32, i32)>,
    pub mapped: bool,
    pub(crate) program: ProgramKnown,
}

impl XdgSurface {
    pub(crate) fn record_sent_configure(&mut self, activated: bool, mode: Mode, size: (i32, i32)) {
        self.sent_activated = Some(activated);
        self.sent_mode = Some(mode);
        self.sent_size = Some(size);
    }

    pub(crate) fn clear_sent_configure(&mut self) {
        self.sent_activated = None;
        self.sent_mode = None;
        self.sent_size = None;
    }
}
