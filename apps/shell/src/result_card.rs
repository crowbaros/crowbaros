// SPDX-License-Identifier: MIT
//! The card above the dock that shows what a capture made: a thumbnail, its
//! details and a row of actions. It closes itself after [`IDLE`] unless the
//! pointer rests on it, an action is running or its host holds it.

#[cfg(test)]
mod tests;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use crowbar_ui::Icon;
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use crate::{
    model::Model,
    theme::Palette,
    ui::{bar_strip, display_palette, layer, layer_display_size, with_margin},
};

pub(crate) const IDLE: Duration = Duration::from_secs(5);

const WIDTH: f32 = 384.;
const HEIGHT: f32 = 72.;
const EDGE: f32 = 8.;
const GAP: f32 = 4.;

/// The view a [`Card`] is part of.
pub(crate) trait Host: Render + Sized + 'static {
    fn card(&mut self) -> &mut Card;

    /// Whether this is still the card on show, on an unlocked desktop.
    fn current(&self, w: &Window, cx: &App) -> bool;

    fn dismiss(&mut self, w: &mut Window, cx: &mut Context<Self>);
}

pub(crate) struct Action<H> {
    label: &'static str,
    run: fn(&mut H, &mut Window, &mut Context<H>),
    icon: Option<Icon>,
}

impl<H> Action<H> {
    pub(crate) fn new(label: &'static str, run: fn(&mut H, &mut Window, &mut Context<H>)) -> Self {
        Self { label, run, icon: None }
    }

    /// Lets a narrow card show the action as `icon`, beside Close.
    pub(crate) fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
}

/// The picture at the left of a card.
pub(crate) enum Thumbnail {
    None,
    Picture(Arc<RenderImage>),
    /// Keeps the picture's place while there is none to show.
    Blank(Icon),
}

pub(crate) struct Content<H> {
    /// What the card shows, such as `Screenshot`. It names the card's elements.
    pub(crate) name: &'static str,
    pub(crate) thumbnail: Thumbnail,
    pub(crate) details: SharedString,
    pub(crate) actions: Vec<Action<H>>,
}

pub(crate) struct Card {
    expiry: Option<(Instant, Task<()>)>,
    remaining: Duration,
    hovering: bool,
    busy: bool,
    held: bool,
    message: Option<SharedString>,
}

impl Card {
    /// A card whose `message`, if any, stands in for its details.
    pub(crate) fn new(message: Option<SharedString>) -> Self {
        Self {
            expiry: None,
            remaining: IDLE,
            hovering: false,
            busy: false,
            held: false,
            message,
        }
    }

    /// Keeps the card up, its actions on, until [`Card::release`].
    pub(crate) fn held(mut self) -> Self {
        self.hold();
        self
    }

    pub(crate) fn hold(&mut self) {
        self.held = true;
    }

    #[cfg(test)]
    pub(crate) fn is_held(&self) -> bool {
        self.held
    }

    /// Lets the card's time run from the next [`Card::restart`] or [`Card::finish`].
    pub(crate) fn release(&mut self) {
        self.held = false;
    }

    /// Shows `message` and holds the card open, its actions off, until [`Card::finish`].
    pub(crate) fn start<H: Host>(&mut self, message: &'static str, cx: &mut Context<H>) {
        self.message = Some(message.into());
        self.busy = true;
        self.expiry = None;
        cx.notify();
    }

    /// Turns the actions on again and gives the card its whole time.
    pub(crate) fn finish<H: Host>(&mut self, message: Option<&'static str>, w: &Window, cx: &mut Context<H>) {
        self.message = message.map(Into::into);
        self.busy = false;
        self.restart(w, cx);
    }

    /// Shows `message` in place of the details, unless an action is running.
    pub(crate) fn say<H: Host>(&mut self, message: SharedString, w: &Window, cx: &mut Context<H>) {
        if !self.busy {
            self.message = Some(message);
            self.restart(w, cx);
        }
    }

    /// Gives a card its whole time again, unless an action is running or it is held.
    pub(crate) fn restart<H: Host>(&mut self, w: &Window, cx: &mut Context<H>) {
        self.expiry = None;
        self.remaining = IDLE;
        self.expire(w, cx);
        cx.notify();
    }

    fn hover<H: Host>(&mut self, hovering: bool, w: &Window, cx: &mut Context<H>) {
        if hovering != self.hovering {
            self.hovering = hovering;
            self.expire(w, cx);
        }
    }

    fn expire<H: Host>(&mut self, w: &Window, cx: &mut Context<H>) {
        let now = cx.background_executor().now();
        if let Some((started, _)) = self.expiry.take() {
            self.remaining = self.remaining.saturating_sub(now.saturating_duration_since(started));
        }
        if self.busy || self.hovering || self.held {
            return;
        }
        let remaining = self.remaining;
        let task = cx.spawn_in(w, async move |view, cx| {
            cx.background_executor().timer(remaining).await;
            let _ = view.update_in(cx, H::dismiss);
        });
        self.expiry = Some((now, task));
    }

    /// Draws the card in the person's palette, fitted to its display.
    pub(crate) fn view<H: Host>(
        &self,
        content: Content<H>,
        palette: Palette,
        w: &mut Window,
        cx: &mut Context<H>,
    ) -> Stateful<Div> {
        let Content {
            name,
            thumbnail,
            details,
            actions,
        } = content;
        let display = layer_display_size(w, cx);
        let p = display.map_or(palette, |display| fitted(palette, display));
        let frame = w.viewport_size();
        if let Some(wanted) = display.map(|display| fit(display, p))
            && ((frame.width - wanted.width).abs() >= px(1.) || (frame.height - wanted.height).abs() >= px(1.))
        {
            cx.defer_in(w, move |_, w, _| w.resize(wanted));
        }
        let small = frame.width < p.grow(300.) || frame.height < p.grow(HEIGHT);
        let row = p.grow(if small { 22. } else { 26. });
        let narrow = frame.width < p.grow(244.);
        let hovered = w.is_window_hovered();
        let button = |Action { label, run, .. }: Action<H>| {
            div()
                .id(label)
                .debug_selector(|| label.to_owned())
                .role(Role::Button)
                .aria_label(label)
                .aria_disabled(self.busy)
                .h(row)
                .rounded(px(5.))
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(crowbar_ui::compact::signal(p.ui)))
                .when(self.busy, |d| d.opacity(0.5))
                .when(!self.busy, |d| {
                    d.cursor_pointer()
                        .when(hovered, |d| d.hover(move |d| d.bg(rgb(p.surface))))
                        .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                            if !event.is_keyboard() && event.click_count() == 1 && !s.card().busy && s.current(w, cx) {
                                run(s, w, cx);
                            }
                        }))
                })
        };
        let icon_button = |action, icon, color| button(action).w(row).flex_none().child(p.icon(icon, color, 14.));
        let status = self.message.clone().unwrap_or(details);
        let alone = actions.is_empty();
        let mut heading = div().flex().w_full().items_center().gap(px(2.)).child(
            div()
                .id(format!("{}-result", name.to_lowercase()))
                .role(Role::Status)
                .aria_label(status.clone())
                .min_w_0()
                .flex_1()
                .text_ellipsis()
                .when(alone, |d| d.line_clamp(2))
                .font_weight(p.interface.emphasis())
                .child(status),
        );
        let mut commands = Vec::new();
        for action in actions {
            if let Some(icon) = action.icon.filter(|_| narrow) {
                heading = heading.child(icon_button(action, icon, p.text));
            } else {
                let label = action.label;
                commands.push(button(action).flex_1().max_w(p.grow(64.)).child(label));
            }
        }
        let heading = heading.child(icon_button(Action::new("Close", H::dismiss), Icon::Close, p.muted));
        div()
            .id(format!("{}-notice", name.to_lowercase()))
            .size_full()
            .flex()
            .items_center()
            .px(px(if small { 3. } else { 8. }))
            .gap(px(if small { 3. } else { 10. }))
            .rounded(px(if small { 8. } else { 11. }))
            .border_1()
            .border_color(rgb(p.line))
            .bg(rgb(p.canvas))
            .font(p.interface.font())
            .text_color(rgb(p.text))
            .text_size(p.interface.px(if small { 12. } else { 13. }))
            .line_height(row)
            .on_mouse_move(cx.listener(|s, _, w, cx| s.card().hover(true, w, cx)))
            .on_hover(cx.listener(|s, hover: &bool, w, cx| {
                if !*hover || w.is_window_hovered() {
                    s.card().hover(*hover, w, cx);
                }
            }))
            .when(!matches!(thumbnail, Thumbnail::None), |d| {
                let frame = div()
                    .debug_selector(|| format!("{name} thumbnail"))
                    .w(px(if small { 32. } else { 80. }))
                    .h(px(if small { 42. } else { 54. }))
                    .flex_none()
                    .rounded(px(5.))
                    .overflow_hidden()
                    .bg(rgb(p.surface));
                d.child(match thumbnail {
                    Thumbnail::Picture(picture) => frame.child(img(picture).size_full().object_fit(ObjectFit::Contain)),
                    Thumbnail::Blank(icon) => frame
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(p.icon(icon, p.muted, 20.)),
                    Thumbnail::None => frame,
                })
            })
            .child(if commands.is_empty() {
                heading
            } else {
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(if small { 1. } else { 2. }))
                    .child(heading)
                    .child(div().flex().items_center().gap(px(2.)).children(commands))
            })
    }
}

fn fitted(palette: Palette, display: Size<Pixels>) -> Palette {
    display_palette(palette, display.width.into())
}

fn fit(display: Size<Pixels>, p: Palette) -> Size<Pixels> {
    let bar = bar_strip(p, display.width.into());
    size(
        (display.width - px(EDGE)).clamp(px(1.), p.grow(WIDTH)),
        (display.height - px(bar + f32::from(p.style.dock_height()) + 2. * GAP)).clamp(px(1.), p.grow(HEIGHT)),
    )
}

/// Opens the view `host` builds on a layer named `name`, above the dock at the
/// right of `display`, and starts its time. With no display it is on the
/// pointer's. The layer follows its display's size.
pub(crate) fn open<H: Host>(
    model: &Entity<Model>,
    name: &str,
    display: Option<DisplayId>,
    cx: &mut App,
    host: impl FnOnce(&mut Context<H>) -> H + 'static,
) -> anyhow::Result<WindowHandle<H>> {
    let shown = model.clone();
    let palette = model.read(cx).palette();
    let initial = cx
        .displays()
        .into_iter()
        .find(|shown| display.is_none_or(|display| shown.id() == display))
        .map_or(size(palette.grow(WIDTH), palette.grow(HEIGHT)), |d| {
            fit(d.bounds().size, fitted(palette, d.bounds().size))
        });
    let mut options = with_margin(
        layer(
            name,
            Layer::Overlay,
            Anchor::BOTTOM | Anchor::RIGHT,
            initial.width.into(),
            initial.height.into(),
            Some(-1.),
            KeyboardInteractivity::None,
        ),
        (
            px(0.),
            px(EDGE),
            px(f32::from(palette.style.dock_height()) + GAP),
            px(0.),
        ),
    );
    options.display_id = display;
    cx.open_window(options, move |w, cx| {
        w.observe_window_display(move |w, cx| {
            if let Some(display) = layer_display_size(w, cx) {
                let wanted = fit(display, fitted(shown.read(cx).palette(), display));
                if w.bounds().size != wanted {
                    w.resize(wanted);
                }
            }
        })
        .detach();
        cx.new(|cx| {
            let mut host = host(cx);
            host.card().expire(w, cx);
            host
        })
    })
}
