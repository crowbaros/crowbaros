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

#[cfg(any(test, feature = "test-support"))]
use crate::image::Image;
use crate::{
    State,
    geometry::Rect,
    model::{
        ids::{BufferId, RegionId, SurfaceId},
        surface::{Content, Current, Pending, Role, Surface},
    },
};

mod commit;
mod destroy;
mod subsurface;

pub use crate::model::surface::MAX_SUBSURFACE_DEPTH;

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
    /// Returns the merged state and any `wp_presentation` feedback objects
    /// superseded by a new buffer attachment.
    pub(crate) fn over(self, mut older: Pending) -> (Pending, Vec<u32>) {
        let older_whole_attach =
            matches!(older.buffer, Some(Some(_))) && older.damage.is_empty() && older.damage_buffer.is_empty();
        let self_whole_attach =
            matches!(self.buffer, Some(Some(_))) && self.damage.is_empty() && self.damage_buffer.is_empty();
        let reattached_after_detach = matches!(older.buffer, Some(None)) && matches!(self.buffer, Some(Some(_)));
        let mapping_changed = older.scale.is_some()
            || older.transform.is_some()
            || older.source.is_some()
            || older.destination.is_some()
            || self.scale.is_some()
            || self.transform.is_some()
            || self.source.is_some()
            || self.destination.is_some();
        let has_any_damage = !older.damage.is_empty()
            || !older.damage_buffer.is_empty()
            || !self.damage.is_empty()
            || !self.damage_buffer.is_empty();
        let invalidate_whole = reattached_after_detach
            || ((older_whole_attach || self_whole_attach) && has_any_damage)
            || (has_any_damage && mapping_changed);
        let discarded_presentation = if self.buffer.is_some() {
            older.buffer = self.buffer;
            older.layer_resize = self.layer_resize;
            crate::explicit_sync::signal_release(older.release.take());
            older.acquire = None;
            std::mem::replace(&mut older.presentation, self.presentation)
        } else {
            older.presentation.extend(self.presentation);
            Vec::new()
        };
        if let Some((dx, dy)) = self.offset {
            let (x, y) = older.offset.unwrap_or_default();
            older.offset = Some((x.saturating_add(dx), y.saturating_add(dy)));
        }
        if invalidate_whole {
            older.damage = vec![Rect::new(0, 0, i32::MAX, i32::MAX)];
            older.damage_buffer.clear();
        } else {
            for rect in self.damage {
                older.damage(rect, false);
            }
            for rect in self.damage_buffer {
                older.damage(rect, true);
            }
        }
        older.tree = self.tree.or(older.tree);
        older.frames.extend(self.frames);
        if self.release.is_some() {
            crate::explicit_sync::signal_release(older.release.take());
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
        (older, discarded_presentation)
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
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn render_tree(&self, id: SurfaceId) -> Option<Image> {
        let bounds = self.tree_bounds(id, (0, 0), 0)?;
        let mut image = Image::new(bounds.width, bounds.height);
        self.draw_tree(id, (-bounds.x, -bounds.y), &mut image, 0);
        Some(image)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn draw_tree(&self, id: SurfaceId, at: (i32, i32), image: &mut Image, depth: usize) {
        let Some(surface) = self.surface(id) else {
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
                && let Some(child) = self.surface(*member)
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
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn render_root_surfaces(&self) -> Vec<Image> {
        let mut roots: Vec<SurfaceId> = self
            .surfaces
            .iter()
            .filter(|(_, surface)| surface.parent.is_none())
            .map(|(id, _)| *id)
            .collect();
        roots.sort_unstable();
        roots.into_iter().filter_map(|id| self.render_tree(id)).collect()
    }

    /// How many surfaces, regions, pools, and buffers the compositor holds.
    #[cfg(any(test, feature = "test-support"))]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_over_caps_accumulated_damage_at_max_damage() {
        let mut older = Pending::default();
        let mut newer = Pending::default();
        for i in 0..MAX_DAMAGE as i32 {
            older.damage(Rect::new(i, 0, 1, 1), true);
            newer.damage(Rect::new(i, 1, 1, 1), true);
        }
        let (merged, discarded) = newer.over(older);
        assert!(discarded.is_empty());
        assert!(merged.damage_buffer.len() <= MAX_DAMAGE);
        assert!(merged.damage_buffer.iter().any(|r| r.contains(0, 0)));
        assert!(
            merged
                .damage_buffer
                .iter()
                .any(|r| r.contains(MAX_DAMAGE as i32 - 1, 1))
        );
    }
}
