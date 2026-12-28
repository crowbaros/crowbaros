// SPDX-License-Identifier: MIT

use super::{
    backing::Backing,
    geometry::{Along, Area, Geometry, Line},
};
use crate::{FONT_UI, Icon, SampleWallpaper, UiPalette};
use crowbar_theme::{accessibility::ContrastMode, icons::Treatment, lock_screen::ClockDim, style::SurfaceStyle};
use gpui::{AnyElement, BoxShadow, Div, FontWeight, SharedString, Svg, div, prelude::*, px, rgb, rgba};

/// The most characters of a password the field shows, each as a dot.
pub const MOST_DOTS: usize = 22;
const LEAST_BUTTON: f32 = 24.;

/// What the lock screen says apart from its controls.
#[derive(Clone, Debug, Default)]
pub struct Words {
    pub time: SharedString,
    pub date: SharedString,
    pub person: SharedString,
}

/// What the password field shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    /// How many characters were typed. The field shows [`MOST_DOTS`] at most.
    pub typed: usize,
    pub busy: bool,
    pub caps_lock: bool,
    pub failed: bool,
}

/// The line below the controls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    Hint(SharedString),
    Busy(SharedString),
    Error(SharedString),
}

impl Message {
    pub fn text(&self) -> &SharedString {
        match self {
            Self::Hint(text) | Self::Busy(text) | Self::Error(text) => text,
        }
    }
}

/// Everything needed to draw the lock screen of one display.
#[derive(Clone)]
pub struct Face {
    pub geometry: Geometry,
    pub palette: UiPalette,
    pub style: SurfaceStyle,
    pub clock_dim: ClockDim,
    pub backing: Backing,
    pub wallpaper: SampleWallpaper,
    /// The size it is drawn at. A preview of a display shrinks it.
    pub scale: f32,
    /// How far its corners are rounded where a preview stands on a page. A display has square ones.
    pub corner: f32,
}

fn at(area: Area) -> Div {
    div()
        .absolute()
        .left(px(area.x))
        .top(px(area.y))
        .w(px(area.width))
        .h(px(area.height))
}

impl Face {
    /// The lock screen of a display over `wallpaper`. This reads the pixels behind the clock and the
    /// date, so it belongs off the frame path.
    pub fn new(
        geometry: Geometry,
        palette: UiPalette,
        style: SurfaceStyle,
        wallpaper: SampleWallpaper,
        clock_dim: ClockDim,
    ) -> Self {
        Self {
            clock_dim,
            backing: Backing::behind(&geometry, &wallpaper, &palette, clock_dim),
            geometry,
            palette,
            style,
            wallpaper,
            scale: 1.,
            corner: 0.,
        }
    }

    /// The lock screen on the plain canvas color, which needs no reading.
    pub fn plain(geometry: Geometry, palette: UiPalette, style: SurfaceStyle, clock_dim: ClockDim) -> Self {
        Self {
            clock_dim,
            backing: Backing::plain(&palette, clock_dim),
            geometry,
            palette,
            style,
            wallpaper: SampleWallpaper::default(),
            scale: 1.,
            corner: 0.,
        }
    }

    fn drawn(&self) -> Geometry {
        self.geometry.scaled(self.scale)
    }

    fn edge(&self) -> f32 {
        let width = if self.palette.contrast == ContrastMode::High {
            2.
        } else {
            1.
        };
        width * self.scale
    }

    fn corner(&self, share: f32) -> f32 {
        f32::from(self.style.corners) * share * self.scale
    }

    fn icon(&self, glyph: Icon, ink: u32, size: f32) -> Svg {
        let mut palette = self.palette;
        palette.icons.treatment = Treatment::Outline;
        palette.icon(glyph, ink, size * self.scale)
    }

    fn line(&self, line: Line, text: SharedString) -> Div {
        at(line.area)
            .flex()
            .items_center()
            .map(|row| match self.geometry.along {
                Along::Start => row.justify_start(),
                Along::Middle => row.justify_center(),
                Along::End => row.justify_end(),
            })
            .text_size(px(line.size))
            .line_height(px(line.area.height))
            .text_color(rgb(self.backing.ink))
            .whitespace_nowrap()
            .child(text)
    }

    /// The whole display: the wallpaper, the clock, the date and the card around `controls`.
    pub fn around(&self, words: Words, controls: impl IntoIterator<Item = AnyElement>) -> Div {
        let card = self.card().child(self.person(words.person.clone())).children(controls);
        self.clock_only(words).child(card)
    }

    /// The wallpaper, clock and date in their usual places while the sign-in card is hidden.
    pub fn clock_only(&self, words: Words) -> Div {
        let geometry = self.drawn();
        let time = self
            .line(geometry.time, words.time)
            .debug_selector(|| "Lock time".into());
        let date = geometry
            .date
            .map(|line| self.line(line, words.date).debug_selector(|| "Lock date".into()));
        div()
            .relative()
            .w(px(geometry.display.0))
            .h(px(geometry.display.1))
            .overflow_hidden()
            .rounded(px(self.corner))
            .bg(rgb(self.palette.canvas))
            .font_family(FONT_UI)
            .child(self.wallpaper.clone().layer(geometry.display, self.corner))
            .children(self.backing.layer(self.scale))
            .child(time)
            .children(date)
    }

    fn card(&self) -> Div {
        let card = self.drawn().card;
        let border = f32::from(self.style.frame_border) * self.scale;
        at(card.area)
            .debug_selector(|| "Sign-in card".into())
            .flex()
            .flex_col()
            .px(px(card.padding - border))
            .pt(px(card.padding - border))
            .bg(rgb(self.palette.surface))
            .text_color(rgb(self.palette.text))
            .rounded(px(self.corner(1.5)))
            .border(px(border))
            .border_color(rgb(self.palette.line))
            .when(self.style.shadow > 0, |card| {
                let shadow = f32::from(self.style.shadow) * self.scale;
                card.shadow(vec![
                    BoxShadow::new(px(0.), px(shadow / 3.), rgba(0x00000048).into()).blur_radius(px(shadow)),
                ])
            })
    }

    fn person(&self, name: SharedString) -> Div {
        let card = self.drawn().card;
        let avatar = (card.avatar > 0.).then(|| {
            div()
                .debug_selector(|| "Sign-in avatar".into())
                .size(px(card.avatar))
                .flex_none()
                .rounded_full()
                .bg(rgb(self.palette.canvas))
                .border(px(self.edge()))
                .border_color(rgb(self.palette.line))
                .flex()
                .items_center()
                .justify_center()
                .child(self.icon(Icon::Person, self.palette.text, self.geometry.card.avatar * 0.5))
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .when(card.stacked, gpui::Styled::flex_col)
            .when(card.centered && !card.stacked, gpui::Styled::justify_center)
            .gap(px(card.name_gap * 0.75))
            .mb(px(card.name_gap))
            .children(avatar)
            .child(
                div()
                    .debug_selector(|| "Sign-in name".into())
                    .min_w_0()
                    .max_w_full()
                    .truncate()
                    .line_height(px(card.name_line))
                    .text_size(px(card.name_size))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
    }

    /// The frame of the password field. It holds the [`entry`](Self::entry), the
    /// [Caps Lock mark](Self::caps_mark) and the [button](Self::arrow).
    pub fn field(&self, entry: Entry) -> Div {
        let field = self.drawn().card.field;
        let border = match entry {
            Entry { failed: true, .. } => self.palette.danger,
            Entry { busy: true, .. } => self.palette.line,
            _ => self.palette.focus,
        };
        div()
            .debug_selector(|| "Password field".into())
            .w_full()
            .h(px(field))
            .flex_none()
            .pl(px(field * 0.3))
            .pr(px(self.inset()))
            .flex()
            .items_center()
            .rounded(px(self.corner(1.)))
            .bg(rgb(self.palette.canvas))
            .border(px(self.edge()))
            .border_color(rgb(border))
    }

    fn inset(&self) -> f32 {
        let widest = (self.drawn().card.field - LEAST_BUTTON * self.scale) / 2. - self.edge();
        widest.min(3. * self.scale)
    }

    fn arrow_size(&self) -> f32 {
        self.drawn().card.field - 2. * (self.inset() + self.edge())
    }

    fn mark_size(&self) -> f32 {
        self.drawn().card.field * 0.4
    }

    /// The dots, the caret and the hint inside the field.
    pub fn entry(&self, entry: Entry) -> Div {
        let geometry = self.drawn();
        let field = geometry.card.field;
        let taken = field * 0.3 + self.mark_size() + self.arrow_size() + self.inset() + 2. * self.edge();
        let room = geometry.card.inside() - taken - 8. * self.scale;
        let step = (room / MOST_DOTS as f32).min(13. * self.scale);
        let caret = || {
            div()
                .debug_selector(|| "Password caret".into())
                .w(px((2. * self.scale).max(1.)))
                .h(px(field * 0.4))
                .flex_none()
                .bg(rgb(self.palette.accent))
        };
        let row = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .flex()
            .items_center();
        if entry.typed > 0 {
            let dots = entry.typed.min(MOST_DOTS);
            let dot = |_| {
                div()
                    .size(px(step * 0.6))
                    .flex_none()
                    .rounded_full()
                    .bg(rgb(self.palette.text))
            };
            let dots = div()
                .flex()
                .flex_none()
                .justify_around()
                .w(px(dots as f32 * step))
                .children((0..dots).map(dot));
            return row
                .child(dots)
                .when(!entry.busy, |row| row.child(caret().ml(px(2. * self.scale))));
        }
        row.when(!entry.busy, |row| row.child(caret().mr(px(6. * self.scale))))
            .child(
                div()
                    .text_size(px((self.geometry.card.field * 0.3).clamp(12., 14.) * self.scale))
                    .text_color(rgb(self.palette.muted))
                    .whitespace_nowrap()
                    .child(if entry.busy { "Checking…" } else { "Password" }),
            )
    }

    /// The sign that Caps Lock is on. Its place is kept while it is off, so nothing moves.
    pub fn caps_mark(&self, on: bool) -> Div {
        let side = self.mark_size();
        div().size(px(side)).flex_none().when(on, |mark| {
            mark.debug_selector(|| "Caps Lock".into()).child(self.icon(
                Icon::CapsLock,
                self.palette.text,
                self.geometry.card.field * 0.4,
            ))
        })
    }

    /// The button at the end of the field.
    pub fn arrow(&self, ready: bool) -> Div {
        let ink = if ready {
            self.palette.on_accent
        } else {
            self.palette.muted
        };
        div()
            .debug_selector(|| "Unlock".into())
            .size(px(self.arrow_size()))
            .ml(px(self.inset()))
            .flex_none()
            .rounded(px(self.corner(0.6)))
            .flex()
            .items_center()
            .justify_center()
            .when(ready, |button| button.bg(rgb(self.palette.accent)))
            .child(self.icon(Icon::ArrowRight, ink, self.geometry.card.field * 0.4))
    }

    /// The button that stands in the field's place where no password is asked for.
    pub fn unlock(&self) -> Div {
        let field = self.drawn().card.field;
        let ink = self.palette.on_accent;
        div()
            .debug_selector(|| "Unlock".into())
            .w_full()
            .h(px(field))
            .flex_none()
            .px(px(field * 0.36))
            .flex()
            .items_center()
            .justify_between()
            .rounded(px(self.corner(1.)))
            .bg(rgb(self.palette.accent))
            .text_color(rgb(ink))
            .text_size(px(14. * self.scale))
            .font_weight(FontWeight::SEMIBOLD)
            .child("Unlock")
            .child(self.icon(Icon::ArrowRight, ink, self.geometry.card.field * 0.4))
    }

    /// The message below the controls. Its two lines are kept free, so nothing moves.
    pub fn message(&self, message: &Message) -> Div {
        let card = self.drawn().card;
        let (text, ink, dot) = match message {
            Message::Hint(text) => (text, self.palette.muted, None),
            Message::Busy(text) => (text, self.palette.muted, Some(self.palette.accent)),
            Message::Error(text) => (text, self.palette.danger, Some(self.palette.danger)),
        };
        let size = card.status_size * 0.5;
        div()
            .debug_selector(|| "Sign-in status".into())
            .w_full()
            .h(px(2. * card.status_line))
            .flex_none()
            .mt(px(card.status_gap))
            .flex()
            .items_start()
            .when(card.centered, gpui::Styled::justify_center)
            .gap(px(size))
            .children(dot.map(|fill| {
                div()
                    .size(px(size))
                    .mt(px((card.status_line - size) / 2.))
                    .flex_none()
                    .rounded_full()
                    .bg(rgb(fill))
            }))
            .child(
                div()
                    .min_w_0()
                    .line_clamp(2)
                    .text_size(px(card.status_size))
                    .line_height(px(card.status_line))
                    .text_color(rgb(ink))
                    .child(text.clone()),
            )
    }

    /// The lock screen as a picture of itself, with an empty password field and nothing to press.
    pub fn still(&self, words: Words) -> Div {
        let entry = Entry::default();
        self.around(
            words,
            [
                self.field(entry)
                    .child(self.entry(entry))
                    .child(self.caps_mark(false))
                    .child(self.arrow(false))
                    .into_any_element(),
                self.message(&Message::Hint(self.hint(true))).into_any_element(),
            ],
        )
    }

    /// What the message says while there is nothing else to tell.
    pub fn hint(&self, password: bool) -> SharedString {
        match (password, self.geometry.card.narrow()) {
            (true, true) => "Enter to sign in",
            (true, false) => "Press Enter to sign in",
            (false, true) => "Enter to unlock",
            (false, false) => "Press Enter to unlock",
        }
        .into()
    }
}

#[cfg(test)]
mod tests;
