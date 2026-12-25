// SPDX-License-Identifier: MIT AND Apache-2.0

use super::{
    TextInput, TextInputStyle,
    rows::{Rows, hint},
};
use crate::TEXT_LABEL;
use gpui::{
    App, AvailableSpace, Bounds, Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity,
    GlobalElementId, Hsla, IntoElement, LayoutId, MouseButton, PaintQuad, Pixels, Render, Role, SharedString, Style,
    TextRun, TextStyle, UnderlineStyle, Window, div, fill, point, prelude::*, px, relative, rgb, rgba, size,
};

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    line: Option<Rows>,
    line_origin: gpui::Point<Pixels>,
    scroll: gpui::Point<Pixels>,
    cursor: Option<PaintQuad>,
    selection: Vec<PaintQuad>,
}

const CARET: Pixels = px(4.);

impl TextInput {
    fn shaped(&self, width: Option<Pixels>, style: &TextStyle, height: Pixels, window: &Window) -> Rows {
        let size = style.font_size.to_pixels(window.rem_size());
        let is_empty = self.state.is_empty();
        let text: SharedString = if is_empty {
            let placeholder = SharedString::from(self.state.placeholder().to_owned());
            match width {
                Some(width) => hint(placeholder, style.font(), size, width, window),
                None => placeholder,
            }
        } else {
            self.state.display_text().into()
        };
        let color: Hsla = if is_empty {
            rgb(self.palette.muted).into()
        } else {
            style.color
        };
        let run = TextRun {
            len: text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let wrap = width.filter(|_| self.rows.is_some() && !is_empty);
        Rows::shape(text, size, &self.runs(run), wrap, height, window)
    }

    fn runs(&self, run: TextRun) -> Vec<TextRun> {
        if self.state.is_empty() {
            return vec![run];
        }
        let Some(marked) = self.state.marked_display_range() else {
            return match &self.writing {
                Some(writing) => writing.runs(run, self.palette),
                None => vec![run],
            };
        };
        let underline = Some(UnderlineStyle {
            color: Some(run.color),
            thickness: px(1.0),
            wavy: false,
        });
        let after = run.len.saturating_sub(marked.end);
        [
            (marked.start, None),
            (marked.end.saturating_sub(marked.start), underline),
            (after, None),
        ]
        .into_iter()
        .filter(|(len, _)| *len > 0)
        .map(|(len, underline)| TextRun {
            len,
            underline,
            ..run.clone()
        })
        .collect()
    }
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
        let Some(most) = self.input.read(cx).rows else {
            style.size.height = window.line_height().into();
            return (window.request_layout(style, [], cx), ());
        };
        let input = self.input.clone();
        let (text, height) = (window.text_style(), window.line_height());
        let measure = move |known: gpui::Size<Option<Pixels>>,
                            available: gpui::Size<AvailableSpace>,
                            window: &mut Window,
                            cx: &mut App| {
            let width = known.width.or(match available.width {
                AvailableSpace::Definite(width) => Some(width),
                _ => None,
            });
            let inner = width.map(|width| (width - CARET).max(px(1.)));
            let rows = input.read(cx).shaped(inner, &text, height, window).count().min(most);
            size(width.unwrap_or_default(), height * rows as f32)
        };
        (window.request_measured_layout(style, measure), ())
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
        let selected = input.state.selected_display_range();
        let available = (bounds.size.width - CARET).max(px(1.));
        let line = input.shaped(Some(available), &window.text_style(), window.line_height(), window);
        let caret = if is_empty {
            point(px(0.), px(0.))
        } else {
            line.position(input.state.cursor_display_offset())
        };
        let hidden = size(
            if is_empty { px(0.) } else { line.width() - available },
            line.height() * line.count() as f32 - bounds.size.height,
        );
        let follow = |scroll: Pixels, caret: Pixels, shown: Pixels, hidden: Pixels| {
            scroll.max(caret - shown).min(caret).min(hidden).max(px(0.))
        };
        let scroll = point(
            if input.rows.is_some() {
                px(0.)
            } else {
                follow(input.scroll.x, caret.x, available, hidden.width)
            },
            follow(
                input.scroll.y,
                caret.y,
                bounds.size.height - line.height(),
                hidden.height,
            ),
        );
        let origin = bounds.origin - scroll;
        let row = line.height();
        let focused = input.focus_handle.is_focused(window);
        let hides_selection = input.rows.is_some() && !focused;
        let (selection, cursor) = if selected.is_empty() || is_empty || hides_selection {
            let at = if is_empty {
                bounds.origin
            } else {
                bounds.origin + line.shown(input.state.cursor_display_offset(), scroll)
            };
            (
                Vec::new(),
                Some(fill(Bounds::new(at, size(px(2.), row)), rgb(input.palette.focus))),
            )
        } else {
            let covered = line.covered(selected.start, selected.end).map(|(top, left, right)| {
                let area = Bounds::new(origin + point(left, top), size(right - left, row));
                fill(area, rgba(input.palette.selection_bg()))
                    .border_widths(gpui::Edges {
                        bottom: px(1.),
                        ..Default::default()
                    })
                    .border_color(rgb(input.palette.inks.selection))
            });
            (covered.collect(), None)
        };
        PrepaintState {
            line: Some(line),
            line_origin: if is_empty && focused {
                point(bounds.left() + CARET, bounds.top())
            } else {
                origin
            },
            scroll,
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
        for selection in prepaint.selection.drain(..) {
            window.paint_quad(selection);
        }
        let Some(line) = prepaint.line.take() else {
            return;
        };
        line.paint(prepaint.line_origin, window, cx);

        if focus_handle.is_focused(window)
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }

        self.input.update(cx, |input, _cx| {
            input.scroll = prepaint.scroll;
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
        if self.rows.is_some() && !self.has_edit_menu() {
            key_ctx.add("CrowbarTextRows");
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
            .when(self.rows.is_some(), |d| {
                d.on_action(cx.listener(|this, _: &super::Up, _, cx| this.step(false, false, cx)))
                    .on_action(cx.listener(|this, _: &super::Down, _, cx| this.step(true, false, cx)))
                    .on_action(cx.listener(|this, _: &super::SelectUp, _, cx| this.step(false, true, cx)))
                    .on_action(cx.listener(|this, _: &super::SelectDown, _, cx| this.step(true, true, cx)))
            })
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
