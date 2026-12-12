// SPDX-License-Identifier: MIT
use std::{sync::Arc, time::Duration};

use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use super::{Frame, document::Document, open};
use crate::{
    model::{Model, close_active_popover},
    ui::{CAPTURE_NOTICE_LAYER, icon, layer, with_margin},
};

#[derive(Clone)]
pub(super) struct Saved {
    pub document: Document,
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
        if self.busy || model.snapshot.locked || model.screenshot_notice != Some(w.window_handle()) {
            return;
        }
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
                        s.message = Some("Could not open editor");
                    }
                    Ok(Outcome::Saved(name)) => {
                        if let Some(saved) = &mut s.saved {
                            saved.name = Some(name);
                        }
                    }
                    Err(err) => {
                        log::warn!("Screenshot preview: {err}");
                        s.message = Some(match action {
                            Action::Open => "Could not open image",
                            Action::Edit => "Could not open editor",
                            Action::Save => "Could not save image",
                        });
                    }
                }
                s.expire(w, cx);
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Notice {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.model.read(cx).palette();
        let compact = w.viewport_size().width < px(350.);
        let action = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(|| label.to_owned())
                .role(Role::Button)
                .aria_label(label)
                .h(px(28.))
                .px(px(6.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .text_color(rgb(p.accent))
                .hover(move |d| d.bg(rgb(p.surface)))
        };
        div()
            .id("screenshot-notice")
            .size_full()
            .flex()
            .items_center()
            .p(px(12.))
            .gap(px(12.))
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(p.line))
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .text_size(px(13.))
            .on_hover(cx.listener(|s, hover, w, cx| {
                s.hovering = *hover;
                s.expire(w, cx);
            }))
            .map(|d| {
                let Some(saved) = &self.saved else {
                    return d.child(div().flex_1().child("Could not capture display"));
                };
                let message = self.message.unwrap_or(match (saved.name.is_some(), saved.copied) {
                    (false, Some(false)) => "Could not copy",
                    (false, Some(true)) => "Screenshot copied",
                    (false, None) => "Edit kept in preview",
                    (true, Some(false)) => "Saved · Copy failed",
                    (true, Some(true)) => "Screenshot saved and copied",
                    (true, None) => "Screenshot saved",
                });
                d.child(
                    div()
                        .w(px(if compact { 48. } else { 80. }))
                        .h(px(56.))
                        .rounded(px(6.))
                        .overflow_hidden()
                        .bg(rgb(p.surface))
                        .child(img(saved.thumbnail.clone()).size_full().object_fit(ObjectFit::Contain)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .gap(px(4.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(message))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(if saved.name.is_some() {
                                    action("open-screenshot", "Open")
                                        .child("Open")
                                        .on_click(cx.listener(|s, _, w, cx| s.perform(Action::Open, w, cx)))
                                } else {
                                    action("save-screenshot", "Save")
                                        .child("Save")
                                        .on_click(cx.listener(|s, _, w, cx| s.perform(Action::Save, w, cx)))
                                })
                                .child(action("copy-screenshot", "Copy").child("Copy").on_click(cx.listener(
                                    |s, _, w, cx| {
                                        if !s.busy
                                            && !s.model.read(cx).snapshot.locked
                                            && let Some(saved) = &mut s.saved
                                        {
                                            saved.copy(cx);
                                            s.expire(w, cx);
                                            s.message = None;
                                            cx.notify();
                                        }
                                    },
                                )))
                                .child(
                                    action("edit-screenshot", "Edit")
                                        .child(icon("pencil", p.accent, 14.))
                                        .child("Edit")
                                        .on_click(cx.listener(|s, _, w, cx| s.perform(Action::Edit, w, cx))),
                                ),
                        ),
                )
            })
            .child(
                action("close-screenshot-notice", "Close")
                    .child(icon("close", p.muted, 14.))
                    .on_click(cx.listener(|s, _, w, cx| s.dismiss(w, cx))),
            )
    }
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
    if let Ok(view) = cx.open_window(
        with_margin(
            layer(
                CAPTURE_NOTICE_LAYER,
                Layer::Overlay,
                Anchor::BOTTOM | Anchor::RIGHT,
                368.,
                82.,
                Some(-1.),
                KeyboardInteractivity::None,
            ),
            (px(0.), px(16.), px(16.), px(0.)),
        ),
        move |w, cx| {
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
