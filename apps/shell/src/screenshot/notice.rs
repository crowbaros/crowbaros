// SPDX-License-Identifier: MIT
use std::{sync::Arc, time::Duration};

use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use super::{document::Document, prepare};
use crate::{
    model::Model,
    ui::{icon, layer, with_margin},
};

pub(super) struct Saved {
    pub document: Document,
    pub thumbnail: Arc<RenderImage>,
    pub name: Option<String>,
    pub image: Image,
    pub copied: Option<bool>,
}

struct Notice {
    model: Entity<Model>,
    saved: Option<Saved>,
    expiry: Option<Task<()>>,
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
        self.expiry = Some(cx.spawn_in(w, async move |view, cx| {
            cx.background_executor().timer(Duration::from_secs(7)).await;
            let _ = view.update_in(cx, Notice::dismiss);
        }));
    }

    fn edit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(saved) = &self.saved {
            let document = saved.document.clone();
            self.dismiss(w, cx);
            prepare(&self.model, Some(document), cx);
        }
    }

    fn open(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.model.read(cx).snapshot.locked
            && let Some(name) = self.saved.as_ref().and_then(|saved| saved.name.clone())
        {
            let launcher = self.model.read(cx).launcher_client.clone();
            cx.background_executor()
                .spawn(async move {
                    if let Err(err) = launcher.open_screenshot(&name) {
                        log::warn!("Opening screenshot: {err}");
                    }
                })
                .detach();
        }
        self.dismiss(w, cx);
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
                if *hover {
                    s.expiry = None;
                } else {
                    s.expire(w, cx);
                }
            }))
            .map(|d| {
                let Some(saved) = &self.saved else {
                    return d.child(div().flex_1().child("Could not capture display"));
                };
                let message = match (saved.name.is_some(), saved.copied) {
                    (false, Some(false)) => "Could not copy",
                    (false, _) => "Screenshot copied",
                    (true, Some(false)) => "Saved · Copy failed",
                    (true, Some(true)) => "Screenshot saved and copied",
                    (true, None) => "Screenshot saved",
                };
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
                                .when(saved.name.is_some(), |d| {
                                    d.child(
                                        action("open-screenshot", "Open")
                                            .child("Open")
                                            .on_click(cx.listener(|s, _, w, cx| s.open(w, cx))),
                                    )
                                })
                                .child(action("copy-screenshot", "Copy").child("Copy").on_click(cx.listener(
                                    |s, _, _, cx| {
                                        if !s.model.read(cx).snapshot.locked
                                            && let Some(saved) = &mut s.saved
                                        {
                                            saved.copy(cx);
                                            cx.notify();
                                        }
                                    },
                                )))
                                .child(
                                    action("edit-screenshot", "Edit")
                                        .child(icon("pencil", p.accent, 14.))
                                        .child("Edit")
                                        .on_click(cx.listener(|s, _, w, cx| s.edit(w, cx))),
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
                "capture-notice",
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
                };
                notice.expire(w, cx);
                notice
            })
        },
    ) {
        model.update(cx, |m, _| m.screenshot_notice = Some(view.into()));
    }
}
