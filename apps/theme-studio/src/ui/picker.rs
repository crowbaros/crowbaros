// SPDX-License-Identifier: MIT

mod sampler;
mod view;

pub(super) use sampler::Sampler;
pub(super) use view::view;

use super::{Action, Key, Studio};
use crowbar_actions::appearance::library::{ColorChange, WorkingTheme};
use crowbar_theme::{
    color::Rgb,
    editing::{ColorFormat, Group, Role as Ink, ramp},
};
use crowbar_ui::ColorPicker;
use gpui::{App, AppContext, Context, Entity, KeyDownEvent, Subscription, Window};
use gpui_component::input::{InputEvent, InputState};

pub(super) type Target = Option<Ink>;

pub(super) struct Picker {
    pub(super) wheel: ColorPicker,
    pub(super) open: Option<Target>,
    pub(super) cursor: Ink,
    pub(super) sampler: Option<Sampler>,
    pub(super) typing: bool,
    pub(super) reveal: bool,
    format: ColorFormat,
    field: Entity<InputState>,
    shown: String,
    reduced: bool,
    _typing: Subscription,
}

impl Picker {
    pub(super) fn new(w: &mut Window, cx: &mut Context<Studio>) -> Self {
        let field = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("Color")
                .validate(|text, _| text.len() <= 96)
        });
        let subscription = cx.subscribe_in(&field, w, |s, _, event, w, cx| match event {
            InputEvent::Change => s.typed(w, cx),
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                if let Some(session) = &mut s.session {
                    session.end_burst();
                    s.picker.shown.clear();
                    s.picker.follow(&session.theme, w, cx);
                    cx.notify();
                }
            }
            InputEvent::Focus => (),
        });
        Self {
            wheel: ColorPicker::new(cx),
            open: None,
            cursor: Ink::Canvas,
            sampler: None,
            typing: false,
            reveal: false,
            format: ColorFormat::Hex,
            field,
            shown: String::new(),
            reduced: false,
            _typing: subscription,
        }
    }

    pub(super) fn close(&mut self) {
        self.wheel.cancel_drag();
        self.open = None;
        self.sampler = None;
    }

    pub(super) fn follow_picture(&mut self, theme: &WorkingTheme) {
        if let Some(sampler) = &mut self.sampler {
            sampler.follow(theme);
        }
    }

    pub(super) fn follow(&mut self, theme: &WorkingTheme, w: &mut Window, cx: &mut Context<Studio>) {
        self.follow_picture(theme);
        let Some(target) = self.open.filter(|_| !self.typing) else {
            return;
        };
        let text = self.format.format(color(theme, target));
        if self.shown != text {
            self.reduced = false;
            self.shown.clone_from(&text);
            self.field.update(cx, |field, cx| field.set_value(text, w, cx));
        }
    }

    pub(super) fn typed(&mut self, cx: &App) -> Option<(Target, u32)> {
        let text = self.field.read(cx).value();
        if text.as_str() == self.shown {
            return None;
        }
        self.shown = text.to_string();
        let swatch = self.format.parse(&text).ok()?;
        self.reduced = swatch.gamut_mapped;
        Some((self.open?, swatch.rgb))
    }

    fn focus_field(&self, w: &mut Window, cx: &mut Context<Studio>) {
        self.field.update(cx, |field, cx| {
            field.focus(w, cx);
            field.select_all(w, cx);
        });
    }
}

pub(super) fn color(theme: &WorkingTheme, target: Target) -> u32 {
    target.map_or_else(|| theme.accent_sample().rgb(), |role| role.rgb(&theme.colors()))
}

pub(super) fn paint(theme: &mut WorkingTheme, target: Target, value: u32) {
    if color(theme, target) == value {
        return;
    }
    let value = Rgb::from_color(value);
    match target {
        Some(role) => theme.change_color(ColorChange::Set { role, value }).unwrap_or_default(),
        None => theme.choose_accent(value),
    }
}

fn opener(target: Target) -> Key {
    target.map_or(Key::CustomAccent, Key::Color)
}

pub(super) fn focus(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
    if s.ready() && s.page.is_none() && s.menu.is_none() {
        s.shows_preview = false;
        let cursor = s.picker.cursor;
        s.focus_on(Key::Color(cursor), w, cx);
        cx.notify();
    }
}

pub(super) fn execute(s: &mut Studio, action: Action, w: &mut Window, cx: &mut Context<Studio>) {
    let Some(theme) = s.session.as_ref().map(|session| &session.theme) else {
        return;
    };
    match action {
        Action::Color(target) if s.picker.open == Some(target) && s.picker.sampler.is_none() => {
            s.picker.close();
            s.focus_on(opener(target), w, cx);
        }
        Action::Color(target) => {
            s.picker.close();
            s.picker.open = Some(target);
            s.picker.shown.clear();
            s.picker.follow(theme, w, cx);
            if let Some(role) = target {
                s.picker.cursor = role;
                s.preview.show(role);
            }
            s.shows_preview = false;
            s.scrolling = false;
            s.picker.reveal = true;
            s.picker.focus_field(w, cx);
        }
        Action::ClosePicker => {
            if s.picker.sampler.take().is_some() {
                s.focus_on(Key::Sample, w, cx);
            } else if let Some(target) = s.picker.open {
                s.picker.close();
                s.focus_on(opener(target), w, cx);
            }
        }
        Action::Format(format) => {
            s.picker.format = format;
            s.picker.shown.clear();
            s.picker.follow(theme, w, cx);
        }
        Action::Shade(index) => {
            if let Some(target) = s.picker.open
                && let Some(&value) = ramp(color(theme, target)).get(index)
            {
                s.edit(None, |theme| paint(theme, target, value), w, cx);
            }
        }
        Action::Follow => {
            if let Some(Some(role)) = s.picker.open {
                s.edit(
                    None,
                    |theme| theme.change_color(ColorChange::Relink { role }).unwrap_or_default(),
                    w,
                    cx,
                );
                s.picker.focus_field(w, cx);
            }
        }
        Action::Sample if s.picker.open.is_some() => {
            s.picker.sampler = Some(Sampler::new(theme));
            s.focus_on(Key::TakeSample, w, cx);
        }
        Action::TakeSample => {
            if let (Some(sampler), Some(target)) = (s.picker.sampler.take(), s.picker.open) {
                let value = sampler.value(theme, s.palette.canvas);
                s.edit(None, |theme| paint(theme, target, value), w, cx);
                s.focus_on(Key::Sample, w, cx);
            }
        }
        _ => (),
    }
}

pub(super) const GROUPS: [Group; 6] = Group::ALL;

pub(super) fn step(role: Ink, key: &str, columns: impl Fn(Group) -> usize) -> Option<Ink> {
    let place = GROUPS.iter().position(|&group| group == role.group())?;
    let roles: Vec<_> = role.group().roles().collect();
    let at = roles.iter().position(|&other| other == role)?;
    let wide = columns(role.group());
    let before = |far: usize| {
        let group = GROUPS.get(place.checked_sub(1)?)?;
        let roles: Vec<_> = group.roles().collect();
        let row = (roles.len() - 1) / columns(*group) * columns(*group);
        roles.get(row.saturating_add(far).min(roles.len() - 1)).copied()
    };
    let after = |far: usize| {
        let roles: Vec<_> = GROUPS.get(place + 1)?.roles().collect();
        roles
            .get(far.min(columns(GROUPS[place + 1]) - 1).min(roles.len() - 1))
            .copied()
    };
    match key {
        "left" if at > 0 => Some(roles[at - 1]),
        "left" => before(usize::MAX / 2),
        "right" if at + 1 < roles.len() => Some(roles[at + 1]),
        "right" => after(0),
        "up" if at >= wide => Some(roles[at - wide]),
        "up" => before(at % wide),
        "down" if at + wide < roles.len() => Some(roles[at + wide]),
        "down" if at / wide < (roles.len() - 1) / wide => roles.last().copied(),
        "down" => after(at % wide),
        "home" => GROUPS[0].roles().next(),
        "end" => GROUPS[GROUPS.len() - 1].roles().last(),
        _ => None,
    }
}

pub(super) fn cell_key(s: &mut Studio, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Studio>) {
    let cursor = s.picker.cursor;
    if event.keystroke.modifiers.modified() || !s.focused(&Key::Color(cursor), w) {
        return;
    }
    if let Some(next) = step(cursor, &event.keystroke.key, columns) {
        s.picker.cursor = next;
        s.focus_on(Key::Color(next), w, cx);
        cx.stop_propagation();
        cx.notify();
    }
}

pub(super) const fn columns(group: Group) -> usize {
    match group {
        Group::Terminal => 8,
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::{GROUPS, Ink, columns, step};
    use std::collections::BTreeSet;

    #[test]
    fn the_arrow_keys_reach_every_color_and_come_back() {
        for (key, start) in [("right", Ink::Canvas), ("left", GROUPS[5].roles().last().unwrap())] {
            let reached: Vec<_> = std::iter::successors(Some(start), |&role| step(role, key, columns)).collect();
            assert_eq!(reached.len(), Ink::ALL.len(), "{key}");
            assert_eq!(reached.iter().collect::<BTreeSet<_>>().len(), Ink::ALL.len());
        }
        for &role in Ink::ALL {
            for (key, back) in [("right", "left"), ("left", "right")] {
                if let Some(next) = step(role, key, columns) {
                    assert_eq!(step(next, back, columns), Some(role));
                }
            }
            let below = std::iter::successors(Some(role), |&role| step(role, "down", columns));
            assert_eq!(below.last().map(Ink::group), Some(GROUPS[5]));
            let above = std::iter::successors(Some(role), |&role| step(role, "up", columns));
            assert_eq!(above.last().map(Ink::group), Some(GROUPS[0]));
        }
        assert_eq!(step(Ink::Canvas, "a", columns), None);
    }
}
