// SPDX-License-Identifier: MIT
use crowbar_theme::{
    ThemeColors,
    review::{self, DARK_CONTENT, Frame, LIGHT_CONTENT, Overlay, Sample, Scene},
};
use crowbar_ui::{RADIUS_CARD, RADIUS_PREVIEW, TEXT_SECTION, TEXT_SUPPORTING, UiPalette};
use gpui::{prelude::*, *};

pub(super) struct Sheet {
    palettes: Vec<(String, ThemeColors)>,
    index: usize,
    scroll: ScrollHandle,
}

impl Sheet {
    pub(super) fn new(open: Option<ThemeColors>) -> Self {
        let mut palettes: Vec<_> = crowbar_theme::builtin_themes()
            .into_iter()
            .map(|theme| (theme.name, theme.colors))
            .collect();
        let index = if open.is_some() { palettes.len() } else { 0 };
        palettes.extend(open.map(|colors| ("This theme".into(), colors)));
        Self {
            palettes,
            index,
            scroll: ScrollHandle::new(),
        }
    }

    pub(super) fn title(&self) -> String {
        format!(
            "Review · {}  ({}/{})",
            self.palettes[self.index].0,
            self.index + 1,
            self.palettes.len()
        )
    }

    pub(super) fn step(&mut self, forward: bool) {
        let count = self.palettes.len();
        self.index = (self.index + if forward { 1 } else { count - 1 }) % count;
    }

    pub(super) fn key(&mut self, key: &str) -> bool {
        let page = self.scroll.bounds().size.height * 0.85;
        let y = self.scroll.offset().y;
        let bottom = -self.scroll.max_offset().y;
        match key {
            "left" => self.step(false),
            "right" => self.step(true),
            "home" => self.scroll.set_offset(Point::default()),
            "end" => self.scroll.scroll_to_bottom(),
            "pageup" => self.scroll.set_offset(point(px(0.), (y + page).min(px(0.)))),
            "pagedown" => self.scroll.set_offset(point(px(0.), (y - page).max(bottom))),
            _ => return false,
        }
        true
    }

    pub(super) fn content(&self, w: &Window, p: UiPalette) -> impl IntoElement {
        let c = &self.palettes[self.index].1;
        let checks = review::checks(c);
        let gaps = checks.iter().filter(|pair| !pair.passes()).collect::<Vec<_>>();
        let summary = format!(
            "Static scenes · {} of {} color pairs below target.",
            gaps.len(),
            checks.len()
        );
        let columns = columns_for(w.viewport_size().width);
        let grid = || div().grid().grid_cols(columns).gap(px(16.)).w_full();
        let heading = |title| {
            div()
                .text_size(p.interface.px(18.))
                .font_weight(p.interface.emphasis())
                .child(title)
        };
        div()
            .id("review-scroll")
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .p(px(16.))
                    .gap(px(16.))
                    .child(heading("Sample desktop"))
                    .child(div().id("review-contrast").role(Role::Status).aria_label(summary.clone()).child(summary))
                    .child("Left and Right change the palette. Page Down shows more. Escape returns to the editor.")
                    .child(grid().children(review::SCENES.iter().map(|s| scene(s, c, p, columns == 1 && w.viewport_size().width < px(340.)))))
                    .child(heading("Notification fallbacks"))
                    .child("The same notification over light and dark content, paused halfway through a transition or shown immediately.")
                    .child(grid().children(review::overlays(c).map(|o| overlay(o, p))))
                    .child(heading("Automated contrast checks"))
                    .child(format!("{} of {} color pairs below target. Check layout, focus and legibility by eye.", gaps.len(), checks.len()))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .font(p.mono.font())
                            .text_size(p.mono.px(TEXT_SUPPORTING))
                            .children(gaps.into_iter().map(|pair| div().child(pair.to_string()))),
                    ),
            )
    }
}

fn columns_for(width: Pixels) -> u16 {
    ((f32::from(width) / 380.) as u16).clamp(1, 6)
}

fn scene(scene: &Scene, c: &ThemeColors, p: UiPalette, narrow: bool) -> Div {
    let (state, title, edge, ground) = match scene.frame {
        Frame::Active => ("Active", c.text, c.focus, c.canvas),
        Frame::Inactive => ("Inactive", c.muted, c.line, c.canvas),
        Frame::Shell => ("Shell", c.text, c.line, c.surface_elevated),
    };
    div()
        .min_w_0()
        .overflow_hidden()
        .rounded(px(RADIUS_CARD))
        .border_1()
        .border_color(rgb(edge))
        .text_color(rgb(c.text))
        .bg(rgb(ground))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(4.))
                .px(px(12.))
                .py(px(8.))
                .when(narrow, |d| d.py(px(4.)))
                .rounded_t(px(RADIUS_CARD - 1.))
                .bg(rgb(c.surface))
                .text_color(rgb(title))
                .text_size(p.interface.px(TEXT_SECTION))
                .font_weight(p.interface.emphasis())
                .child(div().min_w_0().child(scene.title))
                .child(
                    div()
                        .text_size(p.interface.px(TEXT_SUPPORTING))
                        .text_color(rgb(c.muted))
                        .child(state),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .p(px(12.))
                .gap(px(8.))
                .children(scene.rows.iter().map(|row| sample(*row, c, ground, p, narrow))),
        )
}

fn sample(row: Sample, c: &ThemeColors, ground: u32, p: UiPalette, narrow: bool) -> Div {
    let inset = || div().min_w_0().px(px(8.)).py(px(4.)).rounded(px(RADIUS_PREVIEW));
    let note = |text: &'static str| {
        div()
            .text_size(p.interface.px(TEXT_SUPPORTING))
            .text_color(rgb(c.muted))
            .child(text)
    };
    let labeled = |label: &'static str, state| {
        inset()
            .flex()
            .items_center()
            .gap(px(8.))
            .when(narrow, |d| d.flex_col().items_start().gap(px(4.)))
            .child(div().min_w_0().when(!narrow, Styled::flex_1).child(label))
            .child(note(state).flex_shrink_0())
    };
    match row {
        Sample::Text(text) => div().child(text),
        Sample::Muted(text) => note(text),
        Sample::Hover(text) => labeled(text, "Hover").bg(rgb(c.surface)),
        Sample::Disabled(text) => labeled(text, "Disabled").text_color(rgb(c.muted)).bg(rgb(c.surface)),
        Sample::Button(text) => inset()
            .bg(rgb(c.surface))
            .border_2()
            .border_color(rgb(c.line))
            .child(text),
        Sample::Primary(text) => div().flex().flex_wrap().gap(px(4.)).children(
            [
                (c.accent, text),
                (c.inks().hover, "Hover"),
                (c.inks().pressed, "Pressed"),
            ]
            .map(|(fill, label)| inset().bg(rgb(fill)).text_color(rgb(c.on_accent)).child(label)),
        ),
        Sample::Selected(text) => labeled(text, "Selected")
            .bg(rgb(review::selection(c, ground)))
            .border_1()
            .border_color(rgb(c.focus)),
        Sample::Focused(text) => labeled(text, "Keyboard focus")
            .border_2()
            .border_dashed()
            .border_color(rgb(c.focus)),
        Sample::Status(status, text) => div()
            .font_weight(p.interface.emphasis())
            .text_color(rgb(status.ink(c).1))
            .child(text),
        Sample::Code(tokens) | Sample::ActiveCode(tokens) => {
            let mut code = String::new();
            let mut highlights = Vec::new();
            for (syntax, text) in tokens {
                let start = code.len();
                code.push_str(text);
                highlights.push((
                    start..code.len(),
                    HighlightStyle {
                        color: Some(rgb(syntax.ink(c).1).into()),
                        ..Default::default()
                    },
                ));
            }
            div()
                .font(p.mono.font())
                .text_size(p.mono.px(13.))
                .when(matches!(row, Sample::ActiveCode(_)), |d| d.bg(rgb(c.surface)))
                .child(StyledText::new(code).with_highlights(highlights))
        }
        Sample::Terminal(text) => div().font(p.mono.font()).text_size(p.mono.px(13.)).child(text),
        Sample::TerminalSelection(text) => div()
            .font(p.mono.font())
            .text_size(p.mono.px(13.))
            .bg(rgb(c.line))
            .text_color(rgb(c.terminal_selection_text()))
            .child(text),
        Sample::Ansi => div()
            .grid()
            .grid_cols(if narrow { 4 } else { 8 })
            .gap(px(4.))
            .font(p.mono.font())
            .text_size(p.mono.px(TEXT_SUPPORTING))
            .children(review::ansi(c).into_iter().enumerate().map(|(i, pair)| {
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(div().w_full().h(px(8.)).bg(rgb(pair.foreground)))
                    .child(div().text_color(rgb(pair.foreground)).child("Aa"))
                    .child(format!("{i:02}"))
            })),
        Sample::LightPage(text) => inset()
            .p(px(16.))
            .bg(rgb(LIGHT_CONTENT))
            .text_color(rgb(DARK_CONTENT))
            .child(text),
        Sample::DarkPage(text) => inset()
            .p(px(16.))
            .bg(rgb(DARK_CONTENT))
            .text_color(rgb(LIGHT_CONTENT))
            .child(text),
        Sample::Meter(text, percent) => div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(format!("{text}  ·  {percent}%"))
            .child(
                div()
                    .h(px(5.))
                    .bg(rgb(c.line))
                    .child(div().h_full().w(relative(f32::from(percent) / 100.)).bg(rgb(c.focus))),
            ),
    }
}

fn overlay(sample: Overlay, p: UiPalette) -> Div {
    let motion = if sample.instant { "instant" } else { "midpoint" };
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(div().font_weight(p.interface.emphasis()).child(sample.name))
        .child(motion)
        .children(
            [(LIGHT_CONTENT, sample.on_light), (DARK_CONTENT, sample.on_dark)].map(|(behind, pair)| {
                div().p(px(8.)).bg(rgb(behind)).child(
                    div()
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(RADIUS_PREVIEW))
                        .border_1()
                        .border_color(rgb(pair.foreground))
                        .bg(rgb(pair.background))
                        .text_color(rgb(pair.foreground))
                        .child(review::NOTIFICATION),
                )
            }),
        )
}

#[cfg(test)]
mod tests {
    use super::{Sheet, ThemeColors, columns_for, px, review};
    use crowbar_theme::builtin_themes;
    use crowbar_ui::UiPalette;

    #[test]
    fn capture_layouts_use_the_logical_client_width() {
        for (width, scale, columns) in [(820., 1., 2), (2000., 2., 2), (2560., 1., 6)] {
            assert_eq!(columns_for(px(width / scale)), columns);
        }
    }

    #[test]
    fn keyboard_review_visits_the_report_palettes_in_order_and_wraps_both_ways() {
        let colors = |sheet: &Sheet| sheet.palettes[sheet.index].1.clone();
        let mut sheet = Sheet::new(None);
        let first = sheet.title();
        let themes = builtin_themes();
        for theme in &themes {
            assert!(sheet.title().contains(&theme.name));
            assert_eq!(colors(&sheet), theme.colors);
            assert!(sheet.key("right"));
        }
        assert_eq!(sheet.title(), first);
        assert!(sheet.key("left"));
        let last: &ThemeColors = &themes.last().unwrap().colors;
        assert_eq!(colors(&sheet), *last);
        for key in ["home", "end", "pageup", "pagedown"] {
            assert!(sheet.key(key));
            assert_eq!(colors(&sheet), *last);
        }
        assert!(!sheet.key("enter"));
    }

    #[test]
    fn review_keeps_the_open_themes_palette_after_browsing() {
        let mut open = crowbar_theme::builtin::nord().colors;
        open.accent = 0x398158;
        let mut sheet = Sheet::new(Some(open.clone()));
        assert!(sheet.title().contains("This theme"));
        sheet.step(true);
        assert_eq!(sheet.index, 0);
        sheet.step(false);
        assert_eq!(sheet.palettes[sheet.index].1, open);
    }

    #[test]
    fn measured_selection_matches_the_native_translucent_fill() {
        for theme in builtin_themes() {
            let c = theme.colors;
            let rgba = UiPalette::from_colors(&c, theme.appearance.is_dark()).selection_bg();
            for ground in [c.canvas, c.surface, c.surface_elevated] {
                let expected = crowbar_theme::mix(ground, rgba >> 8, f64::from(rgba & 0xff) / 255.);
                assert_eq!(review::selection(&c, ground), expected);
            }
        }
    }
}
