// SPDX-License-Identifier: MIT

use super::{Overlay, Palette, Picker, Pt, Screen, Sheet, button, card, cramped, hint, strip};
use crate::{
    capture::PixelRect,
    screenshot::{coords, picker::Mode},
    ui::palette_keycap,
};
use crowbar_theme::typography::TextSize;
use crowbar_ui::Icon;
use gpui::{prelude::*, *};

pub(super) fn fresh(event: &ClickEvent) -> bool {
    !event.is_keyboard() && event.click_count() == 1
}

pub(super) fn help_button(p: Palette, cx: &mut Context<Overlay>) -> Stateful<Div> {
    button("screenshot-help", "Shortcuts", p, false)
        .aria_keyshortcuts("?")
        .child(p.icon(Icon::Help, p.text, 15.))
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
        .text_size(p.interface.px(if small { 12. } else { 13. }))
}

impl Overlay {
    pub(super) fn selection_tools(
        &self,
        picker: &Picker,
        size: Pt,
        pixels: Option<PixelRect>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let small = size.x < f32::from(p.grow(380.)) || size.y < f32::from(p.grow(260.));
        let side = px(if small { 24. } else { 28. });
        let height = p.grow(if small { 24. } else { 28. });
        let compact = size.x < f32::from(p.grow(258.));
        let mode = button("capture-mode", "Capture mode", p, false)
            .aria_description(picker.mode.name())
            .aria_keyshortcuts("M")
            .w(p.grow(88.))
            .px(px(if small { 2. } else { 8. }))
            .when(small, |el| el.w(p.grow(70.)).whitespace_nowrap())
            .when(cramped(size, p), |el| el.flex_shrink_1().min_w_0())
            .gap(px(4.))
            .h(height)
            .child(div().min_w_0().truncate().child(picker.mode.name()))
            .child(p.icon(Icon::ChevronDown, p.muted, 12.).flex_none())
            .on_click(cx.listener(|s, event, _, cx| {
                if fresh(event)
                    && !s.busy
                    && let Screen::Pick(picker, _) = &s.screen
                    && !picker.dragging()
                {
                    s.set_sheet(Some(Sheet::Modes(picker.mode)));
                    cx.notify();
                }
            }));
        let edit = button("annotate", "Edit before saving", p, false)
            .role(Role::CheckBox)
            .aria_toggled(picker.annotate.into())
            .aria_keyshortcuts("E")
            .w(p.grow(102.))
            .h(height)
            .gap(px(4.))
            .px(px(if small { 2. } else { 8. }))
            .when(small, |el| el.w(p.grow(70.)).whitespace_nowrap())
            .child(
                div()
                    .size(px(if small { 13. } else { 15. }))
                    .flex_none()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(rgb(if picker.annotate { p.accent } else { p.muted }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(picker.annotate, |el| {
                        el.bg(rgb(p.accent)).child(p.icon(Icon::Check, p.on_accent, 12.))
                    }),
            )
            .when(compact, |el| el.w(side).px_0())
            .when(!compact, |el| el.child("Edit first"))
            .on_click(cx.listener(|s, event, _, cx| {
                if fresh(event)
                    && !s.busy
                    && let Screen::Pick(picker, _) = &mut s.screen
                {
                    picker.toggle_edit();
                    cx.notify();
                }
            }));
        let ask = button("capture-ask", "Ask Agent", p, picker.ask)
            .aria_keyshortcuts("Control+Shift+A")
            .aria_toggled(picker.ask.into())
            .h(height)
            .px(px(if small { 4. } else { 8. }))
            .whitespace_nowrap()
            .child(if small { "Ask" } else { "Ask Agent" })
            .on_click(cx.listener(|s, event, w, cx| {
                if fresh(event) {
                    s.ask_agent(w, cx);
                }
            }));
        let cancel = button("capture-cancel", "Cancel", p, false)
            .aria_keyshortcuts("Escape")
            .h(height)
            .when(small, |el| el.w(side).px_0().child(p.icon(Icon::Close, p.text, 14.)))
            .when(!small, |el| el.child("Cancel"))
            .on_click(cx.listener(|s, event, w, cx| {
                if fresh(event) {
                    s.discard(w, cx);
                }
            }));
        let main = div()
            .flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(if small { 2. } else { 5. }))
            .cursor_default()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .child(mode)
            .child(hint(edit, "Edit first · E".into(), p))
            .child(hint(ask, "Ask Agent · Ctrl+Shift+A".into(), p))
            .child(hint(help_button(p, cx).w(side).h(height).px_0(), "Shortcuts".into(), p))
            .child(cancel);
        let inset = px(4.);
        strip(picker.tools_at_top)
            .when(picker.tools_at_top, |el| el.top(inset))
            .when(!picker.tools_at_top, |el| el.bottom(inset))
            .child(
                controls(p, small)
                    .id("capture-controls")
                    .role(Role::Group)
                    .aria_label("Screenshot controls")
                    .w(px(
                        (size.x - 10.).clamp(1., p.grow(if small { 284. } else { 436. }).into())
                    ))
                    .flex_col()
                    .on_mouse_move(|_, _, cx| cx.stop_propagation())
                    .on_any_mouse_down(cx.listener(|s, event: &MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        if event.button == MouseButton::Left
                            && event.click_count == 1
                            && !s.busy
                            && s.sheet.is_none()
                            && let Screen::Pick(picker, _) = &mut s.screen
                        {
                            picker.press_guide(coords(&picker.target, event.position, w));
                            if picker.dragging() {
                                s.empty_recall = None;
                            }
                            cx.notify();
                        }
                    }))
                    .child(main)
                    .child(self.selection_guide(picker, pixels, small, p, cx)),
            )
    }

    fn selection_guide(
        &self,
        picker: &Picker,
        pixels: Option<PixelRect>,
        small: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let height = p.grow(if small { 24. } else { 28. });
        let edit = picker.annotate;
        let ask = picker.ask;
        let selection = picker.selection();
        let prompt = match picker.mode {
            Mode::Smart if picker.ask => "Drag or click to ask".into(),
            Mode::Region if picker.ask && pixels.is_none() => "Drag a region to ask".into(),
            Mode::Smart if small && !edit && p.text_size() > TextSize::DEFAULT => "Save + copy".into(),
            Mode::Smart if small && !edit => "Drag or click · Save + copy".into(),
            Mode::Smart if picker.annotate => "Drag or click to edit".into(),
            Mode::Smart => "Drag or click to save and copy".into(),
            Mode::Region if pixels.is_none() && !small => "Drag or press Enter to set a corner".into(),
            Mode::Region if pixels.is_none() => "Drag a region".into(),
            Mode::Window if picker.target.windows.is_empty() => "No windows here".into(),
            Mode::Window if pixels.is_none() => "Point at a window".into(),
            Mode::Window if !small => "Use ← or → to choose".into(),
            Mode::Region if small => String::new(),
            _ => pixels.map_or_default(|b| format!("{} × {}", b.width, b.height)),
        };
        div()
            .flex()
            .w_full()
            .h(height)
            .items_center()
            .justify_between()
            .gap(px(4.))
            .when(!prompt.is_empty(), |el| {
                el.child(
                    div()
                        .id("capture-guide")
                        .role(Role::Status)
                        .aria_label(prompt.clone())
                        .mx(px(if small { 1. } else { 6. }))
                        .text_color(rgb(p.muted))
                        .min_w_0()
                        .truncate()
                        .child(prompt),
                )
            })
            .when(matches!(picker.mode, Mode::Smart | Mode::Region), |el| {
                let aspect = button("aspect", "Region aspect ratio", p, false)
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .on_mouse_move(|_, _, cx| cx.stop_propagation())
                    .aria_description(picker.aspect.label())
                    .aria_keyshortcuts("Tab")
                    .px(px(if small { 4. } else { 6. }))
                    .h(height)
                    .bg(rgb(p.surface))
                    .when(!small, |el| el.child(palette_keycap("Tab", p)))
                    .child(picker.aspect.label())
                    .on_click(cx.listener(|s, event: &ClickEvent, _, cx| {
                        if !event.is_keyboard()
                            && s.sheet.is_none()
                            && !s.busy
                            && let Screen::Pick(picker, frozen) = &mut s.screen
                        {
                            picker.cycle_aspect(false, frozen);
                            cx.notify();
                        }
                    }));
                el.child(hint(aspect, "Region aspect ratio · Tab".into(), p))
            })
            .when(picker.mode != Mode::Smart && pixels.is_some(), |el| {
                el.child(
                    button(
                        (if edit { "capture-edit" } else { "capture-save" }, picker.mode as usize),
                        "Capture",
                        p,
                        true,
                    )
                    .aria_description(if ask {
                        "Review in Quote"
                    } else if edit {
                        "Open in the editor"
                    } else {
                        "Save and copy"
                    })
                    .h(height)
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .on_mouse_move(|_, _, cx| cx.stop_propagation())
                    .aria_keyshortcuts("Enter")
                    .child(if ask {
                        "Ask Agent"
                    } else if edit {
                        "Capture to edit"
                    } else {
                        "Capture"
                    })
                    .on_click(cx.listener(move |s, event, w, cx| {
                        if fresh(event)
                            && let Screen::Pick(picker, _) = &s.screen
                            && picker.annotate == edit
                            && picker.ask == ask
                            && picker.selection() == selection
                        {
                            s.enter(w, cx);
                        }
                    })),
                )
            })
    }
}
