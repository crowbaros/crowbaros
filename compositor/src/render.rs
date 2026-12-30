//! The GLES renderer's compositor half: a texture for each surface, kept
//! until its content changes, and a scene drawn into a target. A dma-buf the
//! GPU imported is its own texture, drawn where it is.
//!
//! Primary display frames flush with an EGL native fence so the event loop
//! does not block in `glFinish`, falling back to `glFinish` only when native
//! fences are unavailable; readback and capture draws finish synchronously.
//! Each draw touches only the damage it is given (see `damage.rs`): the rest
//! of the target keeps the frame it held.
//!
//! What to draw, and in what order, is the scene's (see `scene.rs`), the
//! same scene the CPU renderer draws. The GPU calls are `fulcrum-sys`'s.

use std::{collections::HashMap, io, os::fd::OwnedFd, rc::Rc};

use fulcrum_sys::gles::{Gles, Target};

pub use crate::model::render::Renderer;
use crate::{
    State,
    geometry::Rect,
    image::{Image, format},
    model::{
        ids::SurfaceId,
        scene::{Element, OutputView, Scene},
        surface::{Content, GpuContent},
    },
};

fn layers_for_clip(elements: &[Element], clip: Rect, opaque: impl Fn(SurfaceId) -> bool) -> &[Element] {
    let first = elements.iter().rposition(|element| match element {
        Element::Solid { rect, .. } => rect.intersection(&clip) == clip,
        Element::Surface { surface, .. } => element.visible_rect().intersection(&clip) == clip && opaque(*surface),
        _ => false,
    });
    &elements[first.unwrap_or(0)..]
}

impl Renderer {
    pub fn new(gles: Gles) -> Renderer {
        Renderer {
            gles,
            textures: HashMap::new(),
            frames: HashMap::new(),
            output_frames: HashMap::new(),
            glyphs: HashMap::new(),
            output_glyphs: HashMap::new(),
            icons: HashMap::new(),
            cursors: HashMap::new(),
            ask_scrim: None,
            ask_card: None,
        }
    }

    pub fn gles(&self) -> &Gles {
        &self.gles
    }

    /// Uploads what each element of the scene shows, where it changed.
    fn prepare(&mut self, state: &State, scene: &Scene) {
        self.textures.retain(|surface, _| {
            state
                .surface(*surface)
                .is_some_and(|surface| matches!(surface.current.content, Some(Content::Copied(..))))
        });
        self.cursors.retain(|(_, scale_120), _| {
            *scale_120 == crate::model::output::SCALE_ONE
                || state.outputs().iter().any(|output| output.scale_120 == *scale_120)
        });
        for element in &scene.elements {
            let Element::Cursor { shape, scale_120, .. } = element else {
                continue;
            };
            let Some(image) = state.cursor_image_at_scale(*shape, *scale_120) else {
                continue;
            };
            let key = (*shape, *scale_120);
            if self
                .cursors
                .get(&key)
                .is_some_and(|(uploaded, _)| Rc::ptr_eq(uploaded, &image))
            {
                continue;
            }
            match self
                .gles
                .upload(image.image.width, image.image.height, &image.image.pixels)
            {
                Ok(texture) => {
                    self.cursors.insert(key, (image, texture));
                }
                Err(error) => {
                    self.cursors.remove(&key);
                    crate::log::warning!("could not upload a cursor: {error}");
                }
            }
        }
        self.icons
            .retain(|id, _| state.window_stack().iter().any(|w| w.surface == *id));
        let active = |view: &OutputView| state.outputs().iter().any(|o| o.number == view.number());
        self.output_frames.retain(|view, _| active(view));
        self.output_glyphs.retain(|view, _| active(view));
        let mut visible = scene.output.map(|view| {
            if let OutputView::Live(number) = view {
                self.output_frames.remove(&OutputView::Capture(number));
            }
            let keys = self.output_frames.entry(view).or_default();
            keys.clear();
            keys
        });
        let mut visible_glyphs = scene.output.map(|view| {
            if let OutputView::Live(number) = view {
                self.output_glyphs.remove(&OutputView::Capture(number));
            }
            let keys = self.output_glyphs.entry(view).or_default();
            keys.clear();
            keys
        });
        let mut offscreen_frames = std::collections::HashSet::new();
        let mut seen_glyphs = std::collections::HashSet::new();
        let mut has_ask = false;
        for element in &scene.elements {
            match element {
                Element::Frame { rect, tile } => {
                    let size = tile.size(*rect);
                    let key = (*tile, size);
                    if let Some(keys) = &mut visible {
                        keys.insert(key);
                    } else {
                        offscreen_frames.insert(key);
                    }
                    if let std::collections::hash_map::Entry::Vacant(entry) = self.frames.entry(key) {
                        let piece = tile.image(size);
                        match self.gles.upload(piece.width, piece.height, &piece.pixels) {
                            Ok(texture) => {
                                entry.insert(texture);
                            }
                            Err(error) => crate::log::warning!("could not upload a window frame: {error}"),
                        }
                    }
                }
                Element::Icon { surface, serial, .. } => {
                    if self.icons.get(surface).is_some_and(|(cached, _)| cached == serial) {
                        continue;
                    }
                    if let Some(w) = state.window_stack().iter().find(|w| w.surface == *surface) {
                        let icon = w.icon.image();
                        match self.gles.upload(icon.width, icon.height, &icon.pixels) {
                            Ok(texture) => {
                                self.icons.insert(*surface, (*serial, texture));
                            }
                            Err(error) => crate::log::warning!("could not upload window icon: {error}"),
                        }
                    }
                }
                Element::Glyph { rect, colour, glyph } => {
                    if rect.width <= 0 || rect.height <= 0 {
                        continue;
                    }
                    let key = (rect.width, rect.height, *colour, *glyph);
                    seen_glyphs.insert(key);
                    if let Some(keys) = &mut visible_glyphs {
                        keys.insert(key);
                    }
                    if let std::collections::hash_map::Entry::Vacant(entry) = self.glyphs.entry(key) {
                        let image = crate::model::frame::glyph_image(*glyph, rect.width, rect.height, *colour);
                        match self.gles.upload(image.width, image.height, &image.pixels) {
                            Ok(texture) => {
                                entry.insert(texture);
                            }
                            Err(error) => crate::log::warning!("could not upload a glyph: {error}"),
                        }
                    }
                }
                Element::Scrim { colour, .. } => {
                    if self.ask_scrim.as_ref().is_some_and(|(cached, _)| cached == colour) {
                        continue;
                    }
                    match self.gles.upload(1, 1, &[*colour]) {
                        Ok(texture) => self.ask_scrim = Some((*colour, texture)),
                        Err(error) => crate::log::warning!("could not upload ask scrim: {error}"),
                    }
                }
                Element::Ask { serial, .. } => {
                    has_ask = true;
                    if self.ask_card.as_ref().is_some_and(|(cached, _)| cached == serial) {
                        continue;
                    }
                    if let Some((img_serial, img)) = state.ask_rendered_image()
                        && img_serial == *serial
                    {
                        match self.gles.upload(img.width, img.height, &img.pixels) {
                            Ok(texture) => self.ask_card = Some((img_serial, texture)),
                            Err(error) => crate::log::warning!("could not upload ask card: {error}"),
                        }
                    }
                }
                _ => {}
            }
        }
        self.frames.retain(|key, _| {
            offscreen_frames.contains(key) || self.output_frames.values().any(|keys| keys.contains(key))
        });
        self.glyphs
            .retain(|key, _| seen_glyphs.contains(key) || self.output_glyphs.values().any(|keys| keys.contains(key)));
        // Keep the cached ask card texture until the ask closes, even when drawing outputs without it.
        if !has_ask && state.ask_rendered_image().is_none() {
            self.ask_card = None;
        }
        for element in &scene.elements {
            let Element::Surface { surface: id, .. } = element else {
                continue;
            };
            let Some(surface) = state.surface(*id) else {
                continue;
            };
            let Some(Content::Copied(image, _)) = &surface.current.content else {
                continue;
            };
            let serial = surface.current.content_serial;
            if let Some((uploaded, commits, texture)) = self.textures.get_mut(id) {
                if *uploaded == serial {
                    continue;
                }
                let damaged = (texture.width, texture.height) == (image.width, image.height);
                if let Some(rects) = damaged.then(|| surface.buffer_damage_since(*commits)).flatten() {
                    let bounds = Rect::new(0, 0, image.width, image.height);
                    for rect in rects.iter().map(|rect| rect.intersection(&bounds)) {
                        if !rect.is_empty() {
                            self.gles.update(
                                texture,
                                &image.pixels,
                                image.width,
                                (rect.x, rect.y, rect.width, rect.height),
                            );
                        }
                    }
                    (*uploaded, *commits) = (serial, surface.commits);
                    continue;
                }
            }
            match self.gles.upload(image.width, image.height, &image.pixels) {
                Ok(texture) => {
                    self.textures.insert(*id, (serial, surface.commits, texture));
                }
                Err(error) => crate::log::warning!("could not upload a surface: {error}"),
            }
        }
    }

    /// Draws a scene into a target, only inside `damage`, then waits until
    /// the GPU is done. Outside it, the target keeps what it held.
    pub(crate) fn draw(&mut self, state: &State, scene: &Scene, target: &Target, damage: &[Rect]) {
        let _ = self.draw_inner(state, scene, target, damage, false);
    }

    /// Draws a primary display frame, flushing with a native EGL fence when supported.
    pub(crate) fn draw_frame(
        &mut self,
        state: &State,
        scene: &Scene,
        target: &Target,
        damage: &[Rect],
    ) -> (Option<OwnedFd>, Vec<Rc<GpuContent>>) {
        self.draw_inner(state, scene, target, damage, true)
    }

    fn opaque(&self, state: &State, id: SurfaceId) -> bool {
        let Some(surface) = state.surface(id) else {
            return false;
        };
        let current = &surface.current;
        let no_alpha = match &current.content {
            Some(Content::Copied(_, format)) => {
                if !matches!(self.textures.get(&id), Some((serial, ..)) if *serial == current.content_serial) {
                    return false;
                }
                *format == format::XRGB8888
            }
            Some(Content::Gpu(gpu)) => gpu.opaque,
            None => return false,
        };
        no_alpha
            || (current.source.is_none()
                && current.opaque.as_ref().is_some_and(|region| {
                    let (width, height) = current.size();
                    region.has_covering_rect(Rect::new(0, 0, width, height))
                }))
    }

    fn draw_inner(
        &mut self,
        state: &State,
        scene: &Scene,
        target: &Target,
        damage: &[Rect],
        async_frame: bool,
    ) -> (Option<OwnedFd>, Vec<Rc<GpuContent>>) {
        let draw_start = async_frame.then(crate::timing::start).flatten();
        let mut sampled: Vec<Rc<GpuContent>> = Vec::new();
        self.prepare(state, scene);
        let mut frame = self.gles.frame(target);
        for clip in damage {
            let clip_box = (clip.x, clip.y, clip.width, clip.height);
            frame.clear(clip_box, scene.background);
            for element in layers_for_clip(&scene.elements, *clip, |id| self.opaque(state, id)) {
                match element {
                    Element::Surface {
                        surface: id,
                        rect,
                        clip: tile,
                    } => {
                        let visible = tile.map_or(*clip, |tile| tile.intersection(clip));
                        if visible.is_empty() || !rect.overlaps(&visible) {
                            continue;
                        }
                        let Some(surface) = state.surface(*id) else {
                            continue;
                        };
                        let texture = match &surface.current.content {
                            Some(Content::Gpu(gpu)) => {
                                if async_frame && !sampled.iter().any(|existing| Rc::ptr_eq(existing, gpu)) {
                                    sampled.push(gpu.clone());
                                }
                                &*gpu.texture
                            }
                            Some(Content::Copied(..)) => match self.textures.get(id) {
                                Some((_, _, texture)) => texture,
                                None => continue,
                            },
                            None => continue,
                        };
                        frame.draw(
                            texture,
                            surface.current.source_in_buffer(),
                            (rect.x, rect.y, rect.width, rect.height),
                            (visible.x, visible.y, visible.width, visible.height),
                            false,
                            1.0,
                        );
                    }
                    Element::Solid { rect, colour } => {
                        let inside = rect.intersection(clip);
                        frame.clear((inside.x, inside.y, inside.width, inside.height), *colour);
                    }
                    Element::Cursor { shape, scale_120, rect } => {
                        if !rect.overlaps(clip) {
                            continue;
                        }
                        let Some((_, texture)) = self.cursors.get(&(*shape, *scale_120)) else {
                            if let Some(cursor) = state.cursor_image_at_scale(*shape, *scale_120) {
                                for (area, ink) in cursor.fallback(*rect) {
                                    let part = area.intersection(clip);
                                    frame.clear((part.x, part.y, part.width, part.height), ink);
                                }
                            }
                            continue;
                        };
                        frame.draw(
                            texture,
                            (0.0, 0.0, texture.width as f32, texture.height as f32),
                            (rect.x, rect.y, rect.width, rect.height),
                            clip_box,
                            false,
                            1.0,
                        );
                    }
                    Element::Frame { rect, tile } => {
                        if !rect.overlaps(clip) {
                            continue;
                        }
                        if let Some(texture) = self.frames.get(&(*tile, tile.size(*rect))) {
                            frame.draw(
                                texture,
                                (0., 0., texture.width as f32, texture.height as f32),
                                (rect.x, rect.y, rect.width, rect.height),
                                clip_box,
                                false,
                                1.,
                            );
                        } else {
                            for (area, colour) in tile.fallback(*rect) {
                                let inside = area.intersection(clip);
                                frame.clear((inside.x, inside.y, inside.width, inside.height), colour);
                            }
                        }
                    }
                    Element::Icon { rect, surface, serial } => {
                        if let Some((_, texture)) = self
                            .icons
                            .get(surface)
                            .filter(|(cached, _)| cached == serial && rect.overlaps(clip))
                        {
                            frame.draw(
                                texture,
                                (0., 0., texture.width as f32, texture.height as f32),
                                (rect.x, rect.y, rect.width, rect.height),
                                clip_box,
                                false,
                                1.,
                            );
                        }
                    }
                    Element::Glyph { rect, colour, glyph } => {
                        if let Some(texture) = self
                            .glyphs
                            .get(&(rect.width, rect.height, *colour, *glyph))
                            .filter(|_| rect.overlaps(clip))
                        {
                            frame.draw(
                                texture,
                                (0., 0., texture.width as f32, texture.height as f32),
                                (rect.x, rect.y, rect.width, rect.height),
                                clip_box,
                                false,
                                1.,
                            );
                        }
                    }
                    Element::Scrim { rect, colour } => {
                        let Some((_, texture)) = self
                            .ask_scrim
                            .as_ref()
                            .filter(|(cached, _)| cached == colour && rect.overlaps(clip))
                        else {
                            continue;
                        };
                        frame.draw(
                            texture,
                            (0.0, 0.0, 1.0, 1.0),
                            (rect.x, rect.y, rect.width, rect.height),
                            clip_box,
                            false,
                            1.0,
                        );
                    }
                    Element::Ask { rect, serial } => {
                        let Some((_, texture)) = self
                            .ask_card
                            .as_ref()
                            .filter(|(cached, _)| cached == serial && rect.overlaps(clip))
                        else {
                            continue;
                        };
                        frame.draw(
                            texture,
                            (0.0, 0.0, texture.width as f32, texture.height as f32),
                            (rect.x, rect.y, rect.width, rect.height),
                            clip_box,
                            false,
                            1.0,
                        );
                    }
                }
            }
        }
        if async_frame {
            let finish_start = crate::timing::start();
            let fence = frame.flush_fence();
            if fence.is_none() {
                crate::timing::record_gl_finish(finish_start);
                for gpu in &sampled {
                    debug_assert!(Rc::strong_count(gpu) > 1);
                }
                sampled.clear();
            }
            crate::timing::record_gpu_draw(draw_start);
            (fence, sampled)
        } else {
            frame.finish();
            (None, Vec::new())
        }
    }

    /// Draws a scene whole into a target of its own and reads it back, for
    /// a display the GPU cannot draw into.
    pub(crate) fn draw_to_image(&mut self, state: &State, scene: &Scene) -> io::Result<Image> {
        let target = self.gles.offscreen(scene.size.0, scene.size.1)?;
        self.draw(state, scene, &target, &[Rect::new(0, 0, scene.size.0, scene.size.1)]);
        Ok(self.read(&target))
    }

    fn read(&self, target: &Target) -> Image {
        let frame = self.gles.frame(target);
        let pixels = frame.read((0, 0, target.width, target.height));
        frame.finish();
        Image {
            width: target.width,
            height: target.height,
            pixels,
        }
    }
}

/// An output the GLES renderer draws into one target of its own, frame
/// after frame, only where it changed. For the tests, which hold each frame
/// beside one drawn whole.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[derive(Default)]
pub struct OffscreenOutput {
    target: Option<Target>,
    tracker: crate::model::damage::DamageTracker,
}

#[cfg(any(test, feature = "test-support"))]
impl OffscreenOutput {
    /// Draws the output's next frame where it changed, and reads it back
    /// with the damage that was drawn.
    pub fn draw(&mut self, state: &State, output: u64, renderer: &mut Renderer) -> io::Result<(Image, Vec<Rect>)> {
        let scene = state.scene(output).ok_or_else(|| io::Error::other("no such output"))?;
        let fits = self
            .target
            .as_ref()
            .is_some_and(|target| (target.width, target.height) == scene.size);
        let target = match self.target.take().filter(|_| fits) {
            Some(target) => target,
            None => renderer.gles.offscreen(scene.size.0, scene.size.1)?,
        };
        let target = self.target.insert(target);
        let damage = self.tracker.damage(state, &scene, if fits { 1 } else { 0 });
        renderer.draw(state, &scene, target, &damage);
        Ok((renderer.read(target), damage))
    }
}

/// Draws an output with the pointer, as a backend that draws the pointer
/// does, with the GLES renderer into a target of its own, and reads it back.
/// For the tests.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn render_output_with_cursor_offscreen(state: &State, output: u64, renderer: &mut Renderer) -> io::Result<Image> {
    let scene = state
        .scene_with_cursor(output)
        .ok_or_else(|| io::Error::other("no such output"))?;
    renderer.draw_to_image(state, &scene)
}

/// Draws an output with the GLES renderer into a target of its own and
/// reads it back. For the tests, which hold the CPU renderer's frame beside
/// it.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn render_output_offscreen(state: &State, output: u64, renderer: &mut Renderer) -> io::Result<Image> {
    let scene = state.scene(output).ok_or_else(|| io::Error::other("no such output"))?;
    renderer.draw_to_image(state, &scene)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{frame::HEIGHT, scene::FrameStyle};

    #[test]
    fn a_workspace_preview_draws_rounded_frames_without_an_output_and_releases_them_after_use() {
        let Some(gles) = fulcrum_sys::skip::surfaceless_gles() else {
            return;
        };
        let mut renderer = Renderer::new(gles);
        let state = State::new().unwrap();
        let mut scene = Scene {
            output: None,
            size: (400, 300),
            background: 0xffdd_dddd,
            elements: Vec::new(),
        };
        FrameStyle {
            border: 1,
            radius: 10,
            shadow: 8,
        }
        .decorate(
            Rect::new(40, 40, 200, 100),
            HEIGHT,
            0xff49_d7e8,
            0xff21_262c,
            &mut scene.elements,
        );
        let mut preview = scene.fitted((192, 120));
        let image = renderer.draw_to_image(&state, &preview).unwrap();
        assert!(!renderer.frames.is_empty());
        assert!(renderer.output_frames.is_empty());
        assert_ne!(image.pixel(16, 16), Some(0xff21_262c));
        assert_ne!(image.pixel(15, 40), Some(preview.background));
        assert_eq!(image.pixel(40, 20), Some(0xff21_262c));
        preview.elements.clear();
        renderer.draw_to_image(&state, &preview).unwrap();
        assert!(renderer.frames.is_empty());
    }

    #[test]
    fn a_live_draw_keeps_the_mirrors_scaled_window_frames() {
        let Some(gles) = fulcrum_sys::skip::surfaceless_gles() else {
            return;
        };
        let mut renderer = Renderer::new(gles);
        let mut state = State::new().unwrap();
        let output = state.add_output("TEST-1", (400, 300), 60_000);
        let mut mirror = state.mirror_scene(output).unwrap();
        FrameStyle {
            border: 1,
            radius: 10,
            shadow: 8,
        }
        .decorate(
            Rect::new(40, 40, 200, 100),
            HEIGHT,
            0xff49_d7e8,
            0xff21_262c,
            &mut mirror.elements,
        );
        renderer.draw_to_image(&state, &mirror.fitted((200, 150))).unwrap();
        let count = renderer.frames.len();
        assert!(count > 0);
        renderer.draw_to_image(&state, &state.scene(output).unwrap()).unwrap();
        assert_eq!(renderer.frames.len(), count);
        renderer
            .draw_to_image(&state, &state.mirror_scene(output).unwrap())
            .unwrap();
        assert!(renderer.frames.is_empty());
    }

    #[test]
    fn a_stationary_pointer_damages_only_its_pixels_when_the_family_changes() {
        use crate::{
            model::{damage::DamageTracker, icons::IconTreatment},
            xcursor::CursorStyle,
        };

        let Some(gles) = fulcrum_sys::skip::surfaceless_gles() else {
            return;
        };
        let mut renderer = Renderer::new(gles);
        let mut state = State::new().unwrap();
        let output = state.add_output("TEST-1", (600, 450), 60_000);
        state.set_output_scale(output, 180).unwrap();
        state.pointer_moved(100., 100.);
        let target = renderer.gles.offscreen(600, 450).unwrap();
        let mut tracker = DamageTracker::default();
        let mut last = None;
        for family in [IconTreatment::Outline, IconTreatment::Solid, IconTreatment::Duotone] {
            let style = CursorStyle::new(family, 32).unwrap();
            state.set_cursor_style(style);
            let scene = state.scene_with_cursor(output).unwrap();
            assert!(tracker.changes(&state, &scene));
            let damage = tracker.damage(&state, &scene, 1);
            if last.is_some() {
                assert_eq!(damage, [Rect::new(144, 146, 48, 48)]);
            }
            renderer.draw(&state, &scene, &target, &damage);
            let gpu = renderer.read(&target);
            let cpu = state.render_output_with_cursor(output).unwrap();
            assert_ne!(last.as_ref(), Some(&gpu));
            for (&a, &b) in gpu.pixels.iter().zip(&cpu.pixels) {
                assert!(
                    a.to_be_bytes()
                        .into_iter()
                        .zip(b.to_be_bytes())
                        .all(|(x, y)| x.abs_diff(y) <= 1),
                    "{family:?} {a:08x} {b:08x}"
                );
            }
            last = Some(gpu);
            state.set_cursor_style(style);
            assert!(!tracker.changes(&state, &state.scene_with_cursor(output).unwrap()));
        }
    }

    #[test]
    fn a_copied_xrgb_surface_only_covers_other_layers_with_its_current_texture() {
        use crate::identity::Identity;
        use fulcrum_wire::{NewId, ObjectId, protocol::wayland::wl_compositor};
        use std::os::unix::net::UnixStream;

        let Some(gles) = fulcrum_sys::skip::surfaceless_gles() else {
            return;
        };
        let mut renderer = Renderer::new(gles);
        let mut state = State::new().unwrap();
        let (server, _peer) = UnixStream::pair().unwrap();
        state.add_client(server, Identity::App, None);
        state
            .compositor_request(1, 6, wl_compositor::Request::CreateSurface { id: NewId(2) })
            .unwrap();
        let id = state.checked_surface(1, ObjectId(2));
        let mut image = Image::new(2, 2);
        image.pixels.fill(0xff00_8000);
        let texture = renderer.gles.upload(2, 2, &image.pixels).unwrap();
        let current = &mut state.surface_mut(id).current;
        current.content = Some(Content::Copied(image, format::XRGB8888));
        current.content_serial = 1;
        assert!(!renderer.opaque(&state, id));
        renderer.textures.insert(id, (1, 1, texture));
        assert!(renderer.opaque(&state, id));
        state.surface_mut(id).current.content_serial += 1;
        assert!(!renderer.opaque(&state, id));
    }

    #[test]
    fn each_clip_starts_at_its_topmost_opaque_cover_and_keeps_transparent_layers_above_it() {
        let whole = Rect::new(0, 0, 120, 80);
        let tile = Rect::new(0, 0, 60, 80);
        let window = |surface, clip| Element::Surface {
            surface,
            rect: whole,
            clip,
        };
        let stack = [window(1, None), window(2, Some(tile)), window(3, None)];
        assert_eq!(layers_for_clip(&stack, tile, |id| id == 2), &stack[1..]);
        assert_eq!(layers_for_clip(&stack, whole, |id| id == 2), stack);
        assert_eq!(layers_for_clip(&stack, tile, |_| false), stack);
        assert_eq!(layers_for_clip(&stack, tile, |_| true), &stack[2..]);
        let frame = Element::Solid {
            rect: tile,
            colour: 0xff00_0000,
        };
        let stack = [window(1, None), frame, window(2, None)];
        assert_eq!(layers_for_clip(&stack, tile, |_| false), &stack[1..]);
        assert_eq!(layers_for_clip(&stack, whole, |_| false), stack);
    }

    #[test]
    fn alternating_outputs_reuse_their_frame_textures_until_the_last_user_leaves() {
        let Some(gles) = fulcrum_sys::skip::surfaceless_gles() else {
            return;
        };
        let mut renderer = Renderer::new(gles);
        let mut state = State::new().unwrap();
        let first = state.add_output("TEST-1", (400, 300), 60_000);
        let second = state.add_output("TEST-2", (600, 450), 60_000);
        state.set_output_scale(second, 180).unwrap();
        let decorate = |scene: &mut Scene, scale| {
            let style = FrameStyle {
                border: 1,
                radius: 10,
                shadow: 8,
            };
            style.decorate(
                Rect::new(40, 40, 200, 100),
                HEIGHT,
                0xff49_d7e8,
                0xff21_262c,
                &mut scene.elements,
            );
            for element in &mut scene.elements {
                if let Element::Frame { tile, rect } = element {
                    tile.rescale(*rect, |r| crate::scene::scale_rect(r, scale));
                    *rect = crate::scene::scale_rect(*rect, scale);
                }
            }
        };
        let mut a = state.scene(first).unwrap();
        let mut b = state.scene(second).unwrap();
        decorate(&mut a, 120);
        decorate(&mut b, 180);
        let image = renderer.draw_to_image(&state, &a).unwrap();
        assert_eq!(image.pixel(100, 50), Some(0xff21_262c));
        let count = renderer.frames.len();
        assert_eq!(count, 8);
        let bar = renderer
            .frames
            .values()
            .find(|t| t.width == 1 && t.height > HEIGHT)
            .unwrap();
        let marker = 0xff77_22aa;
        renderer
            .gles
            .update(bar, &vec![marker; bar.height as usize], 1, (0, 0, 1, bar.height));
        let mut captured = state.display_capture_scene_native(first, false, false).unwrap();
        renderer.draw_to_image(&state, &captured).unwrap();
        assert_eq!(renderer.frames.len(), count);
        decorate(&mut captured, 120);
        let preview = renderer.draw_to_image(&state, &captured).unwrap();
        assert_eq!(preview.pixel(100, 50), Some(marker));
        renderer.draw_to_image(&state, &state.scene(second).unwrap()).unwrap();
        assert_eq!(renderer.frames.len(), count);
        for _ in 0..3 {
            let other = renderer.draw_to_image(&state, &b).unwrap();
            assert_eq!(other.pixel(150, 75), Some(0xff21_262c));
            let again = renderer.draw_to_image(&state, &a).unwrap();
            assert_eq!(again.pixel(100, 50), Some(marker));
            assert_eq!(renderer.frames.len(), 2 * count);
        }
        state.remove_output(second);
        renderer.draw_to_image(&state, &a).unwrap();
        assert_eq!(renderer.frames.len(), count);
        let third = state.add_output("TEST-3", (400, 300), 60_000);
        let mut shared = state.scene(third).unwrap();
        decorate(&mut shared, 120);
        renderer.draw_to_image(&state, &shared).unwrap();
        renderer.draw_to_image(&state, &state.scene(first).unwrap()).unwrap();
        assert_eq!(renderer.frames.len(), count);
        let again = renderer.draw_to_image(&state, &shared).unwrap();
        assert_eq!(again.pixel(100, 50), Some(marker));
        renderer.draw_to_image(&state, &state.scene(third).unwrap()).unwrap();
        assert!(renderer.frames.is_empty());
    }

    #[test]
    fn the_agents_pointer_blends_the_same_in_both_renderers_and_leaves_no_trail_at_each_scale() {
        use crate::model::{
            damage::DamageTracker,
            scene::{Glyph, agent_pointer},
        };

        let Some(gles) = fulcrum_sys::skip::surfaceless_gles() else {
            return;
        };
        let mut renderer = Renderer::new(gles);
        let mut state = State::new().unwrap();
        let size = (400, 300);
        let scales = [120, 150, 180, 240, 360];
        let mut displays = scales.map(|scale| {
            let output = state.add_output(&format!("TEST-{scale}"), size, 60_000);
            let target = renderer.gles.offscreen(size.0, size.1).unwrap();
            (output, scale, target, DamageTracker::default())
        });
        for (step, tip) in [(150, 120), (163, 131), (210, 120), (398, 298)].into_iter().enumerate() {
            for (output, scale, target, tracker) in &mut displays {
                let mut scene = state.scene(*output).unwrap();
                scene.elements = vec![Element::Solid {
                    rect: Rect::new(0, 0, 160, size.1),
                    colour: 0xffff_ffff,
                }];
                let bare = state.draw_scene(&scene);
                let rect = agent_pointer::placed(tip, *scale);
                scene.elements.push(Element::Glyph {
                    rect,
                    colour: 0xff49_d7e8,
                    glyph: Glyph::AgentPointer,
                });
                let damage = tracker.damage(&state, &scene, step.min(1));
                renderer.draw(&state, &scene, target, &damage);
                let gpu = renderer.read(target);
                let cpu = state.draw_scene(&scene);
                for (index, (&a, &b)) in gpu.pixels.iter().zip(&cpu.pixels).enumerate() {
                    let mut channels = a.to_be_bytes().into_iter().zip(b.to_be_bytes());
                    assert!(
                        channels.all(|(a, b)| a.abs_diff(b) <= 1),
                        "{scale} {index}: {a:08x} {b:08x}"
                    );
                    let (x, y) = (index as i32 % size.0, index as i32 / size.0);
                    if !rect.contains(x, y) {
                        assert_eq!(a, bare.pixels[index], "{scale}: a trail at {x},{y}");
                    }
                }
            }
            assert_eq!(renderer.glyphs.len(), scales.len(), "one texture for each scale");
        }
        for (output, ..) in &displays {
            renderer.draw_to_image(&state, &state.scene(*output).unwrap()).unwrap();
        }
        assert!(renderer.glyphs.is_empty());
    }

    #[test]
    fn cursor_textures_are_pruned_to_active_output_scales() {
        let Some(gles) = fulcrum_sys::skip::surfaceless_gles() else {
            return;
        };
        let mut renderer = Renderer::new(gles);
        let mut state = State::new().unwrap();
        state.set_cursor_style(crate::xcursor::CursorStyle::default());
        let output = state.add_output("TEST-1", (800, 600), 60_000);
        state.pointer_moved(100., 100.);
        for scale in [120, 126, 132, 138, 186] {
            state.set_output_scale(output, scale).unwrap();
            let scene = state.scene_with_cursor(output).unwrap();
            renderer.draw_to_image(&state, &scene).unwrap();
        }
        assert!(renderer.cursors.keys().all(|(_, s)| *s == 120 || *s == 186));
        assert!(renderer.cursors.keys().any(|(_, s)| *s == 186));
    }
}
