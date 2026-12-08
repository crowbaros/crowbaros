//! Surfaces: `wl_compositor`, `wl_surface`, `wl_region`, `wl_subcompositor`,
//! and `wl_subsurface`.
//!
//! A surface's state is double-buffered: requests change its pending state,
//! and `commit` makes it current all at once. A synchronized subsurface's
//! commit is held, and applied when its parent's state is. A subsurface's
//! position and stacking are its parent's state, and change on the parent's
//! commit. This is the model Smithay's `wayland::compositor` and Weston
//! follow.
//!
//! When a buffer is committed, its pixels are copied and the buffer is
//! released at once, or, for a dma-buf the GPU imported, the buffer is held
//! until other content replaces it (see `shm.rs`).

use std::{borrow::Cow, collections::VecDeque, rc::Rc};

use fulcrum_sys::gles::Texture;

use crate::{
    State,
    client::ClientId,
    geometry::{Rect, Region},
    image::Image,
    shm::BufferId,
};

mod commit;
mod subsurface;

pub(crate) type SurfaceId = u64;
pub(crate) type RegionId = u64;

/// How deep subsurfaces may nest.
pub const MAX_SUBSURFACE_DEPTH: usize = 32;

/// How many damage rectangles one commit may carry before they are merged
/// into one.
const MAX_DAMAGE: usize = 64;

/// How many commits' damage a surface keeps for the outputs that draw it.
/// Only a commit that damaged something takes a place, so a client that
/// commits with nothing new, as for a frame callback alone, pushes nothing
/// out.
const DAMAGE_LOG: usize = 8;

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
    /// `Some(None)` attaches no buffer, which unmaps the surface.
    buffer: Option<Option<BufferId>>,
    offset: Option<(i32, i32)>,
    /// Damage in surface coordinates, and in the buffer's pixels.
    damage: Vec<Rect>,
    damage_buffer: Vec<Rect>,
    frames: Vec<u32>,
    opaque: Option<Option<Region>>,
    input: Option<Option<Region>>,
    transform: Option<i32>,
    scale: Option<i32>,
    /// `wp_presentation.feedback` objects for this commit.
    pub(crate) presentation: Vec<u32>,
    /// Explicit sync's points for this commit's buffer.
    pub(crate) acquire: Option<crate::explicit_sync::Point>,
    pub(crate) release: Option<crate::explicit_sync::Point>,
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

impl Pending {
    /// The buffer this commit attaches: `Some(None)` detaches it.
    pub(crate) fn attached(&self) -> Option<Option<BufferId>> {
        self.buffer
    }

    /// Newer state over older, as when a held commit is followed by another.
    pub(crate) fn over(self, mut older: Pending) -> Pending {
        if self.buffer.is_some() {
            older.buffer = self.buffer;
        }
        if let Some((dx, dy)) = self.offset {
            let (x, y) = older.offset.unwrap_or_default();
            older.offset = Some((x.saturating_add(dx), y.saturating_add(dy)));
        }
        older.damage.extend(self.damage);
        older.damage_buffer.extend(self.damage_buffer);
        older.frames.extend(self.frames);
        older.presentation.extend(self.presentation);
        // Signal the unshown older commit's release point immediately when a newer release replaces it.
        if self.release.is_some() {
            State::signal_release(older.release.take());
        }
        older.acquire = self.acquire.or(older.acquire);
        older.release = self.release.or(older.release);
        if self.opaque.is_some() {
            older.opaque = self.opaque;
        }
        if self.input.is_some() {
            older.input = self.input;
        }
        older.transform = self.transform.or(older.transform);
        older.scale = self.scale.or(older.scale);
        older.source = self.source.or(older.source);
        older.destination = self.destination.or(older.destination);
        older
    }

    fn damage(&mut self, rect: Rect, in_buffer: bool) {
        let list = if in_buffer {
            &mut self.damage_buffer
        } else {
            &mut self.damage
        };
        if list.len() >= MAX_DAMAGE {
            let all = list.iter().fold(rect, |all, rect| all.union(rect));
            *list = vec![all];
        } else {
            list.push(rect);
        }
    }
}

/// What a surface shows.
#[derive(Debug)]
pub(crate) enum Content {
    /// Pixels copied from the buffer at its commit.
    Copied(Image),
    /// A dma-buf the GPU draws from where it is.
    Gpu(GpuContent),
}

/// A dma-buf a surface shows uncopied, which the compositor holds until
/// other content replaces it.
pub(crate) struct GpuContent {
    pub texture: Rc<Texture>,
    pub size: (i32, i32),
    pub buffer: BufferId,
    /// Explicit sync's release point, signalled when it is let go.
    pub release: Option<crate::explicit_sync::Point>,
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
            Content::Copied(image) => (image.width, image.height),
            Content::Gpu(gpu) => gpu.size,
        }
    }

    /// Its pixels, where the CPU has them.
    pub(crate) fn image(&self) -> Option<&Image> {
        match self {
            Content::Copied(image) => Some(image),
            Content::Gpu(_) => None,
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
    /// What the last few commits that damaged something damaged, in surface
    /// coordinates, each with the count of commits it made: None for all of
    /// the surface.
    pub(crate) damage_log: VecDeque<(u64, Option<Vec<Rect>>)>,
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
    pub(crate) fn draw_into(&self, dst: &mut Image, dest: Rect) {
        let Some(image) = self.content.as_ref().and_then(Content::image) else {
            return;
        };
        let scale = f64::from(self.scale.max(1));
        let crop = match self.source {
            Some(c) => (c.x * scale, c.y * scale, c.width * scale, c.height * scale),
            None => (0.0, 0.0, f64::from(image.width), f64::from(image.height)),
        };
        dst.draw_cropped_scaled(image, crop, dest);
    }

    /// The pixels as they are shown: cropped and scaled by the viewport and
    /// the buffer scale, the size of [`Current::size`]. None where only the
    /// GPU has them.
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

pub(crate) struct Surface {
    pub client: ClientId,
    pub object: u32,
    pub pending: Pending,
    /// What a synchronized subsurface committed, held for its parent.
    cached: Option<Pending>,
    pub current: Current,
    pub role: Role,
    pub parent: Option<SurfaceId>,
    /// This surface and its subsurfaces, bottom to top, as committed.
    pub stack: Vec<SurfaceId>,
    /// The same, as changed since the last commit.
    pending_stack: Option<Vec<SurfaceId>>,
    /// As a subsurface: where it is relative to its parent, as committed.
    pub position: (i32, i32),
    pending_position: Option<(i32, i32)>,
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
}

impl Surface {
    /// The same, in the buffer's pixels: None under a viewport too, whose
    /// crop and scale the damage does not follow.
    pub(crate) fn buffer_damage_since(&self, commits: u64) -> Option<Vec<Rect>> {
        if self.current.source.is_some() || self.current.destination.is_some() {
            return None;
        }
        let scale = self.current.scale.max(1);
        Some(
            self.damage_since(commits)?
                .into_iter()
                .map(|rect| {
                    Rect::new(
                        rect.x.saturating_mul(scale),
                        rect.y.saturating_mul(scale),
                        rect.width.saturating_mul(scale),
                        rect.height.saturating_mul(scale),
                    )
                })
                .collect(),
        )
    }

    /// Whether its last commit changed what it shows.
    pub(crate) fn damaged_by_last_commit(&self) -> bool {
        self.current
            .damage_log
            .back()
            .is_some_and(|(made, _)| *made == self.commits)
    }

    /// What its commits after the first `commits` damaged, in surface
    /// coordinates. None for all of it: when a commit damaged all of it, or
    /// when the log does not reach back that far.
    pub(crate) fn damage_since(&self, commits: u64) -> Option<Vec<Rect>> {
        if commits >= self.commits {
            return Some(Vec::new());
        }
        if commits < self.current.damage_logged_after {
            return None;
        }
        let mut damage = Vec::new();
        for (_, rects) in self.current.damage_log.iter().filter(|(made, _)| *made > commits) {
            damage.extend(rects.as_ref()?.iter().copied());
        }
        Some(damage)
    }
}

impl State {
    /// Draws a surface and its subsurfaces with the CPU renderer, into an
    /// image the size of what they cover. None if the surface shows nothing.
    pub(crate) fn render_tree(&self, id: SurfaceId) -> Option<Image> {
        let bounds = self.tree_bounds(id, (0, 0), 0)?;
        let mut image = Image::new(bounds.width, bounds.height);
        self.draw_tree(id, (-bounds.x, -bounds.y), &mut image, 0);
        Some(image)
    }

    /// What a surface's tree covers, with its root surface's corner at `at`.
    pub(crate) fn tree_bounds_at(&self, id: SurfaceId, at: (i32, i32)) -> Option<Rect> {
        self.tree_bounds(id, at, 0)
    }

    fn tree_bounds(&self, id: SurfaceId, at: (i32, i32), depth: usize) -> Option<Rect> {
        let surface = self.surfaces.get(&id)?;
        surface.current.content.as_ref()?;
        let (width, height) = surface.current.size();
        let mut bounds = Rect::new(at.0, at.1, width, height);
        if depth < MAX_SUBSURFACE_DEPTH {
            for child in surface.stack.iter().filter(|child| **child != id) {
                let Some(child_surface) = self.surfaces.get(child) else {
                    continue;
                };
                let origin = (at.0 + child_surface.position.0, at.1 + child_surface.position.1);
                if let Some(child_bounds) = self.tree_bounds(*child, origin, depth + 1) {
                    bounds = bounds.union(&child_bounds);
                }
            }
        }
        Some(bounds)
    }

    pub(crate) fn draw_tree(&self, id: SurfaceId, at: (i32, i32), image: &mut Image, depth: usize) {
        let Some(surface) = self.surfaces.get(&id) else {
            return;
        };
        if surface.current.content.is_none() {
            return;
        }
        for member in &surface.stack {
            if *member == id {
                if let Some(shown) = surface.current.shown() {
                    image.draw(&shown, at);
                }
            } else if depth < MAX_SUBSURFACE_DEPTH
                && let Some(child) = self.surfaces.get(member)
            {
                self.draw_tree(
                    *member,
                    (at.0 + child.position.0, at.1 + child.position.1),
                    image,
                    depth + 1,
                );
            }
        }
    }

    /// The images of every surface with no parent that shows something, in
    /// the order the surfaces were made. For the tests, until roles put
    /// surfaces on an output.
    #[doc(hidden)]
    pub fn render_root_surfaces(&self) -> Vec<Image> {
        let mut roots: Vec<SurfaceId> = self
            .surfaces
            .iter()
            .filter(|(_, surface)| surface.parent.is_none())
            .map(|(id, _)| *id)
            .collect();
        roots.sort();
        roots.into_iter().filter_map(|id| self.render_tree(id)).collect()
    }

    /// How many surfaces, regions, pools, and buffers the compositor holds.
    #[doc(hidden)]
    pub fn resource_counts(&self) -> [usize; 4] {
        [
            self.surfaces.len(),
            self.regions.len(),
            self.pools.len(),
            self.buffers.len(),
        ]
    }
}

/// The bytes the compositor holds for a surface's pixels. A dma-buf the GPU
/// shows holds none.
pub(super) fn pixel_bytes(content: Option<&Content>) -> usize {
    content
        .and_then(Content::image)
        .map_or(0, |image| image.pixels.len() * 4)
}
