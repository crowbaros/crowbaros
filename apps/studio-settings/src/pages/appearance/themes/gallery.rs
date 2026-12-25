// SPDX-License-Identifier: MIT

use super::{
    AppearancePage, Entry, Hint, Tools,
    grid::{FRAME, GAP, Grid},
    tab_focus, toggled,
};
use crate::{
    Settings,
    layout::Layout,
    pages::appearance::{
        state::{PictureFile, origin},
        tools::content_width,
    },
    theme::Palette,
};
use crowbar_actions::appearance::thumbnails::ThumbnailSize;
use crowbar_ui::{
    Icon, TextInput, TextInputEvent,
    compact::{choice_frame, favorite_star, focus_ring, search_field, signal},
    desktop_scene_over,
};
use gpui::{
    Context, Div, Entity, FocusHandle, Focusable, KeyDownEvent, Role, Stateful, Window, canvas, div, prelude::*, px,
    rgb,
};
use std::{cell::Cell, ops::Range, rc::Rc};

const TOOLBAR: f32 = 34.;
const TOOLBAR_GAP: f32 = 12.;
const CARD: &str = "theme-card";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tone {
    All,
    Dark,
    Light,
}

impl Tone {
    const ALL: [Self; 3] = [Self::All, Self::Dark, Self::Light];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::All => "tone-all",
            Self::Dark => "tone-dark",
            Self::Light => "tone-light",
        }
    }

    fn holds(self, entry: &Entry) -> bool {
        match self {
            Self::All => true,
            Self::Dark => entry.theme().appearance.is_dark(),
            Self::Light => !entry.theme().appearance.is_dark(),
        }
    }
}

pub(super) struct Gallery {
    search: Entity<TextInput>,
    clear: FocusHandle,
    widen: FocusHandle,
    _subscription: gpui::Subscription,
    tone: Tone,
    tones: [FocusHandle; 3],
    results: Option<Vec<usize>>,
    grid: Grid,
    drawn: Range<usize>,
    cards: Vec<FocusHandle>,
    cursor: usize,
    top: Rc<Cell<f32>>,
}

impl Gallery {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new("Search themes", 128, cx)
                .with_style(crowbar_ui::TextInputStyle::Bare)
                .with_line_height(20.)
                .with_text_size(13.)
                .with_aria_label("Search themes")
        });
        let subscription = cx.subscribe_in(&search, window, |this: &mut Settings, _, event, window, cx| {
            let page = &mut this.pages.appearance;
            match event {
                TextInputEvent::Changed => {
                    page.themes.gallery.results = None;
                    page.themes.gallery.cursor = 0;
                    cx.notify();
                }
                TextInputEvent::Submit => page.accept_search(window, cx),
                TextInputEvent::Cancel => {
                    page.dismiss_search(window, cx);
                }
            }
        });
        Self {
            search,
            clear: tab_focus(cx),
            widen: tab_focus(cx),
            _subscription: subscription,
            tone: Tone::All,
            tones: std::array::from_fn(|_| tab_focus(cx)),
            results: None,
            grid: Grid::fit(1., None, crowbar_theme::typography::TextSize::default(), 0),
            drawn: 0..0,
            cards: Vec::new(),
            cursor: 0,
            top: Rc::default(),
        }
    }

    pub(super) fn refresh(&mut self) {
        self.results = None;
    }

    pub(super) fn grid(&self) -> &Grid {
        &self.grid
    }

    fn results(&self) -> &[usize] {
        self.results.as_deref().unwrap_or_default()
    }

    fn focused_card(&self, window: &Window) -> Option<usize> {
        self.cards.iter().position(|card| card.is_focused(window))
    }
}

fn matches(entry: &Entry, query: &str) -> bool {
    let theme = entry.theme();
    let words = [
        &theme.name,
        &theme.id,
        theme.variant_label(),
        theme.appearance.label(),
        origin(&entry.listed),
    ]
    .join(" ")
    .to_lowercase();
    query.split_whitespace().all(|word| words.contains(word))
}

fn inline_room(window: &Window, width: f32, toolbar: f32) -> Option<f32> {
    let height = Layout::height(window);
    (width < 336. || height < 194.).then_some(height - Layout::PAGE_BAR - 12. - toolbar - 14.)
}

impl AppearancePage {
    fn found(&self, tone: Tone, query: &str) -> Vec<usize> {
        let query = query.to_lowercase();
        let library = self.state.library().iter().enumerate();
        library
            .filter(|(_, entry)| !entry.listed.hidden && tone.holds(entry) && matches(entry, &query))
            .map(|(index, _)| index)
            .collect()
    }

    fn active_card(&self) -> Option<usize> {
        let theme = self.state.theme()?;
        let library = self.state.library();
        let results = self.themes.gallery.results();
        results.iter().position(|&index| library[index].theme().id == theme.id)
    }

    fn page_height(&self, window: &Window) -> f32 {
        let height = f32::from(self.scroll.bounds().size.height);
        if height > 0. {
            height
        } else {
            f32::from(window.viewport_size().height)
        }
    }

    fn rows_between(&self, window: &Window, spare_rows: usize) -> Range<usize> {
        let gallery = &self.themes.gallery;
        let offset = self.scroll.offset().y.max(-self.scroll.max_offset().y);
        let top = -f32::from(offset) - gallery.top.get();
        gallery.grid.between(top, top + self.page_height(window), spare_rows)
    }

    pub(super) fn prepare_gallery(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        let search = self.themes.gallery.search.clone();
        let palette = self.palette(&crowbar_ui::FontBook::current(cx));
        let query = search.update(cx, |input, _| {
            input.set_palette(palette);
            input.set_disabled(!self.state.editable());
            input.text().to_owned()
        });
        if self.themes.gallery.results.is_none() {
            self.themes.gallery.results = Some(self.found(self.themes.gallery.tone, &query));
        }
        let text = self.state.preferences().text_size;
        let width = content_width(window, text);
        let beyond = if Layout::fit(window) == Layout::Sidebar {
            FRAME
        } else {
            0.
        };
        let inline = inline_room(window, width, text.grow(TOOLBAR));
        let active = self.active_card();
        let gallery = &mut self.themes.gallery;
        let count = gallery.results().len();
        gallery.grid = Grid::fit(width + beyond, inline, text, count);
        gallery
            .cards
            .resize_with(count.max(gallery.cards.len()), || tab_focus(cx));
        let focused = gallery.focused_card(window);
        if focused.is_none() && (query.is_empty() || gallery.cursor >= count) {
            gallery.cursor = active.unwrap_or(0);
        }
        if count == 0 && focused.is_some() {
            window.focus(&search.focus_handle(cx), cx);
        } else if focused.is_some_and(|index| index >= count) {
            gallery.cursor = active.unwrap_or(0);
            window.focus(&gallery.cards[gallery.cursor], cx);
        }
        self.themes.gallery.drawn = self.rows_between(window, 1);
    }

    pub(super) fn card_files(&self) -> impl Iterator<Item = &PictureFile> {
        let gallery = &self.themes.gallery;
        let ahead = gallery.drawn.len().max(gallery.grid.columns);
        let end = (gallery.drawn.end + ahead).min(gallery.results().len());
        let library = self.state.library();
        gallery
            .drawn
            .clone()
            .chain(gallery.drawn.end..end)
            .chain(std::iter::once(gallery.cursor))
            .filter_map(|index| self.state.card_file(&library[*gallery.results().get(index)?]))
    }

    pub(super) fn focus_card(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        let gallery = &self.themes.gallery;
        if gallery.results().is_empty() {
            window.focus(&gallery.search.focus_handle(cx), cx);
        } else {
            window.focus(&gallery.cards[gallery.cursor], cx);
        }
        cx.notify();
    }

    pub(crate) fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        if self.state.editable() {
            self.open_tab(super::super::Tab::Themes, window, cx);
            window.focus(&self.themes.gallery.search.focus_handle(cx), cx);
            cx.notify();
        }
    }

    fn accept_search(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        let query = self.themes.gallery.search.read(cx).text().trim().is_empty();
        if query {
            self.themes.gallery.cursor = self.active_card().unwrap_or(0);
            self.focus_card(window, cx);
        } else if !self.themes.gallery.results().is_empty() {
            self.choose_card(0, window, cx);
        }
    }

    pub(in super::super) fn dismiss_search(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        let input = self.themes.gallery.search.clone();
        if input.read(cx).is_empty() && !input.focus_handle(cx).is_focused(window) {
            return false;
        }
        input.update(cx, TextInput::clear);
        let tone = self.themes.gallery.tone;
        self.themes.gallery.results = Some(self.found(tone, ""));
        self.themes.gallery.cursor = self.active_card().unwrap_or(0);
        self.focus_card(window, cx);
        true
    }

    fn filter(&mut self, tone: Tone, window: &mut Window, cx: &mut Context<Settings>) {
        let gallery = &mut self.themes.gallery;
        window.focus(&gallery.tones[tone as usize], cx);
        if gallery.tone != tone {
            gallery.tone = tone;
            gallery.cursor = 0;
            gallery.results = None;
        }
        cx.notify();
    }

    fn choose_card(&mut self, index: usize, window: &mut Window, cx: &mut Context<Settings>) {
        let Some(&entry) = self.themes.gallery.results().get(index) else {
            return;
        };
        self.themes.gallery.cursor = index;
        self.focus_card(window, cx);
        self.use_theme(entry, cx);
    }

    pub(crate) fn use_theme(&mut self, index: usize, cx: &mut Context<Settings>) {
        if self.state.choose_theme(index) {
            self.send(cx);
        }
        cx.notify();
    }

    pub(super) fn apply_edits(&mut self, cx: &mut Context<Settings>) {
        let id = self.state.saved().theme_id();
        let library = self.state.library();
        if let Some(index) = library.iter().position(|entry| entry.theme().id == id) {
            self.use_theme(index, cx);
        }
    }

    fn move_in_grid(&mut self, key: &str, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        let page = self.page_height(window);
        let gallery = &mut self.themes.gallery;
        if key == "up" && gallery.cursor < gallery.grid.columns {
            self.focus_strip(window, cx);
            return true;
        }
        let Some(next) = gallery.grid.step(gallery.cursor, key, page) else {
            return false;
        };
        gallery.cursor = next;
        self.focus_card(window, cx);
        true
    }

    fn tones(&self, tools: &Tools<'_, '_>) -> Stateful<Div> {
        let Tools { palette: p, window, cx } = *tools;
        let gallery = &self.themes.gallery;
        div()
            .id("theme-tones")
            .role(Role::RadioGroup)
            .aria_label("Show themes")
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let page = &mut this.pages.appearance;
                let current = page.themes.gallery.tone as usize;
                let next = match event.keystroke.key.as_str() {
                    _ if event.keystroke.modifiers.modified() => return,
                    "left" => current.saturating_sub(1),
                    "right" => (current + 1).min(Tone::ALL.len() - 1),
                    _ => return,
                };
                cx.stop_propagation();
                page.filter(Tone::ALL[next], window, cx);
            }))
            .children(Tone::ALL.map(|tone| {
                let chosen = gallery.tone == tone;
                let focus = gallery.tones[tone as usize].clone().tab_stop(chosen);
                let focused = focus.is_focused(window);
                div()
                    .id(tone.id())
                    .role(Role::RadioButton)
                    .aria_label(match tone {
                        Tone::All => "All themes",
                        Tone::Dark => "Dark themes",
                        Tone::Light => "Light themes",
                    })
                    .aria_toggled(toggled(chosen))
                    .track_focus(&focus)
                    .map(|d| crate::scroll::target(d, focused))
                    .h(p.grow(28.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(7.))
                    .cursor_pointer()
                    .text_size(p.interface.px(13.))
                    .font_weight(p.interface.emphasis())
                    .text_color(rgb(if chosen { p.text } else { p.muted }))
                    .when(chosen, |d| d.bg(gpui::rgba((p.text << 8) | 0x1c)))
                    .when(!chosen, |d| {
                        d.hover(move |s| s.text_color(rgb(p.text)).bg(rgb(p.surface)))
                    })
                    .when(focused && window.last_input_was_keyboard(), |d| focus_ring(d, p))
                    .on_click(cx.listener(move |this, _, window, cx| this.pages.appearance.filter(tone, window, cx)))
                    .child(tone.label())
            }))
    }

    fn search(&self, tools: &Tools<'_, '_>) -> Div {
        let Tools { palette: p, window, cx } = *tools;
        let gallery = &self.themes.gallery;
        let clear = (!gallery.search.read(cx).is_empty()).then(|| {
            tools.link(
                "clear-theme-search",
                &gallery.clear,
                crowbar_ui::ButtonLabel::icon(Icon::Close, "Clear search"),
                true,
                |this, window, cx| {
                    this.pages.appearance.dismiss_search(window, cx);
                },
            )
        });
        let idle = clear.is_none() && !gallery.search.focus_handle(cx).is_focused(window);
        let field = search_field(&gallery.search, clear, p, window, cx);
        let pressed = gallery.search.focus_handle(cx).is_focused(window) && !window.last_input_was_keyboard();
        crate::scroll::target(field, pressed)
            .debug_selector(|| "Theme search field".into())
            .when(idle && tools.width() >= 480., |field| {
                field.child(crowbar_ui::compact::keycap("Ctrl+F", p).mr_1())
            })
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if !event.keystroke.modifiers.modified() && event.keystroke.key == "down" {
                    cx.stop_propagation();
                    this.pages.appearance.focus_card(window, cx);
                }
            }))
    }

    fn toolbar(&self, tools: &Tools<'_, '_>) -> Div {
        let p = tools.palette;
        let width = tools.width();
        let count = self.themes.gallery.results().len();
        let search = self.search(tools);
        if width < p.text_size().grow(300.) {
            return div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(self.tones(tools))
                .child(search);
        }
        let roomy = width >= p.text_size().grow(520.);
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .h(p.grow(TOOLBAR))
            .child(self.tones(tools))
            .when(roomy && self.state.ready(), |row| {
                let label = if count == 1 {
                    "1 theme".to_owned()
                } else {
                    format!("{count} themes")
                };
                row.child(tools.status("theme-count", label, p.muted))
                    .child(div().flex_1())
            })
            .child(if roomy { search.w(p.grow(232.)) } else { search.flex_1() })
    }

    fn empty(&self, tools: &Tools<'_, '_>) -> Div {
        let Tools { palette: p, cx, .. } = *tools;
        let gallery = &self.themes.gallery;
        if !self.state.ready() {
            return div().child(tools.status("theme-results", "Loading themes…", p.muted));
        }
        let query = gallery.search.read(cx).text().trim().to_owned();
        let elsewhere = gallery.tone != Tone::All && !self.found(Tone::All, &query).is_empty();
        let kind = match gallery.tone {
            Tone::All => "themes",
            Tone::Dark => "dark themes",
            Tone::Light => "light themes",
        };
        let message = if query.is_empty() {
            format!("No {kind} yet.")
        } else {
            format!("No {kind} match “{query}”.")
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_3()
            .child(
                tools
                    .status("theme-results", message, p.muted)
                    .text_size(p.interface.px(13.)),
            )
            .when(elsewhere, |row| {
                row.child(tools.link(
                    "search-all-themes",
                    &gallery.widen,
                    "Look in all themes",
                    true,
                    |this, window, cx| this.pages.appearance.filter(Tone::All, window, cx),
                ))
            })
    }

    fn card(&self, index: usize, tools: &Tools<'_, '_>) -> Stateful<Div> {
        let Tools { palette: p, window, cx } = *tools;
        let gallery = &self.themes.gallery;
        let grid = gallery.grid;
        let entry = &self.state.library()[gallery.results()[index]];
        let theme = entry.theme();
        let chosen = self.state.theme().is_some_and(|shown| shown.id == theme.id);
        let favorite = self.state.favorite(theme);
        let name = self.state.name_of(theme);
        let colors = Palette::from_theme(theme);
        let size = ThumbnailSize::for_width((grid.scene * window.scale_factor()) as u32);
        let picture = self.state.card_file(entry);
        let image = picture.and_then(|file| self.themes.pictures.image(file, size));
        let style = colors.surface_style(self.state.preferences().visuals);
        let focus = gallery.cards[index].clone().tab_stop(index == gallery.cursor);
        let focused = focus.is_focused(window);
        let (x, y) = grid.origin(index);
        let marks = [favorite, chosen].into_iter().filter(|shown| *shown).count() as f32;
        let beside = if grid.inline { grid.scene + 12. } else { 2. * FRAME };
        let room = grid.width - beside - marks * 22.;
        let clipped = tools.lines(&name, 13., p.interface.emphasis(), room) > 1;
        let label = div()
            .group_hover(CARD, gpui::Styled::underline)
            .flex()
            .items_center()
            .gap(px(6.))
            .min_w_0()
            .h(p.grow(21.))
            .when(grid.inline, gpui::Styled::flex_1)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(p.interface.px(13.))
                    .font_weight(p.interface.emphasis())
                    .child(name.clone()),
            )
            .when(favorite, |row| row.child(favorite_star(p)))
            .when(chosen, |row| row.child(p.icon(Icon::Check, signal(p), 15.).flex_none()));
        choice_frame(
            div()
                .id(("theme", index))
                .role(Role::RadioButton)
                .aria_label(format!("Theme: {name}"))
                .aria_description(format!(
                    "{}{} · {} · {} · {} wallpapers",
                    if favorite { "Favorite · " } else { "" },
                    theme.variant_label(),
                    origin(&entry.listed),
                    theme.id,
                    theme.backgrounds.len()
                ))
                .aria_toggled(toggled(chosen))
                .aria_position_in_set(index + 1)
                .aria_size_of_set(grid.count)
                .track_focus(&focus)
                .map(|d| crate::scroll::target(d, focused))
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(grid.width))
                .h(px(grid.height))
                .flex()
                .rounded(px(10.))
                .map(|d| {
                    if grid.inline {
                        d.items_center().gap_2().p(px(2.))
                    } else {
                        d.flex_col().gap(px(4.)).p(px(FRAME - 2.))
                    }
                }),
            p,
            chosen,
            focused && window.last_input_was_keyboard(),
        )
        .cursor_pointer()
        .group(CARD)
        .when(clipped, |card| {
            let full = name.clone();
            card.tooltip(move |_, cx| cx.new(|_| Hint(full.clone().into(), p)).into())
        })
        .hover(move |s| s.bg(rgb(p.surface_elevated)))
        .on_click(cx.listener(move |this, _, window, cx| this.pages.appearance.choose_card(index, window, cx)))
        .child(desktop_scene_over(image, colors, grid.scene, style))
        .child(label)
    }

    fn cards(&self, tools: &Tools<'_, '_>) -> Stateful<Div> {
        let gallery = &self.themes.gallery;
        let grid = gallery.grid;
        let focused = gallery.focused_card(tools.window);
        let kept = std::iter::once(gallery.cursor)
            .chain(focused.filter(|index| *index != gallery.cursor))
            .filter(|index| !gallery.drawn.contains(index) && *index < grid.count);
        let top = gallery.top.clone();
        let scroll = self.scroll.clone();
        let drawn = gallery.drawn.clone();
        div()
            .id("theme-gallery")
            .role(Role::RadioGroup)
            .aria_label("Themes")
            .relative()
            .ml(px(-FRAME))
            .w(px(grid.columns as f32 * (grid.width + GAP) - GAP))
            .h(px(grid.total_height()))
            .on_key_down(tools.cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if !event.keystroke.modifiers.modified()
                    && this.pages.appearance.move_in_grid(&event.keystroke.key, window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let view = scroll.bounds();
                        let now = f32::from(bounds.top() - view.top() - scroll.offset().y);
                        top.set(now);
                        let above = f32::from(view.top() - bounds.top());
                        let needed = grid.between(above, above + f32::from(view.size.height), 0);
                        if needed.start < drawn.start || needed.end > drawn.end {
                            window.defer(cx, |window, _| window.refresh());
                        }
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .children(gallery.drawn.clone().chain(kept).map(|index| self.card(index, tools)))
    }

    pub(super) fn gallery(&self, tools: &Tools<'_, '_>) -> Div {
        let gallery = &self.themes.gallery;
        let searching = gallery.search.focus_handle(tools.cx).is_focused(tools.window);
        let toolbar = f32::from(tools.palette.grow(TOOLBAR)) + 2. * TOOLBAR_GAP;
        let body = if gallery.results().is_empty() {
            self.empty(tools).into_any_element()
        } else {
            self.cards(tools).into_any_element()
        };
        let inline = gallery.grid.inline;
        let list = div()
            .flex()
            .flex_col()
            .pt(px(if inline { 4. } else { TOOLBAR_GAP }))
            .gap(px(if inline { 6. } else { TOOLBAR_GAP }))
            .child(self.toolbar(tools))
            .child(
                div()
                    .when(!self.themes.gallery.search.read(tools.cx).is_empty(), |d| {
                        d.min_h(px(self.page_height(tools.window) - toolbar))
                    })
                    .child(body),
            );
        if !searching || !tools.window.last_input_was_keyboard() {
            return list;
        }
        let first_page = div()
            .absolute()
            .top_0()
            .left_0()
            .w(px(1.))
            .h(px(self.page_height(tools.window) + 1.))
            .child(crate::scroll::target(div().size_full(), true));
        list.relative().child(first_page)
    }
}
