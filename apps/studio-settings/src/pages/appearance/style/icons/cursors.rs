// SPDX-License-Identifier: MIT

use super::{Editor, Field, Settings, choice, controls, edit};
use crowbar_actions::fulcrum::FulcrumBridge;
use crowbar_theme::cursor::{Cursor, Family, Size};
use crowbar_ui::{CursorShape, compact::focus_ring};
use gpui::{Context, Div, FocusHandle, Role, Window, div, img, prelude::*, px, rgb};
use std::sync::Arc;

pub(super) struct Controls {
    sample: FocusHandle,
    family: Field,
    size: Field,
    checking: bool,
    support_note: Option<&'static str>,
}

impl Controls {
    pub(super) fn check_support(&mut self, bridge: Arc<dyn FulcrumBridge>, cx: &mut Context<Settings>) {
        if self.checking {
            return;
        }
        self.checking = true;
        let query = cx.background_executor().spawn(async move { bridge.supports_cursor() });
        cx.spawn(async move |this, cx| {
            let result = query.await;
            let _ = this.update(cx, |this, cx| {
                let cursors = &mut controls(this).icons.cursors;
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

    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            sample: cx.focus_handle(),
            family: Field::new("Cursor family", cx).described_by("Apps can supply their own cursors. Ctrl Shift P"),
            size: Field::new("Cursor size", cx).described_by("Logical pixels before display scaling."),
            checking: false,
            support_note: None,
        }
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut Context<Settings>) {
        self.family.focus(window, cx);
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        self.family.is_focused(window) || self.size.is_focused(window) || self.sample.is_focused(window)
    }

    pub(super) fn render(&self, editor: &Editor<'_, '_>, width: f32, stack: bool) -> gpui::Stateful<Div> {
        let p = editor.tools.palette;
        let cursor = editor.state.preferences().cursor;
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
                cursor.family,
                &Family::ALL,
                |family| img(CursorShape::Arrow.image(family)).size(px(20.)),
                |preferences, family| preferences.cursor.family = family,
            ))
            .child(editor.rows.row(
                &self.size,
                cursor.size.to_string(),
                Size::ALL.map(|size| (size.to_string(), size == cursor.size)),
                |this, index, cx| edit(this, cx, |preferences| preferences.cursor.size = Size::ALL[index]),
            ))
            .when_some(self.support_note, |d, text| {
                d.child(editor.tools.status("cursor-support", text, p.muted).px_2())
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

    fn preview(&self, editor: &Editor<'_, '_>, cursor: Cursor, width: f32, stack: bool) -> Div {
        let window = editor.tools.window;
        let p = editor.tools.palette;
        let Cursor { family, size } = cursor;
        let caption = format!("{family} · {size}");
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
            .h(if short { p.grow(52.) } else { px(80.) })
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
                        .line_height(p.interface.line(18.))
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
    }
}
