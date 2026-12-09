// SPDX-License-Identifier: MIT
use super::turn::field_fill;
use super::*;

const PILL_HEIGHT: f32 = 34.;
const PILL_MARGIN: f32 = 8.;
const POPOVER_WIDTH: f32 = 380.;
const POPOVER_EST_HEIGHT: f32 = 228.;

/// Compact preview of a quoted excerpt: collapses blank runs and trims to `max_chars`.
pub(crate) fn preview_snippet(text: &str, max_chars: usize) -> String {
    let compact: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let count = compact.chars().count();
    if count <= max_chars {
        compact
    } else {
        let head: String = compact.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{}…", head.trim_end())
    }
}

/// Computes `(left, top)` for a floating overlay of `(width, height)` anchored
/// above `anchor`, flipping below if near the top edge and clamping inside `within`.
pub(crate) fn place_above_or_below(
    anchor: Bounds<Pixels>,
    overlay: (f32, f32),
    within: (f32, f32),
    top_floor: f32,
) -> (f32, f32) {
    let ax: f32 = anchor.origin.x.into();
    let aw: f32 = anchor.size.width.into();
    let ay_top: f32 = anchor.top().into();
    let ay_bottom: f32 = anchor.bottom().into();
    let max_left = (within.0 - overlay.0 - PILL_MARGIN).max(PILL_MARGIN);
    let left = (ax + aw / 2. - overlay.0 / 2.).clamp(PILL_MARGIN, max_left);
    let above = ay_top - overlay.1 - 8.;
    let top = if above >= top_floor + PILL_MARGIN {
        above
    } else {
        let below = ay_bottom + 8.;
        let max_top = (within.1 - overlay.1 - PILL_MARGIN).max(top_floor + PILL_MARGIN);
        below.min(max_top)
    };
    (left, top)
}

impl AgentSurface {
    /// Floating pill anchored above an active non-empty thread text selection:
    /// Copy, Copy Markdown (when formatting is present), and Quote (`Ctrl+L`).
    pub(super) fn selection_pill(&self, p: Palette, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let (extracted, anchor, copied) = self.selection_pill_snapshot()?;

        let viewport = window.viewport_size();
        let within: (f32, f32) = (viewport.width.into(), viewport.height.into());
        let est_width = if extracted.has_markdown { 296. } else { 196. };
        let (left, top) = place_above_or_below(anchor, (est_width, PILL_HEIGHT), within, AGENT_HEADER_HEIGHT);
        let has_md = extracted.has_markdown;

        let pill_btn =
            |id: &'static str, icon_name: Option<&'static str>, label: &'static str, badge: Option<&'static str>| {
                div()
                    .id(id)
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(style::RADIUS_S))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .cursor_pointer()
                    .text_size(px(style::SMALL))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(p.text))
                    .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                    .when_some(icon_name, |d, glyph| d.child(icon(glyph, p.muted, 13.)))
                    .child(label)
                    .when_some(badge, |d, key| {
                        d.child(
                            div()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(rgb(style::block_fill(p)))
                                .border_1()
                                .border_color(rgb(style::hairline(p)))
                                .font_family("IBM Plex Mono")
                                .text_size(px(style::META))
                                .text_color(rgb(p.muted))
                                .child(key),
                        )
                    })
            };

        let mut pill = div()
            .id("selection-pill")
            .absolute()
            .left(px(left))
            .top(px(top))
            .h(px(PILL_HEIGHT))
            .px(px(4.))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .shadow_md()
            .flex()
            .items_center()
            .gap(px(2.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                pill_btn(
                    "selection-copy",
                    Some(if copied { "check" } else { "copy" }),
                    if copied { "Copied" } else { "Copy" },
                    None,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.copy_text_selection(false, cx);
                })),
            );

        if has_md {
            pill = pill.child(
                pill_btn("selection-copy-md", None, "Copy Markdown", None).on_click(cx.listener(|this, _, _, cx| {
                    this.copy_text_selection(true, cx);
                })),
            );
        }

        pill = pill
            .child(div().w(px(1.)).h(px(16.)).mx(px(2.)).bg(rgb(style::hairline(p))))
            .child(
                pill_btn("selection-quote", None, "Quote", Some("Ctrl+L")).on_click(cx.listener(|this, _, w, cx| {
                    this.close_thread_menu(cx);
                    this.open_quote_popover_from_selection(w, cx);
                })),
            );

        Some(div().absolute().inset_0().child(pill))
    }

    /// Floating popover for adding or editing a comment on a quoted excerpt.
    pub(super) fn quote_popover_layer(
        &self,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let popover = self.quote_popover_snapshot()?;
        let viewport = window.viewport_size();
        let within: (f32, f32) = (viewport.width.into(), viewport.height.into());
        let width = POPOVER_WIDTH.min((within.0 - 2. * PILL_MARGIN).max(240.));
        let (left, top) = if let Some(anchor) = popover.anchor {
            place_above_or_below(anchor, (width, POPOVER_EST_HEIGHT), within, AGENT_HEADER_HEIGHT)
        } else {
            let left = ((within.0 - width) / 2.).max(PILL_MARGIN);
            let top = (within.1 - POPOVER_EST_HEIGHT - 120.).max(AGENT_HEADER_HEIGHT + PILL_MARGIN);
            (left, top)
        };
        let editing = popover.editing_id.is_some();
        let preview = preview_snippet(&popover.preview, 220);
        let lang = popover.code_language.clone();

        let card = div()
            .id("quote-popover")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .p(px(12.))
            .rounded(px(style::RADIUS_L))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(10.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(style::UI))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(p.text))
                                    .child(if editing { "Edit quote" } else { "Quote" }),
                            )
                            .when_some(lang, |d, l| {
                                d.child(
                                    div()
                                        .px(px(5.))
                                        .py(px(1.))
                                        .rounded(px(4.))
                                        .bg(rgb(style::block_fill(p)))
                                        .font_family("IBM Plex Mono")
                                        .text_size(px(style::META))
                                        .text_color(rgb(p.muted))
                                        .child(l),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("quote-popover-close")
                            .size(px(24.))
                            .rounded(px(style::RADIUS_S))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                            .child(icon("close", p.muted, 13.))
                            .on_click(cx.listener(|this, _, w, cx| {
                                this.cancel_quote_popover(w, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .pl(px(10.))
                    .pr(px(8.))
                    .py(px(6.))
                    .border_l_2()
                    .border_color(rgb(style::accent_ink(p)))
                    .rounded_r(px(style::RADIUS_S))
                    .bg(rgb(style::block_fill(p)))
                    .text_size(px(style::SMALL))
                    .line_height(px(18.))
                    .text_color(rgb(p.muted))
                    .child(preview),
            )
            .child(
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(7.))
                    .min_h(px(40.))
                    .rounded(px(style::RADIUS_M))
                    .bg(rgb(field_fill(p)))
                    .border_1()
                    .border_color(rgb(p.focus))
                    .child(self.quote_comment_entity()),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(style::META))
                            .text_color(rgb(p.muted))
                            .child("Enter to add  ·  Shift+Enter for newline"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .id("quote-popover-cancel")
                                    .h(px(28.))
                                    .px(px(10.))
                                    .rounded(px(style::RADIUS_S))
                                    .border_1()
                                    .border_color(rgb(p.line))
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .text_size(px(style::SMALL))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(p.text))
                                    .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                                    .child("Cancel")
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.cancel_quote_popover(w, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id("quote-popover-confirm")
                                    .h(px(28.))
                                    .px(px(12.))
                                    .rounded(px(style::RADIUS_S))
                                    .bg(rgb(p.accent))
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .text_size(px(style::SMALL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(p.on_accent))
                                    .hover(|s| s.opacity(0.9))
                                    .child(if editing { "Save" } else { "Add" })
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.confirm_quote_popover(w, cx);
                                    })),
                            ),
                    ),
            );

        Some(
            div()
                .id("quote-popover-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, w, cx| {
                        this.cancel_quote_popover(w, cx);
                    }),
                )
                .child(card),
        )
    }

    /// Compact vertical tray of staged quote+comment cards rendered inside the
    /// top of the composer box, above the text input.
    pub(super) fn staged_quotes_strip(
        &self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if controller.staged_quotes.is_empty() {
            return None;
        }
        let ink = style::accent_ink(p);
        let count = controller.staged_quotes.len();
        let count_label = if count == 1 {
            "1 quote".to_string()
        } else {
            format!("{count} quotes")
        };
        let row_bg = style::mix(field_fill(p), p.canvas, if p.is_dark() { 0.42 } else { 0.36 });

        let mut stack = div()
            .id("staged-quotes-stack")
            .w_full()
            .max_h(px(148.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(4.));

        for quote in &controller.staged_quotes {
            let q_edit = quote.clone();
            let q_id = quote.id;
            let snippet = preview_snippet(&quote.preview, 110);
            let comment = quote.comment.trim().to_string();
            let lang = quote.code_language.clone();

            let card = div()
                .w_full()
                .rounded(px(style::RADIUS_S))
                .bg(rgb(row_bg))
                .border_1()
                .border_color(rgb(style::hairline(p)))
                .flex()
                .items_stretch()
                .overflow_hidden()
                .child(div().flex_none().w(px(3.)).bg(rgb(ink)))
                .child(
                    div()
                        .id(SharedString::from(format!("staged-quote-{q_id}")))
                        .flex_1()
                        .min_w_0()
                        .px(px(9.))
                        .py(px(5.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                        .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Edit comment", p)).into())
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.close_thread_menu(cx);
                            this.open_quote_popover_for_edit(&q_edit, w, cx);
                        }))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .when_some(lang, |row, l| {
                                    row.child(
                                        div()
                                            .flex_none()
                                            .font_family("IBM Plex Mono")
                                            .text_size(px(style::META))
                                            .text_color(rgb(ink))
                                            .child(l),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_ellipsis()
                                        .text_size(px(style::SMALL))
                                        .text_color(rgb(p.muted))
                                        .child(snippet),
                                ),
                        )
                        .when(!comment.is_empty(), |col| {
                            col.child(
                                div()
                                    .w_full()
                                    .text_ellipsis()
                                    .text_size(px(style::SMALL))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(p.text))
                                    .child(comment),
                            )
                        }),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("staged-quote-remove-{q_id}")))
                        .flex_none()
                        .w(px(26.))
                        .border_l_1()
                        .border_color(rgb(style::hairline(p)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                        .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Remove quote", p)).into())
                        .child(icon("close", p.muted, 12.))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            cx.stop_propagation();
                            this.dispatch_intent(AgentIntent::RemoveQuote(q_id), w, cx);
                        })),
                );

            stack = stack.child(card);
        }

        Some(
            div()
                .w_full()
                .px(px(10.))
                .pt(px(8.))
                .pb(px(8.))
                .border_b_1()
                .border_color(rgb(style::hairline(p)))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .w_full()
                        .px(px(2.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(style::META))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(p.muted))
                                .child(count_label),
                        )
                        .child(
                            div()
                                .id("staged-quotes-clear")
                                .px(px(4.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .text_size(px(style::META))
                                .text_color(rgb(p.muted))
                                .hover(move |s| s.text_color(rgb(p.text)).bg(rgb(style::hover_fill(p))))
                                .child("Clear")
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.dispatch_intent(AgentIntent::ClearQuotes, w, cx);
                                })),
                        ),
                )
                .child(stack),
        )
    }
}
