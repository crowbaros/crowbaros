// SPDX-License-Identifier: MIT
use super::Launcher;
use crate::{channel, drawer};
use gpui::*;

pub(super) struct Handoff {
    draft: Option<(EntityId, String)>,
    _shown: Task<()>,
    _closed: Subscription,
}

impl Handoff {
    pub(super) fn begin(launcher: &Launcher, window: &Window, cx: &mut Context<Launcher>) -> Option<Self> {
        let model = launcher.model.read(cx);
        let drawer = drawer::agent_window(model)?;
        let ready = model.compositor.after_agent_keyboard();
        let (frame, drawn) = channel::channel();
        let draft = drawer
            .update(cx, |view, w, cx| {
                w.on_next_frame(move |_, _| {
                    let _ = frame.send(());
                });
                view.focused_draft(w, cx)
            })
            .ok()?;
        let closed = cx.observe_release_in(&drawer.entity(cx).ok()?, window, |this, _, w, _| {
            this.handoff = None;
            w.set_layer_mapped(false);
        });
        let session = launcher.session;
        let shown = cx.spawn_in(window, async move |this, cx| {
            let _ = drawn.recv().await;
            let _ = ready.recv().await;
            let _ = this.update_in(cx, |this, w, _| {
                if this.session == session {
                    w.set_layer_mapped(false);
                }
            });
        });
        Some(Self {
            draft,
            _shown: shown,
            _closed: closed,
        })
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
