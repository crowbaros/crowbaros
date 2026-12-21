// SPDX-License-Identifier: MIT
use super::Launcher;
use crate::drawer;
use gpui::*;

pub(super) struct Handoff {
    draft: Option<(EntityId, String)>,
    _closed: Subscription,
}

impl Handoff {
    pub(super) fn begin(launcher: &Launcher, window: &Window, cx: &mut Context<Launcher>) -> Option<Self> {
        let model = launcher.model.read(cx);
        let drawer = drawer::agent_window(model)?;
        let ready = model.compositor.after_agent_keyboard();
        let from = window.window_handle().downcast::<Launcher>()?;
        let session = launcher.session;
        let finish = move |cx: &mut App| {
            let _ = from.update(cx, |view, w, _| {
                if view.session == session && view.handoff.is_some() {
                    w.set_layer_mapped(false);
                }
            });
        };
        let draft = drawer
            .update(cx, |view, w, cx| {
                view.after_next_draw(w, move |cx| {
                    if ready.is_closed() || !ready.is_empty() {
                        finish(cx);
                    } else {
                        cx.spawn(async move |cx| {
                            let _ = ready.recv().await;
                            cx.update(finish);
                        })
                        .detach();
                    }
                });
                view.focused_draft(w, cx)
            })
            .ok()?;
        let closed = cx.observe_release_in(&drawer.entity(cx).ok()?, window, |this, _, w, _| {
            this.handoff = None;
            w.set_layer_mapped(false);
        });
        Some(Self { draft, _closed: closed })
    }

    pub(super) fn key(&self, event: &KeyDownEvent, model: &Entity<crate::model::Model>, cx: &mut App) {
        cx.stop_propagation();
        let key = &event.keystroke;
        let model = model.read(cx);
        if !model.snapshot.locked
            && model.active_popover.is_none()
            && key.modifiers.is_subset_of(&Modifiers::shift())
            && let Some(text) = key.key_char.as_deref()
            && !text.is_empty()
            && !text.chars().any(char::is_control)
            && let Some(draft) = &self.draft
            && let Some(drawer) = drawer::agent_window(model)
        {
            let _ = drawer.update(cx, |view, w, cx| view.type_in_draft(draft, text, w, cx));
        }
    }
}
