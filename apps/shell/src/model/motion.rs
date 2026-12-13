// SPDX-License-Identifier: MIT

use crate::theme::Wallpaper;
use gpui::{AnyWindowHandle, App, DevicePixels, RenderImage, Size, Task};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) const FADE: Duration = Duration::from_millis(240);

#[derive(Default)]
pub(crate) struct Motion {
    last_choice: Option<Instant>,
    last_key: Option<Instant>,
    rapid: bool,
    pub(crate) fading: Option<Outgoing>,
}

pub(crate) struct Outgoing {
    pub(crate) start: Instant,
    pub(crate) layers: Vec<(AnyWindowHandle, Size<DevicePixels>)>,
    pub(crate) wallpaper: Wallpaper,
    pub(crate) picture: Option<Arc<RenderImage>>,
    pub(crate) native: Vec<Arc<RenderImage>>,
    pub(crate) _release: Task<()>,
}

impl Outgoing {
    pub(crate) fn opacity(&self, now: Instant) -> f32 {
        let t = (now.saturating_duration_since(self.start).as_secs_f32() / FADE.as_secs_f32()).min(1.);
        1. - t * t * (3. - 2. * t)
    }
}

impl Motion {
    pub(crate) fn browse(&mut self, now: Instant) {
        self.rapid = self
            .last_key
            .replace(now)
            .is_some_and(|last| now.duration_since(last) < FADE);
    }

    pub(crate) fn end_browse(&mut self) {
        self.last_key = None;
        self.rapid = false;
    }

    pub(crate) fn settled(&mut self, now: Instant, preview: bool) -> bool {
        let rapid = std::mem::take(&mut self.rapid);
        let last = self.last_choice.replace(now);
        !(preview && rapid) && last.is_none_or(|last| now.duration_since(last) >= FADE)
    }

    pub(crate) fn finish(&mut self, cx: &mut App) -> Vec<(AnyWindowHandle, Size<DevicePixels>)> {
        let Some(fade) = self.fading.take() else {
            return Vec::new();
        };
        for image in fade.picture.into_iter().chain(fade.native) {
            cx.drop_image(image, None);
        }
        fade.layers
    }
}
