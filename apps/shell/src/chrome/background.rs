// SPDX-License-Identifier: MIT
use gpui::{
    layer_shell::{Anchor, KeyboardInteractivity, Layer},
    prelude::*,
    *,
};
use std::collections::HashMap;

use crate::{
    lock,
    model::Model,
    theme,
    ui::{asset, layer},
};

#[cfg(test)]
mod tests;

pub(crate) fn open_backgrounds(model: &Entity<Model>, cx: &mut App) {
    sync_backgrounds(model, cx);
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
                cx.notify();
            }
        });
    }
    for (display_id, physical_size) in missing {
        if let Err(error) = cx.open_window(background_options(display_id), |_, cx| {
            cx.new(|_| Background {
                model: model.clone(),
                display_id,
                physical_size,
            })
        }) {
            log::error!("Opening wallpaper on {display_id:?}: {error}");
        }
    }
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

pub(crate) fn background_asset(preferences: &theme::Preferences) -> Option<&'static str> {
    if preferences.studio {
        return None;
    }
    Some(preferences.wallpaper.asset_name())
}

struct Background {
    model: Entity<Model>,
    display_id: DisplayId,
    physical_size: Size<DevicePixels>,
}

impl Render for Background {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        let p = m.palette();
        let Some(file) = background_asset(&m.preferences) else {
            return div().size_full().bg(rgb(p.canvas));
        };
        if let Some(wallpaper) = &m.wallpaper {
            return div()
                .size_full()
                .bg(rgb(lock::LOCK_VOID))
                .child(img(wallpaper.image.clone()).size_full().object_fit(ObjectFit::Cover));
        }
        match m.preferences.wallpaper {
            theme::Wallpaper::Nightwatch => {
                let vp = window.viewport_size();
                let vp_w: f32 = vp.width.into();
                let vp_h: f32 = vp.height.into();
                let artwork = match lock::nightwatch_size(vp_w, vp_h) {
                    Some((bg_w, bg_h)) => img(asset(file))
                        .absolute()
                        .top_0()
                        .right_0()
                        .w(px(bg_w))
                        .h(px(bg_h))
                        .object_fit(ObjectFit::Fill),
                    None => img(asset(file)).size_full().object_fit(ObjectFit::Cover),
                };
                div()
                    .relative()
                    .size_full()
                    .overflow_hidden()
                    .bg(rgb(lock::LOCK_GROUND))
                    .child(artwork)
            }
            theme::Wallpaper::SignalFeather | theme::Wallpaper::QuietSignal => div()
                .size_full()
                .bg(rgb(lock::LOCK_VOID))
                .child(img(asset(file)).size_full().object_fit(ObjectFit::Cover)),
        }
    }
}
