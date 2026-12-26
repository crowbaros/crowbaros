// SPDX-License-Identifier: MIT

use super::{Launcher, PAGE_SIZE, Page, enter_hint, inset};
use crate::{
    icons::{Icons, app_icon, picture},
    launcher::{Hit, LauncherItem},
    theme::Palette,
    ui::{LayerArea, scroll_thumb},
};
use crowbar_theme::typography::TextSize;
use crowbar_ui::compact::{choice_frame, shortcut};
use gpui::{prelude::*, *};

pub(in crate::launcher) const CRAMPED_BELOW: f32 = 200.;
pub(super) const COUNT_FROM: f32 = 286.;
const GAP: f32 = 4.;
const MAX_ROWS: usize = 5;
const NAME_LINE: f32 = 16.;
const PICTURE: f32 = 44.;
const SYMBOL: f32 = 24.;
const PADDING: f32 = 10.;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Tiles {
    pub(super) columns: usize,
    pub(super) rows: usize,
    width: f32,
    height: f32,
    beside: bool,
}

impl Tiles {
    pub(super) fn fit(area: LayerArea, inner: f32, fixed: f32, row: f32, text: TextSize) -> Self {
        let tall = PICTURE + 8. + 2. * (PADDING + text.grow(NAME_LINE));
        let beside = area.usable_height() - fixed < 2. * (tall + GAP);
        let (least, height, most) = if beside {
            (136., row, PAGE_SIZE)
        } else {
            (96., tall, MAX_ROWS)
        };
        let columns = ((inner + GAP) / (text.grow(least) + GAP)).floor().max(1.);
        Self {
            columns: columns as usize,
            rows: area.rows(fixed, height + GAP, most),
            width: ((inner - GAP * (columns - 1.)) / columns).floor(),
            height,
            beside,
        }
    }

    pub(super) fn stride(self) -> f32 {
        self.height + GAP
    }

    pub(super) fn shown_height(self) -> f32 {
        self.rows as f32 * self.stride()
    }

    fn icon(self, item: &LauncherItem, icons: &Icons, p: Palette) -> Div {
        let app = item.app();
        let pictured = app.is_some_and(|app| picture(app, icons, p.ui.icons.packed).is_some());
        let (frame, size) = match (self.beside, pictured) {
            (true, _) => (20., 20.),
            (false, true) => (PICTURE, PICTURE),
            (false, false) => (PICTURE, SYMBOL),
        };
        div()
            .size(px(frame))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .when(pictured, |d| d.debug_selector(|| format!("Picture of {}", item.title)))
            .when(!self.beside && !pictured, |d| d.rounded(px(11.)).bg(rgb(p.surface)))
            .child(match app {
                Some(app) => app_icon(app, icons, p.ui, p.text, size),
                None => p.icon(item.kind.icon(), p.text, size).into_any_element(),
            })
    }
}

impl Launcher {
    fn apps_shown(&self) -> usize {
        let is_app = |hit: &&Hit| self.items[hit.index].app().is_some();
        self.matches.iter().filter(is_app).count()
    }

    fn count_label(&self) -> String {
        match self.apps_shown() {
            1 => "1 app".into(),
            count => format!("{count} apps"),
        }
    }

    pub(super) fn app_count(&self, p: Palette) -> Stateful<Div> {
        let count = self.count_label();
        div()
            .id("application-count")
            .role(Role::Status)
            .aria_label(count.clone())
            .flex_none()
            .text_size(p.interface.px(12.))
            .text_color(rgb(p.muted))
            .child(count)
    }

    pub(super) fn arrow(&mut self, delta: i32, cx: &mut Context<Self>) {
        if self.can_choose(cx) && !self.matches.is_empty() {
            cx.stop_propagation();
            self.step_across(delta, cx);
        }
    }

    pub(super) fn tiles(
        &self,
        body: Stateful<Div>,
        tiles: Tiles,
        page: Page,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let total = self.matches.len().div_ceil(tiles.columns);
        let shown = tiles.shown_height() - GAP;
        let hidden = total.saturating_sub(tiles.rows) as f32 * tiles.stride();
        let thumb = scroll_thumb(shown, hidden, -(page.offset as f32) * tiles.stride());
        let first = page.offset * tiles.columns;
        let last = (first + tiles.rows * tiles.columns).min(self.matches.len());
        let mut lines = Vec::with_capacity(tiles.rows);
        for start in (first..last).step_by(tiles.columns) {
            let mut line = div().flex().gap(px(GAP));
            for i in start..(start + tiles.columns).min(last) {
                line = line.child(self.tile(i, tiles, page, p, cx));
            }
            lines.push(line);
        }
        body.role(Role::ListBox)
            .aria_label("Applications")
            .aria_description(self.count_label())
            .relative()
            .gap(px(GAP))
            .children(lines)
            .when_some(thumb, |d, (top, height)| {
                d.child(
                    div()
                        .debug_selector(|| "Applications scroll position".into())
                        .absolute()
                        .top(px(top))
                        .right(px(inset(page.layout.compact) / 2. - 2.))
                        .w(px(4.))
                        .h(px(height))
                        .rounded(px(2.))
                        .bg(rgb(crowbar_theme::mix(p.canvas, p.text, 0.45))),
                )
            })
    }

    fn tile(&self, i: usize, tiles: Tiles, page: Page, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let item = &self.items[self.matches[i].index];
        let m = self.model.read(cx);
        let details: Vec<_> = [item.subtitle.as_str(), "In Dock"]
            .into_iter()
            .take(1 + usize::from(m.dock.is_pinned(&item.id)))
            .filter(|text| !text.is_empty())
            .collect();
        let name = div()
            .debug_selector(|| "Application name".into())
            .min_w_0()
            .text_size(p.interface.px(12.))
            .line_height(p.interface.line(NAME_LINE))
            .font_weight(p.interface.emphasis())
            .text_ellipsis()
            .child(item.title.clone());
        let selected = self.highlights(i);
        let tile = div()
            .id(SharedString::from(format!("application-{}", item.id)))
            .role(Role::ListBoxOption)
            .aria_label(item.title.clone())
            .aria_selected(selected)
            .aria_disabled(!self.can_choose(cx))
            .when(!details.is_empty(), |d| d.aria_description(details.join(" · ")))
            .w(px(tiles.width))
            .h(px(tiles.height))
            .flex_none()
            .flex()
            .items_center()
            .overflow_hidden()
            .child(tiles.icon(item, &m.icons, p))
            .child(if tiles.beside {
                name.flex_1().whitespace_nowrap()
            } else {
                name.w_full().text_center().line_clamp(2)
            })
            .when(tiles.beside, |d| d.gap(px(6.)).px(px(6.)).rounded(px(8.)))
            .when(!tiles.beside, |d| {
                d.flex_col()
                    .gap(px(8.))
                    .pt(px(PADDING - 2.))
                    .px(px(2.))
                    .rounded(px(10.))
            });
        self.choosable(choice_frame(tile, p.ui, selected, false), i, page, cx)
    }

    pub(super) fn app_footer(&self, bar: Div, p: Palette, cx: &App) -> Div {
        let layout = self.layout;
        let Some(item) = self.selected_item() else { return bar };
        let exit = if self.query.is_empty() { "close" } else { "clear" };
        let about = if layout.holds(COUNT_FROM) {
            div()
                .id("selected-application")
                .flex()
                .gap(px(8.))
                .child(
                    div()
                        .min_w_0()
                        .text_ellipsis()
                        .text_color(rgb(p.text))
                        .child(item.title.clone()),
                )
                .when(layout.holds(530.) && !item.subtitle.is_empty(), |d| {
                    d.child(div().flex_1().min_w_0().text_ellipsis().child(item.subtitle.clone()))
                })
        } else {
            let place = match item.app() {
                Some(_) => format!("{} of {}", self.selected + 1, self.apps_shown()),
                None => item.title.clone(),
            };
            div()
                .id("application-place")
                .role(Role::Status)
                .aria_label(place.clone())
                .text_ellipsis()
                .child(place)
        };
        bar.child(about.flex_1().min_w_0()).child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(12.))
                .child(enter_hint(self.enter_label(cx), p))
                .when(layout.holds(355.), |d| d.child(shortcut("Tab", "actions", p.ui)))
                .when(layout.holds(440.), |d| d.child(shortcut("Esc", exit, p.ui))),
        )
    }
}
