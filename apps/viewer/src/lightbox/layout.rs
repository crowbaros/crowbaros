// SPDX-License-Identifier: MIT
use super::*;

pub(super) const TOOLS: f32 = 40.;
pub(super) const FOOT: f32 = 44.;
pub(super) const STATUS: f32 = 28.;
pub(super) const CAPTION: f32 = 32.;
pub(super) const GAP: f32 = 8.;

pub(super) fn stage_size(size: Size<Pixels>, p: UiPalette) -> (f32, f32) {
    let width = (f32::from(size.width) - 2. * GAP).max(1.);
    let bars = crowbar_ui::titlebar_height(p) + p.grow(TOOLS) + p.grow(FOOT) + p.grow(STATUS);
    let height = (f32::from(size.height - bars) - 2. * GAP).max(80.);
    (width, height)
}

impl Lightbox {
    pub(super) fn panes(&self, viewport: Size<Pixels>, p: UiPalette) -> (usize, f32, f32) {
        let (width, height) = stage_size(viewport, p);
        let count = match self.mode {
            Mode::Grid => self.items.len(),
            Mode::Side => 2,
            Mode::Swipe | Mode::Onion => 1,
        };
        let columns = (count as f32).sqrt().ceil() as usize;
        let rows = count.div_ceil(columns);
        let width = (width + GAP) / columns as f32 - GAP;
        let slider = if self.mode == Mode::Onion { 32. } else { 0. };
        let height = (height + GAP) / rows as f32 - GAP - f32::from(p.grow(CAPTION)) - slider;
        (columns, width.max(1.), height.max(1.))
    }

    pub(super) fn picture_size(&self, index: usize, width: f32, height: f32) -> (f32, f32) {
        let (w, h) = self.items[index].raster.dimensions();
        let scale = (width / w as f32).min(height / h as f32) * self.zoom;
        (scale * w as f32, scale * h as f32)
    }

    pub(crate) fn clamp_pan(&mut self, viewport: Size<Pixels>, p: UiPalette) {
        if self.zoom <= 1. {
            self.pan = Point::default();
            return;
        }
        let (_, width, height) = self.panes(viewport, p);
        let mut x = 0_f32;
        let mut y = 0_f32;
        for index in 0..self.items.len() {
            if self.mode == Mode::Grid || index == 0 || index == self.peer {
                let (iw, ih) = self.picture_size(index, width, height);
                x = x.max((iw - width) / 2.);
                y = y.max((ih - height) / 2.);
            }
        }
        self.pan.x = self.pan.x.clamp(px(-x), px(x));
        self.pan.y = self.pan.y.clamp(px(-y), px(y));
    }
}
