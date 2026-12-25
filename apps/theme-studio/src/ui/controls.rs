// SPDX-License-Identifier: MIT

use super::{Action, Key, Studio};
use crowbar_theme::accessibility::ContrastMode;
use crowbar_ui::{
    ButtonLabel, ButtonVariant, FocusPool, Icon, UiPalette, action_button, bind_activate, compact, component_input,
    scroll,
};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme,
    input::{Input, InputState},
    tooltip::Tooltip,
};

pub(super) const RADIUS: f32 = 8.;

/// The field for `state` in the text size of `p`, which in a small window is not the one the
/// component library was given.
pub(super) fn text_field(state: &Entity<InputState>, p: UiPalette, w: &Window, cx: &App) -> Input {
    let field = component_input(state, w, cx);
    if cx.theme().font_size == p.interface.px(16.) {
        return field;
    }
    let field = field.text_size(p.interface.px(14.)).line_height(p.interface.line(20.));
    Styled::h(field, p.grow(32.))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Look {
    #[default]
    Quiet,
    Tinted,
    Primary,
    Danger,
}

pub(super) struct Control {
    key: Key,
    label: ButtonLabel,
    icon_only: bool,
    action: Action,
    enabled: bool,
    look: Look,
    follow: bool,
    help: Option<SharedString>,
    shortcut: Option<&'static str>,
    tips: bool,
}

impl Control {
    pub(super) fn text(key: Key, label: impl Into<SharedString>, action: Action) -> Self {
        Self::new(key, label.into().into(), false, action)
    }

    pub(super) fn leading(key: Key, icon: Icon, label: impl Into<SharedString>, action: Action) -> Self {
        Self::new(key, ButtonLabel::leading(icon, label), false, action)
    }

    pub(super) fn icon(key: Key, icon: Icon, label: impl Into<SharedString>, action: Action) -> Self {
        let label = label.into();
        Self {
            help: Some(label.clone()),
            ..Self::new(key, ButtonLabel::icon(icon, label), true, action)
        }
    }

    fn new(key: Key, label: ButtonLabel, icon_only: bool, action: Action) -> Self {
        Self {
            key,
            label,
            icon_only,
            action,
            enabled: true,
            look: Look::Quiet,
            follow: false,
            help: None,
            shortcut: None,
            tips: true,
        }
    }

    pub(super) fn look(self, look: Look) -> Self {
        Self { look, ..self }
    }

    pub(super) fn enabled(self, enabled: bool) -> Self {
        Self { enabled, ..self }
    }

    pub(super) fn follow(self) -> Self {
        Self { follow: true, ..self }
    }

    pub(super) fn help(self, help: impl Into<SharedString>) -> Self {
        Self {
            help: Some(help.into()),
            ..self
        }
    }

    pub(super) fn tips(self, shown: bool) -> Self {
        if shown {
            self
        } else {
            Self {
                help: None,
                tips: false,
                ..self
            }
        }
    }

    pub(super) fn shortcut(self, shortcut: &'static str) -> Self {
        Self {
            shortcut: Some(shortcut),
            ..self
        }
    }

    pub(super) fn draw(
        self,
        controls: &mut FocusPool<Key>,
        p: UiPalette,
        w: &Window,
        cx: &mut Context<Studio>,
    ) -> Stateful<Div> {
        let id = ElementId::Name(format!("{:?}", self.key).into());
        let focus = controls.handle(self.key, cx).tab_stop(self.enabled);
        let focused = focus.is_focused(w);
        let studio = cx.weak_entity();
        let action = self.action;
        let tip = match (self.help, self.shortcut) {
            (Some(help), Some(keys)) => Some(format!("{help} · {keys}").into()),
            (Some(help), None) => Some(help),
            (None, Some(keys)) => Some(keys.into()),
            (None, None) => None,
        }
        .filter(|_| self.tips);
        let variant = match self.look {
            Look::Primary => ButtonVariant::Primary,
            Look::Danger => ButtonVariant::Danger,
            Look::Quiet | Look::Tinted => ButtonVariant::Ghost,
        };
        action_button(id, &focus, self.label, p, w, variant, self.enabled, move |w, cx| {
            let _ = studio.update(cx, |s, cx| s.execute(action.clone(), w, cx));
        })
        .h(p.grow(32.))
        .rounded(px(RADIUS))
        .flex_none()
        .whitespace_nowrap()
        .map(|d| {
            if self.icon_only {
                d.w(p.grow(32.)).px_0()
            } else {
                d.px(px(12.))
            }
        })
        .when(self.look == Look::Tinted, |d| d.bg(rgb(p.surface_elevated)))
        .when_some(self.shortcut, |d, keys| {
            d.aria_keyshortcuts(keys.replace("Ctrl", "Control"))
        })
        .when_some(tip, |d, tip: SharedString| {
            d.tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
        })
        .map(|d| scroll::target(d, self.follow && focused))
    }
}

pub(super) fn ringed(focus: &FocusHandle, w: &Window) -> bool {
    focus.is_focused(w) && w.last_input_was_keyboard()
}

pub(super) fn heading(p: UiPalette, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    div()
        .id(ElementId::Name(format!("heading-{text}").into()))
        .role(Role::Heading)
        .aria_label(text.clone())
        .text_size(p.interface.px(14.))
        .line_height(p.interface.line(20.))
        .font_weight(p.interface.emphasis())
        .child(text)
}

pub(super) fn quiet(p: UiPalette, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(p.interface.px(12.))
        .line_height(p.interface.line(17.))
        .text_color(rgb(p.muted))
        .child(text.into())
}

pub(super) fn status(id: &'static str, p: UiPalette, text: impl Into<SharedString>) -> Stateful<Div> {
    let text = text.into();
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(text.clone())
        .min_w_0()
        .text_size(p.interface.px(13.))
        .line_height(p.interface.line(20.))
        .child(div().child(text))
}

pub(super) struct Choice {
    pub(super) key: Key,
    pub(super) label: &'static str,
    pub(super) name: &'static str,
    pub(super) selected: bool,
    pub(super) help: Option<String>,
    pub(super) action: Action,
}

pub(super) fn tabs(
    name: &'static str,
    choices: Vec<Choice>,
    controls: &mut FocusPool<Key>,
    p: UiPalette,
    w: &Window,
    cx: &mut Context<Studio>,
) -> Stateful<Div> {
    choice_row(name, choices, Row::Tabs, controls, p, w, cx).gap(px(16.))
}

pub(super) fn page_tabs(
    name: &'static str,
    choices: Vec<Choice>,
    controls: &mut FocusPool<Key>,
    p: UiPalette,
    w: &Window,
    cx: &mut Context<Studio>,
) -> Stateful<Div> {
    choice_row(name, choices, Row::PageTabs, controls, p, w, cx).gap(px(8.))
}

pub(super) fn segments(
    name: &'static str,
    choices: Vec<Choice>,
    controls: &mut FocusPool<Key>,
    p: UiPalette,
    w: &Window,
    cx: &mut Context<Studio>,
) -> Stateful<Div> {
    choice_row(name, choices, Row::Segments, controls, p, w, cx)
        .p(px(2.))
        .rounded(px(RADIUS))
        .bg(rgb(p.surface))
}

#[derive(Clone, Copy, PartialEq)]
enum Row {
    Tabs,
    PageTabs,
    Segments,
}

fn choice_row(
    name: &'static str,
    choices: Vec<Choice>,
    kind: Row,
    controls: &mut FocusPool<Key>,
    p: UiPalette,
    w: &Window,
    cx: &mut Context<Studio>,
) -> Stateful<Div> {
    let filled = kind == Row::Segments;
    let page = kind == Row::PageTabs;
    let keys: Vec<_> = choices
        .iter()
        .map(|choice| (choice.key.clone(), choice.action.clone()))
        .collect();
    let chosen = choices.iter().position(|choice| choice.selected).unwrap_or(0);
    let mut row = div()
        .id(name)
        .role(if filled { Role::RadioGroup } else { Role::TabList })
        .aria_label(name)
        .flex()
        .items_center();
    for (index, choice) in choices.into_iter().enumerate() {
        let focus = controls.handle(choice.key, cx).tab_stop(index == chosen);
        let focused = ringed(&focus, w);
        let studio = cx.weak_entity();
        let action = choice.action;
        let selected = choice.selected;
        let item = div()
            .id(choice.name)
            .role(if filled { Role::RadioButton } else { Role::Tab })
            .aria_label(choice.name)
            .aria_selected(selected)
            .aria_toggled(if selected { Toggled::True } else { Toggled::False })
            .track_focus(&focus)
            .flex()
            .items_center()
            .justify_center()
            .h(p.grow(if page { 34. } else { 28. }))
            .border_2()
            .border_color(transparent_black())
            .whitespace_nowrap()
            .cursor_pointer()
            .text_size(p.interface.px(if page { 14. } else { 12. }))
            .text_color(rgb(if selected { p.text } else { p.muted }))
            .when(selected || page, |d| d.font_weight(p.interface.emphasis()))
            .when(!selected, |d| d.hover(move |d| d.text_color(rgb(p.text))))
            .when(filled, |d| {
                d.flex_1()
                    .min_w_0()
                    .px(px(8.))
                    .rounded(px(RADIUS - 2.))
                    .when(selected, |d| d.bg(rgb(p.surface_elevated)))
                    .when(selected && p.contrast == ContrastMode::High, |d| {
                        d.border_color(rgb(p.line))
                    })
            })
            .when(page, |d| d.px(px(6.)))
            .when(!filled, |d| {
                d.relative().rounded(px(4.)).when(selected, |d| {
                    let inset = px(if page { 6. } else { 0. });
                    d.child(
                        div()
                            .absolute()
                            .left(inset)
                            .right(inset)
                            .bottom(px(-2.))
                            .h(px(2.))
                            .rounded_full()
                            .bg(rgb(compact::signal(p))),
                    )
                })
            })
            .when(focused, |d| d.border_dashed().border_color(rgb(p.focus)))
            .child(choice.label)
            .when_some(choice.help, |d, help| {
                d.tooltip(move |w, cx| Tooltip::new(help.clone()).build(w, cx))
            })
            .map(|d| scroll::target(d, filled && focused));
        row = row.child(bind_activate(item, true, move |w, cx| {
            let _ = studio.update(cx, |s, cx| s.execute(action.clone(), w, cx));
        }));
    }
    row.on_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let Some(at) = keys.iter().position(|(key, _)| s.focused(key, w)) else {
            return;
        };
        let next = match event.keystroke.key.as_str() {
            "left" | "up" => at.saturating_sub(1),
            "right" | "down" => (at + 1).min(keys.len() - 1),
            "home" => 0,
            "end" => keys.len() - 1,
            _ => return,
        };
        cx.stop_propagation();
        if next != at {
            let (key, action) = keys[next].clone();
            s.execute(action, w, cx);
            s.focus_on(key, w, cx);
        }
    }))
}
