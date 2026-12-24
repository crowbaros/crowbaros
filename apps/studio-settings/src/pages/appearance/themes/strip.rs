// SPDX-License-Identifier: MIT

use super::{AppearancePage, AppearanceState, Hint, Tools, artwork_label, tab_focus, toggled};
use crate::{Settings, pages::appearance::state::PictureFile};
use crowbar_actions::appearance::thumbnails::ThumbnailSize;
use crowbar_ui::{
    Icon,
    compact::{choice_frame, signal},
};
use gpui::{Context, Div, FocusHandle, KeyDownEvent, ObjectFit, Role, Stateful, Window, div, prelude::*, px, rgb};
use std::ops::Range;

pub(super) const FRAME: f32 = 4.;
pub(super) const GAP: f32 = 8.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tile {
    Own,
    Background(usize),
    Builtin,
}

pub(super) struct Strip {
    choices: Vec<FocusHandle>,
    more: FocusHandle,
    cursor: usize,
    expanded: bool,
    theme: Option<String>,
}

pub(super) fn tiles(state: &AppearanceState) -> Vec<Tile> {
    let count = state.theme().map_or(0, |theme| theme.backgrounds.len());
    let own = state.pinned().then_some(Tile::Own);
    let builtin = (count == 0).then_some(Tile::Builtin);
    own.into_iter()
        .chain((0..count).map(Tile::Background))
        .chain(builtin)
        .collect()
}

fn selected(state: &AppearanceState, tiles: &[Tile]) -> Option<usize> {
    let tile = if state.pinned() {
        Tile::Own
    } else if let Some(name) = state.selected_background() {
        let listed = &state.theme()?.backgrounds;
        Tile::Background(listed.iter().position(|entry| entry == name)?)
    } else {
        Tile::Builtin
    };
    tiles.iter().position(|entry| *entry == tile)
}

fn in_view(count: usize, room: usize, selected: Option<usize>, expanded: bool) -> Range<usize> {
    if expanded || count <= room {
        return 0..count;
    }
    let shown = room.saturating_sub(1).max(1);
    let first = selected.map_or(0, |index| (index + 1).saturating_sub(shown));
    first..first + shown
}

impl Strip {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            choices: Vec::new(),
            more: tab_focus(cx),
            cursor: 0,
            expanded: false,
            theme: None,
        }
    }

    fn focused(&self, window: &Window) -> Option<usize> {
        self.choices.iter().position(|handle| handle.is_focused(window))
    }

    pub(super) fn prepare(&mut self, state: &AppearanceState, window: &mut Window, cx: &mut Context<Settings>) {
        let theme = state.theme().map(|theme| theme.id.clone());
        let tiles = tiles(state);
        let selected = selected(state, &tiles);
        if self.theme != theme {
            self.theme = theme;
            self.expanded = false;
        }
        let focused = self.focused(window);
        self.choices
            .resize_with(tiles.len().max(self.choices.len()), || tab_focus(cx));
        if focused.is_none() {
            self.cursor = selected.unwrap_or(0);
        }
        self.cursor = self.cursor.min(tiles.len() - 1);
        if focused.is_some_and(|index| index != self.cursor) {
            window.focus(&self.choices[self.cursor], cx);
        }
    }
}

impl AppearancePage {
    pub(super) fn strip_range(&self, room: usize) -> Range<usize> {
        let tiles = tiles(&self.state);
        let strip = &self.themes.strip;
        in_view(tiles.len(), room, selected(&self.state, &tiles), strip.expanded)
    }

    fn tile_file(&self, tile: Tile) -> Option<&PictureFile> {
        match tile {
            Tile::Own => self.state.picture_file(),
            Tile::Background(index) => self.state.entry_on_show()?.pictures.get(index)?.as_ref(),
            Tile::Builtin => (!self.state.pinned()).then(|| self.state.picture_file()).flatten(),
        }
    }

    pub(super) fn strip_files(&self, room: usize) -> impl Iterator<Item = &PictureFile> {
        let tiles = tiles(&self.state);
        self.strip_range(room)
            .filter_map(move |index| tiles.get(index).copied())
            .filter_map(|tile| self.tile_file(tile))
    }

    pub(super) fn focus_strip(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        if let Some(handle) = self.themes.strip.choices.get(self.themes.strip.cursor) {
            window.focus(handle, cx);
            cx.notify();
        }
    }

    fn choose_tile(&mut self, index: usize, window: &mut Window, cx: &mut Context<Settings>) {
        let tiles = tiles(&self.state);
        let Some(tile) = tiles.get(index) else { return };
        self.themes.strip.cursor = index;
        window.focus(&self.themes.strip.choices[index], cx);
        let chosen = match *tile {
            Tile::Own => false,
            Tile::Background(index) => self.state.choose_background(index),
            Tile::Builtin => self.state.follow_theme(),
        };
        if chosen {
            self.themes.strip.cursor -= usize::from(tiles[0] == Tile::Own);
            window.focus(&self.themes.strip.choices[self.themes.strip.cursor], cx);
            self.send(cx);
        }
        cx.notify();
    }

    fn move_in_strip(&mut self, key: &str, room: usize, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        let range = self.strip_range(room);
        let strip = &mut self.themes.strip;
        let last = range.end - 1;
        strip.cursor = match key {
            "left" => strip.cursor.saturating_sub(1).max(range.start),
            "right" => (strip.cursor + 1).min(last),
            "home" => range.start,
            "end" => last,
            "down" => {
                self.focus_card(window, cx);
                return true;
            }
            _ => return false,
        };
        self.focus_strip(window, cx);
        true
    }

    fn tile_name(&self, tile: Tile) -> String {
        match tile {
            Tile::Own => super::picture_name(&self.state),
            Tile::Builtin => self.state.saved().builtin_wallpaper().label().into(),
            Tile::Background(index) => {
                let entry = self.state.entry_on_show();
                let name = entry.and_then(|entry| entry.theme().backgrounds.get(index));
                artwork_label(entry, name.map_or("", String::as_str))
            }
        }
    }

    fn tile(&self, index: usize, tile: Tile, width: f32, chosen: bool, tools: &Tools<'_, '_>) -> Stateful<Div> {
        let Tools { palette: p, window, cx } = *tools;
        let strip = &self.themes.strip;
        let focus = strip.choices[index].clone().tab_stop(index == strip.cursor);
        let focused = focus.is_focused(window);
        let name = self.tile_name(tile);
        let size = ThumbnailSize::for_width((width * window.scale_factor()) as u32);
        let file = self.tile_file(tile);
        let image = file.and_then(|file| self.themes.pictures.image(file, size));
        let missing = match (tile, file) {
            (Tile::Background(_), None) => true,
            (_, Some(file)) => self.themes.pictures.missing(file, size),
            _ => false,
        };
        let hint = match tile {
            Tile::Own => format!("{name}, kept across themes"),
            Tile::Background(_) | Tile::Builtin => name.clone(),
        };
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
                .id(("wallpaper", index))
                .role(Role::RadioButton)
                .aria_label(format!("Wallpaper: {name}"))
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
        .on_click(cx.listener(move |this, _, window, cx| this.pages.appearance.choose_tile(index, window, cx)))
        .child(picture)
    }

    pub(super) fn wallpapers(&self, width: f32, room: usize, tools: &Tools<'_, '_>) -> Stateful<Div> {
        let cx = tools.cx;
        let tiles = tiles(&self.state);
        let chosen = selected(&self.state, &tiles);
        let range = self.strip_range(room);
        let hidden = tiles.len() - range.len();
        let folds = tiles.len() > room;
        let expanded = self.themes.strip.expanded;
        div()
            .id("theme-wallpapers")
            .role(Role::RadioGroup)
            .aria_label("Wallpapers of this theme")
            .ml(px(-FRAME))
            .flex()
            .flex_wrap()
            .gap(px(GAP))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let page = &mut this.pages.appearance;
                if !event.keystroke.modifiers.modified()
                    && page.themes.strip.focused(window).is_some()
                    && page.move_in_strip(&event.keystroke.key, room, window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .children(range.map(|index| self.tile(index, tiles[index], width, chosen == Some(index), tools)))
            .when(folds, |d| {
                let label = if expanded {
                    "Show fewer wallpapers".to_owned()
                } else if hidden == 1 {
                    "Show 1 more wallpaper".to_owned()
                } else {
                    format!("Show {hidden} more wallpapers")
                };
                d.child(
                    tools
                        .link(
                            "more-wallpapers",
                            &self.themes.strip.more,
                            if expanded {
                                "Fewer".to_owned()
                            } else {
                                format!("+{hidden}")
                            },
                            true,
                            |this, _, cx| {
                                this.pages.appearance.themes.strip.expanded ^= true;
                                cx.notify();
                            },
                        )
                        .aria_label(label)
                        .aria_expanded(expanded)
                        .m(px(FRAME))
                        .w(px(width))
                        .h(px(width * 9. / 16.))
                        .rounded(px(6.)),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::in_view;

    #[test]
    fn a_short_strip_always_holds_the_chosen_wallpaper() {
        for count in 1..=17 {
            for room in 1..=8 {
                assert_eq!(in_view(count, room, None, true), 0..count);
                for selected in (0..count).map(Some).chain([None]) {
                    let range = in_view(count, room, selected, false);
                    assert!(
                        range.end <= count && !range.is_empty(),
                        "{count} {room} {selected:?} {range:?}"
                    );
                    assert!(selected.is_none_or(|index| range.contains(&index)));
                    assert!(range.len() == count || range.len() < room.max(2));
                }
            }
        }
    }
}
