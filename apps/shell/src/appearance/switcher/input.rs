// SPDX-License-Identifier: MIT

use super::{Choice, Filter, Operation, SwitcherControl as Control, ThemeSwitcher, browse::TONES};
use crate::model::Popover;
use crowbar_theme::Appearance;
use gpui::{Context, Focusable, KeyDownEvent, ScrollEvent, Window, px};

enum Step {
    First,
    Last,
    Next,
    Previous,
}

impl Step {
    fn index(self, current: usize, count: usize) -> Option<usize> {
        if count == 0 {
            return None;
        }
        Some(match self {
            Self::First => 0,
            Self::Last => count - 1,
            Self::Next => (current + 1) % count,
            Self::Previous => (current + count - 1) % count,
        })
    }
}

impl ThemeSwitcher {
    fn choose_filter(&mut self, filter: Filter, w: &mut Window, cx: &mut Context<Self>) {
        self.browser.filter = filter;
        self.narrow(w, cx);
    }

    fn choose_tone(&mut self, tone: Option<Appearance>, w: &mut Window, cx: &mut Context<Self>) {
        self.browser.tone = tone;
        self.narrow(w, cx);
    }

    fn next_tone(&self, step: Step) -> Option<Appearance> {
        let current = TONES.iter().position(|&tone| tone == self.browser.tone).unwrap_or(0);
        step.index(current, TONES.len()).and_then(|index| TONES[index])
    }

    pub(super) fn tone_focused(&self, w: &Window) -> bool {
        TONES.iter().any(|&tone| {
            self.controls
                .get(&Control::Tone(tone))
                .is_some_and(|handle| handle.is_focused(w))
        })
    }

    fn clear_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, crowbar_ui::TextInput::clear);
        self.browser.query.clear();
        self.narrow(w, cx);
    }

    fn show_all(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.browser.tone = None;
        self.browser.filter = Filter::All;
        self.clear_search(w, cx);
    }

    pub(super) fn offers_more(&self) -> bool {
        self.browser.cursor.is_none() && !self.browser.themes.is_empty() && !self.browser.loading_marks()
    }

    fn widen(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.browser.hides_matches() {
            self.browser.tone = None;
            self.choose_filter(Filter::All, w, cx);
        } else {
            self.show_all(w, cx);
        }
    }

    fn step(&mut self, step: Step, w: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.browser.index() else { return };
        let choice = if self.browser.wallpapers && !self.backgrounds().is_empty() {
            let names = self.backgrounds();
            let current = names
                .iter()
                .position(|name| Some(name.as_str()) == self.browser.background(index))
                .unwrap_or(0);
            let Some(next) = step.index(current, names.len()) else {
                return;
            };
            Choice {
                index,
                background: Some(names[next].clone()),
            }
        } else {
            self.browser.wallpapers = false;
            let results = self.browser.results();
            let current = results.iter().position(|&i| i == index).unwrap_or(0);
            let Some(next) = step.index(current, results.len()) else {
                return;
            };
            Choice::theme(results[next])
        };
        self.try_choice(choice, w, cx);
    }

    pub(super) fn scroll_strip(&mut self, event: &ScrollEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.browser.busy || self.menu_open || event.modifiers.modified() {
            self.wheel_delta = 0.;
            return;
        }
        let stride = px(54.);
        let pixels = event.delta.pixel_delta(stride);
        let delta = if pixels.x.abs() > pixels.y.abs() {
            pixels.x
        } else {
            pixels.y
        } / stride;
        if delta.signum() != self.wheel_delta.signum() {
            self.wheel_delta = 0.;
        }
        self.wheel_delta += delta;
        cx.stop_propagation();
        if self.wheel_delta.abs() >= 1. {
            let step = if delta < 0. { Step::Next } else { Step::Previous };
            self.wheel_delta = self.wheel_delta.fract();
            self.initial_focus = false;
            self.step(step, w, cx);
        }
    }

    fn arrow_key(&mut self, step: Step, w: &mut Window, cx: &mut Context<Self>) {
        if !self.tone_focused(w) {
            return self.step(step, w, cx);
        }
        self.browser.tone = self.next_tone(step);
        self.show_scope(cx);
        w.focus(&self.controls.handle(Control::Tone(self.browser.tone), cx), cx);
        cx.notify();
    }

    fn keep(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.browser.pending.is_some() {
            return;
        }
        if let Some(live) = self.keep_target(w, cx) {
            self.browser.operate(Operation::Keep(live.owner.clone()), w, cx);
        } else if self.browser.live.is_none()
            && let Some(choice) = self.browser.cursor.clone()
        {
            if self.browser.is_saved(&choice) {
                self.close(w, cx);
            } else {
                self.try_choice(choice, w, cx);
            }
        }
    }

    fn select(&mut self, choice: Choice, w: &mut Window, cx: &mut Context<Self>) {
        if self.browser.pending.is_none()
            && (self.browser.live.as_ref().is_some_and(|v| v.matches(&choice))
                || self.browser.live.is_none()
                    && self.browser.is_saved(&choice)
                    && self
                        .browser
                        .cursor
                        .as_ref()
                        .is_some_and(|cursor| self.browser.is_saved(cursor)))
        {
            self.keep(w, cx);
        } else {
            self.try_choice(choice, w, cx);
        }
    }

    pub(super) fn activate(&mut self, control: Control, w: &mut Window, cx: &mut Context<Self>) {
        if self.browser.busy {
            return;
        }
        self.initial_focus = false;
        if self.menu_open {
            self.close_menu(w, cx);
        }
        match control {
            Control::More => self.open_menu(Control::Filter(self.browser.filter), w, cx),
            Control::Themes | Control::Wallpapers => {
                self.browser.wallpapers =
                    control == Control::Wallpapers && (!self.backgrounds().is_empty() || self.can_follow());
                self.focus_cursor(w, cx);
                cx.notify();
            }
            Control::Theme(id) => {
                self.browser.wallpapers = false;
                if let Some(index) = self.browser.themes.iter().position(|theme| theme.id == id) {
                    let choice = self
                        .browser
                        .cursor
                        .clone()
                        .filter(|c| c.index == index)
                        .unwrap_or_else(|| Choice::theme(index));
                    self.select(choice, w, cx);
                }
            }
            Control::Background(name) => {
                self.browser.wallpapers = true;
                if self.backgrounds().contains(&name)
                    && let Some(index) = self.browser.index()
                {
                    self.select(
                        Choice {
                            index,
                            background: Some(name),
                        },
                        w,
                        cx,
                    );
                }
            }
            Control::PreviousTheme | Control::NextTheme | Control::NextBackground | Control::PreviousBackground => {
                self.browser.wallpapers = matches!(control, Control::NextBackground | Control::PreviousBackground);
                let next = matches!(control, Control::NextTheme | Control::NextBackground);
                self.step(if next { Step::Next } else { Step::Previous }, w, cx);
            }
            Control::Filter(filter) => self.choose_filter(filter, w, cx),
            Control::Tone(tone) => self.choose_tone(tone, w, cx),
            Control::Clear if self.browser.query.is_empty() => self.show_all(w, cx),
            Control::Clear => self.clear_search(w, cx),
            Control::ShowAll => self.widen(w, cx),
            Control::Favorite => {
                if let Some((index, favorite)) = self.favorite_target(w, cx) {
                    let id = self.browser.themes[index].id.clone();
                    self.browser.operate(Operation::Favorite(id, !favorite), w, cx);
                }
            }
            Control::Follow => {
                if let Some(pin) = &self.browser.pin
                    && self.can_follow()
                {
                    self.browser.operate(
                        Operation::Follow {
                            id: self.browser.saved_id.clone(),
                            revision: self.browser.revision,
                            picture: pin.info.as_ref().map(|info| info.revision.clone()),
                        },
                        w,
                        cx,
                    );
                }
            }
            Control::Keep => self.keep(w, cx),
            Control::CreateTheme => self.browser.operate(Operation::ThemeStudio(None), w, cx),
            Control::Cancel => self.close(w, cx),
            Control::Customize => {
                if let Some(index) = self.customize_target(cx) {
                    let id = self.browser.themes[index].id.clone();
                    self.browser.operate(Operation::ThemeStudio(Some(id)), w, cx);
                }
            }
        }
    }

    fn open_menu(&mut self, first: Control, w: &mut Window, cx: &mut Context<Self>) {
        self.menu_open = true;
        w.focus(&self.controls.handle(first, cx), cx);
        cx.notify();
    }

    pub(super) fn close_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open {
            self.menu_open = false;
            w.focus(&self.controls.handle(Control::More, cx), cx);
            cx.notify();
        }
    }

    pub(super) fn escape(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open {
            self.close_menu(w, cx);
        } else {
            self.close(w, cx);
        }
    }

    fn focus_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.browser.wallpapers = false;
        w.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    fn menu_key(&mut self, key: &str, shift: bool, w: &mut Window, cx: &mut Context<Self>) {
        let items = super::menu::items(self, w, cx);
        let index = items
            .iter()
            .position(|item| self.controls.get(&item.control).is_some_and(|h| h.is_focused(w)));
        let last = items.len() - 1;
        let next = match key {
            "escape" | "tab" => {
                self.close_menu(w, cx);
                if shift && key == "tab" {
                    self.focus_search(w, cx);
                }
                return;
            }
            "down" | "right" => index.map_or(0, |i| (i + 1) % items.len()),
            "up" | "left" => index.and_then(|i| i.checked_sub(1)).unwrap_or(last),
            "home" => 0,
            "end" => last,
            _ => return,
        };
        w.focus(&self.controls.handle(items[next].control.clone(), cx), cx);
        cx.notify();
    }

    pub(super) fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        let mods = k.modifiers;
        if mods.platform || mods.alt || mods.function || self.input.read(cx).is_composing() {
            return;
        }
        if self.menu_open && !mods.control {
            self.menu_key(k.key.as_str(), mods.shift, w, cx);
            cx.stop_propagation();
            return;
        }
        let initial = std::mem::take(&mut self.initial_focus);
        let input = self.input.focus_handle(cx);
        let typing = input.is_focused(w);
        if mods.control {
            if event.is_held || mods.shift {
                return;
            }
            match k.key.as_str() {
                "f" => {
                    self.close_menu(w, cx);
                    self.focus_search(w, cx);
                }
                "1" => self.activate(Control::Filter(Filter::All), w, cx),
                "2" => self.activate(Control::Filter(Filter::Favorites), w, cx),
                "3" => self.activate(Control::Filter(Filter::Recent), w, cx),
                "d" => self.activate(Control::Favorite, w, cx),
                "e" => self.activate(Control::Customize, w, cx),
                "l" if !self.browser.busy => {
                    self.close_menu(w, cx);
                    self.show_all(w, cx);
                }
                "t" => self.activate(Control::Tone(self.next_tone(Step::Next)), w, cx),
                _ => return,
            }
        } else {
            match k.key.as_str() {
                "escape" => self.escape(w, cx),
                _ if self.browser.busy => return,
                "tab" if initial && mods.shift && self.cursor_focused(w) => {
                    self.open_menu(Control::CreateTheme, w, cx);
                }
                "tab" if mods.shift => w.focus_prev(cx),
                "tab" => w.focus_next(cx),
                "up" | "down" if !mods.shift => {
                    self.browser.wallpapers =
                        k.key == "down" && !typing && (!self.backgrounds().is_empty() || self.can_follow());
                    self.focus_cursor(w, cx);
                    cx.notify();
                }
                "left" | "right" | "home" | "end" if typing || mods.shift => return,
                "left" => self.arrow_key(Step::Previous, w, cx),
                "right" => self.arrow_key(Step::Next, w, cx),
                "home" => self.arrow_key(Step::First, w, cx),
                "end" => self.arrow_key(Step::Last, w, cx),
                "enter" if !event.is_held && typing => {
                    if let Some(choice) = self.browser.cursor.clone() {
                        self.focus_cursor(w, cx);
                        self.select(choice, w, cx);
                    } else if self.offers_more() {
                        self.widen(w, cx);
                    }
                }
                _ if !typing && k.key != "space" => {
                    let Some(text) = k
                        .key_char
                        .as_deref()
                        .or_else(|| (k.key.chars().count() == 1).then_some(&k.key))
                    else {
                        return;
                    };
                    if text.chars().any(char::is_control) {
                        return;
                    }
                    self.focus_search(w, cx);
                    self.input.update(cx, |input, cx| {
                        let mut value = input.text().to_owned();
                        value.push_str(text);
                        input.set_text(value, cx);
                    });
                }
                _ => return,
            }
        }
        cx.stop_propagation();
    }
}
