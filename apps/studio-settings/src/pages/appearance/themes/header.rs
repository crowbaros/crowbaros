// SPDX-License-Identifier: MIT

use super::{
    AppearancePage, Tools, picture_name,
    strip::{FRAME, GAP},
};
use crate::{
    layout::{self, Layout},
    pages::appearance::{WallpaperSection, tools::content_width},
};
use crowbar_actions::appearance::thumbnails::ThumbnailSize;
use crowbar_theme::typography::TextSize;
use crowbar_ui::desktop_scene_over;
use gpui::{Div, FontWeight, Role, Stateful, Window, div, prelude::*, px, rgb};

const LABEL: f32 = 26.;
const COLUMN_GAP: f32 = 24.;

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

impl Header {
    pub(super) fn fit(window: &Window, text: TextSize, tiles: usize) -> Self {
        Self::measure(content_width(window, text), Layout::height(window), text, tiles)
    }

    fn measure(width: f32, height: f32, text: TextSize, tiles: usize) -> Self {
        let identity = text.grow(232.);
        let shape = if width >= text.grow(720.) + 300. {
            Shape::Columns
        } else if width >= text.grow(520.) {
            Shape::Beside
        } else {
            Shape::Stacked
        };
        let shown = tiles.clamp(3, 4) as f32;
        let across = |strip: f32, shown: f32| (strip + GAP) / shown - GAP - 2. * FRAME;
        let (preview, strip, tile) = match shape {
            Shape::Columns => {
                let preview = (width * 0.22).clamp(288., 440.);
                let strip = width - preview - identity - 2. * COLUMN_GAP;
                let tall = preview * 9. / 16. - text.grow(LABEL) - 8. - 2. * FRAME;
                (preview, strip, (tall * 16. / 9.).min(across(strip, shown)))
            }
            Shape::Beside => {
                let preview = (width * 0.36).clamp(180., 340.);
                let strip = width - preview - COLUMN_GAP;
                let tall = preview * 9. / 16. - text.grow(46. + LABEL) - 22. - 2. * FRAME;
                (
                    preview,
                    strip,
                    (tall * 16. / 9.).clamp(80., 150.).min(across(strip, shown)),
                )
            }
            Shape::Stacked => {
                let preview = (width * 0.4).min((height - 80.) * 16. / 9.).clamp(56., 200.);
                (
                    preview,
                    width,
                    across(width, if width < 280. { 2. } else { 3. }).min(140.),
                )
            }
        };
        let tile = tile.max(56.);
        Self {
            shape,
            preview,
            identity,
            tile,
            room: (((strip + 2. * FRAME + GAP) / (tile + 2. * FRAME + GAP)) as usize).max(1),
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

    fn identity(&self, compact: bool, tools: &Tools<'_, '_>) -> Div {
        let Tools { palette: p, .. } = *tools;
        let state = &self.state;
        let title = state.title();
        let tone = state
            .theme()
            .map_or_else(|| state.saved().appearance(), |theme| theme.appearance);
        let picture = picture_name(state);
        let detail = if state.pinned() {
            format!("{} · {picture}, kept across themes", tone.label())
        } else {
            format!("{} · {picture}", tone.label())
        };
        let favorite = state.theme().is_some_and(|theme| state.favorite(theme));
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(if compact { 1. } else { 3. }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(favorite, |row| row.child(crowbar_ui::compact::favorite_star(p)))
                    .child(
                        div()
                            .id("theme-name")
                            .role(Role::Heading)
                            .aria_label(title.clone())
                            .min_w_0()
                            .truncate()
                            .text_size(p.interface.px(if compact { 15. } else { 23. }))
                            .line_height(p.interface.line(if compact { 20. } else { 29. }))
                            .font_weight(FontWeight::BOLD)
                            .child(title.clone()),
                    ),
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

    fn strip_heading(&self, tools: &Tools<'_, '_>) -> Div {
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
                    |this, window, cx| this.open_wallpapers(WallpaperSection::Generate, window, cx),
                )))
                .child(quiet(tools.link(
                    "all-wallpapers",
                    all,
                    "All wallpapers",
                    true,
                    |this, window, cx| this.open_wallpapers(WallpaperSection::All, window, cx),
                )))
            })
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
        let header = Header::fit(tools.window, tools.palette.text_size(), 3);
        div()
            .id("appearance-opening")
            .role(Role::Status)
            .aria_label("Loading appearance")
            .w(px(header.preview))
            .h(px(header.preview * 9. / 16.))
            .rounded(px(8.))
            .bg(gpui::rgba((tools.palette.text << 8) | 0x0c))
    }

    pub(super) fn header(&self, tools: &Tools<'_, '_>) -> Div {
        if self.state.latest().is_none() {
            return div().child(self.opening(tools));
        }
        let tiles = super::strip::tiles(&self.state).len();
        let header = Header::fit(tools.window, tools.palette.text_size(), tiles);
        let customize = self.themes.studio.button(self.customizable(), tools);
        let strip = div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(self.strip_heading(tools))
            .child(self.wallpapers(header.tile, header.room, tools));
        let preview = self.preview(header.preview, tools);
        match header.shape {
            Shape::Columns => div()
                .flex()
                .gap(px(COLUMN_GAP))
                .child(preview)
                .child(
                    self.identity(false, tools)
                        .flex_none()
                        .w(px(header.identity))
                        .child(div().flex_1().min_h(px(8.)))
                        .child(div().flex().child(customize)),
                )
                .child(strip.flex_1()),
            Shape::Beside => div().flex().gap(px(COLUMN_GAP)).child(preview).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap_3()
                            .child(self.identity(false, tools).flex_1())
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
                                self.identity(compact, tools)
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
        fn the_strip_and_the_preview_fit_the_width(
            width in 150_f32..5200.,
            height in 90_f32..3000.,
            text in proptest::sample::select(TextSize::STOPS.to_vec()),
            tiles in 1_usize..17,
        ) {
            let header = Header::measure(width, height, text, tiles);
            let beside = match header.shape {
                Shape::Columns => header.preview + header.identity + 2. * COLUMN_GAP,
                Shape::Beside => header.preview + COLUMN_GAP,
                Shape::Stacked => 0.,
            };
            let strip = header.room as f32 * (header.tile + 2. * FRAME + GAP) - GAP - 2. * FRAME;
            prop_assert!(beside + strip <= width + 0.5, "{header:?} needs {} of {width}", beside + strip);
            prop_assert!(header.preview <= width * 0.6);
        }
    }
}
