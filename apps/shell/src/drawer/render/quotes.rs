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

/// One line of a staged quote's row, and whose words it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum QuoteLine {
    /// What the person said about the quote.
    Comment(String),
    /// The quoted words, in quotation marks.
    Excerpt(String),
    Code(String),
    /// Where the quote came from.
    Source(String),
}

/// The two lines of a staged quote's row: the person's comment over what it
/// is about, or the quote itself over where it came from.
pub(crate) fn quote_lines(quote: &agent::StagedQuote) -> (QuoteLine, Option<QuoteLine>) {
    let words = preview_snippet(&quote.preview, 160);
    let quoted = (!words.is_empty()).then(|| {
        if quote.is_code {
            QuoteLine::Code(words)
        } else {
            QuoteLine::Excerpt(format!("\u{201c}{words}\u{201d}"))
        }
    });
    let source = quote
        .source
        .as_ref()
        .map(|source| QuoteLine::Source(source.card_label()));
    let comment = preview_snippet(&quote.comment, 160);
    if !comment.is_empty() {
        return (QuoteLine::Comment(comment), quoted.or(source));
    }
    match quoted {
        Some(quoted) => (quoted, source),
        None => (
            source.unwrap_or_else(|| QuoteLine::Source(agent::QuoteSource::default().card_label())),
            None,
        ),
    }
}

/// Where a quote's pictures sit in its square tile, as `(left, top, width,
/// height)`, and how many more there are than the tile shows.
pub(crate) fn tile_cells(pictures: usize) -> (Vec<(f32, f32, f32, f32)>, usize) {
    let half = (TILE - TILE_GAP) / 2.;
    let far = half + TILE_GAP;
    let cells = match pictures {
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
    };
    let shown = cells.len();
    (cells, pictures.saturating_sub(shown))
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
        let tallest: f32 = f32::from(window.viewport_size().height) * 0.55;

        let mut stack = div()
            .id("staged-quotes-stack")
            .w_full()
            .max_h(px(tallest))
            .overflow_y_scroll()
            .track_scroll(&self.quotes.tray_scroll)
            .flex()
            .flex_col()
            .gap(px(2.));
        for (place, quote) in staged[shown.clone()].iter().enumerate() {
            stack = stack.child(if editing == Some(quote.id) {
                self.open_quote_card(quote, p, cx).into_any_element()
            } else {
                self.staged_quote_row(quote, place, p, cx).into_any_element()
            });
        }

        let text_button = move |id: &'static str, label: String| {
            div()
                .id(id)
                .h(px(20.))
                .px(px(6.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(style::META))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(p.muted))
                .hover(move |s| s.text_color(rgb(p.text)).bg(rgb(tray_fill(p, 0.07))))
                .child(label)
        };
        let header = (count > 1).then(|| {
            div()
                .w_full()
                .h(px(20.))
                .pl(px(4.))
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
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .when(earlier > 0, |row| {
                            row.child(
                                text_button("staged-quotes-unfold", format!("Show {earlier} earlier")).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.toggle_quote_tray(cx);
                                    }),
                                ),
                            )
                        })
                        .when(earlier == 0 && count > TRAY_ROWS, |row| {
                            row.child(text_button("staged-quotes-fold", "Show fewer".to_string()).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.toggle_quote_tray(cx);
                                }),
                            ))
                        })
                        .child(
                            text_button("staged-quotes-clear", "Clear".to_string()).on_click(cx.listener(
                                |this, _, w, cx| {
                                    this.dispatch_intent(AgentIntent::ClearQuotes, w, cx);
                                },
                            )),
                        ),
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
        let tile = div()
            .flex_none()
            .relative()
            .size(px(TILE))
            .rounded(px(4.))
            .overflow_hidden();
        if quote.images.is_empty() {
            let mark = match (&quote.code_language, quote.is_code) {
                (Some(language), _) => div()
                    .font_family("IBM Plex Mono")
                    .text_size(px(style::META))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(p.muted))
                    .child(preview_snippet(language, 5))
                    .into_any_element(),
                (None, true) => icon("terminal", p.muted, 16.).into_any_element(),
                (None, false) => icon("quote", p.muted, 16.).into_any_element(),
            };
            return tile
                .bg(rgb(tray_fill(p, 0.09)))
                .flex()
                .items_center()
                .justify_center()
                .child(mark);
        }
        let (cells, more) = tile_cells(quote.images.len());
        let last = cells.len().saturating_sub(1);
        let mut tile = tile;
        for (ix, ((left, top, width, height), image)) in cells.into_iter().zip(&quote.images).enumerate() {
            let render = self.cached_thumbnail(&format!("staged-{}", image.id), &image.data_base64, cx);
            tile = tile.child(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(width))
                    .h(px(height))
                    .bg(rgb(p.canvas))
                    .when_some(render, |cell, r| {
                        cell.child(img(r).size_full().object_fit(ObjectFit::Cover))
                    })
                    .when(more > 0 && ix == last, |cell| {
                        cell.child(
                            div()
                                .absolute()
                                .inset_0()
                                .bg(rgba(0x0000_00b3))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(9.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0x00ff_ffff))
                                .child(format!("+{}", more + 1)),
                        )
                    }),
            );
        }
        tile.child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(style::hairline(p))),
        )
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
        let (title, subtitle) = quote_lines(quote);
        let line = |line: QuoteLine, leads: bool| {
            let (words, mono, weight) = match line {
                QuoteLine::Comment(words) | QuoteLine::Source(words) => (words, false, FontWeight::MEDIUM),
                QuoteLine::Excerpt(words) => (words, false, FontWeight::NORMAL),
                QuoteLine::Code(words) => (words, true, FontWeight::NORMAL),
            };
            div()
                .w_full()
                .text_ellipsis()
                .when(mono, |d| d.font_family("IBM Plex Mono"))
                .when(leads, |d| {
                    d.text_size(px(if mono { style::SMALL } else { style::UI }))
                        .line_height(px(18.))
                        .font_weight(weight)
                        .text_color(rgb(p.text))
                })
                .when(!leads, |d| {
                    d.text_size(px(if mono { style::META } else { style::SMALL }))
                        .line_height(px(16.))
                        .text_color(rgb(p.muted))
                })
                .child(words)
        };
        div()
            .id(SharedString::from(format!("staged-quote-{q_id}")))
            .flex_none()
            .w_full()
            .h(px(ROW_HEIGHT))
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
                    .child(line(title, true))
                    .when_some(subtitle, |col, subtitle| col.child(line(subtitle, false))),
            )
            .child(
                div()
                    .id(SharedString::from(format!("staged-quote-remove-{q_id}")))
                    .flex_none()
                    .size(px(24.))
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
        let shown_height = if quote.images.len() == 1 { 132. } else { 84. };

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
                    .overflow_hidden()
                    .border_1()
                    .border_color(rgb(style::hairline(p)))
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
                                el.child(img(r).size_full().object_fit(ObjectFit::Cover))
                            }),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("staged-img-rm-{q_id}-{img_id}")))
                            .absolute()
                            .top(px(4.))
                            .right(px(4.))
                            .size(px(20.))
                            .rounded_full()
                            .bg(rgba(0x0000_00b3))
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
                    ),
            );
        }

        let button = move |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(px(style::CONTROL))
                .px(px(10.))
                .rounded(px(style::RADIUS_S))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(style::SMALL))
                .font_weight(FontWeight::MEDIUM)
                .child(label)
        };

        div()
            .id(SharedString::from(format!("staged-quote-open-{q_id}")))
            .flex_none()
            .w_full()
            .p(px(8.))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(style::mix(
                field_fill(p),
                p.canvas,
                if p.is_dark() { 0.42 } else { 0.36 },
            )))
            .border_1()
            .border_color(rgb(style::hairline(p)))
            .flex()
            .flex_col()
            .gap(px(8.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .min_w_0()
                            .text_ellipsis()
                            .text_size(px(style::META))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.muted))
                            .child(from),
                    )
                    .when_some(quote.code_language.clone(), |row, language| {
                        row.child(
                            div()
                                .flex_none()
                                .px(px(5.))
                                .rounded(px(4.))
                                .bg(rgb(tray_fill(p, 0.09)))
                                .font_family("IBM Plex Mono")
                                .text_size(px(style::META))
                                .text_color(rgb(p.muted))
                                .child(language),
                        )
                    }),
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
                        .text_color(rgb(p.muted))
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
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        button("staged-quote-open-remove", "Remove")
                            .text_color(rgb(p.muted))
                            .hover(move |s| s.text_color(rgb(p.danger)).bg(rgb(tray_fill(p, 0.07))))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.cancel_quote_popover(w, cx);
                                this.dispatch_intent(AgentIntent::RemoveQuote(q_id), w, cx);
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                button("staged-quote-open-cancel", "Cancel")
                                    .text_color(rgb(p.text))
                                    .hover(move |s| s.bg(rgb(tray_fill(p, 0.07))))
                                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Esc", p)).into())
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.cancel_quote_popover(w, cx);
                                    })),
                            )
                            .child(
                                button("staged-quote-open-save", "Save")
                                    .px(px(12.))
                                    .bg(rgb(tray_fill(p, 0.12)))
                                    .border_1()
                                    .border_color(rgb(p.line))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(p.text))
                                    .hover(move |s| s.bg(rgb(tray_fill(p, 0.18))))
                                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Enter", p)).into())
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.confirm_quote_popover(w, cx);
                                    })),
                            ),
                    ),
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
