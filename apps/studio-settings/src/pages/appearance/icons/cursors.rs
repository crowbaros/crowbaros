// SPDX-License-Identifier: MIT

use super::{Editor, Field, Settings, choice, editor, note, tab_focus, toggled};
use crate::pages::appearance::AppearancePage;
use crowbar_theme::cursor::{Cursor, CursorEdits, Family, Reset, Size};
use crowbar_ui::{CursorShape, compact::focus_ring, toggle_pill};
use gpui::{Context, Div, FocusHandle, Role, Window, div, img, prelude::*, px, rgb};

pub(super) struct Controls {
    sample: FocusHandle,
    family: Field,
    size: Field,
    lock_family: FocusHandle,
    lock_size: FocusHandle,
    checking: bool,
    support_note: Option<&'static str>,
}

impl AppearancePage {
    pub(in crate::pages::appearance) fn check_cursor_support(&mut self, cx: &mut Context<Settings>) {
        let cursors = &mut self.inspector.icons.cursors;
        if cursors.checking {
            return;
        }
        cursors.checking = true;
        cursors.support_note = None;
        let bridge = self.settings_bridge.clone();
        let query = cx.background_executor().spawn(async move { bridge.supports_cursor() });
        cx.spawn(async move |this, cx| {
            let result = query.await;
            let _ = this.update(cx, |this, cx| {
                let cursors = &mut this.pages.appearance.inspector.icons.cursors;
                cursors.checking = false;
                cursors.support_note = match result {
                    Ok(true) => None,
                    Ok(false) => Some("This desktop keeps its own cursor. You can still preview and save."),
                    Err(_) => Some("Can’t check desktop cursor support. You can still preview and save."),
                };
                cx.notify();
            });
        })
        .detach();
    }
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            sample: cx.focus_handle(),
            family: Field::new("Cursor family", cx).described_by("Apps can supply their own cursors. Ctrl Shift P"),
            size: Field::new("Cursor size", cx).described_by("Logical pixels before display scaling."),
            lock_family: tab_focus(cx),
            lock_size: tab_focus(cx),
            checking: false,
            support_note: None,
        }
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut Context<Settings>) {
        self.family.focus(window, cx);
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        self.family.is_focused(window)
            || self.size.is_focused(window)
            || self.lock_family.is_focused(window)
            || self.lock_size.is_focused(window)
            || self.sample.is_focused(window)
    }

    pub(super) fn render(&self, editor: &Editor<'_, '_>, width: f32, stack: bool) -> gpui::Stateful<Div> {
        let p = editor.tools.palette;
        let cursor = editor.state.cursor();
        let adjustment = cursor.adjustment;
        let family = cursor.locked.family.is_some();
        let size = cursor.locked.size.is_some();
        let hint = match (family, size) {
            (true, true) => Some("Unlock a setting to use this theme’s choice for it."),
            (true, false) => Some("Unlock the family to use this theme’s cursor."),
            (false, true) => Some("Unlock the size to use this theme’s cursor size."),
            (false, false) => None,
        };
        let sizes = std::iter::once(None).chain(Size::ALL.map(Some));
        let size_label = |s: Option<Size>| s.map_or_else(|| "Inherit".into(), |value| value.to_string());
        let fields = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_1()
            .when(stack, |d| d.flex_none().w_full())
            .child(choice(
                &editor.rows,
                &self.family,
                adjustment.family,
                &Family::ALL,
                |family| img(CursorShape::Arrow.image(family)).size(px(20.)),
                |state, family| {
                    state.edit_cursor(CursorEdits {
                        family,
                        reset: Some(Reset::Family),
                        ..Default::default()
                    });
                },
            ))
            .child(editor.rows.row(
                &self.size,
                size_label(adjustment.size),
                sizes.map(|value| (size_label(value), value == adjustment.size)),
                move |this, index, cx| {
                    editor::edit(this, cx, |state| {
                        state.edit_cursor(CursorEdits {
                            size: index.checked_sub(1).map(|i| Size::ALL[i]),
                            reset: Some(Reset::Size),
                            ..Default::default()
                        });
                    });
                },
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(self.lock(editor, Part::Family, family))
                    .child(self.lock(editor, Part::Size, size)),
            )
            .when_some(hint, |d, text| d.child(note(p, "cursor-lock-hint", text.into())))
            .when_some(self.support_note, |d, text| {
                d.child(note(p, "cursor-support", text.into()))
            });
        div()
            .id("cursor-details")
            .role(Role::Group)
            .aria_label("Cursor details")
            .flex()
            .mt_2()
            .gap_4()
            .when(stack, |d| d.flex_col().gap_2())
            .child(self.preview(editor, cursor, width, stack))
            .child(fields)
    }

    fn lock(&self, editor: &Editor<'_, '_>, part: Part, on: bool) -> gpui::Stateful<Div> {
        let (id, label, name) = match part {
            Part::Family => ("lock-cursor-family", "Lock family", "Lock cursor family"),
            Part::Size => ("lock-cursor-size", "Lock size", "Lock cursor size"),
        };
        let handle = match part {
            Part::Family => &self.lock_family,
            Part::Size => &self.lock_size,
        };
        let focus = handle.clone();
        editor
            .tools
            .link(id, handle, label, editor.editable, move |this, w, cx| {
                this.pages.appearance.inspector.choices.hide();
                w.focus(&focus, cx);
                let mut edit = CursorEdits::default();
                match part {
                    Part::Family => edit.lock_family = Some(!on),
                    Part::Size => edit.lock_size = Some(!on),
                }
                editor::edit(this, cx, |state| state.edit_cursor(edit));
            })
            .role(Role::Switch)
            .aria_label(name)
            .aria_description("Keep this choice across themes.")
            .aria_toggled(toggled(on))
            .bg(gpui::transparent_black())
            .gap_2()
            .child(toggle_pill(on, editor.tools.palette))
    }

    fn preview(&self, editor: &Editor<'_, '_>, cursor: Cursor, width: f32, stack: bool) -> Div {
        let window = editor.tools.window;
        let p = editor.tools.palette;
        let resolved = cursor.resolve();
        let family = resolved.family.value;
        let size = resolved.size.value;
        let caption = format!("{family} · {size}");
        let sources = if resolved.family.source == resolved.size.source {
            resolved.family.source.label().to_owned()
        } else {
            format!(
                "Family: {} · Size: {}",
                resolved.family.source.label(),
                resolved.size.source.label()
            )
        };
        let short = crate::layout::Layout::short(window);
        let focus = self.sample.clone().tab_stop(stack || short);
        let span = if stack { width - 24. } else { (width * 0.44).min(390.) };
        let side = f32::from(size.pixels());
        let gap = if span < 250. { 6. } else { 12. };
        let available = span - if short { 88. } else { 8. };
        let count = (available / (side + gap)).floor().clamp(1., 4.) as usize;
        let shapes = [
            CursorShape::Arrow,
            CursorShape::Pointer,
            CursorShape::Text,
            CursorShape::Horizontal,
        ];
        let sample = div()
            .id("cursor-preview")
            .debug_selector(|| "Cursor sample".into())
            .role(Role::Group)
            .aria_label(format!("Cursor preview: {caption}"))
            .aria_description(format!("Bundled. {sources}"))
            .track_focus(&focus)
            .map(|d| crate::scroll::target(d, focus.is_focused(window)))
            .when(focus.is_focused(window) && window.last_input_was_keyboard(), |d| {
                focus_ring(d, p)
            })
            .bg(rgb(p.canvas))
            .rounded(px(7.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(gap))
            .h(px(if short { 52. } else { 80. }))
            .flex_none()
            .children(
                shapes
                    .into_iter()
                    .take(count)
                    .map(|shape| img(shape.image(family)).size(px(side)).flex_none()),
            )
            .when(short, |d| {
                d.child(
                    div()
                        .debug_selector(|| "Cursor caption".into())
                        .flex()
                        .flex_col()
                        .line_height(px(18.))
                        .text_size(p.interface.px(12.))
                        .child(div().font_weight(p.interface.emphasis()).child(family.to_string()))
                        .child(div().text_color(rgb(p.muted)).child(size.to_string())),
                )
            });
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_1()
            .when(stack, Styled::w_full)
            .when(!stack, |d| d.w(px(span)))
            .child(sample)
            .when(!short, |d| {
                d.child(
                    div()
                        .debug_selector(|| "Cursor caption".into())
                        .px_2()
                        .text_size(p.interface.px(13.))
                        .font_weight(p.interface.emphasis())
                        .child(caption),
                )
            })
            .child(note(p, "cursor-source", format!("Bundled · {sources}")))
    }
}

#[derive(Clone, Copy)]
enum Part {
    Family,
    Size,
}
