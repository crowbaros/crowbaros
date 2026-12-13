// SPDX-License-Identifier: MIT

use crate::theme::Wallpaper;
use gpui::{AnyWindowHandle, App, DevicePixels, RenderImage, Size, Task};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) const FADE: Duration = Duration::from_millis(240);

pub(crate) struct ReturnToSaved;

impl gpui::EventEmitter<ReturnToSaved> for super::Model {}

pub(crate) struct InterruptFade;

impl gpui::EventEmitter<InterruptFade> for super::Model {}

#[derive(Default)]
pub(crate) struct Motion {
    last_choice: Option<Instant>,
    pub(crate) fading: Option<Outgoing>,
}

pub(crate) enum Picture {
    Builtin(Wallpaper, Arc<RenderImage>),
    Supplied(Arc<RenderImage>),
}

impl Picture {
    pub(crate) fn image(&self) -> &Arc<RenderImage> {
        match self {
            Self::Builtin(_, image) | Self::Supplied(image) => image,
        }
    }
}

pub(crate) struct Outgoing {
    pub(crate) start: Instant,
    pub(crate) layers: Vec<(AnyWindowHandle, Size<DevicePixels>)>,
    pub(crate) picture: Picture,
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
    pub(crate) fn settled(&mut self, now: Instant) -> bool {
        self.last_choice
            .replace(now)
            .is_none_or(|last| now.duration_since(last) >= FADE)
    }

    pub(crate) fn finish(&mut self, cx: &mut App) -> Vec<(AnyWindowHandle, Size<DevicePixels>)> {
        let Some(fade) = self.fading.take() else {
            return Vec::new();
        };
        if let Picture::Supplied(image) = fade.picture {
            cx.drop_image(image, None);
        }
        for image in fade.native {
            cx.drop_image(image, None);
        }
        fade.layers
    }
}
