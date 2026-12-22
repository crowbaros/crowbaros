// SPDX-License-Identifier: MIT

use super::Tools;
use super::catalog::{origin, picture_label};
use super::{AppearancePage, AppearanceState, Palette, Settings, choice_hover, tab_focus, toggled};
use crate::layout::Layout;
use crowbar_actions::appearance::{AppearancePaths, TextSize};
use crowbar_ui::{
    TextInput, TextInputEvent,
    compact::{choice_frame, focus_ring, search_field, signal},
    styled_desktop_scene,
};
use gpui::{
    Context, Div, FocusHandle, Focusable, FontWeight, KeyDownEvent, ObjectFit, Role, Stateful, Window, div, img,
    prelude::*, px, rgb,
};

const MAX_COLUMNS: usize = 5;
const MAX_ROWS: usize = 3;
const PICTURES: usize = 3;
const SCROLL_WIDTH: f32 = 18.;
const ROW_GAP: f32 = 4.;
const FOCUS_OUTSET: f32 = 4.;

fn search_height(window: &Window, text: TextSize) -> f32 {
    text.grow(if Layout::short(window) { 34. } else { 38. })
}

fn theme_grid(window: &Window, text: TextSize, expanded: bool, count: usize) -> (usize, usize) {
    let width = super::content_width(window, text);
    let columns = if width < 336. {
        1
    } else if width < 460. {
        2
    } else if count <= 3 && !expanded && width <= 778. && window.viewport_size().height >= px(620.) {
        3
    } else if width >= 932. {
        MAX_COLUMNS
    } else if width >= 688. {
        4
    } else {
        3
    };
    let height = window.viewport_size().height;
    let rows = if expanded {
        let header = super::HeaderLayout::new(window, text);
        let extra_row = if header.stack {
            960.
        } else {
            696. + header.width * 9. / 16.
        };
        1 + usize::from(height >= px(extra_row)) + usize::from(height >= px(extra_row + 176.))
    } else if height < px(640.) {
        1
    } else if height >= px(960.) {
        MAX_ROWS
    } else {
        2
    };
    (columns, columns * rows)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Theme,
    Wallpaper,
}

impl Row {
    fn label(self) -> &'static str {
        match self {
            Self::Theme => "Themes",
            Self::Wallpaper => "Wallpapers",
        }
    }

    fn uses_arrows(self, state: &AppearanceState, window: &Window) -> bool {
        self == Self::Wallpaper || state.content_width(window) < 456.
    }

    fn size(self) -> usize {
        match self {
            Self::Theme => MAX_COLUMNS * MAX_ROWS,
            Self::Wallpaper => PICTURES,
        }
    }

    fn count(self, state: &AppearanceState) -> usize {
        match self {
            Self::Theme => state.results().len(),
            Self::Wallpaper => state.chosen_design().map_or(0, |d| d.backgrounds.len()),
        }
    }

    fn selected(self, state: &AppearanceState) -> Option<usize> {
        let design = state.chosen_design()?;
        match self {
            Self::Theme => state
                .results()
                .iter()
                .position(|&i| state.catalog.get(i) == Some(design)),
            Self::Wallpaper => {
                let picture = state.selected_picture()?;
                design.backgrounds.iter().position(|name| name == picture)
            }
        }
    }
}

#[derive(PartialEq, Eq)]
enum Advance {
    Page,
    Wheel,
}

struct Strip {
    columns: usize,
    capacity: usize,
    first: usize,
    selected: Option<usize>,
    choices: Vec<FocusHandle>,
    wheel: f32,
    previous: FocusHandle,
    next: FocusHandle,
}

impl Strip {
    fn new(row: Row, cx: &mut Context<Settings>) -> Self {
        Self {
            columns: row.size(),
            capacity: row.size(),
            first: 0,
            selected: None,
            choices: (0..row.size()).map(|_| tab_focus(cx)).collect(),
            wheel: 0.,
            previous: tab_focus(cx),
            next: tab_focus(cx),
        }
    }

    fn reset(&mut self) {
        self.first = 0;
        self.selected = None;
        self.wheel = 0.;
    }

    fn reveal(&mut self, index: usize) -> &FocusHandle {
        let start = index / self.columns * self.columns;
        if index < self.first {
            self.first = start;
        } else if index >= self.first + self.capacity {
            self.first = start + self.columns - self.capacity;
        }
        &self.choices[index - self.first]
    }

    fn last_start(&self, count: usize) -> usize {
        (count.div_ceil(self.columns) * self.columns).saturating_sub(self.capacity)
    }

    fn focused(&self, window: &Window) -> bool {
        self.pager_focused(window) || self.choices.iter().any(|handle| handle.is_focused(window))
    }

    fn pager_focused(&self, window: &Window) -> bool {
        self.previous.is_focused(window) || self.next.is_focused(window)
    }

    fn follow(
        &mut self,
        row: Row,
        (columns, capacity): (usize, usize),
        searching: bool,
        state: &AppearanceState,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) {
        let count = row.count(state);
        let selected = row.selected(state);
        let focused = self.choices.iter().position(|f| f.is_focused(window));
        let lost_pager = self.pager_focused(window) && (count <= capacity || !row.uses_arrows(state, window));
        let resized = self.capacity != capacity || self.columns != columns;
        if resized {
            self.capacity = capacity;
            self.columns = columns;
            self.first = 0;
            self.wheel = 0.;
        }
        self.first = self.first.min(self.last_start(count));
        if self.selected != selected || self.first >= count || lost_pager || resized {
            self.selected = selected;
            let handle = self.reveal(if searching { 0 } else { selected.unwrap_or(0) });
            if count != 0 && (focused.is_some() || lost_pager) {
                window.focus(handle, cx);
            }
        } else if focused.is_some_and(|i| self.first + i >= count) {
            window.focus(&self.choices[0], cx);
        }
    }
}

pub(super) struct Gallery {
    search: gpui::Entity<TextInput>,
    clear: FocusHandle,
    search_focused: bool,
    _subscription: gpui::Subscription,
    _activation: gpui::Subscription,
    read_favorites: gpui::Task<()>,
    favorites: Vec<crowbar_theme::store::ThemeFavorite>,
    themes: Strip,
    wallpapers: Strip,
}

impl Gallery {
    fn load_favorites(paths: &AppearancePaths, cx: &mut Context<Settings>) -> gpui::Task<()> {
        let paths = paths.clone();
        let load = cx
            .background_executor()
            .spawn(async move { paths.theme_store().theme_favorites().unwrap_or_default() });
        cx.spawn(async move |this, cx| {
            let favorites = load.await;
            let _ = this.update(cx, |this, cx| {
                let gallery = &mut this.pages.appearance.gallery;
                if gallery.favorites != favorites {
                    gallery.favorites = favorites;
                    cx.notify();
                }
            });
        })
    }

    pub(super) fn favorite(&self, theme: &crowbar_theme::Theme) -> bool {
        self.favorites.iter().any(|mark| mark.matches(theme))
    }

    pub(super) fn new(paths: &AppearancePaths, window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                let page = &mut this.pages.appearance;
                page.gallery.read_favorites = Self::load_favorites(&page.state.paths, cx);
            }
        });
        let search = cx.new(|cx| {
            TextInput::new("Search themes", 128, cx)
                .with_style(crowbar_ui::TextInputStyle::Bare)
                .with_line_height(20.)
                .with_text_size(13.)
                .with_aria_label("Search themes")
        });
        let subscription = cx.subscribe_in(&search, window, |this: &mut Settings, input, event, window, cx| {
            let page = &mut this.pages.appearance;
            match event {
                TextInputEvent::Changed => {
                    page.gallery.themes.reset();
                    page.state.filter_themes(input.read(cx).text());
                    cx.notify();
                }
                TextInputEvent::Submit => {
                    if input.read(cx).text().trim().is_empty() {
                        page.focus_choice(window, cx);
                        cx.notify();
                    } else if page.choose(Row::Theme, 0, window, cx) {
                        this.close_guard.keep_editing();
                    }
                }
                TextInputEvent::Cancel => {
                    page.dismiss_search(window, cx);
                }
            }
        });
        Self {
            search,
            clear: tab_focus(cx),
            search_focused: false,
            _subscription: subscription,
            _activation: activation,
            read_favorites: Self::load_favorites(paths, cx),
            favorites: Vec::new(),
            themes: Strip::new(Row::Theme, cx),
            wallpapers: Strip::new(Row::Wallpaper, cx),
        }
    }

    pub(super) fn themes_focused(&self, window: &Window) -> bool {
        self.themes.focused(window)
    }

    pub(super) fn initial_focus(&self) -> &FocusHandle {
        &self.themes.choices[0]
    }

    fn strip(&self, row: Row) -> &Strip {
        match row {
            Row::Theme => &self.themes,
            Row::Wallpaper => &self.wallpapers,
        }
    }

    fn strip_mut(&mut self, row: Row) -> &mut Strip {
        match row {
            Row::Theme => &mut self.themes,
            Row::Wallpaper => &mut self.wallpapers,
        }
    }

    pub(super) fn reset(&mut self) {
        self.themes.reset();
        self.wallpapers.reset();
    }
}

impl AppearanceState {
    fn results(&self) -> &[usize] {
        self.results.as_deref().unwrap_or_default()
    }

    fn filter_themes(&mut self, query: &str) {
        let query = query.to_lowercase();
        self.results = Some(
            self.catalog
                .iter()
                .enumerate()
                .filter_map(|(i, theme)| {
                    if query.trim().is_empty() {
                        return Some(i);
                    }
                    let words = format!(
                        "{} {} {} {} {}",
                        theme.name,
                        theme.id,
                        theme.variant_label(),
                        theme.appearance.label(),
                        origin(theme)
                    )
                    .to_lowercase();
                    query.split_whitespace().all(|word| words.contains(word)).then_some(i)
                })
                .collect(),
        );
    }
}

impl AppearancePage {
    pub(crate) fn focus_search(&self, window: &mut Window, cx: &mut Context<Settings>) {
        if !self.state.in_flight() {
            window.focus(&self.gallery.search.focus_handle(cx), cx);
            cx.notify();
        }
    }

    pub(super) fn focus_wallpaper(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        if Row::Wallpaper.count(&self.state) > 0 {
            let selected = Row::Wallpaper.selected(&self.state).unwrap_or(0);
            window.focus(self.gallery.wallpapers.reveal(selected), cx);
        }
        cx.notify();
    }

    pub(crate) fn reveal_saved(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        if !self.gallery.search.read(cx).is_empty() {
            self.gallery.search.update(cx, TextInput::clear);
            self.state.filter_themes("");
        }
        self.focus_choice(window, cx);
    }

    pub(crate) fn focus_choice(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        if self.state.results().is_empty() {
            window.focus(&self.gallery.search.focus_handle(cx), cx);
        } else {
            let selected = Row::Theme.selected(&self.state).unwrap_or(0);
            window.focus(self.gallery.themes.reveal(selected), cx);
        }
        self.scroll.scroll_to_item(usize::from(self.inspector.expanded()));
    }

    pub(super) fn dismiss_search(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        let input = &self.gallery.search;
        if input.read(cx).is_empty() && !input.focus_handle(cx).is_focused(window) {
            return false;
        }
        self.reveal_saved(window, cx);
        cx.notify();
        true
    }

    pub(crate) fn prepare_gallery(&mut self, palette: Palette, window: &mut Window, cx: &mut Context<Settings>) {
        if let Some(profiles) = &mut self.profiles {
            profiles.prepare(&self.state, &mut self.inspector.choices, palette, window, cx);
            return;
        }
        if let Some(history) = &mut self.history {
            history.prepare(&self.state, window, cx);
            return;
        }
        let gallery = &mut self.gallery;
        gallery.search.update(cx, |input, _| {
            input.set_palette(palette);
            input.set_disabled(self.state.in_flight());
            if self.state.results.is_none() {
                self.state.filter_themes(input.text());
            }
        });
        if self.state.read == super::ReadState::Ready
            && self.state.results().is_empty()
            && gallery.themes.focused(window)
        {
            window.focus(&gallery.search.focus_handle(cx), cx);
        }
        let grid = theme_grid(
            window,
            self.state.text_size(),
            self.inspector.expanded(),
            self.state.results().len(),
        );
        let search = gallery.search.focus_handle(cx).is_focused(window);
        let searching = search && !gallery.search.read(cx).text().trim().is_empty();
        if search && !gallery.search_focused {
            if searching {
                gallery.themes.reset();
            } else if let Some(selected) = Row::Theme.selected(&self.state) {
                gallery.themes.reveal(selected);
            }
        }
        gallery.search_focused = search;
        gallery
            .themes
            .follow(Row::Theme, grid, searching, &self.state, window, cx);
        let design = self.state.chosen_design();
        let switched = self.pictures.design.as_ref() != design;
        if switched {
            gallery.wallpapers.reset();
        }
        let count = Row::Wallpaper.count(&self.state);
        if count == 0 && gallery.wallpapers.focused(window) {
            let selected = Row::Theme.selected(&self.state).unwrap_or(0);
            if self.state.results().is_empty() {
                window.focus(&gallery.search.focus_handle(cx), cx);
            } else {
                window.focus(gallery.themes.reveal(selected), cx);
            }
        }
        let available = self.inspector.wallpaper_width(window, self.state.text_size());
        let pictures = if available < 248. {
            1
        } else if available < 324. {
            2
        } else {
            PICTURES
        };
        gallery
            .wallpapers
            .follow(Row::Wallpaper, (pictures, pictures), false, &self.state, window, cx);
        let first = gallery.wallpapers.first;
        let designs = self
            .state
            .results()
            .iter()
            .skip(gallery.themes.first)
            .take(gallery.themes.capacity)
            .copied()
            .collect::<Vec<_>>();
        self.pictures
            .prepare(&mut self.state, first..first + pictures, &designs, window, cx);
    }

    fn choose(&mut self, row: Row, index: usize, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        if self.state.in_flight() || index >= row.count(&self.state) {
            return false;
        }
        let changed = match row {
            Row::Theme => self.state.choose_design(self.state.results()[index]),
            Row::Wallpaper => {
                let digest = index
                    .checked_sub(self.gallery.wallpapers.first)
                    .and_then(|slot| self.pictures.digest(slot));
                self.state.choose_picture(index, digest)
            }
        };
        window.focus(self.gallery.strip_mut(row).reveal(index), cx);
        if changed {
            self.state.log_preview();
        }
        cx.notify();
        changed
    }

    fn navigate(&mut self, row: Row, index: usize, key: &str, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        let count = row.count(&self.state);
        if self.state.in_flight() || count == 0 {
            return false;
        }
        let target = match (row, key) {
            (_, "home") => 0,
            (_, "end") => count - 1,
            (_, "left") => index.checked_sub(1).unwrap_or(count - 1),
            (_, "right") => (index + 1) % count,
            (Row::Theme, "down") => {
                self.focus_wallpaper(window, cx);
                return false;
            }
            (Row::Wallpaper, "up") => {
                self.focus_choice(window, cx);
                cx.notify();
                return false;
            }
            _ => return false,
        };
        self.choose(row, target, window, cx)
    }

    fn browse(&mut self, row: Row, forward: bool, advance: Advance, window: &mut Window, cx: &mut Context<Settings>) {
        if self.state.in_flight() {
            return;
        }
        let count = row.count(&self.state);
        let strip = self.gallery.strip_mut(row);
        if forward && strip.first + strip.capacity >= count || !forward && strip.first == 0 {
            return;
        }
        let step = match advance {
            Advance::Page => strip.capacity,
            Advance::Wheel => strip.columns,
        };
        strip.first = if forward {
            (strip.first + step).min(strip.last_start(count))
        } else {
            strip.first.saturating_sub(step)
        };
        if advance == Advance::Page || strip.focused(window) {
            window.focus(&strip.choices[0], cx);
        }
        cx.notify();
    }

    fn scroll_choices(&mut self, row: Row, event: &gpui::ScrollEvent, window: &mut Window, cx: &mut Context<Settings>) {
        if event.modifiers.modified()
            || self.state.in_flight()
            || row.count(&self.state) <= self.gallery.strip(row).capacity
        {
            return;
        }
        let stride = px(48.);
        let delta = event.delta.pixel_delta(stride);
        let horizontal = delta.x.abs() > delta.y.abs();
        let distance = if horizontal { delta.x } else { delta.y } / stride;
        let forward = distance < 0.;
        let strip = self.gallery.strip(row);
        if forward && strip.first + strip.capacity >= row.count(&self.state) || !forward && strip.first == 0 {
            return;
        }
        if !horizontal && self.scroll.max_offset().y > px(0.) {
            let offset = self.scroll.offset().y;
            if forward && offset > -self.scroll.max_offset().y || !forward && offset < px(0.) {
                return;
            }
        }
        let strip = self.gallery.strip_mut(row);
        if strip.wheel.signum() != distance.signum() {
            strip.wheel = 0.;
        }
        strip.wheel += distance;
        cx.stop_propagation();
        if strip.wheel.abs() >= 1. {
            strip.wheel = strip.wheel.fract();
            self.browse(row, forward, Advance::Wheel, window, cx);
        }
    }

    fn pager(&self, row: Row, forward: bool, p: Palette, window: &Window, cx: &Context<Settings>) -> Stateful<Div> {
        let strip = self.gallery.strip(row);
        let label = if forward { "Next" } else { "Previous" };
        let focus = if forward { &strip.next } else { &strip.previous };
        let count = row.count(&self.state);
        let step = strip.capacity;
        let enabled = !self.state.in_flight()
            && if forward {
                strip.first + step < count
            } else {
                strip.first > 0
            };
        div()
            .id((row.label(), usize::from(forward)))
            .role(Role::Button)
            .aria_label(format!("{label} {}", row.label().to_lowercase()))
            .aria_disabled(!enabled)
            .track_focus(focus)
            .map(|b| crate::scroll::target(b, focus.is_focused(window)))
            .size(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .border_2()
            .rounded(px(7.))
            .border_color(gpui::transparent_black())
            .when(focus.is_focused(window), |d| focus_ring(d, p))
            .bg(gpui::rgba((p.text << 8) | 0x11))
            .when(!enabled, |d| d.opacity(0.5))
            .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(rgb(p.surface))))
            .child(p.icon(
                if forward {
                    crowbar_ui::Icon::ChevronRight
                } else {
                    crowbar_ui::Icon::ChevronLeft
                },
                if enabled { p.text } else { p.muted },
                16.,
            ))
            .on_click(cx.listener(move |this, _, window, cx| {
                if !enabled {
                    return;
                }
                this.pages.appearance.browse(row, forward, Advance::Page, window, cx);
            }))
    }

    fn theme_scrollbar(&self, p: Palette, cx: &Context<Settings>) -> Stateful<Div> {
        let strip = &self.gallery.themes;
        let hidden = strip.last_start(self.state.results().len()) / strip.columns;
        let first = strip.first / strip.columns;
        let visible = strip.capacity / strip.columns;
        let view = cx.weak_entity();
        div()
            .id("theme-scrollbar")
            .role(Role::ScrollBar)
            .aria_label("Browse themes")
            .aria_numeric_value(first as f64)
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(hidden as f64)
            .aria_numeric_value_step(1.)
            .absolute()
            .right_0()
            .top_0()
            .bottom_0()
            .w(px(16.))
            .child(crate::scroll::rows(
                p,
                visible,
                hidden,
                first,
                move |row, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        let page = &mut this.pages.appearance;
                        if page.state.in_flight() {
                            return;
                        }
                        let strip = &mut page.gallery.themes;
                        let next = (row * strip.columns).min(strip.last_start(page.state.results().len()));
                        if strip.first != next {
                            strip.first = next;
                            strip.wheel = 0.;
                            if strip.focused(window) {
                                window.focus(&strip.choices[0], cx);
                            }
                            cx.notify();
                        }
                    });
                },
            ))
    }

    fn heading(&self, row: Row, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let count = row.count(&self.state);
        let first = self.gallery.strip(row).first;
        let end = (first + self.gallery.strip(row).capacity).min(count);
        let tools = Tools { palette: p, window, cx };
        let themes = row == Row::Theme;
        let small = Row::Theme.uses_arrows(&self.state, window);
        let paged = count > self.gallery.strip(row).capacity;
        let separate = !themes && paged && self.inspector.wallpaper_width(window, self.state.text_size()) < 340.;
        div()
            .flex()
            .items_center()
            .gap_1()
            .h(if themes {
                px(search_height(window, p.text_size()))
            } else {
                p.grow(if separate { 64. } else { 32. })
            })
            .when(separate, gpui::Styled::flex_wrap)
            .when(themes, |d| {
                let clear = (!self.gallery.search.read(cx).is_empty()).then(|| {
                    tools.link(
                        "clear-theme-search",
                        &self.gallery.clear,
                        crowbar_ui::ButtonLabel::icon(crowbar_ui::Icon::Close, "Clear search"),
                        !self.state.in_flight(),
                        |this, window, cx| {
                            this.pages.appearance.dismiss_search(window, cx);
                        },
                    )
                });
                let show_key = !small && clear.is_none() && !self.gallery.search.focus_handle(cx).is_focused(window);
                d.when(!small, |d| {
                    d.child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_size(p.interface.px(18.))
                            .child("Themes"),
                    )
                })
                .child(
                    search_field(&self.gallery.search, clear, p, window, cx)
                        .debug_selector(|| "Theme search field".into())
                        .when(show_key, |field| {
                            field.child(crowbar_ui::compact::keycap("Ctrl+F", p).mr_1())
                        })
                        .h(p.grow(34.))
                        .when(!small, |d| d.ml_2().w(p.grow(204.)))
                        .when(small, gpui::Styled::flex_1),
                )
            })
            .when(themes && !small, |d| d.child(div().flex_1()))
            .when(!themes, |d| {
                d.child(
                    self.wallpaper
                        .render(self, paged, p, window, cx)
                        .when(!separate, gpui::Styled::flex_1)
                        .when(separate, |d| d.w_full().flex_none())
                        .min_w_0(),
                )
            })
            .when(!themes && paged, |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(p.muted))
                        .child(format!("{}–{end} of {count}", first + 1)),
                )
            })
            .when(paged && row.uses_arrows(&self.state, window), |d| {
                d.child(self.pager(row, false, p, window, cx))
                    .child(self.pager(row, true, p, window, cx))
            })
            .when(themes, |d| d.child(super::profiles::link(self, &tools)))
            .when(themes && !small && tools.width() >= p.text_size().grow(544.), |d| {
                let label = match count {
                    1 => "1 theme".to_owned(),
                    _ => format!("{count} themes"),
                };
                d.child(
                    div()
                        .text_size(p.interface.px(13.))
                        .text_color(rgb(p.muted))
                        .child(label),
                )
            })
    }

    fn mini_card(&self, row: Row, window: &Window) -> Option<f32> {
        let height = Layout::height(window);
        if self.state.content_width(window) >= 336. && height >= 194. {
            return None;
        }
        let search = if row == Row::Theme {
            search_height(window, self.state.text_size()) + ROW_GAP + FOCUS_OUTSET
        } else {
            0.
        };
        Some((super::compact_content_height(&self.state, window) - search).clamp(25., 46.))
    }

    fn radio(&self, row: Row, index: usize, p: Palette, window: &Window, cx: &Context<Settings>) -> Stateful<Div> {
        let strip = self.gallery.strip(row);
        let slot = index - strip.first;
        let focus = &strip.choices[slot];
        let selected = strip.selected == Some(index);
        let focused = focus.is_focused(window);
        let count = row.count(&self.state);
        let tile = div()
            .id((if row == Row::Theme { "theme" } else { "wallpaper" }, index))
            .role(Role::RadioButton)
            .aria_disabled(self.state.in_flight())
            .aria_toggled(toggled(selected))
            .aria_position_in_set(index + 1)
            .aria_size_of_set(count)
            .track_focus(focus)
            .map(|b| crate::scroll::target(b, focused))
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded(px(10.))
            .when_some(self.mini_card(row, window), |d, h| {
                d.flex_row().items_center().gap_2().p(px(2.)).h(p.grow(h))
            });
        choice_frame(tile, p, selected, focused && window.last_input_was_keyboard())
            .cursor_pointer()
            .hover(move |s| choice_hover(s).bg(rgb(p.surface_elevated)))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.pages.appearance.choose(row, index, window, cx) {
                    this.close_guard.keep_editing();
                }
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let key = event.keystroke.key.as_str();
                if matches!(key, "pageup" | "pagedown") {
                    cx.stop_propagation();
                    this.pages
                        .appearance
                        .browse(row, key == "pagedown", Advance::Page, window, cx);
                } else if matches!(key, "left" | "right" | "home" | "end" | "up" | "down") {
                    cx.stop_propagation();
                    if this.pages.appearance.navigate(row, index, key, window, cx) {
                        this.close_guard.keep_editing();
                    }
                }
            }))
    }

    fn design_card(&self, index: usize, p: Palette, window: &Window, cx: &Context<Settings>) -> Stateful<Div> {
        let theme = &self.state.catalog[self.state.results()[index]];
        let selected = self.gallery.themes.selected == Some(index);
        let origin = origin(theme);
        let favorite = self.gallery.favorite(theme);
        let mark = if favorite { "Favorite · " } else { "" };
        let colors = self.state.swatch_palette(theme);
        let name = self.state.design_name(theme);
        let slot = index - self.gallery.themes.first;
        let image = self.pictures.theme(slot).map(|tile| tile.image.clone());
        let strip = &self.gallery.themes;
        let columns = strip.columns as f32;
        let compact = self.mini_card(Row::Theme, window);
        let gutter = if self.state.results().len() > strip.capacity && !Row::Theme.uses_arrows(&self.state, window) {
            SCROLL_WIDTH
        } else {
            0.
        };
        let width = (self.state.content_width(window) - gutter - 8. * (columns - 1.)) / columns - 12.;
        let mut height = width * 9. / 16.;
        if strip.capacity > strip.columns && self.state.results().len() > strip.columns {
            let available = f32::from(window.viewport_size().height);
            height = height.min(78. + (available - 640.) * 0.5);
        }
        let style = colors.surface_style(self.state.visuals());
        let sample = match compact {
            Some(h) => styled_desktop_scene(image, colors, (h - 8.) * 16. / 9., style),
            None => styled_desktop_scene(image, colors, width.min(height * 16. / 9.), style)
                .w_full()
                .h(px(height)),
        };
        self.radio(Row::Theme, index, p, window, cx)
            .aria_label(format!("Theme: {name}"))
            .aria_description(format!(
                "{mark}{origin} · {} · {} · {} wallpapers",
                theme.variant_label(),
                theme.id,
                theme.backgrounds.len()
            ))
            .child(sample)
            .child(
                div()
                    .when(compact.is_some(), gpui::Styled::flex_1)
                    .flex()
                    .gap(px(6.))
                    .items_center()
                    .min_w_0()
                    .h(p.grow(21.))
                    .when(favorite, |row| row.child(crowbar_ui::compact::favorite_star(p)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(p.interface.px(13.))
                            .font_weight(p.interface.emphasis())
                            .child(name),
                    )
                    .when(selected, |d| {
                        d.child(p.icon(crowbar_ui::Icon::Check, signal(p), 15.).flex_none())
                    }),
            )
    }

    fn picture_card(&self, index: usize, p: Palette, window: &Window, cx: &Context<Settings>) -> Stateful<Div> {
        let name = self
            .state
            .chosen_design()
            .and_then(|d| d.backgrounds.get(index))
            .map_or("", String::as_str);
        let label = picture_label(self.state.chosen_design().is_some_and(|d| d.builtin), name);
        let tile = self.pictures.tile(index - self.gallery.wallpapers.first);
        let preview = div()
            .w_full()
            .h(px((self.state.content_width(window) * 0.1 - 18.).clamp(58., 90.)))
            .rounded(px(6.))
            .border_1()
            .border_color(gpui::rgba((p.text << 8) | 0x30))
            .overflow_hidden()
            .bg(rgb(p.canvas))
            .flex()
            .items_center()
            .justify_center()
            .text_color(rgb(p.muted))
            .text_size(p.interface.px(12.));
        let compact = self.mini_card(Row::Wallpaper, window);
        let preview = preview.when_some(compact, |d, h| d.flex_none().w(px((h - 8.) * 16. / 9.)).h(px(h - 8.)));
        let preview = if self.state.displayed().studio {
            preview.child("Neutral canvas")
        } else {
            match tile {
                Some(Some(tile)) => preview.child(
                    img(tile.image.clone())
                        .rounded(px(5.))
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                ),
                Some(None) => preview.child("Preview unavailable"),
                None => preview.child("Loading…"),
            }
        };
        let selected = self.gallery.wallpapers.selected == Some(index);
        self.radio(Row::Wallpaper, index, p, window, cx)
            .aria_label(format!("Wallpaper: {label}"))
            .aria_description(name.to_owned())
            .child(preview)
            .child(
                div()
                    .when(compact.is_some(), |d| d.flex_1().min_w_0())
                    .flex()
                    .items_center()
                    .h(p.grow(21.))
                    .gap_1()
                    .text_size(p.interface.px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(p.interface.emphasis())
                            .child(label),
                    )
                    .when(selected, |d| {
                        d.child(p.icon(crowbar_ui::Icon::Check, signal(p), 15.).flex_none())
                    }),
            )
    }

    fn choices(&self, row: Row, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let first = self.gallery.strip(row).first;
        let count = row.count(&self.state);
        let end = (first + self.gallery.strip(row).capacity).min(count);
        let group = div()
            .flex()
            .flex_col()
            .gap(px(ROW_GAP))
            .child(self.heading(row, p, window, cx));
        if count == 0 && row == Row::Theme && self.state.read == super::ReadState::Ready {
            let empty = "No themes match your search";
            return group.child(
                div()
                    .id("no-themes")
                    .role(Role::Status)
                    .aria_label(empty)
                    .py_3()
                    .when(self.mini_card(row, window).is_some(), |d| {
                        d.py(px(2.)).line_height(p.interface.line(20.))
                    })
                    .text_color(rgb(p.muted))
                    .text_size(p.interface.px(13.))
                    .child(empty),
            );
        }
        if count == 0 {
            return group.child(div().text_color(rgb(p.muted)).text_size(p.interface.px(13.)).child(
                if self.state.read != super::ReadState::Ready {
                    "Loading appearance…"
                } else if self.state.chosen_design().is_none() {
                    "Saved design unavailable in the catalog. Your saved colors and wallpaper are kept."
                } else {
                    "This design has no wallpapers."
                },
            ));
        }
        let strip = self.gallery.strip(row);
        let scrollable = count > strip.capacity && !row.uses_arrows(&self.state, window);
        let mut choices = div()
            .id(row.label())
            .role(Role::RadioGroup)
            .aria_label(row.label())
            .on_scroll(cx.listener(move |this, event, window, cx| {
                this.pages.appearance.scroll_choices(row, event, window, cx);
            }))
            .flex()
            .flex_col()
            .gap_4()
            .relative()
            .when(scrollable, |d| {
                d.pr(px(SCROLL_WIDTH)).child(self.theme_scrollbar(p, cx))
            });
        for start in (first..end).step_by(strip.columns) {
            let mut line = div().flex().gap_2();
            for index in start..start + strip.columns {
                if index >= end {
                    line = line.child(div().flex_1().min_w_0());
                } else {
                    line = line.child(match row {
                        Row::Theme => self.design_card(index, p, window, cx),
                        Row::Wallpaper => self.picture_card(index, p, window, cx),
                    });
                }
            }
            choices = choices.child(line);
        }
        group.child(choices)
    }

    pub(super) fn wallpapers(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        self.choices(Row::Wallpaper, p, window, cx)
    }

    pub(super) fn themes(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let strip = &self.gallery.themes;
        let together = strip.capacity == strip.columns
            && self.mini_card(Row::Theme, window).is_some_and(|height| {
                search_height(window, p.text_size()) + ROW_GAP + height + FOCUS_OUTSET
                    <= super::compact_content_height(&self.state, window)
            });
        let choices = self
            .choices(Row::Theme, p, window, cx)
            .when(together, |d| d.pb(px(FOCUS_OUTSET)));
        let focused = self.gallery.search.focus_handle(cx).is_focused(window) || (together && strip.focused(window));
        crate::scroll::target(choices, focused)
    }
}
