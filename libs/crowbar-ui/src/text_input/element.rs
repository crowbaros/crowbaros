// SPDX-License-Identifier: MIT AND Apache-2.0

use super::{TextInput, TextInputStyle};
use crate::TEXT_LABEL;
use gpui::{
    App, Bounds, Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity, GlobalElementId, Hsla,
    IntoElement, LayoutId, MouseButton, PaintQuad, Pixels, Render, Role, ShapedLine, SharedString, Style, TextRun,
    TruncateFrom, UnderlineStyle, Window, div, fill, point, prelude::*, px, relative, rgb, rgba, size,
};

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    line: Option<ShapedLine>,
    line_origin: gpui::Point<Pixels>,
    scroll_x: Pixels,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let is_empty = input.state.is_empty();
        let selected_display = input.state.selected_display_range();
        let cursor_display = input.state.cursor_display_offset();
        let style = window.text_style();

        let (display_text, text_color): (SharedString, Hsla) = if is_empty {
            (
                input.state.placeholder().to_string().into(),
                rgb(input.palette.muted).into(),
            )
        } else {
            (input.state.display_text().into(), style.color)
        };

        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if !is_empty && let Some(marked_range) = input.state.marked_display_range() {
            vec![
                TextRun {
                    len: marked_range.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked_range.end.saturating_sub(marked_range.start),
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.0),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len().saturating_sub(marked_range.end),
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect()
        } else if let Some(writing) = &input.writing {
            writing.runs(run, input.palette)
        } else {
            vec![run]
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let (display_text, runs) = if is_empty {
            let mut wrapper = window.text_system().line_wrapper(style.font(), font_size);
            let room = bounds.size.width - px(4.);
            let (text, runs) = wrapper.truncate_line(display_text, room, "…", &runs, TruncateFrom::End);
            (text, runs.into_owned())
        } else {
            (display_text, runs)
        };
        let line = window.text_system().shape_line(display_text, font_size, &runs, None);

        let cursor_pos = if is_empty {
            px(0.)
        } else {
            line.x_for_index(cursor_display)
        };
        let available = (bounds.size.width - px(4.)).max(px(1.));
        let max_scroll = if is_empty {
            px(0.)
        } else {
            (line.x_for_index(line.text.len()) - available).max(px(0.))
        };
        let scroll_x = input
            .scroll_x
            .max(cursor_pos - available)
            .min(cursor_pos)
            .max(px(0.))
            .min(max_scroll);

        let (selection, cursor) = if selected_display.is_empty() || is_empty {
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(bounds.left() - scroll_x + cursor_pos, bounds.top()),
                        size(px(2.), bounds.bottom() - bounds.top()),
                    ),
                    rgb(input.palette.focus),
                )),
            )
        } else {
            (
                Some(
                    fill(
                        Bounds::from_corners(
                            point(
                                bounds.left() - scroll_x + line.x_for_index(selected_display.start),
                                bounds.top(),
                            ),
                            point(
                                bounds.left() - scroll_x + line.x_for_index(selected_display.end),
                                bounds.bottom(),
                            ),
                        ),
                        rgba(input.palette.selection_bg()),
                    )
                    .border_widths(gpui::Edges {
                        bottom: px(1.),
                        ..Default::default()
                    })
                    .border_color(rgb(input.palette.inks.selection)),
                ),
                None,
            )
        };
        PrepaintState {
            line: Some(line),
            line_origin: if is_empty && input.focus_handle.is_focused(window) {
                point(bounds.left() + px(4.), bounds.top())
            } else {
                point(bounds.left() - scroll_x, bounds.top())
            },
            scroll_x,
            cursor,
            selection,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(&focus_handle, ElementInputHandler::new(bounds, self.input.clone()), cx);
        if let Some(selection) = prepaint.selection.take() {
            window.paint_quad(selection);
        }
        let Some(line) = prepaint.line.take() else {
            return;
        };
        let _ = line.paint(
            prepaint.line_origin,
            window.line_height(),
            gpui::TextAlign::Left,
            None,
            window,
            cx,
        );

        if focus_handle.is_focused(window)
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }

        self.input.update(cx, |input, _cx| {
            input.scroll_x = prepaint.scroll_x;
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let face = if self.monospace { p.mono } else { p.interface };
        let focused = self.focus_handle.is_focused(window);
        let mut key_ctx = gpui::KeyContext::default();
        key_ctx.add("CrowbarTextInput");
        if self.emit_submit_cancel && !self.has_edit_menu() {
            key_ctx.add("CrowbarTextInputSubmit");
        }
        let writing = self.writing.as_mut();
        let participating = writing.is_some();
        let description = writing.and_then(|writing| {
            writing.track_focus(&self.focus_handle, window, cx);
            key_ctx.add("WritingInput");
            if writing.menu.is_some() {
                key_ctx.add("WritingMenu");
            }
            writing.description(&self.state)
        });

        // Keep ever-masked inputs as PasswordInput with no exposed AccessKit value even when visually revealed.
        let secret = self.state.is_sensitive() || self.is_masked();
        let placeholder = self.state.placeholder().to_string();
        let accessible_name: Option<SharedString> =
            self.aria_label.clone().filter(|s| !s.trim().is_empty()).or_else(|| {
                let fallback = placeholder.trim().trim_end_matches(['…', '.']).trim();
                (!fallback.is_empty()).then(|| fallback.to_string().into())
            });
        let exposed_text = (!secret).then(|| self.state.text().to_string());

        let mut root = div()
            .id(("crowbar-text-input", cx.entity_id()))
            .role(if secret { Role::PasswordInput } else { Role::TextInput })
            .when_some(accessible_name, gpui::StatefulInteractiveElement::aria_label)
            .aria_disabled(self.disabled)
            .when_some(description, gpui::StatefulInteractiveElement::aria_description)
            .when(!placeholder.is_empty(), |d| d.aria_placeholder(placeholder))
            .when_some(exposed_text, |d, text| {
                let run_text = text.clone();
                d.aria_value(text).a11y_synthetic_children(move |builder| {
                    let run_id = builder.synthetic_node_id("text-run");
                    let mut run = gpui::accesskit::Node::new(Role::TextRun);
                    let char_lengths: Vec<u8> = run_text.chars().map(|c| c.len_utf8() as u8).collect();
                    run.set_value(run_text);
                    run.set_character_lengths(char_lengths);
                    builder.push_child(run_id, run);
                })
            })
            .flex()
            .flex_1();
        match self.style {
            TextInputStyle::Field => {
                root = root
                    .items_center()
                    .h(p.grow(38.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .bg(rgb(p.surface))
                    .border_2()
                    .border_color(rgb(if focused { p.focus } else { p.line }))
                    .when(focused, gpui::Styled::border_dashed)
                    .text_size(face.px(self.text_size_px.unwrap_or(TEXT_LABEL)))
                    .line_height(face.line(self.line_height_px.unwrap_or(20.)));
            }
            TextInputStyle::Bare => {
                root = root
                    .items_center()
                    .when_some(self.text_size_px, |d, s| d.text_size(face.px(s)))
                    .when_some(self.line_height_px, |d, h| d.line_height(face.line(h)));
            }
        }

        let inner = div()
            .w_full()
            .when_some(self.inner_height_px, |d, h| d.h(p.grow(h)))
            .when_some(self.inner_padding_px, |d, pad| d.p(px(pad)))
            .overflow_hidden()
            .child(TextElement { input: cx.entity() });

        root.when(self.disabled, |d| d.opacity(0.6))
            .key_context(key_ctx)
            .when(participating, |d| {
                d.on_action(cx.listener(Self::open_editing))
                    .on_action(cx.listener(|this, _: &super::UndoCorrection, _, cx| this.history(false, cx)))
                    .on_action(cx.listener(|this, _: &super::RedoCorrection, _, cx| this.history(true, cx)))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_click))
            })
            .when(self.has_edit_menu(), |d| crate::spelling::menu_keys(d, cx))
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .font(face.font())
            .text_color(rgb(p.text))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .when(self.emit_submit_cancel, |d| {
                d.on_action(cx.listener(Self::submit))
                    .on_action(cx.listener(Self::cancel))
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .child(inner)
    }
}

#[cfg(test)]
#[gpui::test]
fn the_caret_clears_the_placeholder_and_typing_starts_at_the_caret(cx: &mut gpui::TestAppContext) {
    let (input, cx) = cx.add_window_view(|_, cx| TextInput::new("Search Models", 64, cx));
    cx.update(|window, cx| {
        let mut field = TextElement { input: input.clone() };
        let bounds = Bounds::new(point(px(12.), px(8.)), size(px(220.), px(20.)));
        let mut layout = |window: &mut Window, cx: &mut App| field.prepaint(None, None, bounds, &mut (), window, cx);
        assert_eq!(layout(window, cx).line_origin, bounds.origin);
        window.focus(&input.read(cx).focus_handle.clone(), cx);
        let empty = layout(window, cx);
        let caret = empty.cursor.unwrap().bounds;
        assert!(empty.line_origin.x >= caret.right() + px(2.));
        input.update(cx, |field, cx| field.set_text("Model", cx));
        assert_eq!(layout(window, cx).line_origin, caret.origin);
    });
}

#[cfg(test)]
#[gpui::test]
fn a_placeholder_too_long_for_its_field_ends_in_an_ellipsis(cx: &mut gpui::TestAppContext) {
    let (input, cx) = cx.add_window_view(|_, cx| TextInput::new("Search light favorites", 64, cx));
    cx.update(|window, cx| {
        let mut field = TextElement { input: input.clone() };
        let mut shown = |width: f32, window: &mut Window, cx: &mut App| {
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(width), px(20.)));
            let line = field.prepaint(None, None, bounds, &mut (), window, cx).line.unwrap();
            assert!(line.width() <= px(width));
            line.text.to_string()
        };
        assert_eq!(shown(400., window, cx), "Search light favorites");
        let short = shown(100., window, cx);
        assert!(short.starts_with("Search") && short.ends_with('…'), "{short}");
        input.update(cx, |field, cx| field.set_text("ember", cx));
        assert_eq!(shown(400., window, cx), "ember");
    });
}
