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

use crate::{
    State,
    geometry::Rect,
    image::Image,
    model::{
        ids::{BufferId, RegionId, SurfaceId},
        surface::{Content, Current, Pending, Role, Surface},
    },
};

mod commit;
mod subsurface;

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
