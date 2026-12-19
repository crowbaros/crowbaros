// SPDX-License-Identifier: MIT
use super::*;
use crate::app::Prompt;
use crowbar_ui::{ButtonVariant, action_button};
use gpui::{KeyDownEvent, Role};

impl Viewer {
    pub(crate) fn may_leave_fill(&mut self, replacing: bool, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.fill.draft.confirming_close || self.fill.processing.is_some() {
            return false;
        }
        let writing = matches!(self.prompt, Some(Prompt::FillText(..))) && !self.field.read(cx).value().is_empty();
        let pending = writing || (!self.fill.items.is_empty() && self.fill.draft.is_dirty());
        if !pending {
            return true;
        }
        if self.busy || self.field.read(cx).is_composing() {
            return false;
        }
        self.end_fill_drag();
        self.fill.draft.request_close_if(pending);
        self.fill.replacing = replacing;
        self.fill.controls.handle("Keep editing", cx).focus(w, cx);
        cx.notify();
        false
    }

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
        let mut choices = div().flex().gap_2();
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
                .gap_4()
                .p_4()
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
