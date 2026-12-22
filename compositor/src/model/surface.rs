#[cfg(any(test, feature = "test-support"))]
use std::borrow::Cow;
use std::{collections::VecDeque, rc::Rc, time::Instant};

use fulcrum_sys::gles::Texture;

use crate::{
    geometry::{Rect, Region},
    image::Image,
    model::ids::{BufferId, ClientId, SurfaceId},
};

/// What a surface is for. A surface has at most one role in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    None,
    Subsurface,
    Toplevel,
    Popup,
    Layer,
    /// The pointer's image.
    Cursor,
    /// A surface shown beside the pointer while its drag is active.
    DragIcon,
}

/// Requests since the last commit.
#[derive(Debug, Default)]
pub(crate) struct Pending {
    pub(crate) tree: Option<Rc<crate::model::trees::Tree>>,
    /// `Some(None)` attaches no buffer, which unmaps the surface.
    pub(crate) buffer: Option<Option<BufferId>>,
    pub(crate) layer_resize: Option<u32>,
    pub(crate) offset: Option<(i32, i32)>,
    /// Damage in surface coordinates, and in the buffer's pixels.
    pub(crate) damage: Vec<Rect>,
    pub(crate) damage_buffer: Vec<Rect>,
    pub(crate) frames: Vec<u32>,
    pub(crate) opaque: Option<Option<Region>>,
    pub(crate) input: Option<Option<Region>>,
    pub(crate) transform: Option<i32>,
    pub(crate) scale: Option<i32>,
    /// `wp_presentation.feedback` objects for this commit.
    pub(crate) presentation: Vec<u32>,
    /// Explicit sync's points for this commit's buffer.
    pub(crate) acquire: Option<crate::model::timeline::Point>,
    pub(crate) release: Option<crate::model::timeline::Point>,
    /// `wp_viewport.set_source`: `Some(None)` unsets it.
    pub(crate) source: Option<Option<Crop>>,
    /// `wp_viewport.set_destination`: `Some(None)` unsets it.
    pub(crate) destination: Option<Option<(i32, i32)>>,
}

/// The part of a buffer a viewport shows, in surface coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Crop {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// What a surface shows.
#[derive(Debug)]
pub(crate) enum Content {
    /// Pixels copied from the buffer at its commit, together with its `wl_shm` format.
    Copied(Image, u32),
    /// A dma-buf the GPU draws from where it is.
    Gpu(Rc<GpuContent>),
}

/// A dma-buf a surface shows uncopied, shared with any in-flight GPU frame
/// that sampled it until both the surface and every sampling frame have let go.
pub(crate) struct GpuContent {
    pub texture: Rc<Texture>,
    pub size: (i32, i32),
    pub buffer: BufferId,
    pub opaque: bool,
    /// Explicit sync's release point, signalled when the last holder lets go.
    pub release: Option<crate::model::timeline::Point>,
}

impl std::fmt::Debug for GpuContent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "GpuContent({}x{}, buffer {})", self.size.0, self.size.1, self.buffer)
    }
}

impl Content {
    /// Its size in the buffer's pixels.
    pub(crate) fn size(&self) -> (i32, i32) {
        match self {
            Content::Copied(image, _) => (image.width, image.height),
            Content::Gpu(gpu) => gpu.size,
        }
    }

    /// Its pixels, where the CPU has them.
    pub(crate) fn image(&self) -> Option<&Image> {
        match self {
            Content::Copied(image, _) => Some(image),
            Content::Gpu(_) => None,
        }
    }
}

#[derive(Debug)]
pub(crate) enum Damage {
    Whole,
    Surface(Vec<Rect>),
    Buffer(Vec<Rect>),
}

impl Damage {
    pub(crate) fn is_empty(&self) -> bool {
        match self {
            Self::Whole => false,
            Self::Surface(rects) | Self::Buffer(rects) => rects.is_empty(),
        }
    }
}

/// The state the compositor shows.
#[derive(Debug)]
pub(crate) struct Current {
    /// What the committed buffer shows. None means the surface is unmapped.
    pub content: Option<Content>,
    /// Frame callbacks waiting for the surface to be drawn.
    pub frames: Vec<u32>,
    /// Presentation feedback waiting for the surface to be drawn.
    pub(crate) presentation: Vec<u32>,
    pub opaque: Option<Region>,
    pub input: Option<Region>,
    pub transform: i32,
    pub scale: i32,
    /// The drag icon's buffer origin relative to the pointer hotspot.
    pub drag_offset: (i32, i32),
    /// The viewport's crop and the size it scales to.
    pub(crate) source: Option<Crop>,
    pub(crate) destination: Option<(i32, i32)>,
    /// Counts the times `content` was replaced, so a renderer knows when
    /// what it uploaded is stale.
    pub(crate) content_serial: u64,
    pub(crate) damage_log: VecDeque<(u64, Damage)>,
    /// The log holds every commit after this count that damaged something.
    pub(crate) damage_logged_after: u64,
}

impl Default for Current {
    fn default() -> Self {
        Current {
            content: None,
            frames: Vec::new(),
            presentation: Vec::new(),
            opaque: None,
            input: None,
            transform: 0,
            scale: 1,
            drag_offset: (0, 0),
            source: None,
            destination: None,
            content_serial: 0,
            damage_log: VecDeque::new(),
            damage_logged_after: 0,
        }
    }
}

impl Current {
    /// The size in surface coordinates: the viewport's destination, or the
    /// size of its crop, or else the buffer's over its scale.
    pub(crate) fn size(&self) -> (i32, i32) {
        let Some(content) = &self.content else {
            return (0, 0);
        };
        let (width, height) = content.size();
        match (self.destination, self.source) {
            (Some(size), _) => size,
            (None, Some(crop)) => (crop.width as i32, crop.height as i32),
            (None, None) => (width / self.scale, height / self.scale),
        }
    }

    /// The part of the buffer that is shown, in the buffer's pixels: the
    /// viewport's crop at the buffer's scale, or all of it.
    pub(crate) fn source_in_buffer(&self) -> (f32, f32, f32, f32) {
        let Some(content) = &self.content else {
            return (0.0, 0.0, 0.0, 0.0);
        };
        let (width, height) = content.size();
        match self.source {
            Some(crop) => {
                let scale = self.scale as f32;
                (
                    crop.x as f32 * scale,
                    crop.y as f32 * scale,
                    crop.width as f32 * scale,
                    crop.height as f32 * scale,
                )
            }
            None => (0.0, 0.0, width as f32, height as f32),
        }
    }

    /// Draws this surface's SHM pixels directly into `dst` at `dest` (applying
    /// viewport crop and buffer scale on the fly without allocating an
    /// intermediate viewport-sized image).
    pub(crate) fn draw_into(&self, dst: &mut Image, dest: Rect, clip: Rect) {
        let Some(image) = self.content.as_ref().and_then(Content::image) else {
            return;
        };
        let scale = f64::from(self.scale.max(1));
        let crop = match self.source {
            Some(c) => (c.x * scale, c.y * scale, c.width * scale, c.height * scale),
            None => (0.0, 0.0, f64::from(image.width), f64::from(image.height)),
        };
        dst.draw_cropped_scaled_in(image, crop, dest, clip);
    }

    /// The pixels as they are shown: cropped and scaled by the viewport and
    /// the buffer scale, the size of [`Current::size`]. None where only the
    /// GPU has them.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn shown(&self) -> Option<Cow<'_, Image>> {
        let image = self.content.as_ref()?.image()?;
        if self.scale == 1 && self.source.is_none() && self.destination.is_none() {
            return Some(Cow::Borrowed(image));
        }
        let scale = f64::from(self.scale);
        let crop = self.source.unwrap_or(Crop {
            x: 0.0,
            y: 0.0,
            width: f64::from(image.width) / scale,
            height: f64::from(image.height) / scale,
        });
        let (width, height) = self.size();
        let mut out = Image::new(width, height);
        for y in 0..height {
            // Each pixel takes the buffer's pixel at its top-left corner.
            let from_y = ((crop.y + f64::from(y) * crop.height / f64::from(height)) * scale) as i32;
            for x in 0..width {
                let from_x = ((crop.x + f64::from(x) * crop.width / f64::from(width)) * scale) as i32;
                out.pixels[(y * width + x) as usize] = image.pixel(from_x, from_y).unwrap_or(0);
            }
        }
        Some(Cow::Owned(out))
    }
}

/// Whether a frame holding this surface has reached a display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ShownState {
    #[default]
    Never,
    Shown,
    ReshowPending,
}

pub(crate) struct Surface {
    pub client: ClientId,
    pub object: u32,
    pub pending: Pending,
    /// What a synchronized subsurface committed, held for its parent.
    pub(crate) cached: Option<Pending>,
    pub current: Current,
    pub role: Role,
    pub(crate) kde_client_frame: Option<u32>,
    pub parent: Option<SurfaceId>,
    /// This surface and its subsurfaces, bottom to top, as committed.
    pub stack: Vec<SurfaceId>,
    /// The same, as changed since the last commit.
    pub(crate) pending_stack: Option<Vec<SurfaceId>>,
    /// As a subsurface: where it is relative to its parent, as committed.
    pub position: (i32, i32),
    pub(crate) pending_position: Option<(i32, i32)>,
    /// As a subsurface: whether its commits wait for its parent's.
    pub sync: bool,
    /// How many commits have been applied: for tests, and for redraws.
    pub commits: u64,
    /// The outputs it is on, as its client was last told.
    pub entered: Vec<u64>,
    /// Its `wp_viewport`, if it has one.
    pub viewport: Option<u32>,
    /// Its `wp_fractional_scale_v1`, if it has one.
    pub fractional_scale: Option<u32>,
    /// The preferred scale it was last told, in 120ths.
    pub fractional_sent: u32,
    /// Its `wp_linux_drm_syncobj_surface_v1`, if it has one.
    pub syncobj: Option<u32>,
    /// Whether a frame holding this surface has reached a display.
    pub shown: ShownState,
    /// When this surface's first counted commit was applied.
    pub first_counted_commit: Option<Instant>,
}

impl Surface {
    pub(crate) fn buffer_damage_since(&self, commits: u64) -> Option<Vec<Rect>> {
        let mut damage = Vec::new();
        let mut remaining = self.current.content.as_ref()?.image()?.pixels.len() / 2;
        for entry in self.damage_since(commits)? {
            match entry {
                Damage::Whole => return None,
                Damage::Buffer(rects) => {
                    for rect in rects {
                        remaining = remaining.checked_sub(rect.width as usize * rect.height as usize)?;
                        damage.push(*rect);
                    }
                }
                Damage::Surface(rects) => {
                    if self.current.source.is_some() || self.current.destination.is_some() {
                        return None;
                    }
                    let scale = self.current.scale.max(1);
                    damage.extend(rects.iter().map(|rect| {
                        Rect::new(
                            rect.x.saturating_mul(scale),
                            rect.y.saturating_mul(scale),
                            rect.width.saturating_mul(scale),
                            rect.height.saturating_mul(scale),
                        )
                    }));
                }
            }
        }
        Some(damage)
    }

    /// Whether its last commit changed what it shows.
    pub(crate) fn damaged_by_last_commit(&self) -> bool {
        self.has_damage_since(self.commits.saturating_sub(1))
    }

    pub(crate) fn has_damage_since(&self, commits: u64) -> bool {
        commits < self.current.damage_logged_after
            || self.current.damage_log.back().is_some_and(|(made, _)| *made > commits)
    }

    pub(crate) fn damage_since(&self, commits: u64) -> Option<impl Iterator<Item = &Damage>> {
        if commits < self.current.damage_logged_after {
            return None;
        }
        Some(
            self.current
                .damage_log
                .iter()
                .rev()
                .take_while(move |(made, _)| *made > commits)
                .map(|(_, damage)| damage),
        )
    }
}

/// How deep subsurfaces may nest.
pub const MAX_SUBSURFACE_DEPTH: usize = 32;
