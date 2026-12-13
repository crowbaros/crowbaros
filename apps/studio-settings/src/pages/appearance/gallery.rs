// SPDX-License-Identifier: MIT

use super::{
    AppearancePage, AppearanceState, Palette, Settings, Wallpaper, appearance, choice_hover, tab_focus, toggled,
};
use crowbar_theme::Theme as Design;
use crowbar_ui::{TextInput, TextInputEvent};
use gpui::{
    Context, Div, FocusHandle, Focusable, FontWeight, KeyDownEvent, ObjectFit, RenderImage, Role, Stateful, Window,
    div, img, prelude::*, px, rgb,
};
use std::sync::Arc;

const THEMES: usize = 6;
const PICTURES: usize = 3;
const COLUMNS: usize = 3;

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

    fn size(self) -> usize {
        match self {
            Self::Theme => THEMES,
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

struct Strip {
    first: usize,
    selected: Option<usize>,
    choices: Vec<FocusHandle>,
    previous: FocusHandle,
    next: FocusHandle,
}

impl Strip {
    fn new(row: Row, cx: &mut Context<Settings>) -> Self {
        Self {
            first: 0,
            selected: None,
            choices: (0..row.size()).map(|_| tab_focus(cx)).collect(),
            previous: tab_focus(cx),
            next: tab_focus(cx),
        }
    }

    fn reset(&mut self) {
        self.first = 0;
        self.selected = None;
    }

    fn reveal(&mut self, index: usize) -> &FocusHandle {
        self.first = index / self.choices.len() * self.choices.len();
        &self.choices[index - self.first]
    }

    fn pager_focused(&self, window: &Window) -> bool {
        self.previous.is_focused(window) || self.next.is_focused(window)
    }

    fn follow(&mut self, row: Row, state: &AppearanceState, window: &mut Window, cx: &mut Context<Settings>) {
        let count = row.count(state);
        let selected = row.selected(state);
        let focused = self.choices.iter().position(|f| f.is_focused(window));
        let lost_pager = count <= row.size() && self.pager_focused(window);
        if self.selected != selected || self.first >= count || lost_pager {
            self.selected = selected;
            let handle = self.reveal(selected.unwrap_or(0));
            if count != 0 && (focused.is_some() || lost_pager) {
                window.focus(handle, cx);
            }
        } else if focused.is_some_and(|i| self.first + i >= count) {
            window.focus(&self.choices[0], cx);
        }
    }
}

struct Thumbnail {
    image: Arc<RenderImage>,
    digest: [u8; 32],
}

#[derive(Default)]
struct Pictures {
    design: Option<Design>,
    first: usize,
    epoch: u64,
    busy: bool,
    stale: bool,
    tiles: Vec<Option<Thumbnail>>,
}

pub(super) struct Gallery {
    search: gpui::Entity<TextInput>,
    _subscription: gpui::Subscription,
    themes: Strip,
    wallpapers: Strip,
    pictures: Pictures,
}

impl Gallery {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new("Search themes   Ctrl F", 128, cx)
                .with_text_size(13.)
                .with_inner_height(20.)
                .with_inner_padding(4.)
                .with_aria_label("Search themes")
        });
        let subscription = cx.subscribe_in(&search, window, |this: &mut Settings, _, event, window, cx| {
            let page = &mut this.pages.appearance;
            match event {
                TextInputEvent::Changed => {
                    page.gallery.themes.reset();
                    page.state.results = None;
                    cx.notify();
                }
                TextInputEvent::Submit => {
                    if page.choose(Row::Theme, 0, window, cx) {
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
            _subscription: subscription,
            themes: Strip::new(Row::Theme, cx),
            wallpapers: Strip::new(Row::Wallpaper, cx),
            pictures: Pictures::default(),
        }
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

    pub(super) fn invalidate_pictures(&mut self) {
        self.pictures.epoch += 1;
        self.pictures.stale = true;
    }

    pub(super) fn reset(&mut self) {
        self.invalidate_pictures();
        self.themes.reset();
        self.wallpapers.reset();
    }
}

fn origin(design: &Design) -> &'static str {
    if !design.builtin {
        "Personal"
    } else if design.root_dir.is_some() {
        "Installed"
    } else {
        "Built-in"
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
                        "{} {} {} {}",
                        theme.name,
                        theme.id,
                        theme.appearance.label(),
                        origin(theme)
                    )
                    .to_lowercase();
                    query.split_whitespace().all(|word| words.contains(word)).then_some(i)
                })
                .collect(),
        );
    }

    fn design_name(&self, design: &Design) -> String {
        if self
            .catalog
            .iter()
            .any(|entry| entry.name == design.name && entry != design)
        {
            format!("{} ({} · {})", design.name, origin(design), design.id)
        } else {
            design.name.clone()
        }
    }

    fn saved_name(&self) -> String {
        self.latest_revision()
            .and_then(|rev| self.catalog.iter().find(|entry| rev.choice().matches_theme(entry)))
            .map_or_else(|| self.live_theme.name.clone(), |entry| self.design_name(entry))
    }
}

impl AppearancePage {
    pub(crate) fn focus_search(&self, window: &mut Window, cx: &mut Context<Settings>) {
        if !self.state.in_flight() {
            window.focus(&self.gallery.search.focus_handle(cx), cx);
            cx.notify();
        }
    }

    pub(super) fn dismiss_search(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        let input = &self.gallery.search;
        if input.read(cx).is_empty() && !input.focus_handle(cx).is_focused(window) {
            return false;
        }
        input.update(cx, |input, cx| input.clear(cx));
        self.state.filter_themes("");
        let selected = Row::Theme.selected(&self.state).unwrap_or(0);
        window.focus(self.gallery.themes.reveal(selected), cx);
        cx.notify();
        true
    }

    pub(crate) fn prepare_gallery(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        let palette = self.state.active_palette();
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
            && (gallery.themes.pager_focused(window)
                || gallery.themes.choices.iter().any(|handle| handle.is_focused(window)))
        {
            window.focus(&gallery.search.focus_handle(cx), cx);
        }
        gallery.themes.follow(Row::Theme, &self.state, window, cx);
        let design = self.state.chosen_design();
        let switched = gallery.pictures.design.as_ref() != design;
        if switched {
            gallery.wallpapers.reset();
        }
        let count = Row::Wallpaper.count(&self.state);
        if count == 0
            && (gallery.wallpapers.pager_focused(window)
                || gallery.wallpapers.choices.iter().any(|f| f.is_focused(window)))
        {
            let selected = Row::Theme.selected(&self.state).unwrap_or(0);
            if self.state.results().is_empty() {
                window.focus(&gallery.search.focus_handle(cx), cx);
            } else {
                window.focus(gallery.themes.reveal(selected), cx);
            }
        }
        gallery.wallpapers.follow(Row::Wallpaper, &self.state, window, cx);
        let pictures = &mut gallery.pictures;
        let first = gallery.wallpapers.first;
        if switched || pictures.stale || first != pictures.first {
            pictures.stale = false;
            pictures.epoch += 1;
            for thumbnail in pictures.tiles.drain(..).flatten() {
                let _ = window.drop_image(thumbnail.image);
            }
            pictures.design = design.cloned();
            pictures.first = first;
        }
        let Some(design) = design else { return };
        let slot = pictures.tiles.len();
        let index = first + slot;
        if pictures.busy || slot >= PICTURES || index >= count || self.state.displayed().studio {
            return;
        }
        pictures.busy = true;
        let epoch = pictures.epoch;
        let paths = self.state.paths.clone();
        let theme = design.clone();
        let picture = theme.backgrounds[index].clone();
        let task = cx.background_executor().spawn(async move {
            let data = appearance::preview_background(&paths, &theme, &picture).ok()?;
            let image = crowbar_ui::render_image_from_rgba(data.width, data.height, data.rgba)?;
            Some(Thumbnail {
                image,
                digest: data.digest,
            })
        });
        cx.spawn(async move |this, cx| {
            let thumbnail = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.appearance;
                let current = &mut page.gallery.pictures;
                current.busy = false;
                if current.epoch == epoch {
                    if let Some(draft) = &mut page.state.catalog_draft
                        && current.design.as_ref() == Some(&draft.theme)
                        && draft.background.as_ref() == draft.theme.backgrounds.get(index)
                        && draft.digest.is_none()
                    {
                        draft.digest = thumbnail.as_ref().map(|t| t.digest);
                    }
                    current.tiles.push(thumbnail);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose(&mut self, row: Row, index: usize, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        if self.state.in_flight() || index >= row.count(&self.state) {
            return false;
        }
        let changed = match row {
            Row::Theme => self.state.choose_design(self.state.results()[index]),
            Row::Wallpaper => {
                let previews = &self.gallery.pictures;
                let digest = index
                    .checked_sub(previews.first)
                    .and_then(|i| previews.tiles.get(i)?.as_ref())
                    .map(|t| t.digest);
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
            (Row::Theme, "down") | (Row::Wallpaper, "up") => {
                let other = if row == Row::Theme { Row::Wallpaper } else { Row::Theme };
                if other.count(&self.state) != 0 {
                    let i = other.selected(&self.state).unwrap_or(0);
                    window.focus(self.gallery.strip_mut(other).reveal(i), cx);
                    cx.notify();
                }
                return false;
            }
            _ => return false,
        };
        self.choose(row, target, window, cx)
    }

    fn pager(&self, row: Row, forward: bool, p: Palette, window: &Window, cx: &Context<Settings>) -> Stateful<Div> {
        let strip = self.gallery.strip(row);
        let label = if forward { "Next" } else { "Previous" };
        let focus = if forward { &strip.next } else { &strip.previous };
        let count = row.count(&self.state);
        let step = row.size();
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
            .h(px(28.))
            .px_2()
            .flex()
            .items_center()
            .text_size(px(12.))
            .border_1()
            .rounded(px(6.))
            .border_color(rgb(if focus.is_focused(window) { p.focus } else { p.line }))
            .text_color(rgb(if enabled { p.text } else { p.muted }))
            .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(rgb(p.surface))))
            .child(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                let page = &mut this.pages.appearance;
                if !enabled || page.state.in_flight() {
                    return;
                }
                let current_count = row.count(&page.state);
                let strip = page.gallery.strip_mut(row);
                if forward && strip.first + step >= current_count {
                    return;
                }
                strip.first = if forward {
                    strip.first + step
                } else {
                    strip.first.saturating_sub(step)
                };
                window.focus(&strip.choices[0], cx);
                cx.notify();
            }))
    }

    fn heading(&self, row: Row, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let count = row.count(&self.state);
        let first = self.gallery.strip(row).first;
        let end = (first + row.size()).min(count);
        div()
            .flex()
            .items_center()
            .gap_2()
            .h(px(28.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(14.))
                    .child(row.label()),
            )
            .when(row == Row::Theme, |d| {
                d.child(div().w(px(184.)).min_w_0().child(self.gallery.search.clone()))
            })
            .child(div().flex_1())
            .when(count > row.size(), |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(p.muted))
                        .child(format!("{}–{end} of {count}", first + 1)),
                )
                .child(self.pager(row, false, p, window, cx))
                .child(self.pager(row, true, p, window, cx))
            })
    }

    fn radio(&self, row: Row, index: usize, p: Palette, window: &Window, cx: &Context<Settings>) -> Stateful<Div> {
        let strip = self.gallery.strip(row);
        let slot = index - strip.first;
        let focus = &strip.choices[slot];
        let selected = strip.selected == Some(index);
        let focused = focus.is_focused(window);
        let count = row.count(&self.state);
        div()
            .id((if row == Row::Theme { "theme" } else { "wallpaper" }, index))
            .role(Role::RadioButton)
            .aria_disabled(self.state.in_flight())
            .aria_toggled(toggled(selected))
            .aria_position_in_set(index + 1)
            .aria_size_of_set(count)
            .track_focus(focus)
            .flex_1()
            .min_w_0()
            .flex()
            .gap_2()
            .p_2()
            .border_2()
            .rounded(px(10.))
            .border_color(rgb(if focused || selected { p.focus } else { p.line }))
            .when(focused, gpui::Styled::border_dashed)
            .bg(rgb(if selected { p.surface_elevated } else { p.surface }))
            .cursor_pointer()
            .hover(choice_hover)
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
                if matches!(key, "left" | "right" | "home" | "end" | "up" | "down") {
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
        let colors = self.state.swatch_palette(theme);
        let name = self.state.design_name(theme);
        let subtitle = if name != theme.name {
            format!("{origin} · {}", theme.id)
        } else {
            format!("{origin} · {}", theme.appearance.label())
        };
        self.radio(Row::Theme, index, p, window, cx)
            .aria_label(format!("Theme: {name}"))
            .aria_description(format!(
                "{origin} · {} · {} wallpapers",
                theme.id,
                theme.backgrounds.len()
            ))
            .items_center()
            .h(px(59.))
            .child(
                div()
                    .w(px(40.))
                    .h(px(36.))
                    .flex_shrink_0()
                    .rounded(px(5.))
                    .bg(rgb(colors.canvas))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .px_1()
                    .gap_1()
                    .child(div().h(px(3.)).w(px(21.)).rounded_full().bg(rgb(colors.text)))
                    .child(div().h(px(3.)).w_full().rounded_full().bg(rgb(colors.muted)))
                    .child(div().h(px(7.)).w(px(15.)).rounded(px(2.)).bg(rgb(colors.accent))),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(theme.name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(rgb(if selected { p.focus } else { p.muted }))
                            .child(if selected {
                                format!("Selected · {origin}")
                            } else {
                                subtitle
                            }),
                    ),
            )
    }

    fn picture_card(&self, index: usize, p: Palette, window: &Window, cx: &Context<Settings>) -> Stateful<Div> {
        let name = self
            .state
            .chosen_design()
            .and_then(|d| d.backgrounds.get(index))
            .map_or("", String::as_str);
        let label = Wallpaper::ALL
            .into_iter()
            .find(|w| w.background_filename() == name)
            .map_or(name, |w| w.label());
        let tile = self.gallery.pictures.tiles.get(index - self.gallery.wallpapers.first);
        let preview = div()
            .w_full()
            .h(px(57.))
            .rounded(px(5.))
            .overflow_hidden()
            .bg(rgb(p.canvas))
            .flex()
            .items_center()
            .justify_center()
            .text_color(rgb(p.muted))
            .text_size(px(11.));
        let preview = if self.state.displayed().studio {
            preview.child("Neutral canvas")
        } else {
            match tile {
                Some(Some(tile)) => preview.child(img(tile.image.clone()).size_full().object_fit(ObjectFit::Cover)),
                Some(None) => preview.child("Preview unavailable"),
                None => preview.child("Loading…"),
            }
        };
        let selected = self.gallery.wallpapers.selected == Some(index);
        self.radio(Row::Wallpaper, index, p, window, cx)
            .aria_label(format!("Wallpaper: {label}"))
            .aria_description(name.to_owned())
            .flex_col()
            .child(preview)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_size(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label.to_owned()),
                    )
                    .when(selected, |d| {
                        d.child(div().text_size(px(10.)).text_color(rgb(p.focus)).child("Selected"))
                    }),
            )
    }

    fn choices(&self, row: Row, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let first = self.gallery.strip(row).first;
        let count = row.count(&self.state);
        let end = (first + row.size()).min(count);
        let mut group = div().flex().flex_col().gap_2().child(self.heading(row, p, window, cx));
        if count == 0 && row == Row::Theme && self.state.read == super::ReadState::Ready {
            let empty = "No themes match your search";
            return group.child(
                div()
                    .id("no-themes")
                    .role(Role::Status)
                    .aria_label(empty)
                    .py_3()
                    .text_color(rgb(p.muted))
                    .text_size(px(13.))
                    .child(empty),
            );
        }
        if count == 0 {
            return group.child(div().text_color(rgb(p.muted)).text_size(px(13.)).child(
                if self.state.read != super::ReadState::Ready {
                    "Loading appearance…"
                } else if self.state.chosen_design().is_none() {
                    "Saved design unavailable in the catalog. Your saved colors and wallpaper are kept."
                } else {
                    "This design has no wallpapers."
                },
            ));
        }
        for start in (first..end).step_by(COLUMNS) {
            let mut line = div().flex().gap_2();
            for index in start..start + COLUMNS {
                if index >= end {
                    line = line.child(div().flex_1().min_w_0());
                } else {
                    line = line.child(match row {
                        Row::Theme => self.design_card(index, p, window, cx),
                        Row::Wallpaper => self.picture_card(index, p, window, cx),
                    });
                }
            }
            group = group.child(line);
        }
        group
    }

    pub(super) fn gallery(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let state = &self.state;
        let active = state.saved_name();
        let title = if state.read == super::ReadState::Loading {
            "Appearance".to_owned()
        } else {
            state
                .chosen_design()
                .map_or_else(|| active.clone(), |theme| state.design_name(theme))
        };
        let status = if state.load_error {
            "Saved appearance unavailable".to_owned()
        } else if state.read != super::ReadState::Ready {
            "Loading saved appearance…".to_owned()
        } else if state.previewing {
            format!("Preview · Active theme: {active}")
        } else {
            "Active theme".to_owned()
        };
        let caption = if state.displayed().studio {
            "Studio Mode keeps your theme and wallpaper behind a neutral canvas."
        } else if state.selected_picture().is_none()
            && state
                .latest_revision()
                .and_then(|r| r.choice().wallpaper_info())
                .is_some_and(|info| info.origin != appearance::WallpaperOrigin::Bundled)
        {
            "Your picture stays in place until you choose a wallpaper."
        } else {
            "Preview here. Save to apply across the desktop."
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(24.))
                            .font_weight(FontWeight::BOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .id("active-design")
                            .role(Role::Status)
                            .aria_label(if state.read == super::ReadState::Ready && !state.load_error {
                                format!("Active theme: {active}")
                            } else {
                                status.clone()
                            })
                            .max_w(px(270.))
                            .truncate()
                            .text_size(px(12.))
                            .text_color(rgb(p.muted))
                            .child(status),
                    ),
            )
            .child(self.choices(Row::Theme, p, window, cx))
            .child(self.choices(Row::Wallpaper, p, window, cx))
            .child(div().text_size(px(12.)).text_color(rgb(p.muted)).child(caption))
    }
}
