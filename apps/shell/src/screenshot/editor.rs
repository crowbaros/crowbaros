// SPDX-License-Identifier: MIT
pub(super) use crowbar_markup::{COLORS, TOOLS, Tool, Viewport, color_for_key, times};
use crowbar_markup::{Canvas, Font, Point};
use crowbar_theme::typography::TextSize;
use crowbar_ui::TextInput;
use gpui::Entity;

pub(super) const FONT: Font = Font {
    family: crowbar_ui::FONT_UI,
    bytes: crowbar_ui::MANROPE_REGULAR_TTF,
};

pub(super) struct LabelInput {
    pub field: Entity<TextInput>,
    pub _changes: gpui::Subscription,
}

pub(super) type Editor = crowbar_markup::Editor<LabelInput>;

pub(super) fn canvas(window: Point, text: TextSize) -> Canvas {
    let layout = EditorLayout::new(window, text);
    Canvas {
        center: layout.center(window),
        area: layout.area(window),
    }
}

#[derive(Clone, Copy)]
pub(super) struct EditorLayout {
    pub single: bool,
    pub row: f32,
    pub icon: f32,
    pub inset: f32,
    pub padding: f32,
}

impl EditorLayout {
    pub(super) fn new(window: Point, text: TextSize) -> Self {
        let grow = |designed| text.grow(designed);
        if window.x < grow(360.) || window.y < grow(250.) {
            Self {
                single: true,
                row: grow(24.),
                icon: 24.,
                inset: 4.,
                padding: 3.,
            }
        } else if window.x < grow(760.) || window.y < grow(500.) {
            Self {
                single: false,
                row: grow(28.),
                icon: 28.,
                inset: 6.,
                padding: 4.,
            }
        } else {
            Self {
                single: false,
                row: grow(30.),
                icon: 30.,
                inset: 12.,
                padding: 5.,
            }
        }
    }

    pub(super) fn strip_height(self) -> f32 {
        self.inset + self.row + 2. * (self.padding + 1.)
    }

    fn center(self, window: Point) -> Point {
        let offset = if self.single { self.strip_height() } else { 0. };
        times(window - Point::from_xy(0., offset), 0.5)
    }

    fn area(self, window: Point) -> Point {
        let controls = self.strip_height() * if self.single { 1. } else { 2. };
        Point::from_xy((window.x - 32.).max(1.), (window.y - controls - 28.).max(1.))
    }
}
