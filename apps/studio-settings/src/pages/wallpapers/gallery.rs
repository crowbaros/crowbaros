// SPDX-License-Identifier: MIT
//! The gallery: filters, search and a grid that fills the window and draws only the rows in view.

use super::{
    WallpapersPage, full_text, is_cut,
    library::{Filter, Item},
};
use crate::{
    Settings,
    pages::{
        appearance::{
            grid::{FRAME, GAP, Grid},
            state::{Choice, title},
            tools::Tools,
        },
        common::{tab_focus, toggled},
    },
    scroll,
};
use crowbar_actions::appearance::{WallpaperFile, thumbnails::ThumbnailSize};
use crowbar_theme::{
    typography::TextSize,
    wallpaper::{Plain, Source},
};
use crowbar_ui::{
    ButtonLabel, FocusPool, Icon, TextInput, TextInputEvent, TextInputStyle, bind_activate,
    compact::{choice_frame, keycap, search_field, signal},
    ground_fill,
};
use gpui::{
    Context, Div, Entity, FocusHandle, Focusable, KeyDownEvent, ObjectFit, Role, Stateful, Subscription, Window,
    canvas, div, point, prelude::*, px, rgb, rgba, transparent_black,
};
use std::{cell::Cell, ops::Range, rc::Rc};

pub(super) const LABEL: f32 = 38.;
const TOOLBAR: f32 = 34.;
pub(super) const TOOLBAR_GAP: f32 = 12.;

pub(super) struct Gallery {
    pub(super) search: Entity<TextInput>,
    _searching: Subscription,
    filters: [FocusHandle; Filter::ALL.len()],
    clear: FocusHandle,
    everywhere: FocusHandle,
    add: FocusHandle,
    pub(super) cards: FocusPool<Choice>,
    pub(super) removals: FocusPool<Choice>,
    pub(super) cursor: Option<Choice>,
    pub(super) grid: Grid,
    pub(super) shown: Range<usize>,
    pub(super) aim: Rc<Cell<bool>>,
    pub(super) top: Rc<Cell<f32>>,
    pub(super) reveal: Option<Choice>,
    pub(super) held: Option<usize>,
}

impl Gallery {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new("Search wallpapers", 128, cx)
                .with_style(TextInputStyle::Bare)
                .with_line_height(20.)
                .with_text_size(13.)
                .with_aria_label("Search wallpapers")
        });
        let searching = cx.subscribe_in(&search, window, |this: &mut Settings, input, event, window, cx| {
            let page = &mut this.pages.wallpapers;
            match event {
                TextInputEvent::Changed => {
                    let query = input.read(cx).text().trim().to_owned();
                    if page.library.query != query {
                        page.library.query = query;
                        page.read_library();
                        page.gallery.cursor = None;
                        page.gallery.reveal = None;
                    }
                }
                TextInputEvent::Submit => page.accept_search(window, cx),
                TextInputEvent::Cancel => {
                    page.leave_search(window, cx);
                }
            }
            cx.notify();
        });
        Self {
            search,
            _searching: searching,
            filters: std::array::from_fn(|_| tab_focus(cx)),
            clear: tab_focus(cx),
            everywhere: tab_focus(cx),
            add: tab_focus(cx),
            cards: FocusPool::new(),
            removals: FocusPool::new(),
            cursor: None,
            grid: Grid::fit(1., None, LABEL, TextSize::DEFAULT, 0),
            shown: 0..0,
            aim: Rc::default(),
            top: Rc::new(Cell::new(400.)),
            reveal: None,
            held: None,
        }
    }

    pub(super) fn holder(&self, window: &Window) -> Option<Choice> {
        let focused = |pool: &FocusPool<Choice>| pool.focused(window).cloned();
        focused(&self.cards).or_else(|| focused(&self.removals))
    }

    pub(super) fn beside_lost(&self, window: &Window, cx: &gpui::App) -> Option<FocusHandle> {
        self.clear.is_focused(window).then(|| self.search.focus_handle(cx))
    }

    pub(super) fn filter_focus(&self, filter: Filter) -> &FocusHandle {
        &self.filters[filter as usize]
    }
}

pub(super) fn size_for(grid: &Grid, window: &Window) -> ThumbnailSize {
    ThumbnailSize::for_width((grid.scene * window.scale_factor()) as u32)
}

pub(super) fn toolbar(page: &WallpapersPage, tools: &Tools<'_, '_>) -> Div {
    let Tools { palette: p, window, cx } = *tools;
    let input = &page.gallery.search;
    let clear = (!input.read(cx).is_empty()).then(|| {
        tools.link(
            "clear-wallpaper-search",
            &page.gallery.clear,
            ButtonLabel::icon(Icon::Close, "Clear search"),
            true,
            |this, window, cx| {
                this.pages.wallpapers.leave_search(window, cx);
            },
        )
    });
    let narrow = tools.width() < p.text_size().grow(720.);
    let searching = input.focus_handle(cx).is_focused(window);
    let idle = clear.is_none() && !searching;
    let search = scroll::target(search_field(input, clear, p, window, cx), searching)
        .when(idle && tools.width() >= 480., |field| {
            field.child(keycap("Ctrl+F", p).mr_1())
        })
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            if !event.keystroke.modifiers.modified() && event.keystroke.key == "down" {
                cx.stop_propagation();
                let page = &mut this.pages.wallpapers;
                page.focus_card(page.cursor(), window, cx);
            }
        }));
    let add = tools
        .link(
            "add-wallpapers",
            &page.gallery.add,
            ButtonLabel::leading(Icon::Plus, "Add images…"),
            true,
            |this, _, cx| this.pages.wallpapers.choose_files(cx),
        )
        .aria_keyshortcuts("Control+O")
        .flex_none();
    let count = page.library.results().len();
    let roomy = tools.width() >= p.text_size().grow(840.);
    let counted = (roomy && page.appearance.state.wallpapers().is_some()).then(|| {
        let label = if count == 1 {
            "1 wallpaper".to_owned()
        } else {
            format!("{count} wallpapers")
        };
        tools.status("wallpaper-count", label, p.muted)
    });
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(TOOLBAR_GAP))
        .gap_y(px(8.))
        .min_h(p.grow(TOOLBAR))
        .child(filters(page, tools))
        .children(counted)
        .when(!narrow, |row| row.child(div().flex_1()))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .when(narrow, gpui::Styled::w_full)
                .child(if narrow {
                    search.flex_1()
                } else {
                    search.w(p.grow(232.))
                })
                .child(add),
        )
}

fn filters(page: &WallpapersPage, tools: &Tools<'_, '_>) -> Stateful<Div> {
    let current = page.library.filter;
    div()
        .id("wallpaper-filters")
        .role(Role::RadioGroup)
        .aria_label("Show wallpapers")
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(2.))
        .on_key_down(tools.cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            let place = current as usize;
            let next = match event.keystroke.key.as_str() {
                _ if event.keystroke.modifiers.modified() => return,
                "left" => place.saturating_sub(1),
                "right" => (place + 1).min(Filter::ALL.len() - 1),
                _ => return,
            };
            cx.stop_propagation();
            this.pages.wallpapers.choose_filter(Filter::ALL[next], window, cx);
        }))
        .children(Filter::ALL.map(|filter| {
            let (id, name) = match filter {
                Filter::All => ("wallpapers-all", "All wallpapers"),
                Filter::Theme => ("wallpapers-theme", "Wallpapers of the current theme"),
                Filter::Generated => ("wallpapers-generated", "Generated wallpapers"),
                Filter::Added => ("wallpapers-added", "My images"),
            };
            tools.chip(
                id,
                page.gallery.filter_focus(filter),
                (filter.label(), name),
                filter == current,
                move |this, window, cx| this.pages.wallpapers.choose_filter(filter, window, cx),
            )
        }))
}

fn nothing_shown(page: &WallpapersPage, tools: &Tools<'_, '_>) -> Stateful<Div> {
    let p = tools.palette;
    let query = &page.library.query;
    let (title, detail) = if page.appearance.state.wallpapers().is_none() {
        ("Loading wallpapers…".to_owned(), "")
    } else if !query.is_empty() {
        let title = match page.library.filter {
            Filter::All => format!("No wallpapers match “{query}”."),
            Filter::Theme => format!("No wallpapers of the current theme match “{query}”."),
            Filter::Generated => format!("No generated wallpapers match “{query}”."),
            Filter::Added => format!("None of your images match “{query}”."),
        };
        (title, "")
    } else {
        match page.library.filter {
            Filter::Generated => (
                "Nothing generated yet.".into(),
                "Describe a wallpaper above. The pictures the Agent makes are kept here.",
            ),
            Filter::Added => (
                "No images of your own yet.".into(),
                "Drop images on this page or choose Add images. Copies are kept in Pictures, in the Wallpapers folder.",
            ),
            Filter::All | Filter::Theme => ("No wallpapers yet.".into(), ""),
        }
    };
    let everywhere = (!query.is_empty() && page.library.matches_elsewhere()).then(|| {
        tools.link(
            "search-everywhere",
            &page.gallery.everywhere,
            "Look in all wallpapers",
            true,
            |this, window, cx| {
                this.pages.wallpapers.choose_filter(Filter::All, window, cx);
            },
        )
    });
    div()
        .id("no-wallpapers")
        .role(Role::Status)
        .aria_label(format!("{title} {detail}").trim().to_owned())
        .py(px(32.))
        .flex()
        .flex_col()
        .items_start()
        .gap(px(4.))
        .child(div().font_weight(p.interface.emphasis()).child(title))
        .when(!detail.is_empty(), |empty| {
            empty.child(
                div()
                    .text_size(p.interface.px(13.))
                    .text_color(rgb(p.muted))
                    .max_w(p.grow(480.))
                    .child(detail),
            )
        })
        .children(everywhere.map(|button| button.mt(px(8.))))
}

pub(super) fn gallery(page: &WallpapersPage, tools: &Tools<'_, '_>) -> Stateful<Div> {
    if page.library.results().is_empty() {
        return nothing_shown(page, tools);
    }
    let grid = page.gallery.grid;
    let (top, scroll, aim) = (page.gallery.top.clone(), page.scroll.clone(), page.gallery.aim.clone());
    let above = f32::from(tools.palette.grow(TOOLBAR)) + 2. * TOOLBAR_GAP;
    let drawn = page.gallery.shown.clone();
    let measure = canvas(
        move |bounds, window, cx| {
            let start = f32::from(bounds.top() - scroll.bounds().top() - scroll.offset().y);
            top.set(start);
            if aim.take() {
                scroll.set_offset(point(px(0.), px((above - start).min(0.))));
            }
            let seen = -f32::from(scroll.offset().y) - start;
            let needed = grid.between(seen, seen + f32::from(scroll.bounds().size.height), 0);
            if needed.start < drawn.start || needed.end > drawn.end {
                window.defer(cx, |window, _| window.refresh());
            }
        },
        |_, (), _, _| (),
    )
    .absolute()
    .size_full();
    let results = page.library.results();
    let chosen = page
        .appearance
        .state
        .in_use(page.target())
        .and_then(|choice| page.position(&choice));
    let cursor = page.cursor();
    let mut cards = div()
        .id("wallpapers")
        .role(Role::RadioGroup)
        .aria_label("Wallpapers")
        .relative()
        .ml(px(-FRAME))
        .w(px(grid.columns as f32 * (grid.width + GAP) - GAP))
        .h(px(grid.total_height()))
        .child(measure);
    for index in page.drawn() {
        let (x, y) = grid.origin(index);
        let place = Place {
            index,
            chosen: chosen == Some(index),
            current: cursor == index,
        };
        let card = card(page, results[index], place, tools)
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(grid.width))
            .h(px(grid.height));
        cards = cards.child(card);
    }
    cards
}

#[derive(Clone, Copy)]
struct Place {
    index: usize,
    chosen: bool,
    current: bool,
}

fn card(page: &WallpapersPage, item: Item, place: Place, tools: &Tools<'_, '_>) -> Stateful<Div> {
    let Place { index, chosen, current } = place;
    let Tools { palette: p, window, cx } = *tools;
    let grid = page.gallery.grid;
    let choice = page.choice(item);
    let file = page.file(item);
    let (name, detail) = match item {
        Item::Plain(kind) => (kind.label().to_owned(), "From the theme's colors".to_owned()),
        Item::Picture(_) => file.map_or_default(|file| (title(file.source()), file.origin())),
    };
    let themes = file.map_or_default(|file| file.themes.join(", "));
    let room = grid.width - 2. * FRAME - 4. - if chosen { 26. } else { 0. };
    let cut = file.is_some_and(|file| file.themes.len() > 2)
        || is_cut(&name, 13., p.interface.emphasis(), room, tools)
        || is_cut(&detail, 12., p.interface.font().weight, room, tools);
    let full = cut.then(|| full_text(&name, if themes.is_empty() { &detail } else { &themes }, p));
    let focus = choice
        .as_ref()
        .and_then(|choice| page.gallery.cards.get(choice))
        .cloned();
    let focused = focus.as_ref().is_some_and(|focus| focus.is_focused(window));
    let own = file.and_then(WallpaperFile::own);
    let removal = own.zip(choice.as_ref().and_then(|choice| page.gallery.removals.get(choice)));
    let asked = own.is_some_and(|own| page.removal.as_ref() == Some(own));
    let ring = asked || focused && window.last_input_was_keyboard();
    let tile = div()
        .id(("wallpaper", index))
        .group("wallpaper")
        .role(Role::RadioButton)
        .aria_label(format!("Wallpaper: {name}"))
        .aria_description(if themes.is_empty() { detail.clone() } else { themes })
        .when_some(full, gpui::StatefulInteractiveElement::tooltip)
        .aria_toggled(toggled(chosen))
        .aria_position_in_set(index + 1)
        .aria_size_of_set(grid.count)
        .when_some(focus, |tile, focus| tile.track_focus(&focus.tab_stop(current)))
        .p(px(FRAME - 2.))
        .rounded(px(10.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .cursor_pointer()
        .hover(move |tile| tile.bg(rgb(p.surface_elevated)));
    let tile = scroll::target(choice_frame(tile, p, chosen, ring), focused)
        .child(artwork(page, item, tools))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .h(p.grow(LABEL))
                .min_w_0()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_size(p.interface.px(13.))
                                .line_height(p.interface.line(18.))
                                .font_weight(p.interface.emphasis())
                                .child(name),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(p.interface.px(12.))
                                .line_height(p.interface.line(16.))
                                .text_color(rgb(p.muted))
                                .child(detail),
                        ),
                )
                .when_some(removal, |row, (source, focus)| {
                    let shown = focused || focus.is_focused(window);
                    let focus = focus.clone().tab_stop(current);
                    row.child(remove_button(index, source, &focus, shown, tools))
                })
                .when(chosen, |row| row.child(p.icon(Icon::Check, signal(p), 15.).flex_none())),
        )
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            if event.keystroke.modifiers.modified() {
                return;
            }
            let page = &mut this.pages.wallpapers;
            let key = event.keystroke.key.as_str();
            if key == "delete" {
                cx.stop_propagation();
                page.ask_to_remove(index, window, cx);
                return;
            }
            let height = page.page_height(window);
            if let Some(next) = page.gallery.grid.step(index, key, height) {
                cx.stop_propagation();
                this.navigation.browsing = false;
                this.navigation.reveal = true;
                this.pages.wallpapers.focus_card(next, window, cx);
            }
        }));
    let settings = cx.weak_entity();
    bind_activate(tile, true, move |window, cx| {
        let _ = settings.update(cx, |this, cx| this.pages.wallpapers.choose(index, window, cx));
    })
}

fn remove_button(index: usize, source: &Source, focus: &FocusHandle, shown: bool, tools: &Tools<'_, '_>) -> Div {
    let p = tools.palette;
    let button = tools
        .link(
            ("remove-wallpaper", index),
            focus,
            ButtonLabel::icon(Icon::Trash, format!("Remove {}", title(source))),
            true,
            move |this, window, cx| {
                this.pages.wallpapers.ask_to_remove(index, window, cx);
                cx.stop_propagation();
            },
        )
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .size(p.grow(26.))
        .px_0()
        .bg(transparent_black());
    div()
        .flex_none()
        .when(!shown, |place| {
            place.invisible().group_hover("wallpaper", gpui::Styled::visible)
        })
        .child(button)
}

fn artwork(page: &WallpapersPage, item: Item, tools: &Tools<'_, '_>) -> Div {
    let Tools { palette: p, window, .. } = *tools;
    let grid = page.gallery.grid;
    let state = &page.appearance.state;
    let frame = div()
        .w_full()
        .h(px(grid.scene * 9. / 16.))
        .flex_none()
        .rounded(px(6.))
        .overflow_hidden()
        .relative();
    let edge = div()
        .absolute()
        .inset_0()
        .rounded(px(6.))
        .border_1()
        .border_color(rgba((p.text << 8) | 0x24));
    let index = match item {
        Item::Plain(kind) => return frame.bg(ground_fill(kind.ground(&state.colors().colors))).child(edge),
        Item::Picture(index) => index,
    };
    let Some(listed) = state.wallpapers().and_then(|listed| listed.get(index)) else {
        return frame;
    };
    let size = size_for(&grid, window);
    let shown = page.appearance.pictures.shown(&listed.picture, size);
    let palette = listed
        .file
        .places
        .iter()
        .filter(|_| shown.as_ref().is_none_or(|shown| shown.opacity < 1.))
        .find_map(|place| state.theme_colors(place));
    let missing = page.appearance.pictures.missing(&listed.picture, size);
    frame
        .map(|frame| match palette {
            Some(colors) => frame.bg(ground_fill(Plain::Gradient.ground(&colors))),
            None => frame.bg(rgb(p.surface)),
        })
        .when(missing, |frame| {
            frame.flex().items_center().justify_center().child(
                div()
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(p.muted))
                    .child("Unavailable"),
            )
        })
        .children(shown.map(|shown| {
            gpui::img(shown.image)
                .absolute()
                .inset_0()
                .size_full()
                .rounded(px(6.))
                .object_fit(ObjectFit::Cover)
                .opacity(shown.opacity)
        }))
        .child(edge)
}
