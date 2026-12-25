// SPDX-License-Identifier: MIT

use super::{AppearancePage, AppearanceState, Hint, Tools, tab_focus, toggled};
use crate::{
    Settings,
    pages::appearance::state::{PictureFile, title},
};
use crowbar_actions::appearance::thumbnails::ThumbnailSize;
use crowbar_theme::wallpaper::Source;
use crowbar_ui::{
    Icon,
    compact::{choice_frame, signal},
    ground_fill,
};
use gpui::{
    ClickEvent, Context, Div, FocusHandle, KeyDownEvent, ObjectFit, Role, Stateful, Window, div, prelude::*, px, rgb,
};
use std::{collections::HashMap, ops::Range};

pub(super) const FRAME: f32 = 4.;
pub(super) const GAP: f32 = 8.;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Tile {
    Kept,
    Background(String),
    Builtin,
}

pub(super) struct Strip {
    tiles: Vec<Tile>,
    choices: HashMap<Tile, FocusHandle>,
    more: FocusHandle,
    cursor: usize,
    first: Option<Tile>,
    range: Range<usize>,
    expanded: bool,
    theme: Option<String>,
}

fn tiles(state: &AppearanceState) -> Vec<Tile> {
    let Some(theme) = state.theme() else {
        return vec![Tile::Kept];
    };
    let builtin = theme.backgrounds.is_empty().then_some(Tile::Builtin);
    let mut tiles: Vec<_> = theme.backgrounds.iter().cloned().map(Tile::Background).collect();
    tiles.extend(builtin);
    if !tiles.contains(&on_show(state)) {
        tiles.insert(0, Tile::Kept);
    }
    tiles
}

fn on_show(state: &AppearanceState) -> Tile {
    match state.selected_background() {
        Some(name) => Tile::Background(name),
        None if state.shows_own_wallpaper() => Tile::Builtin,
        None => Tile::Kept,
    }
}

fn selected(state: &AppearanceState, tiles: &[Tile]) -> usize {
    let tile = on_show(state);
    tiles.iter().position(|entry| *entry == tile).unwrap_or(0)
}

fn in_view(count: usize, room: usize, selected: usize, first: usize) -> Range<usize> {
    let first = first.min(count.saturating_sub(room));
    let first = first.clamp((selected + 1).saturating_sub(room), selected);
    first..count.min(first + room)
}

fn step(place: usize, key: &str, count: usize, columns: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let next = match key {
        "left" => place.saturating_sub(1),
        "right" => (place + 1).min(last),
        "home" => 0,
        "end" => last,
        "up" if place >= columns => place - columns,
        "down" if place / columns < last / columns => (place + columns).min(last),
        _ => return None,
    };
    Some(next)
}

impl Strip {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            tiles: Vec::new(),
            choices: HashMap::new(),
            more: tab_focus(cx),
            cursor: 0,
            first: None,
            range: 0..0,
            expanded: false,
            theme: None,
        }
    }

    fn focused(&self, window: &Window) -> Option<&Tile> {
        let (tile, _) = self.choices.iter().find(|(_, handle)| handle.is_focused(window))?;
        Some(tile)
    }

    pub(super) fn prepare(
        &mut self,
        state: &AppearanceState,
        room: usize,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) {
        let theme = state.theme().map(|theme| theme.id.clone());
        let tiles = tiles(state);
        let selected = selected(state, &tiles);
        if self.theme != theme {
            self.theme = theme;
            self.expanded = false;
            self.first = None;
        }
        for tile in &tiles {
            if !self.choices.contains_key(tile) {
                self.choices.insert(tile.clone(), tab_focus(cx));
            }
        }
        let place = |tile: &Tile| tiles.iter().position(|entry| entry == tile);
        self.range = if self.expanded {
            0..tiles.len()
        } else {
            let first = self.first.as_ref().and_then(place).unwrap_or(0);
            in_view(tiles.len(), room, selected, first)
        };
        if !self.expanded {
            self.first = tiles.get(self.range.start).cloned();
        }
        let focused = self.focused(window).cloned();
        let cursor = match &focused {
            Some(tile) => place(tile).unwrap_or(selected),
            None => selected,
        };
        self.cursor = cursor.clamp(self.range.start, self.range.end - 1);
        self.tiles = tiles;
        if focused.is_some_and(|tile| self.tiles[self.cursor] != tile) {
            window.focus(&self.choices[&self.tiles[self.cursor]], cx);
        }
    }
}

impl AppearancePage {
    fn tile_file(&self, tile: &Tile) -> Option<&PictureFile> {
        match tile {
            Tile::Kept => self.state.picture_file(),
            Tile::Background(name) => self.state.entry_on_show()?.picture(name),
            Tile::Builtin => self
                .state
                .shows_own_wallpaper()
                .then(|| self.state.picture_file())
                .flatten(),
        }
    }

    pub(super) fn strip_files(&self) -> impl Iterator<Item = &PictureFile> {
        let strip = &self.themes.strip;
        strip.tiles[strip.range.clone()]
            .iter()
            .filter_map(|tile| self.tile_file(tile))
    }

    pub(super) fn focus_strip(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        let strip = &self.themes.strip;
        if let Some(tile) = strip.tiles.get(strip.cursor) {
            window.focus(&strip.choices[tile], cx);
            cx.notify();
        }
    }

    fn choose_tile(&mut self, theme: Option<&str>, tile: &Tile, window: &mut Window, cx: &mut Context<Settings>) {
        window.focus(&self.themes.strip.choices[tile], cx);
        let chosen = match (tile, theme) {
            (Tile::Background(name), Some(theme)) => self.state.choose_background(theme, name),
            (Tile::Builtin, Some(theme)) => self.state.follow_theme(theme),
            _ => false,
        };
        if chosen {
            self.send(cx);
        }
        cx.notify();
    }

    fn move_in_strip(&mut self, key: &str, room: usize, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        let strip = &mut self.themes.strip;
        let range = strip.range.clone();
        if let Some(next) = step(strip.cursor.saturating_sub(range.start), key, range.len(), room) {
            strip.cursor = range.start + next;
            self.focus_strip(window, cx);
        } else if key == "down" {
            self.focus_card(window, cx);
        } else {
            return false;
        }
        true
    }

    fn tile_name(&self, tile: &Tile) -> String {
        match tile {
            Tile::Kept => self.state.wallpaper_name(),
            Tile::Builtin => self.state.builtin().into(),
            Tile::Background(file) => title(&Source::Theme {
                id: self.themes.strip.theme.clone().unwrap_or_default(),
                file: file.clone(),
            }),
        }
    }

    fn tile(&self, index: usize, width: f32, chosen: bool, tools: &Tools<'_, '_>) -> Stateful<Div> {
        let Tools { palette: p, window, cx } = *tools;
        let strip = &self.themes.strip;
        let tile = &strip.tiles[index];
        let focus = strip.choices[tile].clone().tab_stop(index == strip.cursor);
        let focused = focus.is_focused(window);
        let name = self.tile_name(tile);
        let size = ThumbnailSize::for_width((width * window.scale_factor()) as u32);
        let file = self.tile_file(tile);
        let image = file.and_then(|file| self.pictures.image(file, size));
        let missing = match (tile, file) {
            (Tile::Background(_), None) => true,
            (_, Some(file)) => self.pictures.missing(file, size),
            _ => false,
        };
        let setup = self.state.setup();
        let kept = chosen && setup.keep;
        let plain = setup.plain.filter(|_| *tile == Tile::Kept);
        let ground = plain.map(|plain| ground_fill(plain.ground(&self.state.colors().colors)));
        let hint = if kept {
            format!("{name}, kept across themes")
        } else {
            name.clone()
        };
        let state = match (kept, missing) {
            (true, true) => Some("Kept across themes · Unavailable"),
            (true, false) => Some("Kept across themes"),
            (false, true) => Some("Unavailable"),
            (false, false) => None,
        };
        let id = match tile {
            Tile::Kept => "wallpaper".to_owned(),
            Tile::Builtin => "wallpaper/built-in".to_owned(),
            Tile::Background(name) => format!("wallpaper-{name}"),
        };
        let (theme, choice) = (strip.theme.clone(), tile.clone());
        let picture = div()
            .relative()
            .w(px(width))
            .h(px(width * 9. / 16.))
            .rounded(px(6.))
            .overflow_hidden()
            .bg(rgb(p.surface))
            .border_1()
            .border_color(gpui::rgba((p.text << 8) | 0x24))
            .flex()
            .items_center()
            .justify_center()
            .text_size(p.interface.px(11.))
            .text_color(rgb(p.muted))
            .when_some(ground, gpui::Styled::bg)
            .when(missing, |d| d.child("Unavailable"))
            .when_some(image, |d, image| {
                d.child(
                    image
                        .absolute()
                        .inset_0()
                        .size_full()
                        .rounded(px(5.))
                        .object_fit(ObjectFit::Cover),
                )
            })
            .when(chosen, |d| {
                d.child(
                    div()
                        .absolute()
                        .right(px(5.))
                        .bottom(px(5.))
                        .size(px(18.))
                        .rounded_full()
                        .bg(rgb(p.canvas))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(p.icon(Icon::Check, signal(p), 12.)),
                )
            });
        choice_frame(
            div()
                .id(id)
                .role(Role::RadioButton)
                .aria_label(format!("Wallpaper: {name}"))
                .when_some(state, gpui::StatefulInteractiveElement::aria_description)
                .aria_position_in_set(index + 1)
                .aria_size_of_set(strip.tiles.len())
                .aria_toggled(toggled(chosen))
                .track_focus(&focus)
                .map(|d| crate::scroll::target(d, focused))
                .flex_none()
                .p(px(FRAME - 2.))
                .rounded(px(9.)),
            p,
            chosen,
            focused && window.last_input_was_keyboard(),
        )
        .cursor_pointer()
        .hover(move |s| s.bg(rgb(p.surface_elevated)))
        .tooltip(move |_, cx| cx.new(|_| Hint(hint.clone().into(), p)).into())
        .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
            if click.click_count() < 2 {
                let page = &mut this.pages.wallpapers.appearance;
                page.choose_tile(theme.as_deref(), &choice, window, cx);
            }
        }))
        .child(picture)
    }

    pub(super) fn more_wallpapers(&self, room: usize, tools: &Tools<'_, '_>) -> Option<Stateful<Div>> {
        let count = self.themes.strip.tiles.len();
        let expanded = self.themes.strip.expanded;
        let short = tools.width() < tools.palette.text_size().grow(420.);
        let (label, name) = match (expanded, short) {
            (true, true) => ("Fewer".to_owned(), "Show fewer wallpapers".to_owned()),
            (true, false) => ("Show fewer".to_owned(), "Show fewer wallpapers".to_owned()),
            (false, true) => (format!("All {count}"), format!("Show all {count} wallpapers")),
            (false, false) => (format!("Show all {count}"), format!("Show all {count} wallpapers")),
        };
        (count > room).then(|| {
            tools
                .link(
                    "more-wallpapers",
                    &self.themes.strip.more,
                    label,
                    true,
                    |this, _, cx| {
                        this.pages.wallpapers.appearance.themes.strip.expanded ^= true;
                        cx.notify();
                    },
                )
                .aria_label(name)
                .aria_expanded(expanded)
        })
    }

    pub(in super::super) fn keep_focus_in_header(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        if self.themes.strip.more.is_focused(window) {
            self.focus_strip(window, cx);
        } else if self.themes.apply_edits.is_focused(window) && self.customizable() {
            window.focus(self.themes.studio.focus(), cx);
        } else {
            return false;
        }
        true
    }

    pub(super) fn wallpapers(&self, width: f32, room: usize, tools: &Tools<'_, '_>) -> Stateful<Div> {
        let cx = tools.cx;
        let strip = &self.themes.strip;
        let chosen = selected(&self.state, &strip.tiles);
        let shown: Vec<_> = strip.range.clone().collect();
        let tile = |&index: &usize| self.tile(index, width, chosen == index, tools);
        div()
            .id("theme-wallpapers")
            .role(Role::RadioGroup)
            .aria_label("Wallpapers of this theme")
            .m(px(-FRAME))
            .mt_0()
            .flex()
            .flex_col()
            .gap(px(GAP))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let page = &mut this.pages.wallpapers.appearance;
                if !event.keystroke.modifiers.modified()
                    && page.themes.strip.focused(window).is_some()
                    && page.move_in_strip(&event.keystroke.key, room, window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .children(shown.chunks(room).map(|row| {
                div()
                    .flex()
                    .gap(px(GAP))
                    .when(row.len() == room, gpui::Styled::justify_between)
                    .children(row.iter().map(tile))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn a_short_strip_moves_only_as_far_as_the_chosen_wallpaper_needs(
            (count, selected, first) in (1_usize..18).prop_flat_map(|count| {
                (Just(count), 0..count, 0_usize..20)
            }),
            room in 1_usize..9,
        ) {
            let range = in_view(count, room, selected, first);
            prop_assert_eq!(range.len(), count.min(room));
            prop_assert!(range.end <= count);
            prop_assert!(range.contains(&selected));
            for clicked in range.clone() {
                prop_assert_eq!(in_view(count, room, clicked, range.start), range.clone());
            }
        }

        #[test]
        fn arrows_reach_every_wallpaper_and_leave_only_from_the_first_and_last_row(
            (count, place) in (1_usize..18).prop_flat_map(|count| (Just(count), 0..count)),
            columns in 1_usize..9,
        ) {
            let rows = (count - 1) / columns;
            let row = place / columns;
            for key in ["left", "right", "up", "down", "home", "end"] {
                let next = step(place, key, count, columns);
                prop_assert!(next.is_none_or(|next| next < count));
                let leaves = (key == "up" && row == 0) || (key == "down" && row == rows);
                prop_assert_eq!(next.is_none(), leaves, "{} from {}", key, place);
            }
            if let Some(next) = step(place, "down", count, columns) {
                prop_assert_eq!(next / columns, row + 1);
                prop_assert!(next % columns == place % columns || next == count - 1);
            }
            prop_assert_eq!(step(place, "tab", count, columns), None);
        }
    }
}
