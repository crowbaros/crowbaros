use crate::{
    geometry::Rect,
    model::{ids::SurfaceId, window_placement::Placement},
};

#[derive(Clone, Copy)]
pub(crate) enum ResizeAnchor {
    Drag {
        serial: u32,
        edges: u32,
        rect: Rect,
    },
    Opening {
        output: u64,
        placement: Placement,
        stagger: (i32, i32),
    },
}

pub(crate) struct Window {
    pub surface: SurfaceId,
    pub(crate) icon: crate::model::icons::Icon,
    pub(crate) icon_serial: u64,
    /// Where the window geometry's top-left corner is on the desktop.
    pub location: (i32, i32),
    /// The workspace it is on, from 1 to 9.
    pub workspace: u32,
    pub mode: crate::model::modes::Mode,
    pub minimized: bool,
    pub(crate) split: Option<(i32, i32)>,
    pub(crate) resize_anchor: Option<ResizeAnchor>,
    /// Where it floated, to go back to when it leaves its mode.
    pub floating: Option<Rect>,
    /// The size to tell it once, as it goes back to floating.
    pub restore: Option<(i32, i32)>,
    /// The rectangle its mode last gave it.
    pub fitted: Option<Rect>,
    /// The size a resize asks of it.
    pub requested: Option<(i32, i32)>,
    /// It opened without the keyboard, and has not had it since: the bar
    /// shows that it wants attention.
    pub attention: bool,
    /// The thread whose program opened it on that thread's Wayland socket,
    /// or none for the person's window (`agent_workspaces.rs`).
    pub thread: Option<String>,
    /// The outputs its frame was last to be drawn on.
    pub(crate) framed: Vec<u64>,
}

impl Window {
    pub(crate) fn tile(&self) -> Option<Rect> {
        match self.mode {
            crate::model::modes::Mode::Left | crate::model::modes::Mode::Right => self.fitted,
            _ => None,
        }
    }

    /// Moves the window, and the places kept for it, by this much.
    pub(crate) fn shift(&mut self, dx: i32, dy: i32) {
        let shift = |rect: Rect| Rect::new(rect.x + dx, rect.y + dy, rect.width, rect.height);
        self.location = (self.location.0 + dx, self.location.1 + dy);
        self.floating = self.floating.map(shift);
        self.fitted = self.fitted.map(shift);
        if let Some(ResizeAnchor::Drag { rect, .. }) = &mut self.resize_anchor {
            *rect = shift(*rect);
        }
    }
}

/// The colour behind everything, until the shell's wallpaper covers it:
/// CrowbarOS Nullkeel Void (`#080D12`).
pub const BACKGROUND: u32 = 0xff08_0d12;
