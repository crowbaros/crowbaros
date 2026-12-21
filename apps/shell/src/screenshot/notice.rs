// SPDX-License-Identifier: MIT
use std::{sync::Arc, time::Duration};

use crowbar_theme::typography::TextSize;
use crowbar_ui::Icon;
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use super::{Document, Frame, open};
use crate::{
    model::{Model, close_active_popover},
    ui::{CAPTURE_NOTICE_LAYER, DOCK_HEIGHT, bar_strip, layer, with_margin},
};

#[derive(Clone)]
pub(super) struct Saved {
    pub document: Document,
    pub origin: (u32, u32),
    pub thumbnail: Arc<RenderImage>,
    pub name: Option<String>,
    pub image: Arc<Image>,
    pub copied: Option<bool>,
}

#[derive(Clone, Copy)]
enum Action {
    Open,
    Edit,
    Save,
}

enum Outcome {
    Opened,
    Edit(Box<Frame>),
    Saved(String),
}

struct Notice {
    model: Entity<Model>,
    saved: Option<Saved>,
    expiry: Option<Task<()>>,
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

    fn expire(&mut self, w: &Window, cx: &mut Context<Self>) {
        let draft = self
            .saved
            .as_ref()
            .is_some_and(|saved| saved.name.is_none() && saved.copied != Some(true));
        if self.busy || self.hovering || draft {
            self.expiry = None;
            return;
        }
        self.expiry = Some(cx.spawn_in(w, async move |view, cx| {
            cx.background_executor().timer(Duration::from_secs(7)).await;
            let _ = view.update_in(cx, Notice::dismiss);
        }));
    }

    fn perform(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        let Some(saved) = &self.saved else { return };
        let model = self.model.read(cx);
        let launcher = model.launcher_client.clone();
        let work = match action {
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
                cx.background_executor()
                    .spawn(async move { launcher.open_screenshot(&name).map(|()| Outcome::Opened) })
            }
            Action::Save => {
                if saved.name.is_some() {
                    return;
                }
                let image = saved.image.clone();
                cx.background_executor()
                    .spawn(async move { launcher.save_screenshot(&image.bytes).map(Outcome::Saved) })
            }
        };
        self.message = Some(match action {
            Action::Open | Action::Edit => "Opening…",
            Action::Save => "Saving…",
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
                    Ok(Outcome::Edit(frame)) => {
                        if model.active_popover.is_none() && open(&s.model, *frame, cx).is_ok() {
                            return s.dismiss(w, cx);
                        }
                        s.message = Some("Editor unavailable");
                    }
                    Ok(Outcome::Saved(name)) => {
                        if let Some(saved) = &mut s.saved {
                            saved.name = Some(name);
                        }
                    }
                    Err(err) => {
                        log::warn!("Screenshot preview: {err}");
                        s.message = Some(match action {
                            Action::Open => "Open failed",
                            Action::Edit => "Editor unavailable",
                            Action::Save => "Save failed",
                        });
                    }
                }
                s.expire(w, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn copy(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(saved) = &mut self.saved {
            saved.copy(cx);
            self.expire(w, cx);
            self.message = None;
            cx.notify();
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
        let p = self.model.read(cx).palette();
        let frame = w.viewport_size();
        let small = frame.width < p.grow(282.) || frame.height < p.grow(HEIGHT);
        let row = p.grow(if small { 22. } else { 26. });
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
            .px(px(if small { 5. } else { 8. }))
            .gap(px(if small { 6. } else { 10. }))
            .rounded(px(if small { 8. } else { 11. }))
            .border_1()
            .border_color(rgb(p.line))
            .bg(rgb(p.canvas))
            .font(p.interface.font())
            .text_color(rgb(p.text))
            .text_size(p.interface.px(if small { 12. } else { 13. }))
            .line_height(row)
            .on_hover(cx.listener(|s, hover, w, cx| {
                s.hovering = *hover;
                s.expire(w, cx);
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
                        .w(px(if small { 40. } else { 80. }))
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
                                .child(command("Edit", |s, w, cx| s.perform(Action::Edit, w, cx))),
                        ),
                )
            })
    }
}

const WIDTH: f32 = 328.;
const HEIGHT: f32 = 72.;
const EDGE: f32 = 8.;
const GAP: f32 = 4.;

fn fit(display: Size<Pixels>, text: TextSize) -> Size<Pixels> {
    size(
        (display.width - px(2. * EDGE)).clamp(px(1.), px(text.grow(WIDTH))),
        (display.height - px(bar_strip(text, display.width.into()) + DOCK_HEIGHT + 2. * GAP))
            .clamp(px(1.), px(text.grow(HEIGHT))),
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
    close_notice(model, cx);
    if model.read(cx).snapshot.locked {
        return;
    }
    let owner = model.clone();
    let text = model.read(cx).palette().text_size();
    let initial = cx
        .displays()
        .into_iter()
        .next()
        .map_or(size(px(text.grow(WIDTH)), px(text.grow(HEIGHT))), |d| {
            fit(d.bounds().size, text)
        });
    if let Ok(view) = cx.open_window(
        with_margin(
            layer(
                CAPTURE_NOTICE_LAYER,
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
                if let Some(display) = w.display(cx) {
                    let wanted = fit(display.bounds().size, text);
                    if w.bounds().size != wanted {
                        w.resize(wanted);
                    }
                }
            })
            .detach();
            cx.new(|cx| {
                let mut notice = Notice {
                    model: owner,
                    saved,
                    expiry: None,
                    hovering: false,
                    busy: false,
                    message: None,
                };
                notice.expire(w, cx);
                notice
            })
        },
    ) {
        model.update(cx, |m, _| m.screenshot_notice = Some(view.into()));
    }
}
