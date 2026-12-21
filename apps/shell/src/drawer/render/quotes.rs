// SPDX-License-Identifier: MIT
use super::turn::field_fill;
use super::*;

const PILL_HEIGHT: f32 = 34.;
const PILL_BUTTON: f32 = 26.;
const PILL_MARGIN: f32 = 8.;
const POPOVER_WIDTH: f32 = 380.;
const POPOVER_EST_HEIGHT: f32 = 228.;

/// Compact preview of a quoted excerpt: collapses blank runs and trims to `max_chars`.
pub(crate) fn preview_snippet(text: &str, max_chars: usize) -> String {
    quote_preview(text, None, max_chars)
}

pub(crate) fn quote_preview(text: &str, source: Option<&agent::QuoteSource>, max_chars: usize) -> String {
    let native = source.filter(|s| s.is_native_document());
    let compact = match native {
        Some(s) if s.app_id.as_deref() == Some("com.crowbaros.Files") => text.replace('\n', " · "),
        Some(_) => text.replace(['\r', '\n'], " "),
        None => text.split_whitespace().collect::<Vec<_>>().join(" "),
    };
    if compact.chars().nth(max_chars).is_none() {
        return compact;
    }
    let head: String = compact.chars().take(max_chars.saturating_sub(1)).collect();
    let head = if native.is_some() { &head } else { head.trim_end() };
    format!("{head}…")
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
const TRAY_INSET: f32 = 8.;
const OPEN_MARGIN: f32 = 4.;
const OPEN_INSET: f32 = 8.;
const PICTURE_GAP: f32 = 6.;
/// How long removed quotes can be put back.
pub(crate) const UNDO_OFFER: std::time::Duration = std::time::Duration::from_secs(6);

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
    /// Where a quote of pictures alone came from, and how many when the row
    /// shows only the first.
    Source(String),
}

/// The two lines of a staged quote's row: what it quotes, and the person's
/// comment on it, if they made one.
pub(crate) fn quote_lines(quote: &agent::StagedQuote) -> (QuoteLine, Option<String>) {
    let words = quote_preview(&quote.preview, quote.source.as_ref(), 160);
    let quoted = if words.is_empty() {
        let from = quote.source.clone().unwrap_or_default().card_label();
        QuoteLine::Source(match quote.images.len() {
            0 | 1 => from,
            pictures => format!("{from} · {pictures} images"),
        })
    } else if quote.is_code {
        QuoteLine::Code(words)
    } else {
        QuoteLine::Excerpt(format!("\u{201c}{words}\u{201d}"))
    };
    let comment = preview_snippet(&quote.comment, 240);
    (quoted, (!comment.is_empty()).then_some(comment))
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

/// The width of each of an open quote's pictures, set side by side across
/// `width`, four to a line at most.
pub(crate) fn picture_column(width: f32, pictures: usize) -> f32 {
    let across = pictures.clamp(1, 4) as f32;
    ((width - PICTURE_GAP * (across - 1.)) / across).floor().max(1.)
}

/// The tallest the list of staged quotes grows, of a surface `height` tall,
/// before it scrolls: under half of it, and a little over while a quote is
/// open.
pub(crate) fn tray_height(height: f32, editing: bool) -> f32 {
    let folded = TRAY_ROWS as f32 * (ROW_HEIGHT + 2.);
    (height * if editing { 0.55 } else { 0.45 }).max(folded)
}

/// Where the tray's scroll thumb sits and how tall it is, for a list `shown`
/// tall with `hidden` more to scroll and `offset` scrolled: none when it all
/// fits.
pub(crate) fn scroll_thumb(shown: f32, hidden: f32, offset: f32) -> Option<(f32, f32)> {
    if shown <= 0. || hidden <= 1. {
        return None;
    }
    let height = (shown * shown / (shown + hidden)).max(16.).min(shown);
    let along = (-offset / hidden).clamp(0., 1.);
    Some(((shown - height) * along, height))
}

/// The list of staged quotes: it stops growing at `tallest` and scrolls.
pub(crate) fn tray_stack(tallest: f32, scroll: &ScrollHandle) -> Stateful<Div> {
    div()
        .id("staged-quotes-stack")
        .w_full()
        .max_h(px(tallest))
        .overflow_y_scroll()
        .track_scroll(scroll)
        .flex()
        .flex_col()
        .gap(px(2.))
}

/// What every entry of the tray's list is: as wide as the list, a row tall
/// at least, and as tall as what it holds however little room the list has.
pub(crate) fn tray_row_frame(entry: Stateful<Div>) -> Stateful<Div> {
    entry.flex_none().w_full().min_h(px(ROW_HEIGHT))
}

/// Whether the keys go to the quote being written: not while a picture is
/// shown full size over it.
pub(crate) fn quote_writing_takes_keys(writing: bool, lightbox: bool) -> bool {
    writing && !lightbox
}

/// A fill over the message box's own, towards the theme's line colour.
fn tray_fill(p: Palette, strength: f32) -> u32 {
    style::mix(field_fill(p), p.line, (strength * 3.5).min(1.))
}

impl AgentSurface {
    /// Floating pill anchored above an active non-empty thread text selection:
    /// Copy, Copy Markdown (when formatting is present), and Quote (`Super+Q`).
    pub(super) fn selection_pill(
        &self,
        state: &agent::AgentState,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        let super::super::selection::SelectionPillSnapshot {
            in_parent,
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
                point(px(0.), p.grow(AGENT_HEADER_HEIGHT)),
                point(px(within.0), px(within.1)),
            )
        });
        let has_md = extracted.has_markdown;
        let side_action = state
            .thread()
            .filter(|_| state.connected() && !state.is_busy() && !state.list_view())
            .and_then(|thread| {
                let quote = Box::new(crate::agent::controller::SideQuote {
                    preview: extracted.plain,
                    markdown: extracted.markdown,
                    is_code: extracted.is_code,
                    code_language: extracted.code_language,
                });
                if state.side().is_some()
                    && !in_parent
                    && state
                        .side_parent()
                        .is_some_and(|id| state.threads().iter().any(|t| t.thread == id && !t.archived))
                {
                    Some((
                        "Add to conversation",
                        ThreadAction::AddToConversation {
                            thread: thread.to_owned(),
                            quote,
                        },
                    ))
                } else if state.side_source().is_some() {
                    Some((
                        "Ask in Side",
                        ThreadAction::Side {
                            thread: thread.to_owned(),
                            quote: Some(quote),
                        },
                    ))
                } else {
                    None
                }
            });
        let available = f32::from(area.size.width) - 2. * PILL_MARGIN;
        let grown = |designed: f32| f32::from(p.grow(designed));
        let base = grown(if has_md { 310. } else { 202. });
        let width = base
            + side_action.as_ref().map_or(0., |(_, action)| {
                grown(if matches!(action, ThreadAction::AddToConversation { .. }) {
                    150.
                } else {
                    94.
                })
            });
        let wrap = width > available;
        let button = grown(PILL_BUTTON);
        let height = PILL_HEIGHT - PILL_BUTTON + if wrap { 2. * button + 3. } else { button };
        let (left, top) = place_in_rect(anchor, (width.min(available), height), area);

        let pill_btn =
            |id: &'static str, icon_name: Option<&'static str>, label: &'static str, badge: Option<&'static str>| {
                div()
                    .id(id)
                    .flex_none()
                    .h(p.grow(PILL_BUTTON))
                    .px(px(8.))
                    .rounded(px(style::RADIUS_S))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .cursor_pointer()
                    .text_size(p.interface.px(style::SMALL))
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
                                .font(literal_font(p.mono))
                                .text_size(p.mono.px(style::META))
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
            .h(px(height))
            .when(wrap, |d| d.w(px(available)).flex_wrap().justify_center())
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

        pill = pill.child(
            pill_btn("selection-quote", None, "Quote", Some("Super+Q")).on_click(cx.listener(|this, _, w, cx| {
                this.close_thread_menu(cx);
                this.open_quote_popover_from_selection(w, cx);
            })),
        );

        if let Some((label, action)) = side_action {
            let id = controls::control_id(&action);
            let enter = action.clone();
            pill = pill.child(
                pill_btn(
                    if state.in_side() {
                        "add-to-conversation"
                    } else {
                        "ask-in-side"
                    },
                    None,
                    label,
                    None,
                )
                .relative()
                .tab_index(0)
                .role(Role::Button)
                .aria_label(label)
                .text_color(rgb(evidence::link_ink(p)))
                .focus(move |s| s.bg(rgb(style::hover_fill(p))))
                .child(self.control(id, false))
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.action(action.clone(), w, cx);
                }))
                .on_action(cx.listener(move |this, _: &SendMessage, w, cx| {
                    cx.stop_propagation();
                    this.action(enter.clone(), w, cx);
                })),
            );
        }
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
                point(px(0.), p.grow(AGENT_HEADER_HEIGHT)),
                point(px(within.0), px(within.1)),
            )
        });
        let area_width: f32 = area.size.width.into();
        let width = POPOVER_WIDTH.min((area_width - 2. * PILL_MARGIN).max(240.));
        let estimate = f32::from(p.grow(POPOVER_EST_HEIGHT));
        let (left, top) = if let Some(anchor) = popover.anchor {
            place_in_rect(anchor, (width, estimate), area)
        } else {
            let area_left: f32 = area.left().into();
            let left = (area_left + (area_width - width) / 2.).max(area_left + PILL_MARGIN);
            let top = (within.1 - estimate - 120.).max(f32::from(p.grow(AGENT_HEADER_HEIGHT)) + PILL_MARGIN);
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
                                    .text_size(p.interface.px(style::UI))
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
                                        .font(literal_font(p.mono))
                                        .text_size(p.mono.px(style::META))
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
                    .text_size(p.interface.px(style::SMALL))
                    .line_height(p.interface.line(18.))
                    .text_color(rgb(p.muted))
                    .child(preview),
            )
            .child(
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(7.))
                    .min_h(p.grow(40.))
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
                            .text_size(p.interface.px(style::META))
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
                                    .h(p.grow(28.))
                                    .px(px(10.))
                                    .rounded(px(style::RADIUS_S))
                                    .border_1()
                                    .border_color(rgb(p.line))
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .text_size(p.interface.px(style::SMALL))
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
                                    .h(p.grow(28.))
                                    .px(px(12.))
                                    .rounded(px(style::RADIUS_S))
                                    .bg(rgb(p.accent))
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .text_size(p.interface.px(style::SMALL))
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
        width: f32,
        p: Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let staged = &controller.staged_quotes;
        let removed = controller.removed_quotes;
        if staged.is_empty() && removed == 0 {
            return None;
        }
        let count = staged.len();
        let editing = self.quote_editing_id();
        let editing_place = editing.and_then(|id| staged.iter().position(|quote| quote.id == id));
        let shown = tray_window(count, self.quote_tray_unfolded(), editing_place);
        let earlier = shown.start;
        let folds = count > TRAY_ROWS && editing_place.is_none_or(|place| place >= count - TRAY_ROWS);
        let tallest = tray_height(window.viewport_size().height.into(), editing.is_some());
        let scroll = self.quote_tray_scroll();
        let scrolled = scroll.offset().y;
        let scrolls_on = scroll.max_offset().y + scrolled;
        let ground = field_fill(p);

        let mut stack = tray_stack(tallest, &scroll);
        for (place, quote) in staged[shown].iter().enumerate() {
            stack = stack.child(if editing == Some(quote.id) {
                self.open_quote_card(quote, width - 2. * (TRAY_INSET + OPEN_MARGIN), p, cx)
                    .into_any_element()
            } else {
                self.staged_quote_row(quote, place, p, cx).into_any_element()
            });
        }
        let fade = |from_top: bool| {
            div()
                .absolute()
                .left_0()
                .w_full()
                .h(px(16.))
                .when(from_top, |d| {
                    d.top_0().bg(linear_gradient(
                        180.,
                        linear_color_stop(rgb(ground), 0.),
                        linear_color_stop(rgba(ground << 8), 1.),
                    ))
                })
                .when(!from_top, |d| {
                    d.bottom_0().bg(linear_gradient(
                        180.,
                        linear_color_stop(rgba(ground << 8), 0.),
                        linear_color_stop(rgb(ground), 1.),
                    ))
                })
        };
        let list = div()
            .relative()
            .w_full()
            .child(stack)
            .when(scrolled < px(-1.), |list| list.child(fade(true)))
            .when(scrolls_on > px(1.), |list| list.child(fade(false)))
            .when_some(
                scroll_thumb(
                    scroll.bounds().size.height.into(),
                    scroll.max_offset().y.into(),
                    scrolled.into(),
                ),
                |list, (top, height)| {
                    list.child(
                        div()
                            .absolute()
                            .right(px(-5.))
                            .top(px(top))
                            .w(px(3.))
                            .h(px(height))
                            .rounded_full()
                            .bg(rgb(tray_fill(p, 0.28))),
                    )
                },
            );

        let header = (count > 1).then(|| {
            div()
                .w_full()
                .h(p.grow(20.))
                .pl(px(4.))
                .pr(px(6.))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(p.interface.px(style::META))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(p.muted))
                                .child(format!("{count} quotes")),
                        )
                        .when(folds, |row| {
                            row.child(
                                div()
                                    .id("staged-quotes-fold")
                                    .h(p.grow(20.))
                                    .px(px(8.))
                                    .rounded_full()
                                    .bg(rgb(tray_fill(p, 0.09)))
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .text_size(p.interface.px(style::META))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(p.text))
                                    .hover(move |s| s.bg(rgb(tray_fill(p, 0.14))))
                                    .child(if earlier > 0 {
                                        format!("Show {earlier} earlier")
                                    } else {
                                        "Show fewer".to_string()
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_quote_tray(cx);
                                    })),
                            )
                        }),
                )
                .child(
                    div()
                        .id("staged-quotes-clear")
                        .h(p.grow(20.))
                        .px(px(6.))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(p.interface.px(style::META))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(p.muted))
                        .hover(move |s| s.text_color(rgb(p.danger)).bg(rgb(tray_fill(p, 0.09))))
                        .child("Clear all")
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.remove_staged_quotes(AgentIntent::ClearQuotes, w, cx);
                        })),
                )
        });

        let removals = self.quote_removals();
        let undo = (removed > 0).then(|| {
            div()
                .relative()
                .w_full()
                .h(p.grow(style::CONTROL))
                .pl(px(8.))
                .pr(px(4.))
                .rounded(px(style::RADIUS_S))
                .bg(rgb(tray_fill(p, 0.07)))
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_between()
                .text_size(p.interface.px(style::SMALL))
                .text_color(rgb(p.muted))
                .child(if removed == 1 {
                    "Quote removed".to_string()
                } else {
                    format!("{removed} quotes removed")
                })
                .child(
                    div()
                        .id("staged-quotes-undo")
                        .h(p.grow(22.))
                        .px(px(8.))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.text))
                        .hover(move |s| s.bg(rgb(tray_fill(p, 0.16))))
                        .child("Undo")
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.dispatch_intent(AgentIntent::RestoreQuotes, w, cx);
                        })),
                )
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .bottom_0()
                        .h(px(2.))
                        .bg(rgb(tray_fill(p, 0.28)))
                        .with_animation(
                            SharedString::from(format!("staged-quotes-undo-lapse-{removals}")),
                            Animation::new(UNDO_OFFER),
                            |line, spent| line.w(relative(1. - spent)),
                        ),
                )
        });

        Some(
            div()
                .w_full()
                .px(px(TRAY_INSET))
                .pt(px(8.))
                .pb(px(6.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(header)
                .when(count > 0, |tray| tray.child(list))
                .children(undo),
        )
    }

    /// The square at the head of a staged quote's row: its first picture, or
    /// a mark for quoted words or code.
    fn staged_quote_tile(&self, quote: &agent::StagedQuote, p: Palette, cx: &mut Context<Self>) -> Div {
        let tile = div().flex_none().relative().size(px(TILE)).rounded(px(4.));
        let Some(image) = quote.images.first() else {
            let mark = match (&quote.code_language, quote.is_code) {
                (Some(language), _) => div()
                    .font(literal_font(p.mono))
                    .text_size(p.mono.px(style::META))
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
        };
        let render =
            self.cached_thumbnail_shaped(&format!("staged-{}", image.id), &image.data_base64, (TILE, TILE), cx);
        let pictures = quote.images.len();
        tile.bg(rgb(p.canvas))
            .when_some(render, |tile, r| {
                tile.child(img(r).size_full().rounded(px(4.)).object_fit(ObjectFit::Fill))
            })
            .child(style::picture_edge(p, 4.))
            .when(pictures > 1, |tile| {
                tile.child(
                    div()
                        .absolute()
                        .right(px(2.))
                        .bottom(px(2.))
                        .min_w(p.grow(14.))
                        .h(p.grow(14.))
                        .px(px(3.))
                        .rounded(px(4.))
                        .bg(rgba(0x0000_00c7))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(p.interface.px(9.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0x00ff_ffff))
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
        let wraps = !matches!(quoted, QuoteLine::Source(_));
        let (words, mono) = match quoted {
            QuoteLine::Excerpt(words) | QuoteLine::Source(words) => (words, false),
            QuoteLine::Code(words) => (words, true),
        };
        let row_icon = move |id: String, glyph: &'static str, tip: &'static str, lit: u32| {
            let id = SharedString::from(id);
            div()
                .id(id.clone())
                .group(id.clone())
                .flex_none()
                .size(px(24.))
                .rounded(px(style::RADIUS_S))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(tray_fill(p, 0.14))))
                .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip, p)).into())
                .child(icon(glyph, p.muted, 14.).group_hover(id, move |s| s.text_color(rgb(lit))))
        };
        div()
            .id(SharedString::from(format!("staged-quote-{q_id}")))
            .child(self.control(format!("staged-quote:{q_id}"), false))
            .map(tray_row_frame)
            .p(px(4.))
            .rounded(px(style::RADIUS_M))
            .flex()
            .items_center()
            .gap(px(10.))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(tray_fill(p, 0.06))))
            .on_click(cx.listener(move |this, _, w, cx| {
                this.close_thread_menu(cx);
                this.edit_staged_quote(&q_edit, w, cx);
                this.quote_tray_scroll().scroll_to_item(place);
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
                            .when(wraps, |d| d.line_clamp(2))
                            .text_size(p.interface.px(style::SMALL))
                            .when(mono, |d| d.font(literal_font(p.mono)).text_size(p.mono.px(style::META)))
                            .line_height(p.interface.line(16.))
                            .text_color(rgb(p.muted))
                            .child(words),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_size(p.interface.px(style::UI))
                            .line_height(p.interface.line(18.))
                            .line_clamp(2)
                            .text_ellipsis()
                            .when(comment.is_some(), |d| {
                                d.font_weight(FontWeight::MEDIUM).text_color(rgb(p.text))
                            })
                            .when(comment.is_none(), |d| {
                                d.text_color(rgb(crowbar_theme::ensure_contrast(
                                    style::mix(p.muted, field_fill(p), 0.2),
                                    field_fill(p),
                                    4.5,
                                )))
                            })
                            .child(comment.unwrap_or_else(|| "Add a comment".to_string())),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .mr(px(2.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(row_icon(
                        format!("staged-quote-edit-{q_id}"),
                        "pencil",
                        "Edit comment",
                        p.text,
                    ))
                    .child(
                        row_icon(format!("staged-quote-remove-{q_id}"), "close", "Remove quote", p.danger).on_click(
                            cx.listener(move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.remove_staged_quotes(AgentIntent::RemoveQuote(q_id), w, cx);
                            }),
                        ),
                    ),
            )
    }

    /// A staged quote opened where it sits: where it came from, what it
    /// quotes in full, and its comment to change.
    fn open_quote_card(
        &self,
        quote: &agent::StagedQuote,
        width: f32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let q_id = quote.id;
        let from = quote
            .source
            .as_ref()
            .map_or_else(|| "This thread".to_string(), agent::QuoteSource::card_label);
        let words = quote_preview(&quote.preview, quote.source.as_ref(), 420);
        let beside = quote.images.len() == 1 && words.is_empty();
        let removable = picture_removable(quote);
        let frame = |image: &agent::StagedImage| {
            if beside {
                picture_size(image.width, image.height, 96.)
            } else {
                (picture_column(width - 2. * OPEN_INSET, quote.images.len()), 72.)
            }
        };

        let mut pictures = div()
            .flex()
            .flex_wrap()
            .gap(px(PICTURE_GAP))
            .when(!beside, gpui::Styled::w_full);
        for (place, image) in quote.images.iter().enumerate() {
            let img_id = image.id;
            let all = quote.images.clone();
            let size = frame(image);
            let render = self.cached_thumbnail_shaped(&format!("staged-{img_id}"), &image.data_base64, size, cx);
            pictures = pictures.child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(size.0))
                    .h(px(size.1))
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
                                        .object_fit(ObjectFit::Fill),
                                )
                            }),
                    )
                    .child(style::picture_edge(p, style::RADIUS_S))
                    .when(removable, |picture| {
                        picture.child(
                            div()
                                .id(SharedString::from(format!("staged-img-rm-{q_id}-{img_id}")))
                                .absolute()
                                .top(px(4.))
                                .right(px(4.))
                                .size(px(20.))
                                .rounded_full()
                                .when(p.is_dark(), |badge| {
                                    badge.bg(rgba(0x0000_00b3)).border_color(rgba(0xffff_ff99))
                                })
                                .when(!p.is_dark(), |badge| {
                                    badge.bg(rgba(0xffff_ffeb)).border_color(rgba(0x0000_0038))
                                })
                                .border_1()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| {
                                    s.bg(if p.is_dark() {
                                        rgba(0x0000_00e6)
                                    } else {
                                        rgba(0xffff_ffff)
                                    })
                                })
                                .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Remove image", p)).into())
                                .child(icon("close", if p.is_dark() { 0x00ff_ffff } else { p.text }, 10.))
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

        let field = div()
            .px(px(10.))
            .py(px(7.))
            .min_h(p.grow(36.))
            .rounded(px(style::RADIUS_S))
            .bg(rgb(field_fill(p)))
            .border_1()
            .border_color(rgb(p.focus))
            .child(self.quote_comment_entity());

        let button = move |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .flex_none()
                .h(p.grow(style::CONTROL))
                .px(px(10.))
                .rounded(px(style::RADIUS_S))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(p.interface.px(style::SMALL))
                .font_weight(FontWeight::MEDIUM)
                .child(label)
        };
        let (media, field) = if beside {
            let row = div()
                .w_full()
                .flex()
                .items_start()
                .gap(px(8.))
                .child(pictures)
                .child(field.flex_1().min_w_0().min_h(p.grow(96.)));
            (Some(row), None)
        } else {
            ((!quote.images.is_empty()).then_some(pictures), Some(field.w_full()))
        };

        div()
            .id(SharedString::from(format!("staged-quote-open-{q_id}")))
            .map(tray_row_frame)
            .mx(px(OPEN_MARGIN))
            .p(px(OPEN_INSET))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(tray_fill(p, 0.07)))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div().w_full().h(p.grow(18.)).flex().items_center().child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .min_w_0()
                                .text_ellipsis()
                                .text_size(p.interface.px(style::SMALL))
                                .text_color(rgb(p.muted))
                                .child(from),
                        )
                        .when_some(quote.code_language.clone(), |row, language| {
                            row.child(
                                div()
                                    .flex_none()
                                    .px(px(5.))
                                    .rounded(px(4.))
                                    .bg(rgb(tray_fill(p, 0.14)))
                                    .font(literal_font(p.mono))
                                    .text_size(p.mono.px(style::META))
                                    .text_color(rgb(p.muted))
                                    .child(language),
                            )
                        }),
                ),
            )
            .children(media)
            .when(!words.is_empty(), |card| {
                card.child(
                    div()
                        .w_full()
                        .pl(px(10.))
                        .border_l_2()
                        .border_color(rgb(p.line))
                        .text_size(p.interface.px(style::SMALL))
                        .when(quote.is_code, |d| {
                            d.font(literal_font(p.mono)).text_size(p.mono.px(style::SMALL))
                        })
                        .line_height(p.interface.line(18.))
                        .text_color(rgb(p.text))
                        .line_clamp(4)
                        .text_ellipsis()
                        .child(words),
                )
            })
            .children(field)
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        button("staged-quote-open-remove", "Remove quote")
                            .ml(px(-8.))
                            .text_color(rgb(p.muted))
                            .hover(move |s| s.text_color(rgb(p.danger)).bg(rgb(tray_fill(p, 0.16))))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.cancel_quote_popover(w, cx);
                                this.remove_staged_quotes(AgentIntent::RemoveQuote(q_id), w, cx);
                            })),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                button("staged-quote-open-cancel", "Cancel")
                                    .bg(rgb(tray_fill(p, 0.16)))
                                    .text_color(rgb(p.text))
                                    .hover(move |s| s.bg(rgb(tray_fill(p, 0.24))))
                                    .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Esc", p)).into())
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.cancel_quote_popover(w, cx);
                                    })),
                            )
                            .child(
                                button("staged-quote-open-save", "Save")
                                    .px(px(14.))
                                    .bg(rgb(p.text))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(field_fill(p)))
                                    .hover(|s| s.opacity(0.9))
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
                    .text_size(p.interface.px(style::SMALL))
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
                            .font(literal_font(p.mono))
                            .text_size(p.mono.px(style::META))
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
                    .min_h(p.grow(120.))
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
                                .text_size(p.interface.px(style::SMALL))
                                .text_color(rgb(p.muted))
                                .child(err),
                        )
                    }),
            )
            .when(lb.loading, |el| {
                el.child(
                    div()
                        .text_size(p.interface.px(style::META))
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
