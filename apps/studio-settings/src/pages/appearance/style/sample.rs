// SPDX-License-Identifier: MIT
//! A piece of the desktop at its real size, so a border, a corner or a text size looks here as it
//! will look there.

use super::packs::AppIcon;
use crate::{pages::appearance::AppearanceState, theme::Palette};
use crowbar_actions::packs::font_title;
use crowbar_theme::{
    accessibility::ContrastMode,
    mix,
    style::{StyleField, SurfaceStyle},
};
use crowbar_ui::{CursorShape, Icon};
use gpui::{BoxShadow, Div, ObjectFit, RenderImage, Role, Stateful, div, img, prelude::*, px, relative, rgb, rgba};
use std::sync::Arc;

pub(super) struct Sample<'a> {
    pub(super) state: &'a AppearanceState,
    pub(super) wallpaper: Option<Arc<RenderImage>>,
    pub(super) apps: &'a [AppIcon],
    pub(super) p: Palette,
    pub(super) size: (f32, f32),
}

const TITLEBAR: f32 = 28.;
const MARGIN: f32 = 12.;
const DOCK_EDGE: f32 = 6.;
const WIDE: f32 = 1.6;
const HEADING: f32 = 22.;
const MOST_ROWS: usize = 7;
const MOST_LINES: usize = 7;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Frame {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Metrics {
    bar: f32,
    border: f32,
    gap: f32,
    pad: f32,
    row: f32,
    heading: f32,
    line: f32,
    slot: f32,
    dock: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Plan {
    files: Option<(Frame, usize)>,
    code: Option<(Frame, usize)>,
    dock: Frame,
    slots: usize,
}

impl Metrics {
    fn new(p: Palette, style: SurfaceStyle, strip: bool) -> Self {
        let gap = f32::from(style.gap);
        let border = f32::from(style.frame_border);
        Self {
            bar: p.grow(style.bar_height.into()).into(),
            border,
            gap,
            pad: 4. + if strip { 0. } else { gap },
            row: f32::from(p.interface.line(18.)) + 2. * (1. + gap),
            heading: if strip {
                0.
            } else {
                f32::from(p.interface.line(HEADING)) + gap
            },
            line: p.mono.line(14. + gap * 1.5).into(),
            slot: style.dock_slot().into(),
            dock: f32::from(style.dock_row()) + 8. + 2. * border,
        }
    }

    fn chrome(self) -> f32 {
        TITLEBAR + self.border + 2. * self.pad
    }

    fn files(self, rows: usize) -> f32 {
        self.chrome() + self.heading + rows as f32 * self.row
    }

    fn code(self, lines: usize) -> f32 {
        self.chrome() + lines as f32 * self.line
    }

    fn dock_width(self, slots: usize) -> f32 {
        slots as f32 * (self.slot + self.gap) - self.gap + 12. + 2. * self.border
    }

    fn slots(self, room: f32, most: usize) -> usize {
        (2..=most)
            .rev()
            .find(|slots| self.dock_width(*slots) <= room)
            .unwrap_or(2)
    }

    fn docked(self, left: f32, width: f32, height: f32, most: usize) -> (Frame, usize) {
        let slots = self.slots(width, most);
        let wide = self.dock_width(slots);
        let frame = Frame {
            left: left + (width - wide) / 2.,
            top: height - DOCK_EDGE - self.dock,
            width: wide,
            height: self.dock,
        };
        (frame, slots)
    }

    fn most(room: f32, most: usize, height: impl Fn(usize) -> f32) -> usize {
        (1..=most).rev().find(|count| height(*count) <= room).unwrap_or(0)
    }

    fn plan(self, width: f32, height: f32) -> Plan {
        if width > height * WIDE {
            self.beside(width, height)
        } else {
            self.stacked(width, height)
        }
    }

    fn beside(self, width: f32, height: f32) -> Plan {
        let top = self.bar + 10.;
        let both = width >= 420.;
        let left = if both { (width * 0.5).floor() } else { MARGIN };
        let span = width - left - MARGIN;
        let (dock, slots) = self.docked(left, span, height, 4);
        let lines = Self::most(dock.top - 8. - top, MOST_LINES, |lines| self.code(lines));
        let rows = Self::most(height - 10. - top, MOST_ROWS, |rows| self.files(rows));
        let frame = |left, width, height| Frame {
            left,
            top,
            width,
            height,
        };
        Plan {
            files: (both && rows > 0).then(|| (frame(MARGIN, left - 2. * MARGIN, self.files(rows)), rows)),
            code: (lines > 0).then(|| (frame(left, span, self.code(lines)), lines)),
            dock,
            slots,
        }
    }

    fn stacked(self, width: f32, height: f32) -> Plan {
        let (dock, slots) = self.docked(MARGIN, width - 2. * MARGIN, height, 7);
        let (top, bottom) = (self.bar + 14., dock.top - 14.);
        let room = bottom - top;
        let wide = (width * 0.82).min(480.).floor();
        let edge = (width * 0.06).floor();
        let (mut rows, mut lines) = (2, 2);
        let used = |rows, lines| self.files(rows) + self.code(lines) + 16.;
        if used(rows, lines) > room {
            let top = self.bar + 8.;
            let lines = Self::most(dock.top - 8. - top, MOST_LINES, |lines| self.code(lines));
            let code = Frame {
                left: ((width - wide) / 2.).floor(),
                top,
                width: wide,
                height: self.code(lines),
            };
            return Plan {
                files: None,
                code: (lines > 0).then_some((code, lines)),
                dock,
                slots,
            };
        }
        for _ in 0..MOST_ROWS {
            if lines < MOST_LINES && used(rows, lines + 1) <= room {
                lines += 1;
            }
            if rows < MOST_ROWS && used(rows + 1, lines) <= room {
                rows += 1;
            }
        }
        let spare = ((room - used(rows, lines)) * 0.2).floor();
        let files = Frame {
            left: edge,
            top: top + spare,
            width: wide,
            height: self.files(rows),
        };
        let code = Frame {
            left: width - wide - edge,
            top: bottom - spare - self.code(lines),
            width: wide,
            height: self.code(lines),
        };
        Plan {
            files: Some((files, rows)),
            code: Some((code, lines)),
            dock,
            slots,
        }
    }
}

impl Sample<'_> {
    pub(super) fn render(&self) -> Stateful<Div> {
        let preferences = self.state.preferences();
        let (p, (width, height)) = (self.p, self.size);
        let style = p.surface_style(preferences.visuals);
        let metrics = Metrics::new(p, style, width > height * WIDE);
        let plan = metrics.plan(width, height);
        let across = if metrics.heading > 0. { 0.52 } else { 0.7 };
        let under = plan.files.or(plan.code).map_or(Frame::default(), |(frame, _)| frame);
        let summary = format!(
            "{} style, {} density. Text at {}. {} and {}.",
            StyleField::Style.value(preferences.visuals),
            StyleField::Density.value(preferences.visuals),
            preferences.text_size,
            font_title(p.interface.family),
            font_title(p.mono.family),
        );
        div()
            .id("style-sample")
            .debug_selector(|| "Desktop sample".into())
            .role(Role::Image)
            .aria_label("How the desktop looks with these choices")
            .aria_description(summary)
            .relative()
            .w(px(width))
            .h(px(height))
            .flex_none()
            .overflow_hidden()
            .rounded(px(10.))
            .bg(rgb(p.canvas))
            .font(p.interface.font())
            .text_color(rgb(p.text))
            .when_some(self.wallpaper.clone(), |d, picture| {
                d.child(
                    img(picture)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .rounded(px(10.))
                        .object_fit(ObjectFit::Cover),
                )
            })
            .when_some(plan.files, |d, (frame, rows)| {
                let content = self.files(metrics, frame, rows);
                d.child(self.window(style, frame, false, Icon::Folder, "Documents", content))
            })
            .when_some(plan.code, |d, (frame, lines)| {
                let content = self.code(metrics, lines);
                d.child(self.window(style, frame, true, Icon::Pencil, "total.rs", content))
            })
            .child(self.bar(style, metrics.bar))
            .child(self.dock(style, plan))
            .child(
                img(CursorShape::Arrow.image(preferences.cursor.family))
                    .absolute()
                    .left(px(under.left + under.width * across))
                    .top(px(under.top + TITLEBAR + (under.height - TITLEBAR) * 0.4))
                    .size(px(preferences.cursor.size.pixels().into())),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(mix(p.canvas, p.text, 0.2))),
            )
    }

    fn bar(&self, style: SurfaceStyle, height: f32) -> Div {
        let p = self.p;
        let place = |number: &'static str, current: bool| {
            div()
                .w(p.grow(18.))
                .h(p.grow(16.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .when(current, |d| d.bg(rgb(p.accent)).text_color(rgb(p.on_accent)))
                .child(number)
        };
        let end = |at: Div| at.flex_1().flex().items_center().gap(px(f32::from(style.gap)));
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(height))
            .px(px(6. + f32::from(style.gap)))
            .flex()
            .items_center()
            .bg(rgb(p.canvas))
            .when(style.frame_border > 0, |d| {
                d.border_b(px(style.frame_border.into()))
                    .border_color(rgb(mix(p.canvas, p.text, 0.16)))
            })
            .text_size(p.interface.px(11.5))
            .child(
                end(div())
                    .child(place("1", true))
                    .child(place("2", false))
                    .child(place("3", false)),
            )
            .child(div().font_weight(p.interface.emphasis()).child("3:05 PM"))
            .child(
                end(div())
                    .justify_end()
                    .children([Icon::Wifi, Icon::Volume, Icon::Bluetooth].map(|icon| p.icon(icon, p.text, 14.))),
            )
    }

    fn dock(&self, style: SurfaceStyle, plan: Plan) -> Div {
        let p = self.p;
        let icon = f32::from(style.dock_icon);
        let slot = |at: usize| {
            div()
                .debug_selector(move || format!("Sample dock {at}"))
                .w(px(style.dock_slot().into()))
                .h(px(style.dock_row().into()))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.))
        };
        let own = [Icon::Apps, Icon::Folder, Icon::Pencil, Icon::Settings];
        let apps = self.apps.len().min(3).min(plan.slots.div_ceil(2));
        let own = &own[..own.len().min(plan.slots - apps)];
        div()
            .debug_selector(|| "Sample dock".into())
            .absolute()
            .left(px(plan.dock.left))
            .top(px(plan.dock.top))
            .flex()
            .items_center()
            .gap(px(style.gap.into()))
            .px(px(6.))
            .py(px(4.))
            .rounded(px(style.corners.into()))
            .bg(rgb(p.canvas))
            .border(px(style.frame_border.into()))
            .border_color(rgb(p.line))
            .when(style.shadow > 0, |d| d.shadow(shadow(style)))
            .children(own.iter().enumerate().map(|(at, symbol)| {
                slot(at)
                    .when(*symbol == Icon::Folder, |d| d.bg(rgb(p.surface)))
                    .child(p.icon(*symbol, p.text, icon))
            }))
            .children(
                self.apps
                    .iter()
                    .take(apps)
                    .enumerate()
                    .map(|(at, app)| slot(own.len() + at).child(app.draw(icon, p))),
            )
    }

    fn window(
        &self,
        style: SurfaceStyle,
        frame: Frame,
        focused: bool,
        icon: Icon,
        title: &'static str,
        content: Div,
    ) -> Div {
        let p = self.p;
        let border = f32::from(style.frame_border);
        let radius = px(style.corners.into());
        let controls = [Icon::Minus, Icon::Rectangle, Icon::Close].map(|icon| p.icon(icon, p.muted, 12.));
        div()
            .absolute()
            .left(px(frame.left))
            .top(px(frame.top))
            .w(px(frame.width))
            .h(px(frame.height))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded_t(radius)
            .bg(rgb(p.canvas))
            .border(px(border))
            .border_color(rgb(if focused { p.focus } else { p.line }))
            .when(style.shadow > 0, |d| d.shadow(shadow(style)))
            .child(
                div()
                    .h(px(TITLEBAR - border))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .rounded_t(radius)
                    .text_size(p.interface.px(12.))
                    .when(border == 0. && focused, |d| d.border_b_2().border_color(rgb(p.focus)))
                    .child(p.icon(icon, p.muted, 14.))
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(div().flex().gap(px(10.)).children(controls)),
            )
            .child(content.flex_1().min_h_0().overflow_hidden())
    }

    fn files(&self, m: Metrics, frame: Frame, rows: usize) -> Div {
        let p = self.p;
        let room = frame.width - 2. * (6. + m.gap + m.border) - 16. - 18. - 16.;
        let sizes = room >= f32::from(p.interface.px(172.));
        let entry = |icon: Icon, name: &'static str, size: &'static str, selected: bool| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(8.))
                .py(px(1. + m.gap))
                .rounded(px(6.))
                .when(selected, |d| d.bg(rgba(p.selection_bg())))
                .child(
                    p.icon(icon, if icon == Icon::Folder { p.icons.folder } else { p.muted }, 18.)
                        .flex_none(),
                )
                .child(div().flex_1().min_w_0().truncate().child(name))
                .when(sizes, |d| {
                    d.child(div().flex_none().text_color(rgb(p.muted)).child(size))
                })
        };
        let entries = [
            (Icon::Folder, "Photos", "214 items"),
            (Icon::Folder, "Recipes", "38 items"),
            (Icon::FileText, "Lease 2026.pdf", "1.2 MB"),
            (Icon::Image, "Garden plan.png", "840 KB"),
            (Icon::FileText, "Notes.txt", "4 KB"),
            (Icon::FileText, "Budget.csv", "12 KB"),
            (Icon::Image, "Harbor.jpg", "3.1 MB"),
        ];
        div()
            .flex()
            .flex_col()
            .bg(rgb(p.surface))
            .px(px(6. + m.gap))
            .py(px(m.pad))
            .text_size(p.interface.px(13.))
            .line_height(p.interface.line(18.))
            .when(m.heading > 0., |d| {
                d.child(
                    div()
                        .px(px(8.))
                        .pb(px(m.gap))
                        .text_size(p.interface.px(16.))
                        .line_height(p.interface.line(HEADING))
                        .font_weight(p.interface.emphasis())
                        .child("Documents"),
                )
            })
            .children(
                entries
                    .into_iter()
                    .take(rows)
                    .enumerate()
                    .map(|(at, (icon, name, size))| entry(icon, name, size, at == 0)),
            )
    }

    fn code(&self, m: Metrics, lines: usize) -> Div {
        let p = self.p;
        let inks = p.inks;
        let source: [&[(&'static str, u32)]; MOST_LINES] = [
            &[("// 0O 1lI |{}", inks.comment)],
            &[
                ("fn", inks.keyword),
                (" total(days: ", p.text),
                ("u32", inks.keyword),
                (") {", inks.punctuation),
            ],
            &[
                ("    let", inks.keyword),
                (" rate = ", p.text),
                ("42", inks.number),
                (";", inks.punctuation),
            ],
            &[("    print(days * rate);", p.text)],
            &[("}", inks.punctuation)],
            &[(" ", p.text)],
            &[
                ("log(", p.text),
                ("\"quiet surface\"", inks.string),
                (");", inks.punctuation),
            ],
        ];
        div()
            .flex()
            .flex_col()
            .px(px(8. + m.gap))
            .py(px(m.pad))
            .font(p.mono.font())
            .text_size(p.mono.px(13.))
            .line_height(px(m.line))
            .children(source.into_iter().take(lines).map(|parts| {
                div().flex().whitespace_nowrap().children(
                    parts
                        .iter()
                        .map(|(text, ink)| div().flex_none().text_color(rgb(*ink)).child(*text)),
                )
            }))
    }
}

fn shadow(style: SurfaceStyle) -> Vec<BoxShadow> {
    vec![BoxShadow::new(px(0.), px(2.), rgba(0x00000060).into()).blur_radius(px(style.shadow.into()))]
}

pub(super) fn corner(p: Palette, style: SurfaceStyle, height: f32) -> Div {
    const ZOOM: f32 = 1.75;
    let zoomed = |pixels: u8| px(f32::from(pixels) * ZOOM);
    let line = |width: f32, ink: u32| div().h(px(4.)).w(px(width)).rounded_full().bg(rgb(ink));
    div()
        .w_full()
        .h(px(height))
        .overflow_hidden()
        .rounded(px(6.))
        .bg(rgb(mix(p.surface, p.text, 0.1)))
        .pt(px(14.))
        .pl(px(16.))
        .child(
            div()
                .w(relative(1.2))
                .h(px(height + 20.))
                .rounded_tl(zoomed(style.corners))
                .bg(rgb(p.canvas))
                .border(zoomed(style.frame_border))
                .border_color(rgb(p.muted))
                .when(style.shadow > 0, |d| {
                    d.shadow(vec![
                        BoxShadow::new(px(0.), px(2.), rgba(0x000000a0).into()).blur_radius(zoomed(style.shadow)),
                    ])
                })
                .pl(px(14.))
                .pt(px(11.))
                .flex()
                .flex_col()
                .gap(px(7.))
                .child(line(30., p.text))
                .child(line(46., p.muted))
                .child(line(22., p.accent)),
        )
}

pub(super) fn high_contrast(p: Palette) -> bool {
    p.contrast == ContrastMode::High
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_theme::{
        style::{Border, Density, Size, Style, StyleSettings},
        typography::TextSize,
    };

    fn metrics(style: Style, density: Density, bar_and_dock: Size, text: TextSize, strip: bool) -> Metrics {
        let p = Palette::default().with_text_size(text);
        let settings = StyleSettings {
            style,
            density,
            bar_and_dock,
            frame_border: Border::Inherit,
            ..Default::default()
        };
        Metrics::new(p, p.surface_style(settings), strip)
    }

    #[test]
    fn nothing_in_the_sample_is_cut_or_nearly_touches() {
        let sizes = [Size::Inherit, Size::Small, Size::Large];
        let densities = [Density::Compact, Density::Comfortable, Density::Spacious];
        let styles = [Style::Crowbar, Style::Sharp, Style::Soft, Style::Minimal];
        for text in TextSize::STOPS {
            let least = super::super::strip_height(Palette::default().with_text_size(text));
            for across in (264..=900).step_by(12) {
                let width = across as f32;
                for step in 0..12 {
                    let height = least + step as f32 * 48.;
                    let strip = width > height * WIDE;
                    for ((style, density), size) in styles
                        .iter()
                        .zip(densities.iter().cycle())
                        .flat_map(|pair| sizes.map(|size| (pair, size)))
                    {
                        check(metrics(*style, *density, size, text, strip), width, height);
                    }
                }
            }
        }
    }

    impl Frame {
        fn right(self) -> f32 {
            self.left + self.width
        }

        fn bottom(self) -> f32 {
            self.top + self.height
        }
    }

    fn check(m: Metrics, width: f32, height: f32) {
        let plan = m.plan(width, height);
        let at = std::fmt::from_fn(|f| write!(f, "{width}×{height} {m:?} {plan:?}"));
        let within = |frame: Frame| frame.left >= MARGIN - 0.5 && frame.right() <= width - MARGIN + 0.5;
        assert!(
            plan.slots >= 3 && within(plan.dock) && plan.dock.bottom() <= height,
            "{at}"
        );
        let (code, _) = plan.code.unwrap_or_else(|| panic!("no monospace text: {at}"));
        assert!(
            within(code) && code.top >= m.bar + 8. && code.bottom() + 8. <= plan.dock.top + 0.5,
            "{at}"
        );
        if let Some((files, rows)) = plan.files {
            assert!(
                rows > 0 && within(files) && files.top >= m.bar + 8. && files.bottom() <= height - 8.,
                "{at}"
            );
            assert!(
                files.right() + 12. <= code.left + 0.5 || files.bottom() + 12. <= code.top + 0.5,
                "{at}"
            );
        }
    }
}
