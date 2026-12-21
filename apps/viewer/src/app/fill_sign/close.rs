// SPDX-License-Identifier: MIT
use super::*;
use crate::app::Prompt;
use crowbar_ui::{ButtonVariant, action_button};
use gpui::{KeyDownEvent, Role};

impl Editor {
    pub(crate) fn may_leave(
        &mut self,
        writing: bool,
        replacing: bool,
        blocked: bool,
        w: &mut Window,
        cx: &mut Context<Viewer>,
    ) -> bool {
        if self.draft.confirming_close || self.processing.is_some() {
            return false;
        }
        let pending = writing || (!self.items.is_empty() && self.draft.is_dirty());
        if pending && blocked {
            return false;
        }
        if self.draft.request_close_if(pending) {
            return true;
        }
        self.drag = None;
        self.replacing = replacing;
        self.controls.handle("Keep editing", cx).focus(w, cx);
        cx.notify();
        false
    }
}

impl Viewer {
    fn answer_fill(&mut self, discard: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.fill.draft.keep_editing();
        if matches!(self.prompt, Some(Prompt::FillText(..))) {
            self.field.update(cx, |f, cx| f.focus(w, cx));
        } else {
            self.focus.focus(w, cx);
        }
        if discard {
            if self.fill.replacing {
                self.choose_replacement(w, cx);
            } else {
                w.remove_window();
            }
        }
        cx.notify();
    }

    pub(crate) fn fill_confirmation(&mut self, w: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.fill.draft.confirming_close {
            return None;
        }
        let message = if self.fill.replacing {
            "Discard unsaved Fill & Sign edits when opening another file?"
        } else {
            "Discard unsaved Fill & Sign edits and close this window?"
        };
        let p = self.palette;
        let mut choices = div().flex().gap(px(8.));
        for (label, variant, discard) in [
            ("Keep editing", ButtonVariant::Primary, false),
            ("Discard edits", ButtonVariant::Secondary, true),
        ] {
            let owner = cx.entity();
            let focus = self.fill.controls.handle(label, cx);
            choices = choices.child(action_button(
                label,
                &focus,
                label,
                p,
                w,
                variant,
                true,
                move |w, cx| {
                    owner.update(cx, |s, cx| s.answer_fill(discard, w, cx));
                },
            ));
        }
        Some(
            div()
                .id("confirm-fill")
                .role(Role::Dialog)
                .aria_label(message)
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(16.))
                .p(px(16.))
                .bg(rgb(p.canvas))
                .text_color(rgb(p.text))
                .font(p.interface.font())
                .text_size(p.interface.px(14.))
                .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                    match e.keystroke.key.as_str() {
                        "escape" => s.answer_fill(false, w, cx),
                        "tab" if e.keystroke.modifiers.shift => w.focus_prev(cx),
                        "tab" => w.focus_next(cx),
                        _ => return,
                    }
                    w.prevent_default();
                    cx.stop_propagation();
                }))
                .child(message)
                .child(choices)
                .into_any_element(),
        )
    }
}
