// SPDX-License-Identifier: MIT
//! What the pages are drawn with, from the palette alone.

use super::layout::{CONTENT_WIDTH, Layout};
use crowbar_ui::compact::focus_ring;
use crowbar_ui::crowbar_theme::{accessibility::ContrastMode, mix};
use crowbar_ui::{Icon, RADIUS_CONTROL, UiPalette, scroll};
use gpui::{
    AnyElement, App, Div, ElementId, FocusHandle, FontFeatures, FontWeight, Pixels, Role, ScrollHandle, SharedString,
    Stateful, Window, div, prelude::*, px, relative, rgb,
};

const PROSE_WIDTH: f32 = 540.;

pub(super) fn text(id: impl Into<ElementId>, role: Role, words: impl Into<SharedString>) -> Stateful<Div> {
    let words = words.into();
    div()
        .id(id)
        .when(!words.trim().is_empty(), |d| d.role(role).aria_label(words.clone()))
        .child(words)
}

pub(super) fn rule(p: UiPalette) -> u32 {
    if p.contrast == ContrastMode::High {
        p.line
    } else {
        mix(p.canvas, p.line, 0.38)
    }
}

pub(super) fn heading(id: &'static str, words: impl Into<SharedString>, p: UiPalette) -> Stateful<Div> {
    text(id, Role::Heading, words)
        .text_size(p.interface.px(28.))
        .line_height(relative(1.2))
        .font_weight(FontWeight::BOLD)
}

pub(super) fn group_title(id: impl Into<ElementId>, words: impl Into<SharedString>, p: UiPalette) -> Stateful<Div> {
    text(id, Role::Heading, words)
        .text_size(p.interface.px(14.))
        .font_weight(p.interface.emphasis())
}

pub(super) fn muted(
    id: impl Into<ElementId>,
    role: Role,
    words: impl Into<SharedString>,
    p: UiPalette,
) -> Stateful<Div> {
    text(id, role, words).text_color(rgb(p.muted))
}

pub(super) fn small(
    id: impl Into<ElementId>,
    role: Role,
    words: impl Into<SharedString>,
    p: UiPalette,
) -> Stateful<Div> {
    muted(id, role, words, p).text_size(p.interface.px(12.))
}

pub(super) fn prose(p: UiPalette) -> Div {
    div().max_w(p.grow(PROSE_WIDTH))
}

pub(super) fn page() -> Div {
    div().flex().flex_col().gap(px(28.))
}

pub(super) fn stack(gap: f32) -> Div {
    div().flex().flex_col().min_w_0().gap(px(gap))
}

pub(super) fn small_button(button: Stateful<Div>, is_focused: bool, p: UiPalette) -> Stateful<Div> {
    let button = button.h(p.grow(32.)).flex_none();
    if is_focused {
        button.px(px(11.)).border_2()
    } else {
        button.px(px(12.)).border_1()
    }
}

pub(super) fn held(focus: FocusHandle, enabled: bool, w: &Window) -> Option<FocusHandle> {
    (enabled || focus.is_focused(w)).then_some(focus)
}

pub(super) fn beside_a_line(p: UiPalette) -> Pixels {
    (p.grow(20.) - px(20.)) * 0.5 + px(1.)
}

pub(super) fn is_marked(focus: &FocusHandle, w: &Window) -> bool {
    focus.is_focused(w) && w.last_input_was_keyboard()
}

pub(super) fn marked<T: Styled + FluentBuilder + ParentElement>(
    element: T,
    focus: &FocusHandle,
    p: UiPalette,
    w: &Window,
) -> T {
    let element = scroll::target(element, focus.is_focused(w));
    element.when(is_marked(focus, w), |element| focus_ring(element, p))
}

pub(super) fn link(
    id: impl Into<ElementId>,
    focus: &FocusHandle,
    words: impl Into<SharedString>,
    name: impl Into<SharedString>,
    enabled: bool,
    p: UiPalette,
    w: &Window,
) -> Stateful<Div> {
    let link = div()
        .id(id)
        .role(Role::Button)
        .aria_label(name)
        .aria_disabled(!enabled)
        .track_focus(focus)
        .flex_none()
        .min_h(px(24.))
        .flex()
        .items_center()
        .rounded(px(4.))
        .font_weight(p.interface.emphasis())
        .text_color(rgb(p.text))
        .map(|link| {
            if enabled {
                link.cursor_pointer()
                    .underline()
                    .text_decoration_color(rgb(p.line))
                    .hover(move |link| link.text_decoration_color(rgb(p.text)))
            } else {
                link.opacity(0.5)
            }
        })
        .child(words.into());
    marked(link, focus, p, w)
}

pub(super) fn fold(
    id: impl Into<ElementId>,
    focus: &FocusHandle,
    words: impl Into<SharedString>,
    is_open: bool,
    p: UiPalette,
    w: &Window,
) -> Stateful<Div> {
    let words = words.into();
    let mark = if is_open { Icon::ChevronDown } else { Icon::ChevronRight };
    let fold = div()
        .id(id)
        .role(Role::Button)
        .aria_label(words.clone())
        .aria_expanded(is_open)
        .track_focus(focus)
        .self_start()
        .min_h(px(24.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(4.))
        .cursor_pointer()
        .font_weight(p.interface.emphasis())
        .text_color(rgb(p.muted))
        .hover(move |fold| fold.text_color(rgb(p.text)))
        .child(p.icon(mark, p.muted, 12.).flex_none())
        .child(words);
    marked(fold, focus, p, w)
}

pub(super) fn printed(id: impl Into<ElementId>, p: UiPalette) -> Stateful<Div> {
    div()
        .id(id)
        .w_full()
        .p(px(12.))
        .rounded(px(RADIUS_CONTROL))
        .bg(rgb(p.surface))
        .font(p.mono.font())
        .text_size(p.mono.px(11.))
        .line_height(relative(1.6))
        .text_color(rgb(p.muted))
}

pub(super) fn panel(p: UiPalette) -> Div {
    stack(12.)
        .p(px(16.))
        .rounded(px(RADIUS_CONTROL))
        .bg(rgb(p.surface))
        .when(p.contrast == ContrastMode::High, |panel| {
            panel.border_1().border_color(rgb(p.line))
        })
}

pub(super) fn numbers<T: Styled>(element: T) -> T {
    element.font_features(FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)])))
}

pub(super) fn message(
    (icon, ink, edge): (Icon, u32, f32),
    title: Stateful<Div>,
    words: impl Into<Option<Stateful<Div>>>,
    p: UiPalette,
) -> Div {
    let words = words.into().map(|words| numbers(words).text_color(rgb(p.muted)));
    div()
        .flex()
        .items_start()
        .gap(px(12.))
        .child(p.icon(icon, ink, edge).flex_none().mt(beside_a_line(p)))
        .child(
            stack(2.)
                .flex_1()
                .child(title.font_weight(p.interface.emphasis()))
                .children(words),
        )
}

pub(super) fn actions() -> Div {
    div().flex().flex_wrap().gap(px(8.))
}

pub(super) fn progress(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    done: f64,
    total: f64,
    p: UiPalette,
) -> Stateful<Div> {
    let part = if total > 0. { (done / total).clamp(0., 1.) } else { 0. };
    div()
        .id(id)
        .role(Role::ProgressIndicator)
        .aria_label(name)
        .aria_numeric_value(done)
        .aria_min_numeric_value(0.)
        .aria_max_numeric_value(total)
        .w_full()
        .h(px(6.))
        .rounded(px(3.))
        .overflow_hidden()
        .bg(rgb(mix(p.canvas, p.line, 0.45)))
        .child(div().h_full().w(relative(part as f32)).rounded(px(3.)).bg(rgb(p.focus)))
}

pub(super) struct Lines {
    p: UiPalette,
    rows: Div,
    is_first: bool,
}

pub(super) fn lines(p: UiPalette) -> Lines {
    Lines {
        p,
        rows: div().flex().flex_col(),
        is_first: true,
    }
}

impl Lines {
    pub(super) fn child(self, row: Stateful<Div>) -> Self {
        let Self { p, rows, is_first } = self;
        let row = row.when(!is_first, |row| row.border_t_1().border_color(rgb(rule(p))));
        Self {
            p,
            rows: rows.child(row),
            is_first: false,
        }
    }

    pub(super) fn children(self, rows: impl IntoIterator<Item = Stateful<Div>>) -> Self {
        rows.into_iter().fold(self, Self::child)
    }
}

impl IntoElement for Lines {
    type Element = Div;

    fn into_element(self) -> Div {
        self.rows
    }
}

pub(super) fn strip(
    id: &'static str,
    role: Role,
    (icon, ink): (Icon, u32),
    words: impl Into<SharedString>,
    end: impl IntoIterator<Item = Stateful<Div>>,
    layout: Layout,
    p: UiPalette,
) -> AnyElement {
    let words = text(id, role, words)
        .min_w_0()
        .when(layout == Layout::Compact, gpui::Styled::flex_grow_1);
    let end: Vec<_> = end.into_iter().collect();
    let end = (!end.is_empty()).then(|| div().flex().flex_none().max_w_full().gap(px(10.)).children(end));
    let line = across()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(p.icon(icon, ink, 16.).flex_none())
        .child(
            div()
                .flex()
                .flex_1()
                .flex_wrap()
                .min_w_0()
                .items_center()
                .gap_x(px(10.))
                .child(words)
                .children(end),
        );
    div()
        .flex_none()
        .px(px(layout.inset()))
        .py(px(8.))
        .bg(rgb(p.surface))
        .text_size(p.interface.px(12.))
        .child(line)
        .into_any_element()
}

pub(super) fn reveals(seen: &mut Option<FocusHandle>, w: &Window, cx: &App) -> bool {
    let now = w.focused(cx);
    let has_moved = w.last_input_was_keyboard() && now != *seen;
    *seen = now;
    has_moved
}

pub(super) fn scrolled(
    id: &'static str,
    handle: &ScrollHandle,
    above: Vec<AnyElement>,
    content: impl IntoElement,
    is_revealing: bool,
    layout: Layout,
    p: UiPalette,
) -> AnyElement {
    let inset = px(layout.inset());
    let is_compact = layout == Layout::Compact;
    let content = div()
        .px(inset)
        .pt(px(8.))
        .pb(px(if is_compact { 24. } else { 32. }))
        .child(across().child(content));
    let content = div().children(above).child(content);
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .child(
            div()
                .id(id)
                .size_full()
                .overflow_y_scroll()
                .track_scroll(handle)
                .child(scroll::follow(content, handle, is_revealing, None)),
        )
        .child(scroll::bar("page-bar", handle, p, is_compact))
        .into_any_element()
}

pub(super) fn across() -> Div {
    div().w_full().max_w(px(CONTENT_WIDTH)).mx_auto()
}
