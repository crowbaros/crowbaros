// SPDX-License-Identifier: MIT

use super::{Model, Target};
use crate::{
    dock::{MAX_SHELF_ICONS, ShelfEntry, shelf_slot_count},
    ui::DOCK_WIDTH,
};
use crowbar_theme::{
    style::{StyleSettings, SurfaceStyle},
    typography::TextSize,
};

pub(super) const DOCK_INSET: f32 = 6.;
pub(super) const SHELF_INSET: f32 = 5.;
const MIN_SLOT_WIDTH: f32 = 20.;
const DOCK_MARGIN: f32 = 8.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DockFit {
    apps: usize,
    shelf: usize,
    pub(super) slot: f32,
    pub(super) gap: f32,
    full_slot: f32,
    icon_size: f32,
    height: f32,
    count_extra: f32,
    pub(super) first: usize,
    pub(super) visible: usize,
}

impl DockFit {
    pub(crate) fn new(apps: usize, minimized: usize, display_width: Option<f32>) -> Self {
        Self::styled(
            apps,
            minimized,
            display_width,
            StyleSettings::default().resolve(),
            TextSize::DEFAULT,
        )
    }

    fn styled(apps: usize, minimized: usize, display_width: Option<f32>, style: SurfaceStyle, text: TextSize) -> Self {
        let shelf = shelf_slot_count(minimized);
        let gap = f32::from(style.gap);
        let full_slot = f32::from(style.dock_slot());
        let count_width = minimized
            .saturating_sub(MAX_SHELF_ICONS)
            .checked_ilog10()
            .map_or(0., |digits| text.grow(MIN_SLOT_WIDTH + 8. * digits as f32));
        let mut fit = Self {
            apps,
            shelf,
            slot: full_slot,
            full_slot,
            height: style.dock_row().into(),
            gap,
            icon_size: f32::from(style.dock_icon),
            count_extra: (count_width - full_slot).max(0.),
            first: 0,
            visible: apps + shelf.min(MAX_SHELF_ICONS),
        };
        let width = display_width.unwrap_or(f32::INFINITY) - 2. * DOCK_MARGIN;
        if fit.pill_width() <= width {
            return fit;
        }
        let room = width - 2. * DOCK_INSET - if shelf > 0 { SHELF_INSET } else { 0. };
        let full = (1 + apps + shelf) as f32 * (full_slot + gap) - if shelf > 0 { 0. } else { gap };
        let mut scale = room / full;
        if fit.has_count() {
            scale = scale.min((room - count_width) / (full - full_slot));
        }
        let scale = scale.clamp(MIN_SLOT_WIDTH / full_slot, 1.);
        fit.slot = (full_slot * scale).floor();
        fit.gap = (gap * scale).floor();
        fit.count_extra = (count_width - fit.slot).max(0.);
        if fit.pill_width() > width {
            let available = room - fit.count_extra + if shelf > 0 { 0. } else { fit.gap };
            let slots = (available / fit.stride()).floor() as usize;
            let fixed = 3 + usize::from(fit.has_count());
            fit.visible = slots.saturating_sub(fixed).max(1).min(fit.visible);
        }
        fit
    }

    pub(super) fn for_model(
        model: &Model,
        shelf: &[ShelfEntry],
        display_width: Option<f32>,
        reveal: Option<&Target>,
    ) -> Self {
        let mut fit = Self::styled(
            model.dock.slots.len(),
            shelf.len(),
            display_width,
            model.visuals().resolve(),
            model.palette().text_size(),
        );
        fit.first = model.dock_first.min(fit.last());
        if let Some(target) = reveal
            && let Some(index) = target.item(model, shelf)
        {
            fit.first = fit.first.min(index).max((index + 1).saturating_sub(fit.visible));
        }
        fit
    }

    pub(super) fn count_width(self) -> f32 {
        self.slot + self.count_extra
    }

    fn has_count(self) -> bool {
        self.shelf > MAX_SHELF_ICONS
    }

    pub(super) fn last(self) -> usize {
        self.apps + self.shelf.min(MAX_SHELF_ICONS) - self.visible
    }

    pub(super) fn paged(self) -> bool {
        self.last() > 0
    }

    pub(super) fn range(self) -> std::ops::Range<usize> {
        self.first..self.first + self.visible
    }

    pub(super) fn stride(self) -> f32 {
        self.slot + self.gap
    }

    pub(super) fn height(self) -> f32 {
        self.height
    }

    pub(crate) fn icon(self) -> f32 {
        (self.icon_size * self.slot / self.full_slot).round().max(14.)
    }

    pub(crate) fn pill_width(self) -> f32 {
        let ends = if self.paged() { 3 } else { 1 };
        let slots = ends + self.visible + usize::from(self.has_count());
        let inset = if self.shelf > 0 { SHELF_INSET } else { -self.gap };
        slots as f32 * self.stride() + inset + self.count_extra + 2. * DOCK_INSET
    }

    pub(crate) fn layer_width(self, display_width: Option<f32>) -> f32 {
        let width = (self.pill_width() + 120.).max(DOCK_WIDTH);
        display_width.map_or(width, |display| width.min(display))
    }

    pub(crate) fn app_offset(self, index: usize) -> f32 {
        let index = if self.paged() && index > 0 {
            index + 1 - self.first
        } else {
            index
        };
        DOCK_INSET + index as f32 * self.stride() + self.slot / 2. - self.pill_width() / 2.
    }

    pub(crate) fn shelf_offset(self, shelf_index: usize) -> f32 {
        if shelf_index == MAX_SHELF_ICONS {
            return self.pill_width() / 2. - DOCK_INSET - self.count_width() / 2.;
        }
        self.app_offset(self.apps + 1 + shelf_index) + SHELF_INSET + self.gap
    }
}

pub(crate) fn dock_layer_width(apps: usize, minimized: usize, display_width: Option<f32>) -> f32 {
    DockFit::new(apps, minimized, display_width).layer_width(display_width)
}
