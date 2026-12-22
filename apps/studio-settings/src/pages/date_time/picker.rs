// SPDX-License-Identifier: MIT

use crate::date_time::time_at;
use crate::layout::{self, Layout};
use crate::pages::choices::{activate, control, stacked};
use crate::pages::common::{reveal_group, tab_focus};
use crate::{Settings, scroll, theme::Palette};
use crowbar_actions::time_zone::{MAX_SEARCH_CHARS, Zone, search};
use crowbar_ui::compact::{search_field, signal};
use crowbar_ui::{TEXT_LABEL, TEXT_SUPPORTING, TextInput, TextInputEvent, TextInputStyle};
use gpui::{
    Context, Div, Entity, FocusHandle, Focusable, KeyDownEvent, Role, ScrollStrategy, Subscription,
    UniformListScrollHandle, Window, div, prelude::*, px, rgb, rgba, uniform_list,
};

const LABEL: &str = "Time zone";
const ROW: f32 = 32.;
const ROWS: usize = 8;
const SEARCH: f32 = 34.;
const GAP: f32 = 4.;

pub(super) struct Picker {
    trigger: FocusHandle,
    search: Entity<TextInput>,
    list: FocusHandle,
    scroll: UniformListScrollHandle,
    open: bool,
    place: bool,
    found: Vec<String>,
    highlight: usize,
    _search: Subscription,
}

impl Picker {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new("Search by city or country", MAX_SEARCH_CHARS, cx)
                .with_style(TextInputStyle::Bare)
                .with_line_height(20.)
                .with_text_size(13.)
                .with_aria_label("Search time zones")
        });
        let events = cx.subscribe_in(&search, window, |this: &mut Settings, _, event, window, cx| {
            let page = &mut this.pages.date_time;
            match event {
                TextInputEvent::Changed => {
                    if let Ok(zones) = &page.zones {
                        let current = page.state.value().and_then(|clock| clock.zone.zone.as_deref());
                        page.picker.filter(zones, current, cx);
                    }
                    cx.notify();
                }
                TextInputEvent::Submit => {
                    if let Some(zone) = page.picker.highlighted().map(str::to_owned) {
                        page.choose(&zone, window, cx);
                    }
                }
                TextInputEvent::Cancel => {
                    page.picker.close(window, cx);
                }
            }
        });
        Self {
            trigger: tab_focus(cx),
            search,
            list: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            open: false,
            place: false,
            found: Vec::new(),
            highlight: 0,
            _search: events,
        }
    }

    fn highlighted(&self) -> Option<&str> {
        self.found.get(self.highlight).map(String::as_str)
    }

    pub(super) fn open(
        &mut self,
        zones: &[Zone],
        current: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) {
        self.open = true;
        self.search.update(cx, TextInput::clear);
        self.filter(zones, current, cx);
        window.focus(&self.search.focus_handle(cx), cx);
        cx.notify();
    }

    /// Finds what the search asks for. An empty search highlights the zone the
    /// machine is in, and any other its first match.
    fn filter(&mut self, zones: &[Zone], current: Option<&str>, cx: &mut Context<Settings>) {
        let text = self.search.read(cx).text().to_owned();
        self.found = search(zones, &text).into_iter().map(|zone| zone.zone.clone()).collect();
        self.highlight = if text.trim().is_empty() {
            self.found
                .iter()
                .position(|zone| Some(zone.as_str()) == current)
                .unwrap_or(0)
        } else {
            0
        };
        self.place = true;
    }

    pub(super) fn follow(&mut self, zones: &[Zone]) {
        self.found.retain(|found| zones.iter().any(|zone| zone.zone == *found));
        self.highlight = self.highlight.min(self.found.len().saturating_sub(1));
    }

    pub(super) fn close(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        if !self.open {
            return false;
        }
        window.focus(&self.trigger, cx);
        self.hide(cx);
        true
    }

    pub(super) fn hide(&mut self, cx: &mut Context<Settings>) {
        if std::mem::take(&mut self.open) {
            self.found.clear();
            self.search.update(cx, TextInput::clear);
            cx.notify();
        }
    }

    pub(super) fn prepare(&mut self, p: Palette, window: &Window, cx: &mut Context<Settings>) {
        if self.open && !self.search.focus_handle(cx).is_focused(window) && !self.list.is_focused(window) {
            self.hide(cx);
        }
        if std::mem::take(&mut self.place) {
            let rows = Self::rows_that_fit(p, window);
            let first = self.highlight.saturating_sub((rows - 1) / 2);
            self.scroll.scroll_to_item_strict(first, ScrollStrategy::Top);
        }
        self.search.update(cx, |input, _| input.set_palette(p));
    }

    fn step(&mut self, key: &str, rows: usize, in_list: bool) -> bool {
        if self.found.is_empty() {
            return false;
        }
        let last = self.found.len().saturating_sub(1);
        self.highlight = match key {
            "up" => self.highlight.saturating_sub(1),
            "down" => (self.highlight + 1).min(last),
            "pageup" => self.highlight.saturating_sub(rows),
            "pagedown" => (self.highlight + rows).min(last),
            "home" if in_list => 0,
            "end" if in_list => last,
            _ => return false,
        };
        self.scroll.scroll_to_item(self.highlight, ScrollStrategy::Nearest);
        true
    }

    fn rows_that_fit(p: Palette, window: &Window) -> usize {
        let taken = if Layout::fit(window) == Layout::Sidebar {
            250.
        } else {
            Layout::PAGE_BAR + Layout::ACTIONS + f32::from(p.grow(SEARCH)) + GAP
        };
        let room = (Layout::height(window) - taken) / f32::from(p.grow(ROW));
        (room.max(1.) as usize).min(ROWS)
    }

    pub(super) fn render(&self, choice: Choice<'_>, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let Choice {
            value,
            zones,
            current,
            now,
            enabled,
        } = choice;
        let trigger = control(&self.trigger, p, window, enabled)
            .role(Role::Button)
            .aria_label(format!("{LABEL}: {value}"))
            .aria_expanded(self.open)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .justify_between()
                    .gap(px(8.))
                    .when(stacked(window), |d| d.flex_col().gap(px(1.)))
                    .child(div().font_weight(p.interface.emphasis()).child(LABEL))
                    .child(div().min_w_0().truncate().text_color(rgb(p.muted)).child(value)),
            )
            .child(layout::disclosure(p, self.open));
        let trigger = activate(trigger, enabled, cx, |this, window, cx| {
            let page = &mut this.pages.date_time;
            if !page.picker.close(window, cx) {
                page.open_picker(window, cx);
            }
            this.navigation.reveal = true;
            this.navigation.browsing = false;
            cx.notify();
        });
        let group = div().flex().flex_col().min_w_0().child(trigger);
        if !self.open {
            return group;
        }
        let rows = Self::rows_that_fit(p, window);
        let list = if self.found.is_empty() {
            div()
                .id("no-time-zones")
                .role(Role::Status)
                .aria_label("No time zone matches")
                .px(px(9.))
                .py(px(7.))
                .text_size(p.interface.px(TEXT_LABEL))
                .text_color(rgb(p.muted))
                .child("No time zone matches. Try a nearby city or the country.")
                .into_any_element()
        } else {
            let shown: Vec<Row> = self
                .found
                .iter()
                .filter_map(|name| zones.iter().find(|zone| zone.zone == *name))
                .map(|zone| Row::new(zone, now, current == Some(zone.zone.as_str())))
                .collect();
            let highlight = self.highlight;
            let in_list = self.list.is_focused(window);
            let settings = cx.weak_entity();
            div()
                .id("time-zones")
                .role(Role::ListBox)
                .aria_label("Time zones")
                .track_focus(&self.list)
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .relative()
                .h(p.grow(ROW) * rows.min(self.found.len()) as f32)
                .child(
                    uniform_list("time-zone-rows", shown.len(), move |range, _, _| {
                        range
                            .map(|at| shown[at].render(at, at == highlight, in_list, p, settings.clone()))
                            .collect()
                    })
                    .track_scroll(&self.scroll)
                    .size_full(),
                )
                .child(scroll::bar_named(
                    "time-zone-scroll",
                    &self.scroll.0.borrow().base_handle,
                    p,
                ))
                .into_any_element()
        };
        let search_and_list = div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(GAP))
            .child(search_field(&self.search, None, p, window, cx))
            .child(list);
        group
            .gap(px(GAP))
            .child(reveal_group(search_and_list, true, cx))
            .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if this.pages.date_time.press(event, rows, window, cx) {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
    }
}

impl super::DateTimePage {
    /// Takes a key pressed in the open picker. The arrow keys move the focus
    /// from the search into the list, where the highlight is, and typing moves
    /// it back. Returns whether the key was one of these.
    fn press(&mut self, event: &KeyDownEvent, rows: usize, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        let key = &event.keystroke;
        let picker = &mut self.picker;
        if key.modifiers.control || key.modifiers.alt || key.modifiers.platform || picker.search.read(cx).is_composing()
        {
            return false;
        }
        let in_list = picker.list.is_focused(window);
        if !key.modifiers.shift && picker.step(&key.key, rows, in_list) {
            window.focus(&picker.list, cx);
            return true;
        }
        if !in_list {
            return false;
        }
        if matches!(key.key.as_str(), "enter" | "space") {
            if let Some(zone) = picker.highlighted().map(str::to_owned) {
                self.choose(&zone, window, cx);
            }
            return true;
        }
        let mut text = picker.search.read(cx).text().to_owned();
        if key.key == "backspace" {
            text.pop();
        } else if let Some(typed) = key
            .key_char
            .as_deref()
            .filter(|typed| !typed.chars().any(char::is_control))
        {
            text.push_str(typed);
        } else {
            return false;
        }
        window.focus(&picker.search.focus_handle(cx), cx);
        picker.search.update(cx, |search, cx| search.set_text(text, cx));
        true
    }
}

/// What the picker shows: the zone chosen now and the ones to choose from.
pub(super) struct Choice<'a> {
    pub(super) value: String,
    pub(super) zones: &'a [Zone],
    pub(super) current: Option<&'a str>,
    pub(super) now: i64,
    pub(super) enabled: bool,
}

struct Row {
    zone: String,
    city: String,
    place: String,
    time: String,
    current: bool,
}

impl Row {
    fn new(zone: &Zone, now: i64, current: bool) -> Self {
        let place = [zone.country.as_str(), zone.region.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        Self {
            zone: zone.zone.clone(),
            city: zone.city.clone(),
            place,
            time: time_at(now, zone.utc_offset_minutes),
            current,
        }
    }

    fn render(
        &self,
        at: usize,
        highlighted: bool,
        in_list: bool,
        p: Palette,
        settings: gpui::WeakEntity<Settings>,
    ) -> gpui::AnyElement {
        let name = if self.place.is_empty() {
            self.city.clone()
        } else {
            format!("{}, {}", self.city, self.place)
        };
        let zone = self.zone.clone();
        div()
            .id(("time-zone", at))
            .role(Role::ListBoxOption)
            .aria_label(name)
            .aria_description(format!("{} now", self.time))
            .aria_selected(self.current)
            .border_2()
            .border_color(gpui::transparent_black())
            .w_full()
            .h(p.grow(ROW))
            .pl(px(7.))
            .pr(px(18.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(6.))
            .cursor_pointer()
            .text_size(p.interface.px(TEXT_LABEL))
            .when(highlighted && in_list, |row| {
                row.border_dashed().border_color(rgb(p.focus))
            })
            .when(highlighted, |row| {
                row.aria_active_descendant().bg(rgba(p.selection_bg()))
            })
            .when(!highlighted, |row| row.hover(move |s| s.bg(rgb(p.surface_elevated))))
            .child(div().w(px(14.)).flex_none().when(self.current, |mark| {
                mark.child(p.icon(crowbar_ui::Icon::Check, signal(p), 14.))
            }))
            .child(
                div()
                    .flex_shrink(1.)
                    .min_w_0()
                    .max_w(gpui::relative(0.6))
                    .truncate()
                    .font_weight(p.interface.emphasis())
                    .child(self.city.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(p.interface.px(TEXT_SUPPORTING))
                    .text_color(rgb(p.muted))
                    .child(self.place.clone()),
            )
            .child(div().flex_none().text_color(rgb(p.muted)).child(self.time.clone()))
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(move |_, window, cx| {
                let _ = settings.update(cx, |this, cx| {
                    this.pages.date_time.choose(&zone, window, cx);
                    this.navigation.reveal = true;
                });
            })
            .into_any_element()
    }
}
