// SPDX-License-Identifier: MIT
use gpui::{prelude::*, *};

use crate::{
    appearance, lock,
    ui::{Model, asset},
};

pub(crate) fn background_asset(preferences: &appearance::Preferences) -> Option<&'static str> {
    if preferences.studio {
        return None;
    }
    Some(match preferences.wallpaper {
        appearance::Wallpaper::SignalFeather => "wallpaper.png",
        appearance::Wallpaper::Nightwatch => "nightwatch.png",
        appearance::Wallpaper::QuietSignal => "quiet-signal.png",
    })
}

pub(crate) struct Background {
    pub(crate) model: Entity<Model>,
}

impl Render for Background {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        let p = m.palette();
        let Some(file) = background_asset(&m.preferences) else {
            return div().size_full().bg(rgb(p.canvas));
        };
        if let Some(image) = &m.wallpaper {
            return div()
                .size_full()
                .bg(rgb(lock::LOCK_VOID))
                .child(img(image.clone()).size_full().object_fit(ObjectFit::Cover));
        }
        match m.preferences.wallpaper {
            appearance::Wallpaper::Nightwatch => {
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
            appearance::Wallpaper::SignalFeather | appearance::Wallpaper::QuietSignal => div()
                .size_full()
                .bg(rgb(lock::LOCK_VOID))
                .child(img(asset(file)).size_full().object_fit(ObjectFit::Cover)),
        }
    }
}
