// SPDX-License-Identifier: MIT

use super::{Overlay, Palette, Picker, Pt, Screen, Sheet, button, card, hint, icon, strip};
use crate::{screenshot::picker::Mode, ui::palette_keycap};
use gpui::{prelude::*, *};

fn fresh(event: &ClickEvent) -> bool {
    !event.is_keyboard() && event.click_count() == 1
}

pub(super) fn help_button(p: Palette, cx: &mut Context<Overlay>) -> Stateful<Div> {
    button("screenshot-help", "Shortcuts", p, false)
        .aria_keyshortcuts("?")
        .child("?")
        .on_click(cx.listener(|s, event, _, cx| {
            if fresh(event) {
                s.shortcuts(cx);
            }
        }))
}

fn controls(p: Palette, small: bool) -> Div {
    card(p)
        .p(px(if small { 3. } else { 5. }))
        .gap(px(if small { 2. } else { 5. }))
        .rounded(px(if small { 9. } else { 11. }))
        .text_size(px(if small { 12. } else { 13. }))
}

impl Overlay {
    pub(super) fn tools_for_selection(&self, picker: &Picker, size: Pt, p: Palette, cx: &mut Context<Self>) -> Div {
        let small = size.x < 380. || size.y < 260.;
        let height = px(if small { 24. } else { 28. });
        let mode = button("capture-mode", "Capture mode", p, false)
            .aria_description(picker.mode.name())
            .aria_keyshortcuts("M")
            .px(px(if small { 2. } else { 8. }))
            .when(small, |el| el.w(px(70.)).whitespace_nowrap())
            .gap(px(4.))
            .h(height)
            .child(picker.mode.name())
            .child(icon("chevron-down", p.muted, 12.))
            .on_click(cx.listener(|s, event, _, cx| {
                if fresh(event)
                    && !s.busy
                    && let Screen::Pick(picker, _) = &s.screen
                    && !picker.dragging()
                {
                    s.sheet = Some(Sheet::Modes(picker.mode));
                    cx.notify();
                }
            }));
        let edit = button("annotate", "Edit before saving", p, picker.annotate)
            .aria_toggled(picker.annotate.into())
            .aria_keyshortcuts("E")
            .h(height)
            .gap(px(4.))
            .px(px(if small { 2. } else { 8. }))
            .when(small, |el| el.w(px(70.)).whitespace_nowrap())
            .child(icon(
                if picker.annotate { "check" } else { "pencil" },
                if picker.annotate { p.on_accent } else { p.muted },
                if small { 12. } else { 15. },
            ))
            .child("Edit first")
            .on_click(cx.listener(|s, event, _, cx| {
                if fresh(event)
                    && !s.busy
                    && let Screen::Pick(picker, _) = &mut s.screen
                {
                    picker.annotate = !picker.annotate;
                    cx.notify();
                }
            }));
        let cancel = button("capture-cancel", "Cancel", p, false)
            .aria_keyshortcuts("Escape")
            .h(height)
            .when(small, |el| el.w(height).px_0().child(icon("close", p.text, 14.)))
            .when(!small, |el| el.child("Cancel"))
            .on_click(cx.listener(|s, event, w, cx| {
                if fresh(event) {
                    s.discard(w, cx);
                }
            }));
        strip(true).top(px(if small { 5. } else { 12. })).child(
            controls(p, small)
                .cursor_default()
                .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                .on_mouse_move(|_, _, cx| cx.stop_propagation())
                .child(mode)
                .child(hint(edit, "Edit before saving or copying · E".into(), p))
                .child(hint(help_button(p, cx).size(height).px_0(), "Shortcuts".into(), p))
                .child(cancel),
        )
    }

    pub(super) fn selection_guide(
        &self,
        picker: &Picker,
        size: Pt,
        ready: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let small = size.x < 380. || size.y < 260.;
        let height = px(if small { 24. } else { 28. });
        let prompt = match picker.mode {
            Mode::Smart if size.x < 270. => "Drag or click",
            Mode::Smart if size.x < 520. => "Drag a region or click",
            Mode::Smart => "Drag a region or click a window or the display",
            Mode::Region if !ready => "Drag a region",
            Mode::Window if picker.target.windows.is_empty() => "No windows here",
            Mode::Window if !ready => "Point at a window",
            Mode::Window if size.x >= 340. => "Use ← or → to choose",
            _ => "",
        };
        let guide = controls(p, small)
            .max_w(px((size.x - 10.).max(1.)))
            .when(!prompt.is_empty(), |el| {
                el.child(div().px(px(6.)).min_w_0().truncate().child(prompt))
            })
            .when(matches!(picker.mode, Mode::Smart | Mode::Region), |el| {
                let aspect = button("aspect", "Region aspect ratio", p, false)
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .on_mouse_move(|_, _, cx| cx.stop_propagation())
                    .aria_description(picker.aspect.label())
                    .aria_keyshortcuts("Tab")
                    .px(px(6.))
                    .h(height)
                    .bg(rgb(p.surface))
                    .when(size.x >= 520., |el| el.child(palette_keycap("Tab", p)))
                    .child(picker.aspect.label())
                    .on_click(cx.listener(|s, event, _, cx| {
                        if fresh(event)
                            && !s.busy
                            && let Screen::Pick(picker, _) = &mut s.screen
                        {
                            picker.aspect.cycle(false);
                            cx.notify();
                        }
                    }));
                el.child(hint(aspect, "Region aspect ratio · Tab".into(), p))
            })
            .when(picker.mode != Mode::Smart && ready, |el| {
                el.child(
                    button("capture-confirm", "Capture", p, true)
                        .h(height)
                        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                        .on_mouse_move(|_, _, cx| cx.stop_propagation())
                        .aria_keyshortcuts("Enter")
                        .child(if picker.annotate { "Capture to edit" } else { "Capture" })
                        .on_click(cx.listener(|s, event, w, cx| {
                            if fresh(event) {
                                s.enter(w, cx);
                            }
                        })),
                )
            });
        strip(false).bottom(px(if small { 5. } else { 12. })).child(guide)
    }
}
