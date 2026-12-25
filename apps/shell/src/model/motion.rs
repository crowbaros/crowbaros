// SPDX-License-Identifier: MIT

use crate::theme::Wallpaper;
use crowbar_theme::{
    ActiveTheme,
    wallpaper::{Fit, Ground, Veil},
};
use gpui::{AnyWindowHandle, App, DevicePixels, ImageId, RenderImage, Size, Task};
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
    Supplied(Arc<RenderImage>, (u32, u32)),
    Plain(Ground),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Drawn {
    Image(ImageId),
    Plain(Ground),
}

impl Picture {
    pub(crate) fn drawn(&self) -> Drawn {
        match self {
            Self::Builtin(_, image) | Self::Supplied(image, _) => Drawn::Image(image.id),
            Self::Plain(ground) => Drawn::Plain(*ground),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Look {
    pub(crate) fit: Fit,
    pub(crate) canvas: u32,
    pub(crate) veil: Option<Veil>,
}

impl Look {
    pub(crate) fn of(active: &ActiveTheme) -> Self {
        Self {
            fit: active.wallpaper.adjustments.fit,
            canvas: active.colors.canvas,
            veil: active.veil(),
        }
    }
}

pub(crate) struct Outgoing {
    pub(crate) start: Instant,
    pub(crate) layers: Vec<(AnyWindowHandle, Size<DevicePixels>)>,
    pub(crate) picture: Picture,
    pub(crate) look: Look,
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
        if let Picture::Supplied(image, _) = fade.picture {
            cx.drop_image(image, None);
        }
        for image in fade.native {
            cx.drop_image(image, None);
        }
        fade.layers
    }
}
