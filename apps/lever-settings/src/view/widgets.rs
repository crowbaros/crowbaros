// SPDX-License-Identifier: MIT

use super::icons::Icon;
use crate::state::LeverSettingsState;
use crowbar_protocol::lever::{HarnessInstanceStatus, HarnessKind, InstanceState};
use crowbar_ui::{
    FONT_MONO, RADIUS_CARD, RADIUS_CONTROL, TEXT_BODY, TEXT_LABEL, TEXT_SUPPORTING, TEXT_TECHNICAL, UiPalette,
    compact::focus_ring, harness_marks,
};
use gpui::{
    Div, FocusHandle, Focusable, FontWeight, Role, SharedString, Stateful, Toggled, Window, div, prelude::*, px, rgb,
};
use gpui::{ScrollHandle, canvas, point};
use std::cell::Cell;

const SCROLL_EDGE: f32 = 18.;

pub(super) fn reveal_on_focus(bounds: gpui::Bounds<gpui::Pixels>, window: &mut Window) {
    let clip = window.content_mask().bounds;
    if !bounds.is_contained_within(&clip) || bounds.bottom() + px(SCROLL_EDGE) > clip.bottom() {
        window.request_autoscroll(bounds);
    }
}

pub(super) fn scrollable(
    palette: UiPalette,
    id: impl Into<String>,
    window: &mut Window,
    cx: &mut gpui::App,
) -> Stateful<Div> {
    scroll_region(palette, id.into(), false, window, cx).0
}

pub(super) fn reading_region(palette: UiPalette, window: &mut Window, cx: &mut gpui::App) -> Stateful<Div> {
    let (region, scroll) = scroll_region(palette, "paired-home-review".into(), false, window, cx);
    region.on_key_down(move |event, window, cx| {
        if crowbar_ui::scroll::read(&scroll, event) {
            cx.stop_propagation();
            window.refresh();
        }
    })
}

fn scroll_region(
    palette: UiPalette,
    id: String,
    reveal_focus: bool,
    window: &mut Window,
    cx: &mut gpui::App,
) -> (Stateful<Div>, ScrollHandle) {
    let state = window.use_keyed_state(format!("scroll-{id}"), cx, |_, _| {
        (ScrollHandle::new(), Cell::new(None::<FocusHandle>))
    });
    let (handle, previous) = state.read(cx);
    let moved = previous
        .replace(window.focused(cx))
        .is_none_or(|focus| !focus.is_focused(window));
    let scroll = handle.clone();
    let indicator = handle.clone();
    let region = div()
        .on_children_prepainted(move |_, window, _| {
            let Some(target) = window.take_autoscroll().filter(|_| moved || reveal_focus) else {
                return;
            };
            let clip = scroll.bounds();
            let dy = if target.top() < clip.top() {
                clip.top() - target.top() + px(10.)
            } else if target.bottom() + px(SCROLL_EDGE) > clip.bottom() {
                clip.bottom() - target.bottom() - px(SCROLL_EDGE + 4.)
            } else {
                return;
            };
            let y = (scroll.offset().y + dy).clamp(-scroll.max_offset().y, px(0.));
            if y != scroll.offset().y {
                scroll.set_offset(point(px(0.), y));
                window.request_animation_frame();
            }
        })
        .id(id)
        .overflow_y_scroll()
        .track_scroll(handle)
        .child(
            canvas(
                |_, _, _| (),
                move |_, (), w, _| {
                    let extra = indicator.max_offset().y;
                    let clip = indicator.bounds();
                    let h = clip.size.height;
                    if extra > px(1.) && h > px(32.) {
                        let track = h - px(8.);
                        let thumb = (track * (h / (h + extra))).max(px(24.));
                        let progress = (-indicator.offset().y / extra).clamp(0., 1.);
                        let origin = point(clip.right() - px(5.), clip.top() + px(4.) + (track - thumb) * progress);
                        let bounds = gpui::Bounds::new(origin, gpui::size(px(3.), thumb));
                        w.paint_quad(gpui::fill(bounds, rgb(palette.muted).opacity(0.55)).corner_radii(px(2.)));
                    }
                },
            )
            .absolute(),
        );
    (region, handle.clone())
}

pub(super) fn detail_scroll(
    palette: UiPalette,
    id: String,
    body: Div,
    reveal_focus: bool,
    window: &mut Window,
    cx: &mut gpui::App,
) -> Stateful<Div> {
    let (region, scroll) = scroll_region(palette, id, reveal_focus, window, cx);
    region.flex_shrink(1.).min_h_0().child(body).child(
        canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                let clip = scroll.bounds();
                let remaining = scroll.max_offset().y + scroll.offset().y;
                if remaining <= px(1.) || clip.size.height < px(40.) {
                    return;
                }
                let edge = px(16.).min(remaining);
                let bounds = gpui::Bounds::new(
                    point(clip.left(), clip.bottom() - edge),
                    gpui::size(clip.size.width - px(8.), edge),
                );
                window.paint_quad(gpui::fill(
                    bounds,
                    gpui::linear_gradient(
                        180.,
                        gpui::linear_color_stop(gpui::rgba(palette.surface << 8), 0.),
                        gpui::linear_color_stop(rgb(palette.surface), 1.),
                    ),
                ));
            },
        )
        .absolute(),
    )
}

struct Tip {
    text: SharedString,
    palette: UiPalette,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let p = self.palette;
        div().pt(px(6.)).child(
            div()
                .max_w(p.grow(420.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(8.))
                .bg(rgb(p.surface_elevated))
                .border_1()
                .border_color(rgb(p.line))
                .font_family(crowbar_ui::FONT_UI)
                .text_size(p.interface.px(TEXT_SUPPORTING))
                .text_color(rgb(p.text))
                .child(self.text.clone()),
        )
    }
}

pub(super) fn tip(
    text: impl Into<SharedString>,
    palette: UiPalette,
) -> impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyView {
    let text = text.into();
    move |_, cx| {
        cx.new(|_| Tip {
            text: text.clone(),
            palette,
        })
        .into()
    }
}

pub(super) fn input_field(input: gpui::Entity<crowbar_ui::TextInput>) -> Div {
    let field = input.clone();
    div()
        .flex()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, cx| {
                    let palette = field.read(cx).palette;
                    let focused = field.focus_handle(cx).is_focused(window);
                    let (width, color) = if focused {
                        (2., palette.focus)
                    } else {
                        (1., palette.line)
                    };
                    window.paint_quad(gpui::quad(
                        bounds,
                        px(8.),
                        rgb(palette.canvas),
                        px(width),
                        rgb(color),
                        gpui::BorderStyle::Solid,
                    ));
                },
            )
            .absolute()
            .inset_0(),
        )
        .child(input.clone())
        .on_children_prepainted(move |children, window, cx| {
            if let Some(bounds) = children.last()
                && input.focus_handle(cx).is_focused(window)
            {
                reveal_on_focus(*bounds, window);
            }
        })
}

#[derive(Clone, Copy)]
pub(crate) struct WidgetCtx<'a> {
    pub(crate) focus: &'a FocusHandle,
    pub(crate) focused: bool,
    pub(crate) palette: UiPalette,
}

impl<'a> WidgetCtx<'a> {
    pub(crate) fn new(focus: &'a FocusHandle, focused: bool, palette: UiPalette) -> Self {
        Self {
            focus,
            focused,
            palette,
        }
    }
}

pub(crate) fn attach_activation(
    el: Stateful<Div>,
    focus: &FocusHandle,
    focused: bool,
    enabled: bool,
    stop_prop: bool,
    palette: UiPalette,
    on_activate: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let el = el
        .border_1()
        .border_color(gpui::transparent_black())
        .focus_visible(move |s| focus_ring(s, palette));
    attach_activation_custom_border(el, focus, focused, enabled, stop_prop, on_activate)
}

/// Attaches mouse click + `Enter`/`Space` keyboard activation without altering
/// the caller's own border styling (used by swatches, buttons, and selects).
pub(crate) fn attach_activation_custom_border(
    mut el: Stateful<Div>,
    focus: &FocusHandle,
    focused: bool,
    enabled: bool,
    stop_prop: bool,
    on_activate: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    if stop_prop {
        el = el.on_click(|_, _, cx| cx.stop_propagation());
    }
    crowbar_ui::bind_activate(el.aria_disabled(!enabled), enabled, on_activate)
        .when(enabled, |d| d.track_focus(focus))
        .when(focused && enabled, |d| {
            d.child(
                canvas(
                    |bounds, w, _| {
                        reveal_on_focus(bounds, w);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
        })
}

#[cfg(test)]
pub(crate) fn harness_monogram(kind: HarnessKind) -> &'static str {
    harness_marks::monogram(kind)
}

pub(crate) fn accent_u32(accent: &str, kind: HarnessKind) -> u32 {
    harness_marks::accent_color_for(kind, accent)
}

pub(crate) fn harness_icon(
    kind: HarnessKind,
    accent: &str,
    twin: bool,
    size_px: f32,
    ground: u32,
    palette: UiPalette,
) -> Div {
    harness_marks::harness_icon(kind, accent, twin, size_px, ground, palette.is_dark)
}

/// Whether another of `instances` is of the same kind as `inst`, so its icon
/// needs its accent beside the mark.
pub(crate) fn has_twin(inst: &HarnessInstanceStatus, instances: &[HarnessInstanceStatus]) -> bool {
    harness_marks::has_twin(
        &inst.config.id,
        inst.config.kind,
        instances
            .iter()
            .map(|other| (other.config.id.as_str(), other.config.kind)),
    )
}

pub(crate) fn state_tone(state: InstanceState, palette: UiPalette) -> u32 {
    match state {
        InstanceState::SignedIn | InstanceState::Ready => palette.success,
        InstanceState::SignInUnknown
        | InstanceState::NotSignedIn
        | InstanceState::Locked
        | InstanceState::NotInstalled => palette.warning,
        InstanceState::UnsupportedVersion => palette.danger,
        InstanceState::CheckingSignIn | InstanceState::Off => palette.muted,
    }
}

pub(super) struct HarnessStatus {
    pub(super) accessible: String,
    pub(super) models_need_attention: bool,
    summary: String,
    full: String,
    tone: u32,
}

impl HarnessStatus {
    pub(super) fn new(state: &LeverSettingsState, inst: &HarnessInstanceStatus, palette: UiPalette) -> Self {
        let id = &inst.config.id;
        let label = state.instance_label(id);
        let (summary, full, tone, models_need_attention) = if let Some(notice) = state.model_notice(inst) {
            let refreshing = state.offers.get(id).is_some_and(|o| o.refreshing);
            let note = if refreshing { "Refreshing…" } else { notice };
            (
                note.to_string(),
                format!("{note} · {label}"),
                if refreshing { palette.muted } else { palette.warning },
                !refreshing,
            )
        } else {
            let summary = match inst.state {
                InstanceState::UnsupportedVersion => "Update needed",
                InstanceState::SignedIn => "Signed in",
                _ => &label,
            };
            (summary.to_string(), label, state_tone(inst.state, palette), false)
        };
        let version = inst
            .version
            .as_ref()
            .map_or_else(String::new, |v| format!(", version {v}"));
        let accessible = format!("{}, {id}, {full}{version}", inst.config.name);
        Self {
            accessible,
            models_need_attention,
            summary,
            full,
            tone,
        }
    }

    pub(super) fn line(&self, compact: bool, palette: UiPalette) -> Div {
        let ink = if self.tone == palette.success {
            palette.muted
        } else {
            self.tone
        };
        let text = if compact { &self.summary } else { &self.full };
        let mut label = gpui::StyledText::new(text.clone());
        if self.models_need_attention && !compact {
            label = label.with_highlights([(
                self.summary.len()..text.len(),
                gpui::HighlightStyle::color(rgb(palette.muted).into()),
            )]);
        }
        div().min_w_0().flex().items_center().gap(px(5.)).child(
            div()
                .min_w_0()
                .truncate()
                .text_size(palette.interface.px(TEXT_SUPPORTING))
                .text_color(rgb(ink))
                .child(label),
        )
    }
}

pub(super) const PAGE_WIDTH: f32 = 872.;

pub(crate) fn page(state: &LeverSettingsState, palette: UiPalette) -> Div {
    div()
        .w_full()
        .max_w(px(PAGE_WIDTH))
        .flex()
        .flex_col()
        .gap(px(20.))
        .when(!state.connected, |d| {
            d.child(disconnected_notice(state.connection_error.as_deref(), palette))
        })
}

pub(crate) fn page_title(title: &'static str, palette: UiPalette) -> Stateful<Div> {
    section_title(title, palette)
        .text_size(palette.interface.px(20.))
        .line_height(palette.interface.line(32.))
        .font_weight(FontWeight::BOLD)
}

pub(crate) fn section_title(title: &'static str, palette: UiPalette) -> Stateful<Div> {
    div()
        .id(title)
        .role(Role::Heading)
        .aria_label(title)
        .text_size(palette.interface.px(16.))
        .line_height(palette.interface.line(23.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(palette.text))
        .child(title)
}

pub(crate) fn settings_group(palette: UiPalette) -> Div {
    div()
        .w_full()
        .rounded(px(RADIUS_CARD))
        .bg(rgb(palette.surface))
        .py(px(6.))
        .flex()
        .flex_col()
}

/// Horizontal settings row: title + optional description on the left, control on the right.
pub(crate) fn settings_row(
    title: impl IntoElement,
    description: Option<&str>,
    control: impl IntoElement,
    palette: UiPalette,
) -> Div {
    div()
        .w_full()
        .px(px(16.0))
        .py(px(8.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(palette.interface.px(TEXT_BODY))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child(title),
                )
                .when_some(description, |d, desc| {
                    d.child(
                        div()
                            .text_size(palette.interface.px(TEXT_SUPPORTING))
                            .text_color(rgb(palette.muted))
                            .child(desc.to_string()),
                    )
                }),
        )
        .child(div().flex_none().child(control))
}

/// Compact pill switch (34x20px, no redundant On/Off text).
pub(crate) fn switch(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    on: bool,
    enabled: bool,
    ctx: WidgetCtx<'_>,
    on_toggle: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let palette = ctx.palette;
    let id = id.into();
    let label = label.into();
    let track_bg = if on { palette.accent } else { palette.canvas };
    let thumb_bg = if on { palette.on_accent } else { palette.muted };
    let border = if on { palette.accent } else { palette.line };
    let toggled = if on { Toggled::True } else { Toggled::False };

    let track = div()
        .relative()
        .w(px(34.0))
        .h(px(20.0))
        .rounded_full()
        .bg(rgb(track_bg))
        .border_1()
        .border_color(rgb(border))
        .px(px(2.0))
        .flex()
        .items_center()
        .when(ctx.focused && enabled, |d| focus_ring(d, palette))
        .when(on, gpui::Styled::justify_end)
        .when(!on, gpui::Styled::justify_start)
        .child(div().w(px(14.0)).h(px(14.0)).rounded_full().bg(rgb(thumb_bg)));
    let el = div()
        .id(id)
        .flex_none()
        .role(Role::Switch)
        .aria_label(label.clone())
        .tooltip(tip(label, palette))
        .aria_toggled(toggled)
        .h(px(28.))
        .flex()
        .items_center()
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.88)))
        .when(!enabled, |d| d.opacity(0.45))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(track);
    attach_activation_custom_border(el, ctx.focus, ctx.focused, enabled, true, on_toggle)
}

pub(crate) fn ghost_action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    danger: bool,
    enabled: bool,
    ctx: WidgetCtx<'_>,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    named_action(id, label.clone(), label, danger, enabled, ctx, on_click)
}

pub(super) fn named_action(
    id: impl Into<SharedString>,
    text: impl Into<SharedString>,
    label: impl Into<SharedString>,
    danger: bool,
    enabled: bool,
    ctx: WidgetCtx<'_>,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let palette = ctx.palette;
    let ink = if !enabled {
        palette.muted
    } else if danger {
        palette.danger
    } else {
        crowbar_ui::crowbar_theme::ensure_contrast(palette.accent, palette.surface, 4.5)
    };
    ghost_icon_action(id, text.into(), label, danger, enabled, ctx, on_click)
        .h(palette.grow(32.))
        .rounded(px(8.))
        .when(!enabled, |d| d.opacity(DISABLED_TEXT))
        .text_color(rgb(ink))
        .font_weight(FontWeight::SEMIBOLD)
}

/// Quiet borderless ghost action with an explicit AccessKit `aria_label` (used
/// for icon/glyph-only controls like `×`, `+`, `↺`, `↑`, `↓`).
pub(crate) fn ghost_icon_action(
    id: impl Into<SharedString>,
    glyph: impl IntoElement,
    aria_label: impl Into<SharedString>,
    danger: bool,
    enabled: bool,
    ctx: WidgetCtx<'_>,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let palette = ctx.palette;
    let fg = if danger { palette.danger } else { palette.muted };
    let label = aria_label.into();
    let el = div()
        .id(id.into())
        .role(Role::Button)
        .aria_label(label.clone())
        .when(label.chars().count() > 10, |d| d.tooltip(tip(label, palette)))
        .h(palette.grow(28.))
        .flex_none()
        .px(px(8.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(gpui::transparent_black())
        .focus_visible(move |s| focus_ring(s, palette))
        .flex()
        .items_center()
        .justify_center()
        .text_size(palette.interface.px(TEXT_SUPPORTING))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(fg))
        .when(enabled, |d| {
            d.cursor_pointer().hover(move |s| {
                s.bg(rgb(palette.surface_elevated))
                    .text_color(rgb(if danger { palette.danger } else { palette.text }))
            })
        })
        .when(!enabled, |d| d.opacity(0.38))
        .child(glyph);
    attach_activation_custom_border(el, ctx.focus, ctx.focused, enabled, false, on_click)
}

pub(crate) fn dropdown_box() -> Div {
    div().w_full().p(px(4.)).flex().flex_col().gap(px(2.))
}

pub(crate) fn dropdown_wrap(
    trigger: Stateful<Div>,
    menu: Option<Div>,
    view: &super::LeverSettingsView,
    window: &mut Window,
    cx: &mut gpui::Context<super::LeverSettingsView>,
) -> Div {
    let field = div().child(trigger);
    let Some(menu) = menu else { return field };
    let palette = view.palette;
    let anchor = std::rc::Rc::new(Cell::new(None::<gpui::Bounds<gpui::Pixels>>));
    let trigger_anchor = anchor.clone();
    let max_width = match view.open_dropdown {
        Some(super::Dropdown::ImageLimit | super::Dropdown::ImageFolder) => 416.,
        Some(super::Dropdown::Budget { project: true, .. }) => 320.,
        _ => SELECT_WIDTH,
    };
    let width = (window.viewport_size().width - px(32.)).clamp(palette.grow(SELECT_WIDTH), palette.grow(max_width));
    let options = scrollable(palette, format!("menu-{:?}", view.open_dropdown), window, cx)
        .bg(rgb(palette.canvas))
        .track_focus(&view.menu_focus)
        .w(width)
        .max_h((window.viewport_size().height / 2. - px(48.)).min(palette.grow(296.)))
        .occlude()
        .rounded(px(RADIUS_CONTROL))
        .border_1()
        .border_color(rgb(palette.line))
        .shadow_md()
        .on_mouse_down_out(cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
            if anchor.get().is_none_or(|b| !b.contains(&e.position)) {
                this.open_dropdown = None;
                cx.notify();
            }
        }))
        .child(menu);
    let target = gpui::Bounds::new(
        gpui::Point::default(),
        gpui::size(palette.grow(SELECT_WIDTH), palette.grow(SELECT_HEIGHT)),
    );
    field
        .on_children_prepainted(move |bounds, _, _| trigger_anchor.set(bounds.first().copied()))
        .child(
            div().absolute().top_0().left_0().child(gpui::deferred(
                gpui::anchored()
                    .position_mode(gpui::AnchoredPositionMode::Local)
                    .anchor(gpui::Anchor::TopRight)
                    .attach(target, gpui::Anchor::BottomRight)
                    .offset(point(px(0.), px(4.)))
                    .child(options),
            )),
        )
}

const SELECT_WIDTH: f32 = 228.;
const SELECT_HEIGHT: f32 = 32.;

pub(super) const DISABLED_TEXT: f32 = 0.86;

fn disabled_button(button: Stateful<Div>, palette: UiPalette) -> Stateful<Div> {
    button
        .bg(rgb(palette.muted).opacity(0.08))
        .border_color(gpui::transparent_black())
        .text_color(rgb(palette.muted))
        .opacity(DISABLED_TEXT)
}

pub(crate) fn subtle_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    primary: bool,
    danger: bool,
    enabled: bool,
    ctx: WidgetCtx<'_>,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let palette = ctx.palette;
    let label = label.into();
    let (bg, fg) = if primary {
        (rgb(palette.accent), palette.on_accent)
    } else if danger {
        (rgb(palette.danger), palette.on_danger())
    } else {
        (rgb(palette.focus).opacity(0.09), palette.text)
    };
    let el = div()
        .id(id.into())
        .role(Role::Button)
        .aria_label(label.clone())
        .h(palette.grow(32.))
        .flex_none()
        .px(px(12.0))
        .rounded(px(8.0))
        .bg(bg)
        .border_1()
        .border_color(gpui::transparent_black())
        .focus_visible(move |s| focus_ring(s, palette))
        .flex()
        .items_center()
        .justify_center()
        .text_size(palette.interface.px(TEXT_SUPPORTING))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(fg))
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.86)))
        .when(!enabled, |button| disabled_button(button, palette))
        .child(label);
    attach_activation_custom_border(el, ctx.focus, ctx.focused, enabled, false, on_click)
}

#[derive(Clone)]
pub(crate) struct Choice {
    pub(crate) label: SharedString,
    pub(crate) starred: bool,
}

impl<T: Into<SharedString>> From<T> for Choice {
    fn from(label: T) -> Self {
        Self {
            label: label.into(),
            starred: false,
        }
    }
}

impl Choice {
    fn accessible_name(&self) -> SharedString {
        if self.starred {
            format!("{} · Starred", self.label).into()
        } else {
            self.label.clone()
        }
    }
}

/// Clean single-trigger Select control (one quiet field showing current value + chevron).
pub(crate) fn select_trigger(
    id: impl Into<SharedString>,
    aria_label: impl Into<SharedString>,
    value_label: impl Into<Choice>,
    open: bool,
    enabled: bool,
    ctx: WidgetCtx<'_>,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let palette = ctx.palette;
    let choice = value_label.into();
    let open = open && enabled;
    let el = div()
        .id(id.into())
        .role(Role::ComboBox)
        .aria_label(aria_label.into())
        .aria_value(choice.accessible_name())
        .when(choice.label.chars().count() >= 21, |d| {
            d.tooltip(tip(choice.label.clone(), palette))
        })
        .aria_expanded(open)
        .w(palette.grow(SELECT_WIDTH))
        .h(palette.grow(SELECT_HEIGHT))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(rgb(palette.canvas))
        .border_1()
        .border_color(gpui::transparent_black())
        .when(open, |d| d.border_color(rgb(palette.focus)))
        .focus_visible(move |s| focus_ring(s, palette))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.9)))
        .when(!enabled, |d| {
            d.bg(rgb(palette.surface_elevated))
                .border_color(rgb(palette.surface_elevated))
        })
        .when(choice.starred, |d| {
            d.child(Icon::Star(true).draw(14., if enabled { palette.signal_fg() } else { palette.muted }))
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(palette.interface.px(TEXT_BODY))
                .text_color(rgb(if enabled { palette.text } else { palette.muted }))
                .text_ellipsis_middle()
                .child(choice.label),
        )
        .when(enabled, |d| {
            d.child(div().flex_none().child(Icon::Expand(open).draw(14., palette.muted)))
        });
    attach_activation_custom_border(el, ctx.focus, ctx.focused, enabled, false, on_click)
}

pub(crate) fn select_option(
    id: impl Into<SharedString>,
    label: impl Into<Choice>,
    selected: bool,
    ctx: WidgetCtx<'_>,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let palette = ctx.palette;
    let choice = label.into();
    let el = div()
        .id(id.into())
        .role(Role::ListBoxOption)
        .aria_label(choice.accessible_name())
        .when(choice.label.chars().count() >= 21, |d| {
            d.tooltip(tip(choice.label.clone(), palette))
        })
        .aria_selected(selected)
        .w_full()
        .h(palette.grow(30.))
        .px(px(10.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(if ctx.focused {
            rgb(palette.focus)
        } else {
            gpui::transparent_black().into()
        })
        .when(selected, |d| d.bg(gpui::rgba(palette.selection_bg())))
        .cursor_pointer()
        .hover(move |s| s.bg(rgb(palette.surface)))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .when(choice.starred, |d| {
            d.child(Icon::Star(true).draw(14., palette.signal_fg()))
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(palette.interface.px(TEXT_BODY))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(rgb(palette.text))
                .text_ellipsis_middle()
                .child(choice.label),
        )
        .when(selected, |d| {
            d.child(div().flex_none().child(Icon::Check.draw(14., palette.signal_fg())))
        });
    attach_activation_custom_border(el, ctx.focus, ctx.focused, true, false, on_click)
}

pub(crate) fn mono_value(value: impl Into<SharedString>, palette: UiPalette) -> Div {
    div()
        .font_family(FONT_MONO)
        .text_size(palette.mono.px(TEXT_TECHNICAL))
        .text_color(rgb(palette.muted))
        .child(value.into())
}

pub(super) fn message(id: &'static str, text: String, color: u32, palette: UiPalette) -> Stateful<Div> {
    status_text(id, &text, color, palette).child(text)
}

pub(super) fn status_text(id: &'static str, text: &str, color: u32, palette: UiPalette) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Status)
        .aria_label(text.to_owned())
        .min_w_0()
        .max_h(palette.grow(80.))
        .overflow_y_scroll()
        .text_size(palette.interface.px(TEXT_SUPPORTING))
        .text_color(rgb(color))
}

pub(crate) fn disconnected_notice(detail: Option<&str>, palette: UiPalette) -> Div {
    let Some(detail) = detail else {
        return div()
            .w_full()
            .flex_none()
            .px(px(16.))
            .py(px(12.))
            .rounded(px(RADIUS_CONTROL))
            .bg(rgb(palette.surface))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(Icon::progress(16., palette.signal_fg()))
            .child(
                message(
                    "connection-status",
                    "Connecting to Lever…".into(),
                    palette.text,
                    palette,
                )
                .text_size(palette.interface.px(TEXT_LABEL))
                .font_weight(FontWeight::SEMIBOLD),
            );
    };
    div()
        .w_full()
        .flex_none()
        .px(px(16.))
        .py(px(12.))
        .rounded(px(RADIUS_CONTROL))
        .bg(rgb(palette.surface))
        .flex()
        .items_start()
        .gap(px(8.))
        .child(div().pt(px(2.)).child(Icon::Warning.draw(16., palette.warning)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(palette.interface.px(TEXT_LABEL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child("Lever is unavailable")
                        .when(detail == crate::backend::RECONNECT_HINT, |d| {
                            d.child(div().flex_1())
                                .child(Icon::progress(14., palette.signal_fg()))
                                .child(
                                    message("retry-status", "Reconnecting…".into(), palette.muted, palette)
                                        .font_weight(FontWeight::NORMAL),
                                )
                        }),
                )
                .child(message("connection-detail", detail.to_string(), palette.muted, palette)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instance(id: &str, kind: &str) -> HarnessInstanceStatus {
        serde_json::from_value(serde_json::json!({
            "id": id, "kind": kind, "name": id, "program": id, "state": "ready", "enabled": true,
        }))
        .unwrap()
    }

    #[test]
    fn disabled_actions_remain_legible_on_both_backgrounds() {
        use crowbar_ui::crowbar_theme::{builtin::builtin_themes, contrast_ratio};

        for theme in builtin_themes() {
            let palette = UiPalette::from_theme(&theme);
            for ground in [palette.canvas, palette.surface] {
                let tint = |opacity| u32::from(rgb(ground).blend(rgb(palette.muted).opacity(opacity))) >> 8;
                let text = tint(DISABLED_TEXT);
                let ratio = contrast_ratio(text, tint(DISABLED_TEXT * 0.08));
                assert!(ratio >= 4., "{} {ratio}", theme.id);
                assert!(contrast_ratio(text, ground) < contrast_ratio(palette.muted, ground));
            }
        }
    }

    #[test]
    fn a_harness_carries_its_accent_beside_its_mark_only_beside_another_of_its_kind() {
        let mut list = vec![instance("opencode", "opencode"), instance("claude-code", "claude-code")];
        assert!(!has_twin(&list[0], &list));
        assert!(!has_twin(&list[1], &list));
        list.push(instance("claude-work", "claude-code"));
        assert!(has_twin(&list[1], &list));
        assert!(has_twin(&list[2], &list));
        assert!(!has_twin(&list[0], &list), "OpenCode is still the only one");
    }

    #[test]
    fn the_kinds_with_a_mark_are_drawn_as_it_and_a_command_keeps_its_letters() {
        assert!(harness_marks::for_kind(HarnessKind::ClaudeCode).is_some());
        assert!(harness_marks::for_kind(HarnessKind::OpenCode).is_some());
        let picture = harness_marks::for_kind(HarnessKind::Antigravity).unwrap();
        assert_eq!(picture.path, harness_marks::ANTIGRAVITY.path);
        let bytes = gpui::AssetSource::load(&harness_marks::HarnessMarkAssets, picture.path)
            .unwrap()
            .unwrap();
        assert!(bytes.starts_with(b"\x89PNG"));
        assert!(harness_marks::for_kind(HarnessKind::Acp).is_none());
        assert_eq!(harness_monogram(HarnessKind::Acp), "ACP");
    }
}
