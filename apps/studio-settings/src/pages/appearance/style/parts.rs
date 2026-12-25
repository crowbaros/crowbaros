// SPDX-License-Identifier: MIT
//! The few shapes every choice on the page is made of: a section, a row, and a group of options
//! that is one tab stop, moved through with the arrows and chosen with Enter or Space.

use super::{Settings, Tools};
use crate::{pages::choices::activate, pages::common::toggled, theme::Palette};
use crowbar_ui::{
    Icon, TEXT_LABEL, TEXT_SUPPORTING,
    compact::{choice_frame, focus_ring, signal},
};
use gpui::{
    AnyElement, Bounds, Context, Div, ElementId, FocusHandle, KeyDownEvent, Pixels, Role, ScrollHandle, Stateful,
    Window, div, prelude::*, px, rgb, transparent_black,
};
use std::{cell::Cell, rc::Rc};

pub(super) type Choose = Rc<dyn Fn(&mut Settings, usize, &mut Context<Settings>)>;

#[derive(Clone, Copy)]
pub(super) struct Measures {
    pub(super) choices: f32,
    pub(super) label: Option<f32>,
}

impl Measures {
    pub(super) fn new(choices: f32, p: Palette) -> Self {
        let label = f32::from(p.grow(132.));
        Self {
            choices,
            label: (choices >= label * 3.6).then_some(label),
        }
    }

    pub(super) fn control(self) -> f32 {
        self.choices - self.label.map_or(0., |label| label + LABEL_GAP)
    }
}

const LABEL_GAP: f32 = 16.;
pub(super) const LABEL_LEAD: f32 = 28.;
const ROOM_BELOW: f32 = 24.;

pub(super) fn section(title: &'static str, p: Palette) -> Div {
    div().flex().flex_col().min_w_0().gap(px(14.)).child(
        div()
            .id(ElementId::Name(format!("{title} heading").into()))
            .debug_selector(move || format!("Section {title}"))
            .role(Role::Heading)
            .aria_label(title)
            .text_size(p.interface.px(16.))
            .font_weight(p.interface.emphasis())
            .child(title),
    )
}

pub(super) fn row(label: &'static str, control: impl IntoElement, m: Measures, p: Palette) -> Div {
    let name = div()
        .text_size(p.interface.px(TEXT_LABEL))
        .line_height(p.interface.line(18.))
        .text_color(rgb(p.muted))
        .child(label);
    match m.label {
        Some(width) => div()
            .flex()
            .min_w_0()
            .gap(px(LABEL_GAP))
            .child(name.w(px(width)).flex_none().pt(px(7.)))
            .child(div().flex_1().min_w_0().child(control)),
        None => div().flex().flex_col().min_w_0().gap(px(6.)).child(name).child(control),
    }
}

pub(super) fn note(text: impl Into<gpui::SharedString>, p: Palette) -> Div {
    div()
        .text_size(p.interface.px(TEXT_SUPPORTING))
        .line_height(p.interface.line(17.))
        .text_color(rgb(p.muted))
        .child(text.into())
}

pub(super) struct Group {
    name: &'static str,
    focus: Vec<FocusHandle>,
}

pub(super) struct Item {
    pub(super) label: String,
    pub(super) selected: bool,
    pub(super) face: AnyElement,
}

impl Item {
    pub(super) fn new(label: impl Into<String>, selected: bool, face: impl IntoElement) -> Self {
        Self {
            label: label.into(),
            selected,
            face: face.into_any_element(),
        }
    }
}

impl Group {
    pub(super) fn new(name: &'static str, count: usize, cx: &mut Context<Settings>) -> Self {
        Self {
            name,
            focus: (0..count).map(|_| cx.focus_handle()).collect(),
        }
    }

    pub(super) fn resize(&mut self, count: usize, cx: &mut Context<Settings>) {
        self.focus.resize_with(count.max(1), || cx.focus_handle());
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        self.focus.iter().any(|item| item.is_focused(window))
    }

    pub(super) fn focus(&self, selected: usize, window: &mut Window, cx: &mut Context<Settings>) {
        if let Some(item) = self.focus.get(selected) {
            window.focus(item, cx);
        }
    }

    pub(super) fn frame(&self, enabled: bool, cx: &Context<Settings>) -> Stateful<Div> {
        let items = self.focus.clone();
        div()
            .id(self.name)
            .role(Role::RadioGroup)
            .aria_label(self.name)
            .when(!enabled, |d| d.opacity(0.5))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let Some(at) = items.iter().position(|item| item.is_focused(window)) else {
                    return;
                };
                let next = match event.keystroke.key.as_str() {
                    "left" | "up" => at.saturating_sub(1),
                    "right" | "down" => (at + 1).min(items.len() - 1),
                    "home" => 0,
                    "end" => items.len() - 1,
                    _ => return,
                };
                window.focus(&items[next], cx);
                this.navigation.reveal = true;
                cx.stop_propagation();
                cx.notify();
            }))
    }

    pub(super) fn option(
        &self,
        at: usize,
        item: &Item,
        stop: usize,
        enabled: bool,
        choose: &Choose,
        tools: &Tools<'_, '_>,
    ) -> Stateful<Div> {
        let Tools { window, cx, .. } = *tools;
        let focus = self.focus[at].clone().tab_stop(at == stop);
        let (name, selected, choose) = (self.name, item.selected, choose.clone());
        let handle = focus.clone();
        let label = item.label.clone();
        let option = div()
            .id((name, at))
            .debug_selector(move || format!("{name}: {label}"))
            .role(Role::RadioButton)
            .aria_label(format!("{name}: {}", item.label))
            .aria_toggled(toggled(selected))
            .aria_disabled(!enabled)
            .track_focus(&focus)
            .when(enabled, Styled::cursor_pointer)
            .map(|d| reveal(d, focus.is_focused(window), LABEL_LEAD));
        activate(option, enabled, cx, move |this, window, cx| {
            window.focus(&handle, cx);
            this.navigation.reveal = true;
            if !selected {
                choose(this, at, cx);
            }
            cx.notify();
        })
    }

    pub(super) fn stop(&self, selected: Option<usize>, window: &Window) -> usize {
        let focused = self.focus.iter().position(|item| item.is_focused(window));
        focused.or(selected).unwrap_or(0)
    }

    pub(super) fn ringed(&self, at: usize, window: &Window) -> bool {
        self.focus[at].is_focused(window) && window.last_input_was_keyboard()
    }

    pub(super) fn strip(
        &self,
        items: Vec<Item>,
        height: f32,
        enabled: bool,
        choose: Choose,
        tools: &Tools<'_, '_>,
    ) -> Stateful<Div> {
        let Tools { palette: p, window, cx } = *tools;
        let stop = self.stop(items.iter().position(|item| item.selected), window);
        self.frame(enabled, cx)
            .flex()
            .w_full()
            .p(px(3.))
            .gap(px(3.))
            .rounded(px(9.))
            .bg(rgb(p.surface))
            .children(items.into_iter().enumerate().map(|(at, item)| {
                let selected = item.selected;
                self.option(at, &item, stop, enabled, &choose, tools)
                    .flex_1()
                    .min_w_0()
                    .h(px(height))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(transparent_black())
                    .text_size(p.interface.px(TEXT_LABEL))
                    .text_color(rgb(if selected { p.text } else { p.muted }))
                    .when(selected, |d| {
                        d.bg(rgb(p.canvas))
                            .border_color(rgb(p.line))
                            .font_weight(p.interface.emphasis())
                    })
                    .when(!selected && enabled, |d| d.hover(move |s| s.text_color(rgb(p.text))))
                    .when(self.ringed(at, window), |d| focus_ring(d, p))
                    .child(item.face)
            }))
    }

    pub(super) fn words<'a>(
        &self,
        labels: impl IntoIterator<Item = (&'a str, bool)>,
        enabled: bool,
        choose: Choose,
        tools: &Tools<'_, '_>,
    ) -> Stateful<Div> {
        let items = labels.into_iter().map(|(label, selected)| {
            let word = div().max_w_full().px(px(4.)).truncate().child(label.to_owned());
            Item::new(label, selected, word)
        });
        let height = f32::from(tools.palette.grow(30.));
        self.strip(items.collect(), height, enabled, choose, tools)
    }

    pub(super) fn pictures(
        &self,
        items: Vec<Item>,
        columns: usize,
        enabled: bool,
        choose: Choose,
        tools: &Tools<'_, '_>,
    ) -> Stateful<Div> {
        let Tools { palette: p, window, cx } = *tools;
        let stop = self.stop(items.iter().position(|item| item.selected), window);
        self.frame(enabled, cx)
            .grid()
            .grid_cols(columns as u16)
            .gap(px(12.))
            .children(items.into_iter().enumerate().map(|(at, item)| {
                let selected = item.selected;
                let label = item.label.clone();
                let option = self.option(at, &item, stop, enabled, &choose, tools);
                choice_frame(option, p, selected, self.ringed(at, window))
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(4.))
                    .rounded(px(10.))
                    .when(!selected && enabled, |d| d.hover(move |s| s.bg(rgb(p.surface))))
                    .child(item.face)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .min_w_0()
                            .gap(px(5.))
                            .px(px(4.))
                            .pb(px(2.))
                            .text_size(p.interface.px(TEXT_LABEL))
                            .text_color(rgb(if selected { p.text } else { p.muted }))
                            .when(selected, |d| d.font_weight(p.interface.emphasis()))
                            .child(div().min_w_0().truncate().child(label))
                            .when(selected, |d| {
                                d.child(p.icon(Icon::Check, signal(p), p.grow(13.).into()).flex_none())
                            }),
                    )
            }))
    }
}

pub(super) fn reveal<E: Styled + ParentElement>(element: E, focused: bool, lead: f32) -> E {
    if !focused {
        return element;
    }
    element.relative().child(
        gpui::canvas(
            move |mut bounds, window, _| {
                bounds.origin.y -= px(lead);
                bounds.size.height += px(lead + ROOM_BELOW);
                window.request_autoscroll(bounds);
            },
            |_, (), _, _| (),
        )
        .absolute()
        .inset_0(),
    )
}

pub(super) type Landing = Rc<Cell<Option<Bounds<Pixels>>>>;

pub(super) fn landmark(landing: &Landing) -> impl IntoElement {
    let landing = landing.clone();
    gpui::canvas(move |bounds, _, _| landing.set(Some(bounds)), |_, (), _, _| ())
        .absolute()
        .inset_0()
}

pub(super) fn land(landing: Landing, scroll: &ScrollHandle, sticky: f32) -> impl IntoElement {
    let scroll = scroll.clone();
    gpui::canvas(
        move |_, window, _| {
            let heading = landing.take().map(|mut bounds| {
                bounds.origin.y -= px(16.);
                bounds.size.height = scroll.bounds().size.height + px(1.);
                bounds
            });
            if let Some(mut bounds) = window.take_autoscroll() {
                bounds = heading.unwrap_or(bounds);
                bounds.origin.y -= px(sticky);
                bounds.size.height += px(sticky);
                window.request_autoscroll(bounds);
            }
        },
        |_, (), _, _| (),
    )
    .absolute()
    .size_0()
}
