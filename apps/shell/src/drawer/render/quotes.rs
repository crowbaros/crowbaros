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

/// Whether `anchor` vertically intersects `area` (used to hide floating pills scrolled out of view).
pub(crate) fn anchor_visible_in_area(anchor: Bounds<Pixels>, area: Bounds<Pixels>) -> bool {
    anchor.bottom() > area.top() && anchor.top() < area.bottom()
}

/// Computes `(left, top)` for a floating overlay of `(width, height)` anchored
/// above `anchor`, flipping below if near the top edge and clamping inside `area`.
pub(crate) fn place_in_rect(anchor: Bounds<Pixels>, overlay: (f32, f32), area: Bounds<Pixels>) -> (f32, f32) {
    let ax: f32 = anchor.origin.x.into();
    let aw: f32 = anchor.size.width.into();
    let ay_top: f32 = anchor.top().into();
    let ay_bottom: f32 = anchor.bottom().into();
    let min_left: f32 = f32::from(area.left()) + PILL_MARGIN;
    let max_left: f32 = (f32::from(area.right()) - overlay.0 - PILL_MARGIN).max(min_left);
    let left = (ax + aw / 2. - overlay.0 / 2.).clamp(min_left, max_left);
    let min_top: f32 = f32::from(area.top()) + PILL_MARGIN;
    let max_top: f32 = (f32::from(area.bottom()) - overlay.1 - PILL_MARGIN).max(min_top);
    let above = ay_top - overlay.1 - 8.;
    let top = if above >= min_top {
        above.min(max_top)
    } else {
        (ay_bottom + 8.).clamp(min_top, max_top)
    };
    (left, top)
}

/// The most staged quotes the tray shows before it folds the earlier ones away.
pub(crate) const TRAY_ROWS: usize = 4;
const ROW_HEIGHT: f32 = 48.;
const TILE: f32 = 40.;
const TILE_GAP: f32 = 2.;

/// The staged quotes the tray shows, by their place: all of them when there
/// are few or the person unfolded it, and otherwise the newest, reaching back
/// to the one being edited.
pub(crate) fn tray_window(count: usize, unfolded: bool, editing: Option<usize>) -> std::ops::Range<usize> {
    if unfolded || count <= TRAY_ROWS {
        return 0..count;
    }
    let newest = count - TRAY_ROWS;
    editing.map_or(newest, |place| place.min(newest))..count
}

/// Whether the comment being changed still belongs to a staged quote.
pub(crate) fn edit_stands(editing: Option<u64>, staged: &[u64]) -> bool {
    editing.is_none_or(|id| staged.contains(&id))
}

/// What a staged quote's row says it quotes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum QuoteLine {
    /// The quoted words, in quotation marks.
    Excerpt(String),
    Code(String),
    /// Where a quote of pictures alone came from.
    Source(String),
}

/// The two lines of a staged quote's row: what it quotes, and the person's
/// comment on it, if they made one.
pub(crate) fn quote_lines(quote: &agent::StagedQuote) -> (QuoteLine, Option<String>) {
    let words = preview_snippet(&quote.preview, 160);
    let quoted = if words.is_empty() {
        QuoteLine::Source(quote.source.clone().unwrap_or_default().card_label())
    } else if quote.is_code {
        QuoteLine::Code(words)
    } else {
        QuoteLine::Excerpt(format!("\u{201c}{words}\u{201d}"))
    };
    let comment = preview_snippet(&quote.comment, 240);
    (quoted, (!comment.is_empty()).then_some(comment))
}

/// Where a quote's first pictures sit in its square tile, as `(left, top,
/// width, height)`.
pub(crate) fn tile_cells(pictures: usize) -> Vec<(f32, f32, f32, f32)> {
    let half = (TILE - TILE_GAP) / 2.;
    let far = half + TILE_GAP;
    match pictures {
        0 => Vec::new(),
        1 => vec![(0., 0., TILE, TILE)],
        2 => vec![(0., 0., half, TILE), (far, 0., half, TILE)],
        3 => vec![(0., 0., half, TILE), (far, 0., half, half), (far, far, half, half)],
        _ => vec![
            (0., 0., half, half),
            (far, 0., half, half),
            (0., far, half, half),
            (far, far, half, half),
        ],
    }
}

/// Whether a picture in an open quote can be removed by itself: not when it
/// is all the quote holds, where removing the quote says the same.
pub(crate) fn picture_removable(quote: &agent::StagedQuote) -> bool {
    quote.images.len() > 1 || !quote.preview.trim().is_empty()
}

/// The size a picture shows at in an open quote: its own shape at `height`,
/// kept between a sliver and a banner.
pub(crate) fn picture_size(width: u32, height: u32, shown_height: f32) -> (f32, f32) {
    let shape = if height == 0 { 1. } else { width as f32 / height as f32 };
    (
        (shown_height * shape).clamp(shown_height * 0.6, shown_height * 2.4),
        shown_height,
    )
}

/// A hairline drawn over a picture's edge, so a picture the colour of the
/// tray still has one.
fn picture_edge(p: Palette, radius: f32) -> Div {
    div()
        .absolute()
        .inset_0()
        .rounded(px(radius))
        .border_1()
        .border_color(if p.is_dark() {
            rgba(0xffff_ff1a)
        } else {
            rgba(0x0000_0014)
        })
}

fn tray_fill(p: Palette, strength: f32) -> u32 {
    style::mix(field_fill(p), p.text, strength)
}

impl AgentSurface {
    /// Floating pill anchored above an active non-empty thread text selection:
    /// Copy, Copy Markdown (when formatting is present), and Quote (`Super+Q`).
    pub(super) fn selection_pill(&self, p: Palette, window: &Window, cx: &mut Context<Self>) -> Option<Deferred> {
        let super::super::selection::SelectionPillSnapshot {
            extracted,
            anchor,
            thread_area,
            copied,
        } = self.selection_pill_snapshot()?;
        if let Some(area) = thread_area
            && !anchor_visible_in_area(anchor, area)
        {
            return None;
        }

        let viewport = window.viewport_size();
        let within: (f32, f32) = (viewport.width.into(), viewport.height.into());
        let area = thread_area.unwrap_or_else(|| {
            Bounds::from_corners(
                point(px(0.), px(AGENT_HEADER_HEIGHT)),
                point(px(within.0), px(within.1)),
            )
        });
        let est_width = if extracted.has_markdown { 296. } else { 196. };
        let (left, top) = place_in_rect(anchor, (est_width, PILL_HEIGHT), area);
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
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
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
                pill_btn("selection-quote", None, "Quote", Some("Super+Q")).on_click(cx.listener(|this, _, w, cx| {
                    this.close_thread_menu(cx);
                    this.open_quote_popover_from_selection(w, cx);
                })),
            );

        Some(deferred(pill).with_priority(1))
    }

    /// Floating popover for adding or editing a comment on a quoted excerpt.
    pub(super) fn quote_popover_layer(&self, p: Palette, window: &Window, cx: &mut Context<Self>) -> Option<Deferred> {
        let popover = self
            .quote_popover_snapshot()
            .filter(|popover| popover.editing_id.is_none())?;
        let viewport = window.viewport_size();
        let within: (f32, f32) = (viewport.width.into(), viewport.height.into());
        let area = self.selection_thread_area().unwrap_or_else(|| {
            Bounds::from_corners(
                point(px(0.), px(AGENT_HEADER_HEIGHT)),
                point(px(within.0), px(within.1)),
            )
        });
        let area_width: f32 = area.size.width.into();
        let width = POPOVER_WIDTH.min((area_width - 2. * PILL_MARGIN).max(240.));
        let (left, top) = if let Some(anchor) = popover.anchor {
            place_in_rect(anchor, (width, POPOVER_EST_HEIGHT), area)
        } else {
            let area_left: f32 = area.left().into();
            let left = (area_left + (area_width - width) / 2.).max(area_left + PILL_MARGIN);
            let top = (within.1 - POPOVER_EST_HEIGHT - 120.).max(AGENT_HEADER_HEIGHT + PILL_MARGIN);
            (left, top)
        };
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
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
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
                                    .child("Quote"),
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
                                    .child("Add")
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.confirm_quote_popover(w, cx);
                                    })),
                            ),
                    ),
            );

        Some(
            deferred(
                div()
                    .id("quote-popover-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| {
                            cx.stop_propagation();
                            this.cancel_quote_popover(w, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, w, cx| {
                            cx.stop_propagation();
                            this.cancel_quote_popover(w, cx);
                        }),
                    )
                    .child(card),
            )
            .with_priority(2),
        )
    }

    /// The staged quotes, at the top of the message box: one row each, the
    /// newest few when there are many, and the one being edited opened where
    /// it sits.
    pub(super) fn staged_quotes_strip(
        &self,
        controller: &AgentRenderSnapshot,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let staged = &controller.staged_quotes;
        if staged.is_empty() {
            return None;
        }
        let count = staged.len();
        let editing = self.quote_editing_id();
        let editing_place = editing.and_then(|id| staged.iter().position(|quote| quote.id == id));
        let shown = tray_window(count, self.quotes.tray_unfolded, editing_place);
        let earlier = shown.start;
        let folds = count > TRAY_ROWS && editing_place.is_none_or(|place| place >= count - TRAY_ROWS);
        let tallest: f32 = f32::from(window.viewport_size().height) * 0.45;

        let mut stack = div()
            .id("staged-quotes-stack")
            .w_full()
            .max_h(px(tallest))
            .overflow_y_scroll()
            .track_scroll(&self.quotes.tray_scroll)
            .flex()
            .flex_col()
            .gap(px(2.));
        if folds {
            stack = stack.child(
                div()
                    .id("staged-quotes-fold")
                    .flex_none()
                    .w_full()
                    .h(px(28.))
                    .px(px(4.))
                    .rounded(px(style::RADIUS_M))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .cursor_pointer()
                    .text_size(px(style::SMALL))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(p.muted))
                    .hover(move |s| s.text_color(rgb(p.text)).bg(rgb(tray_fill(p, 0.05))))
                    .child(div().flex_none().w(px(TILE)).flex().justify_center().child(icon(
                        if earlier > 0 { "chevron-right" } else { "chevron-down" },
                        p.muted,
                        12.,
                    )))
                    .child(if earlier > 0 {
                        format!("{earlier} earlier {}", if earlier == 1 { "quote" } else { "quotes" })
                    } else {
                        format!("Show the newest {TRAY_ROWS}")
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_quote_tray(cx);
                    })),
            );
        }
        for (place, quote) in staged[shown].iter().enumerate() {
            stack = stack.child(if editing == Some(quote.id) {
                self.open_quote_card(quote, p, cx).into_any_element()
            } else {
                self.staged_quote_row(quote, place + usize::from(folds), p, cx)
                    .into_any_element()
            });
        }

        let header = (count > 1).then(|| {
            div()
                .w_full()
                .h(px(20.))
                .pl(px(4.))
                .pr(px(2.))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(style::META))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.muted))
                        .child(format!("{count} quotes")),
                )
                .child(
                    div()
                        .id("staged-quotes-clear")
                        .h(px(20.))
                        .px(px(6.))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(px(style::META))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(p.muted))
                        .hover(move |s| s.text_color(rgb(p.danger)).bg(rgb(tray_fill(p, 0.07))))
                        .child("Clear all")
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.dispatch_intent(AgentIntent::ClearQuotes, w, cx);
                        })),
                )
        });

        Some(
            div()
                .w_full()
                .px(px(8.))
                .pt(px(8.))
                .pb(px(6.))
                .border_b_1()
                .border_color(rgb(style::hairline(p)))
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(header)
                .child(stack),
        )
    }

    /// The square at the head of a staged quote's row: its pictures, or a
    /// mark for quoted words or code.
    fn staged_quote_tile(&self, quote: &agent::StagedQuote, p: Palette, cx: &mut Context<Self>) -> Div {
        let tile = div().flex_none().relative().size(px(TILE)).rounded(px(4.));
        if quote.images.is_empty() {
            let mark = match (&quote.code_language, quote.is_code) {
                (Some(language), _) => div()
                    .font_family("IBM Plex Mono")
                    .text_size(px(style::META))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(p.muted))
                    .child(preview_snippet(language, 5))
                    .into_any_element(),
                (None, true) => icon("terminal", p.muted, 18.).into_any_element(),
                (None, false) => icon("quote", p.muted, 18.).into_any_element(),
            };
            return tile
                .bg(rgb(tray_fill(p, 0.09)))
                .flex()
                .items_center()
                .justify_center()
                .child(mark);
        }
        let pictures = quote.images.len();
        let mut tile = tile;
        for ((left, top, width, height), image) in tile_cells(pictures).into_iter().zip(&quote.images) {
            let render = self.cached_thumbnail(&format!("staged-{}", image.id), &image.data_base64, cx);
            let radius = if pictures == 1 { 4. } else { 3. };
            tile = tile.child(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(width))
                    .h(px(height))
                    .rounded(px(radius))
                    .bg(rgb(p.canvas))
                    .when_some(render, |cell, r| {
                        cell.child(img(r).size_full().rounded(px(radius)).object_fit(ObjectFit::Cover))
                    })
                    .child(picture_edge(p, radius)),
            );
        }
        tile.when(pictures > 1, |tile| {
            tile.child(
                div()
                    .absolute()
                    .right(px(-4.))
                    .bottom(px(-4.))
                    .min_w(px(16.))
                    .h(px(16.))
                    .px(px(4.))
                    .rounded_full()
                    .bg(rgb(p.text))
                    .border_1()
                    .border_color(rgb(field_fill(p)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(field_fill(p)))
                    .child(pictures.to_string()),
            )
        })
    }

    fn staged_quote_row(
        &self,
        quote: &agent::StagedQuote,
        place: usize,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let q_id = quote.id;
        let q_edit = quote.clone();
        let (quoted, comment) = quote_lines(quote);
        let (words, mono) = match quoted {
            QuoteLine::Excerpt(words) | QuoteLine::Source(words) => (words, false),
            QuoteLine::Code(words) => (words, true),
        };
        div()
            .id(SharedString::from(format!("staged-quote-{q_id}")))
            .flex_none()
            .w_full()
            .min_h(px(ROW_HEIGHT))
            .p(px(4.))
            .rounded(px(style::RADIUS_M))
            .flex()
            .items_center()
            .gap(px(10.))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(tray_fill(p, 0.05))))
            .on_click(cx.listener(move |this, _, w, cx| {
                this.close_thread_menu(cx);
                this.edit_staged_quote(&q_edit, w, cx);
                this.quotes.tray_scroll.scroll_to_item(place);
            }))
            .child(self.staged_quote_tile(quote, p, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w_full()
                            .text_ellipsis()
                            .when(mono, |d| d.font_family("IBM Plex Mono"))
                            .text_size(px(if mono { style::META } else { style::SMALL }))
                            .line_height(px(16.))
                            .text_color(rgb(p.muted))
                            .child(words),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_size(px(style::UI))
                            .line_height(px(18.))
                            .line_clamp(2)
                            .text_ellipsis()
                            .when(comment.is_some(), |d| {
                                d.font_weight(FontWeight::MEDIUM).text_color(rgb(p.text))
                            })
                            .when(comment.is_none(), |d| d.text_color(rgb(p.muted)))
                            .child(comment.unwrap_or_else(|| "Add a comment".to_string())),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("staged-quote-remove-{q_id}")))
                    .flex_none()
                    .size(px(24.))
                    .mr(px(-2.))
                    .rounded(px(style::RADIUS_S))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(tray_fill(p, 0.12))))
                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Remove quote", p)).into())
                    .child(icon("close", p.muted, 12.))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.dispatch_intent(AgentIntent::RemoveQuote(q_id), w, cx);
                    })),
            )
    }

    /// A staged quote opened where it sits: where it came from, what it
    /// quotes in full, and its comment to change.
    fn open_quote_card(&self, quote: &agent::StagedQuote, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let q_id = quote.id;
        let from = quote
            .source
            .as_ref()
            .map_or_else(|| "This thread".to_string(), agent::QuoteSource::card_label);
        let words = preview_snippet(&quote.preview, 420);
        let shown_height = if quote.images.len() == 1 { 96. } else { 72. };
        let removable = picture_removable(quote);

        let mut pictures = div().w_full().flex().flex_wrap().gap(px(6.));
        for (place, image) in quote.images.iter().enumerate() {
            let img_id = image.id;
            let all = quote.images.clone();
            let (width, height) = picture_size(image.width, image.height, shown_height);
            let render = self.cached_thumbnail(&format!("staged-{img_id}"), &image.data_base64, cx);
            pictures = pictures.child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(width))
                    .max_w_full()
                    .h(px(height))
                    .rounded(px(style::RADIUS_S))
                    .bg(rgb(p.canvas))
                    .child(
                        div()
                            .id(SharedString::from(format!("staged-img-{q_id}-{img_id}")))
                            .size_full()
                            .cursor_pointer()
                            .tooltip(move |_, cx| cx.new(|_| style::Tip::new("View full size", p)).into())
                            .on_click(cx.listener(move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.open_lightbox_staged_list(&all, place, w, cx);
                            }))
                            .when_some(render, |el, r| {
                                el.child(
                                    img(r)
                                        .size_full()
                                        .rounded(px(style::RADIUS_S))
                                        .object_fit(ObjectFit::Cover),
                                )
                            }),
                    )
                    .child(picture_edge(p, style::RADIUS_S))
                    .when(removable, |picture| {
                        picture.child(
                            div()
                                .id(SharedString::from(format!("staged-img-rm-{q_id}-{img_id}")))
                                .absolute()
                                .top(px(4.))
                                .right(px(4.))
                                .size(px(20.))
                                .rounded_full()
                                .bg(rgba(0x0000_00b3))
                                .border_1()
                                .border_color(rgba(0xffff_ff3d))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0x0000_00e6)))
                                .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Remove image", p)).into())
                                .child(icon("close", 0x00ff_ffff, 10.))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    cx.stop_propagation();
                                    this.dispatch_intent(
                                        AgentIntent::RemoveQuoteImage {
                                            quote_id: q_id,
                                            image_id: img_id,
                                        },
                                        w,
                                        cx,
                                    );
                                })),
                        )
                    }),
            );
        }

        div()
            .id(SharedString::from(format!("staged-quote-open-{q_id}")))
            .flex_none()
            .mx(px(4.))
            .p(px(8.))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(tray_fill(p, 0.06)))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .w_full()
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .min_w_0()
                                    .text_ellipsis()
                                    .text_size(px(style::SMALL))
                                    .text_color(rgb(p.muted))
                                    .child(from),
                            )
                            .when_some(quote.code_language.clone(), |row, language| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .px(px(5.))
                                        .rounded(px(4.))
                                        .bg(rgb(tray_fill(p, 0.12)))
                                        .font_family("IBM Plex Mono")
                                        .text_size(px(style::META))
                                        .text_color(rgb(p.muted))
                                        .child(language),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("staged-quote-open-remove")
                            .flex_none()
                            .h(px(20.))
                            .px(px(6.))
                            .mr(px(-6.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(style::META))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(p.muted))
                            .hover(move |s| s.text_color(rgb(p.danger)).bg(rgb(tray_fill(p, 0.12))))
                            .child("Remove")
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.cancel_quote_popover(w, cx);
                                this.dispatch_intent(AgentIntent::RemoveQuote(q_id), w, cx);
                            })),
                    ),
            )
            .when(!quote.images.is_empty(), |card| card.child(pictures))
            .when(!words.is_empty(), |card| {
                card.child(
                    div()
                        .w_full()
                        .pl(px(10.))
                        .border_l_2()
                        .border_color(rgb(p.line))
                        .when(quote.is_code, |d| d.font_family("IBM Plex Mono"))
                        .text_size(px(style::SMALL))
                        .line_height(px(18.))
                        .text_color(rgb(p.text))
                        .line_clamp(4)
                        .text_ellipsis()
                        .child(words),
                )
            })
            .child(
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(7.))
                    .min_h(px(36.))
                    .rounded(px(style::RADIUS_S))
                    .bg(rgb(field_fill(p)))
                    .border_1()
                    .border_color(rgb(p.focus))
                    .child(self.quote_comment_entity()),
            )
            .child(
                div()
                    .w_full()
                    .text_size(px(style::META))
                    .text_color(rgb(p.muted))
                    .child("Enter to save  ·  Esc to cancel"),
            )
    }

    /// Full-size in-shell image lightbox when clicking a thumbnail in the tray or thread.
    pub(super) fn lightbox_layer(&self, p: Palette, cx: &mut Context<Self>) -> Option<Deferred> {
        let lb = self.lightbox_snapshot()?;
        let total = lb.items.len();
        let has_prev = lb.index > 0;
        let has_next = lb.index + 1 < total;
        let mut header = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_ellipsis()
                    .text_size(px(style::SMALL))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.text))
                    .child(lb.title.unwrap_or_else(|| "Image".to_string())),
            );
        if total > 1 {
            header = header.child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .id("lightbox-prev")
                            .size(px(22.))
                            .rounded(px(style::RADIUS_S))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(has_prev, |b| {
                                b.cursor_pointer()
                                    .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                                    .on_click(cx.listener(|this, _, w, cx| this.step_lightbox(-1, w, cx)))
                            })
                            .when(!has_prev, |b| b.opacity(0.35))
                            .child(icon("chevron-left", p.muted, 13.)),
                    )
                    .child(
                        div()
                            .font_family("IBM Plex Mono")
                            .text_size(px(style::META))
                            .text_color(rgb(p.muted))
                            .px(px(4.))
                            .child(format!("{} / {total}", lb.index + 1)),
                    )
                    .child(
                        div()
                            .id("lightbox-next")
                            .size(px(22.))
                            .rounded(px(style::RADIUS_S))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(has_next, |b| {
                                b.cursor_pointer()
                                    .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                                    .on_click(cx.listener(|this, _, w, cx| this.step_lightbox(1, w, cx)))
                            })
                            .when(!has_next, |b| b.opacity(0.35))
                            .child(icon("chevron-right", p.muted, 13.)),
                    ),
            );
        }
        header = header.child(
            div()
                .id("lightbox-close")
                .size(px(22.))
                .rounded(px(style::RADIUS_S))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(style::hover_fill(p))))
                .child(icon("close", p.muted, 13.))
                .on_click(cx.listener(|this, _, w, cx| this.close_lightbox(w, cx))),
        );
        let card = div()
            .max_w(px(880.))
            .max_h(px(640.))
            .p(px(12.))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(8.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h(px(120.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .rounded(px(style::RADIUS_S))
                    .bg(rgb(p.canvas))
                    .when_some(lb.image, |el, render| {
                        el.child(
                            img(render)
                                .max_w(px(840.))
                                .max_h(px(560.))
                                .object_fit(ObjectFit::Contain),
                        )
                    })
                    .when_some(lb.error, |el, err| {
                        el.child(
                            div()
                                .p(px(12.))
                                .text_size(px(style::SMALL))
                                .text_color(rgb(p.muted))
                                .child(err),
                        )
                    }),
            )
            .when(lb.loading, |el| {
                el.child(
                    div()
                        .text_size(px(style::META))
                        .text_color(rgb(p.muted))
                        .child("Loading full resolution…"),
                )
            });

        let layer = div()
            .id("image-lightbox-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x0000_00b8))
            .flex()
            .items_center()
            .justify_center()
            .p(px(20.))
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    cx.stop_propagation();
                    this.close_lightbox(w, cx);
                }),
            )
            .child(card);

        Some(deferred(layer).with_priority(3))
    }
}
