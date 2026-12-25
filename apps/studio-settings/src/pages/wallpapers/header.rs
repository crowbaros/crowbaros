// SPDX-License-Identifier: MIT
//! The wallpaper on the desktop: a sample of it, and how every display shows it.

use super::{WallpapersPage, create, full_text, is_cut, text_width};
use crate::{
    Settings,
    pages::{
        appearance::{
            state::Choice,
            tools::{Tools, content_width},
        },
        common::{tab_focus, toggled},
    },
    scroll,
};
use crowbar_theme::{
    accessibility::ContrastMode,
    typography::TextSize,
    wallpaper::{Dim, Fit, Origin, SetupEdits},
};
use crowbar_ui::{
    ButtonLabel, Icon, bind_activate,
    compact::{focus_ring, signal},
    toggle_pill,
};
use gpui::{
    Bounds, Context, DispatchPhase, Div, FocusHandle, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Role, Stateful, Task, Window, canvas, div, fill, point, prelude::*, px, rgb,
    size,
};
use std::{cell::Cell, rc::Rc, time::Duration};

const SAMPLE_GAP: f32 = 24.;
const COLUMN_GAP: f32 = 32.;
const FIELD_LABEL: f32 = 42.;
const FIT_FRAME: f32 = 2.;
const FIT_INSET: f32 = 12.;
const DIM_RAIL: f32 = 152.;
const DIM_GAP: f32 = 6.;
const DIM_VALUE: f32 = 34.;
const SWITCHES: f32 = 236.;
const DIM_STEP: u8 = 5;
const DIM_SETTLES: Duration = Duration::from_millis(400);

pub(super) struct Controls {
    pub(super) theme: FocusHandle,
    fit: [FocusHandle; Fit::ALL.len()],
    dim: FocusHandle,
    tint: FocusHandle,
    keep: FocusHandle,
    adjust: FocusHandle,
    pub(super) open: bool,
    pub(super) stacked: bool,
    pub(super) dimming: Option<Dimming>,
}

pub(super) struct Dimming {
    rail: Option<Bounds<Pixels>>,
    _settle: Option<Task<()>>,
}

fn dim_at(rail: Bounds<Pixels>, x: Pixels) -> Dim {
    let along = ((x - rail.left()) / rail.size.width).clamp(0., 1.);
    Dim::new((along * f32::from(Dim::MOST.percent())).round() as u8).unwrap_or(Dim::MOST)
}

#[derive(Clone, Copy)]
enum Switch {
    Tint,
    Keep,
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            theme: tab_focus(cx),
            fit: std::array::from_fn(|_| tab_focus(cx)),
            dim: tab_focus(cx),
            tint: tab_focus(cx),
            keep: tab_focus(cx),
            adjust: tab_focus(cx),
            open: false,
            stacked: false,
            dimming: None,
        }
    }

    pub(super) fn open_around_focus(&mut self, window: &Window) {
        let others = [&self.dim, &self.tint, &self.keep];
        self.open |= self.fit.iter().chain(others).any(|focus| focus.is_focused(window));
    }

    pub(super) fn beside_lost(&self, undo_lost: bool, window: &Window) -> Option<FocusHandle> {
        let shown = [&self.theme, &self.dim, &self.tint, &self.keep, &self.adjust];
        let mut controls = shown.into_iter().chain(&self.fit);
        let near = if self.stacked { &self.adjust } else { &self.dim };
        let lost = undo_lost || controls.any(|focus| focus.is_focused(window));
        lost.then(|| near.clone())
    }
}

impl WallpapersPage {
    pub(super) fn hold_dim(&mut self, dim: Dim, rail: Option<Bounds<Pixels>>, cx: &mut Context<Settings>) {
        self.move_on();
        self.appearance.state.hold_dim(dim);
        let _settle = rail.is_none().then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DIM_SETTLES).await;
                let _ = this.update(cx, |this, cx| this.pages.wallpapers.release_dim(cx));
            })
        });
        self.controls.dimming = Some(Dimming { rail, _settle });
        cx.notify();
    }
}

fn detail(page: &WallpapersPage) -> String {
    let state = &page.appearance.state;
    match state.wallpaper() {
        Some(Choice::Plain(_)) if state.setup().keep => "Keeps its colors".into(),
        Some(Choice::Plain(_)) => format!("Follows the colors of {}", state.title()),
        Some(Choice::Picture(source)) => match state.listed(&source) {
            Some(listed) => listed.file.origin(),
            None if state.wallpapers().is_none() => String::new(),
            None => "No longer in your library".into(),
        },
        None => match state.record().wallpaper_info().map(|info| info.origin) {
            Some(Origin::Personal | Origin::Ambiguous) => "Set from another app".into(),
            _ => "Included with CrowbarOS".into(),
        },
    }
}

pub(super) fn stacks(tools: &Tools<'_, '_>) -> bool {
    let width = tools.width();
    width - side_sample(width) - SAMPLE_GAP < adjustments_width(tools)
}

fn side_sample(width: f32) -> f32 {
    (width * 0.25).clamp(224., 344.).floor()
}

fn stacked_sample(width: f32) -> f32 {
    (width * 0.38).clamp(96., 200.).floor()
}

pub(super) fn sample_width(window: &Window, text: TextSize) -> f32 {
    side_sample(content_width(window, text))
}

fn adjustments_width(tools: &Tools<'_, '_>) -> f32 {
    let p = tools.palette;
    let grown = |width: f32| f32::from(p.grow(width));
    let label = |fit: Fit| text_width(fit.label(), 13., p.interface.emphasis(), tools) + 2. * FIT_INSET;
    let fit = Fit::ALL.map(label).into_iter().sum::<f32>() + 2. * FIT_FRAME;
    let dim = grown(DIM_RAIL) + DIM_GAP + grown(DIM_VALUE);
    grown(FIELD_LABEL) + fit.max(dim) + COLUMN_GAP + grown(SWITCHES) + 1.
}

pub(super) fn creates_beside(tools: &Tools<'_, '_>) -> bool {
    tools.width() >= tools.palette.text_size().grow(1600.)
}

fn name_block(page: &WallpapersPage, size: (f32, f32), room: f32, tools: &Tools<'_, '_>) -> Stateful<Div> {
    let p = tools.palette;
    let (name, detail) = (page.appearance.state.wallpaper_name(), detail(page));
    let themes = page.studio_file().map_or_default(|file| file.themes.join(", "));
    let cut = themes.split(", ").count() > 2
        || is_cut(&name, size.0, FontWeight::BOLD, room, tools)
        || is_cut(&detail, 13., p.interface.font().weight, room, tools);
    let full = cut.then(|| full_text(&name, if themes.is_empty() { &detail } else { &themes }, p));
    div()
        .id("wallpaper-name")
        .role(Role::Heading)
        .aria_label(format!("Wallpaper: {name}"))
        .when_some(full, gpui::StatefulInteractiveElement::tooltip)
        .min_w_0()
        .child(
            div()
                .truncate()
                .text_size(p.interface.px(size.0))
                .line_height(p.interface.line(size.1))
                .font_weight(FontWeight::BOLD)
                .child(name),
        )
        .child(
            div()
                .truncate()
                .text_size(p.interface.px(13.))
                .text_color(rgb(p.muted))
                .child(detail),
        )
}

pub(super) fn header(page: &WallpapersPage, tools: &Tools<'_, '_>) -> Div {
    let p = tools.palette;
    let width = tools.width();
    if page.controls.stacked {
        return stacked_header(page, width, tools);
    }
    let sample = side_sample(width);
    let beside = creates_beside(tools);
    let controls = f32::from(p.grow(640.));
    let column = if beside { controls } else { width - sample - SAMPLE_GAP };
    let roomy = column >= p.text_size().grow(510.);
    let buttons = p.text_size().grow(if roomy { 236. } else { 146. });
    let title = div()
        .flex()
        .items_start()
        .gap(px(12.))
        .child(name_block(page, (23., 30.), column - buttons, tools).flex_1())
        .child(create_button(page, roomy, tools).flex_none());
    let column = div()
        .min_w_0()
        .flex()
        .flex_col()
        .justify_between()
        .gap(px(12.))
        .child(title)
        .child(adjustments(page, tools));
    let row = div()
        .flex()
        .gap(px(SAMPLE_GAP))
        .child(page.appearance.desktop_sample(sample, tools));
    if !beside {
        return row.child(column.flex_1());
    }
    let heading = div()
        .flex_none()
        .text_size(p.interface.px(14.))
        .line_height(p.interface.line(30.))
        .font_weight(p.interface.emphasis())
        .child("Generate with the Agent");
    row.child(column.flex_none().w(px(controls))).child(
        div()
            .flex_1()
            .min_w_0()
            .max_w(p.grow(960.))
            .pl(px(24.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(heading)
            .child(page.create.render(create::Shape::Tall, tools)),
    )
}

fn stacked_header(page: &WallpapersPage, width: f32, tools: &Tools<'_, '_>) -> Div {
    let p = tools.palette;
    let sample = stacked_sample(width);
    let column = width - sample - 12.;
    let buttons = p.text_size().grow(224.);
    let actions = div()
        .flex()
        .flex_wrap()
        .gap(px(6.))
        .child(adjust_button(page, tools))
        .child(create_button(page, false, tools));
    let below = column < buttons;
    let (inside, under) = if below {
        (None, Some(actions))
    } else {
        (Some(actions), None)
    };
    let row = div()
        .flex()
        .gap(px(12.))
        .child(page.appearance.desktop_sample(sample, tools))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .justify_between()
                .gap(px(4.))
                .child(name_block(page, (18., 24.), column, tools))
                .children(inside),
        );
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(row)
        .children(under)
        .when(page.controls.open, |header| header.child(adjustments(page, tools)))
}

fn create_button(page: &WallpapersPage, roomy: bool, tools: &Tools<'_, '_>) -> Stateful<Div> {
    let name = "Create theme from wallpaper";
    let label = ButtonLabel::leading(Icon::Palette, if roomy { name } else { "Create theme…" });
    let enabled = page.studio_file().is_some() && !page.opening;
    tools
        .link("create-theme", &page.controls.theme, label, enabled, |this, _, cx| {
            this.pages.wallpapers.create_theme(cx);
        })
        .aria_label(name)
        .when(!roomy, |button| button.tooltip(full_text(name, "", tools.palette)))
}

fn adjust_button(page: &WallpapersPage, tools: &Tools<'_, '_>) -> Stateful<Div> {
    let open = page.controls.open;
    tools
        .link(
            "adjust-wallpaper",
            &page.controls.adjust,
            "Adjust",
            true,
            |this, _, cx| {
                let controls = &mut this.pages.wallpapers.controls;
                controls.open = !controls.open;
                cx.notify();
            },
        )
        .aria_expanded(open)
        .gap(px(6.))
        .child(crowbar_ui::compact::disclosure(tools.palette, open))
}

fn adjustments(page: &WallpapersPage, tools: &Tools<'_, '_>) -> Div {
    let p = tools.palette;
    let setup = page.appearance.state.setup();
    let plain = setup.plain.is_some();
    let field = |label: &'static str, control: gpui::AnyElement| {
        div()
            .flex()
            .items_center()
            .h(p.grow(32.))
            .child(
                div()
                    .w(p.grow(FIELD_LABEL))
                    .flex_none()
                    .text_size(p.interface.px(13.))
                    .font_weight(p.interface.emphasis())
                    .child(label),
            )
            .child(control)
    };
    let column = || div().flex().flex_col().gap(px(8.));
    div()
        .flex()
        .flex_wrap()
        .gap_x(px(COLUMN_GAP))
        .gap_y(px(8.))
        .child(
            column()
                .child(field(
                    "Fit",
                    fit_control(page, setup.adjustments.fit, !plain, tools).into_any_element(),
                ))
                .child(field("Dim", dim_slider(page, tools).into_any_element())),
        )
        .child(
            column()
                .w(p.grow(SWITCHES))
                .child(switch_row(page, Switch::Tint, setup.adjustments.tint, !plain, tools))
                .child(switch_row(page, Switch::Keep, setup.keep, true, tools)),
        )
}

fn fit_control(page: &WallpapersPage, current: Fit, enabled: bool, tools: &Tools<'_, '_>) -> Stateful<Div> {
    let Tools { palette: p, window, cx } = *tools;
    let enabled = enabled && page.appearance.state.editable();
    let marked = p.contrast == ContrastMode::High;
    let mut group = div()
        .id("wallpaper-fit")
        .role(Role::RadioGroup)
        .aria_label("Fit")
        .flex()
        .p(px(FIT_FRAME))
        .rounded(px(8.))
        .bg(rgb(p.surface))
        .when(!enabled, |group| group.opacity(0.5));
    for (index, fit) in Fit::ALL.into_iter().enumerate() {
        let selected = fit == current;
        let focus = &page.controls.fit[index];
        let focused = focus.is_focused(window);
        let segment = div()
            .id(("fit", index))
            .role(Role::RadioButton)
            .aria_label(fit.label())
            .aria_toggled(toggled(selected))
            .aria_disabled(!enabled)
            .track_focus(&focus.clone().tab_stop(selected))
            .map(|segment| scroll::target(segment, focused))
            .h(p.grow(28.))
            .px(px(FIT_INSET))
            .flex()
            .items_center()
            .rounded(px(6.))
            .text_size(p.interface.px(13.))
            .text_color(rgb(if selected { p.text } else { p.muted }))
            .when(selected, |segment| {
                segment.bg(rgba_over(p.text, 0x1f)).font_weight(p.interface.emphasis())
            })
            .when(enabled, |segment| {
                segment
                    .cursor_pointer()
                    .hover(move |segment| segment.text_color(rgb(p.text)))
            })
            .map(|segment| {
                let focused = focused && window.last_input_was_keyboard();
                segment
                    .when(marked && selected, |segment| {
                        segment.border_2().border_color(rgb(signal(p)))
                    })
                    .when(focused, |segment| focus_ring(segment, p))
            })
            .child(fit.label());
        let segment = segment.when(enabled, |segment| {
            segment.on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let last = Fit::ALL.len() - 1;
                let next = match event.keystroke.key.as_str() {
                    _ if event.keystroke.modifiers.modified() => return,
                    "left" | "up" => index.checked_sub(1).unwrap_or(last),
                    "right" | "down" => (index + 1) % Fit::ALL.len(),
                    _ => return,
                };
                cx.stop_propagation();
                let page = &mut this.pages.wallpapers;
                window.focus(&page.controls.fit[next], cx);
                page.set_fit(Fit::ALL[next], cx);
            }))
        });
        let settings = cx.weak_entity();
        group = group.child(bind_activate(segment, enabled, move |_, cx| {
            let _ = settings.update(cx, |this, cx| this.pages.wallpapers.set_fit(fit, cx));
        }));
    }
    group
}

fn switch_row(page: &WallpapersPage, switch: Switch, on: bool, enabled: bool, tools: &Tools<'_, '_>) -> Stateful<Div> {
    let Tools { palette: p, window, cx } = *tools;
    let enabled = enabled && page.appearance.state.editable();
    let (id, label, description, focus) = match switch {
        Switch::Tint => (
            "tint-wallpaper",
            "Tint to theme",
            "Draw the wallpaper toward the theme's colors",
            &page.controls.tint,
        ),
        Switch::Keep => (
            "keep-wallpaper",
            "Keep across theme changes",
            "Leave this wallpaper in place when the theme changes",
            &page.controls.keep,
        ),
    };
    let focused = focus.is_focused(window);
    let row = div()
        .id(id)
        .role(Role::Switch)
        .aria_label(label)
        .aria_description(description)
        .aria_toggled(toggled(on))
        .aria_disabled(!enabled)
        .track_focus(focus)
        .map(|row| scroll::target(row, focused))
        .flex()
        .items_center()
        .gap(px(10.))
        .h(p.grow(32.))
        .rounded(px(6.))
        .text_size(p.interface.px(13.))
        .font_weight(p.interface.emphasis())
        .when(enabled, gpui::Styled::cursor_pointer)
        .when(!enabled, |row| row.opacity(0.5))
        .when(focused && window.last_input_was_keyboard(), |row| focus_ring(row, p))
        .child(div().flex_1().min_w_0().child(label))
        .child(toggle_pill(on, p));
    let settings = cx.weak_entity();
    bind_activate(row, enabled, move |_, cx| {
        let edits = match switch {
            Switch::Tint => SetupEdits {
                tint: Some(!on),
                ..Default::default()
            },
            Switch::Keep => SetupEdits {
                keep: Some(!on),
                ..Default::default()
            },
        };
        let _ = settings.update(cx, |this, cx| this.pages.wallpapers.adjust(edits, cx));
    })
}

fn dim_slider(page: &WallpapersPage, tools: &Tools<'_, '_>) -> Div {
    let Tools { palette: p, window, cx } = *tools;
    let enabled = page.appearance.state.editable();
    let level = page.appearance.state.setup().adjustments.dim.percent();
    let focus = &page.controls.dim;
    let focused = focus.is_focused(window);
    let place = Rc::new(Cell::new(None));
    let area = place.clone();
    let color = signal(p);
    let rail = canvas(
        move |bounds, _, _| {
            let rail = Bounds::new(
                point(bounds.left() + px(8.), bounds.center().y - px(2.)),
                size((bounds.size.width - px(16.)).max(px(1.)), px(4.)),
            );
            area.set(Some(rail));
            rail
        },
        move |_, rail, window, _| {
            let along = rail.size.width * (f32::from(level) / f32::from(Dim::MOST.percent()));
            window.paint_quad(fill(rail, rgb(p.line)).corner_radii(px(2.)));
            let filled = Bounds::new(rail.origin, size(along, rail.size.height));
            window.paint_quad(fill(filled, rgb(color)).corner_radii(px(2.)));
            let thumb = Bounds::new(
                point(rail.left() + along - px(7.), rail.center().y - px(7.)),
                size(px(14.), px(14.)),
            );
            window.paint_quad(fill(thumb, rgb(color)).corner_radii(px(7.)));
        },
    )
    .size_full();
    let slider = div()
        .id("dim-wallpaper")
        .role(Role::Slider)
        .aria_label("Dim")
        .aria_value(format!("{level}%"))
        .aria_numeric_value(f64::from(level))
        .aria_min_numeric_value(0.)
        .aria_max_numeric_value(f64::from(Dim::MOST.percent()))
        .aria_numeric_value_step(f64::from(DIM_STEP))
        .aria_disabled(!enabled)
        .track_focus(focus)
        .map(|slider| scroll::target(slider, focused))
        .w(p.grow(DIM_RAIL))
        .h(px(28.))
        .rounded(px(6.))
        .when(focused && window.last_input_was_keyboard(), |slider| {
            focus_ring(slider, p)
        })
        .when(enabled, gpui::Styled::cursor_pointer)
        .child(rail)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                let page = &mut this.pages.wallpapers;
                if !page.appearance.state.editable() {
                    return;
                }
                window.focus(&page.controls.dim, cx);
                cx.stop_propagation();
                if let Some(rail) = place.get() {
                    page.hold_dim(dim_at(rail, event.position.x), Some(rail), cx);
                }
            }),
        )
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
            let most = Dim::MOST.percent();
            let next = match event.keystroke.key.as_str() {
                _ if event.keystroke.modifiers.modified() => return,
                "left" | "down" => level.saturating_sub(DIM_STEP),
                "right" | "up" => (level + DIM_STEP).min(most),
                "home" => 0,
                "end" => most,
                _ => return,
            };
            cx.stop_propagation();
            if this.pages.wallpapers.appearance.state.editable() {
                let dim = Dim::new(next).unwrap_or(Dim::MOST);
                this.pages.wallpapers.hold_dim(dim, None, cx);
            }
        }));
    div()
        .flex()
        .items_center()
        .gap(px(DIM_GAP))
        .when(!enabled, |row| row.opacity(0.5))
        .child(slider)
        .child(
            div()
                .w(p.grow(DIM_VALUE))
                .text_size(p.interface.px(13.))
                .text_color(rgb(p.muted))
                .child(format!("{level}%")),
        )
        .when(dragging(page), |row| row.child(track_drag(cx)))
}

fn dragging(page: &WallpapersPage) -> bool {
    page.controls
        .dimming
        .as_ref()
        .is_some_and(|dimming| dimming.rail.is_some())
}

fn rgba_over(color: u32, opacity: u8) -> gpui::Rgba {
    gpui::rgba((color << 8) | u32::from(opacity))
}

fn track_drag(cx: &Context<Settings>) -> impl IntoElement {
    let follow = cx.listener(|this, event: &MouseMoveEvent, _, cx| {
        let page = &mut this.pages.wallpapers;
        let Some(rail) = page.controls.dimming.as_ref().and_then(|dimming| dimming.rail) else {
            return;
        };
        if event.dragging() {
            page.hold_dim(dim_at(rail, event.position.x), Some(rail), cx);
        } else {
            page.release_dim(cx);
        }
        cx.stop_propagation();
    });
    let release = cx.listener(|this, event: &MouseUpEvent, _, cx| {
        let page = &mut this.pages.wallpapers;
        if let Some(rail) = page.controls.dimming.as_ref().and_then(|dimming| dimming.rail) {
            page.hold_dim(dim_at(rail, event.position.x), Some(rail), cx);
            page.release_dim(cx);
            cx.stop_propagation();
        }
    });
    canvas(
        |_, _, _| (),
        move |_, (), window: &mut Window, _| {
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    follow(event, window, cx);
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                    release(event, window, cx);
                }
            });
        },
    )
    .absolute()
    .size_0()
}
