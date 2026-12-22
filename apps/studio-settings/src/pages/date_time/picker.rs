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
    scroll: UniformListScrollHandle,
    open: bool,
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
                        page.picker.filter(zones, cx);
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
            scroll: UniformListScrollHandle::new(),
            open: false,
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
        self.found = zones.iter().map(|zone| zone.zone.clone()).collect();
        self.highlight = zones
            .iter()
            .position(|zone| Some(zone.zone.as_str()) == current)
            .unwrap_or(0);
        let below = (self.highlight + ROWS / 2).min(self.found.len().saturating_sub(1));
        self.scroll.scroll_to_item(below, ScrollStrategy::Nearest);
        window.focus(&self.search.focus_handle(cx), cx);
        cx.notify();
    }

    fn filter(&mut self, zones: &[Zone], cx: &mut Context<Settings>) {
        let text = self.search.read(cx).text().to_owned();
        self.found = search(zones, &text).into_iter().map(|zone| zone.zone.clone()).collect();
        self.highlight = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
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
        if self.open && !self.search.focus_handle(cx).is_focused(window) {
            self.hide(cx);
        }
        self.search.update(cx, |input, _| input.set_palette(p));
    }

    fn step(&mut self, key: &str, rows: usize) -> bool {
        let last = self.found.len().saturating_sub(1);
        self.highlight = match key {
            "up" => self.highlight.saturating_sub(1),
            "down" => (self.highlight + 1).min(last),
            "pageup" => self.highlight.saturating_sub(rows),
            "pagedown" => (self.highlight + rows).min(last),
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
            let settings = cx.weak_entity();
            div()
                .id("time-zones")
                .role(Role::ListBox)
                .aria_label("Time zones")
                .relative()
                .h(p.grow(ROW) * rows.min(self.found.len()) as f32)
                .child(
                    uniform_list("time-zone-rows", shown.len(), move |range, _, _| {
                        range
                            .map(|at| shown[at].render(at, at == highlight, p, settings.clone()))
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
            .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let picker = &mut this.pages.date_time.picker;
                if !event.keystroke.modifiers.modified()
                    && !picker.search.read(cx).is_composing()
                    && picker.step(&event.keystroke.key, rows)
                {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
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
            .w_full()
            .h(p.grow(ROW))
            .pl(px(9.))
            .pr(px(20.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(6.))
            .cursor_pointer()
            .text_size(p.interface.px(TEXT_LABEL))
            .when(highlighted, |row| {
                row.aria_active_descendant().bg(rgba(p.selection_bg()))
            })
            .when(!highlighted, |row| row.hover(move |s| s.bg(rgb(p.surface_elevated))))
            .child(div().w(px(14.)).flex_none().when(self.current, |mark| {
                mark.child(p.icon(crowbar_ui::Icon::Check, signal(p), 14.))
            }))
            .child(
                div()
                    .flex_none()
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
