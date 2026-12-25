// SPDX-License-Identifier: MIT

use super::{
    AppearancePage, Hint, Tools, picture_name,
    strip::{FRAME, GAP},
};
use crate::{
    layout::{self, Layout},
    pages::appearance::{WallpaperSection, open_wallpapers, tools::content_width},
};
use crowbar_actions::appearance::thumbnails::ThumbnailSize;
use crowbar_theme::typography::TextSize;
use crowbar_ui::desktop_scene_over;
use gpui::{Div, FontWeight, Role, Stateful, Window, div, prelude::*, px, rgb};

const LABEL: f32 = 26.;
const LABEL_GAP: f32 = 4.;
const COLUMN_GAP: f32 = 24.;
const CUSTOMIZE: f32 = 100.;
const TITLE_LINES: usize = 2;
const PITCH: f32 = 2. * FRAME + GAP;
const SMALLEST_PREVIEW: f32 = 224.;
const LARGEST_PREVIEW: f32 = 480.;
const LARGEST_BESIDE: f32 = 340.;
const LEAST_TILE: f32 = 96.;
const NAME: f32 = 50.;
const NAME_GAP: f32 = 10.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Columns,
    Beside,
    Stacked,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Header {
    shape: Shape,
    pub(super) preview: f32,
    identity: f32,
    pub(super) tile: f32,
    pub(super) room: usize,
}

fn wide(height: f32) -> f32 {
    height * 16. / 9.
}

fn high(width: f32) -> f32 {
    width * 9. / 16.
}

impl Header {
    pub(super) fn fit(window: &Window, text: TextSize) -> Self {
        Self::measure(content_width(window, text), Layout::height(window), text)
    }

    fn measure(width: f32, height: f32, text: TextSize) -> Self {
        let heading = text.grow(LABEL) + LABEL_GAP + FRAME;
        let across = |strip: f32, count: usize| ((strip + PITCH) / count as f32 - PITCH).floor();
        if width >= text.grow(720.) + 300. {
            let identity = text.grow((width * 0.165).clamp(232., 360.));
            let rest = width - identity - 2. * COLUMN_GAP;
            let level = |count: usize| {
                let count = count as f32;
                ((rest + PITCH) / count - PITCH + wide(heading)) / (1. + 1. / count)
            };
            let count = (3..).find(|&count| level(count) <= LARGEST_PREVIEW).unwrap_or(3);
            let preview = level(count).max(SMALLEST_PREVIEW);
            return Self {
                shape: Shape::Columns,
                preview,
                identity,
                tile: across(rest - preview, count),
                room: count,
            };
        }
        let beside = |shape, preview: f32, strip: f32, room: usize| Self {
            shape,
            preview,
            identity: width - preview - if shape == Shape::Beside { COLUMN_GAP } else { 16. },
            tile: across(strip, room),
            room,
        };
        if width < text.grow(520.) {
            let preview = (width * 0.4).min(wide(height - 80.)).clamp(56., 200.);
            let least = if width < 280. { 64. } else { 88. };
            let room = ((width + PITCH) / (least + PITCH)) as usize;
            return beside(Shape::Stacked, preview, width, room.max(1));
        }
        let above = wide(text.grow(NAME) + NAME_GAP + heading);
        let level = |count: usize| {
            let count = count as f32;
            ((width - COLUMN_GAP + PITCH) / count - PITCH + above) / (1. + 1. / count)
        };
        let largest = (width * 0.4).min(text.grow(LARGEST_BESIDE));
        let fits = (3..6)
            .find(|&count| level(count) <= largest && across(width - level(count) - COLUMN_GAP, count) >= LEAST_TILE);
        if let Some(count) = fits {
            return beside(Shape::Beside, level(count), width - level(count) - COLUMN_GAP, count);
        }
        let preview = (width * 0.36).min(text.grow(LARGEST_BESIDE));
        let strip = width - preview - COLUMN_GAP;
        let room = ((strip + PITCH) / (80. + PITCH)) as usize;
        beside(Shape::Beside, preview, strip, room.clamp(1, 4))
    }

    fn title(&self, compact: bool) -> (f32, f32) {
        if compact {
            (15., 20.)
        } else if self.shape == Shape::Beside && self.identity < 420. {
            (18., 24.)
        } else {
            (23., 29.)
        }
    }
}

impl AppearancePage {
    fn note(&self, tools: &Tools<'_, '_>) -> Option<Div> {
        let p = tools.palette;
        let state = &self.state;
        let edited = state.edited_since_applied();
        let text = if edited {
            "Edited since you applied it."
        } else if state.entry_on_show().is_none() {
            "No longer in your library. It stays until you choose another."
        } else if !self.customizable() {
            "You deleted this theme. It stays until you choose another."
        } else {
            p.contrast.notice()?
        };
        let row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .gap_y_1()
            .child(
                tools
                    .status("theme-note", text, p.muted)
                    .line_height(p.interface.line(17.)),
            )
            .when(edited, |row| {
                row.child(
                    tools
                        .link(
                            "apply-edits",
                            &self.themes.apply_edits,
                            "Apply edits",
                            true,
                            |this, _, cx| {
                                this.pages.appearance.apply_edits(cx);
                            },
                        )
                        .map(|b| layout::small(p, b)),
                )
            });
        Some(row)
    }

    fn identity(&self, header: Header, compact: bool, tools: &Tools<'_, '_>) -> Div {
        let Tools { palette: p, .. } = *tools;
        let (size, line) = header.title(compact);
        let state = &self.state;
        let title = state.title();
        let tone = state
            .theme()
            .map_or_else(|| state.saved().appearance(), |theme| theme.appearance);
        let picture = picture_name(state);
        let detail = format!("{} · {picture}", tone.label());
        let favorite = state.theme().is_some_and(|theme| state.favorite(theme));
        let beside = if header.shape == Shape::Beside {
            f32::from(p.grow(CUSTOMIZE)) + 12.
        } else {
            0.
        };
        let room = header.identity - beside - if favorite { 24. } else { 0. };
        let clipped = tools.lines(&title, size, FontWeight::BOLD, room) > TITLE_LINES;
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(if compact { 1. } else { 3. }))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("theme-name")
                            .role(Role::Heading)
                            .aria_label(title.clone())
                            .min_w_0()
                            .line_clamp(TITLE_LINES)
                            .text_ellipsis()
                            .text_size(p.interface.px(size))
                            .line_height(p.interface.line(line))
                            .font_weight(FontWeight::BOLD)
                            .when(clipped, |name| {
                                let full = title.clone();
                                name.tooltip(move |_, cx| cx.new(|_| Hint(full.clone().into(), p)).into())
                            })
                            .child(title.clone()),
                    )
                    .when(favorite, |row| {
                        row.child(crowbar_ui::compact::favorite_star(p).h(p.interface.line(line)))
                    }),
            )
            .child(
                tools
                    .status("active-theme", detail.clone(), p.muted)
                    .aria_label(format!("Active theme: {title}"))
                    .aria_description(detail.clone())
                    .truncate()
                    .text_size(p.interface.px(if compact { 12. } else { 13. }))
                    .line_height(p.interface.line(18.)),
            )
            .children(self.note(tools).filter(|_| !compact))
    }

    fn strip_heading(&self, room: usize, tools: &Tools<'_, '_>) -> Div {
        let Tools { palette: p, .. } = *tools;
        let [generate, all] = &self.themes.links;
        let quiet = |link: Stateful<Div>| {
            layout::small(p, link)
                .bg(gpui::transparent_black())
                .text_color(rgb(p.muted))
        };
        let to_page = WallpaperSection::page().is_some();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .min_h(p.grow(LABEL))
            .flex_none()
            .child(
                div()
                    .text_size(p.interface.px(13.))
                    .font_weight(p.interface.emphasis())
                    .child("Wallpapers"),
            )
            .when(!to_page, |row| {
                row.child(quiet(self.wallpaper.choose(self.state.editable(), tools)))
            })
            .when(to_page, |row| {
                row.child(quiet(tools.link(
                    "generate-wallpaper",
                    generate,
                    "Generate wallpaper",
                    true,
                    |this, window, cx| open_wallpapers(this, WallpaperSection::Generate, window, cx),
                )))
                .child(quiet(tools.link(
                    "all-wallpapers",
                    all,
                    "All wallpapers",
                    true,
                    |this, window, cx| open_wallpapers(this, WallpaperSection::All, window, cx),
                )))
            })
            .children(
                self.more_wallpapers(room, tools)
                    .map(|link| quiet(link).ml_auto().mr(px(-5.))),
            )
    }

    fn preview(&self, width: f32, tools: &Tools<'_, '_>) -> Stateful<Div> {
        let Tools { palette: p, window, .. } = *tools;
        let state = &self.state;
        let size = ThumbnailSize::for_width((width * window.scale_factor()) as u32);
        let pictures = &self.themes.pictures;
        let own = state.picture_file().and_then(|file| pictures.image(file, size));
        let image = own.or_else(|| {
            let entry = state.entry_on_show()?;
            pictures.image(entry.picture(state.selected_background()?)?, size)
        });
        let style = p.surface_style(state.preferences().visuals);
        desktop_scene_over(image, p, width, style)
            .id("desktop-preview")
            .role(Role::Image)
            .aria_label(format!("Desktop preview: {} · {}", state.title(), picture_name(state)))
    }

    fn opening(&self, tools: &Tools<'_, '_>) -> Stateful<Div> {
        let header = Header::fit(tools.window, tools.palette.text_size());
        div()
            .id("appearance-opening")
            .role(Role::Status)
            .aria_label("Loading appearance")
            .w(px(header.preview))
            .h(px(high(header.preview)))
            .rounded(px(8.))
            .bg(gpui::rgba((tools.palette.text << 8) | 0x0c))
    }

    pub(super) fn header(&self, tools: &Tools<'_, '_>) -> Div {
        if self.state.latest().is_none() {
            return div().child(self.opening(tools));
        }
        let header = Header::fit(tools.window, tools.palette.text_size());
        let level = px(high(header.preview));
        let customize = self.themes.studio.button(self.customizable(), tools);
        let strip = div()
            .min_w_0()
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(LABEL_GAP))
            .child(self.strip_heading(header.room, tools))
            .child(self.wallpapers(header.tile, header.room, tools));
        let preview = self.preview(header.preview, tools);
        match header.shape {
            Shape::Columns => div()
                .flex()
                .items_start()
                .gap(px(COLUMN_GAP))
                .child(preview.flex_none())
                .child(
                    self.identity(header, false, tools)
                        .flex_none()
                        .w(px(header.identity))
                        .min_h(level)
                        .child(div().flex_1().min_h(px(8.)))
                        .child(div().flex().child(customize)),
                )
                .child(strip.flex_1().min_h(level)),
            Shape::Beside => div()
                .flex()
                .items_start()
                .gap(px(COLUMN_GAP))
                .child(preview.flex_none())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h(level)
                        .flex()
                        .flex_col()
                        .justify_between()
                        .gap(px(NAME_GAP))
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .justify_between()
                                .gap_3()
                                .child(self.identity(header, false, tools).flex_1())
                                .child(customize),
                        )
                        .child(strip),
                ),
            Shape::Stacked => {
                let compact = tools.width() < 420.;
                div()
                    .flex()
                    .flex_col()
                    .gap(px(if compact { 6. } else { 12. }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(if compact { 10. } else { 16. }))
                            .child(preview)
                            .child(
                                self.identity(header, compact, tools)
                                    .flex_1()
                                    .child(div().mt(px(4.)).flex().child(customize)),
                            ),
                    )
                    .children(self.note(tools).filter(|_| compact))
                    .child(strip)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn the_header_fills_the_width_and_its_pictures_end_level(
            width in 150_f32..5200.,
            height in 90_f32..3000.,
            text in proptest::sample::select(TextSize::STOPS.to_vec()),
        ) {
            let header = Header::measure(width, height, text);
            let beside = match header.shape {
                Shape::Columns => header.preview + header.identity + 2. * COLUMN_GAP,
                Shape::Beside => header.preview + COLUMN_GAP,
                Shape::Stacked => 0.,
            };
            let strip = header.room as f32 * (header.tile + PITCH) - PITCH;
            let spare = width - beside - strip;
            prop_assert!((-0.5..header.room as f32 + 0.5).contains(&spare), "{header:?} uses {} of {width}", beside + strip);
            prop_assert!(header.preview <= width * 0.6);
            prop_assert!(header.tile >= 56., "{header:?}");
            if header.shape == Shape::Columns {
                let end = text.grow(LABEL) + LABEL_GAP + FRAME + high(header.tile);
                let spare = high(header.preview) - end;
                prop_assert!((-0.5..20.).contains(&spare), "{header:?} ends {spare} above");
                prop_assert!(header.preview > SMALLEST_PREVIEW || spare > -0.5);
            }
        }
    }
}
