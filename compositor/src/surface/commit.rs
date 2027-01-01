use std::{borrow::Cow, os::fd::AsFd, rc::Rc};

use fulcrum_wire::{
    ObjectId,
    protocol::{
        viewporter::wp_viewport,
        wayland::{wl_callback, wl_compositor, wl_display, wl_region, wl_surface},
    },
};

use super::{Content, DAMAGE_LOG, Pending, RegionId, Role, Surface, SurfaceId, pixel_bytes};
use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    geometry::{Rect, Region},
    model::{
        ids::{BufferId, ClientId},
        surface::{Current, Damage, ShownState},
        trees::Tree,
    },
    state::ShownFrame,
};

#[derive(Default)]
struct Applied {
    tree: Option<Rc<Tree>>,
    drawn: bool,
}

impl State {
    fn next_surface_resource(&mut self) -> u64 {
        self.next_resource += 1;
        self.next_resource
    }

    pub(crate) fn compositor_request(
        &mut self,
        client_id: ClientId,
        version: u32,
        request: wl_compositor::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            wl_compositor::Request::CreateSurface { id } => {
                let surface = self.next_surface_resource();
                let client = self.dispatching_client(client_id);
                client.create(
                    id,
                    Cow::Borrowed(wl_surface::NAME),
                    Some(&wl_surface::INFO),
                    version,
                    ObjectKind::Surface(surface),
                )?;
                self.surfaces.insert(
                    surface,
                    Surface {
                        client: client_id,
                        object: id.0,
                        pending: Pending::default(),
                        cached: None,
                        current: super::Current::default(),
                        role: Role::None,
                        parent: None,
                        stack: vec![surface],
                        pending_stack: None,
                        position: (0, 0),
                        pending_position: None,
                        sync: true,
                        commits: 0,
                        entered: Vec::new(),
                        viewport: None,
                        fractional_scale: None,
                        fractional_sent: 0,
                        kde_client_frame: None,
                        syncobj: None,
                        shown: ShownState::Never,
                        first_counted_commit: None,
                    },
                );
                Ok(())
            }
            wl_compositor::Request::CreateRegion { id } => {
                let region = self.next_surface_resource();
                let client = self.dispatching_client(client_id);
                client.create(
                    id,
                    Cow::Borrowed(wl_region::NAME),
                    Some(&wl_region::INFO),
                    version,
                    ObjectKind::Region(region),
                )?;
                self.regions.insert(region, Region::default());
                Ok(())
            }
            // Version 7, which is not offered; the dispatch refuses it first.
            wl_compositor::Request::Release => Ok(()),
        }
    }

    pub(crate) fn region_request(
        &mut self,
        object: u32,
        region: RegionId,
        request: wl_region::Request,
    ) -> Result<(), ProtocolError> {
        let (add, x, y, width, height) = match request {
            wl_region::Request::Destroy => {
                self.regions.remove(&region);
                return Ok(());
            }
            wl_region::Request::Add { x, y, width, height } => (true, x, y, width, height),
            wl_region::Request::Subtract { x, y, width, height } => (false, x, y, width, height),
        };
        let Some(region) = self.regions.get_mut(&region) else {
            return Ok(());
        };
        if !region.apply(add, Rect::new(x, y, width, height)) {
            return Err(ProtocolError {
                object,
                code: wl_display::error::NO_MEMORY,
                message: "a region built from too many rectangles".into(),
            });
        }
        Ok(())
    }

    /// The region an object names, copied, as `set_opaque_region` and
    /// `set_input_region` take it.
    fn region_of(&self, client_id: ClientId, object: Option<ObjectId>) -> Option<Region> {
        let object = object?;
        match self.client(client_id)?.objects.get(&object.0)?.kind {
            ObjectKind::Region(region) => self.regions.get(&region).cloned(),
            _ => None,
        }
    }

    fn buffer_of(&self, client_id: ClientId, object: Option<ObjectId>) -> Option<BufferId> {
        let object = object?;
        match self.client(client_id)?.objects.get(&object.0)?.kind {
            ObjectKind::Buffer(buffer) => Some(buffer),
            _ => None,
        }
    }

    pub(crate) fn surface_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        version: u32,
        id: SurfaceId,
        request: wl_surface::Request,
    ) -> Result<(), ProtocolError> {
        let fail = |code, message: &str| ProtocolError {
            object,
            code,
            message: message.to_string(),
        };
        match request {
            wl_surface::Request::Destroy => {
                self.destroy_surface(id, true);
                return Ok(());
            }
            wl_surface::Request::Attach { buffer, x, y } => {
                if version >= 5 && (x, y) != (0, 0) {
                    return Err(fail(
                        wl_surface::error::INVALID_OFFSET,
                        "attach with a non-zero offset; use wl_surface.offset",
                    ));
                }
                let buffer = self.buffer_of(client_id, buffer);
                let surface = self.surface_mut(id);
                surface.pending.buffer = Some(buffer);
                if version < 5 {
                    surface.pending.offset = Some((x, y));
                }
            }
            wl_surface::Request::Damage { x, y, width, height } => {
                self.surface_mut(id)
                    .pending
                    .damage(Rect::new(x, y, width, height), false);
            }
            wl_surface::Request::DamageBuffer { x, y, width, height } => {
                self.surface_mut(id)
                    .pending
                    .damage(Rect::new(x, y, width, height), true);
            }
            wl_surface::Request::Frame { callback } => {
                let client = self.dispatching_client(client_id);
                client.create(
                    callback,
                    Cow::Borrowed(wl_callback::NAME),
                    Some(&wl_callback::INFO),
                    1,
                    ObjectKind::Callback,
                )?;
                self.surface_mut(id).pending.frames.push(callback.0);
            }
            wl_surface::Request::SetOpaqueRegion { region } => {
                let region = self.region_of(client_id, region);
                self.surface_mut(id).pending.opaque = Some(region);
            }
            wl_surface::Request::SetInputRegion { region } => {
                let region = self.region_of(client_id, region);
                self.surface_mut(id).pending.input = Some(region);
            }
            wl_surface::Request::SetBufferTransform { transform } => {
                if !(0..=7).contains(&transform) {
                    return Err(fail(wl_surface::error::INVALID_TRANSFORM, "a transform outside 0 to 7"));
                }
                self.surface_mut(id).pending.transform = Some(transform);
            }
            wl_surface::Request::SetBufferScale { scale } => {
                if scale < 1 {
                    return Err(fail(wl_surface::error::INVALID_SCALE, "a buffer scale below 1"));
                }
                self.surface_mut(id).pending.scale = Some(scale);
            }
            wl_surface::Request::Offset { x, y } => {
                self.surface_mut(id).pending.offset = Some((x, y));
            }
            wl_surface::Request::Commit => self.commit(id)?,
            wl_surface::Request::GetRelease { .. } => {
                return Err(fail(wl_display::error::IMPLEMENTATION, "get_release is not offered"));
            }
        }
        Ok(())
    }

    /// Whether a surface's commits are held for its parent: it is a
    /// synchronized subsurface, or one inside a synchronized subsurface.
    pub(crate) fn is_synchronized(&self, id: SurfaceId) -> bool {
        let mut at = id;
        for _ in 0..=super::MAX_SUBSURFACE_DEPTH {
            let Some(surface) = self.surface(at) else {
                return false;
            };
            let Some(parent) = surface.parent else {
                return false;
            };
            if surface.role == Role::Subsurface && surface.sync {
                return true;
            }
            at = parent;
        }
        false
    }

    /// A commit: held for the parent of a synchronized subsurface, or for
    /// an acquire point not yet signalled (see `explicit_sync.rs`), or else
    /// applied.
    fn commit(&mut self, id: SurfaceId) -> Result<(), ProtocolError> {
        let tree = self.commit_app_tree(id)?;
        let surface = self.surface_mut(id);
        let mut pending = std::mem::take(&mut surface.pending);
        pending.tree = tree;
        if surface.role == Role::Layer && matches!(pending.attached(), Some(Some(_))) {
            pending.layer_resize = self
                .layer_of(id)
                .filter(|layer| layer.sent.is_empty())
                .and_then(|layer| layer.pending_resize);
        }
        self.check_points(id, &pending)?;
        if pending.input == Some(Some(Region::default())) {
            self.layer_input_cleared(id);
        }
        if pending.attached() == Some(None)
            && self.surface(id).is_some_and(|surface| {
                surface.current.content.is_none()
                    && surface
                        .cached
                        .as_ref()
                        .is_some_and(|cached| cached.attached().flatten().is_some())
            })
        {
            self.answer_unmapped_frames(id);
        }
        let held = self.surface_mut(id).cached.take();
        let (state, discarded) = match held {
            Some(held) => pending.over(held),
            None => (pending, Vec::new()),
        };
        if !discarded.is_empty()
            && let Some(client_id) = self.surface(id).map(|surface| surface.client)
        {
            self.discard_feedback(client_id, discarded);
        }
        let detached = state.attached() == Some(None);
        let framed = self.shown_frame(self.root_of(id));
        let applied = if self.is_synchronized(id) {
            self.surface_mut(id).cached = Some(state);
            Applied::default()
        } else if let Some(applied) = self.apply_or_hold(id, state)? {
            applied
        } else {
            return Ok(());
        };
        self.finish_commit(id, detached, framed, applied)
    }

    /// Holds a commit whose acquire point or implicit dma-buf fence is not
    /// signalled yet, or applies it now. Returns `None` if it was held.
    fn apply_or_hold(&mut self, id: SurfaceId, state: Pending) -> Result<Option<Applied>, ProtocolError> {
        if state.attached() == Some(None)
            && let Some(client) = self.surface(id).map(|surface| surface.client)
        {
            let waiting = self.take_held_frames(id);
            if !waiting.is_empty() {
                self.answer_frames(&[id]);
                self.answer_callbacks(client, waiting);
            }
        }
        match self.hold_commit(id, state)? {
            Some((state, held_buffer)) => {
                let result = self.apply(id, state);
                if let Some(buffer) = held_buffer {
                    self.finish_held_buffer(buffer);
                }
                result.map(Some)
            }
            None => Ok(None),
        }
    }

    pub(super) fn apply_cached(&mut self, id: SurfaceId, state: Pending) -> Result<bool, ProtocolError> {
        let Some(applied) = self.apply_or_hold(id, state)? else {
            return Ok(false);
        };
        self.publish_frame(id, applied);
        Ok(true)
    }

    fn publish_frame(&mut self, id: SurfaceId, applied: Applied) {
        if let Some(tree) = applied.tree {
            self.apply_app_tree(id, tree);
        }
        if applied.drawn {
            self.agent_input_surface_committed(id);
        }
    }

    /// After a commit: its role takes it, and what shows it is drawn again,
    /// with every output its frame reached if that moved from `framed`.
    fn finish_commit(
        &mut self,
        id: SurfaceId,
        detached: bool,
        framed: Option<ShownFrame>,
        applied: Applied,
    ) -> Result<(), ProtocolError> {
        let root = self.root_of(id);
        self.xdg_committed(root)?;
        self.layer_committed(id, detached)?;
        self.publish_frame(id, applied);
        // Count the commit after role hooks so the commit that maps a window counts.
        self.count_commit(id);
        self.queue_redraw_for(id);
        self.queue_redraw_if_reframed(root, framed);
        Ok(())
    }

    /// Applies a commit that was held for its acquire point.
    pub(crate) fn apply_commit(&mut self, id: SurfaceId, state: Pending) -> Result<(), ProtocolError> {
        let detached = state.attached() == Some(None);
        let framed = self.shown_frame(self.root_of(id));
        let applied = self.apply(id, state)?;
        self.finish_commit(id, detached, framed, applied)
    }

    /// Makes committed state current, then the held state of each
    /// synchronized subsurface.
    fn apply(&mut self, id: SurfaceId, mut state: Pending) -> Result<Applied, ProtocolError> {
        // CPU-copied buffers release on apply; uncopied GPU buffers release only when replaced.
        let mut release = state.release.take();
        state.acquire = None;
        let surface_damage = std::mem::take(&mut state.damage);
        let buffer_damage = std::mem::take(&mut state.damage_buffer);
        let attached = matches!(state.buffer, Some(Some(_)));
        let Some(surface) = self.surface(id) else {
            return Ok(Applied::default());
        };
        let mapping = |current: &Current| {
            let copied_format = match &current.content {
                Some(Content::Copied(_, format)) => Some(*format),
                _ => None,
            };
            (
                current.content.as_ref().map(Content::size),
                current.scale,
                current.transform,
                current.source,
                current.destination,
                copied_format,
            )
        };
        let before = mapping(&surface.current);
        let object = surface.object;
        let scale = state.scale.unwrap_or(surface.current.scale);
        let next_transform = state.transform.unwrap_or(surface.current.transform);
        let next_source = state.source.unwrap_or(surface.current.source);
        let next_destination = state.destination.unwrap_or(surface.current.destination);
        let mut content = None;
        if let Some(buffer) = state.buffer {
            content = Some(match buffer.filter(|buffer| self.buffers.contains_key(buffer)) {
                Some(buffer) => {
                    let (width, height) = self.buffer_size(buffer).unwrap_or_default();
                    if width % scale != 0 || height % scale != 0 {
                        return Err(ProtocolError {
                            object,
                            code: wl_surface::error::INVALID_SIZE,
                            message: format!("a {width}x{height} buffer is not a multiple of its scale {scale}"),
                        });
                    }
                    let on_gpu = self.on_gpu(buffer);
                    let held = &self.surfaces[&id];
                    let client_id = held.client;
                    let replaced = pixel_bytes(held.current.content.as_ref());
                    let bytes = if on_gpu {
                        0
                    } else {
                        (width.max(0) as usize)
                            .saturating_mul(height.max(0) as usize)
                            .saturating_mul(4)
                    };
                    self.may_hold_pixels(client_id, replaced, bytes)
                        .map_err(|over| ProtocolError {
                            object: 1,
                            code: wl_display::error::NO_MEMORY,
                            message: format!("wl_surface#{object} cannot show its buffer: {over}"),
                        })?;
                    let can_reuse = !on_gpu
                        && (!surface_damage.is_empty() || !buffer_damage.is_empty())
                        && held.current.transform == 0
                        && next_transform == 0
                        && scale == held.current.scale
                        && held.current.source.is_none()
                        && next_source.is_none()
                        && held.current.destination == next_destination
                        && (next_destination.is_none() || surface_damage.is_empty())
                        && held
                            .current
                            .content
                            .as_ref()
                            .and_then(Content::image)
                            .is_some_and(|image| (image.width, image.height) == (width, height));
                    let content = if can_reuse
                        && let Some(Content::Copied(prev, prev_format)) = self.surface_mut(id).current.content.take()
                    {
                        let taken_bytes = prev.pixels.len() * 4;
                        if let Some(client) = self.client_mut(client_id) {
                            client.pixel_bytes = client.pixel_bytes.saturating_sub(taken_bytes);
                        }
                        let damage = damage_in_buffer(&surface_damage, &buffer_damage, scale, (width, height));
                        self.take_content(buffer, Some((prev, prev_format, &damage)), &mut release)?
                    } else {
                        self.take_content(buffer, None, &mut release)?
                    };
                    Some(content)
                }
                None => None,
            });
        }
        let Some(surface) = self.surface(id) else {
            return Ok(Applied::default());
        };
        let source = next_source;
        let destination = next_destination;
        let shown = match &content {
            Some(content) => content.as_ref(),
            None => surface.current.content.as_ref(),
        };
        let refused = match (shown, source) {
            (Some(shown), Some(crop)) => {
                let viewport = surface.viewport.unwrap_or(object);
                let (width, height) = shown.size();
                let (width, height) = (
                    f64::from(width) / f64::from(scale),
                    f64::from(height) / f64::from(scale),
                );
                if crop.x + crop.width > width || crop.y + crop.height > height {
                    Some(ProtocolError {
                        object: viewport,
                        code: wp_viewport::error::OUT_OF_BUFFER,
                        message: format!(
                            "the source {}x{} at {},{} is outside the {width}x{height} buffer",
                            crop.width, crop.height, crop.x, crop.y
                        ),
                    })
                } else if destination.is_none() && (crop.width.fract() != 0.0 || crop.height.fract() != 0.0) {
                    Some(ProtocolError {
                        object: viewport,
                        code: wp_viewport::error::BAD_SIZE,
                        message: format!(
                            "a source of {}x{} needs a destination size, as it is not whole",
                            crop.width, crop.height
                        ),
                    })
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(error) = refused {
            // A buffer the GPU shows was taken for this commit: it goes back.
            self.let_go(content.flatten());
            return Err(error);
        }
        let surface = self.surface_mut(id);
        surface.current.source = source;
        surface.current.destination = destination;
        if let Some(content) = content {
            let (replaced, bytes) = (
                pixel_bytes(surface.current.content.as_ref()),
                pixel_bytes(content.as_ref()),
            );
            let old = std::mem::replace(&mut surface.current.content, content);
            surface.current.content_serial += 1;
            let client_id = surface.client;
            if let Some(client) = self.client_mut(client_id) {
                client.pixel_bytes = client.pixel_bytes.saturating_sub(replaced) + bytes;
            }
            self.let_go(old);
        }
        let surface = self.surface_mut(id);
        if surface.role == Role::DragIcon
            && let Some((dx, dy)) = state.offset
        {
            let (x, y) = surface.current.drag_offset;
            surface.current.drag_offset = (x.saturating_add(dx), y.saturating_add(dy));
        }
        surface.current.frames.extend(state.frames);
        let superseded = std::mem::replace(&mut surface.current.presentation, state.presentation);
        let feedback_client = surface.client;
        if let Some(opaque) = state.opaque {
            surface.current.opaque = opaque;
        }
        if let Some(input) = state.input {
            surface.current.input = input;
        }
        surface.current.transform = next_transform;
        surface.current.scale = scale;
        surface.commits += 1;
        let after = mapping(&surface.current);
        let has_damage = !surface_damage.is_empty() || !buffer_damage.is_empty();
        let damage = if before != after || (attached && !has_damage) {
            Damage::Whole
        } else {
            commit_damage(&surface.current, surface_damage, buffer_damage)
        };
        let commits = surface.commits;
        if !damage.is_empty() {
            let log = &mut surface.current;
            log.damage_log.push_back((commits, damage));
            while log.damage_log.len() > DAMAGE_LOG {
                if let Some((made, _)) = log.damage_log.pop_front() {
                    log.damage_logged_after = made;
                }
            }
        }
        crate::explicit_sync::signal_release(release);
        if !superseded.is_empty() {
            self.discard_feedback(feedback_client, superseded);
        }
        let mut subsurface_layout_changed = false;
        let mut child_drawn = false;
        let surface = self.surface_mut(id);
        if let Some(stack) = surface.pending_stack.take() {
            if surface.stack != stack {
                subsurface_layout_changed = true;
            }
            surface.stack = stack;
        }
        let children: Vec<SurfaceId> = surface.stack.iter().copied().filter(|child| *child != id).collect();
        for child in children {
            let Some(child_surface) = self.find_surface_mut(child) else {
                continue;
            };
            if let Some(position) = child_surface.pending_position.take() {
                if child_surface.position != position {
                    subsurface_layout_changed = true;
                }
                child_surface.position = position;
            }
            if self.is_synchronized(child)
                && let Some(held) = self.find_surface_mut(child).and_then(|child| child.cached.take())
                && let Some(applied) = self.apply_or_hold(child, held)?
            {
                child_drawn |= applied.drawn;
                if let Some(tree) = applied.tree {
                    self.apply_app_tree(child, tree);
                }
            }
        }
        if before.0.is_some() && after.0.is_none() {
            self.drag_surface_unmapped(id);
            self.answer_unmapped_frames(id);
        }
        if let Some(serial) = state.layer_resize {
            self.apply_layer_resize(id, serial);
        }
        let visual_commit = attached || before != after || subsurface_layout_changed || has_damage;
        Ok(Applied {
            tree: state.tree,
            drawn: child_drawn || after.0.is_some() && visual_commit,
        })
    }

    /// A held commit's acquire point or implicit dma-buf fence was signalled:
    /// it is applied now, ignoring stale readiness events for a replaced wait.
    pub(crate) fn release_held(&mut self, id: SurfaceId) {
        if !self.held_commit_ready(id) {
            return;
        }
        let Some(held) = self.explicit_sync.held.remove(&id) else {
            return;
        };
        self.unwatch(held.event.as_fd());
        let Some(client) = self.surface(id).map(|surface| surface.client) else {
            if let Some(buffer) = held.held_buffer {
                self.finish_held_buffer(buffer);
            }
            return;
        };
        let result = self.apply_commit(id, held.state);
        if let Some(buffer) = held.held_buffer {
            self.finish_held_buffer(buffer);
        }
        if let Err(error) = result
            && let Some(client) = self.client_mut(client)
        {
            client.post_error(error);
        }
    }
}

fn commit_damage(current: &Current, mut surface: Vec<Rect>, mut buffer: Vec<Rect>) -> Damage {
    if buffer.is_empty() {
        return Damage::Surface(surface);
    }
    let Some(content) = &current.content else {
        return Damage::Surface(surface);
    };
    let size = content.size();
    if current.source.is_some() {
        return Damage::Whole;
    }
    if current.destination.is_some() {
        if current.transform != 0 || !surface.is_empty() || content.image().is_none() {
            return Damage::Whole;
        }
        let bounds = Rect::new(0, 0, size.0, size.1);
        buffer.retain_mut(|r| {
            *r = r.intersection(&bounds);
            !r.is_empty()
        });
        if buffer.contains(&bounds) {
            return Damage::Whole;
        }
        return Damage::Buffer(buffer);
    }
    surface.extend(
        buffer
            .iter()
            .map(|r| in_surface_units(r, current.scale, size))
            .filter(|r| !r.is_empty()),
    );
    Damage::Surface(surface)
}

fn damage_in_buffer(surface_damage: &[Rect], buffer_damage: &[Rect], scale: i32, buffer: (i32, i32)) -> Vec<Rect> {
    let bounds = Rect::new(0, 0, buffer.0, buffer.1);
    surface_damage
        .iter()
        .map(|rect| scale_and_clip(*rect, scale, bounds))
        .chain(buffer_damage.iter().map(|rect| rect.intersection(&bounds)))
        .filter(|rect| !rect.is_empty())
        .collect()
}

fn scale_and_clip(rect: Rect, scale: i32, bounds: Rect) -> Rect {
    if rect.is_empty() || bounds.is_empty() {
        return Rect::default();
    }
    let scale = i64::from(scale.max(1));
    let left = i64::from(rect.x).saturating_mul(scale).max(0);
    let top = i64::from(rect.y).saturating_mul(scale).max(0);
    let right = (i64::from(rect.x) + i64::from(rect.width))
        .saturating_mul(scale)
        .min(i64::from(bounds.width));
    let bottom = (i64::from(rect.y) + i64::from(rect.height))
        .saturating_mul(scale)
        .min(i64::from(bounds.height));
    if right <= left || bottom <= top {
        return Rect::default();
    }
    Rect::new(left as i32, top as i32, (right - left) as i32, (bottom - top) as i32)
}

/// Buffer damage as whole surface pixels, cut to the buffer first so a
/// client's `i32::MAX` cannot overflow: the near edges round down, the far up.
fn in_surface_units(damaged: &Rect, scale: i32, buffer: (i32, i32)) -> Rect {
    let damaged = damaged.intersection(&Rect::new(0, 0, buffer.0, buffer.1));
    if damaged.is_empty() {
        return Rect::default();
    }
    let scale = i64::from(scale.max(1));
    let down = |value: i32| i64::from(value).div_euclid(scale) as i32;
    let up = |value: i32| (i64::from(value) + scale - 1).div_euclid(scale) as i32;
    let (left, top) = (down(damaged.x), down(damaged.y));
    let right = up(damaged.x + damaged.width);
    let bottom = up(damaged.y + damaged.height);
    Rect::new(left, top, right - left, bottom - top)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cropped_transformed_and_full_buffer_updates_refresh_the_whole_viewport() {
        use crate::{
            image::{Image, format},
            model::surface::Crop,
        };

        let mut current = Current {
            content: Some(Content::Copied(Image::new(80, 50), format::ARGB8888)),
            destination: Some((64, 40)),
            ..Current::default()
        };
        let patch = Rect::new(10, 10, 2, 4);
        let damage = |current: &Current, rect| commit_damage(current, Vec::new(), vec![rect]);
        assert!(matches!(damage(&current, patch), Damage::Buffer(_)));
        assert!(matches!(
            damage(&current, Rect::new(0, 0, i32::MAX, i32::MAX)),
            Damage::Whole
        ));
        current.transform = 1;
        assert!(matches!(damage(&current, patch), Damage::Whole));
        current.transform = 0;
        current.source = Some(Crop {
            x: 4.5,
            y: 5.0,
            width: 60.0,
            height: 30.0,
        });
        assert!(matches!(damage(&current, patch), Damage::Whole));
    }

    #[test]
    fn a_viewport_over_a_gpu_texture_keeps_whole_buffer_damage() {
        use crate::model::surface::GpuContent;
        use std::rc::Rc;

        let Some(gles) = fulcrum_sys::skip::surfaceless_gles() else {
            return;
        };
        let current = Current {
            content: Some(Content::Gpu(Rc::new(GpuContent {
                texture: Rc::new(gles.upload(4, 4, &[0xff00_0080; 16]).unwrap()),
                size: (4, 4),
                buffer: 1,
                opaque: true,
                release: None,
            }))),
            destination: Some((8, 8)),
            ..Current::default()
        };
        let damage = commit_damage(&current, Vec::new(), vec![Rect::new(1, 1, 1, 1)]);
        assert!(matches!(damage, Damage::Whole));
    }

    #[test]
    fn viewport_uploads_use_exact_buffer_damage_and_redraws_include_older_frames() {
        use crate::{
            identity::Identity,
            image::{Image, format},
            model::{
                damage::DamageTracker,
                scene::{Element, Scene},
            },
        };
        use fulcrum_wire::NewId;
        use std::os::unix::net::UnixStream;

        let mut state = State::new().unwrap();
        let (server, _peer) = UnixStream::pair().unwrap();
        state.add_client(server, Identity::App, None);
        state
            .compositor_request(1, 6, wl_compositor::Request::CreateSurface { id: NewId(2) })
            .unwrap();
        let id = state.checked_surface(1, ObjectId(2));
        let current = &mut state.surface_mut(id).current;
        current.content = Some(Content::Copied(Image::new(200, 100), format::ARGB8888));
        current.scale = 2;
        current.destination = Some((160, 80));
        let scene = Scene {
            output: None,
            size: (200, 100),
            background: 0,
            elements: vec![Element::Surface {
                surface: id,
                rect: Rect::new(0, 0, 200, 100),
                clip: None,
            }],
        };
        let mut tracker = DamageTracker::default();
        tracker.damage(&state, &scene, 0);
        let commit = |state: &mut State, damage_buffer| {
            state
                .apply(
                    id,
                    Pending {
                        damage_buffer,
                        ..Pending::default()
                    },
                )
                .unwrap();
        };
        let first = Rect::new(11, 11, 8, 8);
        commit(&mut state, vec![first]);
        assert_eq!(tracker.damage(&state, &scene, 1), [Rect::new(10, 10, 10, 10)]);
        commit(&mut state, vec![Rect::new(191, 91, i32::MAX, i32::MAX)]);
        let last = Rect::new(191, 91, 9, 9);
        assert_eq!(state.live_surface(id).buffer_damage_since(0), Some(vec![last, first]));
        assert_eq!(state.live_surface(id).buffer_damage_since(1), Some(vec![last]));
        let aged = tracker.damage(&state, &scene, 2);
        assert_eq!(aged.len(), 2);
        assert!(aged.contains(&Rect::new(10, 10, 10, 10)));
        assert!(aged.contains(&Rect::new(190, 90, 10, 10)));

        let half = Rect::new(0, 0, 200, 50);
        commit(&mut state, vec![half, half]);
        assert_eq!(state.live_surface(id).buffer_damage_since(2), None);
        for _ in 0..DAMAGE_LOG {
            commit(&mut state, vec![first]);
        }
        assert_eq!(state.live_surface(id).buffer_damage_since(2), None);
        assert_eq!(
            state.live_surface(id).buffer_damage_since(3),
            Some(vec![first; DAMAGE_LOG])
        );
        assert_eq!(tracker.damage(&state, &scene, 1), [Rect::new(0, 0, 200, 100)]);

        let drawn = state.live_surface(id).commits;
        commit(&mut state, vec![first]);
        state
            .apply(
                id,
                Pending {
                    destination: Some(Some((180, 90))),
                    ..Pending::default()
                },
            )
            .unwrap();
        commit(&mut state, vec![last]);
        assert_eq!(state.live_surface(id).buffer_damage_since(drawn), None);
        assert_eq!(tracker.damage(&state, &scene, 1), [Rect::new(0, 0, 200, 100)]);
    }

    #[test]
    fn damage_that_reaches_i32_max_is_cut_to_the_buffer() {
        let damaged = Rect::new(10, 20, i32::MAX, i32::MAX);
        assert_eq!(in_surface_units(&damaged, 1, (200, 100)), Rect::new(10, 20, 190, 80));
        assert_eq!(in_surface_units(&damaged, 2, (200, 100)), Rect::new(5, 10, 95, 40));
    }

    #[test]
    fn damage_at_the_largest_scale_is_one_surface_pixel() {
        let damaged = Rect::new(10, 20, 30, 40);
        assert_eq!(in_surface_units(&damaged, i32::MAX, (200, 100)), Rect::new(0, 0, 1, 1));
    }

    #[test]
    fn damage_rounds_out_to_whole_surface_pixels() {
        let damaged = Rect::new(3, 5, 4, 2);
        assert_eq!(in_surface_units(&damaged, 2, (200, 100)), Rect::new(1, 2, 3, 2));
    }

    #[test]
    fn damage_outside_the_buffer_is_none() {
        let damaged = Rect::new(300, 0, 10, 10);
        assert!(in_surface_units(&damaged, 1, (200, 100)).is_empty());
    }

    #[test]
    fn surface_damage_scales_and_clips_without_overflow() {
        let bounds = Rect::new(0, 0, 200, 100);
        assert_eq!(
            scale_and_clip(Rect::new(-10, 5, i32::MAX, 20), 2, bounds),
            Rect::new(0, 10, 200, 40)
        );
        assert_eq!(
            damage_in_buffer(&[Rect::new(5, 5, 10, 10)], &[Rect::new(50, 50, 20, 20)], 2, (200, 100),),
            vec![Rect::new(10, 10, 20, 20), Rect::new(50, 50, 20, 20)]
        );
    }
}
