use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use fulcrum_sys::gles::{Gles, Texture};

use crate::{
    model::{ids::SurfaceId, scene::OutputView},
    xcursor::CursorImage,
};

type FrameKey = (crate::model::scene::Tile, (i32, i32));
type GlyphKey = (i32, i32, u32, crate::model::scene::Glyph);

pub struct Renderer {
    pub(crate) gles: Gles,
    pub(crate) frames: HashMap<FrameKey, Texture>,
    pub(crate) output_frames: HashMap<OutputView, HashSet<FrameKey>>,
    pub(crate) glyphs: HashMap<GlyphKey, Texture>,
    pub(crate) output_glyphs: HashMap<OutputView, HashSet<GlyphKey>>,
    pub(crate) icons: HashMap<SurfaceId, (u64, Texture)>,
    /// Each surface's texture of copied pixels, with the content serial and
    /// the count of the surface's commits it was uploaded at.
    pub(crate) textures: HashMap<SurfaceId, (u64, u64, Texture)>,
    /// Each cursor shape and scale's texture, with the image it was uploaded
    /// from.
    pub(crate) cursors: HashMap<(u32, u32), (Rc<CursorImage>, Texture)>,
    /// Cached GPU texture for the compositor-drawn Agent's pointer, keyed by
    /// its accent colour.
    pub(crate) agent_pointer: Option<(u32, Texture)>,
    /// Cached 1x1 premultiplied scrim texture for trusted ask overlays.
    pub(crate) ask_scrim: Option<(u32, Texture)>,
    /// Cached GPU texture for the currently rendered trusted ask card.
    pub(crate) ask_card: Option<(u64, Texture)>,
}
