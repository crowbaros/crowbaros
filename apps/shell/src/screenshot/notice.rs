// SPDX-License-Identifier: MIT
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use crowbar_ui::Icon;
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use super::{Frame, OutputStatus, Saved, open, quote};
use crate::{
    model::{Model, close_active_popover},
    theme::Palette,
    ui::{
        CAPTURE_NOTICE_LAYER, CAPTURE_STATUS_LAYER, DOCK_HEIGHT, bar_strip, display_palette, layer, layer_display_size,
        with_margin,
    },
};

pub(super) const IDLE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
enum Action {
    Open,
    Ask,
    Pin,
    Edit,
    Save,
}

enum Outcome {
    Opened,
    Ask(Box<crate::quote_intake::PreparedQuote>),
    Pin(Arc<RenderImage>),
    Edit(Box<Frame>),
    Saved,
}

struct Notice {
    model: Entity<Model>,
    _output: Subscription,
    saved: Option<Saved>,
    expiry: Option<(Instant, Task<()>)>,
    remaining: Duration,
    hovering: bool,
    busy: bool,
    message: Option<&'static str>,
}

impl Notice {
    fn dismiss(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).screenshot_notice == Some(w.window_handle()) {
            self.model.update(cx, |m, _| m.screenshot_notice = None);
        }
        if let Some(saved) = self.saved.take() {
            cx.drop_image(saved.thumbnail, Some(w));
        }
        w.remove_window();
    }

    fn hover(&mut self, hovering: bool, w: &Window, cx: &mut Context<Self>) {
        if hovering != self.hovering {
            self.hovering = hovering;
            self.expire(w, cx);
        }
    }

    fn expire(&mut self, w: &Window, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        if let Some((started, _)) = self.expiry.take() {
            self.remaining = self.remaining.saturating_sub(now.saturating_duration_since(started));
        }
        if self.busy || self.hovering {
            return;
        }
        let remaining = self.remaining;
        let task = cx.spawn_in(w, async move |view, cx| {
            cx.background_executor().timer(remaining).await;
            let _ = view.update_in(cx, Notice::dismiss);
        });
        self.expiry = Some((now, task));
    }

    fn performed(&mut self, w: &Window, cx: &mut Context<Self>) {
        self.expiry = None;
        self.remaining = IDLE;
        if let Some(saved) = &self.saved {
            saved.report_output(&self.model, cx);
        }
        self.expire(w, cx);
        cx.notify();
    }

    fn perform(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        let Some(saved) = &self.saved else { return };
        let model = self.model.read(cx);
        let work = match action {
            Action::Ask => {
                let document = saved.document.clone();
                let origin = saved.origin;
                cx.background_executor().spawn(async move {
                    quote::prepare(document, origin)
                        .map(|quote| Outcome::Ask(Box::new(quote)))
                        .ok_or_else(|| anyhow::anyhow!("Cannot prepare Quote"))
                })
            }
            Action::Pin => {
                let picture = saved.document.picture.clone();
                cx.background_executor()
                    .spawn(async move { super::preview(Arc::unwrap_or_clone(picture.render()?)).map(Outcome::Pin) })
            }
            Action::Edit => {
                let compositor = model.compositor.clone();
                let previous = Box::new(saved.clone());
                close_active_popover(&self.model, cx);
                cx.background_executor().spawn(async move {
                    compositor.adapter()?.prepare_screenshot()?;
                    Frame::edit(previous).map(|frame| Outcome::Edit(Box::new(frame)))
                })
            }
            Action::Open => {
                let Some(name) = saved.name.clone() else { return };
                let launcher = model.launcher_client.clone();
                cx.background_executor()
                    .spawn(async move { launcher.open_screenshot(&name).map(|()| Outcome::Opened) })
            }
            Action::Save => {
                if saved.name.is_some() {
                    return;
                }
                saved.save(&self.model, |_| Outcome::Saved, cx)
            }
        };
        self.message = Some(match action {
            Action::Open | Action::Edit | Action::Ask => "Opening…",
            Action::Save => "Saving…",
            Action::Pin => "Pinning…",
        });
        self.busy = true;
        self.expiry = None;
        cx.notify();
        cx.spawn_in(w, async move |view, cx| {
            let result = work.await;
            let _ = view.update_in(cx, |s, w, cx| {
                let model = s.model.read(cx);
                if model.snapshot.locked || model.screenshot_notice != Some(w.window_handle()) {
                    return;
                }
                s.busy = false;
                s.message = None;
                match result {
                    Ok(Outcome::Opened) => return s.dismiss(w, cx),
                    Ok(Outcome::Ask(quote)) => {
                        if crate::global_quote::show_prepared(&s.model, &quote, None, cx).is_ok() {
                            return s.dismiss(w, cx);
                        }
                        s.message = Some("Quote unavailable");
                    }
                    Ok(Outcome::Pin(image)) => {
                        if let Some(saved) = &s.saved
                            && super::pins::show(&s.model, saved, image, w, cx).is_ok()
                        {
                            return s.dismiss(w, cx);
                        }
                        s.message = Some("Pin unavailable");
                    }
                    Ok(Outcome::Edit(mut frame)) => {
                        if let super::Source::Preview(previous) = &mut frame.source {
                            previous.refresh_output(s.saved.as_slice());
                        }
                        if model.active_popover.is_none() && open(&s.model, *frame, cx).is_ok() {
                            return s.dismiss(w, cx);
                        }
                        s.message = Some("Editor unavailable");
                    }
                    Ok(Outcome::Saved) => {}
                    Err(err) => {
                        log::warn!("Screenshot preview: {err}");
                        s.message = Some(match action {
                            Action::Open => "Open failed",
                            Action::Ask => "Quote unavailable",
                            Action::Pin => "Pin unavailable",
                            Action::Edit => "Editor unavailable",
                            Action::Save => "Save failed",
                        });
                    }
                }
                s.performed(w, cx);
            });
        })
        .detach();
    }

    fn copy(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(saved) = &mut self.saved {
            saved.copy(cx);
            self.message = None;
            self.performed(w, cx);
        }
    }

    fn status(&self) -> &'static str {
        if let Some(message) = self.message {
            return message;
        }
        let Some(saved) = &self.saved else {
            return "Capture failed";
        };
        match (saved.name.is_some(), saved.copied) {
            (false, Some(false)) => "Copy failed",
            (false, Some(true)) => "Screenshot copied",
            (false, None) => "Unsaved draft",
            (true, Some(false)) => "Saved · Copy failed",
            (true, Some(true)) => "Saved and copied",
            (true, None) => "Screenshot saved",
        }
    }
}

impl Render for Notice {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        let display = layer_display_size(w, cx);
        let p = display.map_or(m.palette(), |display| fitted(m, display));
        let frame = w.viewport_size();
        if let Some(wanted) = display.map(|display| fit(display, p))
            && ((frame.width - wanted.width).abs() >= px(1.) || (frame.height - wanted.height).abs() >= px(1.))
        {
            cx.defer_in(w, move |_, w, _| w.resize(wanted));
        }
        let small = frame.width < p.grow(300.) || frame.height < p.grow(HEIGHT);
        let row = p.grow(if small { 22. } else { 26. });
        let narrow = frame.width < p.grow(244.);
        let action = |label: &'static str, run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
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
                        .when(w.is_window_hovered(), |d| d.hover(move |d| d.bg(rgb(p.surface))))
                        .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                            let m = s.model.read(cx);
                            if !event.is_keyboard()
                                && event.click_count() == 1
                                && !s.busy
                                && !m.snapshot.locked
                                && m.screenshot_notice == Some(w.window_handle())
                            {
                                run(s, w, cx);
                            }
                        }))
                })
        };
        let command = |label: &'static str, run| action(label, run).flex_1().max_w(p.grow(64.)).child(label);
        let status = self.status();
        let heading = div()
            .flex()
            .w_full()
            .items_center()
            .gap(px(2.))
            .child(
                div()
                    .id("screenshot-result")
                    .role(Role::Status)
                    .aria_label(status)
                    .min_w_0()
                    .flex_1()
                    .text_ellipsis()
                    .font_weight(p.interface.emphasis())
                    .child(status),
            )
            .when(narrow && self.saved.is_some(), |d| {
                d.child(
                    action("Pin", |s, w, cx| s.perform(Action::Pin, w, cx))
                        .w(row)
                        .flex_none()
                        .child(p.icon(Icon::Pin, p.text, 14.)),
                )
            })
            .child(
                action("Close", Self::dismiss)
                    .w(row)
                    .flex_none()
                    .child(p.icon(Icon::Close, p.muted, 14.)),
            );
        div()
            .id("screenshot-notice")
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
            .on_mouse_move(cx.listener(|s, _, w, cx| s.hover(true, w, cx)))
            .on_hover(cx.listener(|s, hover: &bool, w, cx| {
                if !*hover || w.is_window_hovered() {
                    s.hover(*hover, w, cx);
                }
            }))
            .map(|d| {
                let Some(saved) = &self.saved else {
                    return d.child(heading);
                };
                let primary = if saved.name.is_some() {
                    command("Open", |s, w, cx| s.perform(Action::Open, w, cx))
                } else {
                    command("Save", |s, w, cx| s.perform(Action::Save, w, cx))
                };
                d.child(
                    div()
                        .debug_selector(|| "Screenshot thumbnail".into())
                        .w(px(if small { 32. } else { 80. }))
                        .h(px(if small { 42. } else { 54. }))
                        .flex_none()
                        .rounded(px(5.))
                        .overflow_hidden()
                        .bg(rgb(p.surface))
                        .child(img(saved.thumbnail.clone()).size_full().object_fit(ObjectFit::Contain)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(if small { 1. } else { 2. }))
                        .child(heading)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(2.))
                                .child(primary)
                                .child(command("Copy", Self::copy))
                                .child(command("Edit", |s, w, cx| s.perform(Action::Edit, w, cx)))
                                .when(!narrow, |d| {
                                    d.child(command("Pin", |s, w, cx| s.perform(Action::Pin, w, cx)))
                                })
                                .child(command("Ask", |s, w, cx| s.perform(Action::Ask, w, cx))),
                        ),
                )
            })
    }
}

const WIDTH: f32 = 384.;
const HEIGHT: f32 = 72.;
const EDGE: f32 = 8.;
const GAP: f32 = 4.;

fn fitted(model: &Model, display: Size<Pixels>) -> Palette {
    display_palette(model.palette(), display.width.into())
}

fn fit(display: Size<Pixels>, p: Palette) -> Size<Pixels> {
    let bar = bar_strip(p.text_size(), display.width.into());
    size(
        (display.width - px(EDGE)).clamp(px(1.), p.grow(WIDTH)),
        (display.height - px(bar + DOCK_HEIGHT + 2. * GAP)).clamp(px(1.), p.grow(HEIGHT)),
    )
}

pub(crate) fn close_notice(model: &Entity<Model>, cx: &mut App) {
    if let Some(view) = model.update(cx, |m, _| m.screenshot_notice.take())
        && let Some(view) = view.downcast::<Notice>()
    {
        let _ = view.update(cx, Notice::dismiss);
    }
}

pub(super) fn notice(model: &Entity<Model>, saved: Option<Saved>, cx: &mut App) {
    show(model, saved, None, cx);
}

pub(super) fn status(model: &Entity<Model>, message: &'static str, cx: &mut App) {
    show(model, None, Some(message), cx);
}

fn show(model: &Entity<Model>, saved: Option<Saved>, message: Option<&'static str>, cx: &mut App) {
    close_notice(model, cx);
    if model.read(cx).snapshot.locked {
        return;
    }
    let owner = model.clone();
    let shown = model.clone();
    let p = model.read(cx).palette();
    let initial = cx
        .displays()
        .into_iter()
        .next()
        .map_or(size(p.grow(WIDTH), p.grow(HEIGHT)), |d| {
            fit(d.bounds().size, fitted(model.read(cx), d.bounds().size))
        });
    if let Ok(view) = cx.open_window(
        with_margin(
            layer(
                if message.is_some() {
                    CAPTURE_STATUS_LAYER
                } else {
                    CAPTURE_NOTICE_LAYER
                },
                Layer::Overlay,
                Anchor::BOTTOM | Anchor::RIGHT,
                initial.width.into(),
                initial.height.into(),
                Some(-1.),
                KeyboardInteractivity::None,
            ),
            (px(0.), px(EDGE), px(DOCK_HEIGHT + GAP), px(0.)),
        ),
        move |w, cx| {
            w.observe_window_display(move |w, cx| {
                if let Some(display) = layer_display_size(w, cx) {
                    let wanted = fit(display, fitted(shown.read(cx), display));
                    if w.bounds().size != wanted {
                        w.resize(wanted);
                    }
                }
            })
            .detach();
            cx.new(|cx| {
                let output = cx.subscribe(&owner, |notice: &mut Notice, _, status: &OutputStatus, cx| {
                    if notice.saved.as_mut().is_some_and(|saved| status.apply(saved)) {
                        cx.notify();
                    }
                });
                let mut notice = Notice {
                    model: owner,
                    _output: output,
                    saved,
                    expiry: None,
                    remaining: IDLE,
                    hovering: false,
                    busy: false,
                    message,
                };
                notice.expire(w, cx);
                notice
            })
        },
    ) {
        model.update(cx, |m, _| m.screenshot_notice = Some(view.into()));
    }
}
