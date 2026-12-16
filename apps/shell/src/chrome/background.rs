// SPDX-License-Identifier: MIT
use gpui::{
    layer_shell::{Anchor, KeyboardInteractivity, Layer},
    prelude::*,
    *,
};
use std::{collections::HashMap, sync::Arc};

use crate::{
    lock,
    model::{
        Model,
        motion::{FADE, InterruptFade, Outgoing, Picture},
    },
    theme,
    ui::{asset, layer},
    wallpaper::{RenderedWallpaper, native},
};

#[cfg(test)]
mod tests;

pub(crate) fn open_backgrounds(model: &Entity<Model>, cx: &mut App) {
    sync_backgrounds(model, cx);
    cx.subscribe(model, |model, _: &InterruptFade, cx| finish_transition(&model, cx))
        .detach();
    let model = model.clone();
    cx.observe_displays(move |_, cx| sync_backgrounds(&model, cx)).detach();
}

fn sync_backgrounds(model: &Entity<Model>, cx: &mut App) {
    let mut missing: HashMap<_, _> = cx
        .displays()
        .into_iter()
        .filter_map(|display| {
            let pixels = display.physical_size()?;
            (pixels.width.0 > 0 && pixels.height.0 > 0).then_some((display.id(), pixels))
        })
        .collect();
    for layer in cx.windows().into_iter().filter_map(|w| w.downcast::<Background>()) {
        let _ = layer.update(cx, |background, window, cx| {
            let Some(pixels) = missing.remove(&background.display_id) else {
                window.remove_window();
                return;
            };
            if background.physical_size != pixels {
                background.physical_size = pixels;
                background.shown = None;
                background.exact = window.set_layer_pixel_size(native::supported_size(pixels).then_some(pixels));
                cx.notify();
            }
        });
    }
    for (display_id, physical_size) in missing {
        if let Err(error) = cx.open_window(background_options(display_id), |window, cx| {
            let exact = window.set_layer_pixel_size(native::supported_size(physical_size).then_some(physical_size));
            cx.new(|_| Background {
                model: model.clone(),
                display_id,
                physical_size,
                exact,
                shown: None,
                restored: None,
                frame_pending: false,
            })
        }) {
            log::error!("Opening wallpaper on {display_id:?}: {error}");
        }
    }
    sync_native(model, cx);
}

fn exact_layers(cx: &App) -> impl Iterator<Item = (AnyWindowHandle, &Background)> {
    cx.windows().into_iter().filter_map(move |handle| {
        let layer = handle.downcast::<Background>()?.read(cx).ok()?;
        layer.exact.then_some((handle, layer))
    })
}

fn builtin(wallpaper: theme::Wallpaper, cx: &mut App) -> Option<Arc<RenderImage>> {
    cx.fetch_asset::<ImgResourceLoader>(&asset(wallpaper.asset_name()).into())?
        .ok()
}

pub(crate) fn transition(
    m: &mut Model,
    saved: &theme::Appearance,
    picture: Option<&RenderedWallpaper>,
    rapid: bool,
    cx: &mut Context<Model>,
) {
    let switched = m.wallpaper_info != saved.wallpaper
        || (picture.is_none() && m.preferences.wallpaper != saved.preferences.wallpaper);
    let choice = switched
        || saved.trial_sequence != m.trial_sequence
        || m.themes
            .as_ref()
            .is_some_and(|catalog| catalog.active.colors != saved.catalog.active.colors);
    let returning = saved.trial_sequence.is_none() && (m.trial_sequence.is_some() || saved.revision == 0);
    let immediate = rapid
        || saved.wallpaper.as_ref() != picture.map(|p| &p.info)
        || m.wallpaper_info.as_ref() != m.wallpaper.as_ref().map(|p| &p.info)
        || saved.preferences.skip_transitions()
        || cx.reduce_motion()
        || m.lock.is_some()
        || !m.snapshot.connected
        || m.snapshot.locked
        || returning
        || native::in_studio(Some(&saved.catalog), saved.preferences.studio)
        || native::in_studio(m.themes.as_ref(), m.preferences.studio);
    if !choice && !immediate {
        return;
    }
    m.motion.finish(cx);
    if m.themes.is_none() || !choice {
        return;
    }
    let start = cx.background_executor().now();
    if !m.motion.settled(start) || !switched || immediate || m.wallpaper.as_ref().is_some_and(|old| !old.opaque) {
        return;
    }
    let old = match &m.wallpaper {
        Some(old) => Picture::Supplied(old.image.clone()),
        None => {
            let Some(image) = builtin(m.preferences.wallpaper, cx) else {
                return;
            };
            Picture::Builtin(m.preferences.wallpaper, image)
        }
    };
    let layers: Vec<_> = exact_layers(cx)
        .filter_map(|(handle, layer)| {
            let size = layer.physical_size;
            let image = m.native.image(size);
            (layer.shown == Some(image.as_ref().unwrap_or_else(|| old.image()).id)).then_some((handle, size))
        })
        .collect();
    if layers.is_empty() || (picture.is_none() && builtin(saved.preferences.wallpaper, cx).is_none()) {
        return;
    }
    let timer = cx.background_executor().timer(FADE);
    let release = cx.spawn(async move |weak, cx| {
        timer.await;
        let Some(model) = weak.upgrade() else { return };
        cx.update(|cx| finish_transition(&model, cx));
    });
    m.wallpaper = None;
    m.motion.fading = Some(Outgoing {
        layers,
        start,
        picture: old,
        native: m.native.sync(None, []),
        _release: release,
    });
}

pub(crate) fn finish_transition(model: &Entity<Model>, cx: &mut App) {
    if model.read(cx).motion.fading.is_none() {
        return;
    }
    let layers = model.update(cx, |m, cx| m.motion.finish(cx));
    for (handle, size) in layers {
        if let Some(window) = handle.downcast::<Background>() {
            let _ = window.update(cx, |layer, _, cx| {
                if layer.exact && layer.physical_size == size {
                    cx.notify();
                }
            });
        }
    }
    draw_next(model, cx);
}

pub(crate) fn sync_native(model: &Entity<Model>, cx: &mut App) {
    let evicted = model.update(cx, |m, cx| {
        let layers: Vec<_> = exact_layers(cx)
            .map(|(handle, layer)| (handle, layer.physical_size))
            .collect();
        if let Some(fade) = &mut m.motion.fading {
            fade.layers.retain(|layer| layers.contains(layer));
            if fade.layers.is_empty() {
                m.motion.finish(cx);
            }
        }
        let art = native::selected(m.wallpaper.as_ref(), m.themes.as_ref(), m.preferences.studio);
        m.native.sync(art, layers.into_iter().map(|(_, size)| size))
    });
    for image in evicted {
        let size = image.size(0);
        cx.drop_image(image, None);
        refresh_size(size, cx);
    }
    draw_next(model, cx);
}

fn refresh_size(size: Size<DevicePixels>, cx: &mut App) {
    for layer in cx.windows().into_iter().filter_map(|w| w.downcast::<Background>()) {
        let _ = layer.update(cx, |background, _, cx| {
            if background.physical_size == size {
                cx.notify();
            }
        });
    }
}

fn draw_next(model: &Entity<Model>, cx: &mut App) {
    if model.read(cx).motion.fading.is_some() {
        return;
    }
    let Some(job) = model.update(cx, |m, _| m.native.start()) else {
        return;
    };
    let model = model.clone();
    let task = cx.background_executor().spawn(async move { job.draw() });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            if let Some(size) = model.update(cx, |m, _| m.native.finish(result)) {
                refresh_size(size, cx);
            }
            draw_next(&model, cx);
        });
    })
    .detach();
}

fn background_options(display_id: DisplayId) -> WindowOptions {
    WindowOptions {
        display_id: Some(display_id),
        focus: false,
        ..layer(
            "wallpaper",
            Layer::Background,
            Anchor::all(),
            0.,
            0.,
            Some(-1.),
            KeyboardInteractivity::None,
        )
    }
}

pub(crate) fn background_asset(
    preferences: &theme::Preferences,
    catalog: Option<&theme::ThemeCatalog>,
) -> Option<&'static str> {
    if native::in_studio(catalog, preferences.studio) {
        return None;
    }
    Some(preferences.wallpaper.asset_name())
}

struct Background {
    model: Entity<Model>,
    display_id: DisplayId,
    physical_size: Size<DevicePixels>,
    exact: bool,
    shown: Option<ImageId>,
    restored: Option<Arc<RenderImage>>,
    frame_pending: bool,
}

fn artwork(picture: &Picture, exact: Option<Arc<RenderImage>>, window: &Window) -> Div {
    let layer = div().absolute().inset_0();
    if let Some(image) = exact {
        return layer.child(img(image).size_full().object_fit(ObjectFit::Fill));
    }
    let image = img(picture.image().clone());
    let vp = window.viewport_size();
    if matches!(picture, Picture::Builtin(theme::Wallpaper::Nightwatch, _))
        && let Some((width, height)) = lock::nightwatch_size(vp.width.into(), vp.height.into())
    {
        return layer
            .when(vp.width > px(width), |layer| {
                layer.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .right(px(width))
                        .bg(rgb(lock::LOCK_GROUND)),
                )
            })
            .child(
                image
                    .absolute()
                    .top_0()
                    .right_0()
                    .w(px(width))
                    .h(px(height))
                    .object_fit(ObjectFit::Fill),
            );
    }
    layer.child(image.size_full().object_fit(ObjectFit::Cover))
}

impl Background {
    fn retain_restored(&mut self, image: Option<Arc<RenderImage>>, window: &mut Window) {
        if let Some(old) = std::mem::replace(&mut self.restored, image)
            && self.restored.as_ref().is_none_or(|current| current.id != old.id)
        {
            let _ = window.drop_image(old);
        }
    }
}

fn picture_for_layer(
    wallpaper: theme::Wallpaper,
    supplied: Option<Arc<RenderImage>>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Picture> {
    if let Some(image) = supplied {
        return Some(Picture::Supplied(image));
    }
    let image = window
        .use_asset::<ImgResourceLoader>(&asset(wallpaper.asset_name()).into(), cx)?
        .ok()?;
    Some(Picture::Builtin(wallpaper, image))
}

impl Render for Background {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.shown.take();
        let m = self.model.read(cx);
        if background_asset(&m.preferences, m.themes.as_ref()).is_none() {
            self.retain_restored(None, window);
            return div().size_full().bg(rgb(m.palette().canvas));
        }
        let desktop = div().relative().size_full().overflow_hidden().bg(rgb(lock::LOCK_VOID));
        let mut picture = picture_for_layer(
            m.preferences.wallpaper,
            m.wallpaper.as_ref().map(|current| current.image.clone()),
            window,
            cx,
        );
        let m = self.model.read(cx);
        let mut native = self.exact.then(|| m.native.image(self.physical_size)).flatten();
        let retired = m.retired_preview(cx);
        let mut restored = None;
        if retired {
            native = native.filter(|frame| shown == Some(frame.id));
            if native.is_none() && picture.as_ref().is_none_or(|p| shown != Some(p.image().id)) {
                let crate::theme_catalog::Update { saved, image } = m.committed_appearance(cx);
                if native::in_studio(Some(&saved.catalog), saved.preferences.studio) {
                    self.retain_restored(None, window);
                    return div().size_full().bg(rgb(saved.catalog.active.colors.canvas));
                }
                restored = image.map(|image| image.image);
                picture = picture_for_layer(saved.preferences.wallpaper, restored.clone(), window, cx);
            }
        }
        self.retain_restored(restored, window);
        let Some(picture) = picture else { return desktop };
        self.shown = Some(native.as_ref().unwrap_or_else(|| picture.image()).id);
        let desktop = desktop.child(artwork(&picture, native, window));
        if retired {
            return desktop;
        }
        let m = self.model.read(cx);
        if cx.reduce_motion() && m.motion.fading.is_some() {
            let model = self.model.clone();
            cx.defer(move |cx| finish_transition(&model, cx));
            return desktop;
        }
        let now = cx.background_executor().now();
        if self.exact
            && m.lock.is_none()
            && m.snapshot.connected
            && !m.snapshot.locked
            && let Some(previous) = &m.motion.fading
            && previous.layers.contains(&(window.window_handle(), self.physical_size))
            && previous.opacity(now) > 0.
        {
            let opacity = previous.opacity(now);
            let native = previous
                .native
                .iter()
                .find(|frame| frame.size(0) == self.physical_size)
                .cloned();
            let outgoing = artwork(&previous.picture, native, window);
            if !self.frame_pending {
                self.frame_pending = true;
                cx.on_next_frame(window, |layer, _, cx| {
                    layer.frame_pending = false;
                    if layer.model.read(cx).motion.fading.is_some() {
                        cx.notify();
                    }
                });
            }
            return desktop.child(outgoing.opacity(opacity));
        }
        desktop
    }
}
