// SPDX-License-Identifier: MIT
//! The wallpaper on the desktop: a sample of it, and how every display shows it. The Lock Screen tab
//! arranges the same controls for its own.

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
use crowbar_actions::appearance::WallpaperTarget;
use crowbar_theme::{
    accessibility::ContrastMode,
    lock_screen::ClockDim,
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
pub(super) const LAYOUT_LABEL: f32 = 52.;
const FIT_FRAME: f32 = 2.;
const FIT_INSET: f32 = 12.;
const DIM_RAIL: f32 = 152.;
const DIM_GAP: f32 = 6.;
const DIM_VALUE: f32 = 34.;
const SWITCHES: f32 = 236.;
const CREATE: f32 = 146.;
const ADJUST: f32 = 78.;
const FOLLOWS: &str = "Follow desktop wallpaper";
const DIM_STEP: u8 = 5;
const DIM_SETTLES: Duration = Duration::from_millis(400);

pub(super) struct Controls {
    pub(super) theme: FocusHandle,
    fit: [FocusHandle; Fit::ALL.len()],
    pub(super) dim: FocusHandle,
    tint: FocusHandle,
    keep: FocusHandle,
    pub(super) adjust: FocusHandle,
    pub(super) open: bool,
    pub(super) stacked: bool,
    pub(super) dimming: Option<Dimming>,
}

pub(super) struct Dimming {
    dimmer: Dimmer,
    rail: Option<Bounds<Pixels>>,
    _settle: Option<Task<()>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Dimmer {
    Wallpaper,
    Clock,
}

impl Dimmer {
    fn enabled(self, page: &WallpapersPage) -> bool {
        page.appearance.state.editable() && (self == Self::Clock || !page.follows_desktop())
    }

    fn focus(self, page: &WallpapersPage) -> &FocusHandle {
        match self {
            Self::Wallpaper => &page.controls.dim,
            Self::Clock => &page.lock_screen.clock_dim,
        }
    }

    fn most(self) -> u8 {
        match self {
            Self::Wallpaper => Dim::MOST.percent(),
            Self::Clock => ClockDim::MAX,
        }
    }

    fn at(self, rail: Bounds<Pixels>, x: Pixels) -> u8 {
        let along = ((x - rail.left()) / rail.size.width).clamp(0., 1.);
        (along * f32::from(self.most())).round() as u8
    }
}

#[derive(Clone, Copy)]
enum Switch {
    Tint,
    Keep,
    Follow,
    HideClock,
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

    pub(super) fn is_focused(&self, window: &Window) -> bool {
        let shown = [&self.theme, &self.dim, &self.tint, &self.keep, &self.adjust];
        shown.into_iter().chain(&self.fit).any(|focus| focus.is_focused(window))
    }
}

impl WallpapersPage {
    pub(super) fn hold_dim(
        &mut self,
        dimmer: Dimmer,
        level: u8,
        rail: Option<Bounds<Pixels>>,
        cx: &mut Context<Settings>,
    ) {
        if self.controls.dimming.as_ref().is_some_and(|held| held.dimmer != dimmer) {
            self.release_dim(cx);
        }
        self.move_on();
        match dimmer {
            Dimmer::Wallpaper => self
                .appearance
                .state
                .hold_dim(self.target(), Dim::new(level).unwrap_or(Dim::MOST)),
            Dimmer::Clock => self
                .appearance
                .state
                .hold_clock_dim(ClockDim::new(level).unwrap_or_default()),
        }
        let _settle = rail.is_none().then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DIM_SETTLES).await;
                let _ = this.update(cx, |this, cx| this.pages.wallpapers.release_dim(cx));
            })
        });
        self.controls.dimming = Some(Dimming { dimmer, rail, _settle });
        cx.notify();
    }
}

fn detail(page: &WallpapersPage) -> String {
    let (state, target) = (&page.appearance.state, page.target());
    if page.follows_desktop() {
        return "Follows the desktop, with its Fit, Dim and Tint".into();
    }
    match state.wallpaper_on(target) {
        Some(Choice::Plain(_)) if state.setup_on(target).keep => "Keeps its colors".into(),
        Some(Choice::Plain(_)) => format!("Follows the colors of {}", state.title()),
        Some(Choice::Picture(source)) => match state.listed(&source) {
            Some(listed) => listed.file.origin(),
            None if state.wallpapers().is_none() => String::new(),
            None => "No longer in your library".into(),
        },
        None => match state.wallpaper_origin_on(target) {
            Some(Origin::Personal | Origin::Ambiguous) => "Set from another app".into(),
            _ => "Included with CrowbarOS".into(),
        },
    }
}

pub(super) fn stacks(target: WallpaperTarget, tools: &Tools<'_, '_>) -> bool {
    let width = tools.width();
    width - sample_width(target, width) - SAMPLE_GAP < adjustments_width(target, tools)
}

fn sample_width(target: WallpaperTarget, width: f32) -> f32 {
    match target {
        WallpaperTarget::Desktop => side_sample(width),
        WallpaperTarget::Lock => preview_width(width, false),
    }
}

fn side_sample(width: f32) -> f32 {
    (width * 0.25).clamp(224., 344.).floor()
}

pub(super) fn preview_width(width: f32, stacked: bool) -> f32 {
    if stacked {
        (width * 0.42).clamp(112., 260.).floor()
    } else {
        (width * 0.32).clamp(240., 420.).floor()
    }
}

fn stacked_sample(width: f32) -> f32 {
    (width * 0.38).clamp(96., 200.).floor()
}

pub(super) fn picture_width(page: &WallpapersPage, window: &Window, text: TextSize) -> f32 {
    let width = content_width(window, text);
    match page.target() {
        WallpaperTarget::Desktop => side_sample(width),
        WallpaperTarget::Lock => preview_width(width, page.controls.stacked),
    }
}

fn label_width(target: WallpaperTarget) -> f32 {
    match target {
        WallpaperTarget::Desktop => FIELD_LABEL,
        WallpaperTarget::Lock => LAYOUT_LABEL,
    }
}

fn switches_width(target: WallpaperTarget, tools: &Tools<'_, '_>) -> f32 {
    match target {
        WallpaperTarget::Desktop => tools.palette.grow(SWITCHES).into(),
        WallpaperTarget::Lock => text_width(FOLLOWS, 13., tools.palette.interface.emphasis(), tools).ceil() + 46.,
    }
}

fn adjustments_width(target: WallpaperTarget, tools: &Tools<'_, '_>) -> f32 {
    let p = tools.palette;
    let grown = |width: f32| f32::from(p.grow(width));
    let label = |fit: Fit| text_width(fit.label(), 13., p.interface.emphasis(), tools) + 2. * FIT_INSET;
    let fit = Fit::ALL.map(label).into_iter().sum::<f32>() + 2. * FIT_FRAME;
    let dim = grown(DIM_RAIL) + DIM_GAP + grown(DIM_VALUE);
    grown(label_width(target)) + fit.max(dim) + COLUMN_GAP + switches_width(target, tools) + 1.
}

pub(super) fn creates_beside(tools: &Tools<'_, '_>) -> bool {
    tools.width() >= tools.palette.text_size().grow(1600.)
}

fn name_block(page: &WallpapersPage, size: (f32, f32), room: f32, tools: &Tools<'_, '_>) -> Stateful<Div> {
    let p = tools.palette;
    let target = page.target();
    let (name, detail) = (page.appearance.state.wallpaper_name_on(target), detail(page));
    let shown = page.studio_file().filter(|_| !page.follows_desktop());
    let themes = shown.map_or_default(|file| file.themes.join(", "));
    let cut = themes.split(", ").count() > 2
        || is_cut(&name, size.0, FontWeight::BOLD, room, tools)
        || is_cut(&detail, 13., p.interface.font().weight, room, tools);
    let full = cut.then(|| full_text(&name, if themes.is_empty() { &detail } else { &themes }, p));
    div()
        .id("wallpaper-name")
        .role(Role::Heading)
        .aria_label(match target {
            WallpaperTarget::Desktop => format!("Wallpaper: {name}"),
            WallpaperTarget::Lock => format!("Lock screen wallpaper: {name}"),
        })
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
    let width = tools.width();
    if page.controls.stacked {
        let sample = stacked_sample(width);
        let preview = page.appearance.desktop_sample(sample, tools);
        let button = (create_button(page, false, tools), CREATE);
        return stacked_header(page, Some(preview), sample, button, tools)
            .when(page.controls.open, |header| header.child(adjustments(page, tools)));
    }
    let sample = side_sample(width);
    let text = tools.palette.text_size();
    let roomy = column_width(sample, tools) >= text.grow(510.);
    let button = (
        create_button(page, roomy, tools),
        text.grow(if roomy { 236. } else { CREATE }),
    );
    let preview = page.appearance.desktop_sample(sample, tools);
    side_by_side(page, Some(preview), sample, button, adjustments(page, tools), tools)
}

fn column_width(sample: f32, tools: &Tools<'_, '_>) -> f32 {
    if creates_beside(tools) {
        tools.palette.grow(640.).into()
    } else {
        tools.width() - sample - SAMPLE_GAP
    }
}

pub(super) fn side_by_side(
    page: &WallpapersPage,
    preview: Option<Stateful<Div>>,
    sample: f32,
    (button, button_width): (Stateful<Div>, f32),
    controls: Div,
    tools: &Tools<'_, '_>,
) -> Div {
    let p = tools.palette;
    let width = column_width(sample, tools);
    let title = div()
        .flex()
        .items_start()
        .gap(px(12.))
        .child(name_block(page, (23., 30.), width - button_width, tools).flex_1())
        .child(button.flex_none());
    let column = div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(title)
        .child(controls);
    let row = div().flex().gap(px(SAMPLE_GAP)).children(preview);
    if !creates_beside(tools) {
        return row.child(column.flex_1());
    }
    let heading = div()
        .flex_none()
        .text_size(p.interface.px(14.))
        .line_height(p.interface.line(30.))
        .font_weight(p.interface.emphasis())
        .child("Generate with the Agent");
    row.child(column.flex_none().w(px(width))).child(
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

pub(super) fn stacked_header(
    page: &WallpapersPage,
    preview: Option<Stateful<Div>>,
    sample: f32,
    (button, button_width): (Stateful<Div>, f32),
    tools: &Tools<'_, '_>,
) -> Div {
    let p = tools.palette;
    let column = tools.width() - sample - 12.;
    let actions = div()
        .flex()
        .flex_wrap()
        .gap(px(6.))
        .child(adjust_button(page, tools))
        .child(button);
    let below = column < p.text_size().grow(ADJUST + button_width);
    let (inside, under) = if below {
        (None, Some(actions))
    } else {
        (Some(actions), None)
    };
    let row = div().flex().gap(px(12.)).children(preview).child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(name_block(page, (18., 24.), column, tools))
            .children(inside),
    );
    div().flex().flex_col().gap(px(12.)).child(row).children(under)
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

pub(super) fn field(
    label: &'static str,
    control: impl IntoElement,
    width: f32,
    enabled: bool,
    tools: &Tools<'_, '_>,
) -> Div {
    let p = tools.palette;
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .min_h(p.grow(32.))
        .when(!enabled, |field| field.opacity(0.5))
        .child(
            div()
                .w(p.grow(width))
                .flex_none()
                .text_size(p.interface.px(13.))
                .font_weight(p.interface.emphasis())
                .child(label),
        )
        .child(control)
}

fn adjustment_rows(page: &WallpapersPage, tools: &Tools<'_, '_>) -> (Div, Div, Stateful<Div>) {
    let target = page.target();
    let setup = page.appearance.state.setup_on(target);
    let label = label_width(target);
    let pictured = setup.plain.is_none() && !page.follows_desktop();
    let fits = Control {
        id: "wallpaper-fit",
        name: "Fit",
        enabled: pictured && page.appearance.state.editable(),
        focus: |page: &WallpapersPage| &page.controls.fit,
        label: Fit::label,
        choose: WallpapersPage::set_fit,
    };
    let enabled = fits.enabled;
    let fit = segments(page, fits, Fit::ALL, setup.adjustments.fit, tools);
    (
        field("Fit", fit, label, enabled, tools),
        field(
            "Dim",
            dim_slider(page, Dimmer::Wallpaper, tools),
            label,
            Dimmer::Wallpaper.enabled(page),
            tools,
        ),
        switch_row(page, Switch::Tint, setup.adjustments.tint, pictured, tools),
    )
}

pub(super) fn adjustments(page: &WallpapersPage, tools: &Tools<'_, '_>) -> Div {
    let target = page.target();
    let (fit, dim, tint) = adjustment_rows(page, tools);
    let column = || div().flex().flex_col().gap(px(8.));
    let switches = column().w(px(switches_width(target, tools)));
    div()
        .flex()
        .flex_wrap()
        .gap_x(px(COLUMN_GAP))
        .gap_y(px(8.))
        .child(track_drag(tools.cx))
        .child(column().child(fit).child(dim))
        .child(match target {
            WallpaperTarget::Desktop => {
                let keep = page.appearance.state.setup().keep;
                switches
                    .child(tint)
                    .child(switch_row(page, Switch::Keep, keep, true, tools))
            }
            WallpaperTarget::Lock => switches
                .child(switch_row(page, Switch::Follow, page.follows_desktop(), true, tools))
                .child(tint),
        })
}

pub(super) struct Control<T, const N: usize> {
    pub(super) id: &'static str,
    pub(super) name: &'static str,
    pub(super) enabled: bool,
    pub(super) focus: fn(&WallpapersPage) -> &[FocusHandle; N],
    pub(super) label: fn(T) -> &'static str,
    pub(super) choose: fn(&mut WallpapersPage, T, &mut Context<Settings>),
}

pub(super) fn segments<T: Copy + PartialEq + 'static, const N: usize>(
    page: &WallpapersPage,
    control: Control<T, N>,
    all: [T; N],
    current: T,
    tools: &Tools<'_, '_>,
) -> Stateful<Div> {
    let Tools { palette: p, window, cx } = *tools;
    let Control {
        id,
        name,
        enabled,
        focus: focus_of,
        label,
        choose,
    } = control;
    let marked = p.contrast == ContrastMode::High;
    let mut group = div()
        .id(id)
        .role(Role::RadioGroup)
        .aria_label(name)
        .flex()
        .flex_wrap()
        .p(px(FIT_FRAME))
        .rounded(px(8.))
        .bg(rgb(p.surface));
    for (index, choice) in all.into_iter().enumerate() {
        let selected = choice == current;
        let focus = &focus_of(page)[index];
        let focused = focus.is_focused(window);
        let segment = div()
            .id((id, index))
            .role(Role::RadioButton)
            .aria_label(label(choice))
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
            .child(label(choice));
        let segment = segment.when(enabled, |segment| {
            segment.on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let next = match event.keystroke.key.as_str() {
                    _ if event.keystroke.modifiers.modified() => return,
                    "left" | "up" => index.checked_sub(1).unwrap_or(N - 1),
                    "right" | "down" => (index + 1) % N,
                    _ => return,
                };
                cx.stop_propagation();
                let page = &mut this.pages.wallpapers;
                window.focus(&focus_of(page)[next], cx);
                choose(page, all[next], cx);
            }))
        });
        let settings = cx.weak_entity();
        group = group.child(bind_activate(segment, enabled, move |_, cx| {
            let _ = settings.update(cx, |this, cx| choose(&mut this.pages.wallpapers, choice, cx));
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
        Switch::Follow => (
            "follow-desktop",
            FOLLOWS,
            "Show the desktop's wallpaper on the lock screen, now and after it changes",
            &page.lock_screen.follows,
        ),
        Switch::HideClock => (
            "hide-clock-with-card",
            "Hide clock with card",
            "Hide the time and date whenever the sign-in card is hidden",
            &page.lock_screen.hide_clock,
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
        let _ = settings.update(cx, |this, cx| {
            let page = &mut this.pages.wallpapers;
            let edits = SetupEdits::default();
            match switch {
                Switch::Tint => page.adjust(
                    SetupEdits {
                        tint: Some(!on),
                        ..edits
                    },
                    cx,
                ),
                Switch::Keep => page.adjust(
                    SetupEdits {
                        keep: Some(!on),
                        ..edits
                    },
                    cx,
                ),
                Switch::Follow => page.follow_desktop(!on, cx),
                Switch::HideClock => page.edit_lock(cx, |preferences| preferences.lock_hide_clock = !on),
            }
        });
    })
}

pub(super) fn clock_controls(page: &WallpapersPage, label: f32, tools: &Tools<'_, '_>) -> Div {
    let state = &page.appearance.state;
    let dim = dim_slider(page, Dimmer::Clock, tools);
    let hide = switch_row(
        page,
        Switch::HideClock,
        state.preferences().lock_hide_clock,
        true,
        tools,
    );
    div()
        .flex()
        .flex_wrap()
        .gap_x(px(COLUMN_GAP))
        .gap_y(px(8.))
        .child(field("Dim clock", dim, label, state.editable(), tools))
        .child(hide.w(px(switches_width(WallpaperTarget::Lock, tools))))
}

fn dim_slider(page: &WallpapersPage, dimmer: Dimmer, tools: &Tools<'_, '_>) -> Div {
    let Tools { palette: p, window, cx } = *tools;
    let enabled = dimmer.enabled(page);
    let state = &page.appearance.state;
    let (id, label, level) = match dimmer {
        Dimmer::Wallpaper => (
            "dim-wallpaper",
            "Dim",
            state.setup_on(page.target()).adjustments.dim.percent(),
        ),
        Dimmer::Clock => ("dim-clock", "Dim clock", state.preferences().lock_clock_dim.percent()),
    };
    let most = dimmer.most();
    let focus = dimmer.focus(page);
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
            let along = rail.size.width * (f32::from(level) / f32::from(most));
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
        .id(id)
        .role(Role::Slider)
        .aria_label(label)
        .aria_value(format!("{level}%"))
        .aria_numeric_value(f64::from(level))
        .aria_min_numeric_value(0.)
        .aria_max_numeric_value(f64::from(most))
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
                if !dimmer.enabled(page) {
                    return;
                }
                window.focus(dimmer.focus(page), cx);
                cx.stop_propagation();
                if let Some(rail) = place.get() {
                    page.hold_dim(dimmer, dimmer.at(rail, event.position.x), Some(rail), cx);
                }
            }),
        )
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
            let next = match event.keystroke.key.as_str() {
                _ if event.keystroke.modifiers.modified() => return,
                "left" | "down" => level.saturating_sub(DIM_STEP),
                "right" | "up" => (level + DIM_STEP).min(most),
                "home" => 0,
                "end" => most,
                _ => return,
            };
            cx.stop_propagation();
            if dimmer.enabled(&this.pages.wallpapers) {
                this.pages.wallpapers.hold_dim(dimmer, next, None, cx);
            }
        }));
    div().flex().items_center().gap(px(DIM_GAP)).child(slider).child(
        div()
            .w(p.grow(DIM_VALUE))
            .text_size(p.interface.px(13.))
            .text_color(rgb(p.muted))
            .child(format!("{level}%")),
    )
}

fn dragging(page: &WallpapersPage) -> Option<(Dimmer, Bounds<Pixels>)> {
    let held = page.controls.dimming.as_ref()?;
    Some((held.dimmer, held.rail?))
}

fn rgba_over(color: u32, opacity: u8) -> gpui::Rgba {
    gpui::rgba((color << 8) | u32::from(opacity))
}

fn track_drag(cx: &Context<Settings>) -> impl IntoElement {
    let follow = cx.listener(|this, event: &MouseMoveEvent, _, cx| {
        let page = &mut this.pages.wallpapers;
        let Some((dimmer, rail)) = dragging(page) else {
            return;
        };
        if event.dragging() {
            page.hold_dim(dimmer, dimmer.at(rail, event.position.x), Some(rail), cx);
        } else {
            page.release_dim(cx);
        }
        cx.stop_propagation();
    });
    let release = cx.listener(|this, event: &MouseUpEvent, _, cx| {
        let page = &mut this.pages.wallpapers;
        if let Some((dimmer, rail)) = dragging(page) {
            page.hold_dim(dimmer, dimmer.at(rail, event.position.x), Some(rail), cx);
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

#[cfg(test)]
mod tests {
    use super::adjustment_rows;
    use crate::{
        Settings,
        pages::{
            PageId,
            appearance::{state::Choice, tools::Tools},
            wallpapers::WallpapersPage,
        },
        tree_tests::tests::fake_backends,
    };
    use crowbar_actions::appearance::WallpaperTarget;
    use crowbar_theme::wallpaper::Plain;
    use crowbar_ui::FontBook;
    use gpui::{Context, Styled, TestAppContext};

    #[gpui::test]
    fn an_adjustment_that_is_off_dims_its_label_with_its_control(cx: &mut TestAppContext) {
        type Act = fn(&mut WallpapersPage, &mut Context<Settings>);
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let (paths, backends) = fake_backends(&dir);
        let page = PageId::Wallpapers;
        let (view, cx) = cx.add_window_view(|window, cx| Settings::new_at_page(paths, backends, page, window, cx));
        cx.run_until_parked();
        let steps: [(&str, Act, [bool; 3]); 4] = [
            ("the desktop has a picture", |_, _| (), [true; 3]),
            (
                "the lock screen follows it",
                |page, cx| page.show_tab(WallpaperTarget::Lock, cx),
                [false; 3],
            ),
            (
                "the lock screen has its own",
                |page, cx| page.follow_desktop(false, cx),
                [true; 3],
            ),
            (
                "its own is plain",
                |page, cx| {
                    let plain = Choice::Plain(Plain::Solid);
                    assert!(page.appearance.state.choose_wallpaper_on(WallpaperTarget::Lock, &plain));
                    page.appearance.send(cx);
                },
                [false, true, false],
            ),
        ];
        for (what, act, enabled) in steps {
            cx.update(|_, cx| view.update(cx, |this, cx| act(&mut this.pages.wallpapers, cx)));
            cx.run_until_parked();
            let rows = cx.update(|window, cx| {
                view.update(cx, |this, cx| {
                    let page = &this.pages.wallpapers;
                    let palette = page.appearance.palette(&FontBook::current(cx));
                    let (mut fit, mut dim, mut tint) = adjustment_rows(page, &Tools { palette, window, cx });
                    [fit.style().opacity, dim.style().opacity, tint.style().opacity]
                })
            });
            assert_eq!(rows, enabled.map(|enabled| (!enabled).then_some(0.5)), "{what}");
        }
    }
}
