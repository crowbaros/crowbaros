// SPDX-License-Identifier: MIT
use super::{Document, Output, Overlay, Screen, close_editor, input::Action, overlay, picker::Mode};
use crate::{global_quote, quote_intake::PreparedQuote};
use crowbar_protocol::quote::{QuoteMetadata, QuoteRegion, QuoteRequest};
use gpui::{Context, Window};

fn prepare(document: Document, origin: (u32, u32)) -> Option<PreparedQuote> {
    let crop = document.picture.crop;
    let region = QuoteRegion {
        x: origin.0.checked_add(crop.x)?,
        y: origin.1.checked_add(crop.y)?,
        width: crop.width,
        height: crop.height,
    };
    let pixels = document.picture.render().ok()?;
    let image = crowbar_ui::quote::png(&pixels, "Screenshot").ok()?;
    PreparedQuote::local(QuoteRequest::Submit {
        text: None,
        images: vec![image],
        metadata: QuoteMetadata {
            app: Some("Screenshot".into()),
            region: Some(region),
            ..Default::default()
        },
    })
    .ok()
}

impl Overlay {
    pub(super) fn ask_agent(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.sheet.is_some() || !self.active(w, cx) {
            return;
        }
        match &mut self.screen {
            Screen::Pick(picker, _) if !picker.dragging() => {
                if picker.mode != Mode::Smart
                    && let Some(selection) = picker.selection()
                {
                    picker.ask = true;
                    picker.annotate = false;
                    self.capture(selection, w, cx);
                } else {
                    picker.ask = !picker.ask;
                    picker.annotate = false;
                    cx.notify();
                }
            }
            Screen::Edit(_) => self.action(Action::Export(Output::Ask), w, cx),
            Screen::Pick(..) => {}
        }
    }

    pub(super) fn quote_selection(&mut self, document: Document, w: &mut Window, cx: &mut Context<Self>) {
        let origin = self.origin;
        let model = self.model.clone();
        let handle = w.window_handle();
        let work = cx.background_executor().spawn(async move { prepare(document, origin) });
        cx.spawn(async move |_, cx| {
            let quote = work.await;
            cx.update(|cx| {
                let state = model.read(cx);
                let Some(view) = overlay(state).filter(|v| **v == handle) else {
                    return;
                };
                if state.snapshot.locked {
                    return;
                }
                if quote.is_some_and(|q| global_quote::show_prepared(&model, &q, None, cx).is_ok()) {
                    close_editor(&model, cx);
                } else {
                    let _ = view.update(cx, |view, _, cx| {
                        view.busy = false;
                        view.error = Some("Could not open Quote. Try a smaller selection or ask again.");
                        cx.notify();
                    });
                }
            });
        })
        .detach();
    }
}
