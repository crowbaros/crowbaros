// SPDX-License-Identifier: MIT
use std::sync::Arc;

use crowbar_ui::Icon;
use gpui::{prelude::*, *};

use super::{Frame, OutputStatus, Saved, open, quote};
pub(super) use crate::result_card::IDLE;
use crate::{
    model::{Model, close_active_popover},
    result_card::{self, Card, Content, Host, Thumbnail},
    ui::{CAPTURE_NOTICE_LAYER, CAPTURE_STATUS_LAYER},
};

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
    card: Card,
}

impl Host for Notice {
    fn card(&mut self) -> &mut Card {
        &mut self.card
    }

    fn current(&self, w: &Window, cx: &App) -> bool {
        let model = self.model.read(cx);
        !model.snapshot.locked && model.screenshot_notice == Some(w.window_handle())
    }

    fn dismiss(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).screenshot_notice == Some(w.window_handle()) {
            self.model.update(cx, |m, _| m.screenshot_notice = None);
        }
        if let Some(saved) = self.saved.take() {
            cx.drop_image(saved.thumbnail, Some(w));
        }
        w.remove_window();
    }
}

impl Notice {
    fn finish(&mut self, message: Option<&'static str>, w: &Window, cx: &mut Context<Self>) {
        if let Some(saved) = &self.saved {
            saved.report_output(&self.model, cx);
        }
        self.card.finish(message, w, cx);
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
        let message = match action {
            Action::Open | Action::Edit | Action::Ask => "Opening…",
            Action::Save => "Saving…",
            Action::Pin => "Pinning…",
        };
        self.card.start(message, cx);
        cx.spawn_in(w, async move |view, cx| {
            let result = work.await;
            let _ = view.update_in(cx, |s, w, cx| {
                if !s.current(w, cx) {
                    return;
                }
                let message = match result {
                    Ok(Outcome::Opened) => return s.dismiss(w, cx),
                    Ok(Outcome::Ask(quote)) => {
                        if crate::global_quote::show_prepared(&s.model, &quote, None, cx).is_ok() {
                            return s.dismiss(w, cx);
                        }
                        Some("Quote unavailable")
                    }
                    Ok(Outcome::Pin(image)) => {
                        if let Some(saved) = &s.saved
                            && super::pins::show(&s.model, saved, image, w, cx).is_ok()
                        {
                            return s.dismiss(w, cx);
                        }
                        Some("Pin unavailable")
                    }
                    Ok(Outcome::Edit(mut frame)) => {
                        if let super::Source::Preview(previous) = &mut frame.source {
                            previous.refresh_output(s.saved.as_slice());
                        }
                        if s.model.read(cx).active_popover.is_none() && open(&s.model, *frame, cx).is_ok() {
                            return s.dismiss(w, cx);
                        }
                        Some("Editor unavailable")
                    }
                    Ok(Outcome::Saved) => None,
                    Err(err) => {
                        log::warn!("Screenshot preview: {err}");
                        Some(match action {
                            Action::Open => "Open failed",
                            Action::Ask => "Quote unavailable",
                            Action::Pin => "Pin unavailable",
                            Action::Edit => "Editor unavailable",
                            Action::Save => "Save failed",
                        })
                    }
                };
                s.finish(message, w, cx);
            });
        })
        .detach();
    }

    fn copy(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(saved) = &mut self.saved {
            saved.copy(cx);
            self.finish(None, w, cx);
        }
    }

    fn status(&self) -> &'static str {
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
        use result_card::Action as Button;
        let actions = self.saved.as_ref().map_or_else(Vec::new, |saved| {
            vec![
                if saved.name.is_some() {
                    Button::new("Open", |s: &mut Self, w, cx| s.perform(Action::Open, w, cx))
                } else {
                    Button::new("Save", |s: &mut Self, w, cx| s.perform(Action::Save, w, cx))
                },
                Button::new("Copy", Self::copy),
                Button::new("Edit", |s, w, cx| s.perform(Action::Edit, w, cx)),
                Button::new("Pin", |s: &mut Self, w, cx| s.perform(Action::Pin, w, cx)).icon(Icon::Pin),
                Button::new("Ask", |s, w, cx| s.perform(Action::Ask, w, cx)),
            ]
        });
        let content = Content {
            name: "Screenshot",
            thumbnail: self
                .saved
                .as_ref()
                .map_or(Thumbnail::None, |saved| Thumbnail::Picture(saved.thumbnail.clone())),
            details: self.status().into(),
            actions,
        };
        self.card.view(content, self.model.read(cx).palette(), w, cx)
    }
}

/// Closes the result card that is up, whatever it is for.
pub(crate) fn close_notice(model: &Entity<Model>, cx: &mut App) {
    let Some(card) = model.update(cx, |m, _| m.screenshot_notice.take()) else {
        return;
    };
    match card.downcast::<Notice>() {
        Some(notice) => drop(notice.update(cx, Notice::dismiss)),
        None => drop(card.update(cx, |_, w, _| w.remove_window())),
    }
}

pub(super) fn notice(model: &Entity<Model>, saved: Option<Saved>, cx: &mut App) {
    show(model, saved, None, cx);
}

/// Shows a message with no capture on the display under the pointer.
pub(crate) fn status(model: &Entity<Model>, message: impl Into<SharedString>, cx: &mut App) {
    show(model, None, Some(message.into()), cx);
}

fn show(model: &Entity<Model>, saved: Option<Saved>, message: Option<SharedString>, cx: &mut App) {
    close_notice(model, cx);
    if model.read(cx).snapshot.locked {
        return;
    }
    let owner = model.clone();
    let layer = if message.is_some() {
        CAPTURE_STATUS_LAYER
    } else {
        CAPTURE_NOTICE_LAYER
    };
    if let Ok(view) = result_card::open(model, layer, None, cx, move |cx| Notice {
        _output: cx.subscribe(&owner, |notice: &mut Notice, _, status: &OutputStatus, cx| {
            if notice.saved.as_mut().is_some_and(|saved| status.apply(saved)) {
                cx.notify();
            }
        }),
        model: owner,
        saved,
        card: Card::new(message),
    }) {
        model.update(cx, |m, _| m.screenshot_notice = Some(view.into()));
    }
}
